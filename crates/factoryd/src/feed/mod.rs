//! The feed: what an organization tells its Claktories, as documents its
//! key signs (`claktory_link::document`), and how they get them.
//!
//! - **Membership.** A Claktory belongs to at most one organization,
//!   pinned once (`org_membership`): its key, whether this is its org
//!   Claktory (the publisher) or a member, and where the publisher is.
//!   Only documents that key signed count here.
//! - **Documents.** The latest per topic and scope (`feed_docs`), checked
//!   against the organization's key every time they're read, so an edit on
//!   disk changes nothing. A document replaces the one before it only with
//!   a higher version, one counter for the whole organization.
//! - **Publishing.** Only the org Claktory signs, with the organization's
//!   key from its vault (`Vault::organization_key`), after checking the
//!   body against its topic and the rules (at most one owner per
//!   Claktory, at least one admin). It then nudges the Claktories the
//!   document is for.
//! - **Following.** A member pulls what's new for it (`feed.pull`: its own
//!   scope and everyone's) at start, when nudged (`feed.nudge`, from the
//!   organization alone) and every 10 minutes.
//! - **In force.** The `directory`, `people` and `grants` documents become
//!   whom links trust and what callers may do over them (`link::Trust`).
//!   On the org Claktory too: it has no path of its own.
//!
//! A Claktory becomes an organization's only while `org.enabled` is on;
//! once pinned, it's in the organization whatever the setting says later
//! (an agent that can write config.json can't take it out of the rules).
//! Nothing here runs on a Claktory that belongs to no organization.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::Duration;

use claktory_link::document::{Document, Scope};
use claktory_link::envelope::Status;
use claktory_link::{Key, Place, Principal};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use crate::factory::Factory;
use crate::grants::{Bundle, Grant, Permission, What};
use crate::link::{self, Refusal, Served, Trust};

pub(crate) const SCHEMA: &str = "
-- Organizations: the latest document from the organization this Claktory
-- belongs to, per topic and scope, as signed text, checked against the
-- organization's key each time it's read.
CREATE TABLE feed_docs (
    topic TEXT NOT NULL,
    -- '*' for every Claktory, else a place.
    scope TEXT NOT NULL,
    version INTEGER NOT NULL,
    text TEXT NOT NULL,
    PRIMARY KEY (topic, scope)
);
-- The organization this Claktory belongs to, pinned once: one row at most.
CREATE TABLE org_membership (
    one INTEGER PRIMARY KEY CHECK (one = 1),
    -- The organization's key, base64url.
    org TEXT NOT NULL,
    -- 'org' on the organization's own Claktory, which publishes; else 'member'.
    role TEXT NOT NULL,
    -- The org Claktory's endpoint (hex), where documents come from.
    publisher TEXT NOT NULL,
    -- JSON arrays of strings: where the publisher is reached inside the
    -- organization, and its relays, until a directory says.
    addresses TEXT NOT NULL,
    relays TEXT NOT NULL
);
-- On the org Claktory: devices that enrolled with Google's proof and wait
-- for an admin (another Google account with a person's email) or for
-- approval, by device endpoint (hex).
CREATE TABLE org_waiting (
    device TEXT PRIMARY KEY,
    email TEXT NOT NULL,
    sub TEXT NOT NULL,
    name TEXT NOT NULL,
    platform TEXT NOT NULL,
    -- Unix seconds.
    at INTEGER NOT NULL
);
";

/// The most devices waiting at once on the org Claktory, and for one email.
const MOST_WAITING: i64 = 100;
const MOST_WAITING_EACH: i64 = 3;

/// How often a member pulls when nothing nudges it.
const EVERY: Duration = Duration::from_secs(600);

/// The feed's state: what wakes the member's puller.
#[derive(Debug, Default)]
pub(crate) struct State {
    nudged: Arc<tokio::sync::Notify>,
    /// The membership as read: None until it's first read; it changes only
    /// when it's pinned.
    pinned: std::sync::Mutex<Option<Option<Membership>>>,
    /// Whether the membership couldn't be read the last time, so the log
    /// says it once, and its being read again tells the connections.
    unreadable_said: std::sync::atomic::AtomicBool,
}

/// What this Claktory is in its organization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// The organization's own Claktory, which publishes.
    Org,
    Member,
}

/// The organization this Claktory belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Membership {
    pub org: Key,
    pub role: Role,
    /// The org Claktory's endpoint.
    pub publisher: Key,
    pub addresses: Vec<String>,
    pub relays: Vec<String>,
}

/// The `directory` topic: the organization's Claktories and how they're
/// reached.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Directory {
    /// The organization's name.
    #[serde(default)]
    pub name: String,
    pub places: Vec<Listed>,
    #[serde(default)]
    pub relays: Vec<String>,
    #[serde(default)]
    pub lookup: Option<String>,
    #[serde(default)]
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Listed {
    /// Its endpoint (hex).
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub role: ListedRole,
    #[serde(default)]
    pub addresses: Vec<String>,
    #[serde(default)]
    pub archived: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ListedRole {
    Org,
    Chat,
    Member,
}

/// The `people` topic: who's in the organization, and the devices that
/// no longer count.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct People {
    pub people: Vec<Person>,
    #[serde(default)]
    pub revoked_devices: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Person {
    pub email: String,
    /// The Google account pinned to the email at its first enrollment.
    pub sub: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub devices: Vec<PersonDevice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonDevice {
    /// Its endpoint (hex).
    pub key: String,
    #[serde(default)]
    pub name: String,
}

/// The `grants` topic, for one place.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grants {
    pub grants: Vec<GrantRecord>,
}

/// One grant as the organization records it: exactly one of `bundle` and
/// `permission`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantRecord {
    pub who: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<String>,
    pub place: String,
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub at: i64,
}

