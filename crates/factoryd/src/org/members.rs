//! A person's devices on the Claktories of their organization: let in
//! because the organization lists them under that person, never because
//! someone paired them there.
//!
//! - **The gate** (`admits`): on a Claktory pinned to an organization, only
//!   endpoints its `people` document lists, not revoked. Paired devices,
//!   pairing codes and the account's devices let no one in there.
//! - **The Hello** (`check`): the device shows its pass; it must be for the
//!   key the handshake proved, checked as every device's pass is
//!   (`link::listed_device`), and its person must hold `enter` here. What
//!   it's then sent is cut to what its person's grants allow
//!   (`crate::grants::Sees`).
//! - **Again** whenever a place can be lost (`Factory::recheck_members`): new
//!   documents, a pass running out, pinning.

use claktory_link::credentials::DevicePass;
use claktory_link::{Key, Place, Principal};
use factory_protocol::v1;

use crate::factory::Factory;
use crate::grants::{Decision, Permission};
use crate::link;

/// What lets a person in through a device.
const NEEDED: Permission = Permission::Enter;

/// Whether the gate lets `endpoint` (hex) in as a device: None on a
/// Claktory in no organization (the gate asks as it always has); on one in
/// an organization, whether it lists the device; when which organization
/// can't be read, no.
pub(crate) fn admits(factory: &Factory, endpoint: &str) -> Option<bool> {
    match crate::feed::pinned(factory) {
        Ok(None) => None,
        Ok(Some(_)) => Some(Key::from_hex(endpoint).is_some_and(|key| factory.links.lists(&key))),
        Err(_) => Some(false),
    }
}

/// Whether the device `endpoint` (hex), turned away at the gate, is one
/// its organization revoked: None on a Claktory in no organization.
pub(crate) fn revoked(factory: &Factory, endpoint: &str) -> Option<bool> {
    match crate::feed::pinned(factory) {
        Ok(None) => None,
        Ok(Some(_)) => Some(Key::from_hex(endpoint).is_some_and(|key| factory.links.revoked(&key))),
        Err(_) => Some(false),
    }
}

/// What a device of the organization's is called among devices, by its
/// key (`endpoint`, hex): never a paired device's id.
pub(crate) fn device_id(endpoint: &str) -> String {
    format!("{DEVICE_PREFIX}{endpoint}")
}

const DEVICE_PREFIX: &str = "org-";

/// Whether `device` (an id) is a device of the organization's.
pub(crate) fn is_member_device(device: &str) -> bool {
    device.starts_with(DEVICE_PREFIX)
}

/// The person the organization lists the device `device` (an id) under,
/// while it does.
pub(crate) fn person_of(factory: &Factory, device: &str) -> Option<Principal> {
    let key = Key::from_hex(device.strip_prefix(DEVICE_PREFIX)?)?;
    link::listed_person(factory, &key)
}

/// A device let in by its pass.
#[derive(Clone, Debug)]
pub(crate) struct Member {
    /// Its person, whose grants it asks with.
    pub person: Principal,
    /// Its person's name as the organization gives it, else their email.
    pub person_name: String,
    /// Its name as the organization gives it.
    pub device_name: String,
    /// When its pass stops working, in unix seconds.
    pub expires: Option<i64>,
}

impl Member {
    /// How it's named where it's seen (Device activity, a message's
    /// sender): its person, and the device.
    pub(crate) fn label(&self) -> String {
        if self.device_name.is_empty() { self.person_name.clone() } else { format!("{} on {}", self.person_name, self.device_name) }
    }
}

/// Why a device's Hello was turned away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// Its pass doesn't check out: for another device or organization,
    /// another account, revoked, run out, or not listed.
    Pass(&'static str),
    /// Its person holds no grant to be here.
    NoGrant,
    /// This Claktory is out of its organization for now
    /// (`crate::feed::traffic`), and its person isn't its own: why.
    Out(String),
}

impl Refused {
    /// What the device is told.
    pub(crate) fn error(&self) -> v1::Error {
        let (code, message) = match self {
            Refused::Pass(_) => (
                v1::ErrorCode::Unauthorized,
                "Your organization doesn't let this device in with the sign-in it has. Sign in to your organization again.",
            ),
            Refused::NoGrant => {
                (v1::ErrorCode::NoGrant, "You don't have access to this Claktory. Your organization's admin can give it to you.")
            }
            Refused::Out(why) => (v1::ErrorCode::Unreachable, why.as_str()),
        };
        v1::Error { code: code.into(), message: message.to_owned(), ..Default::default() }
    }
}

/// What a device that can't be checked is told: this Claktory can't read
/// which organization it belongs to.
pub(crate) fn unreadable() -> v1::Error {
    v1::Error {
        code: v1::ErrorCode::Unauthorized.into(),
        message:
            "This Claktory can't read which organization it belongs to, so it lets no device in. Its organization's admin can look at it."
                .to_owned(),
        ..Default::default()
    }
}

/// Who the device the handshake proved as `endpoint` (hex) is, by `pass`:
/// on a Claktory in an organization, the person it's listed under, if
/// they may be here.
pub(crate) fn check(factory: &Factory, endpoint: &str, pass: &str) -> Result<Member, Refused> {
    let device = Key::from_hex(endpoint).ok_or(Refused::Pass("bad_request"))?;
    let now = crate::transcript::now_ms() / 1000;
    let (person, listing) = link::listed_device(factory, device, pass, now).map_err(Refused::Pass)?;
    let here = link::here(factory).ok_or(Refused::NoGrant)?;
    if crate::grants::caller_may(factory, &person, NEEDED, &Place::Claktory(here)) != Decision::Allowed {
        return Err(Refused::NoGrant);
    }
    // Out of its organization, only its own person comes in: another's
    // grant never reaches agents whose commands aren't contained.
    if let Err(out) = crate::feed::traffic(factory)
        && !owns(factory, &person, here)
    {
        return Err(Refused::Out(out.said(factory)));
    }
    let expires = match &person {
        Principal::Person { issuer: claktory_link::Issuer::Org(org), .. } => {
            DevicePass::verify(pass, org, &device, now).ok().and_then(|pass| pass.exp)
        }
        _ => None,
    };
    let person_name = if listing.person.is_empty() { listing.email.clone() } else { listing.person.clone() };
    Ok(Member { person, person_name, device_name: listing.name, expires })
}

/// Whether `person` is this Claktory's own: given `owner` on it.
fn owns(factory: &Factory, person: &Principal, here: Key) -> bool {
    link::granted(factory).iter().any(|grant| {
        grant.who == *person
            && grant.what == crate::grants::What::Bundle(crate::grants::Bundle::Owner)
            && grant.place == Place::Claktory(here)
    })
}

/// What a device let in by its pass is told it can't approve: what's the
/// organization's.
pub(crate) fn cannot_approve() -> &'static str {
    "Your organization adds and removes the devices on its Claktories, and keeps their accounts."
}
