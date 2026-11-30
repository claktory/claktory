//! Comments on files: the person selects text in a viewer pane (or a region
//! of an image) and comments on it, and the agent it's addressed to reads the
//! comments, answers and revises the file.
//!
//! A thread belongs to a file, not a pane: every pane showing the file shows
//! it. Its place is a range of the file's text, kept with a quote of that
//! text, and follows the text as the file is rewritten (`anchor`): through
//! the diff from the text it was placed on, kept for that (`thread_files`),
//! or by finding its quote again; when neither works, it's detached, never
//! dropped. Images' threads keep the region they were made with.
//!
//! The person's comments are drafts until sent: SendComments gives the agent
//! all of them on a file as one event (or a comment goes at once, alone).
//! Agents answer with the Comments extension's tools, and never see drafts.
//!
//! Files in panes are watched (every second, and at once after an agent's
//! write_file or edit_file): when one changes, every client hears of it
//! (FileChanged), and its threads are placed again and sent (ThreadList).
//!
//! A file can be on another computer, where an agent works (`FileAt`): it's
//! read there by its worker, and an accepted change is written there. While
//! that computer is offline, its threads stay as they were placed.

pub(crate) mod anchor;
mod embeds;
pub(crate) mod ink;
mod region;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, SystemTime};

use factory_protocol::v1::{self, server_message::Body};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use self::anchor::{Doc, Mapping, Quote, Space};
use crate::factory::{Factory, RequestError, host_event};
use factory_agent::own_files::{How, OwnFolder};
use crate::locking::lock as guard;
use crate::transcript::now_ms;

pub(crate) const SCHEMA: &str = "
-- Comment threads on files (crate::annotations).
CREATE TABLE threads (
    id INTEGER PRIMARY KEY,
    -- The agent it's addressed to.
    agent TEXT NOT NULL,
    -- The file, absolute.
    path TEXT NOT NULL,
    -- text, markdown or image: the space its quote is in.
    kind TEXT NOT NULL,
    -- The file's SHA-256 (hex) its place refers to.
    version TEXT NOT NULL,
    -- Its range of the file's text, in UTF-16 code units; null when it's
    -- detached, and for images.
    range_start INTEGER,
    range_end INTEGER,
    -- Its quote as placed now, JSON {exact, prefix, suffix}, in its kind's space.
    quote TEXT NOT NULL,
    -- An image's selectors, as made (a JSON array); '[]' for text.
    selectors TEXT NOT NULL,
    -- open or resolved
    status TEXT NOT NULL,
    -- anchored, moved, detached or outdated
    anchor TEXT NOT NULL,
    -- The text it was made on.
    original TEXT NOT NULL,
    created INTEGER NOT NULL,
    updated INTEGER NOT NULL
);
CREATE INDEX threads_by_path ON threads (path);
CREATE INDEX threads_by_agent ON threads (agent);
CREATE TABLE thread_comments (
    id INTEGER PRIMARY KEY,
    thread INTEGER NOT NULL,
    -- The agent who wrote it; '' for the person.
    author TEXT NOT NULL,
    body TEXT NOT NULL,
    created INTEGER NOT NULL,
    -- When the person last changed it.
    edited INTEGER,
    -- 1 for the person's, until it's sent to the agent.
    draft INTEGER NOT NULL
);
CREATE INDEX thread_comments_by_thread ON thread_comments (thread, id);
-- The text of each file with text threads, as their places refer to it.
CREATE TABLE thread_files (path TEXT PRIMARY KEY, sha TEXT NOT NULL, text TEXT NOT NULL);
";

/// Suggestions: a change to a thread's text, proposed (slice 2).
pub(crate) const SUGGESTIONS: &str = "
-- A change to a thread's text, proposed: the replacement (null for none),
-- the agent who suggested it ('' for the person), and what became of it
-- ('' until decided, accepted or rejected).
ALTER TABLE threads ADD COLUMN suggestion TEXT;
ALTER TABLE threads ADD COLUMN suggested_by TEXT;
ALTER TABLE threads ADD COLUMN decision TEXT;
";

/// Threads on files on other computers (`FileAt`): the computer each is on,
/// and the text of those with text threads, as their places refer to it
/// (`thread_files` is this computer's).
pub(crate) const ON_COMPUTERS: &str = "
-- The computer a thread's file is on (crate::annotations::FileAt); '' for this one.
ALTER TABLE threads ADD COLUMN computer TEXT NOT NULL DEFAULT '';
CREATE TABLE thread_files_there (
    computer TEXT NOT NULL,
    path TEXT NOT NULL,
    sha TEXT NOT NULL,
    text TEXT NOT NULL,
    PRIMARY KEY (computer, path)
);
";

/// Who resolved a thread and when, when the person reopened it, a
/// resolve's note, and the agents' comments the person hasn't seen yet.
pub(crate) const RESOLVED_AND_SEEN: &str = "
-- Who resolved it (an agent's id, '' for the person) and when (ms; 0 while
-- it's open, and for one resolved before this was kept); when the person
-- last reopened it (0 if never, or resolved since).
ALTER TABLE threads ADD COLUMN resolved_by TEXT NOT NULL DEFAULT '';
ALTER TABLE threads ADD COLUMN resolved_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE threads ADD COLUMN reopened_at INTEGER NOT NULL DEFAULT 0;
-- 1 on the note that came with resolving its thread; 1 on an agent's
-- comment the person hasn't seen on any device yet.
ALTER TABLE thread_comments ADD COLUMN resolves INTEGER NOT NULL DEFAULT 0;
ALTER TABLE thread_comments ADD COLUMN unseen INTEGER NOT NULL DEFAULT 0;
";

/// Text files are commented on up to this size, as viewers read them.
const TEXT_LIMIT: u64 = 2_000_000;
/// How often files shown in panes are checked for changes.
const POLL_EVERY: Duration = Duration::from_secs(1);
/// A quote in an event is cut to this many characters.
const QUOTE_SHOWN: usize = 160;

pub(crate) const CHANGED: &str = "The text changed; select it again.";
const NO_INK_THERE: &str = "Drawing on files on another computer isn't available yet.";
const SUGGESTION_CHANGED: &str = "The text changed after this was suggested.";

/// What the poller last saw of the files in panes, and a lock that keeps
/// changes to threads one at a time.
/// A Markdown file's stamp, and the pictures it showed in place then.
type Pictures = (Option<(SystemTime, u64)>, Vec<String>);

/// A file comments are on: its path on the computer it's on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct FileAt {
    /// Computer.id; empty for this one.
    pub computer: String,
    pub path: String,
}

impl FileAt {
    fn here(path: String) -> FileAt {
        FileAt { computer: String::new(), path }
    }

    fn is_here(&self) -> bool {
        self.computer.is_empty()
    }

    /// The file a request names: on this computer, "~" expanded and links
    /// resolved (`absolute`); on another, absolute and plain, as named.
    pub(crate) fn named(computer: &str, path: &str) -> Result<FileAt, RequestError> {
        if computer.trim().is_empty() {
            return absolute(path).map(FileAt::here);
        }
        let path = path.trim();
        if path.is_empty() {
            return Err(RequestError::Empty("path"));
        }
        let plain = Path::new(path).is_absolute()
            && Path::new(path).components().all(|part| !matches!(part, std::path::Component::ParentDir | std::path::Component::CurDir));
        if !plain {
            return Err(RequestError::RelativePath(path.to_owned()));
        }
        Ok(FileAt { computer: computer.trim().to_owned(), path: path.to_owned() })
    }
}

/// The files last read on other computers kept (`State::there`).
const THERE_KEPT: usize = 64;

#[derive(Default)]
pub(crate) struct State {
    seen: Mutex<HashMap<FileAt, Seen>>,
    /// The pictures each Markdown file in a pane shows in place, as
    /// of its stamp then: watched with it.
    pictures: Mutex<HashMap<String, Pictures>>,
    work: Mutex<()>,
    deciding_there: Mutex<BTreeSet<FileAt>>,
    #[cfg(feature = "test-hooks")]
    after_remote_write: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// SendComments one at a time, so a repeated client_batch_id is seen.
    sending: Mutex<()>,
    /// What files on other computers held when last read there (never
    /// Away), oldest first: threads are placed on it, as on a file here.
    there: Mutex<Vec<(FileAt, Content)>>,
    /// Files on other computers an agent wrote there since the last check,
    /// and the agent: read again at the next.
    written_there: Mutex<BTreeMap<FileAt, String>>,
}

#[must_use]
struct RemoteDecision<'a> {
    pending: &'a Mutex<BTreeSet<FileAt>>,
    file: FileAt,
}

impl Drop for RemoteDecision<'_> {
    fn drop(&mut self) {
        guard(self.pending).remove(&self.file);
    }
}

struct RemoteChange {
    sha: String,
    text: String,
    range: Range<usize>,
    before: String,
}

enum CommentAccess {
    Read,
    Change,
}

#[derive(Clone, Debug, PartialEq)]
struct Seen {
    stamp: Option<(SystemTime, u64)>,
    /// Empty when it couldn't be read.
    sha: String,
}

/// A file's content, as threads need it.
#[derive(Clone)]
enum Content {
    Text {
        sha: String,
        text: String,
    },
    /// Not text (an image), or too big to be.
    Bytes {
        sha: String,
    },
    /// Missing, unreadable or too big.
    Gone,
    /// On a computer that's offline, or didn't answer: as it was, unknown.
    Away,
}

impl Content {
    fn sha(&self) -> Option<&str> {
        match self {
            Content::Text { sha, .. } | Content::Bytes { sha } => Some(sha),
            Content::Gone | Content::Away => None,
        }
    }
}