impl GrantRecord {
    /// The grant it records, if it reads as one.
    pub fn grant(&self) -> Option<Grant> {
        let what = match (&self.bundle, &self.permission) {
            (Some(bundle), None) => What::Bundle(Bundle::named(bundle)?),
            (None, Some(permission)) => What::Permission(Permission::named(permission)?),
            _ => return None,
        };
        Some(Grant { who: self.who.parse().ok()?, what, place: self.place.parse().ok()? })
    }
}

fn now() -> i64 {
    crate::transcript::now_ms() / 1000
}

fn enabled(factory: &Factory) -> bool {
    factory.lock().config.org.enabled
}

/// The organization this Claktory belongs to, if it's pinned to one; None
/// too when that can't be read (`pinned` says which).
pub fn membership(factory: &Factory) -> Option<Membership> {
    pinned(factory).ok().flatten()
}

/// Whether this Claktory is pinned to an organization, and to which: Err
/// when its record can't be read, which is asked again each time, so a
/// Claktory that may be in one never acts as if it weren't.
pub(crate) fn pinned(factory: &Factory) -> Result<Option<Membership>, Unreadable> {
    pinned_within(factory, Duration::ZERO)
}

/// `pinned`, trying a read the database is busy or locked for again until
/// `patience` is up: only where the thread may wait (`read_at_start`),
/// never on the async threads, which answer unreadable at once instead.
fn pinned_within(factory: &Factory, patience: Duration) -> Result<Option<Membership>, Unreadable> {
    if let Some(known) = crate::locking::lock(&factory.feed.pinned).clone() {
        return Ok(known);
    }
    let read = read_membership(factory, patience).map_err(|why| {
        if !factory.feed.unreadable_said.swap(true, std::sync::atomic::Ordering::Relaxed) {
            tracing::error!(%why, "can't read which organization this Claktory belongs to: every request is refused until it can");
        }
        Unreadable
    })?;
    *crate::locking::lock(&factory.feed.pinned) = Some(read.clone());
    // Connections that started while it couldn't be read were sent
    // nothing: they see what they may again.
    if factory.feed.unreadable_said.swap(false, std::sync::atomic::Ordering::Relaxed) {
        crate::grants::changed(factory);
    }
    Ok(read)
}

/// Whether this Claktory is pinned to an organization, as last read,
/// without reading the database: for a caller that mustn't wait on it.
/// None while it hasn't been read.
pub(crate) fn pinned_as_read(factory: &Factory) -> Option<bool> {
    crate::locking::lock(&factory.feed.pinned).as_ref().map(Option::is_some)
}

/// The record of which organization this Claktory belongs to can't be
/// read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unreadable;

/// How long the record is waited for at start while another connection
/// holds the database (busy or locked), as the store waits for a write.
const STORE_PATIENCE: Duration = Duration::from_secs(5);

/// Reads which organization this Claktory belongs to at start, off the
/// async threads, so requests find it known.
pub(crate) async fn read_at_start(factory: &Arc<Factory>) {
    let factory = factory.clone();
    let _ = tokio::task::spawn_blocking(move || pinned_within(&factory, STORE_PATIENCE)).await;
}

fn read_membership(factory: &Factory, patience: Duration) -> Result<Option<Membership>, String> {
    let started = std::time::Instant::now();
    let row = loop {
        match membership_row(factory) {
            Err(error)
                if matches!(error.sqlite_error_code(), Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked))
                    && started.elapsed() < patience =>
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            read => break read.map_err(|error| error.to_string())?,
        }
    };
    let Some(Row { org, role, publisher, addresses, relays }) = row else { return Ok(None) };
    let unreadable = || "its record doesn't read".to_owned();
    Ok(Some(Membership {
        org: Key::from_b64(&org).ok_or_else(unreadable)?,
        role: match role.as_str() {
            "org" => Role::Org,
            "member" => Role::Member,
            _ => return Err(unreadable()),
        },
        publisher: Key::from_hex(&publisher).ok_or_else(unreadable)?,
        addresses: serde_json::from_str(&addresses).map_err(|_| unreadable())?,
        relays: serde_json::from_str(&relays).map_err(|_| unreadable())?,
    }))
}

/// The membership record, as stored.
struct Row {
    org: String,
    role: String,
    publisher: String,
    addresses: String,
    relays: String,
}

fn membership_row(factory: &Factory) -> rusqlite::Result<Option<Row>> {
    factory
        .store
        .db()
        .query_row("SELECT org, role, publisher, addresses, relays FROM org_membership", [], |row| {
            Ok(Row { org: row.get(0)?, role: row.get(1)?, publisher: row.get(2)?, addresses: row.get(3)?, relays: row.get(4)? })
        })
        .optional()
}

