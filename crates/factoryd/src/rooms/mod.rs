//! Rooms: messaging on a Claktory that hosts them, for principals it can
//! verify over links (`crate::link`). In an organization the one Claktory
//! that hosts them is the chat Claktory its signed directory names, whatever
//! any Claktory's settings say: a member that turned `rooms.host` on still
//! sends its people's devices to the chat Claktory, and serves no room
//! itself. Outside one, `rooms.host` (off unless set) says whether this one
//! hosts. Beyond that, nothing here knows about organizations but whom a
//! room record may name.
//!
//! - **Who's in a room** is the host's room records (`room_records`): each
//!   `room_member` or `room_admin` on one room of this host, for one person
//!   of its organization. Every write goes through one check
//!   (`record_who`), and every read checks again, so a record written into
//!   the store by hand naming anything else grants nothing (M13-3).
//!   `crate::grants::caller_may` reads them only for a room permission on
//!   that room's own place.
//! - **What a room holds:** its messages in one order (`seq`, the host's),
//!   and each member's seen mark.
//! - **Methods** are served over links with what each needs checked first
//!   by the dispatcher; a room one isn't in reads as one that isn't there
//!   (`no_room`). Answers to a person's device are sealed to a key it
//!   names, so the Claktory that carries them can't read them.

use std::collections::BTreeSet;
use std::sync::Arc;

use claktory_link::{Issuer, Place, Principal};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::factory::Factory;
use crate::grants::{Bundle, Decision, Permission, RoomAct};
use crate::link::{self, Caller, Need, Refusal, Served, Terms};

pub(crate) mod live;

pub(crate) const SCHEMA: &str = "
-- Rooms this Claktory hosts (`rooms.host`).
CREATE TABLE rooms (
    -- 16 random bytes, base64url.
    id TEXT PRIMARY KEY,
    -- Empty for a room of two.
    name TEXT NOT NULL,
    -- 'group' or 'two'.
    kind TEXT NOT NULL,
    made_by TEXT NOT NULL,
    -- Unix ms.
    made_at INTEGER NOT NULL,
    -- The last message's seq and time (ms); 0 before the first.
    last INTEGER NOT NULL DEFAULT 0,
    last_at INTEGER NOT NULL DEFAULT 0
);
-- Who's in each room: a person and 'room_member' or 'room_admin'.
CREATE TABLE room_records (
    room TEXT NOT NULL,
    who TEXT NOT NULL,
    bundle TEXT NOT NULL,
    -- The Google account the organization pinned them to when written: a
    -- record counts only while it's still the same one.
    sub TEXT NOT NULL,
    by_who TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (room, who)
);
CREATE INDEX room_records_who ON room_records (who);
-- Each room's messages, in the host's order.
CREATE TABLE room_messages (
    room TEXT NOT NULL,
    seq INTEGER NOT NULL,
    -- The poster's own id for it: the same again is the same message.
    id TEXT NOT NULL,
    from_who TEXT NOT NULL,
    at INTEGER NOT NULL,
    text TEXT NOT NULL,
    reply_to INTEGER,
    -- '' for what someone wrote; else what happened to the room:
    -- 'created', 'added', 'removed', 'left', 'admin' or 'member'.
    event TEXT NOT NULL DEFAULT '',
    -- Whom an event is about: a JSON array of principals.
    about TEXT NOT NULL DEFAULT '[]',
    PRIMARY KEY (room, seq)
);
CREATE UNIQUE INDEX room_messages_once ON room_messages (room, from_who, id) WHERE id != '';
-- The highest seq each member has seen in each room.
CREATE TABLE room_seen (
    room TEXT NOT NULL,
    who TEXT NOT NULL,
    seq INTEGER NOT NULL,
    PRIMARY KEY (room, who)
);
";

const NAME_MOST: usize = 100;
const TEXT_MOST: usize = 10_000;
const MEMBERS_MOST: usize = 500;
const READ_MOST: i64 = 200;
const READ_DEFAULT: i64 = 50;
const POST_ID_MOST: usize = 64;
const PEOPLE_MOST: usize = 50;
/// Posts one principal may make a minute, whatever Claktory carries them.
const POSTS_A_MINUTE: usize = 60;

pub(crate) fn no_room() -> Refusal {
    Refusal::refused("no_room", "There's no such room here.")
}

fn bad(message: &str) -> Refusal {
    Refusal::refused("bad_request", message)
}

fn failed(error: rusqlite::Error) -> Refusal {
    tracing::error!(%error, "a room's records couldn't be read or written");
    Refusal { status: claktory_link::envelope::Status::Error, code: "internal".to_owned(), message: String::new() }
}

/// Whether this Claktory is in an organization: one it trusts as its own,
/// or one it's pinned to, or it can't tell yet.
fn in_organization(factory: &Factory) -> bool {
    link::organization(factory).is_some() || crate::feed::pinned_as_read(factory) != Some(false)
}

