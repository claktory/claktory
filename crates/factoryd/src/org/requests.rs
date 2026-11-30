//! On the org Claktory: what waits for one of its admins, as Needs you
//! shows it (Workspace.org_requests), and their answers (DecideOrgRequest).
//!
//! The requests are read each time from what the organization already
//! keeps: the devices waiting (`org_waiting`, `enroll::waiting`), the door's
//! notices (`door::state`), and the people and grants in force. Only what
//! was dealt with is kept here (`org_requests_done`), for History and so a
//! dismissed notice or join stays dismissed, on every device and after a
//! restart.
//!
//! A device is let in or turned away by `apps::org::decide_device`, the one
//! path the org app's decide-device takes too, with its one check of the
//! decider's grants; a notice or a join is dismissed by whoever holds
//! org.people.write here.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::Duration;

use claktory_link::document::Scope;
use claktory_link::{Place, Principal};
use factory_protocol::v1::{self, OrgRequestAnswer as Answer, OrgRequestKind as Kind};
use rusqlite::params;
use sha2::Digest as _;

use crate::factory::Factory;
use crate::feed::{self, People, Role};
use crate::grants::{Access, Asker, OrgPiece, Permission};

pub(crate) const SCHEMA: &str = "
-- On the org Claktory: what waited for an admin (Workspace.org_requests)
-- and was dealt with, for Needs you's History. A dismissed notice or join
-- stays out of the list by its id.
CREATE TABLE org_requests_done (
    n INTEGER PRIMARY KEY,
    -- OrgRequest.id: device:<hex>, notice:<16 hex>, joined:<email>.
    id TEXT NOT NULL,
    -- The request as it was (OrgRequest, encoded).
    card BLOB NOT NULL,
    -- 'allowed', 'denied' or 'dismissed'.
    outcome TEXT NOT NULL,
    -- Who decided (a principal), and the agent's id when an agent did.
    by TEXT NOT NULL,
    agent TEXT NOT NULL DEFAULT '',
    -- The device it was answered on, by id and name; '' for an agent.
    device TEXT NOT NULL DEFAULT '',
    device_name TEXT NOT NULL DEFAULT '',
    -- When it began to wait (0 unknown) and when it was dealt with, in ms.
    asked INTEGER NOT NULL,
    decided INTEGER NOT NULL
);
CREATE INDEX org_requests_done_id ON org_requests_done (id);
CREATE INDEX org_requests_done_decided ON org_requests_done (decided);
-- When each person the people list holds with a device joined: the time
-- the people document that first listed them so was signed (for those
-- listed before this was kept, the one in force then).
CREATE TABLE org_joined (
    email TEXT PRIMARY KEY,
    -- Unix seconds.
    at INTEGER NOT NULL
);
";

/// What wakes the watcher that sends the Workspace again when the
/// requests change (`monitor`).
#[derive(Debug, Default)]
pub(crate) struct State {
    changed: Arc<tokio::sync::Notify>,
}

/// Something the requests are read from may have changed: the devices
/// waiting, the door's notices, the documents in force. Safe to call
/// holding the database.
pub(crate) fn changed(factory: &Factory) {
    factory.org.requests.changed.notify_one();
}

/// Sends the Workspace again whenever the requests read differently, a
/// moment after what changed them, so a burst of changes sends it once.
pub(crate) async fn monitor(factory: Weak<Factory>) {
    let changed = match factory.upgrade() {
        Some(strong) => strong.org.requests.changed.clone(),
        None => return,
    };
    if let Some(strong) = factory.upgrade() {
        seed(&strong);
    }
    let mut shown: Option<Vec<v1::OrgRequest>> = None;
    loop {
        changed.notified().await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let Some(strong) = factory.upgrade() else { return };
        let now = view(&strong);
        if shown.as_ref() != Some(&now) {
            if shown.is_some() || !now.is_empty() {
                strong.broadcast_workspace(&strong.lock());
            }
            shown = Some(now);
        }
    }
}

/// How a request was dealt with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Allowed,
    Denied,
    Dismissed,
}

impl Outcome {
    fn word(self) -> &'static str {
        match self {
            Outcome::Allowed => "allowed",
            Outcome::Denied => "denied",
            Outcome::Dismissed => "dismissed",
        }
    }

    fn of(word: &str) -> v1::NeedsYouOutcome {
        match word {
            "allowed" => v1::NeedsYouOutcome::Approved,
            "denied" => v1::NeedsYouOutcome::Denied,
            _ => v1::NeedsYouOutcome::Dismissed,
        }
    }
}

