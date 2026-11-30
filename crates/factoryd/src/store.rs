//! Factory's records, in `<home>/factory.db` (SQLite): every message an agent
//! was sent and what became of it, every run, every background task, and the
//! app's state. Settings stay in config.json, which people and agents edit,
//! and conversations stay in each agent's folder.
//!
//! What's waiting for an agent and which agents are working are read back
//! from here when Factory starts, so work carries on across restarts.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use factory_agent::{Event, EventSource, Finished, Task};
use rusqlite::{Connection, OptionalExtension, Row, params, types::FromSql};

use crate::characters::Presence;
use crate::config::{FolderView, State};
use crate::factory::Queued;
use crate::transcript::now_ms;

const SCHEMA: &str = "
-- Everything an agent was sent: the person's messages and events.
CREATE TABLE messages (
    id INTEGER PRIMARY KEY,
    agent TEXT NOT NULL,
    -- person, factory, agent or task
    source TEXT NOT NULL,
    -- Who sent it: an agent's name, a task's id, Factory; '' for the person.
    sender TEXT NOT NULL,
    sender_id TEXT NOT NULL,
    -- One line for people; '' for the person's messages.
    summary TEXT NOT NULL,
    -- What the agent reads.
    text TEXT NOT NULL,
    -- Milliseconds since 1970.
    created INTEGER NOT NULL,
    -- When the agent got it, and in which run.
    delivered INTEGER,
    run INTEGER,
    -- When it was dropped instead: the person stopped the agent, the agent
    -- was deleted, or its model couldn't run.
    dropped INTEGER
);
CREATE INDEX messages_by_agent ON messages (agent, id);

-- Each stretch of work: from an agent taking a message until it has nothing
-- left to do.
CREATE TABLE runs (
    id INTEGER PRIMARY KEY,
    agent TEXT NOT NULL,
    -- The version of Factory that ran it.
    version TEXT NOT NULL,
    started INTEGER NOT NULL,
    ended INTEGER,
    -- finished, stopped (by the person), deleted (the agent was), or
    -- interrupted (Factory stopped; the agent carried on in a new run)
    outcome TEXT
);
CREATE INDEX runs_by_agent ON runs (agent, id);

-- Commands agents ran in the background.
CREATE TABLE tasks (
    id INTEGER PRIMARY KEY,
    agent TEXT NOT NULL,
    -- task-1, task-2… for each agent
    task TEXT NOT NULL,
    command TEXT NOT NULL,
    -- Its process group.
    pid INTEGER NOT NULL,
    log TEXT NOT NULL,
    started INTEGER NOT NULL,
    ended INTEGER,
    -- exit 0, signal SIGTERM, timed out, stopped…
    status TEXT
);