/// The Claktory that hosts this one's rooms: in an organization the chat
/// Claktory its directory names, else this one when `setting`
/// (`rooms.host`) is on.
fn rooms_host(factory: &Factory, setting: bool) -> Option<claktory_link::Key> {
    if in_organization(factory) {
        return live::chat(factory);
    }
    if setting { link::here(factory) } else { None }
}

/// Whether this Claktory hosts rooms now.
fn hosting(factory: &Factory) -> bool {
    let setting = factory.lock().config.rooms.host;
    let here = link::here(factory);
    here.is_some() && rooms_host(factory, setting) == here
}

/// Who a room record may name (M13-3): a person of this host's
/// organization, as it lists them now, and nothing that speaks for many or
/// for a machine; with the Google account it pins them to.
fn record_who(factory: &Factory, who: &str) -> Option<(Principal, String)> {
    let org = link::organization(factory)?;
    let principal: Principal = who.parse().ok()?;
    let Principal::Person { subject, issuer: Issuer::Org(of) } = &principal else { return None };
    if *of != org {
        return None;
    }
    let sub = link::pinned_sub(factory, subject)?;
    Some((principal, sub))
}

/// Whether a record for `who` written when they were pinned to `sub`
/// still counts: the same person, on the same account (M13-4).
fn record_counts(factory: &Factory, who: &str, sub: &str) -> bool {
    record_who(factory, who).is_some_and(|(_, now)| now == sub)
}

/// What a room record may give.
fn record_bundle(name: &str) -> Option<Bundle> {
    Bundle::named(name).filter(|bundle| matches!(bundle, Bundle::RoomMember | Bundle::RoomAdmin))
}

/// Whether `who`'s record on `room` here allows `permission`: read again
/// through the record check, so one that names anything else allows
/// nothing.
pub(crate) fn record_allows(factory: &Factory, who: &Principal, permission: Permission, room: &str) -> bool {
    record_of(factory, room, who).is_some_and(|bundle| bundle.allows(permission))
}