/// Pins this Claktory to `membership`'s organization, once: a Claktory
/// already pinned stays as it is.
fn pin(factory: &Factory, membership: &Membership) -> Result<(), String> {
    if !enabled(factory) {
        return Err("Organizations are off on this Claktory.".to_owned());
    }
    let role = match membership.role {
        Role::Org => "org",
        Role::Member => "member",
    };
    factory
        .store
        .db()
        .execute(
            "INSERT INTO org_membership (one, org, role, publisher, addresses, relays) VALUES (1, ?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                membership.org.b64(),
                role,
                membership.publisher.hex(),
                serde_json::to_string(&membership.addresses).unwrap_or_default(),
                serde_json::to_string(&membership.relays).unwrap_or_default()
            ],
        )
        .map_err(|error| format!("This Claktory already belongs to an organization ({error})."))?;
    *crate::locking::lock(&factory.feed.pinned) = Some(Some(membership.clone()));
    Ok(())
}

/// The documents held, each checked against `org` now, with its signed
/// text; one that doesn't check out is left out, and logged.
fn held_texts(factory: &Factory, org: &Key) -> Vec<(Document, String)> {
    let rows: Vec<(String, String, i64, String)> = {
        let db = factory.store.db();
        let read = db.prepare("SELECT topic, scope, version, text FROM feed_docs").and_then(|mut statement| {
            statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?.collect::<Result<Vec<_>, _>>()
        });
        read.inspect_err(|error| tracing::error!(%error, "could not read the feed's documents")).unwrap_or_default()
    };
    rows.into_iter()
        .filter_map(|(topic, scope, version, text)| {
            let document = Document::open(&text, org)
                .filter(|document| document.topic == topic && document.scope.to_string() == scope && document.version as i64 == version);
            if document.is_none() {
                tracing::error!(%topic, %scope, "a document held doesn't check out with the organization's key; it's left out");
            }
            Some((document?, text))
        })
        .collect()
}

/// The documents held, each checked against `org` now.
fn held(factory: &Factory, org: &Key) -> Vec<Document> {
    held_texts(factory, org).into_iter().map(|(document, _)| document).collect()
}

/// The documents in force here, each checked against the organization's
/// key now; none on a Claktory in no organization.
pub(crate) fn documents(factory: &Factory) -> Vec<Document> {
    membership(factory).map(|membership| held(factory, &membership.org)).unwrap_or_default()
}

/// On the org Claktory, keeps `device` waiting for an admin or approval,
/// with the Google account it proved: false when too many wait already,
/// in all or for that email.
pub(crate) fn wait_for_approval(factory: &Factory, device: &Key, email: &str, sub: &str, name: &str, platform: &str) -> bool {
    let db = factory.store.db();
    let waiting: i64 =
        db.query_row("SELECT count(*) FROM org_waiting WHERE device != ?1", [device.hex()], |row| row.get(0)).unwrap_or(MOST_WAITING);
    let theirs: i64 = db
        .query_row("SELECT count(*) FROM org_waiting WHERE device != ?1 AND email = ?2", rusqlite::params![device.hex(), email], |row| {
            row.get(0)
        })
        .unwrap_or(MOST_WAITING_EACH);
    if waiting >= MOST_WAITING || theirs >= MOST_WAITING_EACH {
        return false;
    }
    db.execute(
        "INSERT OR REPLACE INTO org_waiting (device, email, sub, name, platform, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![device.hex(), email, sub, name, platform, now()],
    )
    .inspect_err(|error| tracing::error!(%error, "could not keep a device waiting"))
    .is_ok()
}

/// On the org Claktory, whether `device` waits for an admin or approval.
pub(crate) fn is_waiting(factory: &Factory, device: &Key) -> bool {
    let db = factory.store.db();
    db.query_row("SELECT 1 FROM org_waiting WHERE device = ?1", [device.hex()], |_| Ok(())).optional().ok().flatten().is_some()
}

/// Tests: whether `org.enabled` is on now, as this Claktory read its
/// settings.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn enabled_for_tests(factory: &Factory) -> bool {
    enabled(factory)
}

/// Tests: forgets which organization this Claktory belongs to, as a new
/// start would, so it's read again.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn forget_pinned_for_tests(factory: &Factory) {
    *crate::locking::lock(&factory.feed.pinned) = None;
}

/// Tests: the people in force here.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn people_for_tests(factory: &Factory) -> Vec<Person> {
    documents(factory)
        .into_iter()
        .find(|document| document.topic == "people" && document.scope == Scope::Everyone)
        .and_then(|document| serde_json::from_value::<People>(document.body).ok())
        .map(|people| people.people)
        .unwrap_or_default()
}

/// Tests: the devices waiting on the org Claktory, with their emails.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn waiting_for_tests(factory: &Factory) -> Vec<(String, String)> {
    let db = factory.store.db();
    let Ok(mut statement) = db.prepare("SELECT device, email FROM org_waiting ORDER BY device") else { return Vec::new() };
    statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).and_then(Iterator::collect).unwrap_or_default()
}

/// Keeps `text` if `org` signed it and it's newer than the one held for
/// its topic and scope: the document, if kept.
fn keep(factory: &Factory, org: &Key, text: &str) -> Option<Document> {
    let document = Document::open(text, org)?;
    let scope = document.scope.to_string();
    let version = i64::try_from(document.version).ok()?;
    let db = factory.store.db();
    let kept = db
        .execute(
            "INSERT INTO feed_docs (topic, scope, version, text) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (topic, scope) DO UPDATE SET version = excluded.version, text = excluded.text
             WHERE excluded.version > feed_docs.version",
            rusqlite::params![document.topic, scope, version, text],
        )
        .inspect_err(|error| tracing::error!(%error, "could not keep a document"))
        .ok()?;
    (kept > 0).then_some(document)
}