/// The permission acting on a request of `kind` needs here.
pub(crate) fn needs(kind: Kind) -> Permission {
    match kind {
        Kind::Device | Kind::OtherAccount => Permission::Org(OrgPiece::Devices, Access::Write),
        Kind::DoorNotice | Kind::Joined | Kind::Unspecified => Permission::Org(OrgPiece::People, Access::Write),
    }
}

/// The permission answering the request `id` names needs, by its id alone,
/// for the gate every request goes through (`grants::messages`).
pub(crate) fn needs_for(id: &str) -> Permission {
    needs(if id.starts_with(DEVICE) { Kind::Device } else { Kind::DoorNotice })
}

const DEVICE: &str = "device:";
const NOTICE: &str = "notice:";
const JOINED: &str = "joined:";

/// A door notice's id: the first 16 hex of its text's SHA-256.
fn notice_id(notice: &str) -> String {
    let digest = sha2::Sha256::digest(notice.as_bytes());
    format!("{NOTICE}{}", &crate::encoding::hex(&digest)[..16])
}

/// Everything waiting for an admin here, oldest first, before it's cut for
/// a connection by what its person may act on (`grants::workspace`).
/// Empty on any Claktory but the organization's own.
pub(crate) fn view(factory: &Factory) -> Vec<v1::OrgRequest> {
    let Some(membership) = feed::membership(factory) else { return Vec::new() };
    if membership.role != Role::Org {
        return Vec::new();
    }
    let documents = feed::documents(factory);
    let everyone = |topic: &str| documents.iter().find(|document| document.topic == topic && document.scope == Scope::Everyone);
    let people: People = everyone("people").and_then(|document| serde_json::from_value(document.body.clone()).ok()).unwrap_or_default();
    let per_person = documents
        .iter()
        .find(|document| document.topic == "admission" && document.scope == Scope::Place(Place::Claktory(membership.publisher)))
        .and_then(|document| serde_json::from_value::<crate::org::enroll::Admission>(document.body.clone()).ok())
        .map_or(0, |admission| u32::try_from(admission.devices.per_person).unwrap_or(u32::MAX));
    let person = |email: &str| people.people.iter().find(|person| person.email.eq_ignore_ascii_case(email));
    // Waiting only while the organization neither lists nor revoked it, as
    // the door's waiting list has it.
    let settled: HashSet<&str> = people
        .people
        .iter()
        .flat_map(|person| person.devices.iter().map(|device| device.key.as_str()))
        .chain(people.revoked_devices.iter().map(String::as_str))
        .collect();
    let mut requests: Vec<v1::OrgRequest> = crate::org::enroll::waiting(factory)
        .into_iter()
        .filter(|waiting| !settled.contains(waiting.device.as_str()))
        .map(|waiting| {
            let kind = if waiting.another_account { Kind::OtherAccount } else { Kind::Device };
            let theirs = person(&waiting.email);
            let device_number = match kind {
                Kind::Device => {
                    let others = theirs.map_or(0, |person| person.devices.iter().filter(|listed| listed.key != waiting.device).count());
                    u32::try_from(others + 1).unwrap_or(u32::MAX)
                }
                _ => 0,
            };
            v1::OrgRequest {
                id: format!("{DEVICE}{}", waiting.device),
                kind: kind.into(),
                email: waiting.email.clone(),
                person_name: theirs.map(|person| person.name.trim().to_owned()).unwrap_or_default(),
                device_name: waiting.name,
                platform: waiting.platform,
                device_number,
                per_person: if kind == Kind::Device { per_person } else { 0 },
                notice: String::new(),
                since_ms: waiting.at.saturating_mul(1000),
            }
        })
        .collect();
    let dismissed = dismissed(factory);
    if let crate::org::door::DoorState::Open { notices, at, .. } = crate::org::door::state(factory) {
        let mut seen = HashSet::new();
        for notice in notices {
            let id = notice_id(&notice);
            if dismissed.contains(&id) || !seen.insert(id.clone()) {
                continue;
            }
            requests.push(v1::OrgRequest {
                id,
                kind: Kind::DoorNotice.into(),
                notice,
                since_ms: at.unwrap_or(0).saturating_mul(1000),
                ..Default::default()
            });
        }
    }
    let owners = owners(&documents, &membership.org);
    let mut joined: Vec<v1::OrgRequest> = people
        .people
        .iter()
        .filter(|person| !person.devices.is_empty() && !people.removed(&person.email))
        .map(|person| (person, person.email.to_ascii_lowercase()))
        .filter(|(_, email)| !owners.contains(email))
        .map(|(person, email)| v1::OrgRequest {
            id: format!("{JOINED}{email}"),
            kind: Kind::Joined.into(),
            email: person.email.clone(),
            person_name: person.name.trim().to_owned(),
            ..Default::default()
        })
        .filter(|request| !dismissed.contains(&request.id))
        .collect();
    let when = joined_at(factory);
    for request in &mut joined {
        request.since_ms = when.get(&request.email.to_ascii_lowercase()).copied().unwrap_or(0).saturating_mul(1000);
    }
    requests.append(&mut joined);
    // Oldest first.
    requests.sort_by_key(|request| request.since_ms);
    requests
}

