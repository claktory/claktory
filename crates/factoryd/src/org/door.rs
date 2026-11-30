//! The door, from the org Claktory's side: it tells the door who may come
//! in, by pushing the organization's lists to it (`POST <door>v1/lists`),
//! each push a whole snapshot signed by the organization's key. Its
//! endpoints (the organization's Claktories, its people's devices not
//! revoked, and this one), the org Claktory to enroll with, and who
//! `admission` admits. The first push carries the door grant's `claim`,
//! which pins the organization's key at the door; the door takes it once,
//! and it's forgotten. A push follows every change to what's in force and
//! goes again every 10 minutes; one the door finds stale goes again past
//! the door's version.
//!
//! Only the org Claktory pushes, and only once its bootstrap gave it a
//! door grant (`set_grant`). The door's `notices` are kept as text for the
//! organization's admins, never read.
//!
//! Each push carries every admitted device's places, signed and sealed to
//! it, for the door to serve at `v1/reach`: made as `org.status` makes
//! them, and never older than the last pass issued to the device, so a
//! pass issued sends them again. Places that change are signed later than
//! before, so a device tells new ones from old. Pushes are at least
//! `FLOOR` apart, so devices asking how they stand can't make the org
//! Claktory push without end, and none goes while the organization's key
//! is locked away, so the door keeps what it has.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Weak};
use std::time::Duration;

use claktory_link::Key;
use claktory_link::Place;
use claktory_link::document::Scope;
use claktory_link::door::{self, Lists};
use rusqlite::OptionalExtension;
use serde::Deserialize;

use crate::factory::Factory;
use crate::feed::{self, Role};

pub(crate) const SCHEMA: &str = "
-- On the org Claktory: the door it pushes its lists to (one row at most),
-- the last version it pushed and the last the door took, the door's last
-- notices (a JSON array of strings) with when they came, and when the door
-- said its claim was used with another key (Unix seconds). The door
-- grant's claim is in the vault, never here.
CREATE TABLE org_door (
    one INTEGER PRIMARY KEY CHECK (one = 1),
    door TEXT NOT NULL,
    pushed INTEGER NOT NULL DEFAULT 0,
    accepted INTEGER,
    notices TEXT NOT NULL DEFAULT '[]',
    notices_at INTEGER,
    claimed INTEGER
);
";

/// How often the lists go again when nothing changed.
const EVERY: Duration = Duration::from_secs(600);
/// The longest a push waits after the door couldn't be reached.
const MOST_BACK_OFF: Duration = Duration::from_secs(600);
/// How long a push may take.
const PATIENCE: Duration = Duration::from_secs(20);
/// The least time from one push to the next.
const FLOOR: Duration = Duration::from_secs(3);

/// What wakes the pusher, and when each device's places are signed.
#[derive(Debug, Default)]
pub(crate) struct State {
    changed: Arc<tokio::sync::Notify>,
    /// Each device's places as last signed this run, by key.
    signed: std::sync::Mutex<BTreeMap<Key, Signed>>,
}

/// A device's places as last signed: when, and what they named.
#[derive(Debug)]
struct Signed {
    at: i64,
    places: Vec<door::Place>,
}

/// When `device`'s places, naming `places`, are signed now: no earlier
/// than the pass issued to it at `pass`, if one was just issued, nor than
/// the last time they were signed; and later than that when they changed
/// since, so the same time never goes with other places. The first time
/// this run, now.
pub(crate) fn signed_at(factory: &Factory, device: &Key, places: &[door::Place], pass: Option<i64>) -> i64 {
    let now = crate::transcript::now_ms() / 1000;
    let mut signed = factory.org.door.signed.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let last = signed.entry(*device).or_insert_with(|| Signed { at: now, places: places.to_vec() });
    if last.places != places {
        last.at = now.max(last.at + 1);
        last.places = places.to_vec();
    }
    if let Some(pass) = pass {
        last.at = last.at.max(pass);
    }
    last.at
}

