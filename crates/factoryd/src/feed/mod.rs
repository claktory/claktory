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
//! - **Seen.** The org Claktory keeps which version of each topic and scope
//!   each Claktory says it holds as it pulls, never newer than it
//!   published for it (`feed_seen`; a member that kept something asks once
//!   more at once to say so), so it can tell which haven't had a change, a
//!   removal say, yet (`behind`).
//! - **Reports.** After each pull a member sends its org Claktory the
//!   reports its settings ask for (`feed.up`, `up`): its usage, by hour.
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

pub mod settings;
pub mod up;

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

pub(crate) const SEEN: &str = "
-- On the org Claktory: what each of the organization's Claktories
-- (endpoint, hex) said it holds when it last pulled, a JSON object of each
-- topic and scope's version (people/* at 4, say), none newer than was published
-- for it, and when (Unix seconds), so it shows which haven't had a change
-- yet.
CREATE TABLE feed_seen (
    claktory TEXT PRIMARY KEY,
    holds TEXT NOT NULL,
    at INTEGER NOT NULL
);
";

/// The most devices waiting at once on the org Claktory, and for one email.
const MOST_WAITING: i64 = 100;
const MOST_WAITING_EACH: i64 = 3;

/// How often a member pulls when nothing nudges it.
pub(crate) const EVERY: Duration = Duration::from_secs(600);
/// How soon a member's first pull, with its deploy token, is tried again,
/// the first time and at the most.
const FIRST_PULL_BACK_OFF: Duration = Duration::from_secs(1);
const MOST_FIRST_PULL_BACK_OFF: Duration = Duration::from_secs(60);

/// The feed's state: what wakes the member's puller.
#[derive(Debug, Default)]
pub(crate) struct State {
    nudged: Arc<tokio::sync::Notify>,
    /// Told whenever the documents in force are put in force again.
    applied: Arc<tokio::sync::Notify>,
    /// What the documents put in force here; None in no organization.
    in_force: std::sync::Mutex<Option<Arc<settings::InForce>>>,
    /// The providers held back here and why, by provider id, as the models
    /// were last refreshed (`settings::held_back`).
    held_back: std::sync::Mutex<BTreeMap<String, String>>,
    /// The membership as read: None until it's first read; it changes only
    /// when it's pinned.
    pinned: std::sync::Mutex<Option<Option<Membership>>>,
    /// Whether the membership couldn't be read the last time, so the log
    /// says it once, and its being read again tells the connections.
    unreadable_said: std::sync::atomic::AtomicBool,
    /// The documents pulled that didn't read here, by topic, scope and
    /// version, so the log says each once.
    unread_said: std::sync::Mutex<HashSet<(String, String, u64)>>,
    /// Why this computer couldn't contain agents' commands as this
    /// Claktory joined its organization, until they're contained.
    uncontainable: std::sync::Mutex<Option<String>>,
    /// Tests: publishes without checking the body, as a newer org
    /// Claktory's would read to an older member.
    #[cfg(feature = "test-hooks")]
    unchecked: std::sync::atomic::AtomicBool,
    /// Held while a member sends its reports (`up::send`), one round at a
    /// time.
    sending_up: tokio::sync::Mutex<()>,
    /// On the org Claktory: when the usage Claktories reported was last
    /// swept (`up::sweep_daily`), Unix seconds; 0 before the first.
    swept_up: std::sync::atomic::AtomicI64,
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
    /// The organization's own email domains (its admission's): a sign-in
    /// with an email in one counts as the organization's.
    #[serde(default)]
    pub domains: Vec<String>,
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

/// The `people` topic: who's in the organization, the devices that no
/// longer count, and the people taken out of it, who don't enroll again
/// whatever admission says.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct People {
    pub people: Vec<Person>,
    #[serde(default)]
    pub revoked_devices: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<Removed>,
}

/// Someone taken out of the organization, and when (Unix seconds).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Removed {
    pub email: String,
    pub at: i64,
}

impl People {
    /// Whether `email` was taken out of the organization.
    pub fn removed(&self, email: &str) -> bool {
        self.removed.iter().any(|removed| removed.email.eq_ignore_ascii_case(email))
    }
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

/// Why organization traffic doesn't go in or out of this Claktory now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Out {
    /// Which organization it belongs to can't be read.
    Unreadable,
    /// It's pinned to an organization, and its agents' commands aren't
    /// contained.
    Uncontained,
}

impl Out {
    /// Why, as the person and a refused caller read it: on a computer that
    /// couldn't contain agents' commands as it joined, that, and why.
    pub(crate) fn said(self, factory: &Factory) -> String {
        match self {
            Out::Unreadable => "This Claktory can't read which organization it belongs to, so nothing goes to or comes from it.".to_owned(),
            Out::Uncontained => match crate::locking::lock(&factory.feed.uncontainable).clone() {
                Some(why) => format!("This Claktory is out of its organization: this computer can't contain its agents' commands. {why}"),
                None => UNCONTAINED.to_owned(),
            },
        }
    }
}

/// Why a Claktory pinned to an organization is out of it for now.
pub const UNCONTAINED: &str = "This Claktory is out of its organization while its agents' commands aren't contained: nothing goes to or comes from the organization until they are.";

/// Whether organization traffic (`crate::link`: its connections, requests,
/// calls and streamed frames, both ways) goes in and out of this Claktory
/// now. On one pinned to an organization (`pinned`, in factory.db, whatever
/// `org.enabled` says), only while its agents' commands are contained
/// (`crate::sandbox::on`, what the runner contains them by), so nothing an
/// organization sends reaches a computer where an agent's command runs
/// uncontained. Asked at each of them, so containment turned off takes it
/// out at once and turned on brings it back. A Claktory in no organization
/// has no one to trust (`apply` puts trust in force only on a pinned one),
/// so the links' own gate keeps it shut.
pub(crate) fn traffic(factory: &Factory) -> Result<(), Out> {
    match pinned(factory) {
        Err(Unreadable) => Err(Out::Unreadable),
        Ok(Some(_)) if !crate::sandbox::on(factory) => Err(Out::Uncontained),
        Ok(_) => Ok(()),
    }
}

/// Containment turned on or off: on a Claktory in an organization, said in
/// the log, and its links looked at again (`Factory::links_trust_changed`),
/// so those that may no longer carry anything close at once.
pub(crate) fn containment_changed(factory: &Factory) {
    if !matches!(pinned(factory), Ok(Some(_))) {
        return;
    }
    match traffic(factory) {
        Err(out) => tracing::warn!(why = out.said(factory), "out of the organization"),
        Ok(()) => {
            crate::locking::lock(&factory.feed.uncontainable).take();
            tracing::info!("back in the organization: agents' commands are contained again");
        }
    }
    factory.links_trust_changed();
}

