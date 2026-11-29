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

use std::collections::BTreeSet;
use std::sync::{Arc, Weak};
use std::time::Duration;

use claktory_link::Key;
use claktory_link::Place;
use claktory_link::document::Scope;
use ed25519_dalek::Signer as _;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use sha2::Digest as _;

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
/// The most of the door's answer read: it's untrusted.
const MOST_ANSWER: usize = 64 * 1024;
/// The most notices kept from one answer, and the most characters of each.
const MOST_NOTICES: usize = 20;
const MOST_NOTICE_CHARS: usize = 1000;

/// What a push's signature covers first, before its method, path, time and
/// the body's SHA-256, each on a line of its own.
const REQUEST_CONTEXT: &str = "claktory door request v1";

/// What wakes the pusher.
#[derive(Debug, Default)]
pub(crate) struct State {
    changed: Arc<tokio::sync::Notify>,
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
}

/// Whether the door is set up, for Settings and the organization's app.
pub(crate) fn state(factory: &Factory) -> DoorState {
    let Some(row) = read(factory) else { return DoorState::None };
    match (row.claimed, row.accepted) {
        (Some(at), _) => DoorState::Claimed { at },
        (None, Some(accepted)) => DoorState::Open { accepted, notices: row.notices, at: row.notices_at },
        (None, None) => DoorState::Claiming,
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
             ON CONFLICT (one) DO UPDATE SET door = excluded.door, accepted = NULL, claimed = NULL",
            [door.as_str()],
        )
        .map_err(|error| error.to_string())?;
    tracing::info!(door = %door, "the organization's door is set");
    changed(factory);
    Ok(())
}

/// Tests: `set_grant`, which only the bootstrap calls otherwise.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn set_grant_for_tests(factory: &Arc<Factory>, grant: serde_json::Value) -> Result<(), String> {
    set_grant(factory, &serde_json::from_value(grant).map_err(|error| error.to_string())?)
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
}

struct Row {
    door: String,
    pushed: u64,
    accepted: Option<u64>,
    notices: Vec<String>,
    notices_at: Option<i64>,
    claimed: Option<i64>,
}

fn read(factory: &Factory) -> Option<Row> {
    let db = factory.store.db();
    db.query_row("SELECT door, pushed, accepted, notices, notices_at, claimed FROM org_door", [], |row| {
        Ok(Row {
            door: row.get(0)?,
            pushed: row.get::<_, i64>(1)?.try_into().unwrap_or(0),
            accepted: row.get::<_, Option<i64>>(2)?.and_then(|accepted| accepted.try_into().ok()),
            notices: serde_json::from_str(&row.get::<_, String>(3)?).unwrap_or_default(),
            notices_at: row.get(4)?,
            claimed: row.get(5)?,
        })
    })
    .optional()
    .ok()
    .flatten()
}

/// Who may come in, as the door takes it: every field, every time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Lists {
    endpoints: BTreeSet<String>,
    enroll: Vec<String>,
    admission: Admission,
    outsiders: Outsiders,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
struct Admission {
    emails: Vec<String>,
    domains: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
struct Outsiders {
    emails: Vec<String>,
    domains: Vec<String>,
    targets: Vec<String>,
}

#[derive(Serialize)]
struct Push<'a> {
    v: u32,
    org: String,
    version: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    claim: Option<&'a str>,
    #[serde(flatten)]
    lists: &'a Lists,
}

/// The lists now: None anywhere but the org Claktory.
fn lists(factory: &Factory) -> Option<Lists> {
    let membership = feed::membership(factory).filter(|membership| membership.role == Role::Org)?;
    let here = membership.publisher;
    let mut endpoints: BTreeSet<String> = crate::link::admitted_endpoints(factory).iter().map(Key::hex).collect();
    endpoints.insert(here.hex());
    let documents = feed::documents(factory);
    let admission = documents
        .iter()
        .find(|document| document.topic == "admission" && document.scope == Scope::Place(Place::Claktory(here)))
        .and_then(|document| serde_json::from_value::<super::enroll::Admission>(document.body.clone()).ok())
        .map(|admission| Admission { emails: admission.emails, domains: admission.domains })
        .unwrap_or_default();
    Some(Lists { endpoints, enroll: vec![here.hex()], admission, outsiders: Outsiders::default() })
}

/// The headers that sign a push of `body` to `path` at `time`.
fn signature_headers(key: &ed25519_dalek::SigningKey, path: &str, time: i64, body: &[u8]) -> [(&'static str, String); 3] {
    let digest: String = sha2::Sha256::digest(body).iter().map(|byte| format!("{byte:02x}")).collect();
    let message = format!("{REQUEST_CONTEXT}\nPOST\n{path}\n{time}\n{digest}");
    let signature = key.sign(message.as_bytes());
    [
        ("Claktory-Org", claktory_link::signed::public(key).b64()),
        ("Claktory-Time", time.to_string()),
        ("Claktory-Signature", claktory_lookup::signature_header(&signature.to_bytes())),
    ]
}

/// What a push came to.
enum Pushed {
    /// The door took it.
    Taken,
    /// The door holds a newer version: the next goes past it.
    Stale(u64),
    /// The door's claim was used with another key: nothing more goes.
    Claimed,
    /// Refused, or not reached: try again later.
    Failed(String),
}

#[derive(Deserialize)]
struct Answer {
    version: u64,
    #[serde(default)]
    notices: Vec<String>,
}

#[derive(Deserialize)]
struct Refused {
    error: String,
}

/// The door's answer, read up to `MOST_ANSWER`; None past it.
async fn answer_of(mut response: reqwest::Response) -> Option<Vec<u8>> {
    let mut read = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if read.len() + chunk.len() > MOST_ANSWER {
            return None;
        }
        read.extend_from_slice(&chunk);
    }
    Some(read)
}

