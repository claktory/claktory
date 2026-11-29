//! Device activity: what each of the person's devices did here, for
//! Settings → Device activity. Written by the backend as it handles a
//! device's request, from the connection's own device (never from what the
//! device says about itself), with the backend's clock; read only by the
//! person's devices. Rows are added and counted on, never changed otherwise
//! or removed before they're 90 days old (the tables' triggers), so a
//! device can't hide what it did, and a device that floods can't push out
//! what came before: past its bound, what it does next is folded into one
//! running row.

mod describe;
pub(crate) mod origin;
mod read;

use std::sync::atomic::{AtomicI64, Ordering};

use factory_protocol::v1;
use rusqlite::{Connection, OptionalExtension, params};

use crate::factory::Factory;
use crate::transcript::now_ms;

pub(crate) use describe::{Described, describe};
pub(crate) use read::{Watch, list};

/// How long rows, sessions and what was opened are kept.
pub(crate) const KEPT_MS: i64 = 90 * 24 * 60 * 60 * 1000;
/// The same action again within this long counts into its row.
const REPEAT_MS: i64 = 10 * 60 * 1000;
/// The rows a device gets in one session, or in one hour outside any,
/// before what it does next is folded into one running row.
pub(crate) const BOUND: i64 = 200;
const HOUR_MS: i64 = 60 * 60 * 1000;

/// This computer's app, and Claktory's own commands on it.
pub(crate) const THIS_COMPUTER: &str = "local";
pub(crate) const COMMANDS: &str = "local:commands";

