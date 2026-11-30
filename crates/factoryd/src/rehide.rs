//! A value said before it was in the vault, hidden once it is, in a
//! conversation as its agent's view hides it (`Factory::redaction_for`),
//! since the agent reads it too. When the vault gains a value, every conversation held in memory has it hidden at once, in its
//! messages (so the model is sent it hidden from its next call) and in its
//! entries, which go again, whole, to every device showing them; a conversation read later hides it as it's read
//! (`Factory::ensure_loaded`), and so do older entries read back from disk.
//! Then, in the background, every conversation's files and factory.db's
//! messages are written again without it, one at a time; what's left to do
//! is kept in factory.db (`rehide`), so a restart picks up where it was.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use factory_agent::{Redactor, SecretVariable};
use rusqlite::params;
use tokio::sync::Notify;

use crate::factory::Factory;
use crate::locking::lock;
use crate::transcript::Change;

pub(crate) const SCHEMA: &str = "
-- What may still hold a value the vault gained since it was written: a
-- conversation, by its agent's or chat's id; '' for the messages agents
-- were sent; '*' for all of them, as when this table was made, since values
-- were never hidden there before.
CREATE TABLE rehide (id TEXT PRIMARY KEY);
INSERT INTO rehide VALUES ('*');
";

/// The messages looked through once more, now with pipes' messages, which
/// values put in the vault before this weren't hidden in.
pub(crate) const PIPES: &str = "INSERT OR IGNORE INTO rehide VALUES ('');";

/// factory.db's free pages cleared once (`clear_free_pages`), of what
/// rehides before it took out of rows but left in the file.
pub(crate) const FREE_PAGES: &str = "INSERT OR IGNORE INTO rehide VALUES ('#free');";

const EVERYTHING: &str = "*";
const MESSAGES: &str = "";
const FREE: &str = "#free";

/// How often what had to wait is tried again.
const RETRY: Duration = Duration::from_secs(60);

/// Messages read and written again per hold of the database.
const BATCH: i64 = 1000;

pub(crate) struct State {
    /// What the vault hid when last seen open: a value the vault hides that
    /// this doesn't is new. None until the vault opens.
    known: Mutex<Option<Arc<Redactor>>>,
    wake: Arc<Notify>,
}

impl State {
    /// Knows the vault's values when it's open now, or not made yet.
    pub(crate) fn new(vault: &crate::vault::Vault) -> State {
        let known = (vault.is_open() || !vault.exists()).then(|| vault.every_variable().ok()).flatten().map(|variables| Arc::new(Redactor::new(&variables)));
        State { known: Mutex::new(known), wake: Arc::default() }
    }
}

enum Done {
    Yes,
    Later,
}

/// The vault changed, the redaction already following it: if it gained a
/// value, everything said before is hidden again.
pub(crate) fn vault_changed(factory: &Factory) {
    if !factory.vault.is_open() {
        return;
    }
    // Unread, what's known stays, so a value gained shows next time.
    let Ok(variables) = factory.vault.every_variable() else { return };
    let now = Arc::new(Redactor::new(&variables));
    let gained = {
        let mut known = lock(&factory.rehide.known);
        let gained = known.as_ref().is_some_and(|known| gains(&now, known, &variables));
        *known = Some(now);
        gained
    };
    if gained {
        hide_held(factory);
        if let Err(error) = factory.store.db().execute("INSERT OR IGNORE INTO rehide VALUES (?1)", [EVERYTHING]) {
            tracing::error!(%error, "could not record that conversations hold a value the vault gained");
        }
    }
    factory.rehide.wake.notify_one();
}

/// Whether `now` hides a value of `variables` that `known` didn't.
fn gains(now: &Redactor, known: &Redactor, variables: &[SecretVariable]) -> bool {
    variables.iter().any(|variable| {
        matches!(now.redact(&variable.value), Cow::Owned(_)) && matches!(known.redact(&variable.value), Cow::Borrowed(_))
    })
}

/// Hides what's hidden now in every conversation held in memory, a
/// conversation at a time (`Transcript::hide`), and sends what changed.
fn hide_held(factory: &Factory) {
    let ids: Vec<String> = factory.lock().agents.keys().cloned().collect();
    for id in ids {
        let hide = factory.redaction_for(&id).current();
        let mut inner = factory.lock();
        let Some(transcript) = inner.agents.get_mut(&id).and_then(|runtime| runtime.transcript.as_mut()) else { continue };
        let changed = transcript.hide(&hide);
        for entry in changed {
            factory.send_change(&inner, &id, Change::Entry(entry));
        }
    }
}

