//! `org.enroll`: a person's device joins the organization on the org
//! Claktory, with Google's proof that they're an admitted email, and gets
//! its pass (`claktory_link::credentials::DevicePass`).
//!
//! - The proof is bound to this device: its token's nonce names the
//!   organization's key, the endpoint asking and the device's salt
//!   (`oidc::enroll_nonce`).
//! - An email is admitted by the `admission` document (an email listed, or
//!   Google's `hd` equal to a domain listed, never the email's ending) or
//!   by an admin grant naming it (the first admin, before anyone's in). An
//!   email on one of the domains listed counts only from that domain's own
//!   Workspace (`hd`), whichever way it's admitted.
//! - The first time, the email is pinned to its Google account (`sub`) in
//!   `people`. Another account with the same email later gets no pass: it
//!   waits for an admin.
//! - A person has so many devices at most; past the first, a device may
//!   wait for approval, as `admission.devices` says.
//!
//! `org.status`: a device asks again how it stands, with no new proof: a
//! waiting one learns it was let in, an admitted one gets a fresh pass and
//! the Claktories it may enter now.
//!
//! Both answer an admitted device with its places
//! (`claktory_link::door::Places`), signed and sealed to it, made as the
//! door's are, no older than the pass beside them; each pass issued sends
//! the door fresh ones too.

use std::sync::Arc;

use claktory_link::credentials::DevicePass;
use claktory_link::document::{Document, Scope};
use claktory_link::door;
use claktory_link::{Key, Place, Principal};
use serde::{Deserialize, Serialize};

use crate::factory::Factory;
use crate::feed::{self, Grants, People, Person, PersonDevice, Role};
use crate::grants::{Bundle, What};
use crate::link::{self, Caller, Refusal, Served};

/// The `admission` document's body: who may enroll, and how their devices
/// get in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Admission {
    #[serde(default)]
    pub emails: Vec<String>,
    #[serde(default)]
    pub domains: Vec<String>,
    pub google: Google,
    pub devices: Devices,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Google {
    pub client_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Devices {
    pub per_person: usize,
    pub approval: Approval,
}

/// Which devices wait for approval.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Approval {
    /// None: Google's proof is enough.
    Never,
    /// Every device after a person's first.
    AfterFirst,
    /// Every device.
    Always,
}

#[derive(Deserialize)]
struct Enroll {
    id_token: String,
    nonce_salt: String,
    #[serde(default)]
    device_name: String,
    #[serde(default)]
    platform: String,
}

/// The most characters of a device's own name or platform kept.
const MOST_DEVICE_WORDS: usize = 64;

/// A device's own name or platform as it's kept: the device's words,
/// which reach an admin's agents, on one line of at most 64 characters,
/// without control or hidden characters.
fn device_words(raw: &str) -> String {
    let kept: String =
        raw.chars().filter(|c| !c.is_control() && !factory_agent::text::hidden(*c)).take(MOST_DEVICE_WORDS).collect();
    kept.trim().to_owned()
}

/// What enrolling answers.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Enrolled {
    /// In: its pass, and the Claktories the person has grants on, with
    /// their names as the directory gives them.
    Admitted {
        pass: String,
        places: Vec<String>,
        #[serde(default)]
        names: std::collections::BTreeMap<String, String>,
        /// What each place is in the organization, as the directory says:
        /// a device lists the org Claktory, where its person is an admin,
        /// apart from the others.
        #[serde(default)]
        roles: std::collections::BTreeMap<String, feed::ListedRole>,
        /// The same Claktories as the door serves them: signed by the
        /// organization and sealed to this device, no older than `pass`.
        #[serde(default)]
        sealed_places: String,
    },
    /// Waiting for an admin, or for approval.
    Waiting,
}

fn now() -> i64 {
    crate::transcript::now_ms() / 1000
}

