//! Reading a document and publishing a change to it. A change is a
//! function of the document in force, so when someone else published in
//! between (`stale`), it's applied again to theirs rather than overwriting
//! it.

use serde_json::{Value, json};

use crate::chat::Chat;
use crate::topics::Topic;
use crate::{Document, Host, Membership, OrgError};

/// How often a change is applied again over someone else's.
const TRIES: usize = 3;

/// Where the org app's own grants are (admins, and agents' pieces): the
/// org Claktory's place, the one its grants document is kept under.
pub fn org_place(membership: &Membership) -> String {
    crate::doc::place(&membership.here)
}

/// Why a change didn't go through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Org(OrgError),
    /// The change itself makes no sense here; says why.
    Edit(String),
}

impl From<OrgError> for Failure {
    fn from(error: OrgError) -> Self {
        Failure::Org(error)
    }
}

/// The document in force for (`topic`, `scope`): an empty one at version
/// 0 when there's none yet.
pub fn read(host: &mut impl Host, topic: Topic, scope: &str) -> Result<Document, OrgError> {
    Ok(host.read(topic.name(), scope)?.unwrap_or(Document { version: 0, body: json!({}) }))
}

/// What a change came to.
#[derive(Debug, Clone, PartialEq)]
pub struct Changed {
    /// The version in force after it.
    pub version: u64,
    /// The body in force after it.
    pub body: Value,
    /// Whether anything was published: a change that changes nothing isn't.
    pub published: bool,
}

/// Applies `edit` to the document in force and publishes the result. A
/// grants document is built for the chat Claktory too ([`Chat`]).
pub fn change(host: &mut impl Host, topic: Topic, scope: &str, edit: impl Fn(&Value) -> Result<Value, String>) -> Result<Changed, Failure> {
    let chat = if topic == Topic::Grants { Chat::of(host, scope)? } else { Chat::Nothing };
    let changed = apply(host, topic, scope, |before| chat.build(before, edit(before).map_err(Failure::Edit)?))?;
    chat.follow(host, &changed)?;
    Ok(changed)
}

fn apply(host: &mut impl Host, topic: Topic, scope: &str, edit: impl Fn(&Value) -> Result<Value, Failure>) -> Result<Changed, Failure> {
    let mut held = read(host, topic, scope)?;
    for _ in 0..TRIES {
        let next = edit(&held.body)?;
        if next == held.body {
            return Ok(Changed { version: held.version, body: held.body, published: false });
        }
        if topic == Topic::Settings {
            settings_allowed(host, &held.body, &next)?;
        }
        match host.publish(topic.name(), scope, &next, held.version) {
            Ok(version) => return Ok(Changed { version, body: next, published: true }),
            Err(OrgError::Stale(_)) => held = read(host, topic, scope)?,
            Err(error) => return Err(Failure::Org(error)),
        }
    }
    Err(Failure::Org(OrgError::Stale(held.version)))
}

/// Publishes `body` as it is, over `after`: an agent's whole document. A
/// grants document is built for the chat Claktory first ([`Chat`]).
pub fn put(host: &mut impl Host, topic: Topic, scope: &str, body: &Value, after: u64) -> Result<u64, Failure> {
    if topic == Topic::Settings {
        let held = read(host, topic, scope)?;
        settings_allowed(host, &held.body, body)?;
    }
    if topic != Topic::Grants {
        return host.publish(topic.name(), scope, body, after).map_err(Failure::Org);
    }
    let chat = Chat::of(host, scope)?;
    let held = read(host, topic, scope)?;
    let body = chat.build(&held.body, body.clone())?;
    let version = host.publish(topic.name(), scope, &body, after).map_err(Failure::Org)?;
    chat.follow(host, &Changed { version, body, published: true })?;
    Ok(version)
}

/// Claktory keeps every settings field the driver can't read as it is, so a
/// change to one would be dropped without a word: refuse it here instead,
/// naming the grant it needs.
fn settings_allowed(host: &mut impl Host, before: &Value, after: &Value) -> Result<(), Failure> {
    for piece in crate::topics::settings_change(before, after).map_err(Failure::Edit)? {
        for access in [crate::topics::Access::Write, crate::topics::Access::Read] {
            let permission = piece.permission(access);
            if !host.may(&permission) {
                return Err(Failure::Org(OrgError::NotGranted(permission)));
            }
        }
    }
    Ok(())
}

/// The scope a topic's document is kept under, for `place` (a Claktory's
/// endpoint) where the topic is per place.
pub fn scope(topic: Topic, place: Option<&str>, membership: &Membership) -> Result<String, String> {
    use crate::topics::Scoped;
    match topic.scoped() {
        Scoped::Everywhere => Ok("*".into()),
        Scoped::OrgClaktory => Ok(crate::doc::place(&membership.here)),
        Scoped::Place => match place {
            Some(place) => Ok(crate::doc::place(place)),
            None => Err(format!("Say which Claktory: {} is kept per Claktory.", topic.name())),
        },
    }
}