-- What the app shows, the same on every device: selected_agent,
-- focused_project and open_panel; projects_collapsed and chats_collapsed
-- ('1' when the sidebar's section is folded away, left out when open);
-- max_open_panes (Settings → Display's pane limit, left out for the default).
CREATE TABLE state (key TEXT PRIMARY KEY, value TEXT NOT NULL);
-- Open folders in each project's explorer.
CREATE TABLE expanded (project TEXT NOT NULL, folder TEXT NOT NULL, PRIMARY KEY (project, folder));
-- Projects whose explorer shows everything, hidden files included.
CREATE TABLE show_all (project TEXT PRIMARY KEY);
";

/// Changes to the schema since `SCHEMA`, in order: database version n+1 has
/// the first n+1 of them. Older backends (after a rollback) ignore tables they
/// don't know.
const MIGRATIONS: [&str; 207] = [
    "
-- Agents with a run that finished or failed since the person last opened them.
CREATE TABLE unseen (agent TEXT PRIMARY KEY);
",
    "
-- The Checklist extension: each agent's items as they are now…
CREATE TABLE checklist_items (
    agent TEXT NOT NULL,
    -- #1, #2… for each agent
    id INTEGER NOT NULL,
    text TEXT NOT NULL,
    -- open, in_progress, done or dropped
    status TEXT NOT NULL,
    -- The agent on it; '' when unassigned.
    owner TEXT NOT NULL,
    created INTEGER NOT NULL,
    updated INTEGER NOT NULL,
    PRIMARY KEY (agent, id)
);
-- …and everything that happened to them, never changed afterwards.
CREATE TABLE checklist_events (
    seq INTEGER PRIMARY KEY,
    agent TEXT NOT NULL,
    item INTEGER NOT NULL,
    time INTEGER NOT NULL,
    -- Who did it: an agent id; '' for the person.
    actor TEXT NOT NULL,
    -- created, status, owner, edited or note
    kind TEXT NOT NULL,
    -- The new status, owner or text, or the note.
    value TEXT NOT NULL
);
CREATE INDEX checklist_events_by_item ON checklist_events (agent, item, seq);
CREATE INDEX checklist_events_by_time ON checklist_events (time);
",
    "
-- Agents whose nested agents are folded away in the sidebar.
CREATE TABLE collapsed (agent TEXT PRIMARY KEY);
",
    crate::extensions::memory::SCHEMA,
    "
-- Project folders whose agents are folded away in the sidebar.
CREATE TABLE collapsed_folders (project TEXT NOT NULL, folder TEXT NOT NULL, PRIMARY KEY (project, folder));
",
    "
-- The extension whose panel is open beside each agent. The panel that was
-- open for everyone stays open beside the agent that was selected.
CREATE TABLE open_panels (agent TEXT PRIMARY KEY, extension TEXT NOT NULL);
INSERT INTO open_panels (agent, extension)
    SELECT selected.value, panel.value FROM state AS selected, state AS panel
    WHERE selected.key = 'selected_agent' AND panel.key = 'open_panel';
",
    "
-- When admin agents were told a task had run long; null until then.
ALTER TABLE tasks ADD COLUMN alerted INTEGER;
",
    crate::extensions::monitors::SCHEMA,
    crate::characters::SCHEMA,
    crate::proposals::SCHEMA,
    crate::extensions::viewer::SCHEMA,
    crate::account::analytics::SCHEMA,
    "
-- The device the person sent a message from, as JSON ({\"device\", \"kind\"});
-- null for events, and for messages from before it.
ALTER TABLE messages ADD COLUMN sent_from TEXT;
",
    "
-- The id the person's app made up for the message; null without one.
ALTER TABLE messages ADD COLUMN client_id TEXT;
",
    "
-- The files the person attached to the message, as JSON; null without any.
ALTER TABLE messages ADD COLUMN attachments TEXT;
",
    crate::annotations::SCHEMA,
    crate::annotations::SUGGESTIONS,
    crate::usage_report::SCHEMA,
    crate::extensions::devices::SCHEMA,
    crate::onboarding::SCHEMA,
    crate::pipe_link::SCHEMA,
    crate::pipes::SCHEMA,
    crate::speech::voice::SCHEMA,
    crate::extensions::ask::SCHEMA,
    crate::chats::SCHEMA,
    crate::move_import::SCHEMA,
    crate::pipes::TAINT_VIA,
    crate::extensions::monitors::TAINT,
    crate::extensions::checklist::BLOCKED_ON,
    crate::pipes::start::SCHEMA,
    crate::extensions::checklist::GOALS,
    crate::extensions::viewer::FOCUS,
    crate::extensions::ask::REVIEW,
    crate::notify::SCHEMA,
    crate::extensions::swarm::WATCH,
    crate::extensions::ask::DRAWINGS,
    crate::account::analytics::HEALTH,
    crate::apps::pins::SCHEMA,
    crate::needs_you::SCHEMA,
    crate::extensions::agents::provenance::SCHEMA,
    crate::extensions::checklist::WAITS,
    crate::needs_you::NOTES,
    crate::user_apps::SCHEMA,
    crate::browser::SCHEMA,
    crate::user_apps::dms::SCHEMA,
    crate::ink::layers::SCHEMA,
    crate::annotations::ink::SCHEMA,
    crate::presentation::SCHEMA,
    crate::user_apps::dms::SENDS,
    crate::extensions::agents::quiet::SCHEMA,
    crate::diagnostics::CONNECTION,
    crate::diagnostics::SCHEMA,
    crate::user_apps::dms::sends::SEQUENCES,
    crate::pipes::curator::SCHEMA,
    crate::pipes::identity::SCHEMA,
    crate::pipe_link::OUTBOX_AGENT_SQL,
    crate::pipes::handoff::SCHEMA,
    crate::pipes::spend::SCHEMA,
    crate::extensions::ask::HELD,
    "
-- The person's reply on a checklist item (factory_agent::ChecklistItemRef,
-- as JSON); null for any other message.
ALTER TABLE messages ADD COLUMN checklist_item TEXT;
",
    crate::pipes::handoff::types::SCHEMA,
    crate::extensions::ask::STEPS,
    crate::extensions::viewer::OPENED,
    crate::extensions::checklist::CARD_ITEMS,
    crate::extensions::checklist::DISMISSED_CARD,
    crate::apps::bundled::SCHEMA,
    crate::apps::access::SCHEMA,
    crate::apps::changes::SCHEMA,
    crate::usage_switch::SCHEMA,
    crate::extensions::models::SCHEMA,
    crate::keep_awake::SCHEMA,
    crate::pipes::groups::SCHEMA,
    crate::fork::history::SCHEMA,
    crate::usage_switch::HOLD,
    crate::usage_switch::AUTO,
    crate::extensions::ask::REPLIED,
    crate::proposals::REPLIED,
    crate::lid_closed::SCHEMA,
    crate::user_apps::REPLIED,
    crate::apps::access::REPLIED,
    crate::pipes::REPLIED,
    crate::catalog::SCHEMA,
    crate::pipes::SELECTED,
    crate::pipes::groups::LAST,
    crate::extensions::ask::CLEARS,
    crate::extensions::ask::CLEARS_INCARNATION,
    crate::repeats::INDEX,
    "
-- The background tasks still running, found without reading every task
-- (#402): what the vault shows as each grant's running tasks, read every
-- time the Workspace is built.
CREATE INDEX tasks_running ON tasks (agent, task) WHERE ended IS NULL;
",
    crate::upgrades::SCHEMA,
    crate::upgrades::CATCH_UP,
    crate::pipes::senders::SCHEMA,
    crate::extensions::ask::WITHDRAWN,
    crate::proposals::WITHDRAWN,
    crate::extensions::ask::UPDATED,
    crate::proposals::UPDATED,
    crate::extensions::ask::ACTION,
    crate::extensions::ask::ACTION_WORDS,
    crate::extensions::ask::THREAD,
    crate::proposal_grants::SCHEMA,
    crate::service::SCHEMA,
    crate::pipes::shares::SCHEMA,
    crate::pipes::share_listener::SCHEMA,
    crate::lid_closed::SET_BIT,
    crate::account::relay_token::SCHEMA,
    crate::vault::given_up::SCHEMA,
    crate::extensions::ask::ACTION_ERROR,
    crate::history::record::SCHEMA,
    crate::history::NODES,
    crate::extensions::resources::SCHEMA,
    crate::pipes::shares::REACH_STATE,
    crate::pipes::identity::OWN_REGISTRATION,
    crate::command_cards::SCHEMA,
    crate::pipes::SHARE_LINES,
    crate::errands::SCHEMA,
    crate::pipes::identity::CHANGE_IAT,
    crate::browser_host::downloads::SCHEMA,
    "
-- Read every time the Workspace is built and by the reminder loop, without
-- reading every row ever kept (#490): each agent's unread quiet copies, and
-- the checklist items by status (blocked, parked).
CREATE INDEX quiet_copies_unread ON quiet_copies (agent) WHERE read IS NULL;
CREATE INDEX checklist_items_by_status ON checklist_items (status);
",
    "
-- The folder a background task started in (friend bug #44: after a restart
-- that ended it, its agent is told where it ran); null for tasks before it.
ALTER TABLE tasks ADD COLUMN folder TEXT;
",
    crate::focus_mode::SCHEMA,
    crate::answered_on::SCHEMA,
    crate::notify::alerts::SCHEMA,
    "
-- History's messages_history index was built here, before Claktory
-- listened; it's one of LATE_INDEXES now.
",
    crate::pipes::shares::EXPIRY,
    crate::extensions::ask::FOLLOWS_FILE,
    crate::given_up::SCHEMA,
    crate::protected::SCHEMA,
    crate::account::recovery::SCHEMA,
    crate::vault::saved::SCHEMA,
    crate::errands::OUTSIDE_READ,
    crate::errands::CACHE_OWED,
    crate::notify::alerts::ALSO_FROM,
    crate::extensions::checklist::STALE,
    crate::browser_switches::SCHEMA,
    crate::errands::RETIRED,
    crate::seals::SCHEMA,
    crate::seals::DELETED,
    crate::notify::alerts::DEVICE_ID,
    crate::activity::SCHEMA,
    crate::activity::origin::SCHEMA,
    crate::extensions::resources::TOLD,
    crate::extensions::ask::AWAITS,
    crate::focus_layout::SCHEMA,
    crate::review_since::SCHEMA,
    crate::account::joins::SCHEMA,
    crate::browser_hours::SCHEMA,
    crate::pipes::identity::CHANGE_SEEN,
    crate::onboarding::FIRST_START,
    crate::upgrades::HOLDS,
    crate::since::SCHEMA,
    "
-- When each background task is stopped at its time limit, in ms since 1970,
-- so a task Claktory takes up again after a restart keeps it.
ALTER TABLE tasks ADD COLUMN deadline INTEGER;
",
    crate::rehide::SCHEMA,
    crate::proposal_grants::REVIEWED,
    crate::pipes::BOUND,
    crate::computers::SCHEMA,
    crate::computers::checkouts::SCHEMA,
    crate::proposals::TITLED,
    crate::extensions::ask::CHOICES,
    crate::rehide::PIPES,
    crate::held::SCHEMA,
    crate::rehide::FREE_PAGES,
    crate::feed::SCHEMA,
    crate::extensions::agents::unreached::SCHEMA,
    crate::org::door::SCHEMA,
    crate::annotations::ON_COMPUTERS,
    crate::annotations::RESOLVED_AND_SEEN,
    crate::computers::requests::SCHEMA,
    crate::computers::checkouts::NAMED,
    crate::notify::alerts::READ_ON_WINDOWS,
    crate::vault::saved::ON_COMPUTER,
    crate::trees::queue::SCHEMA,
    crate::extensions::checklist::team::LANDED,
    crate::presentation::CHECKLIST_TEAM,
    crate::update::requests::SCHEMA,
    crate::provider_requests::SCHEMA,
    crate::rooms::SCHEMA,
    crate::errands::OUTSIDE_READ_GONE,
    crate::pipes::UNGIVEN_HOLDS,
    crate::trees::queue::ITEM,
    crate::vault::org_share::SCHEMA,
    crate::org::history::SCHEMA,
    crate::feed::SEEN,
    crate::org::bootstrap::SCHEMA,
    crate::vault::saved::TRIES,
    crate::browser_switches::STOPS,
    crate::extensions::checklist::CHAINS,
    crate::sandbox::SCHEMA,
    crate::notify::alerts::CONTAINMENT,
    crate::notify::alerts::CONTAINMENT_NOTICE,
    crate::sandbox::BEFORE_DEFAULT,
    crate::capabilities::SCHEMA,
    crate::extensions::docker::GRANTS,
    crate::computers::org_create::SCHEMA,
    crate::org::requests::SCHEMA,
    crate::org::bootstrap::CHAT,
    crate::org::chat::SCHEMA,
    crate::extensions::ask::CLOSED,
    crate::needs_you::CLOSED,
    crate::feed::up::SCHEMA,
    crate::sign_in_origins::SCHEMA,
    crate::seats::org::SCHEMA,
    crate::org::deploy::SCHEMA,
    crate::seats::member::SCHEMA,
    crate::extensions::resources::series::SCHEMA,
    crate::heavy::TASKS_HEAVY,
    crate::heavy::COMPUTERS_HEAVY,
    crate::presentation::CHECKLIST_LAYOUT,
    crate::computers::SAID,
];

/// The database held (`Store::db`).
pub(crate) struct Db<'a>(MutexGuard<'a, Connection>);

impl std::ops::Deref for Db<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        &self.0
    }
}

impl std::ops::DerefMut for Db<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        &mut self.0
    }
}