/// Tests: why Settings says this Claktory is out of its organization ("" while
/// it's in); None before its documents are in force.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn out_shown_for_tests(factory: &Factory) -> Option<String> {
    factory.feed.org_here_now(factory).map(|here| here.out)
}

/// Tests: whether organization traffic goes in and out now, and why not.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn traffic_for_tests(factory: &Factory) -> Result<(), String> {
    traffic(factory).map_err(|out| out.said(factory))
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
    let reading = factory.clone();
    let _ = tokio::task::spawn_blocking(move || pinned_within(&reading, STORE_PATIENCE)).await;
    // Providers held back while it couldn't be read are let go once it's
    // known that no organization holds them.
    if !crate::locking::lock(&factory.feed.held_back).is_empty() {
        factory.refresh_models().await;
    }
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
/// already pinned stays as it is. Its agents' commands are contained from
/// then on (`crate::sandbox::contain_for_organization`).
pub(crate) fn pin(factory: &Factory, membership: &Membership) -> Result<(), String> {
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
    if let Err(why) = crate::sandbox::contain_for_organization(factory) {
        tracing::warn!(%why, "this computer can't contain agents' commands, so this Claktory stays out of its organization until it can");
        *crate::locking::lock(&factory.feed.uncontainable) = Some(why);
    }
    crate::apps::bundled::place_changed(factory);
    // What was in force before belongs to no organization now: nothing is,
    // until this one's documents are applied.
    *crate::locking::lock(&factory.feed.in_force) = None;
    Ok(())
}

/// The documents held, each checked against `org` now, with its signed
/// text; one that doesn't check out is left out, and logged. On a member,
/// one of a topic this version knows is left out too unless it reads here
/// ([reads_here]): a document kept while its topic was unknown, before an
/// update taught it, comes into force only once checked.
fn held_texts(factory: &Factory, org: &Key) -> Vec<(Document, String)> {
    let member = membership(factory).filter(|membership| membership.role == Role::Member);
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
            let document = document?;
            if let Some(member) = &member
                && !reads_here(factory, member, &document)
            {
                return None;
            }
            Some((document, text))
        })
        .collect()
}