/// Writes again what holds values the vault gained, as `rehide` lists it,
/// whenever the vault changes, and what had to wait every `RETRY`.
pub(crate) async fn monitor(factory: Weak<Factory>) {
    let Some(wake) = factory.upgrade().map(|factory| factory.rehide.wake.clone()) else { return };
    loop {
        let Some(strong) = factory.upgrade() else { return };
        let waits = work(&strong).await;
        drop(strong);
        if waits {
            tokio::select! {
                () = wake.notified() => {}
                () = tokio::time::sleep(RETRY) => {}
            }
        } else {
            wake.notified().await;
        }
    }
}

/// One pass over what `rehide` lists; whether some of it waits.
async fn work(factory: &Arc<Factory>) -> bool {
    // Only the open vault's values can be hidden; it wakes this as it opens.
    if factory.vault.is_open() && hide_listed(factory).await {
        return true;
    }
    if !listed(factory).is_some_and(|pending| pending.iter().any(|id| id == FREE)) {
        return false;
    }
    match clear_free_pages(factory).await {
        Done::Yes => {
            if let Err(error) = factory.store.db().execute("DELETE FROM rehide WHERE id = ?1", [FREE]) {
                tracing::error!(%error, "could not record factory.db's free pages as cleared");
            }
            false
        }
        Done::Later => true,
    }
}

/// Hides the vault's values in what `rehide` lists; whether some of it
/// waits.
async fn hide_listed(factory: &Arc<Factory>) -> bool {
    let Some(mut pending) = listed(factory) else { return false };
    if pending.iter().any(|id| id == EVERYTHING) {
        let mut every: Vec<String> = factory.lock().config.agents.iter().map(|agent| agent.id.clone()).collect();
        every.extend(factory.chats.ids());
        every.push(MESSAGES.to_owned());
        let recorded = (|| -> rusqlite::Result<()> {
            let mut db = factory.store.db();
            let transaction = db.transaction()?;
            for id in &every {
                transaction.execute("INSERT OR IGNORE INTO rehide VALUES (?1)", [id])?;
            }
            transaction.execute("DELETE FROM rehide WHERE id = ?1", [EVERYTHING])?;
            transaction.commit()
        })();
        if let Err(error) = recorded {
            tracing::error!(%error, "could not record which conversations to hide values in");
            return false;
        }
        let Some(now) = listed(factory) else { return false };
        pending = now;
    }
    let mut waits = false;
    for id in pending.into_iter().filter(|id| id != FREE) {
        let done = if id == MESSAGES { messages(factory).await } else { conversation(factory, &id).await };
        match done {
            Done::Yes => {
                if let Err(error) = factory.store.db().execute("DELETE FROM rehide WHERE id = ?1", [&id]) {
                    tracing::error!(%error, "could not record a conversation's values as hidden");
                }
            }
            Done::Later => waits = true,
        }
    }
    waits
}

/// Rewrites factory.db whole (VACUUM), so what earlier rehides took out of
/// its rows, left in free pages, is gone from the file too; then empties
/// its write-ahead log. Waits while an agent works, and is skipped, said
/// in the log, when the disk hasn't room for a copy of it.
async fn clear_free_pages(factory: &Arc<Factory>) -> Done {
    if factory.lock().agents.values().any(|runtime| runtime.running) {
        return Done::Later;
    }
    let factory = factory.clone();
    let cleared = tokio::task::spawn_blocking(move || -> rusqlite::Result<Done> {
        let db = factory.store.db();
        let size: i64 = db.query_row("SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()", [], |row| row.get(0))?;
        let size = u64::try_from(size).unwrap_or(u64::MAX);
        let room = factory.home.db_path().parent().and_then(crate::uploads::available);
        if room.is_none_or(|room| room < size.saturating_mul(2)) {
            tracing::warn!(size, ?room, "not clearing factory.db's free pages of hidden values: the disk hasn't room for a copy of it");
            return Ok(Done::Yes);
        }
        db.execute_batch("VACUUM")?;
        empty_log(&db);
        tracing::info!(size, "cleared factory.db's free pages of values the vault gained");
        Ok(Done::Yes)
    })
    .await;
    match cleared {
        Ok(Ok(done)) => done,
        Ok(Err(error)) => {
            tracing::warn!(%error, "could not clear factory.db's free pages; trying again later");
            Done::Later
        }
        Err(error) => {
            tracing::error!(%error, "could not clear factory.db's free pages");
            Done::Yes
        }
    }
}

