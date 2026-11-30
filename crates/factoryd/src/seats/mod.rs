//! Extra provider seats (interface 12 §3): an organization's admin signs
//! a provider account in on the org Claktory, which holds it for the
//! organization (`org`), and assigns it to one of its Claktories in that
//! place's `seats` document; the seat moves there, one copy at a time,
//! and comes back when the document no longer lists it.
//!
//! - **On the wire** (link methods to the org Claktory, each a Claktory
//!   asking for its own): `seat.take` hands the seat over sealed to the
//!   asker's one-time key, `seat.taken` says it arrived, `seat.return_key`
//!   gives a one-time key to hand it back to, and `seat.return` hands it
//!   back. Each direction seals with a label of its own, binding the seat
//!   and the receiving Claktory.
//! - **The org Claktory's state decides**, not only the documents: a seat
//!   is in, or out to one Claktory, and only that one may take it again
//!   (before saying it arrived) or hand it back.
//! - Nothing of a credential, a sealed seat or a one-time key goes into a
//!   document, the log, History or anything an agent reads.
pub mod member;
pub mod org;

use claktory_link::document::Scope;
use claktory_link::{Key, Place};
use factory_agent::credentials::Credential;
use serde::{Deserialize, Serialize};

/// What a Claktory holds in memory about seats.
#[derive(Default)]
pub(crate) struct State {
    /// On the org Claktory: one change to the seats at a time.
    pub(crate) changing: tokio::sync::Mutex<()>,
    /// On the org Claktory: the one-time key each seat is handed back to,
    /// by seat id, with the Claktory it was given to (Fugo 1).
    pub(crate) keys: std::sync::Mutex<std::collections::HashMap<String, (Key, std::sync::Arc<claktory_account::protocol::Ephemeral>)>>,
    /// On the org Claktory: each Claktory's calls about seats in the last
    /// minute (unix seconds).
    pub(crate) calls: std::sync::Mutex<std::collections::HashMap<Key, Vec<i64>>>,
    /// On a member: one pass over its seats at a time.
    pub(crate) syncing: tokio::sync::Mutex<()>,
    /// Tests: a seat forgotten as the sign-ins are next kept, between their
    /// load and their write.
    #[cfg(feature = "test-hooks")]
    pub(crate) forget_at_write: std::sync::Mutex<Option<String>>,
}

/// A seat that's a subscription (a sign-in, refreshed where it's held).
pub(crate) const SUBSCRIPTION: &str = "subscription";
/// A seat that's an API key.
pub(crate) const API_KEY: &str = "api_key";

/// The `seats` topic's body, a place's: the extra seats assigned to that
/// Claktory. Never a credential: a field it doesn't name isn't read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seats {
    #[serde(default)]
    pub seats: Vec<Seat>,
}

/// One seat as a `seats` document lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seat {
    /// base64url of 16 random bytes, made when the org Claktory took it in.
    pub id: String,
    /// The provider's id in the release ("anthropic", "openai-codex").
    pub provider: String,
    /// Who it is, as the org app shows it (an email).
    pub label: String,
    /// `subscription` or `api_key`.
    pub kind: String,
}

/// Whether `id` reads as a seat's: base64url of 16 bytes.
pub(crate) fn valid_id(id: &str) -> bool {
    id.len() == 22 && claktory_account::protocol::unb64(id).is_some_and(|bytes| bytes.len() == 16)
}

/// A new seat's id.
pub(crate) fn new_id() -> String {
    let random = claktory_account::protocol::random_32();
    claktory_account::protocol::b64(&random[..16])
}

/// The feed's check of a `seats` document for `scope`: one Claktory's, each
/// seat once, as the org Claktory names seats. Why not, for people.
pub(crate) fn check(scope: &Scope, body: &serde_json::Value) -> Result<(), String> {
    let Scope::Place(Place::Claktory(_)) = scope else { return Err("Seats are assigned to one Claktory.".to_owned()) };
    let seats: Seats = serde_json::from_value(body.clone()).map_err(|_| "That isn't a list of seats.".to_owned())?;
    let mut ids = std::collections::HashSet::new();
    for seat in &seats.seats {
        if !valid_id(&seat.id) {
            return Err("That isn't a list of seats: a seat's id isn't one the organization's Claktory made.".to_owned());
        }
        if !ids.insert(seat.id.as_str()) {
            return Err("A seat is listed twice.".to_owned());
        }
        let provider = !seat.provider.is_empty()
            && seat.provider.len() <= 64
            && seat.provider.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
        if !provider || ![SUBSCRIPTION, API_KEY].contains(&seat.kind.as_str()) {
            return Err("That isn't a list of seats: each names its provider and its kind, subscription or api_key.".to_owned());
        }
        if seat.label.chars().count() > 200 || seat.label.chars().any(char::is_control) {
            return Err("A seat's label is one line of 200 characters at most.".to_owned());
        }
    }
    Ok(())
}

