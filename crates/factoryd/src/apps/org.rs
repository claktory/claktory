//! Apps that hold a role in their organization: the org app on the org
//! Claktory and the member app on each member (manifest `[org]`, Claktory's
//! own tier only). Such an app reaches the organization's documents through
//! the claktory:org imports, and every use is checked here against the
//! grants of whoever drives the call it's made in, never the app's own.
//!
//! factoryd hands the host a token for each call it drives (`drive`) and
//! keeps the driver against it until the call is answered, however it
//! ends; the app never sees the token, and can't name a driver itself.
//!
//! | Call | Driver |
//! |---|---|
//! | an agent's tool | the agent |
//! | an action in a view | the person whose device sent it |
//! | opening a view, a document changing | the person the surface belongs to, reading only |
//! | start, stop, timers, closing a view | no one |
//!
//! In order, before anything is read or signed: a driver that may write
//! when it writes; the piece is the app's (`[org] pieces`) and the driver
//! holds its permission where the app runs.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use claktory_link::document::Scope;
use claktory_link::{Place, Principal};
use factory_protocol::apps::{self as wire, OrgErrorKind, org_answer::Answer, org_ask::Ask};
use factory_protocol::v1;

use super::bundle::{OrgRole, OrgSpec};
use crate::factory::Factory;
use crate::feed::{self, Publisher, Refused, Role};
use crate::grants::{Access, OrgPiece, Permission};

/// Who drives one call of an app that holds a role.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Driver {
    pub(crate) app: String,
    pub(crate) who: Principal,
    /// Opening a view or a document changing: reads only, so a write always
    /// takes an action.
    pub(crate) reads_only: bool,
    /// The surface a document changed for: its pushes go there alone.
    pub(crate) surface: Option<String>,
    /// The device a person drives it from, for its Device activity.
    pub(crate) device: Option<(String, String)>,
}

/// The drivers of the calls running now, by token.
#[derive(Default)]
pub(crate) struct Drivers {
    next: AtomicU64,
    driving: Mutex<HashMap<u64, Driver>>,
    /// The version of each document in force (by topic and scope) the
    /// surfaces last heard of; None until they're first read.
    heard: Mutex<Option<HashMap<(String, String), u64>>>,
}