/// Copies the write-ahead log into factory.db and empties it, so the old
/// versions of rows written again aren't left in it.
fn empty_log(db: &rusqlite::Connection) {
    match db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get::<_, i64>(0)) {
        Ok(0) => {}
        Ok(_) => tracing::warn!("factory.db's write-ahead log couldn't be emptied: something was reading it"),
        Err(error) => tracing::warn!(%error, "factory.db's write-ahead log couldn't be emptied"),
    }
}

fn listed(factory: &Factory) -> Option<Vec<String>> {
    match crate::store::query(&factory.store.db(), "SELECT id FROM rehide ORDER BY id", [], |row| row.get(0)) {
        Ok(pending) => Some(pending),
        Err(error) => {
            tracing::error!(%error, "could not read which conversations to hide values in");
            None
        }
    }
}

/// Writes a conversation's files again with the values its agent's view
/// hides hidden, while nothing else writes them: its older entries' file
/// too, put in place under its lock while it's held in memory, which reads
/// it.
async fn conversation(factory: &Factory, id: &str) -> Done {
    let dir = if crate::chats::is_chat(id) {
        if !factory.chats.exists(id) {
            return Done::Yes;
        }
        crate::chats::dir(&factory.home, id)
    } else {
        if factory.lock().config.agent(id).is_none() {
            return Done::Yes;
        }
        factory.home.agent_dir(id)
    };
    let writes = factory.lock().agents.entry(id.to_owned()).or_default().writes.clone();
    let _writing = writes.lock().await;
    let held = factory.lock().agents.get(id).is_some_and(|runtime| runtime.transcript.is_some());
    let hide = factory.redaction_for(id).current();
    let started = std::time::Instant::now();
    let (files, hiding, seals) = (dir.clone(), hide.clone(), factory.seals.clone());
    match tokio::task::spawn_blocking(move || crate::transcript::rewrite(&files, &hiding, !held, &seals)).await {
        Ok(Ok(changed)) => {
            if changed > 0 {
                tracing::info!(agent = %id, changed, took = ?started.elapsed(), "hid values the vault gained in a conversation's files");
            }
        }
        Ok(Err(error)) => tracing::error!(agent = %id, %error, "could not hide values the vault gained in a conversation's files"),
        Err(error) => tracing::error!(agent = %id, %error, "could not hide values the vault gained in a conversation's files"),
    }
    if held { held_older(factory, id, dir, hide).await } else { Done::Yes }
}

/// Hides `hide`'s values in the older entries' file of `id`'s conversation,
/// held in memory when its files were written again.
async fn held_older(factory: &Factory, id: &str, dir: std::path::PathBuf, hide: Arc<Redactor>) -> Done {
    let older = factory.lock().agents.get(id).and_then(|runtime| runtime.transcript.as_ref()).map(crate::transcript::Transcript::older);
    let Some(older) = older else {
        // Let go of since: nothing reads the file.
        return match tokio::task::spawn_blocking(move || crate::transcript::forget_older(&dir)).await {
            Ok(()) => Done::Yes,
            Err(_) => Done::Later,
        };
    };
    let hidden = match tokio::task::spawn_blocking(move || crate::transcript::hide_older(&older, &hide)).await {
        Ok(Ok(None)) => return Done::Yes,
        Ok(Ok(Some(hidden))) => hidden,
        Ok(Err(error)) => {
            tracing::error!(agent = %id, %error, "could not hide values the vault gained in a conversation's older entries");
            return Done::Later;
        }
        Err(error) => {
            tracing::error!(agent = %id, %error, "could not hide values the vault gained in a conversation's older entries");
            return Done::Later;
        }
    };
    let mut inner = factory.lock();
    let Some(transcript) = inner.agents.get_mut(id).and_then(|runtime| runtime.transcript.as_mut()) else {
        hidden.discard();
        return Done::Later;
    };
    match transcript.put_older(hidden) {
        Ok(true) => Done::Yes,
        Ok(false) => Done::Later,
        Err(error) => {
            tracing::error!(agent = %id, %error, "could not hide values the vault gained in a conversation's older entries");
            Done::Later
        }
    }
}