/// When each person listed joined, by email in lower case, in Unix
/// seconds (`org_joined`).
fn joined_at(factory: &Factory) -> HashMap<String, i64> {
    let db = factory.store.db();
    let read = || -> rusqlite::Result<HashMap<String, i64>> {
        let mut statement = db.prepare("SELECT email, at FROM org_joined")?;
        let rows = statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?;
        rows.collect()
    };
    read().unwrap_or_default()
}

/// On the org Claktory, as a `people` document signed at `signed_at`
/// (Unix seconds) comes into force: each person it lists with a device
/// joined then, unless they had already, and anyone it no longer lists so
/// (removed, say) is forgotten, so joining again counts from then.
pub(crate) fn people_published(db: &rusqlite::Connection, body: &serde_json::Value, signed_at: i64) {
    let Ok(people) = serde_json::from_value::<People>(body.clone()) else { return };
    let listed: Vec<String> = people
        .people
        .iter()
        .filter(|person| !person.devices.is_empty() && !people.removed(&person.email))
        .map(|person| person.email.to_ascii_lowercase())
        .collect();
    let kept = || -> rusqlite::Result<()> {
        for email in &listed {
            db.execute("INSERT OR IGNORE INTO org_joined (email, at) VALUES (?1, ?2)", rusqlite::params![email, signed_at])?;
        }
        let known: Vec<String> = {
            let mut statement = db.prepare("SELECT email FROM org_joined")?;
            let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for email in known.iter().filter(|email| !listed.contains(email)) {
            db.execute("DELETE FROM org_joined WHERE email = ?1", [email])?;
        }
        Ok(())
    };
    if let Err(error) = kept() {
        tracing::warn!(%error, "couldn't keep when people joined the organization");
    }
}

/// Once at start, on the org Claktory: the people already listed before
/// joins were kept joined by the time the people document in force was
/// signed.
fn seed(factory: &Factory) {
    if feed::membership(factory).is_none_or(|membership| membership.role != Role::Org) {
        return;
    }
    let found = feed::documents(factory).into_iter().find(|document| document.topic == "people" && document.scope == Scope::Everyone);
    if let Some(people) = found {
        people_published(&factory.store.db(), &people.body, people.iat);
    }
}

/// The people, by email in lower case, that some grants document in force
/// makes the owner of one of the organization's Claktories.
fn owners(documents: &[claktory_link::document::Document], org: &claktory_link::Key) -> BTreeSet<String> {
    documents
        .iter()
        .filter(|document| document.topic == "grants")
        .filter_map(|document| serde_json::from_value::<feed::Grants>(document.body.clone()).ok())
        .flat_map(|grants| grants.grants)
        .filter_map(|record| record.grant())
        .filter(|grant| {
            grant.what == crate::grants::What::Bundle(crate::grants::Bundle::Owner) && matches!(grant.place, Place::Claktory(_))
        })
        .filter_map(|grant| match grant.who {
            Principal::Person { subject, issuer: claktory_link::Issuer::Org(issuer) } if issuer == *org => {
                Some(subject.to_ascii_lowercase())
            }
            _ => None,
        })
        .collect()
}

/// The notices and joins dismissed, by id.
fn dismissed(factory: &Factory) -> HashSet<String> {
    let db = factory.store.db();
    crate::store::query(&db, "SELECT DISTINCT id FROM org_requests_done WHERE outcome = 'dismissed'", [], |row| row.get(0))
        .inspect_err(|error| tracing::error!(%error, "couldn't read the requests dismissed"))
        .unwrap_or_default()
        .into_iter()
        .collect()
}

/// The request about the waiting device `device` (hex), as it reads now.
pub(crate) fn of_device(factory: &Factory, device: &str) -> Option<v1::OrgRequest> {
    let id = format!("{DEVICE}{device}");
    view(factory).into_iter().find(|request| request.id == id)
}

/// Who dealt with a request, and where.
pub(crate) struct Decider<'a> {
    pub(crate) who: &'a Principal,
    /// The device it was answered on, by id and name.
    pub(crate) on: Option<(String, String)>,
}