fn sha256(bytes: &[u8]) -> String {
    crate::encoding::hex(&Sha256::digest(bytes))
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

fn read(path: &Path) -> Content {
    // Opened once and read from what was opened; never one of Claktory's
    // keys while agents' commands are contained, since a comment's quote
    // tells an agent what the file says.
    let Ok(mut file) = crate::sandbox::open_unless_key(path) else { return Content::Gone };
    let Ok(metadata) = file.metadata() else { return Content::Gone };
    if !metadata.is_file() {
        return Content::Gone;
    }
    // Too big to be text (an image, a video): only its hash, kept while
    // the file is unchanged; files over 2 GB are gone.
    if metadata.len() > TEXT_LIMIT {
        // Hashed from what was opened, never by its path again.
        return match crate::extensions::viewer::whole_sha256_of(path, &mut file) {
            Ok(sha) => Content::Bytes { sha },
            Err(_) => Content::Gone,
        };
    }
    // At most the limit and a byte, as the size said: a file that grew
    // since is read no further than that.
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    if std::io::Read::read_to_end(&mut std::io::Read::take(&mut file, TEXT_LIMIT + 1), &mut bytes).is_err() {
        return Content::Gone;
    }
    of_bytes(bytes)
}

/// A file read whole, as threads need it.
fn of_bytes(bytes: Vec<u8>) -> Content {
    let sha = sha256(&bytes);
    if bytes.contains(&0) {
        return Content::Bytes { sha };
    }
    match String::from_utf8(bytes) {
        Ok(text) => Content::Text { sha, text },
        Err(error) => {
            // A few bad bytes show as � in viewers, so they're placed so too.
            let bytes = error.into_bytes();
            let text = String::from_utf8_lossy(&bytes).into_owned();
            Content::Text { sha, text }
        }
    }
}

/// `file` as threads are placed on it: read here, or as last read on its
/// computer (Away when it hasn't been since Claktory started).
fn read_at(state: &State, file: &FileAt) -> Content {
    if file.is_here() {
        return read(Path::new(&file.path));
    }
    guard(&state.there).iter().find(|(kept, _)| kept == file).map_or(Content::Away, |(_, content)| content.clone())
}

/// Reads `file` on its computer now, for threads to be placed on: kept for
/// `read_at`, unless it's Away. Never with the database held. Blocks.
fn fetch(factory: &Factory, file: &FileAt) -> Content {
    if file.is_here() {
        return read(Path::new(&file.path));
    }
    let content = match crate::computers::files::whole_there(factory, &file.computer, &file.path, TEXT_LIMIT) {
        Err(_) => return Content::Away,
        Ok(None) => Content::Gone,
        Ok(Some(whole)) => match whole.data {
            Some(bytes) => of_bytes(bytes),
            None => Content::Bytes { sha: whole.sha },
        },
    };
    keep_there(&factory.annotations, file, content.clone());
    content
}

fn keep_there(state: &State, file: &FileAt, content: Content) {
    let mut there = guard(&state.there);
    there.retain(|(kept, _)| kept != file);
    if there.len() >= THERE_KEPT {
        there.remove(0);
    }
    there.push((file.clone(), content));
}

fn is_markdown(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown")
}

/// `path` as threads and ink layers keep it: "~" expanded, links resolved.
pub(crate) fn absolute(path: &str) -> Result<String, RequestError> {
    let path = path.trim();
    if path.is_empty() {
        return Err(RequestError::Empty("path"));
    }
    let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    let expanded = match path {
        "~" => home,
        _ => path.strip_prefix("~/").map_or_else(|| PathBuf::from(path), |rest| home.join(rest)),
    };
    if !expanded.is_absolute() {
        return Err(RequestError::RelativePath(path.to_owned()));
    }
    Ok(resolved(expanded).display().to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Text,
    Markdown,
    Image,
    Video,
    /// A region on a PDF's page.
    Pdf,
}

impl Kind {
    fn parse(kind: &str) -> Result<Kind, RequestError> {
        match kind {
            "text" => Ok(Kind::Text),
            "markdown" => Ok(Kind::Markdown),
            "image" => Ok(Kind::Image),
            "video" => Ok(Kind::Video),
            "pdf" => Ok(Kind::Pdf),
            other => {
                Err(RequestError::Comments(format!("kind is \"text\", \"markdown\", \"image\", \"video\" or \"pdf\"; got \"{other}\"")))
            }
        }
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Markdown => "markdown",
            Kind::Image => "image",
            Kind::Video => "video",
            Kind::Pdf => "pdf",
        }
    }

    fn is_text(self) -> bool {
        matches!(self, Kind::Text | Kind::Markdown)
    }

    fn space(self) -> Space {
        if self == Kind::Markdown { Space::Rendered } else { Space::Source }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
struct QuoteJson {
    exact: String,
    #[serde(default)]
    prefix: String,
    #[serde(default)]
    suffix: String,
}

impl QuoteJson {
    fn of(quote: &Quote) -> QuoteJson {
        QuoteJson { exact: anchor::string(&quote.exact), prefix: anchor::string(&quote.prefix), suffix: anchor::string(&quote.suffix) }
    }

    fn quote(&self) -> Quote {
        Quote::new(&self.exact, &self.prefix, &self.suffix)
    }
}

/// A thread as kept.
#[derive(Clone, Debug)]
struct Thread {
    id: i64,
    agent: String,
    path: String,
    kind: Kind,
    version: String,
    range: Option<Range<usize>>,
    quote: QuoteJson,
    selectors: String,
    resolved: bool,
    anchor: v1::AnchorState,
    original: String,
    created: i64,
    updated: i64,
    suggestion: Option<Suggestion>,
    /// The computer its file is on; empty for this one.
    computer: String,
    /// Who resolved it: an agent's id, '' for the person.
    resolved_by: String,
    /// When it was resolved; 0 while open, or resolved before it was kept.
    resolved_at: i64,
    reopened_at: i64,
}

/// A replacement proposed for a thread's text.
#[derive(Clone, Debug)]
struct Suggestion {
    replacement: String,
    /// An agent's id; empty for the person.
    by: String,
    decision: v1::SuggestionDecision,
}

const THREAD_COLUMNS: &str = "id, agent, path, kind, version, range_start, range_end, quote, selectors, status, anchor, original, created, updated, suggestion, suggested_by, decision, computer, resolved_by, resolved_at, reopened_at";

fn anchor_name(anchor: v1::AnchorState) -> &'static str {
    match anchor {
        v1::AnchorState::Moved => "moved",
        v1::AnchorState::Detached => "detached",
        v1::AnchorState::Outdated => "outdated",
        v1::AnchorState::Anchored | v1::AnchorState::Unspecified => "anchored",
    }
}

fn anchor_of(name: &str) -> v1::AnchorState {
    match name {
        "moved" => v1::AnchorState::Moved,
        "detached" => v1::AnchorState::Detached,
        "outdated" => v1::AnchorState::Outdated,
        _ => v1::AnchorState::Anchored,
    }
}

impl Thread {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Thread> {
        let start: Option<i64> = row.get(5)?;
        let end: Option<i64> = row.get(6)?;
        let quote: String = row.get(7)?;
        let kind: String = row.get(3)?;
        let status: String = row.get(9)?;
        let anchor: String = row.get(10)?;
        Ok(Thread {
            id: row.get(0)?,
            agent: row.get(1)?,
            path: row.get(2)?,
            kind: Kind::parse(&kind).unwrap_or(Kind::Text),
            version: row.get(4)?,
            range: start.zip(end).map(|(start, end)| start.max(0) as usize..end.max(start).max(0) as usize),
            quote: serde_json::from_str(&quote).unwrap_or_default(),
            selectors: row.get(8)?,
            resolved: status == "resolved",
            anchor: anchor_of(&anchor),
            original: row.get(11)?,
            created: row.get(12)?,
            updated: row.get(13)?,
            suggestion: row.get::<_, Option<String>>(14)?.map(|replacement| Suggestion {
                replacement,
                by: row.get::<_, Option<String>>(15).ok().flatten().unwrap_or_default(),
                decision: match row.get::<_, Option<String>>(16).ok().flatten().as_deref() {
                    Some("accepted") => v1::SuggestionDecision::Accepted,
                    Some("rejected") => v1::SuggestionDecision::Rejected,
                    _ => v1::SuggestionDecision::Unspecified,
                },
            }),
            computer: row.get(17)?,
            resolved_by: row.get(18)?,
            resolved_at: row.get(19)?,
            reopened_at: row.get(20)?,
        })
    }

    fn file(&self) -> FileAt {
        FileAt { computer: self.computer.clone(), path: self.path.clone() }
    }

    fn name(&self) -> String {
        format!("t-{}", self.id)
    }

    fn is_text(&self) -> bool {
        self.kind.is_text()
    }
}

#[derive(Clone, Debug)]
struct Comment {
    id: i64,
    thread: i64,
    author: String,
    body: String,
    created: i64,
    edited: Option<i64>,
    draft: bool,
    resolves: bool,
    unseen: bool,
}

impl Comment {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Comment> {
        Ok(Comment {
            id: row.get(0)?,
            thread: row.get(1)?,
            author: row.get(2)?,
            body: row.get(3)?,
            created: row.get(4)?,
            edited: row.get(5)?,
            draft: row.get::<_, i64>(6)? != 0,
            resolves: row.get::<_, i64>(7)? != 0,
            unseen: row.get::<_, i64>(8)? != 0,
        })
    }

    fn to_proto(&self, ink: Option<v1::InkItem>) -> v1::ThreadComment {
        v1::ThreadComment {
            id: format!("c-{}", self.id),
            author_agent_id: self.author.clone(),
            body: self.body.clone(),
            created_ms: self.created,
            edited_ms: self.edited.unwrap_or(0),
            draft: self.draft,
            ink,
            resolves: self.resolves,
            unseen: self.unseen,
        }
    }
}

const COMMENT_COLUMNS: &str = "id, thread, author, body, created, edited, draft, resolves, unseen";

/// Resolves thread `id`, by `by` (an agent's id, '' for the person), now.
fn resolve(db: &Connection, id: i64, by: &str) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE threads SET status = 'resolved', resolved_by = ?2, resolved_at = ?3, reopened_at = 0 WHERE id = ?1",
        params![id, by, now_ms()],
    )?;
    Ok(())
}

/// The person reopens thread `id`, now.
fn reopen(db: &Connection, id: i64) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE threads SET status = 'open', resolved_by = '', resolved_at = 0, reopened_at = ?2 WHERE id = ?1",
        params![id, now_ms()],
    )?;
    Ok(())
}

/// "t-41" (or "41") as a thread's row id.
fn thread_number(id: &str) -> Option<i64> {
    let id = id.trim();
    id.strip_prefix("t-").unwrap_or(id).parse().ok()
}

fn comment_number(id: &str) -> Option<i64> {
    let id = id.trim();
    id.strip_prefix("c-").unwrap_or(id).parse().ok()
}

fn thread(db: &Connection, id: i64) -> rusqlite::Result<Option<Thread>> {
    db.query_row(&format!("SELECT {THREAD_COLUMNS} FROM threads WHERE id = ?1"), [id], Thread::read).optional()
}

fn threads_on(db: &Connection, file: &FileAt) -> rusqlite::Result<Vec<Thread>> {
    crate::store::query(
        db,
        &format!("SELECT {THREAD_COLUMNS} FROM threads WHERE path = ?1 AND computer = ?2 ORDER BY id"),
        [&file.path, &file.computer],
        Thread::read,
    )
}

fn comments_of(db: &Connection, thread: i64) -> rusqlite::Result<Vec<Comment>> {
    crate::store::query(
        db,
        &format!("SELECT {COMMENT_COLUMNS} FROM thread_comments WHERE thread = ?1 ORDER BY id"),
        [thread],
        Comment::read,
    )
}

fn has_threads(db: &Connection, file: &FileAt) -> rusqlite::Result<bool> {
    db.query_row("SELECT EXISTS (SELECT 1 FROM threads WHERE path = ?1 AND computer = ?2)", [&file.path, &file.computer], |row| row.get(0))
}

fn snapshot(db: &Connection, file: &FileAt) -> rusqlite::Result<Option<(String, String)>> {
    if file.is_here() {
        return db.query_row("SELECT sha, text FROM thread_files WHERE path = ?1", [&file.path], crate::store::row2).optional();
    }
    db.query_row(
        "SELECT sha, text FROM thread_files_there WHERE computer = ?1 AND path = ?2",
        [&file.computer, &file.path],
        crate::store::row2,
    )
    .optional()
}

fn save_snapshot(db: &Connection, file: &FileAt, sha: &str, text: &str) -> rusqlite::Result<()> {
    if file.is_here() {
        db.execute(
            "INSERT INTO thread_files (path, sha, text) VALUES (?1, ?2, ?3) ON CONFLICT (path) DO UPDATE SET sha = excluded.sha, text = excluded.text",
            params![file.path, sha, text],
        )?;
    } else {
        db.execute(
            "INSERT INTO thread_files_there (computer, path, sha, text) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (computer, path) DO UPDATE SET sha = excluded.sha, text = excluded.text",
            params![file.computer, file.path, sha, text],
        )?;
    }
    Ok(())
}

fn forget_snapshot(db: &Connection, file: &FileAt) -> rusqlite::Result<()> {
    if file.is_here() {
        db.execute("DELETE FROM thread_files WHERE path = ?1", [&file.path])?;
    } else {
        db.execute("DELETE FROM thread_files_there WHERE computer = ?1 AND path = ?2", [&file.computer, &file.path])?;
    }
    Ok(())
}

