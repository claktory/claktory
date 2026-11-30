//! Seals on a conversation's files: what Claktory wrote in each, recorded
//! in a database of their own in Claktory's home (`FILE`), which agents'
//! commands can't write. Of their own, since they're written at every save
//! of every conversation: in factory.db, a write of theirs between another
//! connection's read and write there would fail that write. A save records the
//! file's new length and a chain over its lines (each line's SHA-256 with
//! the chain before it) first, then writes the file. A conversation read
//! back keeps a file only as far as a seal of that conversation says
//! Claktory wrote it: whole lines anyone else added after that (an agent's
//! command writing in its own folder, say) are moved aside into a file
//! beside it, `segment-NNNN.cut-<ms>`, and its newest file with no seal at
//! all isn't read. Older files only shown, written before seals, are read
//! as they are.
//!
//! Seals are matched by what they hold, within one conversation, wherever
//! the file was when it was sealed: a version a fork set aside and brought
//! back reads as it was. A file's seals older than `KEPT_MS` are pruned at
//! its next save, all but the newest, so the saves a crash or a power cut
//! undid still read back.
//!
//! What was written before Claktory sealed (an older version, one that ran
//! after an update was undone, or a conversation brought in from another
//! Claktory) is taken as it is, once: each conversation is adopted at its
//! first read after a start that finds another version of Claktory sealed
//! last, or none.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::{Connection, OptionalExtension as _, params};
use sha2::{Digest as _, Sha256};

use crate::home::Home;
use crate::transcript::now_ms;