/// Keeps `request` as dealt with, for History.
pub(crate) fn keep(factory: &Factory, request: &v1::OrgRequest, outcome: Outcome, decider: &Decider<'_>) {
    let agent = match decider.who {
        Principal::Agent { id, .. } => id.clone(),
        _ => String::new(),
    };
    let (device, device_name) = decider.on.clone().unwrap_or_default();
    let kept = factory.store.db().execute(
        "INSERT INTO org_requests_done (id, card, outcome, by, agent, device, device_name, asked, decided)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            request.id,
            prost::Message::encode_to_vec(request),
            outcome.word(),
            decider.who.to_string(),
            agent,
            device,
            device_name,
            request.since_ms,
            crate::transcript::now_ms()
        ],
    );
    if let Err(error) = kept {
        tracing::error!(%error, id = %request.id, "couldn't keep a request as dealt with");
    }
    changed(factory);
}

/// DecideOrgRequest: the person connected (`asker`, on the device `on`)
/// answers the request it names, as it reads now. Errors are the code and
/// the words to answer with.
pub(crate) async fn decide(
    factory: &Arc<Factory>,
    asker: Option<&Asker>,
    on: (String, String),
    request: &v1::DecideOrgRequest,
) -> Result<(), (v1::ErrorCode, String)> {
    let who = asker.and_then(|asker| crate::grants::principal_of(factory, asker)).ok_or_else(|| {
        let (code, text) = crate::grants::not_granted();
        (code, text.to_owned())
    })?;
    let invalid = |text: &str| (v1::ErrorCode::InvalidRequest, text.to_owned());
    let Some(waiting) = view(factory).into_iter().find(|waiting| waiting.id == request.id) else {
        return Err(invalid("That's no longer waiting."));
    };
    let decider = Decider { who: &who, on: Some(on) };
    match (waiting.kind(), request.answer()) {
        (Kind::Device, Answer::Allow) | (Kind::Device | Kind::OtherAccount, Answer::Deny) => {
            let device = waiting.id.trim_start_matches(DEVICE);
            let approve = request.answer() == Answer::Allow;
            crate::apps::org::decide_device(factory, &who, device, approve, &decider).await.map_err(|refusal| refusal.answer())
        }
        (Kind::DoorNotice | Kind::Joined, Answer::Dismiss) => {
            let permission = needs(waiting.kind());
            let here = crate::link::here(factory).ok_or_else(|| invalid("This Claktory has no key yet."))?;
            if !crate::grants::holds(factory, &who, permission, &Place::Claktory(here)) {
                let (code, text) = crate::grants::not_granted();
                return Err((code, text.to_owned()));
            }
            keep(factory, &waiting, Outcome::Dismissed, &decider);
            Ok(())
        }
        _ => Err(invalid("That answer doesn't fit this request.")),
    }
}

/// A request dealt with between `since` and `before` (ms), for History.
pub(crate) struct Done {
    pub(crate) n: i64,
    pub(crate) request: v1::OrgRequest,
    pub(crate) outcome: v1::NeedsYouOutcome,
    pub(crate) agent: String,
    pub(crate) device: String,
    pub(crate) device_name: String,
    pub(crate) asked: i64,
    pub(crate) decided: i64,
}