/// Whether `document`, signed by the organization, reads on this member:
/// its topic is one this version doesn't know (kept, never used), or its
/// body is its topic's as this version reads it and keeps its rules
/// (`check`, as the org Claktory checked it before signing). The log says
/// once per topic, scope and version when it doesn't, which needs a newer
/// Claktory.
fn reads_here(factory: &Factory, membership: &Membership, document: &Document) -> bool {
    let why = match check(&document.topic, &document.scope, &document.body, membership.publisher) {
        Ok(()) | Err(Unread::UnknownTopic) => return true,
        Err(Unread::Invalid(why)) => why,
    };
    let first =
        crate::locking::lock(&factory.feed.unread_said).insert((document.topic.clone(), document.scope.to_string(), document.version));
    if first {
        tracing::warn!(
            topic = %document.topic,
            scope = %document.scope,
            version = document.version,
            %why,
            "a document from the organization doesn't read here, so it isn't used: it needs a newer Claktory"
        );
    }
    false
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

/// The organization's chat Claktory, as the directory in force lists it
/// (role chat, not archived): None when it lists none, or in no
/// organization.
pub(crate) fn chat_claktory(factory: &Factory) -> Option<Key> {
    documents(factory)
        .into_iter()
        .filter(|document| document.topic == "directory" && document.scope == Scope::Everyone)
        .filter_map(|document| serde_json::from_value::<Directory>(document.body).ok())
        .flat_map(|directory| directory.places)
        .find(|place| place.role == ListedRole::Chat && !place.archived)
        .and_then(|place| Key::from_hex(&place.id))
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
    .is_ok_and(|_| {
        crate::org::door::changed(factory);
        true
    })
}

/// On the org Claktory, the devices waiting for an admin or approval
/// (hex), for the door to let reach it meanwhile.
pub(crate) fn waiting_devices(factory: &Factory) -> std::collections::BTreeSet<String> {
    let db = factory.store.db();
    crate::store::query(&db, "SELECT device FROM org_waiting", [], |row| row.get(0))
        .inspect_err(|error| tracing::error!(%error, "could not read the devices waiting"))
        .unwrap_or_default()
        .into_iter()
        .collect()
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

/// Tests: the body of `topic` for `scope` in force here.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn document_for_tests(factory: &Factory, topic: &str, scope: &Scope) -> Option<serde_json::Value> {
    documents(factory).into_iter().find(|document| document.topic == topic && document.scope == *scope).map(|document| document.body)
}

/// Tests: publishes `body` as the latest `topic` for `scope` on the org
/// Claktory without checking it, as a newer Claktory with fields this one
/// doesn't know would publish it.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn publish_unchecked_for_tests(factory: &Arc<Factory>, topic: &str, scope: Scope, body: serde_json::Value) -> Result<u64, String> {
    use std::sync::atomic::Ordering;
    factory.feed.unchecked.store(true, Ordering::Relaxed);
    let published = publish(factory, topic, scope, body);
    factory.feed.unchecked.store(false, Ordering::Relaxed);
    published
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

/// Keeps `text` if the organization signed it, it reads here and it's
/// newer than the one held for its topic and scope: the document, if kept.
///
/// Reads here ([reads_here]): a topic this version doesn't know is kept,
/// and not used; one it knows has its body checked as the org Claktory
/// checked it before signing. One that fails, a newer org Claktory's with
/// a field this one doesn't know, say, is left out: the one before it
/// stays in force, what this Claktory says it holds of that topic doesn't
/// move, so the org Claktory sees it behind. The signature is checked
/// first; one the organization didn't sign is refused as before.
fn keep(factory: &Factory, membership: &Membership, text: &str) -> Option<Document> {
    let document = Document::open(text, &membership.org)?;
    if !reads_here(factory, membership, &document) {
        return None;
    }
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

/// Why a document doesn't read here (`check`).
#[derive(Debug, PartialEq, Eq)]
enum Unread {
    /// Its topic isn't one this version of Claktory reads: a newer one's.
    UnknownTopic,
    /// Its body isn't its topic's as this version reads it, or breaks its
    /// rules: why, for people.
    Invalid(String),
}

impl From<String> for Unread {
    fn from(why: String) -> Self {
        Unread::Invalid(why)
    }
}

/// Whether `body` reads as `topic`'s for `scope`, and keeps its rules:
/// why not, if not. The one list of the topics this version reads: any
/// other is `Unread::UnknownTopic`.
fn check(topic: &str, scope: &Scope, body: &serde_json::Value, publisher: Key) -> Result<(), Unread> {
    let wrong = |what: &str| format!("That isn't {what}.");
    match topic {
        "directory" | "people" if *scope != Scope::Everyone => return Err(Unread::Invalid(format!("The {topic} is for every Claktory."))),
        "directory" => {
            let directory: Directory = serde_json::from_value(body.clone()).map_err(|_| wrong("a directory"))?;
            if directory.places.iter().any(|place| Key::from_hex(&place.id).is_none_or(|key| !is_endpoint(&key))) {
                return Err(Unread::Invalid(wrong("a directory: a place's id isn't an endpoint")));
            }
            if let Some(lookup) = &directory.lookup
                && !lookup.parse::<url::Url>().is_ok_and(|url| claktory_lookup::allowed(&url))
            {
                return Err(Unread::Invalid(format!("The directory's lookup \"{lookup}\" {}.", crate::config::NOT_A_LOOKUP)));
            }
            // Every Claktory takes its rooms from the one chat Claktory, and
            // the org app makes its admins that one's visitors (05, D6-4b).
            if directory.places.iter().filter(|place| place.role == ListedRole::Chat && !place.archived).count() > 1 {
                return Err(Unread::Invalid("An organization has one chat Claktory at most.".to_owned()));
            }
        }
        "people" => {
            let people: People = serde_json::from_value(body.clone()).map_err(|_| wrong("a list of people"))?;
            let mut emails = HashSet::new();
            let mut devices = HashSet::new();
            for person in &people.people {
                if Principal::org_person(&person.email, Key([0; 32])).is_err() || person.sub.is_empty() {
                    return Err(Unread::Invalid(wrong("a list of people: each needs an email and the Google account it's pinned to")));
                }
                if !emails.insert(person.email.to_ascii_lowercase()) {
                    return Err(Unread::Invalid(format!("{} is listed twice.", person.email)));
                }
                for device in &person.devices {
                    let Some(key) = Key::from_hex(&device.key) else {
                        return Err(Unread::Invalid(wrong("a list of people: a device's key isn't an endpoint")));
                    };
                    if !devices.insert(key) {
                        return Err(Unread::Invalid("A device is listed twice: a device is one person's.".to_owned()));
                    }
                }
            }
            for removed in &people.removed {
                if Principal::org_person(&removed.email, Key([0; 32])).is_err() {
                    return Err(Unread::Invalid(wrong("a list of people: someone removed needs an email")));
                }
                if people.people.iter().any(|person| person.email.eq_ignore_ascii_case(&removed.email)) {
                    return Err(Unread::Invalid(format!("{} is both in the organization and removed from it.", removed.email)));
                }
            }
        }
        "admission" => {
            if *scope != Scope::Place(Place::Claktory(publisher)) {
                return Err(Unread::Invalid("Admission is the organization's Claktory's alone.".to_owned()));
            }
            serde_json::from_value::<crate::org::enroll::Admission>(body.clone()).map_err(|_| wrong("an admission rule"))?;
        }
        "grants" => {
            let Scope::Place(Place::Claktory(claktory)) = scope else {
                return Err(Unread::Invalid("Grants are for one Claktory.".to_owned()));
            };
            let grants: Grants = serde_json::from_value(body.clone()).map_err(|_| wrong("a list of grants"))?;
            let mut owners = 0;
            let mut admins = 0;
            for record in &grants.grants {
                let grant = record.grant().ok_or_else(|| wrong("a list of grants: one doesn't read as a grant"))?;
                if !Place::Claktory(*claktory).covers(&grant.place) {
                    return Err(Unread::Invalid("A grant is for somewhere else.".to_owned()));
                }
                if grant.what == What::Bundle(Bundle::All) {
                    return Err(Unread::Invalid("Everything (a personal Claktory's owner) isn't given in an organization.".to_owned()));
                }
                if grant.what == What::Permission(Permission::Devices) {
                    return Err(Unread::Invalid(
                        "Devices aren't given in an organization: a person's devices are the ones the people list names.".to_owned(),
                    ));
                }
                if grant.what == What::Bundle(Bundle::Admin) && grant.place != Place::Claktory(publisher) {
                    return Err(Unread::Invalid("Admins are given on the organization's own Claktory only.".to_owned()));
                }
                owners += usize::from(grant.what == What::Bundle(Bundle::Owner) && grant.place == Place::Claktory(*claktory));
                admins += usize::from(grant.what == What::Bundle(Bundle::Admin));
            }
            if owners > 1 {
                return Err(Unread::Invalid("A Claktory has one owner at most.".to_owned()));
            }
            if *claktory == publisher && admins == 0 {
                return Err(Unread::Invalid("The organization needs at least one admin.".to_owned()));
            }
        }
        "settings" | "update" => settings::check(topic, scope, body).map_err(Unread::Invalid)?,
        "seats" => crate::seats::check(scope, body).map_err(Unread::Invalid)?,
        _ => return Err(Unread::UnknownTopic),
    }
    Ok(())
}

/// Signs `body` as the latest `topic` for `scope`, on the org Claktory:
/// its version. The Claktories it's for are nudged. The organization's own
/// doing (enrolling a device); what someone asks goes by `publish_by`.
pub fn publish(factory: &Arc<Factory>, topic: &str, scope: Scope, body: serde_json::Value) -> Result<u64, String> {
    publish_by(factory, &Publisher::Organization, topic, scope, body, None).map_err(|refused| refused.to_string())
}

/// Who a document is published for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Publisher {
    /// The organization itself, by its own rules (enrolling a device).
    Organization,
    /// Whoever drives the org app: the grants it gives carry its name, and
    /// only a person of the organization gives grants to anyone but
    /// people.
    Driver(Principal),
}

/// Why a document wasn't published.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// This isn't the organization's Claktory.
    NotHere,
    /// The vault is locked, so the organization's key can't sign.
    Locked,
    /// The body breaks its topic's rules: why, for people.
    Invalid(String),
    /// What it was based on isn't in force any more: the version that is.
    Stale(u64),
    /// Only a person may give it: why.
    NotGranted(String),
    Failed(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::NotHere => f.write_str("Only the organization's own Claktory publishes."),
            Refused::Locked => f.write_str("The organization's key waits until your secrets are unlocked."),
            Refused::Invalid(why) | Refused::NotGranted(why) | Refused::Failed(why) => f.write_str(why),
            Refused::Stale(version) => write!(f, "It changed meanwhile (version {version} is in force now)."),
        }
    }
}