/// Serves `org.enroll`, to any key the gate lets in.
pub(crate) fn serve(factory: &Factory) {
    let method: link::Method = Arc::new(|factory, caller, _, body| Box::pin(async move { enroll(&factory, &caller, &body).await }));
    link::serve_method(factory, "org.enroll", Served { need: link::Need::Unproven, method });
    // Held to enrolling's limits: a key no one lists may ask too, since
    // a waiting one must learn it was let in.
    let method: link::Method = Arc::new(|factory, caller, _, _| Box::pin(async move { status(&factory, &caller) }));
    link::serve_method(factory, "org.status", Served { need: link::Need::Unproven, method });
}

/// The org Claktory's membership, for the methods only it serves.
fn on_the_org_claktory(factory: &Factory) -> Result<feed::Membership, Refusal> {
    feed::membership(factory)
        .filter(|membership| membership.role == Role::Org)
        .ok_or_else(|| refused("not_here", "This isn't the organization's Claktory."))
}

/// The device key a request was signed with, with or without a pass.
fn device_of(caller: &Caller) -> Result<Key, Refusal> {
    match (&caller.principal, &caller.device) {
        (Principal::Device { key, .. }, _) | (_, Some(Principal::Device { key, .. })) => Ok(*key),
        _ => Err(refused("bad_request", "")),
    }
}

fn later(message: String) -> Refusal {
    Refusal { status: claktory_link::envelope::Status::Later, code: "later".to_owned(), message }
}

/// `org.status`: how the device asking stands now.
fn status(factory: &Arc<Factory>, caller: &Caller) -> Result<Vec<u8>, Refusal> {
    let membership = on_the_org_claktory(factory)?;
    let device = device_of(caller)?;
    let documents = feed::documents(factory);
    let held = documents.iter().find(|document| document.topic == "people" && document.scope == Scope::Everyone);
    let people: People = held.and_then(|document| serde_json::from_value(document.body.clone()).ok()).unwrap_or_default();
    if people.revoked_devices.contains(&device.hex()) {
        return Err(refused("revoked", "This device was removed from the organization."));
    }
    let listed = people.people.iter().find(|person| person.devices.iter().any(|listed| listed.key == device.hex()));
    let Some(person) = listed else {
        if feed::is_waiting(factory, &device) {
            if waiting(factory).iter().any(|waiting| waiting.device == device.hex() && people.removed(&waiting.email)) {
                return Err(refused("removed", "You were removed from this organization."));
            }
            return Ok(serde_json::to_vec(&Enrolled::Waiting).unwrap_or_default());
        }
        return Err(refused("not_admitted", "This device isn't one the organization admits."));
    };
    let principal = Principal::org_person(&person.email, membership.org).map_err(|_| refused("not_admitted", ""))?;
    let version = held.map(|document| document.version).unwrap_or_default();
    let pass = issue(factory, &membership, &device, &person.email, &person.sub, version)?;
    Ok(serde_json::to_vec(&admitted(&documents, &principal, pass)).unwrap_or_default())
}

/// A pass for `device`, as `email` (Google account `sub`), from the
/// `people` document's version `serial`, with the device's signed places
/// as of the same moment. The door is sent fresh ones too.
fn issue(factory: &Factory, membership: &feed::Membership, device: &Key, email: &str, sub: &str, serial: u64) -> Result<Issued, Refusal> {
    let org_key = factory.vault.organization_key().map_err(|_| later(String::new()))?;
    let iat = now();
    let pass = DevicePass {
        v: 1,
        org: membership.org.b64(),
        device: device.hex(),
        person: email.to_owned(),
        sub: sub.to_owned(),
        iat,
        exp: None,
        serial,
    };
    let mut places = places_for(&feed::documents(factory), membership.org, device, email, serial);
    places.iat = super::door::signed_at(factory, device, &places.places, Some(iat));
    let sealed = door::seal(&places.sign(&org_key), device).ok_or_else(|| refused("bad_request", ""))?;
    super::door::changed(factory);
    Ok(Issued { pass: pass.issue(&org_key), places: sealed })
}

/// A pass just issued, and the sealed places that go with it.
struct Issued {
    pass: String,
    places: String,
}