/// A door grant (interface 06 §A), as a bootstrap file gives it.
#[derive(Clone, Deserialize)]
pub struct Grant {
    pub v: u32,
    /// Where the lists go: `<door>v1/lists`.
    pub door: String,
    /// Pins the organization's key at the door on the first push.
    pub claim: String,
    /// The rest of the grant (`link`, `relays`, `lookup`) goes out in the
    /// `directory`, not here.
    #[serde(flatten)]
    pub rest: serde_json::Map<String, serde_json::Value>,
}

impl std::fmt::Debug for Grant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Grant").field("door", &self.door).finish_non_exhaustive()
    }
}

/// Whether the door lets the organization in yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DoorState {
    /// No door grant: the door isn't set up.
    None,
    /// A grant, but the door hasn't taken its claim yet: not set up.
    Claiming,
    /// The door took the claim: set up. The door's last notices, as text
    /// from the door (never instructions), and when they came (Unix
    /// seconds).
    Open { accepted: u64, notices: Vec<String>, at: Option<i64> },
    /// The door's claim was used with another key (a copied bootstrap
    /// file, say): the door belongs to that key, and takes nothing from
    /// this Claktory until a new door grant. Since when (Unix seconds).
    Claimed { at: i64 },
    /// The door's claim expired unused: nothing goes until a new door
    /// grant. Since when (Unix seconds).
    Expired { at: i64 },
}

/// Whether the door is set up, for Settings and the organization's app.
pub(crate) fn state(factory: &Factory) -> DoorState {
    let Some(row) = read(factory) else { return DoorState::None };
    match (row.claimed, row.accepted) {
        (Some(at), _) => DoorState::Claimed { at },
        (None, _) if let Some(at) = row.expired => DoorState::Expired { at },
        (None, Some(accepted)) => DoorState::Open { accepted, notices: row.notices, at: row.notices_at },
        (None, None) => DoorState::Claiming,
    }
}

/// The door's state as one word, for whoever set the org Claktory up to
/// read from the outside (`door-state` in its home): `none` (not set up
/// yet, or claiming), `claimed_ok`, `claimed_by_other` or `expired`.
fn word(state: &DoorState) -> &'static str {
    match state {
        DoorState::None | DoorState::Claiming => "none",
        DoorState::Open { .. } => "claimed_ok",
        DoorState::Claimed { .. } => "claimed_by_other",
        DoorState::Expired { .. } => "expired",
    }
}

/// Writes the door's state into `door-state` in the home, and this
/// Claktory's endpoint into `remote/endpoint` beside its key, each whole
/// and only this user's, when it isn't what it says already: what whoever
/// set the org Claktory up reads from the outside, the endpoint from where
/// agents' commands can't write.
fn say_state(factory: &Factory) {
    if let Ok(key) = crate::remote::secret_key(&factory.home) {
        say(&factory.home.root().join("remote").join("endpoint"), &key.public().to_string(), "its endpoint");
    }
    say(&factory.home.root().join("door-state"), word(&state(factory)), "the door's state");
}

/// Writes `word` into `path`, whole, unless it says it already.
fn say(path: &std::path::Path, word: &str, what: &str) {
    if std::fs::read_to_string(path).is_ok_and(|said| said == word) {
        return;
    }
    let fresh = path.with_file_name(format!(".{}.{}", path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default(), std::process::id()));
    let _ = std::fs::remove_file(&fresh);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options.open(&fresh).and_then(|mut file| {
        std::io::Write::write_all(&mut file, word.as_bytes())?;
        file.sync_all()
    });
    if let Err(error) = written.and_then(|()| std::fs::rename(&fresh, path)) {
        let _ = std::fs::remove_file(&fresh);
        tracing::warn!(%error, "could not write {what}");
    }
}