/// `who`'s bundle on `room`, from a record that passes the check.
fn record_of(factory: &Factory, room: &str, who: &Principal) -> Option<Bundle> {
    let text = who.to_string();
    let (bundle, sub): (String, String) = factory
        .store
        .db()
        .query_row("SELECT bundle, sub FROM room_records WHERE room = ?1 AND who = ?2", params![room, text], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()
        .ok()
        .flatten()?;
    record_counts(factory, &text, &sub).then(|| record_bundle(&bundle)).flatten()
}

/// The members of `room`, from the records that pass the check.
fn members(factory: &Factory, room: &str) -> Result<Vec<(String, Bundle)>, Refusal> {
    let rows: Vec<(String, String, String)> = {
        let db = factory.store.db();
        let mut statement = db.prepare("SELECT who, bundle, sub FROM room_records WHERE room = ?1 ORDER BY at, who").map_err(failed)?;
        statement.query_map([room], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).and_then(Iterator::collect).map_err(failed)?
    };
    Ok(rows
        .into_iter()
        .filter(|(who, _, sub)| record_counts(factory, who, sub))
        .filter_map(|(who, bundle, _)| Some((who, record_bundle(&bundle)?)))
        .collect())
}

/// The people in `room` as `tx` reads it, from the records that still
/// count: one that no longer does (its person bound again, say) keeps no
/// room open and runs none.
fn counted(factory: &Factory, tx: &rusqlite::Transaction, room: &str) -> Result<Vec<(String, Bundle)>, Refusal> {
    let mut statement = tx.prepare("SELECT who, bundle, sub FROM room_records WHERE room = ?1").map_err(failed)?;
    let rows: Vec<(String, String, String)> =
        statement.query_map([room], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).and_then(Iterator::collect).map_err(failed)?;
    Ok(rows
        .into_iter()
        .filter(|(who, _, sub)| record_counts(factory, who, sub))
        .filter_map(|(who, bundle, _)| Some((who, record_bundle(&bundle)?)))
        .collect())
}

/// A room's members as answers and frames carry them: each one's bundle,
/// and whether they may be made its admin (only someone who may make rooms
/// on the host runs one).
fn members_shown(factory: &Factory, members: Vec<(String, Bundle)>) -> Vec<Value> {
    members
        .into_iter()
        .map(|(who, bundle)| {
            let may_admin = who.parse().is_ok_and(|principal| may_host(factory, &principal, RoomAct::Create));
            json!({ "who": who, "bundle": bundle.name(), "may_admin": may_admin })
        })
        .collect()
}

/// This host's place.
fn host(factory: &Factory) -> Result<Place, Refusal> {
    link::here(factory).map(Place::Claktory).ok_or_else(|| failed(rusqlite::Error::InvalidQuery))
}

/// Whether `who` may do `act` on this host itself (not through a room).
fn may_host(factory: &Factory, who: &Principal, act: RoomAct) -> bool {
    host(factory).is_ok_and(|place| crate::grants::caller_may(factory, who, Permission::Room(act), &place) == Decision::Allowed)
}

/// The room a body names, as a place on this host.
fn room_place(factory: &Factory, body: &[u8]) -> Result<Place, Refusal> {
    #[derive(Deserialize)]
    struct Named {
        room: String,
    }
    let named: Named = serde_json::from_slice(body).map_err(|_| bad("Name the room."))?;
    if !claktory_link::room_id(&named.room) {
        return Err(no_room());
    }
    let claktory = link::here(factory).ok_or_else(no_room)?;
    Ok(Place::Room { claktory, room: named.room })
}

fn room_of(place: &Place) -> &str {
    match place {
        Place::Room { room, .. } => room,
        _ => "",
    }
}

/// A room as stored: its kind and its last seq.
struct Row {
    kind: String,
    last: i64,
}

fn row(factory: &Factory, room: &str) -> Result<Row, Refusal> {
    factory
        .store
        .db()
        .query_row("SELECT kind, last FROM rooms WHERE id = ?1", [room], |row| Ok(Row { kind: row.get(0)?, last: row.get(1)? }))
        .optional()
        .map_err(failed)?
        .ok_or_else(no_room)
}

fn now_ms() -> i64 {
    crate::transcript::now_ms()
}

fn new_id() -> String {
    use base64::Engine;
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the system's random source");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// A name or a text as people typed it: trimmed, at most `most`
/// characters, with no control characters but line breaks in a text.
fn words(text: &str, most: usize, lines: bool) -> Result<String, Refusal> {
    let text = text.trim();
    if text.is_empty() {
        return Err(bad("It can't be empty."));
    }
    if text.chars().count() > most {
        return Err(Refusal::refused("too_big", &format!("At most {most} characters.")));
    }
    if text.chars().any(|c| c.is_control() && !(lines && (c == '\n' || c == '\t'))) {
        return Err(bad("It holds characters that can't be shown."));
    }
    Ok(text.to_owned())
}

/// The organization's people, as its people document lists them.
fn people(factory: &Factory) -> Vec<crate::feed::Person> {
    crate::feed::documents(factory)
        .into_iter()
        .find(|document| document.topic == "people" && document.scope == claktory_link::document::Scope::Everyone)
        .and_then(|document| serde_json::from_value::<crate::feed::People>(document.body).ok())
        .map(|people| people.people)
        .unwrap_or_default()
}

/// Each principal in `who` the people document names, with its name and
/// email.
fn names<'a>(factory: &Factory, who: impl IntoIterator<Item = &'a str>) -> Value {
    let wanted: BTreeSet<&str> = who.into_iter().collect();
    let Some(org) = link::organization(factory) else { return json!({}) };
    let mut out = serde_json::Map::new();
    for person in people(factory) {
        let Ok(principal) = Principal::org_person(&person.email, org) else { continue };
        let principal = principal.to_string();
        if wanted.contains(principal.as_str()) {
            out.insert(principal, json!({ "name": person.name, "email": person.email.to_ascii_lowercase() }));
        }
    }
    Value::Object(out)
}

type Answer = Result<Value, Refusal>;

/// The rooms `who` reads: every room, for one that may read them all on
/// the host; else the rooms its records put it in.
fn readable(factory: &Factory, who: &Principal) -> Result<Vec<String>, Refusal> {
    let all = may_host(factory, who, RoomAct::Read);
    let rooms: Vec<String> = {
        let db = factory.store.db();
        let mut statement = db
            .prepare("SELECT id FROM rooms WHERE ?2 OR id IN (SELECT room FROM room_records WHERE who = ?1) ORDER BY made_at")
            .map_err(failed)?;
        statement.query_map(params![who.to_string(), all], |row| row.get(0)).and_then(Iterator::collect).map_err(failed)?
    };
    Ok(rooms.into_iter().filter(|room| all || record_of(factory, room, who).is_some()).collect())
}

/// At each change of what the organization says (M13-4): the follows of
/// a device it no longer lists, or of a person it no longer pins to the
/// same account, end; and that person's room records go, each room told.
pub(crate) fn trust_changed(factory: &Factory) {
    live::set_chat(factory, chat_claktory(factory));
    let Some(org) = link::organization(factory) else { return };
    live::trust_changed(factory, |who, device| {
        let person = match who {
            Principal::Person { issuer: Issuer::Org(of), .. } if *of == org => record_who(factory, &who.to_string()).is_some(),
            Principal::Person { .. } => false,
            _ => true,
        };
        person && device.is_none_or(|device| factory.links.lists(device))
    });
    let records: Vec<(String, String, String)> = {
        let db = factory.store.db();
        let Ok(mut statement) = db.prepare("SELECT room, who, sub FROM room_records") else { return };
        statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).and_then(Iterator::collect).unwrap_or_default()
    };
    // A people document that lists no one is one not read yet, not one
    // that removed everyone.
    if records.is_empty() || !link::lists_people(factory) {
        return;
    }
    let mut dropped: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for (room, who, sub) in records {
        if !record_counts(factory, &who, &sub) {
            dropped.entry(room).or_default().push(who);
        }
    }
    let by = Principal::Organization(org).to_string();
    let _order = live::order(factory);
    for (room, gone) in dropped {
        let at = now_ms();
        let message = {
            let mut db = factory.store.db();
            let Ok(tx) = db.transaction() else { continue };
            for who in &gone {
                let _ = tx.execute("DELETE FROM room_records WHERE room = ?1 AND who = ?2", params![room, who]);
            }
            let Ok(message) = append(&tx, &room, &Entry::event(&by, "removed", &gone), at) else { continue };
            if tx.commit().is_err() {
                continue;
            }
            message
        };
        tracing::info!(%room, people = gone.len(), "room records dropped: the organization no longer lists them as they were");
        live::changed(factory, &room, &[message], &gone);
    }
}