impl Drivers {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Driver>> {
        self.driving.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// A call's driver, kept while it's held: forgotten once the call is
/// answered, fails or times out (dropped).
pub(crate) struct Driven {
    factory: Weak<Factory>,
    pub(crate) token: u64,
}

impl Drop for Driven {
    fn drop(&mut self) {
        if let Some(factory) = self.factory.upgrade() {
            factory.apps.drivers.lock().remove(&self.token);
        }
    }
}

/// Keeps `driver` for a call about to be sent: its token, until dropped.
pub(crate) fn drive(factory: &Arc<Factory>, driver: Driver) -> Driven {
    let token = factory.apps.drivers.next.fetch_add(1, Ordering::Relaxed) + 1;
    factory.apps.drivers.lock().insert(token, driver);
    Driven { factory: Arc::downgrade(factory), token }
}

/// The driver of the call `token` names, if it runs now; 0 is no one.
pub(crate) fn driver(factory: &Factory, token: u64) -> Option<Driver> {
    if token == 0 {
        return None;
    }
    factory.apps.drivers.lock().get(&token).cloned()
}

/// The role `app` holds, if any.
pub(crate) fn role_of(factory: &Factory, app: &str) -> Option<OrgSpec> {
    factory.apps.manifest(app).and_then(|manifest| manifest.org.clone())
}

/// The installed apps that hold a role, by id.
pub(crate) fn roles(factory: &Factory) -> Vec<(String, OrgRole)> {
    let state = factory.apps.state();
    state.manifests.values().filter_map(|manifest| Some((manifest.id.clone(), manifest.org.as_ref()?.role))).collect()
}

/// An agent calling a tool of an app that holds a role.
pub(crate) fn agent(factory: &Factory, app: &str, agent: &str) -> Option<Driver> {
    let here = crate::link::here(factory)?;
    Some(Driver {
        app: app.to_owned(),
        who: Principal::Agent { id: agent.to_owned(), claktory: here },
        reads_only: false,
        surface: None,
        device: None,
    })
}

/// The documents in force changed: each open surface of an app that holds
/// a role hears of each changed one its person may read (on-document),
/// driven by that person, for reads only.
pub(crate) fn documents_changed(factory: &Arc<Factory>, documents: &[claktory_link::document::Document]) {
    let now: HashMap<(String, String), u64> =
        documents.iter().map(|document| ((document.topic.clone(), document.scope.to_string()), document.version)).collect();
    let changed: Vec<(String, String, u64)> = {
        let mut heard = factory.apps.drivers.heard.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let changed = match heard.as_ref() {
            None => Vec::new(),
            Some(before) => now
                .iter()
                .filter(|(key, version)| before.get(*key) != Some(*version))
                .map(|((topic, scope), version)| (topic.clone(), scope.clone(), *version))
                .collect(),
        };
        *heard = Some(now);
        changed
    };
    if changed.is_empty() {
        return;
    }
    for (app, surface, who) in super::surfaces::owned(factory) {
        let (Some(spec), Ok(at)) = (role_of(factory, &app), Places::of(factory, &app)) else { continue };
        let Some(host) = super::surfaces::host_of(factory, &app) else { continue };
        for (topic, scope, version) in &changed {
            let driver =
                Driver { app: app.clone(), who: who.clone(), reads_only: true, surface: Some(surface.clone()), device: None };
            if read(factory, &spec, &at, &driver, topic, scope).is_err() {
                continue;
            }
            let driven = drive(factory, driver);
            let ask = wire::OnDocument {
                app_id: app.clone(),
                surface: surface.clone(),
                topic: topic.clone(),
                scope: scope.clone(),
                version: *version,
                driven: driven.token,
            };
            let host = host.clone();
            tokio::spawn(async move {
                let answer = super::done_of(host.ask(wire::frame::Body::OnDocument(ask), super::CALL_DEADLINE).await);
                drop(driven);
                if let Err(problem) = answer {
                    tracing::info!(%problem, "an app didn't take a document's change");
                }
            });
        }
    }
}

/// Why an import was refused: its kind, and the words with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    NotGranted(String),
    NoDriver,
    NotHere,
    Locked,
    Invalid(String),
    Stale(u64),
    Failed(String),
}

impl From<Refused> for Refusal {
    fn from(refused: Refused) -> Refusal {
        match refused {
            Refused::NotHere => Refusal::NotHere,
            Refused::Locked => Refusal::Locked,
            Refused::Invalid(why) => Refusal::Invalid(why),
            Refused::Stale(version) => Refusal::Stale(version),
            Refused::NotGranted(why) => Refusal::NotGranted(why),
            Refused::Failed(why) => Refusal::Failed(why),
        }
    }
}

fn wire_error(refusal: Refusal) -> wire::OrgError {
    let (kind, text, stale) = match refusal {
        Refusal::NotGranted(why) => (OrgErrorKind::NotGranted, why, 0),
        Refusal::NoDriver => (OrgErrorKind::NoDriver, String::new(), 0),
        Refusal::NotHere => (OrgErrorKind::NotHere, String::new(), 0),
        Refusal::Locked => (OrgErrorKind::Locked, String::new(), 0),
        Refusal::Invalid(why) => (OrgErrorKind::Invalid, why, 0),
        Refusal::Stale(version) => (OrgErrorKind::Stale, String::new(), version),
        Refusal::Failed(why) => (OrgErrorKind::Failed, why, 0),
    };
    wire::OrgError { kind: kind.into(), text, stale }
}

/// The answer to an app's OrgAsk.
pub(crate) async fn answer(factory: &Arc<Factory>, asked: wire::OrgAsk) -> wire::OrgAnswer {
    let answer = match answered(factory, asked).await {
        Ok(answer) => answer,
        Err(refusal) => Answer::Error(wire_error(refusal)),
    };
    wire::OrgAnswer { answer: Some(answer) }
}

fn none() -> Answer {
    Answer::None(wire::OrgNothing {})
}

async fn answered(factory: &Arc<Factory>, asked: wire::OrgAsk) -> Result<Answer, Refusal> {
    let Some(spec) = role_of(factory, &asked.app_id) else {
        return Err(Refusal::Failed("This app holds no role in an organization.".to_owned()));
    };
    let driver = driver(factory, asked.driven).filter(|driver| driver.app == asked.app_id);
    let ask = asked.ask.ok_or_else(|| Refusal::Failed("Nothing was asked.".to_owned()))?;
    let at = Places::of(factory, &asked.app_id)?;
    match ask {
        Ask::Membership(_) => Ok(feed::membership(factory).map_or_else(none, |membership| {
            Answer::Belonging(wire::OrgBelonging {
                org: membership.org.b64(),
                role: match membership.role {
                    Role::Org => "org",
                    Role::Member => "member",
                }
                .to_owned(),
                here: at.here.hex(),
            })
        })),
        Ask::Driver(_) => Ok(driver.map_or_else(none, |driver| Answer::Driver(driver.who.to_string()))),
        Ask::May(name) => {
            let may = match (&driver, Permission::named(&name)) {
                (Some(driver), Some(permission)) => holds(factory, &at, driver, permission),
                _ => false,
            };
            Ok(Answer::May(may))
        }
        Ask::Read(read) => {
            let driver = driver.ok_or(Refusal::NoDriver)?;
            self::read(factory, &spec, &at, &driver, &read.topic, &read.scope)
        }
        Ask::Publish(publish) => {
            let driver = writer(driver)?;
            let version = self::publish(factory, &spec, &at, &driver, publish)?;
            Ok(Answer::Published(version))
        }
        Ask::Waiting(_) => {
            let driver = driver.ok_or(Refusal::NoDriver)?;
            org_only(&spec)?;
            needs(factory, &spec, &at, &driver, OrgPiece::Devices, Access::Read)?;
            let devices = crate::org::enroll::waiting(factory)
                .into_iter()
                .map(|waiting| wire::OrgWaitingDevice {
                    id: waiting.device,
                    email: waiting.email,
                    name: waiting.name,
                    platform: waiting.platform,
                    asked: u64::try_from(waiting.at).unwrap_or(0),
                    another_account: waiting.another_account,
                })
                .collect();
            Ok(Answer::Waiting(wire::OrgWaitingList { devices }))
        }
        Ask::DecideDevice(decide) => {
            let driver = writer(driver)?;
            org_only(&spec)?;
            needs(factory, &spec, &at, &driver, OrgPiece::Devices, Access::Write)?;
            crate::org::enroll::decide(factory, &decide.id, decide.approve).await?;
            let subject = format!("{} {}", if decide.approve { "let in" } else { "turned away" }, decide.id);
            history(factory, &at, &driver, "decide-device", &subject, &[Permission::Org(OrgPiece::Devices, Access::Write)]);
            let what = if decide.approve { "Let in" } else { "Turned away" };
            note(factory, &driver, &format!("org:device:{}", decide.id), &format!("{what} a device waiting for the organization"));
            Ok(Answer::Decided(wire::OrgNothing {}))
        }
        Ask::Agents(_) => {
            let driver = driver.ok_or(Refusal::NoDriver)?;
            org_only(&spec)?;
            needs(factory, &spec, &at, &driver, OrgPiece::Grants, Access::Read)?;
            let agents = factory
                .lock()
                .config
                .agents
                .iter()
                .map(|agent| wire::OrgAgent {
                    id: agent.id.clone(),
                    name: agent.name.clone(),
                    principal: Principal::Agent { id: agent.id.clone(), claktory: at.here }.to_string(),
                })
                .collect();
            Ok(Answer::Agents(wire::OrgAgentList { agents }))
        }
        Ask::Door(_) => {
            let driver = driver.ok_or(Refusal::NoDriver)?;
            org_only(&spec)?;
            needs(factory, &spec, &at, &driver, OrgPiece::Door, Access::Read)?;
            Ok(Answer::Door(door(crate::org::door::state(factory))))
        }
        Ask::SetDoorGrant(grant) => {
            let driver = writer(driver)?;
            org_only(&spec)?;
            needs(factory, &spec, &at, &driver, OrgPiece::Door, Access::Write)?;
            // Where the organization's door sends its lists and its claim
            // is a person's decision, whatever an agent was given (09 §4).
            if !feed::membership(factory).is_some_and(|membership| feed::is_a_person(&driver.who, &membership.org)) {
                return Err(Refusal::NotGranted("only a person gives the door a new grant".to_owned()));
            }
            let grant: crate::org::door::Grant =
                serde_json::from_str(&grant).map_err(|_| Refusal::Invalid("This isn't a door grant.".to_owned()))?;
            crate::org::door::set_grant(factory, &grant).map_err(Refusal::Invalid)?;
            history(factory, &at, &driver, "set-door-grant", "", &[Permission::Org(OrgPiece::Door, Access::Write)]);
            note(factory, &driver, "org:door", "Gave the organization's door a new grant");
            tracing::info!(app = %driver.app, driver = %driver.who, "the organization's door has a new grant");
            Ok(Answer::DoorSet(wire::OrgNothing {}))
        }
        Ask::Release(_) => {
            let driver = driver.ok_or(Refusal::NoDriver)?;
            org_only(&spec)?;
            needs(factory, &spec, &at, &driver, OrgPiece::Updates, Access::Read)?;
            let latest = factory.lock().latest_release.version.clone();
            Ok(if latest.is_empty() { none() } else { Answer::Release(latest) })
        }
    }
}

/// The door's state, as an app reads it: never its claim.
fn door(state: crate::org::door::DoorState) -> wire::OrgDoor {
    use crate::org::door::DoorState;
    use wire::OrgDoorPhase as Phase;
    let (phase, accepted, notices, at) = match state {
        DoorState::None => (Phase::None, 0, Vec::new(), 0),
        DoorState::Claiming => (Phase::Claiming, 0, Vec::new(), 0),
        DoorState::Open { accepted, notices, at } => (Phase::Open, accepted, notices, at.unwrap_or(0)),
        DoorState::Claimed { at } => (Phase::Claimed, 0, Vec::new(), at),
        // The app's contract has no expired phase yet: not set up, which
        // it is until a new door grant.
        DoorState::Expired { .. } => (Phase::None, 0, Vec::new(), 0),
    };
    wire::OrgDoor { phase: phase.into(), accepted, notices, at }
}

/// Where an app's permissions are checked: this Claktory, and the app.
struct Places {
    here: claktory_link::Key,
    app: String,
}

impl Places {
    fn of(factory: &Factory, app: &str) -> Result<Places, Refusal> {
        let here = crate::link::here(factory).ok_or_else(|| Refusal::Failed("This Claktory has no key yet.".to_owned()))?;
        Ok(Places { here, app: app.to_owned() })
    }