/// Puts the bootstrap's door grant in place, on the org Claktory alone: the
/// door to push to, and its claim, sealed in the vault. The first push
/// follows at once.
pub(crate) fn set_grant(factory: &Arc<Factory>, grant: &Grant) -> Result<(), String> {
    if !matches!(feed::membership(factory), Some(membership) if membership.role == Role::Org) {
        return Err("Only the organization's own Claktory has a door.".to_owned());
    }
    if grant.v != 1 {
        return Err("This door grant is from a newer Claktory.".to_owned());
    }
    let door: url::Url = grant.door.parse().map_err(|_| "The door grant's door isn't a URL.".to_owned())?;
    if !claktory_lookup::allowed(&door) || !door.path().ends_with('/') {
        return Err("The door grant's door must be an https URL ending in /.".to_owned());
    }
    if !door.username().is_empty() || door.password().is_some() || door.query().is_some() || door.fragment().is_some() {
        return Err("The door grant's door can't hold a name, a password, a query or a fragment.".to_owned());
    }
    if grant.claim.trim().is_empty() {
        return Err("The door grant has no claim.".to_owned());
    }
    factory.vault.keep_door_claim(&grant.claim).map_err(|_| "The door grant waits until your secrets are unlocked.".to_owned())?;
    factory
        .store
        .db()
        .execute(
            "INSERT INTO org_door (one, door) VALUES (1, ?1)
             ON CONFLICT (one) DO UPDATE SET door = excluded.door, accepted = NULL, claimed = NULL, expired = NULL",
            [door.as_str()],
        )
        .map_err(|error| error.to_string())?;
    tracing::info!(door = %door, "the organization's door is set");
    say_state(factory);
    changed(factory);
    Ok(())
}

/// Tests: `set_grant`, which only the bootstrap calls otherwise.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn set_grant_for_tests(factory: &Arc<Factory>, grant: serde_json::Value) -> Result<(), String> {
    set_grant(factory, &serde_json::from_value(grant).map_err(|error| error.to_string())?)
}

/// Tests: wakes the pusher, as a change to what's in force does.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn wake_for_tests(factory: &Factory) {
    changed(factory);
}

/// Tests: `state`.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn state_for_tests(factory: &Factory) -> DoorState {
    state(factory)
}

/// Tests: whether the vault still holds the door's claim.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn claim_held_for_tests(factory: &Factory) -> bool {
    factory.vault.door_claim().expect("the vault opens").is_some()
}

/// What's in force changed: the lists go again.
pub(crate) fn changed(factory: &Factory) {
    factory.org.door.changed.notify_one();
    super::requests::changed(factory);
}

struct Row {
    door: String,
    pushed: u64,
    accepted: Option<u64>,
    notices: Vec<String>,
    notices_at: Option<i64>,
    claimed: Option<i64>,
    expired: Option<i64>,
}

fn read(factory: &Factory) -> Option<Row> {
    let db = factory.store.db();
    db.query_row("SELECT door, pushed, accepted, notices, notices_at, claimed, expired FROM org_door", [], |row| {
        Ok(Row {
            door: row.get(0)?,
            pushed: row.get::<_, i64>(1)?.try_into().unwrap_or(0),
            accepted: row.get::<_, Option<i64>>(2)?.and_then(|accepted| accepted.try_into().ok()),
            notices: serde_json::from_str(&row.get::<_, String>(3)?).unwrap_or_default(),
            notices_at: row.get(4)?,
            claimed: row.get(5)?,
            expired: row.get(6)?,
        })
    })
    .optional()
    .ok()
    .flatten()
}