/// Whether `body` reads as `topic`'s for `scope`, and keeps its rules:
/// the error, for people, if not.
fn check(topic: &str, scope: &Scope, body: &serde_json::Value, publisher: Key) -> Result<(), String> {
    let wrong = |what: &str| format!("That isn't {what}.");
    match topic {
        "directory" | "people" if *scope != Scope::Everyone => return Err(format!("The {topic} is for every Claktory.")),
        "directory" => {
            let directory: Directory = serde_json::from_value(body.clone()).map_err(|_| wrong("a directory"))?;
            if directory.places.iter().any(|place| Key::from_hex(&place.id).is_none()) {
                return Err(wrong("a directory: a place's id isn't an endpoint"));
            }
            if let Some(lookup) = &directory.lookup
                && !lookup.parse::<url::Url>().is_ok_and(|url| claktory_lookup::allowed(&url))
            {
                return Err(format!("The directory's lookup \"{lookup}\" {}.", crate::config::NOT_A_LOOKUP));
            }
        }
        "people" => {
            let people: People = serde_json::from_value(body.clone()).map_err(|_| wrong("a list of people"))?;
            let mut emails = HashSet::new();
            let mut devices = HashSet::new();
            for person in &people.people {
                if Principal::org_person(&person.email, Key([0; 32])).is_err() || person.sub.is_empty() {
                    return Err(wrong("a list of people: each needs an email and the Google account it's pinned to"));
                }
                if !emails.insert(person.email.to_ascii_lowercase()) {
                    return Err(format!("{} is listed twice.", person.email));
                }
                for device in &person.devices {
                    let Some(key) = Key::from_hex(&device.key) else {
                        return Err(wrong("a list of people: a device's key isn't an endpoint"));
                    };
                    if !devices.insert(key) {
                        return Err("A device is listed twice: a device is one person's.".to_owned());
                    }
                }
            }
        }
        "admission" => {
            if *scope != Scope::Place(Place::Claktory(publisher)) {
                return Err("Admission is the organization's Claktory's alone.".to_owned());
            }
            serde_json::from_value::<crate::org::enroll::Admission>(body.clone()).map_err(|_| wrong("an admission rule"))?;
        }
        "grants" => {
            let Scope::Place(Place::Claktory(claktory)) = scope else { return Err("Grants are for one Claktory.".to_owned()) };
            let grants: Grants = serde_json::from_value(body.clone()).map_err(|_| wrong("a list of grants"))?;
            let mut owners = 0;
            let mut admins = 0;
            for record in &grants.grants {
                let grant = record.grant().ok_or_else(|| wrong("a list of grants: one doesn't read as a grant"))?;
                if !Place::Claktory(*claktory).covers(&grant.place) {
                    return Err("A grant is for somewhere else.".to_owned());
                }
                if grant.what == What::Bundle(Bundle::All) {
                    return Err("Everything (a personal Claktory's owner) isn't given in an organization.".to_owned());
                }
                if grant.what == What::Permission(Permission::Devices) {
                    return Err(
                        "Devices aren't given in an organization: a person's devices are the ones the people list names.".to_owned()
                    );
                }
                if grant.what == What::Bundle(Bundle::Admin) && grant.place != Place::Claktory(publisher) {
                    return Err("Admins are given on the organization's own Claktory only.".to_owned());
                }
                owners += usize::from(grant.what == What::Bundle(Bundle::Owner) && grant.place == Place::Claktory(*claktory));
                admins += usize::from(grant.what == What::Bundle(Bundle::Admin));
            }
            if owners > 1 {
                return Err("A Claktory has one owner at most.".to_owned());
            }
            if *claktory == publisher && admins == 0 {
                return Err("The organization needs at least one admin.".to_owned());
            }
        }
        _ => return Err(format!("Claktory doesn't publish \"{topic}\" yet.")),
    }
    Ok(())
}

/// Signs `body` as the latest `topic` for `scope`, on the org Claktory:
/// its version. The Claktories it's for are nudged.
pub fn publish(factory: &Arc<Factory>, topic: &str, scope: Scope, body: serde_json::Value) -> Result<u64, String> {
    let membership = membership(factory).filter(|membership| membership.role == Role::Org);
    let Some(membership) = membership else {
        return Err("Only the organization's own Claktory publishes.".to_owned());
    };
    let key = factory.vault.organization_key().map_err(|_| "The organization's key waits until your secrets are unlocked.".to_owned())?;
    if claktory_link::signed::public(&key) != membership.org {
        return Err("This vault doesn't hold the organization's key.".to_owned());
    }
    check(topic, &scope, &body, membership.publisher)?;
    let version = {
        let db = factory.store.db();
        let last: i64 = db
            .query_row("SELECT COALESCE(MAX(version), 0) FROM feed_docs", [], |row| row.get(0))
            .map_err(|error| format!("Couldn't read the feed: {error}."))?;
        let version = u64::try_from(last).unwrap_or(0) + 1;
        let document =
            Document { v: 1, org: membership.org.b64(), topic: topic.to_owned(), scope: scope.clone(), version, iat: now(), body };
        db.execute(
            "INSERT INTO feed_docs (topic, scope, version, text) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (topic, scope) DO UPDATE SET version = excluded.version, text = excluded.text",
            rusqlite::params![topic, scope.to_string(), version as i64, document.seal(&key)],
        )
        .map_err(|error| format!("Couldn't keep the document: {error}."))?;
        version
    };
    apply(factory);
    nudge(factory, &membership, &scope, version);
    Ok(version)
}