/// The answer for `person`'s device, admitted with `issued`.
fn admitted(documents: &[Document], person: &Principal, issued: Issued) -> Enrolled {
    let places = places_of(person, &grants_in(documents));
    let listed: Vec<_> = directory_in(documents).places.into_iter().filter(|listed| places.contains(&listed.id)).collect();
    let roles = listed.iter().map(|listed| (listed.id.clone(), listed.role)).collect();
    let names = listed.into_iter().filter(|listed| !listed.name.is_empty()).map(|listed| (listed.id, listed.name)).collect();
    Enrolled::Admitted { pass: issued.pass, places, names, roles, sealed_places: issued.places }
}

fn grants_in(documents: &[Document]) -> Vec<Grants> {
    documents
        .iter()
        .filter(|document| document.topic == "grants")
        .filter_map(|document| serde_json::from_value(document.body.clone()).ok())
        .collect()
}

fn directory_in(documents: &[Document]) -> feed::Directory {
    documents
        .iter()
        .find(|document| document.topic == "directory" && document.scope == Scope::Everyone)
        .and_then(|document| serde_json::from_value(document.body.clone()).ok())
        .unwrap_or_default()
}

/// Where `email`'s `device` may go, for the organization `org` to sign
/// once its time is set: each Claktory the person holds a grant on (the
/// first `door::MOST_PLACES`), with its name in the directory (cut to
/// `door::MOST_PLACE_NAME_CHARS`) and its role (a member's, with no name,
/// for one it doesn't list), as of the `people` version `serial`.
pub(super) fn places_for(documents: &[Document], org: Key, device: &Key, email: &str, serial: u64) -> door::Places {
    let person = Principal::org_person(email, org).ok();
    let granted = person.map(|person| places_of(&person, &grants_in(documents))).unwrap_or_default();
    let directory = directory_in(documents);
    if granted.len() > door::MOST_PLACES {
        tracing::warn!(device = %device.hex(), granted = granted.len(), "a device's places name only the first {}", door::MOST_PLACES);
    }
    let places = granted
        .into_iter()
        .take(door::MOST_PLACES)
        .map(|endpoint| {
            let listed = directory.places.iter().find(|listed| listed.id == endpoint);
            let role = match listed.map(|listed| listed.role) {
                Some(feed::ListedRole::Org) => door::PlaceRole::Org,
                Some(feed::ListedRole::Chat) => door::PlaceRole::Chat,
                Some(feed::ListedRole::Member) | None => door::PlaceRole::Member,
            };
            let name = listed.map(|listed| listed.name.chars().take(door::MOST_PLACE_NAME_CHARS).collect()).unwrap_or_default();
            door::Place { name, endpoint, role }
        })
        .collect();
    door::Places { v: 1, org: org.b64(), device: device.hex(), person: email.to_owned(), places, iat: 0, serial }
}

fn refused(code: &str, message: &str) -> Refusal {
    Refusal::refused(code, message)
}