fn save_place(db: &Connection, thread: &Thread) -> rusqlite::Result<()> {
    let (start, end) = thread.range.clone().map_or((None, None), |range| (Some(range.start as i64), Some(range.end as i64)));
    db.execute(
        "UPDATE threads SET version = ?2, range_start = ?3, range_end = ?4, quote = ?5, anchor = ?6, original = ?7 WHERE id = ?1",
        params![
            thread.id,
            thread.version,
            start,
            end,
            serde_json::to_string(&thread.quote).unwrap_or_default(),
            anchor_name(thread.anchor),
            thread.original
        ],
    )?;
    Ok(())
}

fn touch(db: &Connection, thread: i64) -> rusqlite::Result<()> {
    db.execute("UPDATE threads SET updated = ?2 WHERE id = ?1", params![thread, now_ms()])?;
    Ok(())
}

/// Places the file's threads on its text as it is now, if it changed since
/// they were placed. Returns its content, and whether any thread moved.
/// While its computer is away, they stay on the text they were placed on.
fn refresh(state: &State, db: &Connection, file: &FileAt) -> rusqlite::Result<(Content, bool)> {
    let path = file.path.as_str();
    let content = match read_at(state, file) {
        Content::Away => snapshot(db, file)?.map_or(Content::Away, |(sha, text)| Content::Text { sha, text }),
        content => content,
    };
    let threads = threads_on(db, file)?;
    let mut changed = false;
    if let Some(sha) = content.sha() {
        // An image's or video's thread is on the version it was made on:
        // outdated while the file is another, and anchored again when it's
        // the same once more (rewritten identically, or caught mid-write).
        for mut thread in threads.iter().filter(|thread| !thread.is_text()).cloned() {
            let anchor = if thread.version == sha { v1::AnchorState::Anchored } else { v1::AnchorState::Outdated };
            if thread.anchor != anchor {
                thread.anchor = anchor;
                save_place(db, &thread)?;
                changed = true;
            }
        }
    }
    let Content::Text { sha, text } = &content else { return Ok((content, changed)) };
    let texts: Vec<Thread> = threads.into_iter().filter(Thread::is_text).collect();
    if texts.is_empty() {
        forget_snapshot(db, file)?;
        return Ok((content, changed));
    }
    let Some((old_sha, old_text)) = snapshot(db, file)? else {
        save_snapshot(db, file, sha, text)?;
        return Ok((content, changed));
    };
    if old_sha == *sha {
        return Ok((content, changed));
    }
    let old = Doc::of(&old_text, path);
    let new = Doc::of(text, path);
    let mapping = Mapping::new(&old.source, &new.source);
    for mut thread in texts {
        let space = thread.kind.space();
        let quote = thread.quote.quote();
        match new.follow(&mapping, space, thread.range.as_ref(), &quote) {
            Some((range, _)) => {
                let now = new.quote(space, &range).unwrap_or(quote);
                thread.anchor =
                    if anchor::units(&thread.original) == now.exact { v1::AnchorState::Anchored } else { v1::AnchorState::Moved };
                thread.quote = QuoteJson::of(&now);
                thread.range = Some(range);
            }
            None => {
                thread.anchor = v1::AnchorState::Detached;
                thread.range = None;
            }
        }
        thread.version.clone_from(sha);
        save_place(db, &thread)?;
    }
    save_snapshot(db, file, sha, text)?;
    Ok((content, true))
}

fn text_anchor(text: &[u16], range: &Range<usize>, lines: Option<(usize, usize)>) -> v1::TextAnchor {
    let quote = Quote::of(text, range);
    let (first_line, last_line) = lines.unwrap_or((0, 0));
    v1::TextAnchor {
        start: range.start as i32,
        end: range.end as i32,
        exact: anchor::string(&quote.exact),
        prefix: anchor::string(&quote.prefix),
        suffix: anchor::string(&quote.suffix),
        first_line: first_line as i32,
        last_line: last_line as i32,
    }
}

fn selector(json: Value) -> v1::Selector {
    v1::Selector { json: json.to_string() }
}

/// A thread for clients, placed on `doc` (the file's text now, which its
/// place refers to; None when the file is gone).
fn to_proto(db: &Connection, thread: &Thread, doc: Option<&Doc>) -> rusqlite::Result<v1::Thread> {
    let mut inks = ink::of_thread(db, thread.id)?;
    let comments = comments_of(db, thread.id)?.iter().map(|comment| comment.to_proto(inks.remove(&comment.id))).collect();
    let mut proto = v1::Thread {
        id: thread.name(),
        agent_id: thread.agent.clone(),
        path: thread.path.clone(),
        computer_id: thread.computer.clone(),
        kind: thread.kind.name().to_owned(),
        version_sha256: thread.version.clone(),
        status: if thread.resolved { v1::ThreadStatus::Resolved } else { v1::ThreadStatus::Open }.into(),
        anchor: thread.anchor.into(),
        original_exact: thread.original.clone(),
        comments,
        created_ms: thread.created,
        updated_ms: thread.updated,
        suggestion: thread.suggestion.as_ref().map(|suggestion| v1::Suggestion {
            replacement: suggestion.replacement.clone(),
            author_agent_id: suggestion.by.clone(),
            decision: suggestion.decision.into(),
        }),
        resolved_by: if thread.resolved { thread.resolved_by.clone() } else { String::new() },
        resolved_ms: if thread.resolved { thread.resolved_at } else { 0 },
        reopened_ms: if thread.resolved { 0 } else { thread.reopened_at },
        ..v1::Thread::default()
    };
    if !thread.is_text() {
        let selectors: Vec<Value> = serde_json::from_str(&thread.selectors).unwrap_or_default();
        proto.selectors = selectors.into_iter().map(selector).collect();
        return Ok(proto);
    }
    let placed = doc.zip(thread.range.clone()).filter(|(doc, range)| range.end <= doc.source.len());
    let Some((doc, range)) = placed else {
        proto.anchor = v1::AnchorState::Detached.into();
        proto.selectors = vec![selector(
            json!({"type": "TextQuoteSelector", "exact": thread.quote.exact, "prefix": thread.quote.prefix, "suffix": thread.quote.suffix}),
        )];
        return Ok(proto);
    };
    proto.source = Some(text_anchor(&doc.source, &range, Some(doc.lines(&range))));
    if let Some(projection) = &doc.projection
        && let Some(rendered) = projection.shown_from(&range)
    {
        proto.rendered = Some(text_anchor(&projection.text, &rendered, None));
    }
    let space = thread.kind.space();
    let own = if space == Space::Rendered { proto.rendered.clone() } else { proto.source.clone() };
    if let Some(own) = own {
        proto.selectors = vec![
            selector(json!({"type": "TextQuoteSelector", "exact": own.exact, "prefix": own.prefix, "suffix": own.suffix})),
            selector(json!({"type": "TextPositionSelector", "start": own.start, "end": own.end})),
        ];
    }
    Ok(proto)
}

/// Every thread on a file, placed on its text as it is now.
fn list(state: &State, db: &Connection, file: &FileAt) -> rusqlite::Result<(v1::ThreadList, bool)> {
    let (content, changed) = refresh(state, db, file)?;
    let doc = match &content {
        Content::Text { text, .. } => Some(Doc::of(text, &file.path)),
        _ => None,
    };
    let threads = threads_on(db, file)?.iter().map(|thread| to_proto(db, thread, doc.as_ref())).collect::<rusqlite::Result<_>>()?;
    let list = v1::ThreadList {
        path: file.path.clone(),
        version_sha256: content.sha().unwrap_or_default().to_owned(),
        threads,
        computer_id: file.computer.clone(),
    };
    Ok((list, changed))
}

