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

use std::sync::Arc;

use claktory_link::credentials::DevicePass;
use claktory_link::document::Scope;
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

/// What enrolling answers.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Enrolled {
    /// In: its pass, and the Claktories the person has grants on.
    Admitted { pass: String, places: Vec<String> },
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
}

fn refused(code: &str, message: &str) -> Refusal {
    Refusal::refused(code, message)
}

async fn enroll(factory: &Arc<Factory>, caller: &Caller, body: &[u8]) -> Result<Vec<u8>, Refusal> {
    let Some(membership) = feed::membership(factory).filter(|membership| membership.role == Role::Org) else {
        return Err(refused("not_here", "This isn't the organization's Claktory."));
    };
    // A device enrolls with its own key, with or without a pass already.
    let device = match (&caller.principal, &caller.device) {
        (Principal::Device { key, .. }, _) | (_, Some(Principal::Device { key, .. })) => *key,
        _ => return Err(refused("bad_request", "")),
    };
    let asked: Enroll = serde_json::from_slice(body).map_err(|_| refused("bad_request", ""))?;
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
    let grants: Vec<Grants> = documents
        .iter()
        .filter(|document| document.topic == "grants")
        .filter_map(|document| serde_json::from_value(document.body.clone()).ok())
        .collect();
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
    let version = feed::publish(factory, "people", Scope::Everyone, body).map_err(|message| Refusal {
        status: claktory_link::envelope::Status::Later,
        code: "later".to_owned(),
        message,
    })?;
    let org_key = factory.vault.organization_key().map_err(|_| Refusal {
        status: claktory_link::envelope::Status::Later,
        code: "later".to_owned(),
        message: String::new(),
    })?;
    let pass = DevicePass {
        v: 1,
        org: membership.org.b64(),
        device: device.hex(),
        person: proof.email.clone(),
        sub: proof.sub.clone(),
        iat: now(),
        exp: None,
        serial: version,
    }
    .issue(&org_key);
    let places = places_of(&person, &grants);
    Ok(serde_json::to_vec(&Enrolled::Admitted { pass, places }).unwrap_or_default())
}

/// The Claktories `person` holds a grant on, by endpoint.
fn places_of(person: &Principal, grants: &[Grants]) -> Vec<String> {
    let mut places: Vec<String> = grants
        .iter()
        .flat_map(|grants| &grants.grants)
        .filter_map(feed::GrantRecord::grant)
        .filter(|grant| grant.who == *person)
        .filter_map(|grant| match grant.place {
            Place::Claktory(key) | Place::App { claktory: key, .. } => Some(Key::hex(&key)),
            Place::Org => None,
        })
        .collect();
    places.sort();
    places.dedup();
    places
}