async fn enroll(factory: &Arc<Factory>, caller: &Caller, body: &[u8]) -> Result<Vec<u8>, Refusal> {
    let membership = on_the_org_claktory(factory)?;
    // A device enrolls with its own key, with or without a pass already.
    let device = device_of(caller)?;
    let mut asked: Enroll = serde_json::from_slice(body).map_err(|_| refused("bad_request", ""))?;
    asked.device_name = device_words(&asked.device_name);
    asked.platform = device_words(&asked.platform);
    let here = Place::Claktory(membership.publisher);
    let documents = feed::documents(factory);
    let body_of = |topic: &str, scope: &Scope| {
        documents.iter().find(|document| document.topic == topic && document.scope == *scope).map(|document| document.body.clone())
    };
    let admission: Admission = body_of("admission", &Scope::Place(here.clone()))
        .and_then(|body| serde_json::from_value(body).ok())
        .ok_or_else(|| refused("not_set_up", "This organization doesn't take sign-ins yet."))?;
    let nonce = super::oidc::enroll_nonce(&membership.org, &device, &asked.nonce_salt);
    let proof =
        factory.org.google.check(&asked.id_token, &admission.google.client_ids, &nonce, now()).await.map_err(|code| refused(code, ""))?;
    let person = Principal::org_person(&proof.email, membership.org).map_err(|_| refused("not_admitted", ""))?;
    let grants = grants_in(&documents);
    let named_admin = grants
        .iter()
        .flat_map(|grants| &grants.grants)
        .filter_map(feed::GrantRecord::grant)
        .any(|grant| grant.who == person && grant.what == What::Bundle(Bundle::Admin));
    let listed = admission.emails.iter().any(|email| email.eq_ignore_ascii_case(&proof.email));
    let in_domain = proof.hd.as_ref().is_some_and(|hd| admission.domains.iter().any(|domain| domain.eq_ignore_ascii_case(hd)));
    // An email on one of the organization's domains counts only from that
    // domain's own Google Workspace, however it's admitted: a Google account
    // made elsewhere with the same address isn't the company's.
    let email_domain = proof.email.rsplit_once('@').map(|(_, domain)| domain).unwrap_or_default();
    let outside_its_workspace =
        admission.domains.iter().any(|domain| domain.eq_ignore_ascii_case(email_domain)) && proof.hd.as_deref() != Some(email_domain);
    if outside_its_workspace || !(listed || in_domain || named_admin) {
        return Err(refused("not_admitted", "This Google account isn't one this organization admits."));
    }

    // One at a time, so two devices can't each miss the other's change to
    // the people.
    let _enrolling = factory.org.enrolling.lock().await;
    let mut people: People = feed::documents(factory)
        .iter()
        .find(|document| document.topic == "people" && document.scope == Scope::Everyone)
        .and_then(|document| serde_json::from_value(document.body.clone()).ok())
        .unwrap_or_default();
    if people.revoked_devices.contains(&device.hex()) {
        return Err(refused("revoked", "This device was removed from the organization."));
    }
    if people.removed(&proof.email) {
        return Err(refused("removed", "You were removed from this organization."));
    }
    let someone_elses = people
        .people
        .iter()
        .any(|known| !known.email.eq_ignore_ascii_case(&proof.email) && known.devices.iter().any(|listed| listed.key == device.hex()));
    if someone_elses {
        return Err(refused("device_taken", "This device is someone else's in the organization."));
    }
    let known = people.people.iter_mut().find(|known| known.email.eq_ignore_ascii_case(&proof.email));
    let wait = match known {
        Some(known) if known.sub != proof.sub => {
            tracing::warn!(email = %proof.email, "another Google account signed in with a person's email; it waits for an admin");
            true
        }
        Some(known) if known.devices.iter().any(|listed| listed.key == device.hex()) => false,
        Some(known) => {
            if known.devices.len() >= admission.devices.per_person {
                return Err(refused("device_limit", "You have as many devices as this organization allows."));
            }
            let waits = admission.devices.approval == Approval::Always
                || (admission.devices.approval == Approval::AfterFirst && !known.devices.is_empty());
            if !waits {
                known.devices.push(PersonDevice { key: device.hex(), name: asked.device_name.clone() });
            }
            waits
        }
        None => {
            let waits = admission.devices.approval == Approval::Always;
            let devices = if waits { Vec::new() } else { vec![PersonDevice { key: device.hex(), name: asked.device_name.clone() }] };
            people.people.push(Person { email: proof.email.clone(), sub: proof.sub.clone(), name: String::new(), devices });
            waits
        }
    };
    if wait {
        if !feed::wait_for_approval(factory, &device, &proof.email, &proof.sub, &asked.device_name, &asked.platform) {
            return Err(Refusal { status: claktory_link::envelope::Status::Later, code: "busy".to_owned(), message: String::new() });
        }
        return Ok(serde_json::to_vec(&Enrolled::Waiting).unwrap_or_default());
    }
    let body = serde_json::to_value(&people).map_err(|_| refused("internal", ""))?;
    let version = feed::publish(factory, "people", Scope::Everyone, body).map_err(later)?;
    let pass = issue(factory, &membership, &device, &proof.email, &proof.sub, version)?;
    Ok(serde_json::to_vec(&admitted(&feed::documents(factory), &person, pass)).unwrap_or_default())
}