impl Factory {
    fn comments_lock(&self) -> MutexGuard<'_, ()> {
        guard(&self.annotations.work)
    }

    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn after_remote_suggestion_write_for_test(&self, after: impl FnOnce() + Send + 'static) {
        *guard(&self.annotations.after_remote_write) = Some(Box::new(after));
    }

    fn reserve_remote_decision(&self, id: &str) -> Result<Option<RemoteDecision<'_>>, RequestError> {
        let _work = self.comments_lock();
        let file = find_thread(&self.store.db(), id)?.file();
        if file.is_here() {
            return Ok(None);
        }
        let pending = &self.annotations.deciding_there;
        if !guard(pending).insert(file.clone()) {
            return Err(Self::remote_decision_pending());
        }
        Ok(Some(RemoteDecision { pending, file }))
    }

    fn remote_decision_pending() -> RequestError {
        RequestError::Comments("A change on this file is being decided on its computer. Wait for it to finish, then try again.".to_owned())
    }

    fn check_remote_decision(&self, file: &FileAt) -> Result<(), RequestError> {
        if !file.is_here() && guard(&self.annotations.deciding_there).contains(file) {
            return Err(Self::remote_decision_pending());
        }
        Ok(())
    }

    /// Tells every client of the threads on `file` as they are now.
    fn broadcast_threads(&self, db: &Connection, file: &FileAt) -> rusqlite::Result<()> {
        let (list, _) = list(&self.annotations, db, file)?;
        self.send(Body::ThreadList(list));
        Ok(())
    }

    /// Reads a file on another computer now, so its threads are placed on
    /// it as it is: an error saying so while that computer can't answer.
    /// Never with the database held. Blocks.
    fn read_there_now(&self, file: &FileAt, access: CommentAccess) -> Result<(), RequestError> {
        if file.is_here() || !matches!(fetch(self, file), Content::Away) {
            return Ok(());
        }
        let name = self.computers.computer(self, &file.computer).map_or_else(|| file.computer.clone(), |there| there.name);
        let action = match access {
            CommentAccess::Read => "be read",
            CommentAccess::Change => "change",
        };
        Err(RequestError::Comments(format!("{name} is offline, so its files' comments can't {action} now. Try again once it's back online.")))
    }

    /// ListThreads.
    pub(crate) fn list_threads(&self, request: &v1::ListThreads) -> Result<v1::ThreadList, RequestError> {
        let file = FileAt::named(&request.computer_id, &request.path)?;
        self.read_there_now(&file, CommentAccess::Read)?;
        let _work = self.comments_lock();
        let db = self.store.db();
        let (list, changed) = list(&self.annotations, &db, &file)?;
        if changed {
            self.send(Body::ThreadList(list.clone()));
        }
        Ok(list)
    }

    /// CreateThread: the person starts a thread.
    pub(crate) fn create_thread(self: &Arc<Self>, request: &v1::CreateThread) -> Result<v1::Thread, RequestError> {
        self.known_agent(&request.agent_id)?;
        let body = request.body.trim();
        // A suggested change or ink needs no words: its comment may be empty.
        if body.is_empty() && request.suggestion.is_none() && request.ink.is_none() {
            return Err(RequestError::Empty("body"));
        }
        let kind = Kind::parse(&request.kind)?;
        if request.suggestion.is_some() && !kind.is_text() {
            return Err(RequestError::Comments("Changes can be suggested only for text.".to_owned()));
        }
        let file = FileAt::named(&request.computer_id, &request.path)?;
        if !file.is_here() && request.ink.is_some() {
            return Err(RequestError::Comments(NO_INK_THERE.to_owned()));
        }
        self.read_there_now(&file, CommentAccess::Change)?;
        let path = file.path.clone();
        let (thread, comment) = {
            let _work = self.comments_lock();
            let db = self.store.db();
            let now = now_ms();
            let place = place(&self.annotations, &db, &file, kind, &request.version_sha256, &request.selectors)?;
            let ink =
                request.ink.as_ref().map(|item| ink::check(&self.home, &db, &path, &place.version, kind.is_text(), item)).transpose()?;
            let (start, end) = place.range.clone().map_or((None, None), |range| (Some(range.start as i64), Some(range.end as i64)));
            db.execute(
                "INSERT INTO threads (agent, path, kind, version, range_start, range_end, quote, selectors, status, anchor, original, created, updated, computer)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'open', ?9, ?10, ?11, ?11, ?12)",
                params![
                    request.agent_id,
                    path,
                    kind.name(),
                    place.version,
                    start,
                    end,
                    serde_json::to_string(&place.quote).unwrap_or_default(),
                    place.selectors,
                    anchor_name(place.anchor),
                    place.quote.exact,
                    now,
                    file.computer
                ],
            )?;
            let thread = db.last_insert_rowid();
            if let Some(suggestion) = &request.suggestion {
                db.execute(
                    "UPDATE threads SET suggestion = ?2, suggested_by = '', decision = '' WHERE id = ?1",
                    params![thread, suggestion],
                )?;
            }
            db.execute(
                "INSERT INTO thread_comments (thread, author, body, created, draft) VALUES (?1, '', ?2, ?3, ?4)",
                params![thread, body, now, !request.send_now],
            )?;
            let comment = db.last_insert_rowid();
            if let Some(item) = &ink {
                ink::insert(&db, comment, thread, item)?;
            }
            let (list, _) = list(&self.annotations, &db, &file)?;
            self.send(Body::ThreadList(list.clone()));
            let made = list.threads.into_iter().find(|made| made.id == format!("t-{thread}"));
            (made.unwrap_or_default(), comment)
        };
        if request.send_now {
            self.send_comments_now(&request.agent_id, &[comment])?;
        }
        Ok(thread)
    }

    /// ReattachThread: the person puts a thread on new text (or a region).
    pub(crate) fn reattach_thread(&self, request: &v1::ReattachThread) -> Result<(), RequestError> {
        let kind = Kind::parse(&request.kind)?;
        let file = find_thread(&self.store.db(), &request.thread_id)?.file();
        self.check_remote_decision(&file)?;
        self.read_there_now(&file, CommentAccess::Change)?;
        let _work = self.comments_lock();
        self.check_remote_decision(&file)?;
        let db = self.store.db();
        let mut thread = find_thread(&db, &request.thread_id)?;
        let place = place(&self.annotations, &db, &thread.file(), kind, &request.version_sha256, &request.selectors)?;
        thread.kind = kind;
        thread.version = place.version;
        thread.range = place.range;
        thread.original.clone_from(&place.quote.exact);
        thread.quote = place.quote;
        thread.anchor = place.anchor;
        save_place(&db, &thread)?;
        db.execute("UPDATE threads SET kind = ?2, selectors = ?3 WHERE id = ?1", params![thread.id, kind.name(), place.selectors])?;
        touch(&db, thread.id)?;
        self.broadcast_threads(&db, &thread.file())?;
        Ok(())
    }

    /// ReplyThread: the person replies (and so reopens it).
    pub(crate) fn reply_thread(self: &Arc<Self>, request: &v1::ReplyThread) -> Result<(), RequestError> {
        let body = request.body.trim();
        if body.is_empty() && request.ink.is_none() {
            return Err(RequestError::Empty("body"));
        }
        let (agent, comment) = {
            let _work = self.comments_lock();
            let db = self.store.db();
            let thread = find_thread(&db, &request.thread_id)?;
            if !thread.computer.is_empty() && request.ink.is_some() {
                return Err(RequestError::Comments(NO_INK_THERE.to_owned()));
            }
            // A second review item on the thread: on the version it's on.
            let ink = request
                .ink
                .as_ref()
                .map(|item| ink::check(&self.home, &db, &thread.path, &thread.version, thread.is_text(), item))
                .transpose()?;
            db.execute(
                "INSERT INTO thread_comments (thread, author, body, created, draft) VALUES (?1, '', ?2, ?3, ?4)",
                params![thread.id, body, now_ms(), !request.send_now],
            )?;
            let comment = db.last_insert_rowid();
            if let Some(item) = &ink {
                ink::insert(&db, comment, thread.id, item)?;
            }
            if thread.resolved {
                reopen(&db, thread.id)?;
            }
            touch(&db, thread.id)?;
            self.broadcast_threads(&db, &thread.file())?;
            (thread.agent, comment)
        };
        if request.send_now {
            self.send_comments_now(&agent, &[comment])?;
        }
        Ok(())
    }

    /// One of the person's comments, and its thread.
    fn own_comment(db: &Connection, id: &str) -> Result<(Comment, Thread), RequestError> {
        let unknown = || RequestError::UnknownComment(id.to_owned());
        let number = comment_number(id).ok_or_else(unknown)?;
        let comment = db
            .query_row(&format!("SELECT {COMMENT_COLUMNS} FROM thread_comments WHERE id = ?1"), [number], Comment::read)
            .optional()?
            .ok_or_else(unknown)?;
        if !comment.author.is_empty() {
            return Err(RequestError::Comments("Only your own comments can be changed.".to_owned()));
        }
        let thread = thread(db, comment.thread)?.ok_or_else(unknown)?;
        Ok((comment, thread))
    }

    /// EditComment.
    pub(crate) fn edit_comment(&self, request: &v1::EditComment) -> Result<(), RequestError> {
        let body = request.body.trim();
        let _work = self.comments_lock();
        let db = self.store.db();
        let (comment, thread) = Self::own_comment(&db, &request.comment_id)?;
        // Ink says something without words.
        if body.is_empty() && ink::of_comment(&db, comment.id)?.is_none() {
            return Err(RequestError::Empty("body"));
        }
        db.execute("UPDATE thread_comments SET body = ?2, edited = ?3 WHERE id = ?1", params![comment.id, body, now_ms()])?;
        touch(&db, thread.id)?;
        self.broadcast_threads(&db, &thread.file())?;
        Ok(())
    }

    /// DeleteComment: a thread left with none goes too.
    pub(crate) fn delete_comment(&self, request: &v1::DeleteComment) -> Result<(), RequestError> {
        let _work = self.comments_lock();
        let db = self.store.db();
        let (comment, thread) = Self::own_comment(&db, &request.comment_id)?;
        self.check_remote_decision(&thread.file())?;
        db.execute("DELETE FROM thread_comments WHERE id = ?1", [comment.id])?;
        ink::forget(&db, comment.id)?;
        if comments_of(&db, thread.id)?.is_empty() {
            db.execute("DELETE FROM threads WHERE id = ?1", [thread.id])?;
        } else {
            touch(&db, thread.id)?;
        }
        self.broadcast_threads(&db, &thread.file())?;
        Ok(())
    }

    /// SetThreadStatus.
    pub(crate) fn set_thread_status(&self, request: &v1::SetThreadStatus) -> Result<(), RequestError> {
        let _work = self.comments_lock();
        let db = self.store.db();
        let thread = find_thread(&db, &request.thread_id)?;
        match (request.resolved, thread.resolved) {
            (true, false) => resolve(&db, thread.id, "")?,
            (false, true) => reopen(&db, thread.id)?,
            _ => {}
        }
        touch(&db, thread.id)?;
        self.broadcast_threads(&db, &thread.file())?;
        Ok(())
    }

    /// SeeThreadComments: the person has seen these comments, on whichever
    /// device, so none of them shows as new anywhere.
    pub(crate) fn see_thread_comments(&self, request: &v1::SeeThreadComments) -> Result<(), RequestError> {
        let _work = self.comments_lock();
        let db = self.store.db();
        let mut files = std::collections::BTreeSet::new();
        for id in request.comment_ids.iter().filter_map(|id| comment_number(id)) {
            let seen: Option<(String, String)> = db
                .query_row(
                    "UPDATE thread_comments SET unseen = 0 WHERE id = ?1 AND unseen = 1
                     RETURNING (SELECT computer FROM threads WHERE threads.id = thread_comments.thread),
                               (SELECT path FROM threads WHERE threads.id = thread_comments.thread)",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            files.extend(seen);
        }
        for (computer, path) in files {
            self.broadcast_threads(&db, &FileAt { computer, path })?;
        }
        Ok(())
    }

    /// ReaddressThread.
    pub(crate) fn readdress_thread(&self, request: &v1::ReaddressThread) -> Result<(), RequestError> {
        self.known_agent(&request.agent_id)?;
        let _work = self.comments_lock();
        let db = self.store.db();
        let thread = find_thread(&db, &request.thread_id)?;
        db.execute("UPDATE threads SET agent = ?2 WHERE id = ?1", params![thread.id, request.agent_id])?;
        touch(&db, thread.id)?;
        self.broadcast_threads(&db, &thread.file())?;
        Ok(())
    }

    /// DecideSuggestion: the person accepts a suggested change (Claktory
    /// makes it in the file) or rejects it; either resolves the thread.
    /// The person's comment reaches the agent told, as theirs.
    pub(crate) fn decide_suggestion(self: &Arc<Self>, request: &v1::DecideSuggestion) -> Result<(), RequestError> {
        let comment = crate::decisions::comment(&request.comment)?;
        // A reply: a reply on the thread, sent now; the
        // suggestion stays open, neither accepted nor rejected.
        if request.reply {
            if comment.is_empty() {
                return Err(RequestError::Comments("Write a reply, or accept or reject the change.".to_owned()));
            }
            {
                let _work = self.comments_lock();
                let db = self.store.db();
                let found = find_thread(&db, &request.thread_id)?;
                let Some(suggestion) = found.suggestion else {
                    return Err(RequestError::Comments("This comment doesn't suggest a change.".to_owned()));
                };
                if suggestion.decision != v1::SuggestionDecision::Unspecified {
                    return Err(RequestError::Comments("This change was already accepted or rejected.".to_owned()));
                }
            }
            let reply = v1::ReplyThread { thread_id: request.thread_id.clone(), body: comment.to_owned(), send_now: true, ink: None };
            return self.reply_thread(&reply);
        }
        let person = self.person_capitalized();
        let pending = self.reserve_remote_decision(&request.thread_id)?;
        let made_there = pending
            .as_ref()
            .filter(|_| request.accept)
            .map(|decision| self.change_there(&decision.file, &request.thread_id))
            .transpose()?;
        let tell = {
            let _work = self.comments_lock();
            let db = self.store.db();
            let found = find_thread(&db, &request.thread_id)?;
            let Some(suggestion) = found.suggestion.clone() else {
                return Err(RequestError::Comments("This comment doesn't suggest a change.".to_owned()));
            };
            if suggestion.decision != v1::SuggestionDecision::Unspecified {
                return Err(RequestError::Comments("This change was already accepted or rejected.".to_owned()));
            }
            let (content, _) = refresh(&self.annotations, &db, &found.file())?;
            let thread = thread(&db, found.id)?.unwrap_or(found);
            let before = match made_there {
                Some(made) => {
                    keep_there(&self.annotations, &thread.file(), Content::Text { sha: made.sha, text: made.text.clone() });
                    self.changed(&db, &thread, &made.text, made.range)?;
                    made.before
                }
                None => {
                    if request.accept {
                        self.make_change(&db, &thread, content, &suggestion.replacement)?;
                    }
                    thread.quote.exact.clone()
                }
            };
            let sent = comments_of(&db, thread.id)?.iter().any(|comment| !comment.draft);
            let decision = if request.accept { "accepted" } else { "rejected" };
            db.execute("UPDATE threads SET decision = ?2, status = 'resolved' WHERE id = ?1", params![thread.id, decision])?;
            // Its unsent comments are kept with it, never sent: the change
            // is decided, so they'd only tell the agent of it as if new.
            db.execute("UPDATE thread_comments SET draft = 0 WHERE thread = ?1 AND draft = 1", [thread.id])?;
            touch(&db, thread.id)?;
            self.broadcast_threads(&db, &thread.file())?;
            drop(db);
            // As the agent that hears of it reads it.
            let reader = if suggestion.by.is_empty() { &thread.agent } else { &suggestion.by };
            let redactor = self.redaction_for(reader).current();
            let change = format!("“{}” → “{}”", shown(&redactor, &before), shown(&redactor, &suggestion.replacement));
            let file = file_name(&thread.path);
            match (suggestion.by.is_empty(), request.accept) {
                // The agent's suggestion: it hears what became of it.
                (false, true) => Some((
                    suggestion.by.clone(),
                    format!("{person} accepted your suggested change {} on {file}.", thread.name()),
                    format!("{change}\nThe file has it now: {}", thread.path),
                )),
                (false, false) => Some((
                    suggestion.by.clone(),
                    format!("{person} rejected your suggested change {} on {file}.", thread.name()),
                    format!("{change}\nThe file is as it was: {}", thread.path),
                )),
                // Their own, already sent: the agent mustn't make it again.
                (true, true) if sent => Some((
                    thread.agent.clone(),
                    format!("{person} made the change they suggested in {} on {file} themselves.", thread.name()),
                    format!("{change}\nThe file has it now: {}", thread.path),
                )),
                // Their own otherwise: the agent it's for hears only their comment.
                (true, accept) if !comment.is_empty() && !thread.agent.is_empty() => Some((
                    thread.agent.clone(),
                    format!("{person} {decision} the change they suggested in {} on {file}.", thread.name()),
                    if accept { format!("{change}\nThe file has it now: {}", thread.path) } else { change.clone() },
                )),
                _ => None,
            }
        };
        drop(pending);
        if let Some((agent, summary, details)) = tell
            && self.lock().config.agent(&agent).is_some()
        {
            let text = format!("{summary}\n{details}{}", crate::decisions::note(&person, comment));
            let event = host_event(summary);
            self.deliver_event(&agent, text, event);
        }
        Ok(())
    }

    /// Replaces a thread's text in its file with `replacement`, if the text
    /// is still the one it was made on; the thread then holds the new text.
    fn make_change(&self, db: &Connection, thread: &Thread, content: Content, replacement: &str) -> Result<(), RequestError> {
        let (new, range) = changed_text(thread, content, replacement)?;
        write_atomic(Path::new(&thread.path), &new)?;
        self.changed(db, thread, &new, range)
    }

    /// Makes a thread's suggested change in its file on another computer,
    /// if it's still undecided and its text is the one it was made on: the
    /// file's new text and where the change is in it. The worker writes it
    /// only over the version it was made from.
    fn change_there(&self, file: &FileAt, id: &str) -> Result<RemoteChange, RequestError> {
        self.read_there_now(file, CommentAccess::Change)?;
        let (agent, sha, text, range, before) = {
            let _work = self.comments_lock();
            let db = self.store.db();
            let (content, _) = refresh(&self.annotations, &db, file)?;
            let thread = find_thread(&db, id)?;
            let Some(suggestion) =
                thread.suggestion.as_ref().filter(|suggestion| suggestion.decision == v1::SuggestionDecision::Unspecified)
            else {
                return Err(RequestError::Comments("This change was already accepted or rejected.".to_owned()));
            };
            let Content::Text { sha, .. } = &content else { return Err(RequestError::Comments(SUGGESTION_CHANGED.to_owned())) };
            let sha = sha.clone();
            let (text, range) = changed_text(&thread, content, &suggestion.replacement)?;
            (thread.agent, sha, text, range, thread.quote.exact)
        };
        let sha =
            crate::computers::files::write_there(self, &agent, &file.computer, &file.path, &sha, &text).map_err(|error| {
                match error.as_str() {
                    "changed" => RequestError::Comments(SUGGESTION_CHANGED.to_owned()),
                    _ => RequestError::Comments(error),
                }
            })?;
        #[cfg(feature = "test-hooks")]
        {
            let after = guard(&self.annotations.after_remote_write).take();
            if let Some(after) = after {
                after();
            }
        }
        Ok(RemoteChange { sha, text, range, before })
    }

    /// A thread's file now holds `new`, with its change at `range`: the
    /// other threads follow the change, this one is on the new text, and
    /// clients hear of it.
    fn changed(&self, db: &Connection, thread: &Thread, new: &str, range: Range<usize>) -> Result<(), RequestError> {
        let file = thread.file();
        refresh(&self.annotations, db, &file)?;
        let mut placed = self::thread(db, thread.id)?.unwrap_or_else(|| thread.clone());
        let doc = Doc::of(new, &thread.path);
        match doc.quote(placed.kind.space(), &range) {
            Some(quote) => {
                placed.original = anchor::string(&quote.exact);
                placed.quote = QuoteJson::of(&quote);
                placed.range = Some(range);
                placed.anchor = v1::AnchorState::Anchored;
            }
            // Deleted: nothing left to show it on.
            None => {
                placed.range = None;
                placed.anchor = v1::AnchorState::Detached;
            }
        }
        save_place(db, &placed)?;
        let sha = sha256(new.as_bytes());
        // A file there is checked again at the next look, by its stamp.
        guard(&self.annotations.seen).entry(file.clone()).and_modify(|seen| {
            seen.stamp = if file.is_here() { stamp(Path::new(&thread.path)) } else { None };
            seen.sha.clone_from(&sha);
        });
        self.send(Body::FileChanged(v1::FileChanged {
            path: thread.path.clone(),
            sha256: sha,
            by_agent_id: String::new(),
            computer_id: file.computer.clone(),
        }));
        Ok(())
    }

    /// SendComments: the person's drafts on a file (or every file, or only
    /// some threads) to the agent they're addressed to. A repeated
    /// client_batch_id sends nothing.
    pub(crate) fn send_comments(self: &Arc<Self>, request: &v1::SendComments) -> Result<(), RequestError> {
        self.known_agent(&request.agent_id)?;
        let batch = ink::batch_id(&request.client_batch_id)?;
        let file = if request.path.trim().is_empty() { None } else { Some(FileAt::named(&request.computer_id, &request.path)?) };
        let (path, computer) = file.map_or((None, String::new()), |file| (Some(file.path), file.computer));
        let _sending = guard(&self.annotations.sending);
        let drafts: Vec<i64> = {
            let db = self.store.db();
            if let Some(batch) = batch
                && ink::sent(&db, batch)?
            {
                return Ok(());
            }
            let mut only = BTreeSet::new();
            for id in &request.thread_ids {
                let thread = find_thread(&db, id)?;
                if thread.agent != request.agent_id {
                    return Err(RequestError::Comments("That comment is for another agent.".to_owned()));
                }
                only.insert(thread.id);
            }
            let mut statement = db.prepare(
                "SELECT c.id, c.thread FROM thread_comments c JOIN threads t ON t.id = c.thread
                 WHERE c.draft = 1 AND t.agent = ?1 AND (?2 IS NULL OR (t.path = ?2 AND t.computer = ?3)) ORDER BY c.id",
            )?;
            let rows = statement.query_map(params![request.agent_id, path, computer], crate::store::row2::<i64, i64>)?;
            let rows: Vec<(i64, i64)> = rows.collect::<rusqlite::Result<_>>()?;
            rows.into_iter().filter(|(_, thread)| only.is_empty() || only.contains(thread)).map(|(comment, _)| comment).collect()
        };
        if drafts.is_empty() {
            return Err(RequestError::Comments("There are no comments to send.".to_owned()));
        }
        self.send_comments_now(&request.agent_id, &drafts)?;
        if let Some(batch) = batch {
            ink::record(&self.store.db(), batch, &request.agent_id, &drafts)?;
        }
        Ok(())
    }

    /// Gives `agent` the person's comments `ids` as one event, and marks
    /// them sent. Their ink is published to the agent now, and only now.
    fn send_comments_now(self: &Arc<Self>, agent: &str, ids: &[i64]) -> Result<(), RequestError> {
        let (person, tools) = {
            let inner = self.lock();
            let Some(config) = inner.config.agent(agent) else { return Err(RequestError::UnknownAgent(agent.to_owned())) };
            (inner.config.person_capitalized().to_owned(), crate::extensions::enabled(config, crate::extensions::comments::ID))
        };
        let sight = ink::sight(self, agent);
        // Files on other computers read there first, so the agent hears
        // where each comment is now (as last read there, while offline).
        let there: BTreeSet<FileAt> = {
            let db = self.store.db();
            let mut files = BTreeSet::new();
            for id in ids {
                let thread = db
                    .query_row("SELECT thread FROM thread_comments WHERE id = ?1", [id], |row| row.get::<_, i64>(0))
                    .optional()?
                    .map(|number| thread(&db, number))
                    .transpose()?
                    .flatten();
                files.extend(thread.map(|thread| thread.file()).filter(|file| !file.is_here()));
            }
            files
        };
        for file in &there {
            fetch(self, file);
        }
        let redactor = self.redaction_for(agent).current();
        let (text, summary) = {
            let _work = self.comments_lock();
            let db = self.store.db();
            let mut by_thread: BTreeMap<i64, Vec<Comment>> = BTreeMap::new();
            for id in ids {
                let comment = db.query_row(&format!("SELECT {COMMENT_COLUMNS} FROM thread_comments WHERE id = ?1"), [id], Comment::read)?;
                by_thread.entry(comment.thread).or_default().push(comment);
            }
            let mut paths: BTreeSet<FileAt> = BTreeSet::new();
            let mut docs: HashMap<FileAt, Option<Doc>> = HashMap::new();
            let mut sections = Vec::new();
            let mut published: HashMap<i64, v1::InkItem> = HashMap::new();
            // The threads with review items, and the version the first is on.
            let mut inked: Vec<String> = Vec::new();
            let mut version = None;
            for (number, comments) in &by_thread {
                let Some(thread) = thread(&db, *number)? else { continue };
                let file = thread.file();
                if !docs.contains_key(&file) {
                    let (content, _) = refresh(&self.annotations, &db, &file)?;
                    let doc = match content {
                        Content::Text { text, .. } => Some(Doc::of(&text, &thread.path)),
                        _ => None,
                    };
                    docs.insert(file.clone(), doc);
                }
                let thread = self::thread(&db, *number)?.unwrap_or(thread);
                let on = ink::On {
                    thread: &thread.name(),
                    path: &thread.path,
                    kind: thread.kind.name(),
                    selectors: if thread.is_text() {
                        json!([{"type": "TextQuoteSelector", "exact": thread.quote.exact, "prefix": thread.quote.prefix, "suffix": thread.quote.suffix}])
                    } else {
                        serde_json::from_str(&thread.selectors).unwrap_or_default()
                    },
                    quote: if thread.is_text() { &thread.quote.exact } else { "" },
                };
                for comment in comments {
                    if let Some(item) = ink::publish(&self.home, &db, agent, &on, comment.id, &comment.body)? {
                        published.insert(comment.id, item);
                        if !inked.contains(&thread.name()) {
                            inked.push(thread.name());
                        }
                        version.get_or_insert_with(|| thread.version.clone());
                    }
                }
                let first = comments_of(&db, thread.id)?.first().map(|comment| comment.id);
                sections.push(event_section(
                    &redactor,
                    &thread,
                    docs.get(&file).and_then(Option::as_ref),
                    comments,
                    first,
                    &published,
                ));
                paths.insert(file);
            }
            for id in ids {
                db.execute("UPDATE thread_comments SET draft = 0 WHERE id = ?1", [id])?;
            }
            for file in &paths {
                self.broadcast_threads(&db, file)?;
            }
            let count = ids.len();
            let names: Vec<String> = paths.iter().map(|file| file_name(&file.path)).collect();
            let place = match names.as_slice() {
                [one] => one.clone(),
                many => format!("{} files", many.len()),
            };
            let items = published.len();
            let version = match (names.len(), version) {
                (1, Some(version)) if items > 0 => format!(" (version {})", version.get(..8).unwrap_or(&version)),
                _ => String::new(),
            };
            let summary = match (items, count - items) {
                (0, 1) => format!("{person} commented on {place}."),
                (0, _) => format!("{person} left {count} comments on {place}."),
                (items, 0) => format!("{person} sent {} on {place}{version}.", counted(items, "review item")),
                (items, plain) => {
                    format!("{person} sent {} and {} on {place}{version}.", counted(items, "review item"), counted(plain, "comment"))
                }
            };
            let mut text = format!("{summary}\n");
            for section in sections {
                text.push('\n');
                text.push_str(&section);
            }
            if items > 0 {
                text.push('\n');
                text.push_str(&ink::closing(sight, &inked, tools));
            } else if tools {
                text.push_str("\nAnswer on a thread with comments_reply and its id, and close it with comments_resolve once it's dealt with. Edit the file with your usual tools: the comments stay with their text.");
            }
            (text, summary)
        };
        let event = host_event(summary);
        self.deliver_event(agent, text, event);
        Ok(())
    }
}