    /// The organization's pieces are checked on this Claktory, where the
    /// org app runs; the member app's own permissions on the app.
    fn of_permission(&self, permission: Permission) -> Place {
        match permission {
            Permission::MemberAppRead | Permission::MemberAppWrite => {
                Place::App { claktory: self.here, app: self.app.clone(), piece: None }
            }
            _ => Place::Claktory(self.here),
        }
    }
}

fn holds(factory: &Factory, at: &Places, driver: &Driver, permission: Permission) -> bool {
    crate::grants::holds(factory, &driver.who, permission, &at.of_permission(permission))
}

/// A driver that may write: one there is, that drives more than reads.
fn writer(driver: Option<Driver>) -> Result<Driver, Refusal> {
    let driver = driver.ok_or(Refusal::NoDriver)?;
    if driver.reads_only {
        return Err(Refusal::NoDriver);
    }
    Ok(driver)
}

fn org_only(spec: &OrgSpec) -> Result<(), Refusal> {
    if spec.role == OrgRole::Org { Ok(()) } else { Err(Refusal::NotHere) }
}

/// The app was given `piece`, and the driver holds its `access` here.
fn needs(factory: &Factory, spec: &OrgSpec, at: &Places, driver: &Driver, piece: OrgPiece, access: Access) -> Result<(), Refusal> {
    let permission = Permission::Org(piece, access);
    if !spec.pieces.contains(&piece) || !holds(factory, at, driver, permission) {
        return Err(Refusal::NotGranted(permission.name()));
    }
    Ok(())
}

/// The piece a topic is, but for `settings`, which is a piece per field.
fn piece_of(topic: &str) -> Option<OrgPiece> {
    Some(match topic {
        "people" => OrgPiece::People,
        "grants" => OrgPiece::Grants,
        "admission" => OrgPiece::Admission,
        "directory" => OrgPiece::Deploy,
        "update" => OrgPiece::Updates,
        _ => return None,
    })
}

/// The piece a field of `settings` is.
fn setting_piece(field: &str) -> Option<OrgPiece> {
    Some(match field {
        "pipes" | "outside" => OrgPiece::Pipes,
        "providers" => OrgPiece::Providers,
        "up" => OrgPiece::Usage,
        "devices" => OrgPiece::Devices,
        _ => return None,
    })
}

const SETTINGS: &str = "settings";

fn read(factory: &Factory, spec: &OrgSpec, at: &Places, driver: &Driver, topic: &str, scope: &str) -> Result<Answer, Refusal> {
    let scope: Scope = scope.parse().map_err(|_| Refusal::Invalid(format!("\"{scope}\" isn't a scope.")))?;
    let readable: Box<dyn Fn(&str) -> bool> = match spec.role {
        OrgRole::Member => {
            if !holds(factory, at, driver, Permission::MemberAppRead) {
                return Err(Refusal::NotGranted(Permission::MemberAppRead.name()));
            }
            Box::new(|_| true)
        }
        OrgRole::Org if topic == SETTINGS => {
            let may = |field: &str| {
                setting_piece(field).is_some_and(|piece| needs(factory, spec, at, driver, piece, Access::Read).is_ok())
            };
            if !["pipes", "providers", "up", "devices"].iter().any(|field| may(field)) {
                return Err(Refusal::NotGranted(Permission::Org(OrgPiece::Pipes, Access::Read).name()));
            }
            Box::new(may)
        }
        OrgRole::Org => {
            let piece = piece_of(topic).ok_or_else(|| Refusal::Invalid(format!("\"{topic}\" isn't one of the organization's topics.")))?;
            needs(factory, spec, at, driver, piece, Access::Read)?;
            Box::new(|_| true)
        }
    };
    let found = feed::documents(factory).into_iter().find(|document| document.topic == topic && document.scope == scope);
    let Some(document) = found else { return Ok(none()) };
    let mut body = document.body;
    if spec.role == OrgRole::Org
        && topic == SETTINGS
        && let serde_json::Value::Object(fields) = &mut body
    {
        fields.retain(|field, _| readable(field));
    }
    Ok(Answer::Document(wire::OrgDocument { version: document.version, body: body.to_string() }))
}

fn publish(factory: &Arc<Factory>, spec: &OrgSpec, at: &Places, driver: &Driver, asked: wire::OrgPublish) -> Result<u64, Refusal> {
    let mut used = Vec::new();
    org_only(spec)?;
    let scope: Scope = asked.scope.parse().map_err(|_| Refusal::Invalid(format!("\"{}\" isn't a scope.", asked.scope)))?;
    let mut body: serde_json::Value =
        serde_json::from_str(&asked.body).map_err(|_| Refusal::Invalid("The body isn't JSON.".to_owned()))?;
    if asked.topic == SETTINGS {
        let before = feed::documents(factory)
            .into_iter()
            .find(|document| document.topic == SETTINGS && document.scope == scope)
            .map(|document| document.body)
            .unwrap_or(serde_json::Value::Null);
        let readable = |field: &str| setting_piece(field).is_some_and(|piece| needs(factory, spec, at, driver, piece, Access::Read).is_ok());
        keep_unseen(&before, &mut body, readable)?;
        for field in changed_fields(&before, &body) {
            let piece = setting_piece(&field).ok_or_else(|| Refusal::Invalid(format!("Settings have no \"{field}\".")))?;
            needs(factory, spec, at, driver, piece, Access::Write)?;
            used.push(Permission::Org(piece, Access::Write));
        }
    } else {
        let piece = piece_of(&asked.topic)
            .ok_or_else(|| Refusal::Invalid(format!("\"{}\" isn't one of the organization's topics.", asked.topic)))?;
        needs(factory, spec, at, driver, piece, Access::Write)?;
        used.push(Permission::Org(piece, Access::Write));
    }
    let subject = format!("{} {}", asked.topic, scope);
    let version = feed::publish_by(factory, &publisher(driver), &asked.topic, scope, body, Some(asked.after))?;
    history(factory, at, driver, "publish", &format!("{subject} v{version}"), &used);
    note(factory, driver, &format!("org:publish:{}", asked.topic), &format!("Published the organization's {} (version {version})", asked.topic));
    tracing::info!(app = %driver.app, driver = %driver.who, topic = %asked.topic, version, "the organization published a document");
    Ok(version)
}

/// What a driver can't read it can't change: each field of `settings`
/// (a piece's) that `readable` says no to is taken from `before`, the
/// document in force, whatever `body` says of it, present, different or
/// missing.
fn keep_unseen(before: &serde_json::Value, body: &mut serde_json::Value, readable: impl Fn(&str) -> bool) -> Result<(), Refusal> {
    let serde_json::Value::Object(fields) = body else { return Err(Refusal::Invalid("Settings are a set of fields.".to_owned())) };
    let empty = serde_json::Map::new();
    let before = before.as_object().unwrap_or(&empty);
    let unseen: Vec<String> =
        fields.keys().chain(before.keys()).filter(|field| setting_piece(field).is_some() && !readable(field)).cloned().collect();
    for field in unseen {
        match before.get(&field) {
            Some(kept) => fields.insert(field, kept.clone()),
            None => fields.remove(&field),
        };
    }
    Ok(())
}

/// The top-level fields of `after` that differ from `before`'s, either way.
fn changed_fields(before: &serde_json::Value, after: &serde_json::Value) -> Vec<String> {
    let empty = serde_json::Map::new();
    let before = before.as_object().unwrap_or(&empty);
    let after = after.as_object().unwrap_or(&empty);
    let mut fields: Vec<String> =
        before.keys().chain(after.keys()).filter(|field| before.get(*field) != after.get(*field)).cloned().collect();
    fields.sort();
    fields.dedup();
    fields
}

fn publisher(driver: &Driver) -> Publisher {
    Publisher::Driver(driver.who.clone())
}

/// An agent's write kept for good with who gave it the grants it used
/// (`org::history`); a person's goes in their Device activity (`note`).
fn history(factory: &Factory, at: &Places, driver: &Driver, what: &str, subject: &str, used: &[Permission]) {
    let place = used.first().map_or(Place::Claktory(at.here), |permission| at.of_permission(*permission));
    crate::org::history::record(factory, &driver.who, &driver.app, what, subject, used, &place);
}

/// A row of the person's Device activity for what they did through the
/// org app; an agent's shows in its own conversation, as its tool call.
fn note(factory: &Factory, driver: &Driver, key: &str, text: &str) {
    let Some((device, name)) = &driver.device else { return };
    let entry = crate::activity::Entry::new(key.to_owned(), text.to_owned());
    let actor = crate::activity::Actor { device_id: crate::activity::device_id(device), device_name: name.clone(), session_id: 0 };
    crate::activity::record(factory, &actor, &entry, v1::ActivityOutcome::Done);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_setting_the_driver_cant_read_is_kept_as_in_force_whatever_the_body_says() {
        let before = json!({"pipes": {"allow": false}, "providers": ["anthropic"], "up": 5});
        let only_pipes = |field: &str| field == "pipes";
        let mut missing = json!({"pipes": {"allow": true}});
        keep_unseen(&before, &mut missing, only_pipes).unwrap();
        assert_eq!(missing, json!({"pipes": {"allow": true}, "providers": ["anthropic"], "up": 5}));
        assert_eq!(changed_fields(&before, &missing), ["pipes"]);
        let mut different = json!({"pipes": {"allow": false}, "providers": [], "up": null, "devices": {"max": 9}});
        keep_unseen(&before, &mut different, only_pipes).unwrap();
        assert_eq!(different, before, "changed, removed or added, unseen fields stay as they are");
        let mut removed = json!({"providers": ["anthropic"], "up": 5});
        keep_unseen(&before, &mut removed, only_pipes).unwrap();
        assert_eq!(changed_fields(&before, &removed), ["pipes"], "what it may read, it may take out");
        assert!(keep_unseen(&before, &mut json!(["pipes"]), only_pipes).is_err());
    }

    #[test]
    fn publishing_settings_needs_the_write_of_each_field_it_changes_and_no_other() {
        let before = json!({"pipes": {"allow": false}, "providers": ["anthropic"], "up": 5});
        let after = json!({"pipes": {"allow": true}, "providers": ["anthropic"], "devices": {"max": 3}});
        assert_eq!(changed_fields(&before, &after), ["devices", "pipes", "up"]);
        assert!(changed_fields(&before, &before).is_empty());
        assert_eq!(changed_fields(&serde_json::Value::Null, &json!({"outside": true})), ["outside"]);
    }
}