/// The organization's chat Claktory, as its directory lists it: the first
/// place with the role chat that isn't archived.
fn chat_claktory(factory: &Factory) -> Option<claktory_link::Key> {
    #[cfg(feature = "test-hooks")]
    if let Some(chat) = *crate::locking::lock(&factory.links.rooms().chat_for_tests) {
        return Some(chat);
    }
    let directory = crate::feed::documents(factory)
        .into_iter()
        .find(|document| document.topic == "directory" && document.scope == claktory_link::document::Scope::Everyone)?;
    let directory: crate::feed::Directory = serde_json::from_value(directory.body).ok()?;
    let chat = directory.places.into_iter().find(|place| place.role == crate::feed::ListedRole::Chat && !place.archived)?;
    claktory_link::Key::from_hex(&chat.id)
}

/// Where this person's rooms are (Workspace.rooms): `rooms_host`; None
/// where there are none.
pub(crate) fn view(factory: &Factory, config: &crate::config::Config) -> Option<factory_protocol::v1::Rooms> {
    rooms_host(factory, config.rooms.host).map(|host| factory_protocol::v1::Rooms { host: host.hex(), push_relay: String::new() })
}

/// room.list: the rooms the caller is in (every room, for one that may
/// read them all on the host).
fn list(factory: &Factory, caller: &Caller) -> Answer {
    let who = caller.principal.to_string();
    let all = may_host(factory, &caller.principal, RoomAct::Read);
    let rows: Vec<(String, String, String, i64, i64)> = {
        let db = factory.store.db();
        let mut statement = db
            .prepare(
                "SELECT r.id, r.name, r.kind, r.last, COALESCE(s.seq, 0) FROM rooms r
                 LEFT JOIN room_seen s ON s.room = r.id AND s.who = ?1
                 WHERE ?2 OR r.id IN (SELECT room FROM room_records WHERE who = ?1)
                 ORDER BY r.last_at DESC, r.made_at DESC",
            )
            .map_err(failed)?;
        statement
            .query_map(params![who, all], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)))
            .and_then(Iterator::collect)
            .map_err(failed)?
    };
    let mut rooms = Vec::new();
    for (id, name, kind, last, seen) in rows {
        if !all && record_of(factory, &id, &caller.principal).is_none() {
            continue;
        }
        let members = members(factory, &id)?.len();
        rooms.push(json!({ "id": id, "name": name, "kind": kind, "last": last, "seen": seen, "members": members }));
    }
    let may: Vec<&str> = [(RoomAct::Create, "create")]
        .into_iter()
        .filter(|(act, _)| may_host(factory, &caller.principal, *act))
        .map(|(_, name)| name)
        .collect();
    Ok(json!({ "rooms": rooms, "you": who, "may": may, "people": names(factory, [who.as_str()]) }))
}

/// What's added to a room's messages.
struct Entry<'a> {
    from: &'a str,
    id: &'a str,
    text: &'a str,
    reply_to: Option<i64>,
    event: &'a str,
    about: &'a [String],
}

impl Entry<'_> {
    /// An event: what `from` did to the room, about `about`.
    fn event<'a>(from: &'a str, event: &'a str, about: &'a [String]) -> Entry<'a> {
        Entry { from, id: "", text: "", reply_to: None, event, about }
    }
}

/// Adds `entry` as the room's next message, seen by whoever made it: the
/// message as answers and frames carry it.
fn append(tx: &rusqlite::Transaction, room: &str, entry: &Entry, at: i64) -> Result<Value, Refusal> {
    let last: i64 =
        tx.query_row("SELECT last FROM rooms WHERE id = ?1", [room], |row| row.get(0)).optional().map_err(failed)?.ok_or_else(no_room)?;
    if entry.reply_to.is_some_and(|seq| seq < 1 || seq > last) {
        return Err(bad("That message isn't in this room."));
    }
    let seq = last + 1;
    let about = serde_json::to_string(entry.about).unwrap_or_else(|_| "[]".to_owned());
    tx.execute(
        "INSERT INTO room_messages (room, seq, id, from_who, at, text, reply_to, event, about) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![room, seq, entry.id, entry.from, at, entry.text, entry.reply_to, entry.event, about],
    )
    .map_err(failed)?;
    tx.execute("UPDATE rooms SET last = ?2, last_at = ?3 WHERE id = ?1", params![room, seq, at]).map_err(failed)?;
    tx.execute(
        "INSERT INTO room_seen (room, who, seq) VALUES (?1, ?2, ?3) ON CONFLICT (room, who) DO UPDATE SET seq = max(seq, excluded.seq)",
        params![room, entry.from, seq],
    )
    .map_err(failed)?;
    tx.query_row(&format!("{MESSAGE} AND seq = ?2"), params![room, seq], message).map_err(failed)
}