/// A thread's file with its suggested change made, if the text is still
/// the one it was made on: the new text, and where the change is in it.
fn changed_text(thread: &Thread, content: Content, replacement: &str) -> Result<(String, Range<usize>), RequestError> {
    let changed = || RequestError::Comments(SUGGESTION_CHANGED.to_owned());
    let Content::Text { text, .. } = content else { return Err(changed()) };
    let source = anchor::units(&text);
    let range = match (&thread.range, thread.anchor) {
        (Some(range), v1::AnchorState::Anchored) if range.end <= source.len() => range.clone(),
        _ => return Err(changed()),
    };
    let added = anchor::units(replacement);
    let mut new = source[..range.start].to_vec();
    new.extend_from_slice(&added);
    new.extend_from_slice(&source[range.end..]);
    Ok((anchor::string(&new), range.start..range.start + added.len()))
}

/// "1 review item", "3 review items".
fn counted(count: usize, what: &str) -> String {
    if count == 1 { format!("1 {what}") } else { format!("{count} {what}s") }
}

/// Writes a file whole or not at all, keeping its permissions: from "/",
/// never through a link. A thread's path has none when it's made, so a
/// link found now is one an agent swapped in since, and is refused, as is
/// a file with another name.
fn write_atomic(path: &Path, text: &str) -> Result<(), RequestError> {
    let root = OwnFolder::new(path.ancestors().last().unwrap_or(path));
    let refused = |error: std::io::Error| match error.kind() {
        std::io::ErrorKind::InvalidInput => RequestError::Comments(
            "This file's path goes through a link to a folder agents can't change, so the suggestion wasn't applied.".to_owned(),
        ),
        _ => RequestError::from(error),
    };
    let file = root.open(path, How::Read).map_err(refused)?;
    #[cfg(unix)]
    let mode = Some(std::os::unix::fs::PermissionsExt::mode(&file.metadata()?.permissions()) & 0o7777);
    #[cfg(not(unix))]
    let mode = None;
    drop(file);
    root.replace(path, text.as_bytes(), mode).map_err(refused)
}