/// The Claktories `person` holds a grant on, by endpoint.
fn places_of(person: &Principal, grants: &[Grants]) -> Vec<String> {
    let mut places: Vec<String> = grants
        .iter()
        .flat_map(|grants| &grants.grants)
        .filter_map(feed::GrantRecord::grant)
        .filter(|grant| grant.who == *person)
        .filter_map(|grant| match grant.place {
            Place::Claktory(key) | Place::App { claktory: key, .. } | Place::Room { claktory: key, .. } => Some(Key::hex(&key)),
            Place::Org => None,
        })
        .collect();
    places.sort();
    places.dedup();
    places
}

/// A device waiting on the org Claktory for an admin or for approval.
pub(crate) struct Waiting {
    /// Its endpoint (hex).
    pub(crate) device: String,
    pub(crate) email: String,
    pub(crate) sub: String,
    pub(crate) name: String,
    pub(crate) platform: String,
    /// When it asked, Unix seconds.
    pub(crate) at: i64,
    /// It proved a Google account other than the one its email's person is
    /// pinned to (interface 01): it can't be let in as their device.
    pub(crate) another_account: bool,
}

/// The devices waiting, oldest first, each marked if it's another Google
/// account than its person's, as the people in force say now.
pub(crate) fn waiting(factory: &Factory) -> Vec<Waiting> {
    let people: People = feed::documents(factory)
        .into_iter()
        .find(|document| document.topic == "people" && document.scope == Scope::Everyone)
        .and_then(|document| serde_json::from_value(document.body).ok())
        .unwrap_or_default();
    let mut waiting = waiting_rows(factory);
    for device in &mut waiting {
        device.another_account = another_account(&people, &device.email, &device.sub);
    }
    waiting
}

/// Whether `people` pin `email` to a Google account other than `sub`.
fn another_account(people: &People, email: &str, sub: &str) -> bool {
    people.people.iter().any(|person| person.email.eq_ignore_ascii_case(email) && person.sub != sub)
}

fn waiting_rows(factory: &Factory) -> Vec<Waiting> {
    let db = factory.store.db();
    let read = db.prepare("SELECT device, email, sub, name, platform, at FROM org_waiting ORDER BY at, device").and_then(|mut statement| {
        statement
            .query_map([], |row| {
                Ok(Waiting {
                    device: row.get(0)?,
                    email: row.get(1)?,
                    sub: row.get(2)?,
                    name: row.get(3)?,
                    platform: row.get(4)?,
                    at: row.get(5)?,
                    another_account: false,
                })
            })?
            .collect::<Result<Vec<_>, _>>()
    });
    read.inspect_err(|error| tracing::error!(%error, "could not read the devices waiting")).unwrap_or_default()
}

/// Tests: `decide`, as an admin (`by`) would through the org app.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub async fn decide_for_tests(factory: &Arc<Factory>, device: &str, approve: bool, _by: &feed::Publisher) -> Result<(), String> {
    decide(factory, device, approve).await.map_err(|refused| refused.to_string())
}

/// Tests: the devices waiting, by endpoint, each with whether it's another
/// Google account than its person's.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn waiting_accounts_for_tests(factory: &Factory) -> Vec<(String, bool)> {
    let mut waiting: Vec<(String, bool)> = waiting(factory).into_iter().map(|waiting| (waiting.device, waiting.another_account)).collect();
    waiting.sort();
    waiting
}

