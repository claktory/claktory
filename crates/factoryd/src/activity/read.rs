//! Reading Device activity: ListDeviceActivity's pages, and what's new
//! while a connection watches.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use factory_protocol::v1;
use rusqlite::{Connection, params_from_iter};

use super::{COMMANDS, THIS_COMPUTER};
use crate::factory::Factory;
use crate::transcript::now_ms;

/// Rows in a page unless asked for fewer or more, and the most.
const PAGE: u32 = 200;
const MOST: u32 = 1000;
/// How often a watching connection is sent what's new.
const WATCH_EVERY: Duration = Duration::from_secs(2);

/// What a page is of.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Filter {
    device_id: String,
    search: String,
}

/// ListDeviceActivity's page: rows newest first, before `before_id`, of
/// one device or all, holding every word of `search`.
pub(crate) fn list(factory: &Factory, request: &v1::ListDeviceActivity) -> Result<v1::DeviceActivity, String> {
    let limit = match request.limit {
        0 => PAGE,
        limit => limit.min(MOST),
    };
    let filter = Filter { device_id: request.device_id.clone(), search: request.search.clone() };
    let devices = devices(factory);
    let db = factory.store.db();
    let read = (|| -> rusqlite::Result<v1::DeviceActivity> {
        let (mut rows, more) = rows(&db, &filter, &devices, request.before_id, 0, limit)?;
        let sessions = sessions_of(&db, &rows, &filter, i64::MAX, 0)?;
        rows.truncate(limit as usize);
        Ok(v1::DeviceActivity { rows, sessions, devices: devices.clone(), more, live: false })
    })();
    read.map_err(|error| format!("Claktory couldn't read Device activity: {error}"))
}

/// Rows matching `filter`, newest first: before `before_id` (0: from the
/// newest), or those added or counted on since `since_ms`; at most `limit`,
/// and whether there are more.
fn rows(
    db: &Connection,
    filter: &Filter,
    devices: &[v1::ActivityDevice],
    before_id: i64,
    since_ms: i64,
    limit: u32,
) -> rusqlite::Result<(Vec<v1::DeviceActivityRow>, bool)> {
    let mut sql = String::from(
        "SELECT id, at_ms, until_ms, count, device_id, device_name, session_id, text, text_many, bold, about, outcome,
           place_kind, place_id, place_seq, asked, via, folded FROM device_activity WHERE 1 = 1",
    );
    let mut values: Vec<rusqlite::types::Value> = Vec::new();
    if before_id > 0 {
        sql.push_str(" AND id < ?");
        values.push(before_id.into());
    }
    if since_ms > 0 {
        sql.push_str(" AND until_ms >= ?");
        values.push(since_ms.into());
    }
    if !filter.device_id.is_empty() {
        sql.push_str(" AND device_id = ?");
        values.push(filter.device_id.clone().into());
    }
    // Words are matched here (any case, ASCII), then again below with the
    // device's current name and the bold names.
    sql.push_str(" ORDER BY id DESC");
    let mut statement = db.prepare(&sql)?;
    let mut found = statement.query(params_from_iter(values))?;
    let words: Vec<String> = filter.search.split_whitespace().map(str::to_lowercase).collect();
    let mut rows = Vec::new();
    while let Some(row) = found.next()? {
        let row = DbRow {
            id: row.get(0)?,
            at_ms: row.get(1)?,
            until_ms: row.get(2)?,
            count: row.get(3)?,
            device_id: row.get(4)?,
            device_name: row.get(5)?,
            session_id: row.get(6)?,
            text: row.get(7)?,
            text_many: row.get(8)?,
            bold: row.get(9)?,
            about: row.get(10)?,
            outcome: row.get(11)?,
            place_kind: row.get(12)?,
            place_id: row.get(13)?,
            place_seq: row.get(14)?,
            asked: row.get(15)?,
            via: row.get(16)?,
            folded: row.get(17)?,
        }
        .into_row();
        if !words.is_empty() && !matches(&row, devices, &words) {
            continue;
        }
        rows.push(row);
        if rows.len() > limit as usize {
            return Ok((rows, true));
        }
    }
    Ok((rows, false))
}