/// The requests dealt with from `since` to before `before`, newest first,
/// at most `limit`.
pub(crate) fn between(db: &rusqlite::Connection, since: i64, before: i64, limit: i64) -> rusqlite::Result<Vec<Done>> {
    crate::store::query(
        db,
        "SELECT n, card, outcome, agent, device, device_name, asked, decided FROM org_requests_done
         WHERE decided >= ?1 AND decided < ?2 ORDER BY decided DESC, n DESC LIMIT ?3",
        params![since, before, limit],
        |row| {
            let card: Vec<u8> = row.get(1)?;
            Ok(Done {
                n: row.get(0)?,
                request: <v1::OrgRequest as prost::Message>::decode(card.as_slice()).unwrap_or_default(),
                outcome: Outcome::of(&row.get::<_, String>(2)?),
                agent: row.get(3)?,
                device: row.get(4)?,
                device_name: row.get(5)?,
                asked: row.get(6)?,
                decided: row.get(7)?,
            })
        },
    )
}

/// History's sentence for a request dealt with.
pub(crate) fn title(done: &Done) -> String {
    let request = &done.request;
    let whom = if request.person_name.is_empty() { request.email.clone() } else { request.person_name.clone() };
    let device = if request.device_name.is_empty() { "a device".to_owned() } else { request.device_name.clone() };
    match (request.kind(), done.outcome) {
        (Kind::Device | Kind::OtherAccount, v1::NeedsYouOutcome::Approved) => format!("Let in {whom}'s {device}"),
        (Kind::OtherAccount, _) => format!("Turned away {device}, signed in with another Google account as {}", request.email),
        (Kind::Device, _) => format!("Turned away {whom}'s {device}"),
        (Kind::DoorNotice, _) => "Dismissed a notice from the organization's door".to_owned(),
        (Kind::Joined, _) => format!("Dismissed that {whom} joined"),
        (Kind::Unspecified, _) => "Dealt with a request".to_owned(),
    }
}

/// Tests: keeps `device` waiting for an admin, as enrolling with Google's
/// proof of `email` (Google account `sub`) does.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn wait_for_tests(factory: &Factory, device: claktory_link::Key, email: &str, sub: &str, name: &str, platform: &str) -> bool {
    feed::wait_for_approval(factory, &device, email, sub, name, platform)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_join_is_when_people_first_listed_them_with_a_device_and_leaving_forgets_it() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA).unwrap();
        let at = |email: &str| db.query_row("SELECT at FROM org_joined WHERE email = ?1", [email], |row| row.get::<_, i64>(0)).ok();
        let ana = serde_json::json!({"email": "Ana@acme.com", "sub": "1", "devices": [{"key": "aa"}]});
        let bo = serde_json::json!({"email": "bo@acme.com", "sub": "2", "devices": []});
        people_published(&db, &serde_json::json!({"people": [ana.clone(), bo.clone()]}), 100);
        assert_eq!((at("ana@acme.com"), at("bo@acme.com")), (Some(100), None), "only with a device");
        let bo = serde_json::json!({"email": "bo@acme.com", "sub": "2", "devices": [{"key": "bb"}]});
        people_published(&db, &serde_json::json!({"people": [ana.clone(), bo.clone()]}), 200);
        assert_eq!((at("ana@acme.com"), at("bo@acme.com")), (Some(100), Some(200)), "a later document keeps the first time");
        people_published(&db, &serde_json::json!({"people": [bo], "removed": [{"email": "ana@acme.com", "at": 1}]}), 300);
        assert_eq!(at("ana@acme.com"), None, "removed, forgotten");
        people_published(&db, &serde_json::json!({"people": [ana]}), 400);
        assert_eq!((at("ana@acme.com"), at("bo@acme.com")), (Some(400), None), "back again counts from then");
    }

    #[test]
    fn a_notices_id_is_its_texts_and_a_requests_permission_its_kinds() {
        let id = notice_id("bo@acme.com was turned away: no seat");
        assert_eq!(id, notice_id("bo@acme.com was turned away: no seat"));
        assert_ne!(id, notice_id("bo@acme.com was turned away: no seat."));
        assert_eq!(id.len(), NOTICE.len() + 16);
        assert_eq!(needs_for("device:ab12"), Permission::Org(OrgPiece::Devices, Access::Write));
        assert_eq!(needs_for(&id), Permission::Org(OrgPiece::People, Access::Write));
        assert_eq!(needs_for("joined:ana@acme.com"), Permission::Org(OrgPiece::People, Access::Write));
        assert_eq!(needs(Kind::OtherAccount), Permission::Org(OrgPiece::Devices, Access::Write));
    }
}