/// A seat as it's kept and as it travels: a provider account, its
/// credential with it. Not Debug: it holds tokens.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Carried {
    pub(crate) credential: Credential,
    #[serde(default)]
    pub(crate) label: String,
    #[serde(default)]
    pub(crate) email: String,
    #[serde(default)]
    pub(crate) identity: String,
}

impl Carried {
    /// The seat's kind, by its credential: a key, or a sign-in that never
    /// rotates (no refresh token: it works as a key does), is `api_key`;
    /// a sign-in that rotates is `subscription`.
    pub(crate) fn kind(&self) -> &'static str {
        if key_like(&self.credential).is_some() { API_KEY } else { SUBSCRIPTION }
    }
}

/// The secret of a credential that works as a key: an API key, or a
/// sign-in with no refresh token (nothing rotates it). None for one that
/// rotates.
pub(crate) fn key_like(credential: &Credential) -> Option<&str> {
    match credential {
        Credential::ApiKey { key, .. } => Some(key),
        Credential::Oauth { access, refresh, .. } if refresh.is_empty() => Some(access),
        Credential::Oauth { .. } => None,
    }
}

/// `credential` without any `factory…` field beside it: those are a
/// Claktory's own (more accounts, limits), never what a seat carries.
pub(crate) fn without_own_fields(credential: Credential) -> Credential {
    let clean =
        |extra: serde_json::Map<String, serde_json::Value>| extra.into_iter().filter(|(key, _)| !key.starts_with("factory")).collect();
    match credential {
        Credential::ApiKey { key, extra } => Credential::ApiKey { key, extra: clean(extra) },
        Credential::Oauth { access, refresh, expires, account_id, extra } => {
            Credential::Oauth { access, refresh, expires, account_id, extra: clean(extra) }
        }
    }
}

/// What a seat handed over to `member` is sealed with (its associated
/// data): the seat, and the Claktory it's for.
pub(crate) fn take_label(member: &Key, id: &str) -> Vec<u8> {
    label(b"claktory seat take v1", member, id)
}

/// What a seat handed back to the org Claktory `org` is sealed with: a
/// label of its own, so nothing sealed one way opens the other (Fugo 2).
pub(crate) fn return_label(org: &Key, id: &str) -> Vec<u8> {
    label(b"claktory seat return v1", org, id)
}

fn label(head: &[u8], to: &Key, id: &str) -> Vec<u8> {
    let mut label = head.to_vec();
    label.push(0);
    label.extend_from_slice(to.hex().as_bytes());
    label.push(0);
    label.extend_from_slice(id.as_bytes());
    label
}

/// Tests: on a member, asks its org Claktory `method` with `body`, as
/// itself: the answer's code ("" when it's ok) and body.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub async fn ask_org_for_tests(factory: &std::sync::Arc<crate::Factory>, method: &str, body: &serde_json::Value) -> (String, Vec<u8>) {
    let body = serde_json::to_vec(body).expect("json");
    let answer = crate::feed::ask_publisher(factory, method, &body).await.expect("the organization's Claktory answers");
    (answer.header.code, answer.body)
}

/// Tests: a seat id no one has.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn new_id_for_tests() -> String {
    new_id()
}

/// Tests: the labels a seat `id` is sealed with, taken by `member` and
/// handed back to `org`.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn labels_for_tests(member: &Key, org: &Key, id: &str) -> (Vec<u8>, Vec<u8>) {
    (take_label(member, id), return_label(org, id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seats_document_names_seats_and_nothing_else() {
        let here = Scope::Place(Place::Claktory(Key([1; 32])));
        let id = new_id();
        assert!(valid_id(&id), "{id}");
        let seat = |extra: serde_json::Value| {
            let mut seat = serde_json::json!({"id": id, "provider": "anthropic", "label": "team-3@urcompany.com", "kind": "subscription"});
            seat.as_object_mut().expect("object").extend(extra.as_object().cloned().unwrap_or_default());
            serde_json::json!({"seats": [seat]})
        };
        assert_eq!(check(&here, &seat(serde_json::json!({}))), Ok(()));
        assert!(check(&here, &seat(serde_json::json!({"refresh": "rt-1"}))).is_err(), "never a credential");
        assert!(check(&here, &seat(serde_json::json!({"kind": "oauth"}))).is_err());
        assert!(check(&here, &seat(serde_json::json!({"id": "abc"}))).is_err());
        assert!(check(&Scope::Everyone, &seat(serde_json::json!({}))).is_err(), "one Claktory's");
        let twice = serde_json::json!({"seats": [seat(serde_json::json!({}))["seats"][0], seat(serde_json::json!({}))["seats"][0]]});
        assert!(check(&here, &twice).is_err());
    }

    #[test]
    fn each_direction_seals_with_its_own_label() {
        let (member, org) = (Key([1; 32]), Key([2; 32]));
        assert_ne!(take_label(&member, "s"), return_label(&member, "s"));
        assert_ne!(take_label(&member, "s"), take_label(&org, "s"));
        assert_ne!(take_label(&member, "s"), take_label(&member, "t"));
    }
}