/// What the documents held put in force: whom links trust, and the
/// organization's grants here.
fn trust(membership: &Membership, here: Key, documents: &[Document]) -> Trust {
    let mut trust = Trust {
        org: Some(membership.org),
        claktories: HashSet::from([membership.publisher]),
        addresses: HashMap::from([(membership.publisher, membership.addresses.clone())]),
        relays: membership.relays.clone(),
        ..Trust::default()
    };
    for document in documents {
        match (document.topic.as_str(), &document.scope) {
            ("directory", Scope::Everyone) => {
                let Ok(directory) = serde_json::from_value::<Directory>(document.body.clone()) else { continue };
                for place in directory.places.iter().filter(|place| !place.archived) {
                    let Some(key) = Key::from_hex(&place.id) else { continue };
                    trust.claktories.insert(key);
                    trust.addresses.insert(key, place.addresses.clone());
                }
                trust.relays = directory.relays;
                // One that isn't https (or on the machine itself) is never
                // asked, nor n0's in its place: none at all.
                trust.lookup = directory.lookup.filter(|lookup| {
                    let allowed = lookup.parse::<url::Url>().is_ok_and(|url| claktory_lookup::allowed(&url));
                    if !allowed {
                        tracing::warn!(%lookup, "the directory's lookup {}: none is used", crate::config::NOT_A_LOOKUP);
                    }
                    allowed
                });
            }
            ("people", Scope::Everyone) => {
                let Ok(people) = serde_json::from_value::<People>(document.body.clone()) else { continue };
                trust.revoked_devices = people.revoked_devices.iter().filter_map(|key| Key::from_hex(key)).collect();
                trust.devices = listed_devices(&people, &trust.revoked_devices);
                trust.people = people.people.into_iter().map(|person| (person.email.to_ascii_lowercase(), person.sub)).collect();
            }
            ("grants", Scope::Place(place)) if Place::Claktory(here).covers(place) => {
                let Ok(grants) = serde_json::from_value::<Grants>(document.body.clone()) else { continue };
                // Each under the document's place, and never what only a
                // personal Claktory's owner holds, whatever was signed.
                let fits = |grant: &Grant| {
                    place.covers(&grant.place)
                        && grant.what != What::Bundle(Bundle::All)
                        && grant.what != What::Permission(Permission::Devices)
                };
                trust.grants.extend(grants.grants.iter().filter_map(GrantRecord::grant).filter(fits));
            }
            _ => {}
        }
    }
    trust.claktories.remove(&here);
    trust
}

/// The people's devices, by endpoint: none revoked, and none listed under
/// two people, which is no one's.
fn listed_devices(people: &People, revoked: &HashSet<Key>) -> HashMap<Key, link::Listing> {
    let mut listed: HashMap<Key, link::Listing> = HashMap::new();
    let mut twice = HashSet::new();
    for person in &people.people {
        let email = person.email.to_ascii_lowercase();
        for device in &person.devices {
            let Some(key) = Key::from_hex(&device.key).filter(|key| !revoked.contains(key)) else { continue };
            let listing = link::Listing { email: email.clone(), person: person.name.clone(), name: device.name.clone() };
            if listed.insert(key, listing).is_some_and(|before| before.email != email) {
                twice.insert(key);
            }
        }
    }
    listed.retain(|key, _| !twice.contains(key));
    listed
}

/// Puts the documents held in force, on a Claktory in an organization.
pub(crate) fn apply(factory: &Arc<Factory>) {
    let (Some(membership), Some(here)) = (membership(factory), link::here(factory)) else { return };
    let documents = held(factory, &membership.org);
    link::set_trust(factory, trust(&membership, here, &documents));
    crate::org::door::changed(factory);
}

/// The documents for `place` (its own and everyone's) newer than `have`
/// says, and the latest version among them.
fn for_place(factory: &Factory, org: &Key, place: &Place, have: &BTreeMap<String, u64>) -> (Vec<String>, u64) {
    let documents: Vec<(Document, String)> = held_texts(factory, org)
        .into_iter()
        .filter(|(document, _)| match &document.scope {
            Scope::Everyone => true,
            Scope::Place(scope) => place.covers(scope),
        })
        .collect();
    let latest = documents.iter().map(|(document, _)| document.version).max().unwrap_or(0);
    let texts = documents
        .into_iter()
        .filter(|(document, _)| have.get(&format!("{}/{}", document.topic, document.scope)).is_none_or(|had| document.version > *had))
        .map(|(_, text)| text)
        .collect();
    (texts, latest)
}

#[derive(Deserialize)]
struct Pull {
    #[serde(default)]
    have: BTreeMap<String, u64>,
}

#[derive(Serialize, Deserialize)]
struct Pulled {
    docs: Vec<String>,
    latest: u64,
}

#[derive(Serialize, Deserialize)]
struct Nudge {
    latest: u64,
}

