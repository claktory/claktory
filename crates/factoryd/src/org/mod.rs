//! An organization's own Claktory: who may join it, and how a person's
//! device enrolls (`org.enroll`) with Google's proof of who they are.

pub mod bootstrap;
pub mod chat;
pub mod deploy;
pub mod door;
pub mod enroll;
pub mod history;
pub(crate) mod members;
pub mod oidc;
pub mod requests;

/// What the org Claktory keeps while it runs: Google's keys and the
/// tokens used, and one enrollment at a time.
#[derive(Debug, Default)]
pub(crate) struct State {
    pub(crate) google: oidc::State,
    pub(crate) enrolling: tokio::sync::Mutex<()>,
    /// One deployed member listed in the directory at a time.
    pub(crate) deploying: std::sync::Mutex<()>,
    /// Whether the chat Claktory's grants are being built again now
    /// (`chat`): one at a time.
    pub(crate) chat_visitors: std::sync::atomic::AtomicBool,
    pub(crate) door: door::State,
    pub(crate) requests: requests::State,
}

/// Tests: takes sign-ins from `iss`, signed by `jwks`' keys, in place of
/// Google's.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn trust_issuer_for_tests(factory: &crate::Factory, iss: &str, jwks: &serde_json::Value) {
    factory.org.google.trust_issuer(iss, jwks);
}

/// Tests: a pass for `device` as `email`'s, pinned to Google account
/// `sub`, signed with this Claktory's organization's key (its own), good
/// until `exp`.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn pass_for_tests(factory: &crate::Factory, device: claktory_link::Key, email: &str, sub: &str, exp: Option<i64>) -> String {
    let key = factory.vault.organization_key().expect("the organization's key");
    claktory_link::credentials::DevicePass {
        v: 1,
        org: claktory_link::signed::public(&key).b64(),
        device: device.hex(),
        person: email.to_owned(),
        sub: sub.to_owned(),
        iat: crate::transcript::now_ms() / 1000,
        exp,
        serial: 1,
    }
    .issue(&key)
}