pub(crate) const SCHEMA: &str = "
-- Device activity (crate::activity): what each of the person's devices did,
-- newest last. Rows are added, then only counted on (count and until_ms
-- rising), and removed only once 90 days old.
CREATE TABLE IF NOT EXISTS device_activity (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at_ms INTEGER NOT NULL,
    until_ms INTEGER NOT NULL,
    count INTEGER NOT NULL,
    device_id TEXT NOT NULL,
    device_name TEXT NOT NULL,
    session_id INTEGER NOT NULL,
    -- What counts as the same action again (crate::activity::describe).
    key TEXT NOT NULL,
    -- The line for one, and for several with {n} for how many.
    text TEXT NOT NULL,
    text_many TEXT NOT NULL,
    -- JSON: the names in the line to show bold.
    bold TEXT NOT NULL,
    about TEXT NOT NULL,
    outcome INTEGER NOT NULL,
    place_kind INTEGER NOT NULL,
    place_id TEXT NOT NULL,
    place_seq INTEGER NOT NULL,
    asked INTEGER NOT NULL,
    -- JSON: the agents it passed through.
    via TEXT NOT NULL,
    folded INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS device_activity_by_device ON device_activity (device_id, id);
CREATE INDEX IF NOT EXISTS device_activity_by_session ON device_activity (session_id, device_id, key);
CREATE INDEX IF NOT EXISTS device_activity_until ON device_activity (until_ms);
CREATE TRIGGER IF NOT EXISTS device_activity_only_counted BEFORE UPDATE ON device_activity
WHEN NEW.id IS NOT OLD.id OR NEW.at_ms IS NOT OLD.at_ms OR NEW.device_id IS NOT OLD.device_id
    OR NEW.device_name IS NOT OLD.device_name OR NEW.session_id IS NOT OLD.session_id OR NEW.key IS NOT OLD.key
    OR NEW.text IS NOT OLD.text OR NEW.text_many IS NOT OLD.text_many OR NEW.bold IS NOT OLD.bold
    OR NEW.about IS NOT OLD.about OR NEW.outcome IS NOT OLD.outcome OR NEW.place_kind IS NOT OLD.place_kind
    OR NEW.place_id IS NOT OLD.place_id OR NEW.place_seq IS NOT OLD.place_seq OR NEW.asked IS NOT OLD.asked
    OR NEW.via IS NOT OLD.via OR NEW.folded IS NOT OLD.folded
    OR NEW.count IS NULL OR NEW.count < OLD.count OR NEW.until_ms IS NULL OR NEW.until_ms < OLD.until_ms
BEGIN SELECT RAISE(ABORT, 'device activity is only ever counted on'); END;
CREATE TRIGGER IF NOT EXISTS device_activity_kept BEFORE DELETE ON device_activity
WHEN OLD.until_ms > CAST(strftime('%s', 'now') AS INTEGER) * 1000 - 7776000000
BEGIN SELECT RAISE(ABORT, 'device activity is kept for 90 days'); END;

-- A device's connections: from, until (0 while connected), and how.
CREATE TABLE IF NOT EXISTS device_sessions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    device_id TEXT NOT NULL,
    from_ms INTEGER NOT NULL,
    until_ms INTEGER NOT NULL,
    path INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS device_sessions_by_device ON device_sessions (device_id, id);
CREATE TRIGGER IF NOT EXISTS device_sessions_only_ended BEFORE UPDATE ON device_sessions
WHEN NEW.id IS NOT OLD.id OR NEW.device_id IS NOT OLD.device_id OR NEW.from_ms IS NOT OLD.from_ms
    OR NEW.path IS NOT OLD.path OR OLD.until_ms != 0 OR NEW.until_ms IS NULL OR NEW.until_ms < OLD.from_ms
BEGIN SELECT RAISE(ABORT, 'a session is only ever ended, once'); END;
CREATE TRIGGER IF NOT EXISTS device_sessions_kept BEFORE DELETE ON device_sessions
WHEN OLD.until_ms = 0 OR OLD.until_ms > CAST(strftime('%s', 'now') AS INTEGER) * 1000 - 7776000000
BEGIN SELECT RAISE(ABORT, 'a session is kept for 90 days'); END;

-- What a session opened, once each, by name: never what was in it.
CREATE TABLE IF NOT EXISTS device_session_opened (
    session_id INTEGER NOT NULL,
    kind INTEGER NOT NULL,
    place_id TEXT NOT NULL,
    name TEXT NOT NULL,
    at_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, kind, place_id)
);
CREATE INDEX IF NOT EXISTS device_session_opened_at ON device_session_opened (at_ms);
CREATE TRIGGER IF NOT EXISTS device_session_opened_never_changed BEFORE UPDATE ON device_session_opened
BEGIN SELECT RAISE(ABORT, 'what a session opened is never changed'); END;
CREATE TRIGGER IF NOT EXISTS device_session_opened_kept BEFORE DELETE ON device_session_opened
WHEN OLD.at_ms > CAST(strftime('%s', 'now') AS INTEGER) * 1000 - 7776000000
BEGIN SELECT RAISE(ABORT, 'what a session opened is kept for 90 days'); END;

-- The devices that have rows, as last seen: the Device menu's names for
-- devices removed since. Not evidence: what a device did is in the rows.
CREATE TABLE IF NOT EXISTS device_activity_devices (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    kind INTEGER NOT NULL,
    platform TEXT NOT NULL,
    added_ms INTEGER NOT NULL,
    endpoint_id TEXT NOT NULL,
    last_ms INTEGER NOT NULL
);
";

/// Who did something: a device, by the id its connection was let in with,
/// and its name then; the session it's in (0 for none).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Actor {
    pub device_id: String,
    pub device_name: String,
    pub session_id: i64,
}

/// One line of Device activity.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Entry {
    /// What counts as the same action again: rows with the same key,
    /// outcome and `about` count into one.
    pub key: String,
    pub text: String,
    /// The line for several, with `{n}` for how many.
    pub text_many: String,
    pub bold: Vec<String>,
    pub about: String,
    pub place: Place,
    /// An agent did it, in a run this device's message started.
    pub asked: bool,
    pub via: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Place {
    pub kind: v1::ActivityPlaceKind,
    pub id: String,
    pub seq: u64,
}