/// The lists now: None anywhere but the org Claktory.
fn lists(factory: &Factory) -> Option<Lists> {
    let membership = feed::membership(factory).filter(|membership| membership.role == Role::Org)?;
    let here = membership.publisher;
    let mut endpoints: BTreeSet<String> = crate::link::admitted_endpoints(factory).iter().map(Key::hex).collect();
    endpoints.insert(here.hex());
    // Its hosts reach it through the organization's relays: those its
    // bootstrap named while they may still join, and those it holds.
    endpoints.extend(named_hosts(factory));
    endpoints.extend(factory.computers.host_keys(factory));
    let documents = feed::documents(factory);
    let at_home = Scope::Place(Place::Claktory(here));
    let mut admission = documents
        .iter()
        .find(|document| document.topic == "admission" && document.scope == at_home)
        .and_then(|document| serde_json::from_value::<super::enroll::Admission>(document.body.clone()).ok())
        .map(|admission| door::Admission { emails: admission.emails, domains: admission.domains })
        .unwrap_or_default();
    // Everyone `org.enroll` admits gets a ticket: the admins its grants
    // name too, the first ones before they ever signed in.
    let admins = documents
        .iter()
        .filter(|document| document.topic == "grants" && document.scope == at_home)
        .filter_map(|document| serde_json::from_value::<feed::Grants>(document.body.clone()).ok())
        .flat_map(|grants| grants.grants)
        .filter_map(|record| record.grant())
        .filter(|grant| grant.what == crate::grants::What::Bundle(crate::grants::Bundle::Admin))
        .filter_map(|grant| match grant.who {
            claktory_link::Principal::Person { subject, issuer: claktory_link::Issuer::Org(org) } if org == membership.org => Some(subject),
            _ => None,
        });
    let emails: BTreeSet<String> = admission.emails.iter().map(|email| email.to_ascii_lowercase()).chain(admins).collect();
    admission.emails = emails.into_iter().collect();
    let places = signed_places(factory, &documents, membership.org)?;
    // Waiting until an admin decides, and only while the organization
    // neither lists nor revoked it.
    let revoked: BTreeSet<String> = documents
        .iter()
        .find(|document| document.topic == "people" && document.scope == Scope::Everyone)
        .and_then(|document| serde_json::from_value::<feed::People>(document.body.clone()).ok())
        .map(|people| people.revoked_devices.into_iter().collect())
        .unwrap_or_default();
    let waiting =
        feed::waiting_devices(factory).into_iter().filter(|device| !endpoints.contains(device) && !revoked.contains(device)).collect();
    // Outsiders (pipes to the outside) aren't listed yet: none.
    Some(Lists {
        endpoints,
        enroll: vec![here.hex()],
        admission,
        outsiders: Vec::new(),
        outsider_targets: BTreeMap::new(),
        places,
        waiting,
    })
}

/// The hosts the bootstrap named that may still join: one that joined is
/// listed while it's held, and not once it's removed.
fn named_hosts(factory: &Factory) -> Vec<String> {
    let db = factory.store.db();
    let Ok(mut statement) = db.prepare("SELECT key FROM org_hosts_named WHERE joined IS NULL AND until >= ?1") else { return Vec::new() };
    let Ok(keys) = statement.query_map([crate::transcript::now_ms() / 1000], |row| row.get::<_, String>(0)) else { return Vec::new() };
    keys.flatten().collect()
}

/// Every admitted device's signed places, by its endpoint: None while the
/// organization's key is locked away.
fn signed_places(factory: &Factory, documents: &[claktory_link::document::Document], org: Key) -> Option<BTreeMap<String, String>> {
    let key = factory.vault.organization_key().ok()?;
    let Some(people) = documents.iter().find(|document| document.topic == "people" && document.scope == Scope::Everyone) else {
        return Some(BTreeMap::new());
    };
    let Ok(listed) = serde_json::from_value::<feed::People>(people.body.clone()) else { return Some(BTreeMap::new()) };
    let mut places = BTreeMap::new();
    for person in &listed.people {
        for device in &person.devices {
            if listed.revoked_devices.contains(&device.key) {
                continue;
            }
            let Some(endpoint) = Key::from_hex(&device.key) else { continue };
            let mut made = super::enroll::places_for(documents, org, &endpoint, &person.email, people.version);
            made.iat = signed_at(factory, &endpoint, &made.places, None);
            places.insert(device.key.clone(), made.sign(&key));
        }
    }
    Some(places)
}

/// What a push came to.
enum Pushed {
    /// The door took it.
    Taken,
    /// The door holds a newer version: the next goes past it.
    Stale(u64),
    /// The door's claim was used with another key: nothing more goes.
    Claimed,
    /// The door's claim expired unused: nothing more goes.
    Expired,
    /// Refused, or not reached: try again later.
    Failed(String),
}

/// The door's answer, read up to `door::MOST_ANSWER`; None past it.
async fn answer_of(mut response: reqwest::Response) -> Option<Vec<u8>> {
    let mut read = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if read.len() + chunk.len() > door::MOST_ANSWER {
            return None;
        }
        read.extend_from_slice(&chunk);
    }
    Some(read)
}