fn record(tx: &rusqlite::Transaction, room: &str, who: &str, bundle: Bundle, sub: &str, by: &str, at: i64) -> Result<(), Refusal> {
    tx.execute(
        "INSERT INTO room_records (room, who, bundle, sub, by_who, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (room, who) DO UPDATE SET bundle = excluded.bundle, sub = excluded.sub",
        params![room, who, bundle.name(), sub, by, at],
    )
    .map(drop)
    .map_err(failed)
}

#[derive(Deserialize)]
struct Create {
    name: String,
    #[serde(default)]
    members: Vec<String>,
}

/// room.create: a group room, its maker its admin, the others members.
fn create(factory: &Factory, caller: &Caller, body: &[u8]) -> Answer {
    let create: Create = serde_json::from_slice(body).map_err(|_| bad("Give the room a name and its members."))?;
    let name = words(&create.name, NAME_MOST, false)?;
    let maker = caller.principal.to_string();
    let Some((_, maker_sub)) = record_who(factory, &maker) else { return Err(bad("Only a person of the organization makes rooms.")) };
    let mut others = std::collections::BTreeMap::new();
    for who in &create.members {
        let (principal, sub) = record_who(factory, who.trim()).ok_or_else(|| bad("Only people of the organization can be in a room."))?;
        let who = principal.to_string();
        if who != maker {
            others.insert(who, sub);
        }
    }
    if others.len() + 1 > MEMBERS_MOST {
        return Err(Refusal::refused("too_big", &format!("A room has at most {MEMBERS_MOST} people.")));
    }
    let id = new_id();
    let at = now_ms();
    let mut db = factory.store.db();
    let tx = db.transaction().map_err(failed)?;
    tx.execute("INSERT INTO rooms (id, name, kind, made_by, made_at) VALUES (?1, ?2, 'group', ?3, ?4)", params![id, name, maker, at])
        .map_err(failed)?;
    record(&tx, &id, &maker, Bundle::RoomAdmin, &maker_sub, &maker, at)?;
    for (who, sub) in &others {
        record(&tx, &id, who, Bundle::RoomMember, sub, &maker, at)?;
    }
    let added: Vec<String> = others.into_keys().collect();
    append(&tx, &id, &Entry::event(&maker, "created", &added), at)?;
    tx.commit().map_err(failed)?;
    Ok(json!({ "room": id }))
}

#[derive(Deserialize)]
struct Added {
    who: String,
    bundle: String,
}

#[derive(Deserialize)]
struct Members {
    #[serde(default)]
    add: Vec<Added>,
    #[serde(default)]
    remove: Vec<String>,
}

/// room.members: adds and removes people in a group room, or changes
/// whether one runs it.
fn change_members(factory: &Factory, caller: &Caller, room: &str, body: &[u8]) -> Answer {
    let change: Members = serde_json::from_slice(body).map_err(|_| bad("Say whom to add and whom to remove."))?;
    if row(factory, room)?.kind != "group" {
        return Err(bad("A room of two keeps its two people."));
    }
    let mut adding = Vec::new();
    for added in &change.add {
        let (principal, sub) =
            record_who(factory, added.who.trim()).ok_or_else(|| bad("Only people of the organization can be in a room."))?;
        let bundle = record_bundle(&added.bundle).ok_or_else(|| bad("Someone is added as a member or an admin."))?;
        if bundle == Bundle::RoomAdmin && !may_host(factory, &principal, RoomAct::Create) {
            return Err(Refusal::refused("not_granted", "Only someone who may make rooms can run one."));
        }
        adding.push((principal.to_string(), bundle, sub));
    }
    let removing: BTreeSet<String> = change.remove.iter().map(|who| who.trim().to_owned()).collect();
    let by = caller.principal.to_string();
    let at = now_ms();
    let _order = live::order(factory);
    let mut db = factory.store.db();
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(failed)?;
    let before: std::collections::HashMap<String, String> = {
        let mut statement = tx.prepare("SELECT who, bundle FROM room_records WHERE room = ?1").map_err(failed)?;
        statement.query_map([room], |row| Ok((row.get(0)?, row.get(1)?))).and_then(Iterator::collect).map_err(failed)?
    };
    let mut events: [(&str, Vec<String>); 4] = [("removed", vec![]), ("added", vec![]), ("admin", vec![]), ("member", vec![])];
    for who in &removing {
        if tx.execute("DELETE FROM room_records WHERE room = ?1 AND who = ?2", params![room, who]).map_err(failed)? > 0 {
            events[0].1.push(who.clone());
        }
    }
    for (who, bundle, sub) in &adding {
        record(&tx, room, who, *bundle, sub, &by, at)?;
        let event = match before.get(who).map(String::as_str) {
            None => 1,
            Some(was) if was == bundle.name() => continue,
            Some(_) if *bundle == Bundle::RoomAdmin => 2,
            Some(_) => 3,
        };
        events[event].1.push(who.clone());
    }
    let now = counted(factory, &tx, room)?;
    if now.len() > MEMBERS_MOST {
        return Err(Refusal::refused("too_big", &format!("A room has at most {MEMBERS_MOST} people.")));
    }
    if !now.is_empty() && !now.iter().any(|(_, bundle)| *bundle == Bundle::RoomAdmin) {
        return Err(Refusal::refused("last_admin", "A room keeps at least one admin."));
    }
    let mut appended = Vec::new();
    for (event, about) in events.iter().filter(|(_, about)| !about.is_empty()) {
        appended.push(append(&tx, room, &Entry::event(&by, event, about), at)?);
    }
    tx.commit().map_err(failed)?;
    drop(db);
    live::changed(factory, room, &appended, &events[0].1);
    Ok(json!({}))
}