/// The notices kept from an answer: the first `MOST_NOTICES`, each cut to
/// `MOST_NOTICE_CHARS` characters.
fn kept_notices(notices: Vec<String>) -> Vec<String> {
    notices.into_iter().take(MOST_NOTICES).map(|notice| notice.chars().take(MOST_NOTICE_CHARS).collect()).collect()
}

/// Pushes `lists` to the door once.
async fn push(factory: &Arc<Factory>, client: &reqwest::Client, lists: &Lists) -> Pushed {
    let Some(row) = read(factory) else { return Pushed::Failed("no door".to_owned()) };
    let Ok(key) = factory.vault.organization_key() else { return Pushed::Failed("the vault is locked".to_owned()) };
    let claim = match factory.vault.door_claim() {
        Ok(claim) => claim,
        Err(_) => return Pushed::Failed("the vault is locked".to_owned()),
    };
    let Ok(url) = url::Url::parse(&row.door).and_then(|door| door.join("v1/lists")) else {
        return Pushed::Failed("the door isn't a URL".to_owned());
    };
    let version = row.pushed.max(row.accepted.unwrap_or(0)).saturating_add(1);
    let org = claktory_link::signed::public(&key).b64();
    let body = match serde_json::to_vec(&Push { v: 1, org, version, claim: claim.as_deref().map(String::as_str), lists }) {
        Ok(body) => zeroize::Zeroizing::new(body),
        Err(error) => return Pushed::Failed(error.to_string()),
    };
    if let Err(error) = factory.store.db().execute("UPDATE org_door SET pushed = ?1", [i64::try_from(version).unwrap_or(i64::MAX)]) {
        return Pushed::Failed(error.to_string());
    }
    let mut request = client.post(url.clone()).header("content-type", "application/json");
    for (name, value) in signature_headers(&key, url.path(), crate::transcript::now_ms() / 1000, &body) {
        request = request.header(name, value);
    }
    let response = match request.body(body.to_vec()).send().await {
        Ok(response) => response,
        Err(error) => return Pushed::Failed(error.without_url().to_string()),
    };
    let status = response.status().as_u16();
    let Some(read) = answer_of(response).await else { return Pushed::Failed(format!("the door's answer ({status}) was too long")) };
    if status == 403 && serde_json::from_slice::<Refused>(&read).is_ok_and(|refused| refused.error == "claimed") {
        return Pushed::Claimed;
    }
    match (status, serde_json::from_slice::<Answer>(&read).ok()) {
        (200, Some(answer)) => {
            let notices = serde_json::to_string(&kept_notices(answer.notices)).unwrap_or_else(|_| "[]".to_owned());
            let taken = factory.store.db().execute(
                "UPDATE org_door SET accepted = ?1, notices = ?2, notices_at = ?3",
                rusqlite::params![i64::try_from(answer.version).unwrap_or(i64::MAX), notices, crate::transcript::now_ms() / 1000],
            );
            if let Err(error) = taken {
                return Pushed::Failed(error.to_string());
            }
            if claim.is_some() {
                // The door has pinned the organization's key: it takes no
                // claim again, and none is kept.
                if let Err(error) = factory.vault.forget_door_claim() {
                    tracing::error!(%error, "could not forget the door's claim");
                }
                tracing::info!("the door took the organization's claim");
            }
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
    let config = factory.lock().config.clone();
    let settings = crate::notify::settings(factory);
    let note = crate::notify::Note::new(factory_protocol::v1::NotifyKind::Alert, "host".to_owned(), config.claktory_name());
    let what = "Your organization's door was claimed with another key, so it doesn't take this Claktory's lists. Ask whoever provides your door for a new door grant.";
    let (_, delivered) = crate::notify::alert(factory, &config, &settings, note, what, "");
    tracing::info!(?delivered, "told the organization's admins the door was claimed with another key");
}

/// Pushes the lists while this is the org Claktory with a door: after each
/// change, every `EVERY`, and after a failure a little later each time.
pub(crate) async fn monitor(factory: Weak<Factory>) {
    let Some(client) = reqwest::Client::builder().timeout(PATIENCE).redirect(reqwest::redirect::Policy::none()).build().ok() else {
        return;
    };
    let mut last: Option<Lists> = None;
    let mut back_off = Duration::from_secs(1);
    loop {
        let Some(strong) = factory.upgrade() else { return };
        let wait = match (read(&strong), lists(&strong)) {
            // Claimed with another key: the door takes nothing more from
            // this one, so nothing goes until a new grant.
            (Some(row), Some(now)) if row.claimed.is_none() => {
                let mut wait = EVERY;
                if last.as_ref() != Some(&now) {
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