/// Pushes `lists` to the door once.
async fn push(factory: &Arc<Factory>, client: &reqwest::Client, lists: &Lists) -> Pushed {
    let Some(row) = read(factory) else { return Pushed::Failed("no door".to_owned()) };
    let Ok(key) = factory.vault.organization_key() else { return Pushed::Failed("the vault is locked".to_owned()) };
    let claim = match factory.vault.door_claim() {
        Ok(claim) => claim,
        Err(_) => return Pushed::Failed("the vault is locked".to_owned()),
    };
    let Ok(url) = url::Url::parse(&row.door).and_then(|base| base.join(door::LISTS_PATH)) else {
        return Pushed::Failed("the door isn't a URL".to_owned());
    };
    let version = row.pushed.max(row.accepted.unwrap_or(0)).saturating_add(1);
    let org = claktory_link::signed::public(&key).b64();
    let held = claim.is_some();
    // Sealed afresh each push: the door keeps what it can't read.
    let sealed =
        lists.places.iter().filter_map(|(device, signed)| Some((device.clone(), door::seal(signed, &Key::from_hex(device)?)?))).collect();
    let lists = Lists { places: sealed, ..lists.clone() };
    let body = match serde_json::to_vec(&door::Push { v: 1, org, version, claim, lists }) {
        Ok(body) => zeroize::Zeroizing::new(body),
        Err(error) => return Pushed::Failed(error.to_string()),
    };
    if let Err(error) = factory.store.db().execute("UPDATE org_door SET pushed = ?1", [i64::try_from(version).unwrap_or(i64::MAX)]) {
        return Pushed::Failed(error.to_string());
    }
    let mut request = client.post(url.clone()).header("content-type", "application/json");
    let now = u64::try_from(crate::transcript::now_ms() / 1000).unwrap_or(0);
    for (name, value) in door::sign_request(&key, "POST", url.path(), now, &body) {
        request = request.header(name, value);
    }
    let response = match request.body(body.to_vec()).send().await {
        Ok(response) => response,
        Err(error) => return Pushed::Failed(error.without_url().to_string()),
    };
    let status = response.status().as_u16();
    let Some(read) = answer_of(response).await else { return Pushed::Failed(format!("the door's answer ({status}) was too long")) };
    if status == 403
        && let Some(refused) = door::Refusal::parse(&read)
    {
        if refused.error == door::error::CLAIMED {
            return Pushed::Claimed;
        }
        if refused.error == door::error::CLAIM_EXPIRED && held {
            return Pushed::Expired;
        }
    }
    match (status, door::ListsAnswer::parse(&read)) {
        (200, Some(answer)) => {
            let notices = serde_json::to_string(&answer.notices).unwrap_or_else(|_| "[]".to_owned());
            let taken = factory.store.db().execute(
                "UPDATE org_door SET accepted = ?1, notices = ?2, notices_at = ?3",
                rusqlite::params![i64::try_from(answer.version).unwrap_or(i64::MAX), notices, crate::transcript::now_ms() / 1000],
            );
            if let Err(error) = taken {
                return Pushed::Failed(error.to_string());
            }
            // Its notices wait for an admin in Needs you.
            super::requests::changed(factory);
            if held {
                // The door has pinned the organization's key: it takes no
                // claim again, and none is kept.
                if let Err(error) = factory.vault.forget_door_claim() {
                    tracing::error!(%error, "could not forget the door's claim");
                }
                super::bootstrap::used(factory, super::bootstrap::Used::Claim);
                tracing::info!("the door took the organization's claim");
            }
            say_state(factory);
            Pushed::Taken
        }
        (409, Some(answer)) => Pushed::Stale(answer.version),
        (status, _) => Pushed::Failed(format!("the door answered {status}")),
    }
}