#[derive(Deserialize)]
struct Post {
    text: String,
    #[serde(default)]
    reply_to: Option<i64>,
    #[serde(default)]
    id: String,
}

/// room.post: a message, the room's next seq; the same id from the same
/// poster again answers the same.
fn post(factory: &Factory, caller: &Caller, room: &str, body: &[u8]) -> Answer {
    let post: Post = serde_json::from_slice(body).map_err(|_| bad("Say what to post."))?;
    let text = words(&post.text, TEXT_MOST, true)?;
    let id = post.id.trim().to_owned();
    if id.len() > POST_ID_MOST || id.chars().any(char::is_control) {
        return Err(bad("A post's id is at most 64 characters."));
    }
    let from = caller.principal.to_string();
    let kept = |db: &rusqlite::Connection| {
        db.query_row("SELECT seq, at FROM room_messages WHERE room = ?1 AND from_who = ?2 AND id = ?3", params![room, from, id], |row| {
            Ok(json!({ "seq": row.get::<_, i64>(0)?, "at": row.get::<_, i64>(1)? }))
        })
        .optional()
    };
    if !id.is_empty()
        && let Some(answer) = kept(&factory.store.db()).map_err(failed)?
    {
        return Ok(answer);
    }
    if !live::may_post_now(factory, &from) {
        return Err(Refusal::refused("too_many", "Too many messages in a minute."));
    }
    let at = now_ms();
    let _order = live::order(factory);
    let mut db = factory.store.db();
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(failed)?;
    let entry = Entry { from: &from, id: &id, text: &text, reply_to: post.reply_to, event: "", about: &[] };
    let message = append(&tx, room, &entry, at)?;
    tx.commit().map_err(failed)?;
    drop(db);
    live::changed(factory, room, std::slice::from_ref(&message), &[]);
    Ok(json!({ "seq": message["seq"], "at": at }))
}

#[derive(Deserialize)]
struct Read {
    #[serde(default)]
    before: Option<i64>,
    #[serde(default)]
    after: Option<i64>,
    #[serde(default)]
    limit: Option<i64>,
}

const MESSAGE: &str = "SELECT seq, id, from_who, at, text, reply_to, event, about FROM room_messages WHERE room = ?1";

/// A message as answers and frames carry it, from a `MESSAGE` row.
fn message(row: &rusqlite::Row) -> rusqlite::Result<Value> {
    let mut message = json!({
        "seq": row.get::<_, i64>(0)?,
        "id": row.get::<_, String>(1)?,
        "from": row.get::<_, String>(2)?,
        "at": row.get::<_, i64>(3)?,
        "text": row.get::<_, String>(4)?,
        "reply_to": row.get::<_, Option<i64>>(5)?,
        "files": [],
        "event": row.get::<_, String>(6)?,
    });
    if !message["event"].as_str().unwrap_or_default().is_empty() {
        let about: Vec<String> = serde_json::from_str(&row.get::<_, String>(7)?).unwrap_or_default();
        message["who"] = json!(about);
    }
    Ok(message)
}