/// `path` with its links resolved, as threads keep it; a file not made yet
/// is where its folder really is, under its own name.
fn resolved(path: PathBuf) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(&path) {
        return real;
    }
    match (path.parent().and_then(|parent| std::fs::canonicalize(parent).ok()), path.file_name()) {
        (Some(parent), Some(name)) => parent.join(name),
        _ => path,
    }
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(|| path.to_owned(), |name| name.to_string_lossy().into_owned())
}

/// A quote as an event shows it: on one line, cut short, the vault's
/// values hidden before the cut.
fn shown(redactor: &factory_agent::Redactor, quote: &str) -> String {
    // Hidden before it's put on one line, so a value across lines is
    // still found whole.
    let line = anchor::collapse(&redactor.redact(quote));
    let quoted = redactor.quote(line.trim(), factory_agent::Length::Chars(QUOTE_SHOWN));
    if quoted.cut { format!("{}…", quoted.text.trim_end()) } else { quoted.text }
}

/// Where a thread is, as agents read it: "essay.md, lines 12–14".
fn location(thread: &Thread, doc: Option<&Doc>) -> String {
    let lines = doc.zip(thread.range.clone()).filter(|(doc, range)| range.end <= doc.source.len()).map(|(doc, range)| doc.lines(&range));
    match lines {
        Some((first, last)) if first == last => format!("{}, line {first}", thread.path),
        Some((first, last)) => format!("{}, lines {first}–{last}", thread.path),
        None if thread.is_text() => format!("{} (no longer in the file)", thread.path),
        None => thread.path.clone(),
    }
}

/// Where an image's or a video's thread is, in words: "a region of the
/// image, 30% wide and 20% tall, …" or "a spot on the image, 62% across and
/// 30% down", with pixels while the image is the one it was made on; "at
/// 0:31–0:45, in a region of the frame, …" (or "on a spot in the frame") in
/// a video.
fn media_place(thread: &Thread) -> String {
    if thread.kind == Kind::Pdf {
        let selectors: Vec<Value> = serde_json::from_str(&thread.selectors).unwrap_or_default();
        return match region::page_region(&selectors) {
            Ok(place) => region::describe_page(&place),
            Err(_) => format!("a part of the PDF: {}", thread.selectors),
        };
    }
    if thread.kind == Kind::Video {
        let region = region::describe(&thread.selectors, None).map(|place| match place.spot {
            true => format!(", on a spot in the frame, {}", place.words),
            false => format!(", in a region of the frame, {}", place.words),
        });
        return match region::when(&thread.selectors) {
            Some(when) => format!("{when}{}", region.unwrap_or_default()),
            None => format!("a part of the video: {}", thread.selectors),
        };
    }
    let size = match thread.anchor {
        v1::AnchorState::Outdated => None,
        // An image on another computer: its region in shares only.
        _ if !thread.computer.is_empty() => None,
        _ => std::fs::read(&thread.path).ok().and_then(|bytes| region::size(&bytes)),
    };
    match region::describe(&thread.selectors, size) {
        Some(place) if place.spot => format!("a spot on the image, {}", place.words),
        Some(place) => format!("a region of the image, {}", place.words),
        None => format!("a region of the image: {}", thread.selectors),
    }
}

/// What a thread that isn't on text is on: "image", "video" or "PDF".
fn media(thread: &Thread) -> &'static str {
    match thread.kind {
        Kind::Video => "video",
        Kind::Pdf => "PDF",
        _ => "image",
    }
}

/// One thread's part of the event: where it is, what it quotes, and the
/// person's new comments on it, with the copies of their ink sent
/// (`published`, by comment).
fn event_section(
    redactor: &factory_agent::Redactor,
    thread: &Thread,
    doc: Option<&Doc>,
    comments: &[Comment],
    first: Option<i64>,
    published: &HashMap<i64, v1::InkItem>,
) -> String {
    let mut section = format!("[{}] {}", thread.name(), location(thread, doc));
    if thread.is_text() {
        let _ = write!(section, ": “{}”", shown(redactor, &thread.quote.exact));
        if thread.anchor == v1::AnchorState::Moved {
            let _ = write!(section, " (the text changed since; it was “{}”)", shown(redactor, &thread.original));
        }
    } else {
        let _ = write!(section, ": {}", media_place(thread));
        if thread.anchor == v1::AnchorState::Outdated {
            let _ = write!(section, " (on an earlier version of the {})", media(thread));
        }
    }
    if let Some(suggestion) = thread.suggestion.as_ref().filter(|suggestion| suggestion.by.is_empty()) {
        let _ = write!(section, ", suggesting “{}” instead", shown(redactor, &suggestion.replacement));
    }
    if let Some(item) = first.and_then(|first| published.get(&first)).filter(|_| comments.iter().any(|comment| Some(comment.id) == first)) {
        let _ = write!(section, "; ink revision {}.", item.layer_revision);
    }
    section.push('\n');
    for comment in comments {
        let body = comment.body.trim();
        let item = published.get(&comment.id);
        match (Some(comment.id) == first, item) {
            (_, None) if body.is_empty() => {}
            (true, None) => {
                let _ = writeln!(section, "{body}");
            }
            (false, None) => {
                let _ = writeln!(section, "Reply: {body}");
            }
            (true, Some(_)) if body.is_empty() => {}
            (true, Some(_)) => {
                let _ = writeln!(section, "Question: {body}");
            }
            (false, Some(item)) if body.is_empty() => {
                let _ = writeln!(section, "Reply with ink revision {}.", item.layer_revision);
            }
            (false, Some(item)) => {
                let _ = writeln!(section, "Reply with ink revision {}: {body}", item.layer_revision);
            }
        }
        if let Some(item) = item {
            let _ = writeln!(section, "Context image: {}", item.published_context_path);
            let _ = writeln!(section, "Manifest: {}", item.published_manifest_path);
        }
    }
    section
}

/// Where a new or reattached thread goes.
struct Place {
    version: String,
    range: Option<Range<usize>>,
    quote: QuoteJson,
    selectors: String,
    anchor: v1::AnchorState,
}

fn find_thread(db: &Connection, id: &str) -> Result<Thread, RequestError> {
    let unknown = || RequestError::UnknownThread(id.to_owned());
    let number = thread_number(id).ok_or_else(unknown)?;
    thread(db, number)?.ok_or_else(unknown)
}

#[derive(Deserialize)]
struct SelectorJson {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    exact: String,
    #[serde(default)]
    prefix: String,
    #[serde(default)]
    suffix: String,
    #[serde(default)]
    start: Option<usize>,
    #[serde(default)]
    end: Option<usize>,
}