/// `publish`, for `by`: only if the version in force for `topic` and
/// `scope` is still `after` (0: none yet), when given, so an edit made on an
/// old read never drops what was published meanwhile; a grant to anyone
/// but a person (an agent, a Claktory, the organization, a device) that
/// isn't in force already only from a person; and each grant new to the
/// document given by the driver, now, whatever the body says.
pub fn publish_by(
    factory: &Arc<Factory>,
    by: &Publisher,
    topic: &str,
    scope: Scope,
    body: serde_json::Value,
    after: Option<u64>,
) -> Result<u64, Refused> {
    let membership = membership(factory).filter(|membership| membership.role == Role::Org);
    let Some(membership) = membership else { return Err(Refused::NotHere) };
    let key = factory.vault.organization_key().map_err(|_| Refused::Locked)?;
    if claktory_link::signed::public(&key) != membership.org {
        return Err(Refused::Failed("This vault doesn't hold the organization's key.".to_owned()));
    }
    #[cfg(feature = "test-hooks")]
    let checked = !factory.feed.unchecked.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(feature = "test-hooks"))]
    let checked = true;
    if checked {
        check(topic, &scope, &body, membership.publisher).map_err(|unread| {
            Refused::Invalid(match unread {
                Unread::UnknownTopic => format!("Claktory doesn't publish \"{topic}\" yet."),
                Unread::Invalid(why) => why,
            })
        })?;
        // A seat is one this Claktory holds, in one place's document at most.
        if topic == "seats" {
            crate::seats::org::publishable(factory, &scope, &body).map_err(Refused::Invalid)?;
        }
    }
    let mut body = body;
    let version = {
        let db = factory.store.db();
        let failed = |error: rusqlite::Error| Refused::Failed(format!("Couldn't read the feed: {error}."));
        let in_force: Option<(i64, String)> = db
            .query_row("SELECT version, text FROM feed_docs WHERE topic = ?1 AND scope = ?2", rusqlite::params![topic, scope.to_string()], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()
            .map_err(failed)?;
        let now_in_force = in_force.as_ref().map_or(0, |(version, _)| u64::try_from(*version).unwrap_or(0));
        if after.is_some_and(|after| after != now_in_force) {
            return Err(Refused::Stale(now_in_force));
        }
        if let Publisher::Driver(driver) = by
            && topic == "grants"
        {
            let before = in_force.as_ref().and_then(|(_, text)| Document::open(text, &membership.org)).map(|document| document.body);
            if !is_a_person(driver, &membership.org) && widens_beyond_people(before.as_ref(), &body, &membership.org) {
                return Err(Refused::NotGranted("only a person gives these grants".to_owned()));
            }
            body = given_by(before.as_ref(), body, driver);
        }
        // A device listed in people gets a pass with no proof of who holds
        // it, so only enrolling and an admin's decision on a waiting device
        // put one in or take one off the revoked list (D6-6); whoever drives
        // a publish of people, person or agent, lists no device under
        // anyone it wasn't listed under, and revokes only more.
        // Nor does it pin anyone to a Google account: only a person's
        // first sign-in does, so it adds no one and changes no one's
        // account (D6-8); and only a person lets someone removed back in.
        if let Publisher::Driver(driver) = by
            && topic == "people"
        {
            let before = in_force.as_ref().and_then(|(_, text)| Document::open(text, &membership.org)).map(|document| document.body);
            if let Some(why) = widens_people(before.as_ref(), &body, is_a_person(driver, &membership.org)) {
                return Err(Refused::NotGranted(why.to_owned()));
            }
        }
        // A key active in the directory is one of the organization's
        // Claktories, the one marked "org" is the organization's own, and
        // the one marked "chat" hosts its rooms, with its admins as its
        // visitors; so only a person makes one active (listing it, or
        // bringing it back from the archive), moves the "org" mark or gives
        // a place the "chat" one (09 §4, D6-4, D6-4b); renaming, archiving,
        // removing one or moving it from chat to member is anyone's with
        // the grant.
        if let Publisher::Driver(driver) = by
            && topic == "directory"
            && !is_a_person(driver, &membership.org)
        {
            let before = in_force.as_ref().and_then(|(_, text)| Document::open(text, &membership.org)).map(|document| document.body);
            if widens_directory(before.as_ref(), &body) {
                return Err(Refused::NotGranted(
                    "only a person adds a Claktory to the organization, brings one back, says which is its own or makes one its chat Claktory"
                        .to_owned(),
                ));
            }
            // Where every Claktory publishes itself and looks the others
            // up is as much the organization's as its door (D6-7).
            let field = |body: Option<&serde_json::Value>, name: &str| {
                body.and_then(|body| body.get(name)).filter(|value| !value.is_null()).cloned()
            };
            if field(before.as_ref(), "lookup") != field(Some(&body), "lookup") {
                return Err(Refused::NotGranted("only a person changes where the organization's Claktories look each other up".to_owned()));
            }
            // So are the relays they all go through (D6-8).
            let relays = |body: Option<&serde_json::Value>| field(body, "relays").filter(|relays| relays.as_array().is_none_or(|relays| !relays.is_empty()));
            if relays(before.as_ref()) != relays(Some(&body)) {
                return Err(Refused::NotGranted("only a person changes the organization's relays".to_owned()));
            }
        }
        let last: i64 = db.query_row("SELECT COALESCE(MAX(version), 0) FROM feed_docs", [], |row| row.get(0)).map_err(failed)?;
        let version = u64::try_from(last).unwrap_or(0) + 1;
        let document =
            Document { v: 1, org: membership.org.b64(), topic: topic.to_owned(), scope: scope.clone(), version, iat: now(), body };
        db.execute(
            "INSERT INTO feed_docs (topic, scope, version, text) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (topic, scope) DO UPDATE SET version = excluded.version, text = excluded.text",
            rusqlite::params![topic, scope.to_string(), version as i64, document.seal(&key)],
        )
        .map_err(|error| Refused::Failed(format!("Couldn't keep the document: {error}.")))?;
        if topic == "people" {
            crate::org::requests::people_published(&db, &document.body, document.iat);
        }
        if let ("grants", Scope::Place(Place::Claktory(claktory))) = (topic, &document.scope) {
            let before = in_force.as_ref().and_then(|(_, text)| Document::open(text, &membership.org)).map(|document| document.body);
            up::owner_changed(&db, *claktory, before.as_ref(), &document.body);
        }
        version
    };
    apply(factory);
    if topic == "directory" {
        up::forget_removed(factory, &membership.org);
    }
    nudge(factory, &membership, &scope, version);
    Ok(version)
}