/// The door said its claim was used with another key: kept, and the
/// organization's admins told, once.
fn claimed(factory: &Factory) {
    let now = crate::transcript::now_ms() / 1000;
    let newly = factory.store.db().execute("UPDATE org_door SET claimed = ?1 WHERE claimed IS NULL", [now]).unwrap_or(0) > 0;
    if !newly {
        return;
    }
    tracing::error!("the door's claim was used with another key: the door takes nothing from this Claktory");
    say_state(factory);
    tell_admins(
        factory,
        "Your organization's door was claimed with another key, so it doesn't take this Claktory's lists. Ask whoever provides your door for a new door grant.",
    );
}

/// The door said its claim expired unused: kept, and the organization's
/// admins told, once.
fn expired(factory: &Factory) {
    let now = crate::transcript::now_ms() / 1000;
    let newly = factory.store.db().execute("UPDATE org_door SET expired = ?1 WHERE expired IS NULL", [now]).unwrap_or(0) > 0;
    if !newly {
        return;
    }
    tracing::error!("the door's claim expired unused: nothing goes to the door until a new door grant");
    say_state(factory);
    tell_admins(factory, "This starter file has expired: ask whoever provides your organization's door for a new one.");
}

fn tell_admins(factory: &Factory, what: &str) {
    let config = factory.lock().config.clone();
    let settings = crate::notify::settings(factory);
    let note = crate::notify::Note::new(factory_protocol::v1::NotifyKind::Alert, "host".to_owned(), config.claktory_name());
    let (_, delivered) = crate::notify::alert(factory, &config, &settings, note, what, "");
    tracing::info!(?delivered, what, "told the organization's admins about the door");
}

/// Pushes the lists while this is the org Claktory with a door: after each
/// change, every `EVERY`, and after a failure a little later each time.
pub(crate) async fn monitor(factory: Weak<Factory>) {
    let Some(client) = reqwest::Client::builder().timeout(PATIENCE).redirect(reqwest::redirect::Policy::none()).build().ok() else {
        return;
    };
    let mut last: Option<Lists> = None;
    let mut back_off = Duration::from_secs(1);
    let mut pushed: Option<tokio::time::Instant> = None;
    loop {
        if let Some(pushed) = pushed {
            tokio::time::sleep_until(pushed + FLOOR).await;
        }
        let Some(strong) = factory.upgrade() else { return };
        if feed::membership(&strong).is_some_and(|membership| membership.role == Role::Org) {
            say_state(&strong);
        }
        let wait = match (read(&strong), lists(&strong)) {
            // Claimed with another key, or its claim expired: the door
            // takes nothing more from this one, so nothing goes until a
            // new grant.
            (Some(row), Some(now)) if row.claimed.is_none() && row.expired.is_none() => {
                let mut wait = EVERY;
                if last.as_ref() != Some(&now) {
                    pushed = Some(tokio::time::Instant::now());
                    let mut tries = 0;
                    loop {
                        match push(&strong, &client, &now).await {
                            Pushed::Taken => {
                                last = Some(now.clone());
                                back_off = Duration::from_secs(1);
                                break;
                            }
                            Pushed::Stale(theirs) if tries < 2 => {
                                tries += 1;
                                let _ = strong
                                    .store
                                    .db()
                                    .execute("UPDATE org_door SET pushed = ?1", [i64::try_from(theirs).unwrap_or(i64::MAX)]);
                            }
                            Pushed::Stale(theirs) => {
                                tracing::warn!(theirs, "the door keeps a newer version of the lists");
                                wait = back_off;
                                back_off = (back_off * 2).min(MOST_BACK_OFF);
                                break;
                            }
                            Pushed::Claimed => {
                                claimed(&strong);
                                break;
                            }
                            Pushed::Expired => {
                                expired(&strong);
                                break;
                            }
                            Pushed::Failed(why) => {
                                tracing::warn!(%why, "could not push the organization's lists to the door");
                                wait = back_off;
                                back_off = (back_off * 2).min(MOST_BACK_OFF);
                                break;
                            }
                        }
                    }
                }
                wait
            }
            _ => EVERY,
        };
        let changed = strong.org.door.changed.clone();
        drop(strong);
        tokio::select! {
            () = changed.notified() => {}
            () = tokio::time::sleep(wait) => last = None,
        }
    }
}