/// Serves `feed.pull` (on the org Claktory, to a Claktory for itself) and
/// `feed.nudge` (on a member, from the organization).
fn serve(factory: &Factory) {
    let pull: link::Method = Arc::new(|factory, _, place, body| {
        Box::pin(async move {
            let membership = membership(&factory).filter(|membership| membership.role == Role::Org);
            let Some(membership) = membership else { return Err(Refusal::refused("not_here", "This isn't the organization's Claktory.")) };
            let pull: Pull = serde_json::from_slice(&body).map_err(|_| Refusal::refused("bad_request", ""))?;
            let (docs, latest) = for_place(&factory, &membership.org, &place, &pull.have);
            Ok(serde_json::to_vec(&Pulled { docs, latest }).unwrap_or_default())
        })
    });
    link::serve_method(factory, "feed.pull", Served { need: link::Need::ItsOwn, method: pull });
    let nudge: link::Method = Arc::new(|factory, _, _, body| {
        Box::pin(async move {
            let nudge: Nudge = serde_json::from_slice(&body).map_err(|_| Refusal::refused("bad_request", ""))?;
            let Some(membership) = membership(&factory).filter(|membership| membership.role == Role::Member) else {
                return Err(Refusal::refused("not_here", "This isn't one of the organization's members."));
            };
            let latest = held(&factory, &membership.org).iter().map(|document| document.version).max().unwrap_or(0);
            if nudge.latest > latest {
                factory.feed.nudged.notify_one();
            }
            Ok(b"{}".to_vec())
        })
    });
    link::serve_method(factory, "feed.nudge", Served { need: link::Need::Organization, method: nudge });
    if membership(factory).is_some_and(|membership| membership.role == Role::Org) {
        crate::org::enroll::serve(factory);
    }
}

/// Tells the Claktories `scope` is for that there's a new document, as
/// the organization; each pulls if it's behind.
fn nudge(factory: &Arc<Factory>, membership: &Membership, scope: &Scope, latest: u64) {
    let Some(here) = link::here(factory) else { return };
    let Ok(key) = factory.vault.organization_key() else { return };
    let trust = trust(membership, here, &held(factory, &membership.org));
    let targets: Vec<Key> = match scope {
        Scope::Everyone => trust.claktories.iter().copied().collect(),
        Scope::Place(place) => trust.claktories.iter().copied().filter(|claktory| Place::Claktory(*claktory).covers(place)).collect(),
    };
    let body = serde_json::to_vec(&Nudge { latest }).unwrap_or_default();
    for target in targets {
        let factory = factory.clone();
        let key = key.clone();
        let (relays, addresses) = (trust.relays.clone(), trust.addresses.get(&target).cloned().unwrap_or_default());
        let body = body.clone();
        let org = Principal::Organization(membership.org);
        tokio::spawn(async move {
            let to = link::Destination { to: target, relays: &relays, addresses: &addresses };
            if let Err(error) = link::call_as(&factory, &key, &org, to, "feed.nudge", &body).await {
                tracing::debug!(%error, claktory = %target.hex(), "a nudge didn't reach it");
            }
        });
    }
}

/// On a member, pulls what's new from the org Claktory: how many
/// documents it kept.
pub async fn pull(factory: &Arc<Factory>) -> Result<usize, String> {
    let membership = membership(factory).filter(|membership| membership.role == Role::Member);
    let Some(membership) = membership else {
        return Err("This isn't one of an organization's members.".to_owned());
    };
    let here = link::here(factory).ok_or("This Claktory has no endpoint yet.")?;
    let documents = held(factory, &membership.org);
    let have: BTreeMap<String, u64> =
        documents.iter().map(|document| (format!("{}/{}", document.topic, document.scope), document.version)).collect();
    let trust = trust(&membership, here, &documents);
    let addresses = trust.addresses.get(&membership.publisher).cloned().unwrap_or_default();
    let body = serde_json::to_vec(&serde_json::json!({ "have": have })).unwrap_or_default();
    let answer = link::call(factory, membership.publisher, &trust.relays, &addresses, "feed.pull", &body)
        .await
        .map_err(|error| format!("The organization's Claktory didn't answer: {error}."))?;
    if answer.header.status != Status::Ok {
        return Err(format!("The organization's Claktory refused: {}.", answer.header.code));
    }
    let pulled: Pulled =
        serde_json::from_slice(&answer.body).map_err(|_| "The organization's Claktory answered with something else.".to_owned())?;
    let mine = Place::Claktory(here);
    let kept = pulled
        .docs
        .iter()
        .filter(|text| {
            Document::open(text, &membership.org).is_some_and(|document| match &document.scope {
                Scope::Everyone => true,
                Scope::Place(place) => mine.covers(place),
            })
        })
        .filter(|text| keep(factory, &membership.org, text).is_some())
        .count();
    if kept > 0 {
        apply(factory);
    }
    Ok(kept)
}

/// Puts the feed in force at start and keeps a member's up to date: at
/// start, when nudged and every 10 minutes.
pub(crate) async fn monitor(factory: Weak<Factory>) {
    let mut serving = false;
    loop {
        let Some(strong) = factory.upgrade() else { return };
        let nudged = strong.feed.nudged.clone();
        if let Some(membership) = membership(&strong) {
            if !serving {
                serve(&strong);
                apply(&strong);
                serving = true;
            }
            if membership.role == Role::Member
                && let Err(error) = pull(&strong).await
            {
                tracing::info!(%error, "couldn't pull the organization's feed");
            }
        }
        drop(strong);
        let _ = tokio::time::timeout(EVERY, nudged.notified()).await;
    }
}