impl Place {
    pub(crate) fn new(kind: v1::ActivityPlaceKind, id: &str) -> Place {
        Place { kind, id: id.to_owned(), seq: 0 }
    }
}

impl Entry {
    /// A line for one action, `{n} times` after it for several.
    pub(crate) fn new(key: impl Into<String>, text: impl Into<String>) -> Entry {
        let text = text.into();
        Entry { key: key.into(), text_many: format!("{text} {{n}} times"), text, ..Entry::default() }
    }

    pub(crate) fn many(mut self, text_many: impl Into<String>) -> Entry {
        self.text_many = text_many.into();
        self
    }

    pub(crate) fn bold<S: Into<String>>(mut self, names: impl IntoIterator<Item = S>) -> Entry {
        self.bold.extend(names.into_iter().map(Into::into).filter(|name: &String| !name.is_empty()));
        self
    }

    pub(crate) fn about(mut self, about: impl Into<String>) -> Entry {
        self.about = about.into();
        self
    }

    pub(crate) fn at(mut self, place: Place) -> Entry {
        self.place = place;
        self
    }
}

/// The activity id of a connection's device: this computer's app and
/// commands by their own names.
pub(crate) fn device_id(connected: &str) -> String {
    match connected {
        crate::authority::TOOL_DEVICE => COMMANDS.to_owned(),
        other => other.to_owned(),
    }
}

/// A device's connection, kept as a session until it ends: from now, with
/// how it came. Also notes the device as last seen. Ok(0) when it couldn't
/// be written (logged): its rows are then kept without a session.
pub(crate) fn start_session(factory: &Factory, device: &v1::ActivityDevice, endpoint_id: &str, path: v1::SessionPath) -> i64 {
    let now = now_ms();
    prune_now_and_then(factory, now);
    let db = factory.store.db();
    let started = (|| -> rusqlite::Result<i64> {
        db.execute(
            "INSERT INTO device_activity_devices (id, name, kind, platform, added_ms, endpoint_id, last_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (id) DO UPDATE SET name = ?2, kind = ?3, platform = ?4, added_ms = ?5,
               endpoint_id = CASE WHEN ?6 = '' THEN endpoint_id ELSE ?6 END, last_ms = ?7",
            params![device.id, device.name, device.kind, device.platform, device.added_ms, endpoint_id, now],
        )?;
        db.execute(
            "INSERT INTO device_sessions (device_id, from_ms, until_ms, path) VALUES (?1, ?2, 0, ?3)",
            params![device.id, now, path as i32],
        )?;
        Ok(db.last_insert_rowid())
    })();
    started.unwrap_or_else(|error| {
        tracing::error!(%error, "Device activity couldn't keep a session");
        0
    })
}

/// The session `id` ended now.
pub(crate) fn end_session(factory: &Factory, id: i64) {
    if id == 0 {
        return;
    }
    let ended = factory
        .store
        .db()
        .execute("UPDATE device_sessions SET until_ms = max(?2, from_ms) WHERE id = ?1 AND until_ms = 0", params![id, now_ms()]);
    if let Err(error) = ended {
        tracing::error!(%error, "Device activity couldn't end a session");
    }
}

/// Ends the sessions a Claktory that stopped left open, at their last row
/// (or where they began): when they ended isn't known any closer.
pub(crate) fn end_left_open(db: &Connection) -> rusqlite::Result<usize> {
    db.execute(
        "UPDATE device_sessions SET until_ms = max(from_ms,
           coalesce((SELECT max(until_ms) FROM device_activity WHERE session_id = device_sessions.id), from_ms))
         WHERE until_ms = 0",
        [],
    )
}

/// Notes that `session` opened `place`, named `name`: once per session.
pub(crate) fn opened(factory: &Factory, session: i64, place: &Place, name: &str) {
    if session == 0 || place.id.is_empty() {
        return;
    }
    let noted = factory.store.db().execute(
        "INSERT OR IGNORE INTO device_session_opened (session_id, kind, place_id, name, at_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![session, place.kind as i32, place.id, name, now_ms()],
    );
    if let Err(error) = noted {
        tracing::error!(%error, "Device activity couldn't note what was opened");
    }
}