/// An admin's decision on the waiting device `device` (its endpoint, hex):
/// let in, it's listed under its person, checked again now: not revoked,
/// not someone else's, its person not removed and still under the
/// organization's limit, and the Google account it proved the one its
/// person is pinned to (binding another account is a decision of its own,
/// interface 01, so such a device can only be turned away); turned away,
/// it waits no more. A new person is pinned to the account it proved.
/// Published as the organization's own doing: only enrolling and this put
/// a device in, whoever drives (`feed::publish_by`).
pub(crate) async fn decide(factory: &Arc<Factory>, device: &str, approve: bool) -> Result<(), feed::Refused> {
    let invalid = |why: &str| feed::Refused::Invalid(why.to_owned());
    let _enrolling = factory.org.enrolling.lock().await;
    let Some(waiting) = waiting(factory).into_iter().find(|waiting| waiting.device == device) else {
        return Err(invalid("That device isn't waiting."));
    };
    let forget = || {
        factory
            .store
            .db()
            .execute("DELETE FROM org_waiting WHERE device = ?1", [device])
            .map(|_| super::door::changed(factory))
            .map_err(|error| feed::Refused::Failed(format!("Couldn't keep the decision: {error}.")))
    };
    if !approve {
        return forget();
    }
    let documents = feed::documents(factory);
    let body_of = |topic: &str, scope: &Scope| {
        documents.iter().find(|document| document.topic == topic && document.scope == *scope).map(|document| (document.version, document.body.clone()))
    };
    let (in_force, mut people): (u64, People) = body_of("people", &Scope::Everyone)
        .map(|(version, body)| (version, serde_json::from_value(body).unwrap_or_default()))
        .unwrap_or_default();
    let limit = feed::membership(factory)
        .and_then(|membership| body_of("admission", &Scope::Place(Place::Claktory(membership.publisher))))
        .and_then(|(_, body)| serde_json::from_value::<Admission>(body).ok())
        .map_or(0, |admission| admission.devices.per_person);
    if people.revoked_devices.iter().any(|revoked| revoked == device) {
        return Err(invalid("This device was removed from the organization."));
    }
    if people.removed(&waiting.email) {
        return Err(invalid("Its person was removed from the organization."));
    }
    let theirs = |person: &Person| person.email.eq_ignore_ascii_case(&waiting.email);
    if people.people.iter().any(|person| !theirs(person) && person.devices.iter().any(|listed| listed.key == device)) {
        return Err(invalid("This device is someone else's in the organization."));
    }
    if another_account(&people, &waiting.email, &waiting.sub) {
        return Err(invalid(&format!(
            "This device signed in with another Google account using {}, not the one that's theirs, so it can't be let in as their device.",
            waiting.email
        )));
    }
    let listed = PersonDevice { key: device.to_owned(), name: waiting.name.clone() };
    match people.people.iter_mut().find(|person| theirs(person)) {
        Some(person) => {
            if !person.devices.iter().any(|known| known.key == device) {
                if person.devices.len() >= limit {
                    return Err(invalid("Its person has as many devices as this organization allows."));
                }
                person.devices.push(listed);
            }
        }
        None => people.people.push(Person { email: waiting.email.clone(), sub: waiting.sub.clone(), name: String::new(), devices: vec![listed] }),
    }
    let body = serde_json::to_value(&people).map_err(|error| feed::Refused::Failed(error.to_string()))?;
    feed::publish_by(factory, &feed::Publisher::Organization, "people", Scope::Everyone, body, Some(in_force))?;
    forget()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A device is another account's unless its person is pinned to the
    /// very Google account it proved: a person pinned to none (which no
    /// published list holds) counts as another's, so approving it never
    /// picks one for them.
    #[test]
    fn a_device_is_its_persons_only_with_the_account_they_are_pinned_to() {
        let person = |sub: &str| Person { email: "Ana@urcompany.com".into(), sub: sub.into(), name: String::new(), devices: Vec::new() };
        let people = |sub: &str| People { people: vec![person(sub)], ..People::default() };
        assert!(!another_account(&people("g-ana"), "ana@urcompany.com", "g-ana"));
        assert!(another_account(&people("g-ana"), "ana@urcompany.com", "g-other"));
        assert!(another_account(&people(""), "ana@urcompany.com", "g-ana"), "pinned to none");
        assert!(!another_account(&people("g-ana"), "bo@urcompany.com", "g-bo"), "someone new");
    }
}