impl Drop for Db<'_> {
    fn drop(&mut self) {
        crate::locking::order::database_released();
    }
}

/// Migrations from this one on add no index to a table that grows with
/// every message or run (`no_migration_indexes_a_growing_table`).
#[cfg(test)]
const FIRST_WITHOUT_BIG_INDEXES: usize = 121;

/// Indexes on tables that grow with every message or run, built a while
/// after Claktory listens (`Store::build_late_indexes`, from History's
/// warm-up), never in a migration: building one reads the whole table,
/// which with years of history can take long enough that a new version
/// misses the update's trial (update.rs `TRIAL`) and is rolled back, on
/// every try. What reads with them is
/// as right without them, only slower.
pub(crate) const LATE_INDEXES: [(&str, &str); 3] = [
    // History reads every message from it, never their texts.
    ("messages_history", "CREATE INDEX IF NOT EXISTS messages_history ON messages (id, created, agent, source, sender_id, send_id, quiet, reply_to, intent)"),
    // The few messages not delivered yet, read at every start (`waiting`).
    ("messages_waiting", "CREATE INDEX IF NOT EXISTS messages_waiting ON messages (id) WHERE delivered IS NULL AND dropped IS NULL"),
    // Runs not ended, read at every start (`interrupted_runs`).
    ("runs_open", "CREATE INDEX IF NOT EXISTS runs_open ON runs (id) WHERE ended IS NULL"),
];

/// A background task as recorded.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TaskRow {
    pub agent: String,
    pub task: String,
    pub command: String,
    pub pid: u32,
    pub log: String,
    pub started: i64,
    /// None while it runs.
    pub ended: Option<i64>,
    /// "exit 0", "signal SIGTERM", "stopped by Rivet"…; None while it runs.
    pub status: Option<String>,
}

impl TaskRow {
    fn read(row: &rusqlite::Row<'_>) -> Result<TaskRow, rusqlite::Error> {
        Ok(TaskRow {
            agent: row.get(0)?,
            task: row.get(1)?,
            command: row.get(2)?,
            pid: row.get(3)?,
            log: row.get(4)?,
            started: row.get(5)?,
            ended: row.get(6)?,
            status: row.get(7)?,
        })
    }
}

/// By agent: when its latest run started, and when its latest run ended.
pub(crate) type RunTimes = std::collections::HashMap<String, (Option<i64>, Option<i64>)>;

/// A run Claktory stopped in the middle of: the version that ran it, when
/// it started, and where its work was asked from.
pub(crate) struct Interrupted {
    pub version: String,
    pub started: i64,
    pub origin: Option<crate::activity::origin::Origin>,
}

/// How a message reached the agent, or didn't.
pub(crate) enum Outcome {
    Delivered { run: Option<i64> },
    Dropped,
}

pub(crate) struct Store {
    db: Mutex<Connection>,
    /// The runs table's latest start and end by agent, read from it once and
    /// kept up to date as runs start and end, so the reminders that ask every
    /// few seconds don't scan the whole history. Taken only after `db` is
    /// released by writers; `run_times` takes it first.
    run_times: Mutex<Option<RunTimes>>,
    /// Model calls counted, written together (`crate::calls`): read them
    /// after `write_calls`.
    pub(crate) calls: crate::calls::Calls,
}