/// Places a selection made on the file's version `version` on its text as
/// it is now: where it was made if the file is the same and it's there,
/// else wherever its quote is.
fn place(
    state: &State,
    db: &Connection,
    file: &FileAt,
    kind: Kind,
    version: &str,
    selectors: &[v1::Selector],
) -> Result<Place, RequestError> {
    let path = file.path.as_str();
    let parsed: Vec<Value> = selectors
        .iter()
        .map(|selector| serde_json::from_str(&selector.json))
        .collect::<Result<_, _>>()
        .map_err(|error| RequestError::Comments(format!("a selector isn't JSON: {error}")))?;
    let (content, _) = refresh(state, db, file)?;
    if !kind.is_text() {
        let Some(sha) = content.sha() else { return Err(RequestError::Comments(format!("Can't read {path}."))) };
        if parsed.is_empty() && kind != Kind::Pdf {
            let needs = if kind == Kind::Video { "A video's comment needs a time." } else { "An image's comment needs a region." };
            return Err(RequestError::Comments(needs.to_owned()));
        }
        // A page and a region on it, checked; page numbers are never remapped.
        if kind == Kind::Pdf {
            region::page_region(&parsed).map_err(RequestError::Comments)?;
        }
        // Kept on the version it was made on, which may be an earlier one.
        let anchor = if version == sha { v1::AnchorState::Anchored } else { v1::AnchorState::Outdated };
        return Ok(Place {
            version: version.to_owned(),
            range: None,
            quote: QuoteJson::default(),
            selectors: Value::Array(parsed).to_string(),
            anchor,
        });
    }
    let Content::Text { sha, text } = content else {
        return Err(RequestError::Comments("Comments can be left on text files up to 2 MB.".to_owned()));
    };
    let mut quote = None;
    let mut position = None;
    for value in parsed {
        let Ok(selector) = serde_json::from_value::<SelectorJson>(value) else { continue };
        match selector.kind.as_str() {
            "TextQuoteSelector" | "TextQuote" => quote = Some(Quote::new(&selector.exact, &selector.prefix, &selector.suffix)),
            "TextPositionSelector" | "TextPosition" => position = selector.start.zip(selector.end).map(|(start, end)| start..end),
            _ => {}
        }
    }
    let Some(quote) = quote.filter(|quote| !quote.exact.is_empty()) else {
        return Err(RequestError::Comments("A comment on text needs a TextQuoteSelector.".to_owned()));
    };
    let space = kind.space();
    let quote = if space == Space::Rendered && is_markdown(path) { quote.collapsed() } else { quote };
    let doc = Doc::of(&text, path);
    // Made on this very text: its position, if the quote's there.
    let hint = position.filter(|_| version == sha);
    let Some((range, _)) = doc.place(space, &quote, hint.as_ref()) else { return Err(RequestError::Comments(CHANGED.to_owned())) };
    let placed = doc.quote(space, &range).unwrap_or(quote);
    if snapshot(db, file)?.is_none_or(|(old, _)| old != sha) {
        save_snapshot(db, file, &sha, &text)?;
    }
    Ok(Place {
        version: sha,
        range: Some(range),
        quote: QuoteJson::of(&placed),
        selectors: "[]".to_owned(),
        anchor: v1::AnchorState::Anchored,
    })
}

/// An agent wrote `path` (as its write_file or edit_file call gave it,
/// from `folder`): clients showing it read it again, and its threads follow
/// the text at once rather than at the next check; on another computer, at
/// the next check.
pub(crate) fn written(factory: &Factory, agent: &str, folder: &Path, path: &str) {
    let path = Path::new(path);
    let path = if path.is_absolute() { path.to_path_buf() } else { folder.join(path) };
    if let Some(there) = factory.computers.there(factory, agent) {
        let file = FileAt { computer: there.computer, path: path.display().to_string() };
        let shown = FILE_PANES.iter().any(|kind| factory.viewer.files(kind).contains(&(file.computer.clone(), file.path.clone())));
        if shown || has_threads(&factory.store.db(), &file).unwrap_or(false) {
            guard(&factory.annotations.written_there).insert(file, agent.to_owned());
            factory.wake_loops();
        }
        return;
    }
    let file = FileAt::here(resolved(path).display().to_string());
    let path = file.path.clone();
    let shown = FILE_PANES.iter().any(|kind| factory.viewer.files(kind).contains(&(String::new(), path.clone())));
    let _work = factory.comments_lock();
    let db = factory.store.db();
    let threaded = has_threads(&db, &file).unwrap_or(false);
    if !shown && !threaded {
        return;
    }
    let stamp = stamp(Path::new(&path));
    let sha = match read(Path::new(&path)).sha() {
        Some(sha) => sha.to_owned(),
        None => String::new(),
    };
    {
        let mut seen = guard(&factory.annotations.seen);
        let now = Seen { stamp, sha: sha.clone() };
        if seen.get(&file).is_some_and(|before| before.sha == sha) {
            return;
        }
        if shown {
            seen.insert(file.clone(), now);
        }
    }
    factory.send(Body::FileChanged(v1::FileChanged {
        path: path.clone(),
        sha256: sha,
        by_agent_id: agent.to_owned(),
        computer_id: String::new(),
    }));
    if threaded && let Err(error) = factory.broadcast_threads(&db, &file) {
        tracing::warn!(%error, %path, "could not place the comments on a file again");
    }
}

/// Checks the files shown in panes, and those of review cards waiting,
/// every second, and tells clients of the ones that changed, with their
/// threads placed again. While no app is connected, or there's no such
/// file, it waits for one; a file
/// that changed meanwhile is told of at the first look after.
pub(crate) async fn monitor(factory: Weak<Factory>) {
    let Some(mut woken) = factory.upgrade().map(|factory| factory.loops_woken()) else { return };
    loop {
        let Some(looking) = factory.upgrade().map(|factory| factory.clients() > 0 && shows_files(&factory)) else { return };
        if looking {
            tokio::time::sleep(POLL_EVERY).await;
        } else if woken.changed().await.is_err() {
            return;
        }
        let Some(strong) = factory.upgrade() else { return };
        if tokio::task::spawn_blocking(move || poll(&strong)).await.is_err() {
            return;
        }
    }
}

/// The kinds of pane that show a file.
const FILE_PANES: [&str; 5] = ["text", "image", "video", "audio", "pdf"];

fn shows_files(factory: &Factory) -> bool {
    FILE_PANES.iter().any(|kind| !factory.viewer.files(kind).is_empty())
        || !guard(&factory.annotations.written_there).is_empty()
        || !reviewed(factory).is_empty()
}

/// The files of the review cards waiting: an app shows one on focus mode's
/// stage without a pane. A card's file is on the computer its agent is.
fn reviewed(factory: &Factory) -> Vec<FileAt> {
    match crate::extensions::ask::waiting_reviews(factory) {
        Ok(cards) => cards
            .into_iter()
            .map(|card| FileAt {
                computer: factory.computers.there(factory, &card.agent).map(|there| there.computer).unwrap_or_default(),
                path: card.review,
            })
            .collect(),
        Err(error) => {
            tracing::warn!(%error, "couldn't read the review cards waiting");
            Vec::new()
        }
    }
}

/// The most pictures of one Markdown file watched with it.
const PICTURES_WATCHED: usize = 64;

/// The pictures the Markdown files among `shown` show in place,
/// each as the app names it: read again only when the file changed.
fn pictures_of(factory: &Factory, shown: &std::collections::HashSet<String>) -> Vec<String> {
    let mut pictures = guard(&factory.annotations.pictures);
    pictures.retain(|path, _| shown.contains(path));
    let mut all = Vec::new();
    for path in shown.iter().filter(|path| is_markdown(path)) {
        let now = stamp(&on_disk(path));
        if pictures.get(path).is_none_or(|(at, _)| *at != now) {
            let found = match read(&on_disk(path)) {
                Content::Text { text, .. } => embeds::pictures(path, &text, PICTURES_WATCHED),
                _ => Vec::new(),
            };
            pictures.insert(path.clone(), (now, found));
        }
        all.extend(pictures.get(path).map(|(_, found)| found.clone()).unwrap_or_default());
    }
    all
}

/// Where a path as a pane or a picture names it is: "~" is the home folder.
fn on_disk(path: &str) -> PathBuf {
    let home = || std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    match path {
        "~" => home(),
        _ => path.strip_prefix("~/").map_or_else(|| PathBuf::from(path), |rest| home().join(rest)),
    }
}

fn poll(factory: &Factory) {
    let mut paths = std::collections::HashSet::new();
    let mut there: BTreeSet<FileAt> = BTreeSet::new();
    let files = FILE_PANES.iter().flat_map(|kind| factory.viewer.files(kind)).map(|(computer, path)| FileAt { computer, path });
    for file in files.chain(reviewed(factory)) {
        if file.is_here() {
            paths.insert(file.path);
        } else {
            there.insert(file);
        }
    }
    // With their pictures: one that changes while its file doesn't is read
    // again by the app's picture viewer, which follows its own path.
    let pictures = pictures_of(factory, &paths);
    paths.extend(pictures);
    let mut changed = Vec::new();
    {
        let mut seen = guard(&factory.annotations.seen);
        seen.retain(|file, _| if file.is_here() { paths.contains(&file.path) } else { there.contains(file) });
        for path in paths {
            let file = FileAt::here(path);
            let stamp = stamp(&on_disk(&file.path));
            let before = seen.get(&file);
            if before.is_some_and(|before| before.stamp == stamp) {
                continue;
            }
            let sha = read(&on_disk(&file.path)).sha().unwrap_or_default().to_owned();
            if before.is_some_and(|before| before.sha != sha) {
                changed.push((file.clone(), sha.clone(), String::new()));
            }
            seen.insert(file, Seen { stamp, sha });
        }
    }
    changed.extend(poll_there(factory, &there));
    for (file, sha, by) in changed {
        factory.send(Body::FileChanged(v1::FileChanged {
            path: file.path.clone(),
            sha256: sha,
            by_agent_id: by,
            computer_id: file.computer.clone(),
        }));
        let _work = factory.comments_lock();
        let db = factory.store.db();
        if has_threads(&db, &file).unwrap_or(false)
            && let Err(error) = factory.broadcast_threads(&db, &file)
        {
            tracing::warn!(%error, path = %file.path, "could not place the comments on a file again");
        }
    }
}

/// The files on other computers among `shown`, and those an agent wrote
/// there since: each computer's stamps asked at once, and those that
/// changed read there. Each that changed, its SHA-256 and the agent that
/// wrote it ('' when none did). A computer that's offline keeps its files
/// as they were.
fn poll_there(factory: &Factory, shown: &BTreeSet<FileAt>) -> Vec<(FileAt, String, String)> {
    let written = std::mem::take(&mut *guard(&factory.annotations.written_there));
    let mut by_computer: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for file in shown.iter().chain(written.keys()) {
        let paths = by_computer.entry(&file.computer).or_default();
        if !paths.contains(&file.path.as_str()) {
            paths.push(&file.path);
        }
    }
    let mut changed = Vec::new();
    for (computer, paths) in by_computer {
        let asked: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
        let Some(stamps) = crate::computers::files::stamps_of(factory, computer, &asked) else { continue };
        for (path, stamp) in paths.into_iter().zip(stamps) {
            let file = FileAt { computer: computer.to_owned(), path: path.to_owned() };
            let stamp = stamp.map(|(size, ms)| (SystemTime::UNIX_EPOCH + Duration::from_millis(u64::try_from(ms).unwrap_or(0)), size));
            let before = guard(&factory.annotations.seen).get(&file).cloned();
            let by = written.get(&file).cloned();
            if by.is_none() && before.as_ref().is_some_and(|before| before.stamp == stamp) {
                continue;
            }
            let content = fetch(factory, &file);
            if matches!(content, Content::Away) {
                continue;
            }
            let sha = content.sha().unwrap_or_default().to_owned();
            if before.as_ref().is_some_and(|before| before.sha != sha) || (by.is_some() && before.is_none()) {
                changed.push((file.clone(), sha.clone(), by.unwrap_or_default()));
            }
            if shown.contains(&file) {
                guard(&factory.annotations.seen).insert(file, Seen { stamp, sha });
            }
        }
    }
    changed
}

// ---- For the Comments extension's tools ----