/// A row as kept.
struct DbRow {
    id: i64,
    at_ms: i64,
    until_ms: i64,
    count: i64,
    device_id: String,
    device_name: String,
    session_id: i64,
    text: String,
    text_many: String,
    bold: String,
    about: String,
    outcome: i32,
    place_kind: i32,
    place_id: String,
    place_seq: i64,
    asked: bool,
    via: String,
    folded: bool,
}

impl DbRow {
    fn into_row(self) -> v1::DeviceActivityRow {
        let count = u32::try_from(self.count).unwrap_or(u32::MAX);
        let text = if count > 1 { self.text_many.replace("{n}", &thousands(count)) } else { self.text };
        let names = |json: &str| serde_json::from_str::<Vec<String>>(json).unwrap_or_default();
        let place = (self.place_kind != 0).then(|| v1::ActivityPlace {
            kind: self.place_kind,
            id: self.place_id,
            seq: u64::try_from(self.place_seq).unwrap_or_default(),
        });
        v1::DeviceActivityRow {
            id: self.id,
            at_ms: self.at_ms,
            until_ms: self.until_ms,
            count,
            device_id: self.device_id,
            device_name: self.device_name,
            text,
            bold: names(&self.bold),
            about: self.about,
            outcome: self.outcome,
            place,
            asked: self.asked,
            via: names(&self.via),
            folded: self.folded,
            session_id: self.session_id,
        }
    }
}