/// Tests: makes the database at `path` as a release from before `table` had
/// a migration of its own left it: the schema and every migration before
/// that one, and nothing after, so the next start runs that one and each
/// after it once, as on a Claktory that old.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn old_database_for_tests(path: &std::path::Path, table: &str) {
    let migration = match table {
        "browser_stops" => crate::browser_switches::STOPS,
        "secrets_save_tries" => crate::vault::saved::TRIES,
        _ => panic!("no migration of its own makes {table}"),
    };
    let before = MIGRATIONS.iter().position(|each| *each == migration).expect("one of MIGRATIONS");
    std::fs::create_dir_all(path.parent().expect("its folder")).expect("its folder made");
    let db = Connection::open(path).expect("a database");
    migrate(&db, SCHEMA, &MIGRATIONS[..before]).expect("migrated as it was");
}

/// The schema version this backend writes: a database above it was made by
/// a newer one.
pub(crate) fn schema_version() -> i64 {
    MIGRATIONS.len() as i64 + 1
}

/// Creates version 1 when needed, then applies later schemas in order, each in its own transaction.
pub(crate) fn migrate(db: &Connection, schema: &str, migrations: &[&str]) -> rusqlite::Result<()> {
    let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 0 {
        db.execute_batch(&format!("BEGIN; {schema} PRAGMA user_version = 1; COMMIT;"))?;
    }
    for (index, migration) in migrations.iter().enumerate() {
        let target = index as i64 + 2;
        if version < target {
            db.execute_batch(&format!("BEGIN; {migration} PRAGMA user_version = {target}; COMMIT;"))?;
        }
    }
    Ok(())
}