/// Why the people `after` let in more than `before` (the ones in force,
/// if any) did: a device listed under someone it wasn't listed under
/// before, or one no longer revoked; someone new, or someone pinned to
/// another Google account; or, unless `by_a_person`, someone removed let
/// back in.
fn widens_people(before: Option<&serde_json::Value>, after: &serde_json::Value, by_a_person: bool) -> Option<&'static str> {
    let people = |body: Option<&serde_json::Value>| -> People {
        body.and_then(|body| serde_json::from_value(body.clone()).ok()).unwrap_or_default()
    };
    let (before, after) = (people(before), people(Some(after)));
    let devices = |people: &People| -> HashSet<(String, String)> {
        people
            .people
            .iter()
            .flat_map(|person| person.devices.iter().map(|device| (person.email.to_ascii_lowercase(), device.key.clone())))
            .collect()
    };
    if !devices(&after).is_subset(&devices(&before)) {
        return Some("only a person's own sign-in or a decision on a waiting device lists a device");
    }
    let revoked = |people: &People| -> HashSet<String> { people.revoked_devices.iter().cloned().collect() };
    if !revoked(&before).is_subset(&revoked(&after)) {
        return Some("a device the organization took back stays taken back");
    }
    let accounts = |people: &People| -> HashSet<(String, String)> {
        people.people.iter().map(|person| (person.email.to_ascii_lowercase(), person.sub.clone())).collect()
    };
    if !accounts(&after).is_subset(&accounts(&before)) {
        return Some("only a person's own first sign-in lists them, with their Google account");
    }
    let removed = |people: &People| -> HashSet<String> { people.removed.iter().map(|removed| removed.email.to_ascii_lowercase()).collect() };
    if !by_a_person && !removed(&before).is_subset(&removed(&after)) {
        return Some("only a person lets someone removed back in");
    }
    None
}

/// Whether `key` is an Ed25519 public key of full order, as every
/// endpoint's is.
fn is_endpoint(key: &Key) -> bool {
    ed25519_dalek::VerifyingKey::from_bytes(&key.0).is_ok_and(|key| !key.is_weak())
}

/// Whether the directory `after` makes an endpoint active (listed, not
/// archived) that `before` (the one in force, if any) doesn't, marks
/// another place as the organization's own ("org"), or gives a place the
/// chat role ("chat") it didn't have.
fn widens_directory(before: Option<&serde_json::Value>, after: &serde_json::Value) -> bool {
    let places = |body: Option<&serde_json::Value>| -> Vec<Listed> {
        body.and_then(|body| serde_json::from_value::<Directory>(body.clone()).ok()).map(|directory| directory.places).unwrap_or_default()
    };
    let (before, after) = (places(before), places(Some(after)));
    let active = |places: &[Listed]| -> HashSet<String> { places.iter().filter(|place| !place.archived).map(|place| place.id.clone()).collect() };
    let own = |places: &[Listed]| -> HashSet<String> {
        places.iter().filter(|place| place.role == ListedRole::Org).map(|place| place.id.clone()).collect()
    };
    let chat = |places: &[Listed]| -> HashSet<String> {
        places.iter().filter(|place| place.role == ListedRole::Chat).map(|place| place.id.clone()).collect()
    };
    !active(&after).is_subset(&active(&before)) || own(&after) != own(&before) || !chat(&after).is_subset(&chat(&before))
}

/// Whether `who` is a person of the organization `org`.
pub(crate) fn is_a_person(who: &Principal, org: &Key) -> bool {
    matches!(who, Principal::Person { issuer: claktory_link::Issuer::Org(issuer), .. } if issuer == org)
}

/// Who gave the grants in force that let `who` do what needs `permission`
/// at `place`: each record's `by` ('' for one the organization published
/// itself), as many as there are.
pub(crate) fn grantors(factory: &Factory, who: &Principal, permission: Permission, place: &Place) -> Vec<String> {
    documents(factory)
        .into_iter()
        .filter(|document| document.topic == "grants")
        .flat_map(|document| records(Some(&document.body)))
        .filter(|record| {
            record.grant().is_some_and(|grant| {
                crate::grants::GrantSet::new(vec![grant]).may(who, permission, place) == crate::grants::Decision::Allowed
            })
        })
        .map(|record| record.by)
        .collect()
}

fn records(body: Option<&serde_json::Value>) -> Vec<GrantRecord> {
    body.and_then(|body| serde_json::from_value::<Grants>(body.clone()).ok()).map(|grants| grants.grants).unwrap_or_default()
}

/// The same grant, whoever gave it and when.
fn same_grant(one: &GrantRecord, other: &GrantRecord) -> bool {
    (&one.who, &one.bundle, &one.permission, &one.place) == (&other.who, &other.bundle, &other.permission, &other.place)
}

/// Whether the grants `after` hold a record for anyone but a person of
/// `org` (its `who` parsed, never read by its prefix) that `before` (the
/// grants in force) doesn't hold.
fn widens_beyond_people(before: Option<&serde_json::Value>, after: &serde_json::Value, org: &Key) -> bool {
    let before = records(before);
    records(Some(after)).iter().any(|record| {
        let person = record.who.parse::<Principal>().is_ok_and(|who| is_a_person(&who, org));
        !person && !before.iter().any(|held| same_grant(held, record))
    })
}