/// Tests: makes this Claktory its organization's own (its key made in
/// its vault, the vault made first if need be), publishing from now on:
/// the organization's key.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn found_for_tests(factory: &Arc<Factory>) -> Result<Key, String> {
    if !factory.vault.exists() {
        factory.vault.create(None, false).map_err(|error| error.to_string())?;
    }
    let key = factory.vault.organization_key().map_err(|error| error.to_string())?;
    let here = link::here(factory).ok_or("no endpoint")?;
    let org = claktory_link::signed::public(&key);
    pin(factory, &Membership { org, role: Role::Org, publisher: here, addresses: Vec::new(), relays: Vec::new() })?;
    serve(factory);
    apply(factory);
    Ok(org)
}

/// Tests: makes this Claktory a member of `org`, whose Claktory is
/// `publisher`, reached at `addresses`; it pulls at once.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn join_for_tests(factory: &Arc<Factory>, org: Key, publisher: Key, addresses: Vec<String>) -> Result<(), String> {
    pin(factory, &Membership { org, role: Role::Member, publisher, addresses, relays: Vec::new() })?;
    serve(factory);
    apply(factory);
    factory.feed.nudged.notify_one();
    Ok(())
}

/// Tests: the documents in force here, by topic and scope, with their
/// versions.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn held_for_tests(factory: &Factory) -> Vec<(String, String, u64)> {
    let Some(membership) = membership(factory) else { return Vec::new() };
    let mut held: Vec<_> =
        held(factory, &membership.org).into_iter().map(|document| (document.topic, document.scope.to_string(), document.version)).collect();
    held.sort();
    held
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(byte: u8) -> Key {
        Key([byte; 32])
    }

    fn grants(records: serde_json::Value) -> serde_json::Value {
        serde_json::json!({ "grants": records })
    }

    #[test]
    fn grants_keep_one_owner_a_claktory_and_an_admin_for_the_organization() {
        let org = key(7);
        let (publisher, member) = (key(1), key(2));
        let person = |email: &str| Principal::org_person(email, org).unwrap().to_string();
        let on = |claktory: Key| Scope::Place(Place::Claktory(claktory));
        let owner = |email: &str, claktory: Key| serde_json::json!({"who": person(email), "bundle": "owner", "place": format!("claktory:{}", claktory.hex())});
        let admin =
            serde_json::json!({"who": person("cto@urcompany.com"), "bundle": "admin", "place": format!("claktory:{}", publisher.hex())});

        assert_eq!(check("grants", &on(member), &grants(serde_json::json!([owner("ana@urcompany.com", member)])), publisher), Ok(()));
        let two = grants(serde_json::json!([owner("ana@urcompany.com", member), owner("bo@urcompany.com", member)]));
        assert!(check("grants", &on(member), &two, publisher).is_err(), "two owners");
        let elsewhere = grants(serde_json::json!([owner("ana@urcompany.com", publisher)]));
        assert!(check("grants", &on(member), &elsewhere, publisher).is_err(), "a grant for another Claktory");
        assert!(check("grants", &on(publisher), &grants(serde_json::json!([])), publisher).is_err(), "no admin left");
        assert_eq!(check("grants", &on(publisher), &grants(serde_json::json!([admin])), publisher), Ok(()));
        let both = grants(
            serde_json::json!([{"who": person("ana@urcompany.com"), "bundle": "owner", "permission": "use", "place": format!("claktory:{}", member.hex())}]),
        );
        assert!(check("grants", &on(member), &both, publisher).is_err(), "a bundle and a permission");
        assert!(check("grants", &Scope::Everyone, &grants(serde_json::json!([])), publisher).is_err(), "grants for everyone");
        assert!(check("people", &on(member), &serde_json::json!({"people": []}), publisher).is_err(), "people for one Claktory");
        assert!(check("seats", &Scope::Everyone, &serde_json::json!({}), publisher).is_err(), "a topic not published yet");
        let bundle = |name: &str, claktory: Key| {
            grants(
                serde_json::json!([{"who": person("ana@urcompany.com"), "bundle": name, "place": format!("claktory:{}", claktory.hex())}]),
            )
        };
        assert!(check("grants", &on(member), &bundle("all", member), publisher).is_err(), "everything, a personal Claktory's");
        assert!(check("grants", &on(member), &bundle("admin", member), publisher).is_err(), "an admin on a member");
        let devices = grants(
            serde_json::json!([{"who": person("ana@urcompany.com"), "permission": "devices", "place": format!("claktory:{}", member.hex())}]),
        );
        assert!(check("grants", &on(member), &devices, publisher).is_err(), "devices, a personal Claktory's");
    }

    #[test]
    fn a_device_is_one_persons_and_a_revoked_one_is_no_ones() {
        let publisher = key(1);
        let listed = |people: serde_json::Value, revoked: Vec<String>| serde_json::json!({"people": people, "revoked_devices": revoked});
        let ana = |devices: Vec<String>| serde_json::json!({"email": "ana@urcompany.com", "sub": "1", "devices": devices.iter().map(|key| serde_json::json!({"key": key})).collect::<Vec<_>>()});
        let bo = |devices: Vec<String>| serde_json::json!({"email": "bo@urcompany.com", "sub": "2", "devices": devices.iter().map(|key| serde_json::json!({"key": key})).collect::<Vec<_>>()});
        let (one, two) = (key(4).hex(), key(5).hex());
        let shared = listed(serde_json::json!([ana(vec![one.clone()]), bo(vec![one.clone()])]), vec![]);
        assert!(check("people", &Scope::Everyone, &shared, publisher).is_err(), "one device under two people");
        let bad = listed(serde_json::json!([ana(vec!["not a key".into()])]), vec![]);
        assert!(check("people", &Scope::Everyone, &bad, publisher).is_err(), "a device that isn't an endpoint");

        let people: People = serde_json::from_value(listed(serde_json::json!([ana(vec![one.clone(), two.clone()])]), vec![two])).unwrap();
        let listed_now = listed_devices(&people, &HashSet::from([key(5)]));
        assert_eq!(listed_now.keys().collect::<Vec<_>>(), vec![&key(4)], "the revoked device isn't listed");
        assert_eq!(listed_now[&key(4)].email, "ana@urcompany.com");
        let shared: People = serde_json::from_value(shared).unwrap();
        assert!(listed_devices(&shared, &HashSet::new()).is_empty(), "signed anyway, a device under two people is no one's");
    }

    #[test]
    fn whats_in_force_comes_from_the_directory_people_and_this_claktorys_grants() {
        let org = key(7);
        let (publisher, here, other) = (key(1), key(2), key(3));
        let membership = Membership { org, role: Role::Member, publisher, addresses: vec!["10.0.0.4:7600".into()], relays: vec![] };
        let document = |topic: &str, scope: Scope, body: serde_json::Value| Document {
            v: 1,
            org: org.b64(),
            topic: topic.into(),
            scope,
            version: 1,
            iat: 0,
            body,
        };
        let ana = Principal::org_person("ana@urcompany.com", org).unwrap();
        let grant_on = |claktory: Key| {
            grants(serde_json::json!([{"who": ana.to_string(), "bundle": "owner", "place": format!("claktory:{}", claktory.hex())}]))
        };
        let documents = [
            document(
                "directory",
                Scope::Everyone,
                serde_json::json!({"places": [
                    {"id": publisher.hex(), "role": "org", "addresses": ["10.0.0.9:7600"]},
                    {"id": here.hex(), "role": "member"},
                    {"id": other.hex(), "role": "member", "archived": true}
                ], "relays": ["https://relay.example"]}),
            ),
            document(
                "people",
                Scope::Everyone,
                serde_json::json!({"people": [{"email": "Ana@urcompany.com", "sub": "1077"}], "revoked_devices": [key(9).hex()]}),
            ),
            document("grants", Scope::Place(Place::Claktory(here)), grant_on(here)),
            document("grants", Scope::Place(Place::Claktory(other)), grant_on(other)),
            document(
                "grants",
                Scope::Place(Place::App { claktory: here, app: "charts".into(), piece: None }),
                grants(serde_json::json!([
                    {"who": ana.to_string(), "bundle": "owner", "place": format!("claktory:{}", here.hex())},
                    {"who": ana.to_string(), "bundle": "all", "place": format!("claktory:{}/app/charts", here.hex())}
                ])),
            ),
        ];
        let trust = trust(&membership, here, &documents);
        assert_eq!(trust.claktories, HashSet::from([publisher]), "listed, not archived, not itself");
        assert_eq!(trust.addresses.get(&publisher), Some(&vec!["10.0.0.9:7600".to_owned()]), "the directory's addresses");
        assert_eq!(trust.relays, vec!["https://relay.example".to_owned()]);
        assert_eq!(trust.lookup, None);
        assert_eq!(trust.people.get("ana@urcompany.com"), Some(&"1077".to_owned()));
        assert_eq!(trust.revoked_devices, HashSet::from([key(9)]));
        assert_eq!(
            trust.grants,
            vec![Grant { who: ana, what: What::Bundle(Bundle::Owner), place: Place::Claktory(here) }],
            "only this Claktory's"
        );
    }

    #[test]
    fn a_directorys_lookup_is_taken_only_over_https_or_on_the_machine_itself() {
        let (org, publisher, here) = (key(7), key(1), key(2));
        let membership = Membership { org, role: Role::Member, publisher, addresses: vec![], relays: vec![] };
        let directory = |lookup: &str| serde_json::json!({"places": [], "relays": [], "lookup": lookup});
        let read = |lookup: &str| {
            let document = Document {
                v: 1,
                org: org.b64(),
                topic: "directory".into(),
                scope: Scope::Everyone,
                version: 1,
                iat: 0,
                body: directory(lookup),
            };
            trust(&membership, here, &[document]).lookup
        };
        for lookup in ["https://lookup.example/pkarr", "http://127.0.0.1:7/pkarr"] {
            assert_eq!(read(lookup), Some(lookup.to_owned()));
            assert_eq!(check("directory", &Scope::Everyone, &directory(lookup), publisher), Ok(()));
        }
        for lookup in ["http://lookup.example/pkarr", "not a url"] {
            assert_eq!(read(lookup), None, "{lookup}");
            let refused = check("directory", &Scope::Everyone, &directory(lookup), publisher);
            assert!(refused.as_ref().is_err_and(|why| why.contains("isn't an https URL")), "{lookup}: {refused:?}");
        }
    }
}