/// Prepares an uncached query and collects rows in order, stopping at the first error.
pub(crate) fn query<T>(
    db: &Connection,
    sql: &str,
    parameters: impl rusqlite::Params,
    read: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> rusqlite::Result<Vec<T>> {
    let mut statement = db.prepare(sql)?;
    statement.query_map(parameters, read)?.collect()
}

/// Positional row readers: convert columns in order, returning the first error.
pub(crate) fn row2<A: FromSql, B: FromSql>(row: &Row<'_>) -> rusqlite::Result<(A, B)> {
    Ok((row.get(0)?, row.get(1)?))
}

pub(crate) fn row3<A: FromSql, B: FromSql, C: FromSql>(row: &Row<'_>) -> rusqlite::Result<(A, B, C)> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
}

pub(crate) fn row4<A: FromSql, B: FromSql, C: FromSql, D: FromSql>(row: &Row<'_>) -> rusqlite::Result<(A, B, C, D)> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
}

/// Each agent's latest run start and end, over the whole runs table.
fn read_run_times(db: &Connection) -> rusqlite::Result<RunTimes> {
    let mut statement = db.prepare("SELECT agent, MAX(started), MAX(ended) FROM runs GROUP BY agent")?;
    let mut rows = statement.query([])?;
    let mut times = RunTimes::new();
    while let Some(row) = rows.next()? {
        times.insert(row.get(0)?, (row.get(1)?, row.get(2)?));
    }
    Ok(times)
}

impl Store {
    pub(crate) fn open(path: &Path) -> Result<Store, rusqlite::Error> {
        let db = Connection::open(path)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        // What's deleted or written over is zeroed, not left in free space
        // where reading the file's bytes would find it (`crate::rehide`).
        db.pragma_update(None, "secure_delete", "ON")?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        migrate(&db, SCHEMA, &MIGRATIONS)?;
        Ok(Store { db: Mutex::new(db), run_times: Mutex::new(None), calls: crate::calls::Calls::default() })
    }

    /// The database, held until the guard goes: take the workspace
    /// (`Factory::lock`) before it, never while holding it
    /// (`crate::locking::order`).
    pub(crate) fn db(&self) -> Db<'_> {
        let guard = self.db.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::locking::order::database_taken();
        Db(guard)
    }

    /// Builds the LATE_INDEXES not there yet, one at a time, on the store's
    /// own connection, held meanwhile: a write waits for it rather than
    /// meeting a locked database. How many it built.
    pub(crate) fn build_late_indexes(&self) -> Result<usize, rusqlite::Error> {
        let mut built = 0;
        for (name, sql) in LATE_INDEXES {
            let db = self.db();
            let there: i64 = db.query_row("SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = ?1", [name], |row| row.get(0))?;
            if there > 0 {
                continue;
            }
            let started = std::time::Instant::now();
            db.execute_batch(sql)?;
            tracing::info!(index = name, took = ?started.elapsed(), "built an index");
            built += 1;
        }
        Ok(built)
    }

    /// Writes the model calls counted so far (`crate::calls`): before
    /// anything reads `model_usage`, `agent_usage` or `runs.last_call`, and
    /// before Claktory stops. Never with `db` held.
    pub fn write_calls(&self) {
        self.calls.write(&mut self.db());
    }

    /// Records a message for an agent; returns its id.
    pub(crate) fn add_message(&self, agent: &str, queued: &Queued) -> Result<i64, rusqlite::Error> {
        insert_message(&self.db(), agent, queued)
    }

    /// `add_message`, with what `also` writes in the same transaction:
    /// both, or neither.
    pub(crate) fn add_message_with<E: From<rusqlite::Error>>(
        &self,
        agent: &str,
        queued: &Queued,
        also: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<(), E>,
    ) -> Result<i64, E> {
        let mut db = self.db();
        let transaction = db.transaction()?;
        let id = insert_message(&transaction, agent, queued)?;
        also(&transaction)?;
        transaction.commit()?;
        Ok(id)
    }

    /// A voice message's transcription changed: what was heard, and how.
    pub(crate) fn set_voice(&self, id: i64, text: &str, voice: &crate::speech::voice::Voice) -> Result<(), rusqlite::Error> {
        let voice = serde_json::to_string(voice).unwrap_or_default();
        self.db().execute("UPDATE messages SET text = ?2, voice = ?3 WHERE id = ?1", params![id, text, voice])?;
        Ok(())
    }

    pub(crate) fn settle(&self, messages: &[Queued], outcome: Outcome) -> Result<(), rusqlite::Error> {
        let mut db = self.db();
        let transaction = db.transaction()?;
        let now = now_ms();
        for queued in messages {
            match outcome {
                Outcome::Delivered { run } => transaction
                    .execute("UPDATE messages SET delivered = ?2, run = ?3, dropped = NULL WHERE id = ?1", params![queued.id, now, run])?,
                Outcome::Dropped => {
                    transaction.execute("UPDATE messages SET dropped = ?2, delivered = NULL WHERE id = ?1", params![queued.id, now])?
                }
            };
        }
        transaction.commit()
    }

    /// Messages not yet delivered or dropped, oldest first, by agent.
    pub(crate) fn waiting(&self) -> Result<BTreeMap<String, Vec<Queued>>, rusqlite::Error> {
        let db = self.db();
        let mut statement = db.prepare(
            "SELECT id, agent, source, sender, sender_id, summary, text, created, sent_from, client_id, attachments, voice, reply_to, intent, quiet, checklist_item, origin FROM messages WHERE delivered IS NULL AND dropped IS NULL ORDER BY id",
        )?;
        let mut rows = statement.query([])?;
        let mut waiting: BTreeMap<String, Vec<Queued>> = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let source: String = row.get(2)?;
            // An agent's message keeps where it stands (`provenance`), and
            // a quiet one from Claktory stays quiet (a conversation taken
            // back's note, `crate::fork`).
            let reply_to: Option<String> = row.get(12)?;
            let quiet = row.get::<_, Option<i64>>(14)?.is_some();
            let provenance = match reply_to {
                Some(reply_to) if source == "agent" || quiet => Some(factory_agent::Provenance {
                    message: u64::try_from(row.get::<_, i64>(0)?).unwrap_or_default(),
                    reply_to: serde_json::from_str(&reply_to).unwrap_or_default(),
                    intent: row.get::<_, Option<String>>(13)?.unwrap_or_default(),
                    quiet,
                    quiet_note: String::new(),
                }),
                _ => None,
            };
            let event = match source_named(&source) {
                None => None,
                Some(source) => Some(Event {
                    source,
                    from: row.get(3)?,
                    id: row.get(4)?,
                    summary: row.get(5)?,
                    transient: false,
                    pipe_seqs: Vec::new(),
                    provenance,
                }),
            };
            let sent_from: Option<String> = row.get(8)?;
            let sent_from = sent_from.and_then(|from| serde_json::from_str(&from).ok());
            waiting.entry(row.get(1)?).or_default().push(Queued {
                id: row.get(0)?,
                text: row.get(6)?,
                event,
                created: row.get(7)?,
                sent_from,
                client_id: row.get::<_, Option<String>>(9)?.unwrap_or_default(),
                attachments: row.get::<_, Option<String>>(10)?.and_then(|list| serde_json::from_str(&list).ok()).unwrap_or_default(),
                voice: row.get::<_, Option<String>>(11)?.and_then(|voice| serde_json::from_str(&voice).ok()),
                checklist_item: row.get::<_, Option<String>>(15)?.and_then(|item| serde_json::from_str(&item).ok()),
                sent: None,
                held: false,
                origin: crate::activity::origin::Origin::from_json(row.get::<_, Option<String>>(16)?.as_deref()),
            });
        }
        Ok(waiting)
    }

    pub(crate) fn start_run(&self, agent: &str, version: &str) -> Result<i64, rusqlite::Error> {
        let now = now_ms();
        let run = {
            let db = self.db();
            db.execute("INSERT INTO runs (agent, version, started) VALUES (?1, ?2, ?3)", params![agent, version, now])?;
            db.last_insert_rowid()
        };
        self.ran(agent, Some(now), None);
        Ok(run)
    }

    /// Ends the run, and with it its agent's presence: idle from now, failed
    /// or not. Returns the agent and its presence, unless the run had ended
    /// already or ended because the agent is deleted.
    pub(crate) fn end_run(&self, run: i64, outcome: &str) -> Result<Option<(String, Presence)>, rusqlite::Error> {
        let mut db = self.db();
        let transaction = db.transaction()?;
        let now = now_ms();
        let ended =
            transaction.execute("UPDATE runs SET ended = ?2, outcome = ?3 WHERE id = ?1 AND ended IS NULL", params![run, now, outcome])?;
        let mut presence = None;
        let mut agent = None;
        if ended == 1 {
            let of: String = transaction.query_row("SELECT agent FROM runs WHERE id = ?1", [run], |row| row.get(0))?;
            if outcome != "deleted" {
                let now = Presence { idle_since: now, failed: outcome == "failed" };
                crate::characters::set_presence(&transaction, &of, now)?;
                presence = Some((of.clone(), now));
            }
            agent = Some(of);
        }
        transaction.commit()?;
        drop(db);
        if let Some(agent) = agent {
            self.ran(&agent, None, Some(now));
        }
        Ok(presence)
    }

    /// Runs that never ended because Factory stopped: by agent, the version
    /// that was running them. Marks them interrupted.
    /// Runs the last Factory left unfinished, ended now as interrupted: for
    /// each agent, the version that ran it and when it started.
    pub(crate) fn interrupted_runs(&self) -> Result<BTreeMap<String, Interrupted>, rusqlite::Error> {
        let mut db = self.db();
        let transaction = db.transaction()?;
        let mut runs: BTreeMap<String, Interrupted> = BTreeMap::new();
        {
            let mut statement = transaction.prepare("SELECT agent, version, started, origin FROM runs WHERE ended IS NULL ORDER BY id")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let origin = crate::activity::origin::Origin::from_json(row.get::<_, Option<String>>(3)?.as_deref());
                runs.insert(row.get(0)?, Interrupted { version: row.get(1)?, started: row.get(2)?, origin });
            }
        }
        let now = now_ms();
        transaction.execute("UPDATE runs SET ended = ?1, outcome = 'interrupted' WHERE ended IS NULL", [now])?;
        transaction.commit()?;
        drop(db);
        for agent in runs.keys() {
            self.ran(agent, None, Some(now));
        }
        Ok(runs)
    }

    /// Records a task as it starts; a heavy job that waited for a build
    /// slot (recorded with pid 0) is recorded again as it gets one and
    /// starts, with its pid and the line it waited in (`heavy`).
    pub(crate) fn start_task(
        &self,
        agent: &str,
        task: &Task,
        origin: Option<&crate::activity::origin::Origin>,
        heavy: Option<factory_agent::tools::slots::Lane>,
    ) -> Result<(), rusqlite::Error> {
        let heavy = heavy.map(crate::heavy::lane_name);
        if task.pid != 0 {
            let waited = self.db().execute(
                "UPDATE tasks SET pid = ?1, started = ?2, heavy = ?3 WHERE agent = ?4 AND task = ?5 AND pid = 0 AND ended IS NULL",
                params![task.pid, now_ms(), heavy, agent, task.id],
            )?;
            if waited > 0 {
                return Ok(());
            }
        }
        self.db().execute(
            "INSERT INTO tasks (agent, task, command, pid, log, started, folder, origin, deadline, heavy) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                agent,
                task.id,
                task.command,
                task.pid,
                task.log.to_string_lossy(),
                now_ms(),
                task.folder.to_string_lossy(),
                origin.map(crate::activity::origin::Origin::to_json),
                (task.deadline > 0).then(|| i64::try_from(task.deadline).unwrap_or(i64::MAX)),
                heavy
            ],
        )?;
        Ok(())
    }

    /// The running tasks that hold a build slot, with the line each waited
    /// in.
    pub(crate) fn heavy_tasks(&self) -> Result<Vec<(String, String, factory_agent::tools::slots::Lane)>, rusqlite::Error> {
        let rows: Vec<(String, String, String)> =
            query(&self.db(), "SELECT agent, task, heavy FROM tasks WHERE ended IS NULL AND heavy IS NOT NULL", [], row3)?;
        Ok(rows.into_iter().filter_map(|(agent, task, lane)| Some((agent, task, crate::heavy::lane_named(&lane)?))).collect())
    }

    /// The device the run that started `agent`'s task was asked from.
    pub(crate) fn task_origin(&self, agent: &str, task: &str) -> Option<crate::activity::origin::Origin> {
        let stored: Option<Option<String>> = self
            .db()
            .query_row("SELECT origin FROM tasks WHERE agent = ?1 AND task = ?2 ORDER BY id DESC LIMIT 1", [agent, task], |row| row.get(0))
            .optional()
            .ok()
            .flatten();
        crate::activity::origin::Origin::from_json(stored.flatten().as_deref())
    }

    /// The run's origin changed (`crate::activity::origin`), kept so a
    /// restart carries it on.
    pub(crate) fn set_run_origin(&self, run: i64, origin: &crate::activity::origin::Origin) {
        if let Err(error) = self.db().execute("UPDATE runs SET origin = ?2 WHERE id = ?1", params![run, origin.to_json()]) {
            tracing::error!(run, %error, "could not record where a run's work was asked from");
        }
    }

    pub(crate) fn end_task(&self, agent: &str, finished: &Finished) -> Result<(), rusqlite::Error> {
        self.db().execute(
            "UPDATE tasks SET ended = ?3, status = ?4 WHERE agent = ?1 AND task = ?2 AND ended IS NULL",
            params![agent, finished.id, now_ms(), finished.status],
        )?;
        Ok(())
    }

    /// Background tasks that hadn't ended when Factory last stopped, by agent.
    /// Whether the agent's background task runs now.
    pub(crate) fn task_running(&self, agent: &str, task: &str) -> bool {
        self.db()
            .query_row("SELECT 1 FROM tasks WHERE agent = ?1 AND task = ?2 AND ended IS NULL", [agent, task], |_| Ok(()))
            .optional()
            .is_ok_and(|found| found.is_some())
    }

    /// Every background task still running, as (agent, task): what
    /// `task_running` says of each, in one read.
    pub(crate) fn running_set(&self) -> Result<HashSet<(String, String)>, rusqlite::Error> {
        Ok(query(&self.db(), "SELECT agent, task FROM tasks WHERE ended IS NULL", [], row2)?.into_iter().collect())
    }

    /// How many background tasks each agent has running (Agent.tasks_running).
    pub(crate) fn running_counts(&self) -> Result<std::collections::HashMap<String, u32>, rusqlite::Error> {
        Ok(query(&self.db(), "SELECT agent, COUNT(*) FROM tasks WHERE ended IS NULL GROUP BY agent", [], row2)?.into_iter().collect())
    }

    pub(crate) fn running_tasks(&self) -> Result<Vec<(String, Task)>, rusqlite::Error> {
        let db = self.db();
        let mut statement = db.prepare(
            "SELECT agent, task, command, pid, log, started, COALESCE(folder, ''), COALESCE(deadline, 0) FROM tasks WHERE ended IS NULL ORDER BY id",
        )?;
        let mut rows = statement.query([])?;
        let mut tasks = Vec::new();
        while let Some(row) = rows.next()? {
            let log: String = row.get(4)?;
            let started: i64 = row.get(5)?;
            let task = Task {
                id: row.get(1)?,
                command: row.get(2)?,
                pid: row.get(3)?,
                log: log.into(),
                started: u64::try_from(started).unwrap_or(0),
                folder: row.get::<_, String>(6)?.into(),
                deadline: u64::try_from(row.get::<_, i64>(7)?).unwrap_or(0),
            };
            tasks.push((row.get(0)?, task));
        }
        Ok(tasks)
    }

    /// Background tasks, newest first: those of `agent` (every agent's
    /// with None) that are running, or ended since `ended_since`.
    pub(crate) fn tasks(&self, agent: Option<&str>, ended_since: i64) -> Result<Vec<TaskRow>, rusqlite::Error> {
        let db = self.db();
        query(
            &db,
            "SELECT agent, task, command, pid, log, started, ended, status FROM tasks
             WHERE (?1 IS NULL OR agent = ?1) AND (ended IS NULL OR ended >= ?2) ORDER BY id DESC",
            params![agent, ended_since],
            TaskRow::read,
        )
    }

    /// Running background tasks that started before `before` and that admin
    /// agents weren't told of yet, oldest first.
    pub(crate) fn long_tasks(&self, before: i64) -> Result<Vec<TaskRow>, rusqlite::Error> {
        let db = self.db();
        query(
            &db,
            "SELECT agent, task, command, pid, log, started, ended, status FROM tasks
             WHERE ended IS NULL AND alerted IS NULL AND started < ?1 ORDER BY id",
            [before],
            TaskRow::read,
        )
    }

    pub(crate) fn task_alerted(&self, agent: &str, task: &str) -> Result<(), rusqlite::Error> {
        self.db()
            .execute("UPDATE tasks SET alerted = ?3 WHERE agent = ?1 AND task = ?2 AND ended IS NULL", params![agent, task, now_ms()])?;
        Ok(())
    }

    /// When each agent's latest run started, and when its latest run ended:
    /// read from the runs table the first time, then kept in memory.
    pub(crate) fn run_times(&self) -> Result<RunTimes, rusqlite::Error> {
        let mut cached = self.run_times.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(times) = &*cached {
            return Ok(times.clone());
        }
        let times = read_run_times(&self.db())?;
        *cached = Some(times.clone());
        Ok(times)
    }

    /// A run of the agent started or ended at these times: the latest of
    /// each is kept, as MAX over the table would give. Nothing to do before
    /// `run_times` first reads the table, which will see it.
    fn ran(&self, agent: &str, started: Option<i64>, ended: Option<i64>) {
        let mut cached = self.run_times.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(times) = cached.as_mut() else { return };
        let (latest_start, latest_end) = times.entry(agent.to_owned()).or_default();
        *latest_start = (*latest_start).max(started);
        *latest_end = (*latest_end).max(ended);
    }

    pub(crate) fn state(&self) -> Result<State, rusqlite::Error> {
        let db = self.db();
        let value = |key: &str| db.query_row("SELECT value FROM state WHERE key = ?1", [key], |row| row.get::<_, String>(0)).optional();
        let mut state = State {
            selected_agent: value("selected_agent")?,
            focused_project: value("focused_project")?,
            explorer: BTreeMap::new(),
            unseen: BTreeSet::new(),
            open_panels: BTreeMap::new(),
            collapsed: BTreeSet::new(),
            collapsed_folders: BTreeSet::new(),
            // One project id a line, in the key-value table: no table of its
            // own, so nothing changes for a backend rolled back to.
            collapsed_projects: value("collapsed_projects")?
                .map(|ids| ids.lines().filter(|id| !id.is_empty()).map(str::to_owned).collect())
                .unwrap_or_default(),
            collapsed_project_groups: value("collapsed_project_groups")?
                .map(|ids| ids.lines().filter(|id| !id.is_empty()).map(str::to_owned).collect())
                .unwrap_or_default(),
            projects_collapsed: value("projects_collapsed")?.as_deref() == Some("1"),
            chats_collapsed: value("chats_collapsed")?.as_deref() == Some("1"),
            max_open_panes: value("max_open_panes")?.and_then(|value| value.parse().ok()).unwrap_or(0),
        };
        let mut statement = db.prepare("SELECT project, folder FROM expanded ORDER BY project, folder")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            state.explorer.entry(row.get(0)?).or_default().expanded.insert(row.get(1)?);
        }
        let mut statement = db.prepare("SELECT project FROM show_all")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            state.explorer.entry(row.get(0)?).or_default().show_all = true;
        }
        let mut statement = db.prepare("SELECT agent FROM unseen")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            state.unseen.insert(row.get(0)?);
        }
        let mut statement = db.prepare("SELECT agent FROM collapsed")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            state.collapsed.insert(row.get(0)?);
        }
        let mut statement = db.prepare("SELECT agent, extension FROM open_panels")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            state.open_panels.insert(row.get(0)?, row.get(1)?);
        }
        let mut statement = db.prepare("SELECT project, folder FROM collapsed_folders")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            state.collapsed_folders.insert((row.get(0)?, row.get(1)?));
        }
        Ok(state)
    }

    pub(crate) fn save_state(&self, state: &State) -> Result<(), rusqlite::Error> {
        let mut db = self.db();
        let transaction = db.transaction()?;
        transaction
            .execute_batch("DELETE FROM state; DELETE FROM expanded; DELETE FROM show_all; DELETE FROM unseen; DELETE FROM collapsed; DELETE FROM collapsed_folders; DELETE FROM open_panels;",
        )?;
        // `open_panel` keeps the selected agent's, for an older Factory after a rollback.
        let open_panel = state.selected_agent.as_ref().and_then(|agent| state.open_panels.get(agent)).cloned();
        let folded = |collapsed: bool| collapsed.then(|| "1".to_owned());
        let (projects_collapsed, chats_collapsed) = (folded(state.projects_collapsed), folded(state.chats_collapsed));
        let max_open_panes = (state.max_open_panes != 0).then(|| state.max_open_panes.to_string());
        let collapsed_projects =
            (!state.collapsed_projects.is_empty()).then(|| state.collapsed_projects.iter().cloned().collect::<Vec<_>>().join("\n"));
        let collapsed_project_groups = (!state.collapsed_project_groups.is_empty())
            .then(|| state.collapsed_project_groups.iter().cloned().collect::<Vec<_>>().join("\n"));
        for (key, value) in [
            ("selected_agent", &state.selected_agent),
            ("focused_project", &state.focused_project),
            ("open_panel", &open_panel),
            ("projects_collapsed", &projects_collapsed),
            ("chats_collapsed", &chats_collapsed),
            ("max_open_panes", &max_open_panes),
            ("collapsed_projects", &collapsed_projects),
            ("collapsed_project_groups", &collapsed_project_groups),
        ] {
            if let Some(value) = value {
                transaction.execute("INSERT INTO state (key, value) VALUES (?1, ?2)", [key, value])?;
            }
        }
        for (project, FolderView { expanded, show_all }) in &state.explorer {
            for folder in expanded {
                transaction.execute("INSERT INTO expanded (project, folder) VALUES (?1, ?2)", [project, folder])?;
            }
            if *show_all {
                transaction.execute("INSERT INTO show_all (project) VALUES (?1)", [project])?;
            }
        }
        for agent in &state.unseen {
            transaction.execute("INSERT INTO unseen (agent) VALUES (?1)", [agent])?;
        }
        for agent in &state.collapsed {
            transaction.execute("INSERT INTO collapsed (agent) VALUES (?1)", [agent])?;
        }
        for (agent, extension) in &state.open_panels {
            transaction.execute("INSERT INTO open_panels (agent, extension) VALUES (?1, ?2)", [agent, extension])?;
        }
        for (project, folder) in &state.collapsed_folders {
            transaction.execute("INSERT INTO collapsed_folders (project, folder) VALUES (?1, ?2)", [project, folder])?;
        }
        transaction.commit()
    }
}