/// The grants `after`, each one `before` holds with its giver and time
/// there, and each new one given by `driver` now: never what the body
/// says of either.
fn given_by(before: Option<&serde_json::Value>, after: serde_json::Value, driver: &Principal) -> serde_json::Value {
    let before = records(before);
    let Ok(mut grants) = serde_json::from_value::<Grants>(after.clone()) else { return after };
    for record in &mut grants.grants {
        match before.iter().find(|held| same_grant(held, record)) {
            Some(held) => (record.by, record.at) = (held.by.clone(), held.at),
            None => (record.by, record.at) = (driver.to_string(), now()),
        }
    }
    serde_json::to_value(grants).unwrap_or(after)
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

/// On a Claktory just pinned to its organization: its methods served and
/// its documents in force at once, and the feed's monitor woken, which
/// keeps it so and makes a member's first pull.
pub(crate) fn start_following(factory: &Arc<Factory>) {
    serve(factory);
    apply(factory);
    factory.feed.nudged.notify_one();
}

/// Puts the documents held in force, on a Claktory in an organization.
pub(crate) fn apply(factory: &Arc<Factory>) {
    let (Some(membership), Some(here)) = (membership(factory), link::here(factory)) else { return };
    let documents = held(factory, &membership.org);
    link::set_trust(factory, trust(&membership, here, &documents));
    crate::org::door::changed(factory);
    crate::apps::org::documents_changed(factory, &documents);
    let in_force = Arc::new(settings::InForce::read(&documents, here, membership.role));
    // Sign-ins these grants make leave are out of use before they hold.
    let before =
        crate::sign_in_origins::hold(factory, &in_force, || crate::locking::lock(&factory.feed.in_force).replace(in_force.clone()));
    if before.as_deref() != Some(&*in_force) {
        settings::changed(factory, before.as_deref(), &in_force);
    }
    crate::sign_in_origins::applied(factory, &in_force);
    crate::seats::member::sync_soon(factory);
    factory.feed.applied.notify_one();
}

/// At start, before any agent runs: the sign-ins the documents held make
/// leave are held out of use (`sign_in_origins::hold`), as `apply` will.
pub(crate) fn hold_at_start(factory: &Arc<Factory>) {
    let (Some(membership), Some(here)) = (membership(factory), link::here(factory)) else { return };
    let in_force = settings::InForce::read(&held(factory, &membership.org), here, membership.role);
    crate::sign_in_origins::hold(factory, &in_force, || ());
}

impl State {
    /// What's told whenever the documents in force are put in force again.
    pub(crate) fn changed(&self) -> Arc<tokio::sync::Notify> {
        self.applied.clone()
    }

    /// Workspace.org: this Claktory in its organization, before it's cut
    /// for a connection; None in no organization.
    pub(crate) fn org_here(&self) -> Option<factory_protocol::v1::OrgHere> {
        self.in_force().map(|in_force| in_force.here.clone())
    }

    /// `org_here`, with why this Claktory is out of its organization now
    /// (`traffic`), if it is.
    pub(crate) fn org_here_now(&self, factory: &Factory) -> Option<factory_protocol::v1::OrgHere> {
        self.org_here().map(|mut here| {
            here.out = traffic(factory).err().map(|out| out.said(factory)).unwrap_or_default();
            here
        })
    }

    pub(crate) fn set_held_back(&self, held_back: BTreeMap<String, String>) {
        *crate::locking::lock(&self.held_back) = held_back;
    }

    /// What the organization's documents put in force here; None in no
    /// organization, or before they're first applied.
    pub(crate) fn in_force(&self) -> Option<Arc<settings::InForce>> {
        crate::locking::lock(&self.in_force).clone()
    }
}

/// Whether the organization's directory lists this Claktory, not
/// archived.
pub(crate) fn lists_here(factory: &Factory) -> bool {
    let (Some(membership), Some(here)) = (membership(factory), link::here(factory)) else { return false };
    let here = here.hex();
    held(factory, &membership.org)
        .into_iter()
        .filter(|document| document.topic == "directory" && document.scope == Scope::Everyone)
        .filter_map(|document| serde_json::from_value::<Directory>(document.body).ok())
        .any(|directory| directory.places.iter().any(|place| place.id == here && !place.archived))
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

/// On the org Claktory: what the Claktory at `place` said it holds as it
/// pulled, kept for `behind`; nothing newer than `latest`, the newest
/// published for it, however much it says.
fn seen(factory: &Factory, place: &Place, have: &BTreeMap<String, u64>, latest: u64) {
    let Place::Claktory(claktory) = place else { return };
    let holds: BTreeMap<&String, u64> = have.iter().map(|(key, version)| (key, (*version).min(latest))).collect();
    let kept = factory.store.db().execute(
        "INSERT INTO feed_seen (claktory, holds, at) VALUES (?1, ?2, ?3)
         ON CONFLICT (claktory) DO UPDATE SET holds = excluded.holds, at = excluded.at",
        rusqlite::params![claktory.hex(), serde_json::to_string(&holds).unwrap_or_default(), now()],
    );
    if let Err(error) = kept {
        tracing::warn!(%error, claktory = %claktory.hex(), "couldn't keep what a Claktory holds of the feed");
    }
}

/// One of the organization's Claktories that hasn't had a document yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Behind {
    /// Its endpoint (hex).
    pub claktory: String,
    /// The version of that topic and scope it says it holds; 0 when none,
    /// or when it never pulled.
    pub holds: u64,
    /// When it last pulled, in Unix seconds; 0 when it never did.
    pub seen_at: i64,
}

/// On the org Claktory: the organization's Claktories (as its directory
/// lists them, but itself) that the document `topic` for `scope` at
/// `version` is for (a removal in `people`, say) and that haven't pulled
/// it yet, as each says it holds, with what they hold of it and when they
/// last pulled. Empty anywhere else.
pub fn behind(factory: &Factory, topic: &str, scope: &Scope, version: u64) -> Vec<Behind> {
    standing(factory, topic, scope).into_iter().filter(|behind| behind.holds < version).collect()
}

/// On the org Claktory: every one of the organization's Claktories (as its
/// directory lists them, but itself and the archived ones) that `topic` for
/// `scope` is for, in the directory's order, with what each says it holds
/// of it and when it last pulled, whether it's behind or not. Empty
/// anywhere else.
pub fn standing(factory: &Factory, topic: &str, scope: &Scope) -> Vec<Behind> {
    let Some(membership) = membership(factory).filter(|membership| membership.role == Role::Org) else { return Vec::new() };
    let places: Vec<Key> = held(factory, &membership.org)
        .into_iter()
        .filter(|document| document.topic == "directory" && document.scope == Scope::Everyone)
        .filter_map(|document| serde_json::from_value::<Directory>(document.body).ok())
        .flat_map(|directory| directory.places)
        .filter(|place| !place.archived && place.role != ListedRole::Org)
        .filter_map(|place| Key::from_hex(&place.id))
        .filter(|place| *place != membership.publisher)
        .filter(|place| match scope {
            Scope::Everyone => true,
            Scope::Place(scope) => Place::Claktory(*place).covers(scope),
        })
        .collect();
    let key = format!("{topic}/{scope}");
    let read = |claktory: &str| -> (u64, i64) {
        let db = factory.store.db();
        let row = db
            .query_row("SELECT holds, at FROM feed_seen WHERE claktory = ?1", [claktory], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))
            .optional()
            .ok()
            .flatten();
        row.map_or((0, 0), |(holds, at)| {
            let holds: BTreeMap<String, u64> = serde_json::from_str(&holds).unwrap_or_default();
            (holds.get(&key).copied().unwrap_or(0), at)
        })
    };
    places
        .into_iter()
        .map(|place| {
            let claktory = place.hex();
            let (holds, seen_at) = read(&claktory);
            Behind { claktory, holds, seen_at }
        })
        .collect()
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

/// A member's first pull, with the deploy token from its bootstrap file.
#[derive(Deserialize)]
struct Deploy {
    #[serde(default)]
    have: BTreeMap<String, u64>,
    deploy_token: String,
}

#[derive(Serialize, Deserialize)]
struct Nudge {
    latest: u64,
}

/// Serves `feed.pull` (on the org Claktory, to a Claktory for itself) and
/// `feed.nudge` (on a member, from the organization).
fn serve(factory: &Arc<Factory>) {
    let pull: link::Method = Arc::new(|factory, _, place, body| {
        Box::pin(async move {
            let membership = membership(&factory).filter(|membership| membership.role == Role::Org);
            let Some(membership) = membership else { return Err(Refusal::refused("not_here", "This isn't the organization's Claktory.")) };
            let pull: Pull = serde_json::from_slice(&body).map_err(|_| Refusal::refused("bad_request", ""))?;
            let (docs, latest) = for_place(&factory, &membership.org, &place, &pull.have);
            seen(&factory, &place, &pull.have, latest);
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
    crate::rooms::serve(factory);
    match membership(factory).map(|membership| membership.role) {
        Some(Role::Org) => {
            let deploy: link::Method = Arc::new(|factory, caller, _, body| Box::pin(async move { deploy(&factory, &caller, &body) }));
            link::serve_method(factory, "feed.deploy", Served { need: link::Need::Unproven, method: deploy });
            crate::org::enroll::serve(factory);
            crate::vault::org_share::serve(factory);
            crate::org::chat::resume(factory);
            up::serve(factory);
            crate::seats::org::serve(factory);
            crate::org::deploy::resume(factory);
        }
        Some(Role::Member) => crate::vault::org_share::serve_member(factory),
        None => {}
    }
}

/// `feed.deploy`, on the org Claktory: a member deployed with a deploy
/// token pulls for the first time, with the key it made itself. The
/// token is taken (once, by the first key that shows it), the member
/// listed in the directory, and its documents answered as a pull's.
fn deploy(factory: &Arc<Factory>, caller: &link::Caller, body: &[u8]) -> Result<Vec<u8>, Refusal> {
    let membership = membership(factory).filter(|membership| membership.role == Role::Org);
    let Some(membership) = membership else { return Err(Refusal::refused("not_here", "This isn't the organization's Claktory.")) };
    let claktory = match &caller.principal {
        Principal::Device { key, .. } | Principal::Claktory { key, .. } => *key,
        _ => return Err(Refusal::refused("bad_request", "")),
    };
    let asked: Deploy = serde_json::from_slice(body).map_err(|_| Refusal::refused("bad_request", ""))?;
    let _one_at_a_time = crate::locking::lock(&factory.org.deploying);
    let shown = crate::org::bootstrap::shown_deploy_token(factory, &membership.org, &asked.deploy_token, &claktory)?;
    let later = |_| Refusal { status: Status::Later, code: "later".to_owned(), message: String::new() };
    let mut directory = held(factory, &membership.org)
        .into_iter()
        .find(|document| document.topic == "directory" && document.scope == Scope::Everyone)
        .and_then(|document| serde_json::from_value::<Directory>(document.body).ok())
        .unwrap_or_default();
    let listed = directory.places.iter().any(|place| place.id == claktory.hex());
    match shown {
        // Listed first, then taken, so a listing that fails leaves the
        // token to show again.
        crate::org::bootstrap::Shown::First { token, name, addresses, role, by } => {
            let chat = role == claktory_link::deploy::Deploys::Chat;
            if chat && directory.places.iter().any(|place| place.role == ListedRole::Chat && !place.archived && place.id != claktory.hex())
            {
                return Err(Refusal::refused("chat_taken", "The organization's groups already run on another Claktory."));
            }
            if !listed {
                let role = if chat { ListedRole::Chat } else { ListedRole::Member };
                directory.places.push(Listed { id: claktory.hex(), name, role, addresses, archived: false });
                let body = serde_json::to_value(&directory).map_err(|error| later(error.to_string()))?;
                publish(factory, "directory", Scope::Everyone, body).map_err(later)?;
            }
            if !crate::org::bootstrap::taken(factory, &token, &claktory) {
                return Err(Refusal::refused("bad_deploy_token", "This deploy token was already used."));
            }
            tracing::info!(claktory = %claktory.hex(), chat, "a member deployed with a deploy token joined the directory");
            if chat && let Some(by) = by {
                crate::org::chat::visitors_due(factory, &by);
            }
        }
        // Shown again after an admin took it out of the directory: it
        // stays out.
        crate::org::bootstrap::Shown::Again if !listed => {
            return Err(Refusal::refused("removed", "This Claktory was removed from the organization."));
        }
        crate::org::bootstrap::Shown::Again => {}
    }
    let (docs, latest) = for_place(factory, &membership.org, &Place::Claktory(claktory), &asked.have);
    Ok(serde_json::to_vec(&Pulled { docs, latest }).unwrap_or_default())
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
/// documents it kept. When it kept any, it asks once more, saying what it
/// holds now, so the org Claktory knows at once that it has them
/// (`behind`).
pub async fn pull(factory: &Arc<Factory>) -> Result<usize, String> {
    let kept = pull_once(factory).await?;
    if kept == 0 {
        return Ok(0);
    }
    match pull_once(factory).await {
        Ok(more) => Ok(kept + more),
        Err(error) => {
            tracing::info!(%error, "couldn't tell the organization's Claktory what this one holds now");
            Ok(kept)
        }
    }
}

async fn pull_once(factory: &Arc<Factory>) -> Result<usize, String> {
    let membership = membership(factory).filter(|membership| membership.role == Role::Member);
    let Some(membership) = membership else {
        return Err("This isn't one of an organization's members.".to_owned());
    };
    let here = link::here(factory).ok_or("This Claktory has no endpoint yet.")?;
    let documents = held(factory, &membership.org);
    let have: BTreeMap<String, u64> =
        documents.iter().map(|document| (format!("{}/{}", document.topic, document.scope), document.version)).collect();
    let deploy_token = crate::org::bootstrap::held_deploy_token(factory);
    let (method, body) = match &deploy_token {
        Some(token) => ("feed.deploy", serde_json::json!({ "have": have, "deploy_token": token })),
        None => ("feed.pull", serde_json::json!({ "have": have })),
    };
    let body = zeroize::Zeroizing::new(serde_json::to_vec(&body).unwrap_or_default());
    let answer = call_publisher(factory, &membership, here, &documents, method, &body).await?;
    if answer.header.status != Status::Ok {
        return Err(format!("The organization's Claktory refused: {} {}", answer.header.code, answer.header.message));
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
        .filter(|text| keep(factory, &membership, text).is_some())
        .count();
    if deploy_token.is_some() {
        crate::org::bootstrap::used(factory, crate::org::bootstrap::Used::DeployToken);
    }
    if kept > 0 {
        apply(factory);
    }
    Ok(kept)
}

/// Asks the org Claktory `method` with `body`, as this Claktory, reached
/// as `documents` say: its answer.
async fn call_publisher(
    factory: &Arc<Factory>,
    membership: &Membership,
    here: Key,
    documents: &[Document],
    method: &str,
    body: &[u8],
) -> Result<claktory_link::envelope::Response, String> {
    let trust = trust(membership, here, documents);
    let addresses = trust.addresses.get(&membership.publisher).cloned().unwrap_or_default();
    link::call(factory, membership.publisher, &trust.relays, &addresses, method, body)
        .await
        .map_err(|error| format!("The organization's Claktory didn't answer: {error}."))
}

/// On the org Claktory, asks the Claktory `to` `method` with `body`, as
/// the organization: its answer.
pub(crate) async fn call_as_organization(
    factory: &Arc<Factory>,
    to: Key,
    method: &str,
    body: &[u8],
) -> Result<claktory_link::envelope::Response, String> {
    let membership = membership(factory).filter(|membership| membership.role == Role::Org);
    let Some(membership) = membership else { return Err("This isn't the organization's Claktory.".to_owned()) };
    let here = link::here(factory).ok_or("This Claktory has no endpoint yet.")?;
    let key = factory.vault.organization_key().map_err(|_| "The organization's key waits until your secrets are unlocked.".to_owned())?;
    let trust = trust(&membership, here, &held(factory, &membership.org));
    let addresses = trust.addresses.get(&to).cloned().unwrap_or_default();
    let org = Principal::Organization(membership.org);
    link::call_as(factory, &key, &org, link::Destination { to, relays: &trust.relays, addresses: &addresses }, method, body)
        .await
        .map_err(|error| format!("It didn't answer: {error}."))
}

/// On a member, asks its org Claktory `method` with `body`, as this
/// Claktory: its answer.
pub(crate) async fn ask_publisher(factory: &Arc<Factory>, method: &str, body: &[u8]) -> Result<claktory_link::envelope::Response, String> {
    let membership = membership(factory).filter(|membership| membership.role == Role::Member);
    let Some(membership) = membership else {
        return Err("This isn't one of an organization's members.".to_owned());
    };
    let here = link::here(factory).ok_or("This Claktory has no endpoint yet.")?;
    let documents = held(factory, &membership.org);
    call_publisher(factory, &membership, here, &documents, method, body).await
}

/// Puts the feed in force at start and keeps a member's up to date: at
/// start, when nudged and every 10 minutes.
pub(crate) async fn monitor(factory: Weak<Factory>) {
    let mut serving = false;
    let mut back_off = FIRST_PULL_BACK_OFF;
    loop {
        let mut wait = EVERY;
        let Some(strong) = factory.upgrade() else { return };
        let nudged = strong.feed.nudged.clone();
        if let Some(membership) = membership(&strong) {
            if !serving {
                serve(&strong);
                apply(&strong);
                if membership.role == Role::Member {
                    tokio::spawn(crate::vault::org_share::keep(Arc::downgrade(&strong)));
                }
                serving = true;
            }
            if membership.role == Role::Org {
                up::sweep_daily(&strong, &membership.org);
            }
            if membership.role == Role::Member {
                match pull(&strong).await {
                    Ok(_) => {
                        if let Err(error) = up::send(&strong).await {
                            tracing::info!(%error, "couldn't send the organization's Claktory its reports");
                        }
                    }
                    Err(error) => {
                        tracing::info!(%error, "couldn't pull the organization's feed");
                        // A first pull, with the deploy token: nothing nudges a
                        // Claktory the organization doesn't list yet, so it asks
                        // again soon.
                        if crate::org::bootstrap::held_deploy_token(&strong).is_some() {
                            wait = back_off;
                            back_off = (back_off * 2).min(MOST_FIRST_PULL_BACK_OFF);
                        }
                    }
                }
            }
        }
        drop(strong);
        let _ = tokio::time::timeout(wait, nudged.notified()).await;
    }
}

/// Tests: makes this Claktory its organization's own (its key made in
/// its vault, the vault made first if need be), publishing from now on,
/// on a computer that contains agents' commands as a host does: the
/// organization's key.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn found_for_tests(factory: &Arc<Factory>) -> Result<Key, String> {
    if !factory.vault.exists() {
        factory.vault.create(None, false).map_err(|error| error.to_string())?;
    }
    let key = factory.vault.organization_key().map_err(|error| error.to_string())?;
    let here = link::here(factory).ok_or("no endpoint")?;
    let org = claktory_link::signed::public(&key);
    crate::sandbox::available_for_test(factory);
    pin(factory, &Membership { org, role: Role::Org, publisher: here, addresses: Vec::new(), relays: Vec::new() })?;
    serve(factory);
    apply(factory);
    Ok(org)
}

/// Tests: makes this Claktory a member of `org`, whose Claktory is
/// `publisher`, reached at `addresses`, on a computer that contains
/// agents' commands as a host does; it pulls at once.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn join_for_tests(factory: &Arc<Factory>, org: Key, publisher: Key, addresses: Vec<String>) -> Result<(), String> {
    join_test_member(factory, org, publisher, addresses, Vec::new())
}

/// Tests: joins through the run's relay so the member can pull its first
/// directory without an address hint.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn join_via_loopback_relay_for_tests(
    factory: &Arc<Factory>,
    org: Key,
    publisher: Key,
    relay: std::net::SocketAddrV4,
) -> Result<(), String> {
    if *relay.ip() != std::net::Ipv4Addr::LOCALHOST || relay.port() == 0 {
        return Err("The test relay must be on 127.0.0.1 with a bound port.".to_owned());
    }
    join_test_member(factory, org, publisher, Vec::new(), vec![format!("http://{relay}/")])
}

#[cfg(feature = "test-hooks")]
fn join_test_member(factory: &Arc<Factory>, org: Key, publisher: Key, addresses: Vec<String>, relays: Vec<String>) -> Result<(), String> {
    crate::sandbox::available_for_test(factory);
    pin(factory, &Membership { org, role: Role::Member, publisher, addresses, relays })?;
    serve(factory);
    apply(factory);
    factory.feed.nudged.notify_one();
    Ok(())
}

/// Tests: the documents in force here, by topic and scope, with their
/// bodies.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn bodies_for_tests(factory: &Factory) -> Vec<(String, String, serde_json::Value)> {
    documents(factory).into_iter().map(|document| (document.topic, document.scope.to_string(), document.body)).collect()
}

/// Tests: the documents in force here, by topic and scope, with their
/// versions.
#[cfg(feature = "test-hooks")]
/// As if the Claktory `claktory` had just pulled, saying it holds `have`
/// ("people/*" and its version).
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn seen_for_tests(factory: &Factory, claktory: Key, have: &[(&str, u64)]) {
    let have: BTreeMap<String, u64> = have.iter().map(|(key, version)| ((*key).to_owned(), *version)).collect();
    seen(factory, &Place::Claktory(claktory), &have, u64::MAX);
}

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

    /// The chat Claktory's grants: two admins, both `visitor` there and no
    /// owner, pass the one-owner rule (13).
    #[test]
    fn admins_visiting_the_chat_claktory_pass_the_one_owner_rule() {
        let org = key(7);
        let (publisher, chat) = (key(1), key(3));
        let visitor = |email: &str| {
            serde_json::json!({"who": Principal::org_person(email, org).unwrap().to_string(), "bundle": "visitor", "place": format!("claktory:{}", chat.hex())})
        };
        let both = grants(serde_json::json!([visitor("matt@urcompany.com"), visitor("ana@urcompany.com")]));
        assert_eq!(check("grants", &Scope::Place(Place::Claktory(chat)), &both, publisher), Ok(()));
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
        assert_eq!(check("exposures", &Scope::Everyone, &serde_json::json!({}), publisher), Err(Unread::UnknownTopic), "a topic not published yet");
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
            assert!(matches!(&refused, Err(Unread::Invalid(why)) if why.contains("isn't an https URL")), "{lookup}: {refused:?}");
        }
    }
}