/// room.read: a stretch of a room's messages, and who's in it.
fn read(factory: &Factory, caller: &Caller, place: &Place, body: &[u8]) -> Answer {
    let room = room_of(place);
    let read: Read = serde_json::from_slice(body).map_err(|_| bad("Say which messages."))?;
    row(factory, room)?;
    let limit = read.limit.unwrap_or(READ_DEFAULT).clamp(1, READ_MOST);
    let messages: Vec<Value> = {
        let db = factory.store.db();
        let (sql, from) = match (read.after, read.before) {
            (Some(after), _) => (format!("{MESSAGE} AND seq > ?2 ORDER BY seq ASC LIMIT ?3"), after),
            (None, Some(before)) => (format!("{MESSAGE} AND seq < ?2 ORDER BY seq DESC LIMIT ?3"), before),
            (None, None) => (format!("{MESSAGE} AND seq < ?2 ORDER BY seq DESC LIMIT ?3"), i64::MAX),
        };
        let mut statement = db.prepare(&sql).map_err(failed)?;
        let mut rows: Vec<Value> = statement.query_map(params![room, from, limit], message).and_then(Iterator::collect).map_err(failed)?;
        if read.after.is_none() {
            rows.reverse();
        }
        rows
    };
    let members = members(factory, room)?;
    let manage = crate::grants::caller_may(factory, &caller.principal, Permission::Room(RoomAct::Manage), place) == Decision::Allowed;
    let mentioned: BTreeSet<String> = messages
        .iter()
        .flat_map(|message| {
            let about = message["who"].as_array().into_iter().flatten().filter_map(Value::as_str);
            message["from"].as_str().into_iter().chain(about).map(str::to_owned).collect::<Vec<_>>()
        })
        .chain(members.iter().map(|(who, _)| who.clone()))
        .collect();
    let people = names(factory, mentioned.iter().map(String::as_str));
    Ok(json!({ "messages": messages, "members": members_shown(factory, members), "manage": manage, "people": people }))
}

#[derive(Deserialize)]
struct Seen {
    seq: i64,
}

/// room.seen: raises the caller's seen mark, never lowers it.
fn seen(factory: &Factory, caller: &Caller, room: &str, body: &[u8]) -> Answer {
    let seen: Seen = serde_json::from_slice(body).map_err(|_| bad("Say up to which message."))?;
    let last = row(factory, room)?.last;
    let seq = seen.seq.clamp(0, last);
    let who = caller.principal.to_string();
    let _order = live::order(factory);
    let raised = factory
        .store
        .db()
        .execute(
            "INSERT INTO room_seen (room, who, seq) VALUES (?1, ?2, ?3)
             ON CONFLICT (room, who) DO UPDATE SET seq = excluded.seq WHERE excluded.seq > seq",
            params![room, who, seq],
        )
        .map_err(failed)?;
    if raised > 0 {
        live::seen(factory, room, &who, seq);
    }
    Ok(json!({}))
}

/// room.leave: takes the caller's own record off a group room, unless it's
/// the last admin and others remain; checked and done in one transaction,
/// so two admins leaving at once can't leave a room with none.
fn leave(factory: &Factory, caller: &Caller, room: &str) -> Answer {
    let who = caller.principal.to_string();
    let _order = live::order(factory);
    let mut db = factory.store.db();
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(failed)?;
    let kind: Option<String> = tx.query_row("SELECT kind FROM rooms WHERE id = ?1", [room], |row| row.get(0)).optional().map_err(failed)?;
    let mine: Option<String> = tx
        .query_row("SELECT bundle FROM room_records WHERE room = ?1 AND who = ?2", params![room, who], |row| row.get(0))
        .optional()
        .map_err(failed)?;
    let (Some(kind), Some(mine)) = (kind, mine) else { return Err(no_room()) };
    if kind != "group" {
        return Err(bad("A room of two can't be left."));
    }
    if mine == Bundle::RoomAdmin.name() {
        let others: Vec<Bundle> =
            counted(factory, &tx, room)?.into_iter().filter(|(other, _)| *other != who).map(|(_, bundle)| bundle).collect();
        if !others.is_empty() && !others.contains(&Bundle::RoomAdmin) {
            return Err(Refusal::refused("last_admin", "Make someone else an admin before you leave."));
        }
    }
    tx.execute("DELETE FROM room_records WHERE room = ?1 AND who = ?2", params![room, who]).map_err(failed)?;
    let left = append(&tx, room, &Entry::event(&who, "left", std::slice::from_ref(&who)), now_ms())?;
    tx.commit().map_err(failed)?;
    drop(db);
    live::changed(factory, room, &[left], &[who]);
    Ok(json!({}))
}

#[derive(Deserialize)]
struct Query {
    #[serde(default)]
    query: String,
}

/// room.people: the organization's people a room can hold, for one who
/// may make rooms or start them.
fn find_people(factory: &Factory, caller: &Caller, body: &[u8]) -> Answer {
    if !may_host(factory, &caller.principal, RoomAct::Create) && !may_host(factory, &caller.principal, RoomAct::Start) {
        return Err(Refusal::refused("not_granted", crate::grants::not_granted().1));
    }
    let query: Query = serde_json::from_slice(body).map_err(|_| bad("Say whom to look for."))?;
    let query = query.query.trim().to_lowercase();
    let org = link::organization(factory).ok_or_else(no_room)?;
    let me = caller.principal.to_string();
    let found: Vec<Value> = people(factory)
        .into_iter()
        .filter_map(|person| {
            let who = Principal::org_person(&person.email, org).ok()?.to_string();
            let email = person.email.to_ascii_lowercase();
            let matches = query.is_empty() || person.name.to_lowercase().contains(&query) || email.contains(&query);
            (who != me && matches).then(|| json!({ "who": who, "name": person.name, "email": email }))
        })
        .take(PEOPLE_MOST)
        .collect();
    Ok(json!({ "people": found }))
}