pub(crate) const SCHEMA: &str = "
-- Seals on conversations' files (transcript::seal): each save's length and
-- the chain over its lines, recorded before the file is written.
CREATE TABLE IF NOT EXISTS transcript_seals (
    -- The conversation's folder, relative to Claktory's home.
    scope TEXT NOT NULL,
    -- The folder its file was in, relative to Claktory's home.
    place TEXT NOT NULL,
    number INTEGER NOT NULL,
    length INTEGER NOT NULL,
    chain BLOB NOT NULL,
    at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS transcript_seals_by_scope ON transcript_seals (scope, length);
CREATE INDEX IF NOT EXISTS transcript_seals_by_file ON transcript_seals (scope, place, number, at);
-- The start each conversation was last adopted at, as it was.
CREATE TABLE IF NOT EXISTS transcript_seals_adopted (
    scope TEXT PRIMARY KEY,
    generation INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS transcript_seals_state (
    name TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
";

/// The seals' database, in Claktory's home.
const FILE: &str = "transcript-seals.db";
/// A file's seals this recent are kept at its next save.
const KEPT_MS: i64 = 10 * 60 * 1000;
const GENERATION: &str = "generation";
/// Which Claktory sealed last (`identity`).
const SEALED_BY: &str = "sealed_by";
/// The number a conversation's index of its older segments
/// (`older::INDEX`) is sealed under.
pub(crate) const INDEX_NUMBER: u32 = u32::MAX;

/// The chain over a file's lines as far as `length`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Chain {
    pub length: u64,
    pub hash: [u8; 32],
}

impl Chain {
    pub(crate) const EMPTY: Chain = Chain { length: 0, hash: [0; 32] };

    /// After `line`, its newline included (or a JSON segment whole).
    fn then(self, line: &[u8]) -> Chain {
        let mut hasher = Sha256::new();
        hasher.update(self.hash);
        hasher.update(line);
        Chain { length: self.length + line.len() as u64, hash: hasher.finalize().into() }
    }

    /// After `bytes`, whole lines appended (JSON Lines), or a JSON segment
    /// whole from the start.
    pub(crate) fn after(self, bytes: &[u8], lines: bool) -> Chain {
        if !lines {
            return Chain::EMPTY.then(bytes);
        }
        bytes.split_inclusive(|byte| *byte == b'\n').fold(self, Chain::then)
    }
}

/// The seals: a connection to their database (`FILE`), used off the async
/// threads.
pub struct Seals {
    /// None: every file is read as it is (`unchecked`).
    db: Option<Mutex<Connection>>,
    home: PathBuf,
    generation: i64,
}

impl Seals {
    /// The seals of the Claktory at `home`. A start after something other
    /// than the Claktory that sealed last can have written conversations
    /// has each adopted at its next read: none sealed yet; or another
    /// version sealed last, and this one is neither an update from it on
    /// trial nor the version a failed update from it went back to (an
    /// update between two versions that seal checks seals as usual).
    pub(crate) fn open(home: &Home) -> Result<Seals, rusqlite::Error> {
        let db = Connection::open(home.root().join(FILE))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch(SCHEMA)?;
        let me = identity();
        let state = |name: &str| -> Result<Option<String>, rusqlite::Error> {
            db.query_row("SELECT value FROM transcript_seals_state WHERE name = ?1", [name], |row| row.get(0)).optional()
        };
        let generation: i64 = state(GENERATION)?.and_then(|value| value.parse().ok()).unwrap_or(0);
        let adopt = match state(SEALED_BY)? {
            None => true,
            Some(last) if last == me => false,
            Some(last) => {
                let from_last = crate::update::trial_from(home, crate::update::VERSION).is_some_and(|from| from == last);
                let back_from_last =
                    crate::update::went_back(home).is_some_and(|(failed, back_to)| failed == last && back_to == crate::update::VERSION);
                !(from_last || back_from_last)
            }
        };
        let generation = if adopt { generation + 1 } else { generation };
        if adopt {
            tracing::info!(generation, "conversations are adopted as they are at their next read: another version of Claktory ran");
        }
        let put = "INSERT OR REPLACE INTO transcript_seals_state (name, value) VALUES (?1, ?2)";
        db.execute(put, params![GENERATION, generation.to_string()])?;
        db.execute(put, params![SEALED_BY, me])?;
        Ok(Seals { db: Some(Mutex::new(db)), home: crate::sandbox::real(home.root()), generation })
    }

    /// Seals that read every file as it is and record nothing: for a test's
    /// own conversation files.
    pub fn unchecked() -> Seals {
        Seals { db: None, home: PathBuf::new(), generation: 0 }
    }

    fn db(&self) -> Option<std::sync::MutexGuard<'_, Connection>> {
        self.db.as_ref().map(|db| db.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    /// How `dir` is named in the seals: relative to Claktory's home.
    fn name(&self, dir: &Path) -> String {
        let real = crate::sandbox::real(dir);
        real.strip_prefix(&self.home).unwrap_or(&real).to_string_lossy().into_owned()
    }

    /// What's known of the conversation in `dir` to read it back.
    pub(crate) fn book(&self, dir: &Path) -> std::io::Result<Book> {
        let Some(db) = self.db() else { return Ok(Book { adopting: true, known: HashMap::new(), sealed: HashSet::new() }) };
        let scope = self.name(dir);
        let read = || -> Result<Book, rusqlite::Error> {
            let adopted: Option<i64> =
                db.query_row("SELECT generation FROM transcript_seals_adopted WHERE scope = ?1", [&scope], |row| row.get(0)).optional()?;
            let mut known: HashMap<(u32, u64), Vec<[u8; 32]>> = HashMap::new();
            let mut sealed = HashSet::new();
            let mut statement = db.prepare("SELECT number, length, chain FROM transcript_seals WHERE scope = ?1")?;
            let rows =
                statement.query_map([&scope], |row| Ok((row.get::<_, u32>(0)?, row.get::<_, i64>(1)?, row.get::<_, Vec<u8>>(2)?)))?;
            for row in rows {
                let (number, length, chain) = row?;
                if let (Ok(hash), Ok(length)) = (<[u8; 32]>::try_from(chain.as_slice()), u64::try_from(length)) {
                    known.entry((number, length)).or_default().push(hash);
                    sealed.insert(number);
                }
            }
            Ok(Book { adopting: adopted.is_none_or(|generation| generation < self.generation), known, sealed })
        };
        read().map_err(std::io::Error::other)
    }

    /// The conversation in `dir` was adopted as it is.
    pub(crate) fn adopted(&self, dir: &Path) {
        let Some(db) = self.db() else { return };
        let put = "INSERT OR REPLACE INTO transcript_seals_adopted (scope, generation) VALUES (?1, ?2)";
        if let Err(error) = db.execute(put, params![self.name(dir), self.generation]) {
            tracing::warn!(dir = %dir.display(), %error, "that a conversation was adopted wasn't kept: it's adopted again at its next read");
        }
    }

    /// Records that the conversation in `scope` has the file numbered
    /// `number` in `place` as far as `chain`, before it's written.
    pub(crate) fn record(&self, scope: &Path, place: &Path, number: u32, chain: Chain) -> std::io::Result<()> {
        let Some(db) = self.db() else { return Ok(()) };
        db.execute(
            "INSERT INTO transcript_seals (scope, place, number, length, chain, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![self.name(scope), self.name(place), number, length(chain), chain.hash.as_slice(), now_ms()],
        )
        .map(drop)
        .map_err(std::io::Error::other)
    }

    /// Once the file is written as far as `chain`: its seals before, but
    /// the recent ones.
    pub(crate) fn prune(&self, scope: &Path, place: &Path, number: u32, chain: Chain) {
        let Some(db) = self.db() else { return };
        let pruned = db.execute(
            "DELETE FROM transcript_seals WHERE scope = ?1 AND place = ?2 AND number = ?3 AND at < ?4 AND NOT (length = ?5 AND chain = ?6)",
            params![self.name(scope), self.name(place), number, now_ms() - KEPT_MS, length(chain), chain.hash.as_slice()],
        );
        if let Err(error) = pruned {
            tracing::warn!(scope = %scope.display(), %error, "a conversation's older seals weren't pruned");
        }
    }

    /// Forgets everything of the conversation in `dir`: its agent is gone,
    /// or another starts in its folder.
    pub(crate) fn forget(&self, dir: &Path) {
        let Some(db) = self.db() else { return };
        let scope = self.name(dir);
        let forgot = db
            .execute("DELETE FROM transcript_seals WHERE scope = ?1", [&scope])
            .and_then(|_| db.execute("DELETE FROM transcript_seals_adopted WHERE scope = ?1", [&scope]));
        if let Err(error) = forgot {
            tracing::warn!(dir = %dir.display(), %error, "a conversation's seals weren't forgotten");
        }
    }

    /// Whether files are checked against seals at all.
    pub(crate) fn checks(&self) -> bool {
        self.db.is_some()
    }
}

fn length(chain: Chain) -> i64 {
    i64::try_from(chain.length).unwrap_or(i64::MAX)
}

/// Has every conversation of the Claktory at `home` (its root) adopted at
/// its next read, as after another version of Claktory ran: they were
/// brought in from another computer.
pub(crate) fn adopt_all(home: &Path) {
    let file = home.join(FILE);
    if !file.exists() {
        return;
    }
    if let Ok(db) = Connection::open(file) {
        // One from before this table has nothing to forget.
        let _ = db.execute("DELETE FROM transcript_seals_state WHERE name = ?1", [SEALED_BY]);
    }
}

/// Tests: the conversations of the Claktory at `home` are taken as they
/// are at their next read after its next start, as when another version
/// of Claktory wrote them (a test's own files).
#[cfg(feature = "test-hooks")]
pub fn adopt_all_for_test(home: &Path) {
    adopt_all(home);
}

/// Tests: the Claktory at `home` was last sealed by `version`, as if that
/// version ran before its next start.
#[cfg(feature = "test-hooks")]
pub fn sealed_by_for_test(home: &Path, version: &str) {
    let db = Connection::open(home.join(FILE)).expect("the seals");
    db.execute_batch(SCHEMA).expect("their tables");
    db.execute("INSERT OR REPLACE INTO transcript_seals_state (name, value) VALUES (?1, ?2)", params![SEALED_BY, version])
        .expect("sealed_by");
}

/// Which Claktory this is, as `Seals` records who sealed last: its version,
/// or for a build without one, its program as it is on disk, so a dev
/// build of another branch counts as another version.
fn identity() -> String {
    if crate::update::VERSION != "dev" {
        return crate::update::VERSION.to_owned();
    }
    let exe = std::env::current_exe().ok();
    let meta = exe.as_ref().and_then(|exe| std::fs::metadata(exe).ok());
    let modified = meta.as_ref().and_then(|meta| meta.modified().ok()).and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
    format!(
        "dev:{}:{}:{}",
        exe.map(|exe| exe.display().to_string()).unwrap_or_default(),
        meta.map_or(0, |meta| meta.len()),
        modified.map_or(0, |at| at.as_nanos())
    )
}

/// What's known of a conversation's seals, to read it back.
pub(crate) struct Book {
    /// Its files are taken as they are, and sealed so.
    pub adopting: bool,
    /// The chains sealed, by the file's number and length: a file reads
    /// only as one of its own number, never as another the conversation
    /// had (an older segment put in the newest's place).
    known: HashMap<(u32, u64), Vec<[u8; 32]>>,
    /// The numbers of its files with a seal.
    sealed: HashSet<u32>,
}

/// How much of a file Claktory wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Sealed {
    /// As far as this, its chain.
    pub chain: Chain,
    /// Whole lines follow that it didn't write.
    pub added: bool,
}

impl Book {
    /// Whether the file numbered `number` was ever sealed.
    pub(crate) fn has(&self, number: u32) -> bool {
        self.sealed.contains(&number)
    }

    fn known(&self, number: u32, chain: &Chain) -> bool {
        self.known.get(&(number, chain.length)).is_some_and(|hashes| hashes.contains(&chain.hash))
    }

    /// How much of `bytes`, the file numbered `number`'s, Claktory wrote:
    /// as JSON Lines, as far as the longest sealed chain of its lines
    /// (adopting, all its whole lines); as JSON, all or nothing.
    pub(crate) fn check(&self, number: u32, bytes: &[u8], lines: bool) -> Sealed {
        if !lines {
            let whole = Chain::EMPTY.after(bytes, false);
            let ok = bytes.is_empty() || self.adopting || self.known(number, &whole);
            return Sealed { chain: if ok { whole } else { Chain::EMPTY }, added: !ok };
        }
        let mut chain = Chain::EMPTY;
        let mut good = Chain::EMPTY;
        for line in bytes.split_inclusive(|byte| *byte == b'\n').take_while(|line| line.ends_with(b"\n")) {
            chain = chain.then(line);
            if self.adopting || self.known(number, &chain) {
                good = chain;
            }
        }
        Sealed { chain: good, added: good.length < chain.length }
    }
}

/// Moves what follows `kept` bytes of the file at `path` into a file beside
/// it (`segment-NNNN.cut-<ms>`), and leaves the file with only those. The
/// name it was moved to.
pub(crate) fn cut(path: &Path, bytes: &[u8], kept: usize) -> std::io::Result<PathBuf> {
    let name = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
    let mut aside = path.with_file_name(format!("{name}.cut-{}", now_ms()));
    let mut number = 1;
    while aside.exists() {
        number += 1;
        aside = path.with_file_name(format!("{name}.cut-{}-{number}", now_ms()));
    }
    crate::factory::replace_file(&aside, &bytes[kept..], None)?;
    if kept == 0 {
        std::fs::remove_file(path)?;
    } else {
        crate::factory::replace_file(path, &bytes[..kept], None)?;
    }
    Ok(aside)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(adopting: bool, sealed: &[Chain]) -> Book {
        let mut known: HashMap<(u32, u64), Vec<[u8; 32]>> = HashMap::new();
        for chain in sealed {
            known.entry((1, chain.length)).or_default().push(chain.hash);
        }
        Book { adopting, known, sealed: HashSet::from([1]) }
    }

    #[test]
    fn a_file_is_claktorys_as_far_as_its_longest_sealed_chain() {
        let first = Chain::EMPTY.after(b"{\"a\":1}\n", true);
        let second = first.after(b"{\"b\":2}\n{\"c\":3}\n", true);
        let file = b"{\"a\":1}\n{\"b\":2}\n{\"c\":3}\n{\"forged\":4}\n{\"torn\"";
        let read = book(false, &[first, second]).check(1, file, true);
        assert_eq!(read, Sealed { chain: second, added: true });
        assert_eq!(book(false, &[first]).check(1, &file[..24], true), Sealed { chain: first, added: true });
        assert_eq!(book(false, &[second]).check(1, &file[..24], true).chain, second, "a torn line isn't added");
        assert!(!book(false, &[second]).check(1, &file[..24], true).added);
        let changed = b"{\"a\":1}\n{\"b\":9}\n{\"c\":3}\n";
        assert_eq!(book(false, &[first, second]).check(1, changed, true).chain, first, "a line changed in the middle");
        assert_eq!(book(false, &[]).check(1, file, true).chain, Chain::EMPTY);
        assert_eq!(book(true, &[]).check(1, file, true), Sealed { chain: second.after(b"{\"forged\":4}\n", true), added: false });
        assert_eq!(book(false, &[first, second]).check(2, file, true).chain, Chain::EMPTY, "sealed as another file of the conversation");
    }

    #[test]
    fn a_json_segment_is_claktorys_whole_or_not_at_all() {
        let whole = Chain::EMPTY.after(b"{\"messages\":[]}", false);
        assert_eq!(book(false, &[whole]).check(1, b"{\"messages\":[]}", false), Sealed { chain: whole, added: false });
        assert_eq!(book(false, &[whole]).check(1, b"{\"messages\":[1]}", false), Sealed { chain: Chain::EMPTY, added: true });
    }

    #[test]
    fn what_follows_the_sealed_part_is_moved_beside_the_file() {
        let dir = std::env::temp_dir().join(format!("claktory-seal-cut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("segment-0003.jsonl");
        std::fs::write(&path, "ours\nforged\n").expect("file");
        let aside = cut(&path, b"ours\nforged\n", 5).expect("cut");
        assert_eq!(std::fs::read_to_string(&path).expect("kept"), "ours\n");
        assert_eq!(std::fs::read_to_string(&aside).expect("aside"), "forged\n");
        assert!(aside.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("segment-0003.cut-")));
        assert_eq!(log_number(&aside), None, "never read as a segment");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn log_number(path: &Path) -> Option<(u32, bool)> {
        path.file_name().and_then(super::super::log::number)
    }
}