/// Records `queued` for `agent` in `db`: its id.
fn insert_message(db: &Connection, agent: &str, queued: &Queued) -> Result<i64, rusqlite::Error> {
    let source = source_of(queued.event.as_ref());
    let (sender, sender_id, summary) = match &queued.event {
        None => ("", "", ""),
        Some(event) => (event.from.as_str(), event.id.as_str(), event.summary.as_str()),
    };
    let sent_from = queued.sent_from.as_ref().and_then(|from| serde_json::to_string(from).ok());
    let client_id = Some(queued.client_id.as_str()).filter(|id| !id.is_empty());
    let attachments = Some(&queued.attachments).filter(|list| !list.is_empty()).and_then(|list| serde_json::to_string(list).ok());
    let voice = queued.voice.as_ref().and_then(|voice| serde_json::to_string(voice).ok());
    let checklist_item = queued.checklist_item.as_ref().and_then(|item| serde_json::to_string(item).ok());
    // An agent's message: where it stands (`extensions::agents::provenance`).
    let provenance = queued.event.as_ref().and_then(|event| event.provenance.as_ref());
    let sent = queued.sent.as_ref();
    let reply_to = provenance.map(|provenance| serde_json::json!(provenance.reply_to).to_string());
    let intent = provenance.map(|provenance| provenance.intent.as_str());
    // Sent quietly (`extensions::agents::quiet`): NULL when not.
    let quiet = provenance.is_some_and(|provenance| provenance.quiet).then_some(1);
    let origin = queued.origin.as_ref().map(crate::activity::origin::Origin::to_json);
    db.execute(
        "INSERT INTO messages (agent, source, sender, sender_id, summary, text, created, sent_from, client_id, attachments, voice, send_id, sender_run, reply_to, intent, taint, quiet, checklist_item, origin)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
        params![
            agent,
            source,
            sender,
            sender_id,
            summary,
            queued.text,
            queued.created,
            sent_from,
            client_id,
            attachments,
            voice,
            sent.map(|sent| sent.send_id.as_str()),
            sent.and_then(|sent| sent.sender_run),
            reply_to,
            intent,
            sent.map(|_| "{}"),
            quiet,
            checklist_item,
            origin,
        ],
    )?;
    Ok(db.last_insert_rowid())
}