/// Writes again the messages agents were sent that hold values: the
/// person's with every value hidden, as the person's messages are sent,
/// the rest with the values the recipient's view hides; and pipes'
/// messages likewise (`hide_pipe_messages`).
async fn messages(factory: &Arc<Factory>) -> Done {
    let factory = factory.clone();
    let hidden = tokio::task::spawn_blocking(move || {
        let hidden = (hide_messages(&factory)?, hide_pipe_messages(&factory)?);
        if hidden.0 + hidden.1 > 0 {
            empty_log(&factory.store.db());
        }
        Ok::<_, rusqlite::Error>(hidden)
    });
    match hidden.await {
        Ok(Ok((sent, pipes))) => {
            if sent > 0 {
                tracing::info!(changed = sent, "hid values the vault gained in messages agents were sent");
            }
            if pipes > 0 {
                tracing::info!(changed = pipes, "hid values the vault gained in pipes' messages");
            }
        }
        Ok(Err(error)) => tracing::error!(%error, "could not hide values the vault gained in messages"),
        Err(error) => tracing::error!(%error, "could not hide values the vault gained in messages"),
    }
    Done::Yes
}

/// The rows of `pipe_messages` holding values, written again a batch at a
/// time: one its agent wrote with the values its view hides, since it reads
/// its own back; anyone else's, and every note, with every value, as the
/// app shows them. How many.
fn hide_pipe_messages(factory: &Factory) -> rusqlite::Result<usize> {
    let shown = factory.redaction.current();
    let mut views: HashMap<String, Arc<Redactor>> = HashMap::new();
    let mut after = i64::MIN;
    let mut changed = 0;
    loop {
        let rows: Vec<(i64, String, String, String, String)> = crate::store::query(
            &factory.store.db(),
            "SELECT rowid, author, agent, text, note FROM pipe_messages WHERE rowid > ?1 ORDER BY rowid LIMIT ?2",
            params![after, BATCH],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )?;
        let Some(last) = rows.last() else { return Ok(changed) };
        after = last.0;
        let written_by = |author: &str, agent: &str| (crate::pipes::Author::parse(author) == crate::pipes::Author::MyAgent).then(|| agent.to_owned());
        for (_, author, agent, ..) in &rows {
            if let Some(agent) = written_by(author, agent) {
                views.entry(agent).or_insert_with_key(|agent| factory.redaction_for(agent).current());
            }
        }
        let db = factory.store.db();
        for (rowid, author, agent, text, note) in &rows {
            let hide = written_by(author, agent).map_or(&shown, |agent| &views[&agent]);
            let (hidden_text, hidden_note) = (hide.redact(text), shown.redact(note));
            if matches!((&hidden_text, &hidden_note), (Cow::Borrowed(_), Cow::Borrowed(_))) {
                continue;
            }
            db.execute("UPDATE pipe_messages SET text = ?2, note = ?3 WHERE rowid = ?1", params![rowid, hidden_text, hidden_note])?;
            changed += 1;
        }
    }
}

/// The rows of `messages` holding values, written again, a batch at a
/// time; how many.
fn hide_messages(factory: &Factory) -> rusqlite::Result<usize> {
    let shown = factory.redaction.current();
    let mut views: HashMap<String, Arc<Redactor>> = HashMap::new();
    let mut after = i64::MIN;
    let mut changed = 0;
    loop {
        let rows: Vec<(i64, String, String, String, String)> = crate::store::query(
            &factory.store.db(),
            "SELECT id, agent, source, summary, text FROM messages WHERE id > ?1 ORDER BY id LIMIT ?2",
            params![after, BATCH],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )?;
        let Some(last) = rows.last() else { return Ok(changed) };
        after = last.0;
        for (_, agent, source, ..) in &rows {
            if source != "person" && !views.contains_key(agent) {
                views.insert(agent.clone(), factory.redaction_for(agent).current());
            }
        }
        let db = factory.store.db();
        for (id, agent, source, summary, text) in &rows {
            let hide = if source == "person" { &shown } else { &views[agent] };
            let (hidden_summary, hidden_text) = (hide.redact(summary), hide.redact(text));
            if matches!((&hidden_summary, &hidden_text), (Cow::Borrowed(_), Cow::Borrowed(_))) {
                continue;
            }
            db.execute("UPDATE messages SET summary = ?2, text = ?3 WHERE id = ?1", params![id, hidden_summary, hidden_text])?;
            changed += 1;
        }
    }
}