/// `n` with a comma between thousands: "3,412".
fn thousands(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Whether every word is in the row's line, what it was about, its
/// device's name (then or now) or its bold names.
fn matches(row: &v1::DeviceActivityRow, devices: &[v1::ActivityDevice], words: &[String]) -> bool {
    let now = devices.iter().find(|device| device.id == row.device_id).map(|device| device.name.as_str()).unwrap_or_default();
    // As the row reads: "Asked from Lisa's iPad, via Bea, Cal".
    let asked = match (row.asked, row.via.is_empty()) {
        (false, _) => String::new(),
        (true, true) => format!("asked from {}", row.device_name),
        (true, false) => format!("asked from {}, via {}", row.device_name, row.via.join(", ")),
    };
    let haystack = format!("{}\n{}\n{}\n{}\n{}\n{asked}", row.text, row.about, row.device_name, now, row.bold.join("\n")).to_lowercase();
    words.iter().all(|word| haystack.contains(word.as_str()))
}

/// The sessions `rows` fall in, newest first, with what each opened; for
/// one device's page, also its sessions in the span of the rows with none
/// (a session where it only looked); while watching, those begun or ended
/// since `since_ms`.
/// The most sessions a page carries besides its rows' own: a device's
/// newest, when it only looked.
const SESSIONS: i64 = 200;

fn sessions_of(
    db: &Connection,
    rows: &[v1::DeviceActivityRow],
    filter: &Filter,
    until: i64,
    since_ms: i64,
) -> rusqlite::Result<Vec<v1::DeviceSession>> {
    let mut ids: Vec<i64> = rows.iter().map(|row| row.session_id).filter(|id| *id != 0).collect();
    let mut sql = String::from("SELECT id FROM device_sessions WHERE 1 = 1");
    let mut values: Vec<rusqlite::types::Value> = Vec::new();
    if !filter.device_id.is_empty() {
        sql.push_str(" AND device_id = ?");
        values.push(filter.device_id.clone().into());
    }
    if since_ms > 0 {
        sql.push_str(" AND (from_ms >= ? OR until_ms >= ? OR id IN (SELECT session_id FROM device_session_opened WHERE at_ms >= ?))");
        values.extend([since_ms.into(), since_ms.into(), since_ms.into()]);
    } else {
        // The span the page covers: from its oldest row on (all of it when
        // it has none).
        let oldest = rows.iter().map(|row| row.at_ms).min().unwrap_or(0);
        sql.push_str(" AND (until_ms = 0 OR until_ms >= ?) AND from_ms <= ?");
        values.extend([oldest.into(), until.into()]);
    }
    if !filter.device_id.is_empty() || since_ms > 0 {
        sql.push_str(" ORDER BY id DESC LIMIT ?");
        values.push(SESSIONS.into());
        let mut statement = db.prepare(&sql)?;
        let found = statement.query_map(params_from_iter(values), |row| row.get::<_, i64>(0))?;
        for id in found {
            ids.push(id?);
        }
    }
    ids.sort_unstable();
    ids.dedup();
    let mut sessions = Vec::new();
    for id in ids.into_iter().rev() {
        let session = db.query_row("SELECT device_id, from_ms, until_ms, path FROM device_sessions WHERE id = ?1", [id], |row| {
            Ok(v1::DeviceSession {
                id,
                device_id: row.get(0)?,
                from_ms: row.get(1)?,
                until_ms: row.get(2)?,
                path: row.get(3)?,
                opened: Vec::new(),
            })
        });
        let Ok(mut session) = session else { continue };
        let mut statement =
            db.prepare_cached("SELECT kind, place_id, name FROM device_session_opened WHERE session_id = ?1 ORDER BY at_ms, rowid")?;
        let opened = statement.query_map([id], |row| Ok(v1::ActivityOpened { kind: row.get(0)?, id: row.get(1)?, name: row.get(2)? }))?;
        for item in opened {
            session.opened.push(item?);
        }
        sessions.push(session);
    }
    Ok(sessions)
}

/// The Device menu: every device paired now, and every one with activity
/// kept, removed ones with when; this computer's app and its commands.
fn devices(factory: &Factory) -> Vec<v1::ActivityDevice> {
    let paired = crate::remote::devices(&factory.home).unwrap_or_default();
    let removed = crate::remote::removed_devices(&factory.home);
    let machine = crate::remote::machine_name();
    let mut out: BTreeMap<String, v1::ActivityDevice> = BTreeMap::new();
    for device in paired.iter().filter(|device| !device.local && device.allowed_ms.is_some()) {
        out.insert(
            device.id.clone(),
            v1::ActivityDevice {
                id: device.id.clone(),
                name: device.name.clone(),
                kind: device.app_kind,
                platform: device.app_platform.clone(),
                added_ms: device.allowed_ms.unwrap_or(device.created),
                removed_ms: 0,
                this_computer: false,
                commands: false,
            },
        );
    }
    let kept = {
        let db = factory.store.db();
        let read = (|| -> rusqlite::Result<Vec<(v1::ActivityDevice, String, i64)>> {
            let mut statement =
                db.prepare("SELECT id, name, kind, platform, added_ms, endpoint_id, last_ms FROM device_activity_devices")?;
            let rows = statement.query_map([], |row| {
                Ok((
                    v1::ActivityDevice {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        kind: row.get(2)?,
                        platform: row.get(3)?,
                        added_ms: row.get(4)?,
                        ..v1::ActivityDevice::default()
                    },
                    row.get::<_, String>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            })?;
            rows.collect()
        })();
        read.unwrap_or_else(|error| {
            tracing::error!(%error, "Device activity couldn't read its devices");
            Vec::new()
        })
    };
    for (mut device, endpoint_id, last_ms) in kept {
        if device.id == THIS_COMPUTER || device.id == COMMANDS || out.contains_key(&device.id) {
            continue;
        }
        device.removed_ms = removed
            .iter()
            .filter(|removed| !endpoint_id.is_empty() && removed.endpoint_id == endpoint_id)
            .map(|removed| removed.removed_ms)
            .max()
            .unwrap_or(last_ms);
        out.insert(device.id.clone(), device);
    }
    let mut list: Vec<v1::ActivityDevice> = out.into_values().collect();
    list.sort_by(|a, b| (a.removed_ms != 0, b.added_ms).cmp(&(b.removed_ms != 0, a.added_ms)));
    list.push(v1::ActivityDevice {
        id: THIS_COMPUTER.to_owned(),
        name: machine.to_owned(),
        kind: v1::DeviceKind::Desktop as i32,
        platform: std::env::consts::OS.to_owned(),
        this_computer: true,
        ..v1::ActivityDevice::default()
    });
    list.push(v1::ActivityDevice {
        id: COMMANDS.to_owned(),
        name: machine.to_owned(),
        kind: v1::DeviceKind::Desktop as i32,
        platform: std::env::consts::OS.to_owned(),
        this_computer: true,
        commands: true,
        ..v1::ActivityDevice::default()
    });
    list
}

/// A connection's watch of Device activity: from when it asked, what's new
/// or changed, as `live` pages.
pub(crate) struct Watch {
    factory: Arc<Factory>,
    watching: Mutex<Option<Watching>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Watching {
    filter: Filter,
    since_ms: i64,
}

impl Watch {
    pub(crate) fn new(factory: &Arc<Factory>) -> Watch {
        Watch { factory: factory.clone(), watching: Mutex::new(None) }
    }

    fn watching(&self) -> std::sync::MutexGuard<'_, Option<Watching>> {
        self.watching.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// From a ListDeviceActivity: watching from now (its page is what came
    /// before), or not.
    pub(crate) fn set(&self, request: &v1::ListDeviceActivity) {
        *self.watching() = request.watch.then(|| Watching {
            filter: Filter { device_id: request.device_id.clone(), search: request.search.clone() },
            since_ms: now_ms(),
        });
    }

    /// What's new or changed since the last, once there is some. Never,
    /// while not watching.
    pub(crate) async fn next(&self) -> v1::server_message::Body {
        loop {
            let Some(watching) = self.watching().clone() else { return std::future::pending().await };
            tokio::time::sleep(WATCH_EVERY).await;
            let factory = self.factory.clone();
            let filter = watching.filter.clone();
            // A little before the last look, so nothing counted on as it
            // was read is missed: what's sent twice replaces itself.
            let since = watching.since_ms - 1000;
            let now = now_ms();
            let news = tokio::task::spawn_blocking(move || -> rusqlite::Result<v1::DeviceActivity> {
                let devices = devices(&factory);
                let db = factory.store.db();
                let (rows, _) = rows(&db, &filter, &devices, 0, since, MOST)?;
                let sessions = sessions_of(&db, &rows, &filter, i64::MAX, since)?;
                Ok(v1::DeviceActivity { rows, sessions, devices, more: false, live: true })
            })
            .await;
            let mut current = self.watching();
            if current.as_ref() != Some(&watching) {
                continue;
            }
            *current = Some(Watching { since_ms: now, ..watching });
            drop(current);
            match news {
                Ok(Ok(page)) if !page.rows.is_empty() || !page.sessions.is_empty() => {
                    return v1::server_message::Body::DeviceActivity(page);
                }
                Ok(Ok(_)) => {}
                Ok(Err(error)) => tracing::error!(%error, "Device activity couldn't read what's new"),
                Err(error) => tracing::error!(%error, "Device activity's watch stopped"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use factory_protocol::v1;

    use super::matches;

    /// A row an agent's change made is found by what it reads: the agents
    /// on the way and "Asked from" as well as its words.
    #[test]
    fn an_asked_row_is_found_by_the_agents_on_the_way() {
        let row = v1::DeviceActivityRow {
            text: "Cal changed Cal's model".into(),
            device_name: "QA VM Mac 3".into(),
            asked: true,
            via: vec!["Bea".into(), "Dot".into()],
            ..Default::default()
        };
        let found = |search: &str| matches(&row, &[], &search.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>());
        assert!(found("bea") && found("Dot model") && found("via") && found("Asked from"));
        assert!(!found("Eve"));
        let itself = v1::DeviceActivityRow { via: Vec::new(), ..row.clone() };
        assert!(matches(&itself, &[], &["asked".to_owned()]) && !matches(&itself, &[], &["via".to_owned()]), "asked, through no agent");
    }
}