/// How messages.source names who a message is from.
pub(crate) fn source_of(event: Option<&Event>) -> &'static str {
    event.map_or("person", |event| source_name(event.source))
}

fn source_name(source: EventSource) -> &'static str {
    match source {
        EventSource::Host => "factory",
        EventSource::Agent => "agent",
        EventSource::Task => "task",
        EventSource::Monitor => "monitor",
        EventSource::App => "app",
        EventSource::Pipe => "pipe",
    }
}

/// None for the person.
fn source_named(name: &str) -> Option<EventSource> {
    match name {
        "factory" => Some(EventSource::Host),
        "agent" => Some(EventSource::Agent),
        "task" => Some(EventSource::Task),
        "monitor" => Some(EventSource::Monitor),
        "app" => Some(EventSource::App),
        "pipe" => Some(EventSource::Pipe),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A big table's index in a migration would be built before Claktory
    /// listens: one goes in LATE_INDEXES instead.
    #[test]
    fn no_migration_indexes_a_growing_table() {
        for (at, migration) in MIGRATIONS.iter().enumerate().skip(FIRST_WITHOUT_BIG_INDEXES) {
            let sql = migration.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase().replace(" (", "(");
            for table in ["messages", "runs", "pipe_messages", "map_history", "asks", "proposals", "quiet_copies"] {
                assert!(
                    !(sql.contains("create index") || sql.contains("create unique index")) || !sql.contains(&format!(" on {table}(")),
                    "migration {at} indexes {table}: put it in LATE_INDEXES"
                );
            }
        }
    }

    /// Built late, once; and what reads at every start uses them.
    #[test]
    fn late_indexes_are_built_once_and_used() {
        let store = Store::open(&path()).expect("store");
        assert_eq!(store.build_late_indexes().expect("built"), LATE_INDEXES.len());
        assert_eq!(store.build_late_indexes().expect("again"), 0);
        let db = store.db();
        let plan = |sql: &str| -> String {
            crate::store::query(&db, &format!("EXPLAIN QUERY PLAN {sql}"), [], |row| row.get::<_, String>(3)).expect("plan").join("; ")
        };
        let waiting = plan("SELECT id FROM messages WHERE delivered IS NULL AND dropped IS NULL ORDER BY id");
        assert!(waiting.contains("messages_waiting"), "{waiting}");
        let open = plan("SELECT agent, version, started FROM runs WHERE ended IS NULL ORDER BY id");
        assert!(open.contains("runs_open"), "{open}");
    }

    fn path() -> std::path::PathBuf {
        crate::test_dir::create(&std::env::temp_dir()).join("factory.db")
    }

    #[test]
    fn a_panicking_test_leaves_no_database_or_sidecars() {
        if std::env::var_os("FACTORYD_TEST_KEEP").is_some() {
            return;
        }
        let (send, receive) = std::sync::mpsc::channel();
        let run = std::thread::spawn(move || {
            let path = path();
            let store = Store::open(&path).expect("store");
            send.send(path.clone()).expect("path received");
            store.db().execute("CREATE TABLE fixture (id INTEGER)", []).expect("write to the store");
            panic!("test failed");
        });
        let path = receive.recv().expect("test path");
        assert!(run.join().is_err());
        assert!(!path.parent().expect("fixture directory").exists());
    }

    /// What run_times keeps in memory is what the table says, step by step.
    fn same_as_the_table(store: &Store, step: &str) {
        let table = read_run_times(&store.db()).expect("table");
        assert_eq!(store.run_times().expect("run times"), table, "after {step}");
    }

    #[test]
    fn run_times_kept_in_memory_match_the_runs_table() {
        let path = path();
        let store = Store::open(&path).expect("store");
        // History from before this start, one run ending later than any
        // this test makes: the latest stays the latest.
        let later = now_ms() + 3_600_000;
        store
            .db()
            .execute("INSERT INTO runs (agent, version, started, ended, outcome) VALUES ('ana', 'v', 1000, ?1, 'finished')", [later])
            .expect("old run");
        same_as_the_table(&store, "the first read");
        assert_eq!(store.run_times().expect("run times")["ana"], (Some(1000), Some(later)));

        let first = store.start_run("ana", "v").expect("start");
        let second = store.start_run("bo", "v").expect("start");
        same_as_the_table(&store, "two runs start");
        assert_eq!(store.run_times().expect("run times")["bo"].1, None, "bo's run hasn't ended");
        store.end_run(first, "finished").expect("end");
        store.end_run(first, "stopped").expect("an ended run ends once");
        same_as_the_table(&store, "a run ends");
        store.end_run(second, "deleted").expect("end");
        same_as_the_table(&store, "a deleted agent's run ends");
        let third = store.start_run("cy", "v").expect("start");
        store.start_run("bo", "v").expect("start");
        same_as_the_table(&store, "more runs start");
        let interrupted = store.interrupted_runs().expect("interrupted");
        assert_eq!(interrupted.keys().collect::<Vec<_>>(), ["bo", "cy"]);
        same_as_the_table(&store, "Claktory stopped mid-run");
        store.end_run(third, "finished").expect("an interrupted run stays so");
        same_as_the_table(&store, "an interrupted run ends again");
        let kept = store.run_times().expect("run times");
        drop(store);

        // A restart reads the table again, and finds the same.
        let store = Store::open(&path).expect("store again");
        assert_eq!(store.run_times().expect("run times"), kept, "after a restart");
        store.start_run("cy", "v").expect("start");
        same_as_the_table(&store, "a run starts after the restart");
    }
}