/// A method, served while this Claktory hosts rooms.
fn method(run: fn(&Factory, &Caller, &Place, &[u8]) -> Answer) -> link::Method {
    Arc::new(move |factory, caller, place, body| {
        Box::pin(async move {
            let answered = tokio::task::spawn_blocking(move || run(&factory, &caller, &place, &body))
                .await
                .unwrap_or_else(|_| Err(failed(rusqlite::Error::InvalidQuery)))?;
            Ok(serde_json::to_vec(&answered).unwrap_or_default())
        })
    })
}

fn on_room(act: RoomAct) -> Need {
    Need::Grant(Permission::Room(act), Arc::new(room_place))
}

fn on_host(act: RoomAct) -> Need {
    let place: link::Where = Arc::new(|factory: &Factory, _: &[u8]| host(factory));
    Need::Grant(Permission::Room(act), place)
}

/// Serves the room methods, each answered only while this Claktory hosts
/// rooms, and sealed to a person's device.
pub(crate) fn serve(factory: &Factory) {
    let methods: [(&str, Need, link::Method); 8] = [
        ("room.list", Need::Verified, method(|factory, caller, _, _| list(factory, caller))),
        ("room.create", on_host(RoomAct::Create), method(|factory, caller, _, body| create(factory, caller, body))),
        (
            "room.members",
            on_room(RoomAct::Manage),
            method(|factory, caller, place, body| change_members(factory, caller, room_of(place), body)),
        ),
        ("room.post", on_room(RoomAct::Post), method(|factory, caller, place, body| post(factory, caller, room_of(place), body))),
        ("room.read", on_room(RoomAct::Read), method(read)),
        ("room.seen", on_room(RoomAct::Read), method(|factory, caller, place, body| seen(factory, caller, room_of(place), body))),
        ("room.leave", on_room(RoomAct::Read), method(|factory, caller, place, _| leave(factory, caller, room_of(place)))),
        ("room.people", Need::Verified, method(|factory, caller, _, body| find_people(factory, caller, body))),
    ];
    let terms = Terms { when: Some(hosting), sealed_for_devices: true };
    for (name, need, method) in methods {
        link::serve_method_on(factory, name, Served { need, method }, terms);
    }
    let follow: link::Streamed = Arc::new(|factory, caller, signer, _, body| {
        Box::pin(async move {
            let device = caller.device.is_some().then_some(signer);
            let opened = tokio::task::spawn_blocking(move || live::follow(&factory, &caller, device, &body))
                .await
                .unwrap_or_else(|_| Err(failed(rusqlite::Error::InvalidQuery)))?;
            Ok(link::Stream { first: opened.first, frames: opened.frames, open: Box::new(opened.open) })
        })
    });
    link::serve_stream_on(factory, "room.follow", Need::Verified, follow, terms);
}

/// Tests: serves the room methods and sets `rooms.host`.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub async fn host_for_tests(factory: &Arc<Factory>, host: bool) {
    serve(factory);
    let set = factory.edit_config(|config| {
        config.rooms.host = host;
        Ok(())
    });
    set.await.expect("rooms.host set");
}

/// Tests: the chat Claktory the organization's directory names, as if it
/// had been read there.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn directory_chat_for_tests(factory: &Factory, chat: Option<claktory_link::Key>) {
    *crate::locking::lock(&factory.links.rooms().chat_for_tests) = chat;
    live::set_chat(factory, chat_claktory(factory));
}

/// Tests: Workspace.rooms's host, as this Claktory's devices are told.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn shown_host_for_tests(factory: &Factory) -> Option<String> {
    let inner = factory.lock();
    view(factory, &inner.config).map(|rooms| rooms.host)
}

/// Tests: the host's room records, as stored, written straight into the
/// store as a careless or hostile hand might.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn write_record_for_tests(factory: &Factory, room: &str, who: &str, bundle: &str) {
    let sub = match who.parse() {
        Ok(Principal::Person { subject, .. }) => link::pinned_sub(factory, &subject).unwrap_or_default(),
        _ => String::new(),
    };
    let written = factory.store.db().execute(
        "INSERT OR REPLACE INTO room_records (room, who, bundle, sub, by_who, at) VALUES (?1, ?2, ?3, ?4, 'test', 0)",
        params![room, who, bundle, sub],
    );
    written.expect("a record written");
}

/// Tests: the text of every message this Claktory holds.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn texts_for_tests(factory: &Factory) -> Vec<String> {
    let db = factory.store.db();
    let Ok(mut statement) = db.prepare("SELECT text FROM room_messages") else { return Vec::new() };
    statement.query_map([], |row| row.get(0)).and_then(Iterator::collect).unwrap_or_default()
}