/// Records `entry`, done by `actor` with `outcome`: counted into the same
/// action's row from the last 10 minutes, or a row of its own, or, past the
/// device's bound, into the running folded row.
pub(crate) fn record(factory: &Factory, actor: &Actor, entry: &Entry, outcome: v1::ActivityOutcome) {
    if let Err(error) = write(&factory.store.db(), actor, entry, outcome, now_ms()) {
        tracing::error!(%error, "Device activity couldn't keep a row");
    }
}

/// A removed device's key came back to the tunnel and was turned away: a
/// NOT_ALLOWED row on its log, when Device activity knew it, at most one a
/// second for each.
pub(crate) fn removed_knocked(factory: &std::sync::Weak<Factory>, endpoint_id: &str) {
    knocked(factory, endpoint_id, "knock-removed", "Tried to connect after it was removed");
}

/// `removed_knocked` for a device its organization revoked, on a Claktory
/// in one.
pub(crate) fn revoked_knocked(factory: &std::sync::Weak<Factory>, endpoint_id: &str) {
    knocked(factory, endpoint_id, "knock-revoked", "Tried to connect after its organization revoked it");
}

fn knocked(factory: &std::sync::Weak<Factory>, endpoint_id: &str, kind: &'static str, words: &'static str) {
    static LAST: std::sync::Mutex<Option<std::collections::HashMap<String, i64>>> = std::sync::Mutex::new(None);
    let now = now_ms();
    {
        let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let last = last.get_or_insert_with(Default::default);
        if last.get(endpoint_id).is_some_and(|at| now - at < 1000) {
            return;
        }
        if last.len() > 1000 {
            last.clear();
        }
        last.insert(endpoint_id.to_owned(), now);
    }
    let (Some(factory), Ok(runtime)) = (factory.upgrade(), tokio::runtime::Handle::try_current()) else { return };
    let endpoint_id = endpoint_id.to_owned();
    runtime.spawn_blocking(move || {
        let known = factory
            .store
            .db()
            .query_row("SELECT id, name FROM device_activity_devices WHERE endpoint_id = ?1", [&endpoint_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .optional();
        let Ok(Some((device_id, device_name))) = known else { return };
        let entry = Entry::new(kind, words).at(Place::new(v1::ActivityPlaceKind::Device, &device_id));
        record(&factory, &Actor { device_id, device_name, session_id: 0 }, &entry, v1::ActivityOutcome::NotAllowed);
    });
}

/// How a request ended, from its answer: refused (not the person's, a
/// proof missing or wrong, or, for ReadAlerts, an alert about the asking
/// device itself), failed, or done.
pub(crate) fn outcome(reply: &v1::server_message::Body, read_alerts: bool) -> v1::ActivityOutcome {
    use v1::ErrorCode as Code;
    let v1::server_message::Body::Error(error) = reply else { return v1::ActivityOutcome::Done };
    match error.code() {
        Code::Unauthorized | Code::PersonOnly | Code::NotGranted | Code::NoGrant | Code::ProofRequired | Code::WrongProof => {
            v1::ActivityOutcome::NotAllowed
        }
        _ if read_alerts => v1::ActivityOutcome::NotAllowed,
        _ => v1::ActivityOutcome::Failed,
    }
}

fn write(db: &Connection, actor: &Actor, entry: &Entry, outcome: v1::ActivityOutcome, now: i64) -> rusqlite::Result<()> {
    let transaction = db.unchecked_transaction()?;
    let same: Option<i64> = transaction
        .query_row(
            "SELECT id FROM device_activity WHERE session_id = ?1 AND device_id = ?2 AND key = ?3 AND outcome = ?4 AND about = ?5
               AND folded = 0 AND asked = ?6 AND via = ?7 AND until_ms >= ?8 ORDER BY id DESC LIMIT 1",
            params![
                actor.session_id,
                actor.device_id,
                entry.key,
                outcome as i32,
                entry.about,
                entry.asked,
                json(&entry.via),
                now - REPEAT_MS
            ],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(id) = same {
        count_on(&transaction, id, now)?;
        return transaction.commit();
    }
    // A session's rows, or outside one, the device's in this hour.
    let (count_from, folded_from) = if actor.session_id == 0 { (now - now % HOUR_MS, now - now % HOUR_MS) } else { (0, 0) };
    let written: i64 = transaction.query_row(
        "SELECT count(*) FROM device_activity WHERE session_id = ?1 AND device_id = ?2 AND folded = 0 AND at_ms >= ?3",
        params![actor.session_id, actor.device_id, count_from],
        |row| row.get(0),
    )?;
    if written >= BOUND {
        let folded: Option<i64> = transaction
            .query_row(
                "SELECT id FROM device_activity WHERE session_id = ?1 AND device_id = ?2 AND folded = 1 AND at_ms >= ?3 ORDER BY id DESC LIMIT 1",
                params![actor.session_id, actor.device_id, folded_from],
                |row| row.get(0),
            )
            .optional()?;
        match folded {
            Some(id) => count_on(&transaction, id, now)?,
            None => {
                let fold = Entry::new("folded", "…and 1 more action").many("…and {n} more actions");
                insert(&transaction, actor, &fold, v1::ActivityOutcome::Unspecified, now, true)?;
            }
        }
        return transaction.commit();
    }
    insert(&transaction, actor, entry, outcome, now, false)?;
    transaction.commit()
}

fn count_on(db: &Connection, id: i64, now: i64) -> rusqlite::Result<()> {
    db.execute("UPDATE device_activity SET count = count + 1, until_ms = max(until_ms, ?2) WHERE id = ?1", params![id, now])?;
    Ok(())
}

fn insert(db: &Connection, actor: &Actor, entry: &Entry, outcome: v1::ActivityOutcome, now: i64, folded: bool) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO device_activity (at_ms, until_ms, count, device_id, device_name, session_id, key, text, text_many, bold, about,
           outcome, place_kind, place_id, place_seq, asked, via, folded)
         VALUES (?1, ?1, 1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            now,
            actor.device_id,
            actor.device_name,
            actor.session_id,
            entry.key,
            entry.text,
            entry.text_many,
            json(&entry.bold),
            entry.about,
            outcome as i32,
            entry.place.kind as i32,
            entry.place.id,
            i64::try_from(entry.place.seq).unwrap_or(i64::MAX),
            entry.asked,
            json(&entry.via),
            folded,
        ],
    )?;
    Ok(())
}

fn json(names: &[String]) -> String {
    serde_json::to_string(names).unwrap_or_else(|_| "[]".to_owned())
}

/// When rows were last pruned, by this process.
static PRUNED: AtomicI64 = AtomicI64::new(0);

/// Removes what's older than 90 days, at most once an hour.
fn prune_now_and_then(factory: &Factory, now: i64) {
    let last = PRUNED.load(Ordering::Relaxed);
    if now - last < HOUR_MS || PRUNED.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    if let Err(error) = prune(&factory.store.db(), now) {
        tracing::error!(%error, "Device activity couldn't remove what's older than 90 days");
    }
}

/// Removes rows, sessions and what was opened older than 90 days: by age
/// alone, never to make room.
pub(crate) fn prune(db: &Connection, now: i64) -> rusqlite::Result<()> {
    let before = now - KEPT_MS;
    db.execute("DELETE FROM device_activity WHERE until_ms < ?1", [before])?;
    db.execute("DELETE FROM device_session_opened WHERE at_ms < ?1", [before])?;
    db.execute("DELETE FROM device_sessions WHERE until_ms != 0 AND until_ms < ?1", [before])?;
    Ok(())
}

#[cfg(test)]
mod tests;
