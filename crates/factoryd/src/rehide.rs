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
use std::collections::{HashMap, HashSet};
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

const EVERYTHING: &str = "*";
const MESSAGES: &str = "";

/// How often what had to wait is tried again.
const RETRY: Duration = Duration::from_secs(60);

/// Messages read and written again per hold of the database.
const BATCH: i64 = 1000;

pub(crate) struct State {
    /// What the vault hid when last seen open: a value the vault hides that
    /// this doesn't is new. None until the vault opens.
    known: Mutex<Option<Arc<Redactor>>>,
    wake: Arc<Notify>,
    /// Conversations whose files are done but whose older entries' file
    /// waits for the conversation to leave memory, which reads it.
    files_done: Mutex<HashSet<String>>,
}

impl State {
    /// Knows the vault's values when it's open now, or not made yet.
    pub(crate) fn new(vault: &crate::vault::Vault) -> State {
        let known = (vault.is_open() || !vault.exists()).then(|| Arc::new(Redactor::new(&vault.every_variable())));
        State { known: Mutex::new(known), wake: Arc::default(), files_done: Mutex::default() }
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
    let variables = factory.vault.every_variable();
    let now = Arc::new(Redactor::new(&variables));
    let gained = {
        let mut known = lock(&factory.rehide.known);
        let gained = known.as_ref().is_some_and(|known| gains(&now, known, &variables));
        *known = Some(now);
        gained
    };
    if gained {
        hide_held(factory);
        lock(&factory.rehide.files_done).clear();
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
    if !factory.vault.is_open() {
        return false;
    }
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
    for id in pending {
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
/// hides hidden, while nothing else writes them. Its older entries' file
/// waits while the conversation is held in memory, which reads it.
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
    if lock(&factory.rehide.files_done).contains(id) {
        if held {
            return Done::Later;
        }
        let forgot = tokio::task::spawn_blocking(move || crate::transcript::forget_older(&dir)).await;
        if forgot.is_ok() {
            lock(&factory.rehide.files_done).remove(id);
        }
        return Done::Yes;
    }
    let hide = factory.redaction_for(id).current();
    let started = std::time::Instant::now();
    match tokio::task::spawn_blocking(move || crate::transcript::rewrite(&dir, &hide, !held)).await {
        Ok(Ok(changed)) => {
            if changed > 0 {
                tracing::info!(agent = %id, changed, took = ?started.elapsed(), "hid values the vault gained in a conversation's files");
            }
        }
        Ok(Err(error)) => tracing::error!(agent = %id, %error, "could not hide values the vault gained in a conversation's files"),
        Err(error) => tracing::error!(agent = %id, %error, "could not hide values the vault gained in a conversation's files"),
    }
    if held {
        lock(&factory.rehide.files_done).insert(id.to_owned());
        return Done::Later;
    }
    Done::Yes
}

/// Writes again the messages agents were sent that hold values: the
/// person's with every value hidden, as the person's messages are sent,
/// the rest with the values the recipient's view hides.
async fn messages(factory: &Arc<Factory>) -> Done {
    let factory = factory.clone();
    match tokio::task::spawn_blocking(move || hide_messages(&factory)).await {
        Ok(Ok(changed)) if changed > 0 => tracing::info!(changed, "hid values the vault gained in messages agents were sent"),
        Ok(Ok(_)) => {}
        Ok(Err(error)) => tracing::error!(%error, "could not hide values the vault gained in messages agents were sent"),
        Err(error) => tracing::error!(%error, "could not hide values the vault gained in messages agents were sent"),
    }
    Done::Yes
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