/// The threads addressed to `agent` that it can see (those with a comment
/// that isn't a draft), as it reads them.
pub(crate) fn agent_list(factory: &Factory, agent: &str, only: Option<&FileAt>, status: &str) -> Result<String, String> {
    let (person, names) = {
        let inner = factory.lock();
        let names: HashMap<String, String> = inner.config.agents.iter().map(|agent| (agent.id.clone(), agent.name.clone())).collect();
        (inner.config.person_capitalized().to_owned(), names)
    };
    let redactor = factory.redaction_for(agent).current();
    let (path, computer) = only.map_or((None, ""), |file| (Some(file.path.as_str()), file.computer.as_str()));
    let files: Vec<FileAt> = crate::store::query(
        &factory.store.db(),
        "SELECT DISTINCT computer, path FROM threads WHERE agent = ?1 AND (?2 IS NULL OR (path = ?2 AND computer = ?3)) ORDER BY path, computer",
        params![agent, path, computer],
        |row| Ok(FileAt { computer: row.get(0)?, path: row.get(1)? }),
    )
    .map_err(|error| error.to_string())?;
    // Files on other computers read there first (as last read, while offline).
    for file in files.iter().filter(|file| !file.is_here()) {
        fetch(factory, file);
    }
    let _work = factory.comments_lock();
    let db = factory.store.db();
    let mut out = String::new();
    let mut count = 0;
    for file in files {
        let (content, _) = refresh(&factory.annotations, &db, &file).map_err(|error| error.to_string())?;
        let doc = match content {
            Content::Text { text, .. } => Some(Doc::of(&text, &file.path)),
            _ => None,
        };
        for thread in threads_on(&db, &file).map_err(|error| error.to_string())? {
            if thread.agent != agent || (status == "open" && thread.resolved) || (status == "resolved" && !thread.resolved) {
                continue;
            }
            let comments: Vec<Comment> =
                comments_of(&db, thread.id).map_err(|error| error.to_string())?.into_iter().filter(|comment| !comment.draft).collect();
            if comments.is_empty() && !suggested_by(&thread, agent) {
                continue;
            }
            count += 1;
            let state = match (thread.resolved, thread.anchor) {
                (true, _) => "resolved",
                (false, v1::AnchorState::Moved) => "open, the text changed since",
                (false, v1::AnchorState::Detached) => "open, no longer in the file",
                (false, v1::AnchorState::Outdated) if thread.kind == Kind::Video => "open, the video changed since",
                (false, v1::AnchorState::Outdated) if thread.kind == Kind::Pdf => "open, the PDF changed since",
                (false, v1::AnchorState::Outdated) => "open, the image changed since",
                _ => "open",
            };
            let _ = write!(out, "[{}] {} ({state})", thread.name(), location(&thread, doc.as_ref()));
            if thread.is_text() {
                let _ = write!(out, ": “{}”", shown(&redactor, &thread.quote.exact));
            } else {
                let _ = write!(out, ": {}", media_place(&thread));
            }
            out.push('\n');
            if let Some(suggestion) = &thread.suggestion {
                let who = if suggestion.by.is_empty() { person.as_str() } else { "You" };
                let state = match suggestion.decision {
                    v1::SuggestionDecision::Accepted => "accepted",
                    v1::SuggestionDecision::Rejected => "rejected",
                    v1::SuggestionDecision::Unspecified => "not decided yet",
                };
                let _ = writeln!(out, "  {who} suggested “{}” instead ({state})", shown(&redactor, &suggestion.replacement));
            }
            // Sent ink only: drafts were left out above.
            let inks = ink::of_thread(&db, thread.id).map_err(|error| error.to_string())?;
            for comment in comments {
                let image = inks.get(&comment.id).map(|item| item.published_context_path.as_str()).filter(|path| !path.is_empty());
                if comment.body.trim().is_empty() && image.is_none() {
                    continue;
                }
                let who = if comment.author.is_empty() {
                    person.clone()
                } else if comment.author == agent {
                    "You".to_owned()
                } else {
                    names.get(&comment.author).cloned().unwrap_or_else(|| comment.author.clone())
                };
                match image {
                    Some(image) if comment.body.trim().is_empty() => {
                        let _ = writeln!(out, "  {who}, in ink: context image {image}");
                    }
                    Some(image) => {
                        let _ = writeln!(out, "  {who}: {} (in ink: context image {image})", comment.body.trim());
                    }
                    None => {
                        let _ = writeln!(out, "  {who}: {}", comment.body.trim());
                    }
                }
            }
        }
    }
    if count == 0 {
        return Ok(match status {
            "resolved" => "No resolved comment threads.".to_owned(),
            "all" => "No comment threads.".to_owned(),
            _ => "No open comment threads.".to_owned(),
        });
    }
    Ok(out.trim_end().to_owned())
}

/// The agent suggested the change the thread holds.
fn suggested_by(thread: &Thread, agent: &str) -> bool {
    thread.suggestion.as_ref().is_some_and(|suggestion| suggestion.by == agent)
}

/// A thread addressed to `agent` that it can see.
fn agents_thread(db: &Connection, agent: &str, id: &str) -> Result<Thread, String> {
    let found = find_thread(db, id).map_err(|_| format!("There's no thread {id}."))?;
    if found.agent != agent {
        return Err(format!("{} isn't addressed to you.", found.name()));
    }
    let sent = comments_of(db, found.id).map_err(|error| error.to_string())?.iter().any(|comment| !comment.draft);
    if !sent && !suggested_by(&found, agent) {
        return Err(format!("There's no thread {id}."));
    }
    Ok(found)
}

/// The agent's comment on a thread, and optionally resolves it.
pub(crate) fn agent_reply(factory: &Factory, agent: &str, id: &str, body: &str, resolve: bool) -> Result<String, String> {
    let person = factory.lock().config.person().to_owned();
    let _work = factory.comments_lock();
    let db = factory.store.db();
    let thread = agents_thread(&db, agent, id)?;
    let fail = |error: rusqlite::Error| error.to_string();
    let body = body.trim();
    if !body.is_empty() {
        db.execute(
            "INSERT INTO thread_comments (thread, author, body, created, draft, resolves, unseen) VALUES (?1, ?2, ?3, ?4, 0, ?5, 1)",
            params![thread.id, agent, body, now_ms(), resolve],
        )
        .map_err(fail)?;
    }
    if resolve && !thread.resolved {
        self::resolve(&db, thread.id, agent).map_err(fail)?;
    }
    touch(&db, thread.id).map_err(fail)?;
    factory.broadcast_threads(&db, &thread.file()).map_err(fail)?;
    Ok(match (resolve, body.is_empty()) {
        (true, true) => format!("Resolved {}.", thread.name()),
        (true, false) => format!("Resolved {}, with your note for {person}.", thread.name()),
        _ => format!("Replied on {}; {person} sees it with the file.", thread.name()),
    })
}

/// The file an agent names (`path`, from its folder): on the computer it
/// works on, with links resolved here, or as named (without `..`) there.
pub(crate) fn agents_file(factory: &Factory, agent: &str, path: &str) -> Result<FileAt, String> {
    let there = factory.computers.there(factory, agent);
    let folder = {
        let inner = factory.lock();
        let me = crate::extensions::caller(&inner.config, agent)?;
        match &there {
            Some(there) => crate::computers::calls::places(factory, there, &inner.config, me).folder,
            None => crate::runner::places(&factory.home, &inner.config, me, &[]).folder,
        }
    };
    let asked = Path::new(path.trim());
    let path = if asked.is_absolute() { asked.to_path_buf() } else { folder.join(asked) };
    let Some(there) = there else { return Ok(FileAt::here(resolved(path).display().to_string())) };
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                plain.pop();
            }
            std::path::Component::CurDir => {}
            part => plain.push(part),
        }
    }
    Ok(FileAt { computer: there.computer, path: plain.display().to_string() })
}

/// The agent leaves a comment on `file`, on the text
/// `quote` quotes, for the person.
pub(crate) fn agent_add(
    factory: &Factory,
    agent: &str,
    file: &FileAt,
    quote: &Quote,
    body: &str,
    suggestion: Option<&str>,
) -> Result<String, String> {
    let body = body.trim();
    if body.is_empty() && suggestion.is_none() {
        return Err("body is empty: say what the comment is.".to_owned());
    }
    if quote.exact.is_empty() {
        return Err("quote.exact is empty: give the text the comment is on.".to_owned());
    }
    let path = file.path.clone();
    let person = factory.lock().config.person().to_owned();
    if !file.is_here() && matches!(fetch(factory, file), Content::Away) {
        let name = factory.computers.computer(factory, &file.computer).map_or_else(|| file.computer.clone(), |there| there.name);
        return Err(format!("{name} is offline, so Claktory can't read {path} there now."));
    }
    let _work = factory.comments_lock();
    let db = factory.store.db();
    let fail = |error: rusqlite::Error| error.to_string();
    let (content, _) = refresh(&factory.annotations, &db, file).map_err(fail)?;
    let Content::Text { sha, text } = content else { return Err(format!("{path} isn't a text file of up to 2 MB.")) };
    let doc = Doc::of(&text, &path);
    let Some(found) = anchor::find(&doc.source, quote, None).filter(|found| found.similarity >= 1.0) else {
        return Err(format!("That text isn't in {path}: quote it exactly as the file has it."));
    };
    let range = found.range;
    let placed = Quote::of(&doc.source, &range);
    if snapshot(&db, file).map_err(fail)?.is_none_or(|(old, _)| old != sha) {
        save_snapshot(&db, file, &sha, &text).map_err(fail)?;
    }
    let now = now_ms();
    let exact = anchor::string(&placed.exact);
    db.execute(
        "INSERT INTO threads (agent, path, kind, version, range_start, range_end, quote, selectors, status, anchor, original, created, updated, computer)
         VALUES (?1, ?2, 'text', ?3, ?4, ?5, ?6, '[]', 'open', 'anchored', ?7, ?8, ?8, ?9)",
        params![
            agent,
            path,
            sha,
            range.start as i64,
            range.end as i64,
            serde_json::to_string(&QuoteJson::of(&placed)).unwrap_or_default(),
            exact,
            now,
            file.computer
        ],
    )
    .map_err(fail)?;
    let thread = db.last_insert_rowid();
    if let Some(suggestion) = suggestion {
        db.execute(
            "UPDATE threads SET suggestion = ?2, suggested_by = ?3, decision = '' WHERE id = ?1",
            params![thread, suggestion, agent],
        )
        .map_err(fail)?;
    }
    if !body.is_empty() {
        db.execute(
            "INSERT INTO thread_comments (thread, author, body, created, draft, unseen) VALUES (?1, ?2, ?3, ?4, 0, 1)",
            params![thread, agent, body, now],
        )
        .map_err(fail)?;
    }
    factory.broadcast_threads(&db, file).map_err(fail)?;
    let (first, last) = doc.lines(&range);
    let lines = if first == last { format!("line {first}") } else { format!("lines {first}–{last}") };
    Ok(match suggestion {
        Some(_) => format!("Suggested the change on {path}, {lines} (t-{thread}); {person} accepts or rejects it, and you'll hear which."),
        None => format!("Commented on {path}, {lines} (t-{thread}); {person} sees it with the file."),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_quote_shows_no_piece_of_a_value_across_its_cut() {
        crate::straddle::no_piece_across(super::QUOTE_SHOWN, super::shown);
    }

    /// A value with a run of spaces or a line break in it is hidden
    /// before the quote is put on one line, which would change it.
    #[test]
    fn a_value_with_spaces_in_it_is_hidden_in_a_quote() {
        let value = "QZJ7wvq3  KpL9\nmRt2YbNH";
        let redactor = factory_agent::Redactor::new(&[factory_agent::SecretVariable {
            secret: "AWS".into(),
            variable: "AWS_SECRET".into(),
            value: zeroize::Zeroizing::new(value.into()),
            file: false,
            public: false,
            binary: false,
        }]);
        let said = super::shown(&redactor, &format!("before {value} after"));
        assert!(!said.contains("QZJ7") && !said.contains("KpL9"), "{said}");
    }
}
