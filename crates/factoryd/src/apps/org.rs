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
    /// Driven over a person's own connection (`Viewer::persons`), not one a
    /// program of the same user can open.
    pub(crate) persons_connection: bool,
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
        persons_connection: false,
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
                Driver {
                app: app.clone(),
                who: who.clone(),
                reads_only: true,
                surface: Some(surface.clone()),
                device: None,
                persons_connection: false,
            };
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
            given(&spec, OrgPiece::Devices, Access::Write)?;
            let decider = crate::org::requests::Decider { who: &driver.who, on: driver.device.clone() };
            decide_device(factory, &driver.who, &decide.id, decide.approve, &decider).await?;
            history(factory, &at, &driver, "decide-device", &decided_subject(&decide.id, decide.approve), &[DECIDE_DEVICE]);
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
        Ask::Pulled(asked) => {
            let driver = driver.ok_or(Refusal::NoDriver)?;
            org_only(&spec)?;
            pulled(factory, &spec, &at, &driver, &asked.topic, &asked.scope)
        }
        Ask::Release(_) => {
            let driver = driver.ok_or(Refusal::NoDriver)?;
            org_only(&spec)?;
            needs(factory, &spec, &at, &driver, OrgPiece::Updates, Access::Read)?;
            let latest = factory.lock().latest_release.version.clone();
            Ok(if latest.is_empty() { none() } else { Answer::Release(latest) })
        }
        Ask::Deploy(asked) => {
            let driver = writer(driver)?;
            org_only(&spec)?;
            needs(factory, &spec, &at, &driver, OrgPiece::Deploy, Access::Write)?;
            // A deploy lets a new Claktory into the organization (and the
            // chat Claktory's visitors are the admins): a person's
            // decision alone, made in a view on their own connection, never
            // an agent's, a tool's or a token's a program could hold.
            if !persons_own(factory, &driver) {
                return Err(Refusal::NotGranted("only a person deploys the organization's Claktories, from their device".to_owned()));
            }
            let role = match wire::OrgDeployRole::try_from(asked.role) {
                Ok(wire::OrgDeployRole::Member) => claktory_link::deploy::Deploys::Member,
                Ok(wire::OrgDeployRole::Chat) => claktory_link::deploy::Deploys::Chat,
                Err(_) => return Err(Refusal::Invalid("That isn't a kind of Claktory: member or chat.".to_owned())),
            };
            let id = crate::org::deploy::deploy(factory, &driver.who, &asked.name, &asked.size, &asked.host, role).map_err(|refused| {
                match refused {
                    crate::org::deploy::Refused::NotHere => Refusal::NotHere,
                    crate::org::deploy::Refused::Locked => Refusal::Locked,
                    crate::org::deploy::Refused::Invalid(why) => Refusal::Invalid(why),
                }
            })?;
            let role_name = crate::org::bootstrap::role_name(role);
            let subject = format!("{} ({role_name}) on {}", asked.name.trim(), asked.host);
            history(factory, &at, &driver, "deploy", &subject, &[Permission::Org(OrgPiece::Deploy, Access::Write)]);
            note(factory, &driver, &format!("org:deploy:{id}"), &format!("Deployed {} for the organization", asked.name.trim()));
            Ok(Answer::Deploying(id))
        }
        Ask::Deploys(_) => {
            let driver = driver.ok_or(Refusal::NoDriver)?;
            org_only(&spec)?;
            needs(factory, &spec, &at, &driver, OrgPiece::Deploy, Access::Read)?;
            use crate::org::deploy::State;
            let deploys = crate::org::deploy::deploys(factory)
                .into_iter()
                .map(|deploying| wire::OrgDeploying {
                    id: deploying.id,
                    name: deploying.name,
                    host: deploying.host,
                    role: match deploying.role {
                        claktory_link::deploy::Deploys::Member => wire::OrgDeployRole::Member,
                        claktory_link::deploy::Deploys::Chat => wire::OrgDeployRole::Chat,
                    }
                    .into(),
                    state: match deploying.state {
                        State::Asking => wire::OrgDeployState::Asking,
                        State::Started => wire::OrgDeployState::Started,
                        State::Joined => wire::OrgDeployState::Joined,
                        State::Failed => wire::OrgDeployState::Failed,
                    }
                    .into(),
                    why: deploying.why,
                    at: deploying.at,
                })
                .collect();
            Ok(Answer::Deploys(wire::OrgDeployList { deploys }))
        }
    }
}

/// What deciding on a waiting device needs, wherever it's decided.
const DECIDE_DEVICE: Permission = Permission::Org(OrgPiece::Devices, Access::Write);

fn decided_subject(device: &str, approve: bool) -> String {
    format!("{} {device}", if approve { "let in" } else { "turned away" })
}

/// A decision on the waiting device `device` (hex) by `who`: the one path
/// for the org app's decide-device and for Needs you's DecideOrgRequest,
/// with its one check that `who` holds org.devices.write here, made at the
/// time. Kept as dealt with for History, with where it was decided.
pub(crate) async fn decide_device(
    factory: &Arc<Factory>,
    who: &Principal,
    device: &str,
    approve: bool,
    decider: &crate::org::requests::Decider<'_>,
) -> Result<(), Refusal> {
    let here = crate::link::here(factory).ok_or_else(|| Refusal::Failed("This Claktory has no key yet.".to_owned()))?;
    if !crate::grants::holds(factory, who, DECIDE_DEVICE, &Place::Claktory(here)) {
        return Err(Refusal::NotGranted(DECIDE_DEVICE.name()));
    }
    let request = crate::org::requests::of_device(factory, device);
    crate::org::enroll::decide(factory, device, approve).await?;
    if let Some(request) = request {
        let outcome = if approve { crate::org::requests::Outcome::Allowed } else { crate::org::requests::Outcome::Denied };
        crate::org::requests::keep(factory, &request, outcome, decider);
    }
    Ok(())
}

impl Refusal {
    /// The error a person's request is answered with for it.
    pub(crate) fn answer(self) -> (v1::ErrorCode, String) {
        match self {
            Refusal::NotGranted(_) | Refusal::NoDriver => {
                let (code, text) = crate::grants::not_granted();
                (code, text.to_owned())
            }
            Refusal::Invalid(why) => (v1::ErrorCode::InvalidRequest, why),
            Refusal::Stale(_) => (v1::ErrorCode::InvalidRequest, "That changed meanwhile. Try again.".to_owned()),
            Refusal::NotHere => (v1::ErrorCode::InvalidRequest, "Only the organization's own Claktory does that.".to_owned()),
            Refusal::Locked => (v1::ErrorCode::VaultLocked, "The vault is locked.".to_owned()),
            Refusal::Failed(why) => (v1::ErrorCode::Internal, why),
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

/// The app's manifest was given `piece` (`[org] pieces`).
fn given(spec: &OrgSpec, piece: OrgPiece, access: Access) -> Result<(), Refusal> {
    if spec.pieces.contains(&piece) { Ok(()) } else { Err(Refusal::NotGranted(Permission::Org(piece, access).name())) }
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

/// Where each of the organization's Claktories stands with the latest
/// `topic` for `scope` (15): read as `read` reads it, and the directory's,
/// since it names the organization's Claktories.
fn pulled(factory: &Factory, spec: &OrgSpec, at: &Places, driver: &Driver, topic: &str, scope: &str) -> Result<Answer, Refusal> {
    let Answer::Document(_) = read(factory, spec, at, driver, topic, scope)? else { return Ok(none()) };
    needs(factory, spec, at, driver, OrgPiece::Deploy, Access::Read)?;
    let scope: Scope = scope.parse().map_err(|_| Refusal::Invalid(format!("\"{scope}\" isn't a scope.")))?;
    let found = feed::documents(factory).into_iter().find(|document| document.topic == topic && document.scope == scope);
    let Some(document) = found else { return Ok(none()) };
    let every = feed::EVERY.as_secs();
    let now = crate::transcript::now_ms() / 1000;
    let mut claktories: Vec<wire::OrgPulled> = feed::standing(factory, topic, &scope)
        .into_iter()
        .map(|standing| wire::OrgPulled {
            behind: is_behind(standing.holds, document.version, document.iat.max(standing.seen_at), now, every),
            claktory: standing.claktory,
            holds: standing.holds,
            seen_at: standing.seen_at,
        })
        .collect();
    claktories.sort_by(|a, b| a.claktory.cmp(&b.claktory));
    claktories.dedup_by(|a, b| a.claktory == b.claktory);
    Ok(Answer::Pulled(wire::OrgPulledList { current: document.version, signed_at: document.iat, every, claktories }))
}

/// A Claktory holding `holds` of a document at `current` is behind once a
/// whole pull interval (`every` seconds) has passed `since` (the later of
/// the document's signing and its last pull) and it still doesn't hold it:
/// one that's online is nudged and pulls within seconds, so it never shows.
fn is_behind(holds: u64, current: u64, since: i64, now: i64, every: u64) -> bool {
    holds < current && now.saturating_sub(since) > i64::try_from(every).unwrap_or(i64::MAX)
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
    if asked.topic == "grants" {
        let before = feed::documents(factory).into_iter().find(|document| document.topic == "grants" && document.scope == scope);
        let before = before.map(|document| records(&document.body)).unwrap_or_default();
        let after = records(&body);
        // What a person may do piece by piece is given only by a person,
        // in a view on their own connection: never an agent, even one with
        // the grant, nor a token a program of the same user could hold.
        if persons_pieces(&before) != persons_pieces(&after) && !persons_own(factory, driver) {
            return Err(Refusal::NotGranted("only a person changes what a person may do piece by piece, from their device".to_owned()));
        }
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

/// A person of the organization driving from a view on their own
/// connection (`Driver::persons_connection`).
fn persons_own(factory: &Factory, driver: &Driver) -> bool {
    let person = feed::membership(factory).is_some_and(|membership| feed::is_a_person(&driver.who, &membership.org));
    person && driver.device.is_some() && driver.persons_connection
}

fn records(body: &serde_json::Value) -> Vec<feed::GrantRecord> {
    serde_json::from_value::<feed::Grants>(body.clone()).map(|grants| grants.grants).unwrap_or_default()
}

/// The single permissions given to people of the organization, whoever
/// gave them and when.
fn persons_pieces(records: &[feed::GrantRecord]) -> std::collections::BTreeSet<(String, String, String)> {
    records
        .iter()
        .filter(|record| record.who.parse::<Principal>().is_ok_and(|who| of_the_organization(&who)))
        .filter_map(|record| Some((record.who.clone(), record.permission.clone()?, record.place.clone())))
        .collect()
}

/// A person of an organization: not a Claktory's own owner.
fn of_the_organization(who: &Principal) -> bool {
    matches!(who, Principal::Person { issuer: claktory_link::Issuer::Org(_), .. })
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

    #[test]
    fn a_claktory_is_behind_once_a_whole_pull_interval_passed_without_the_document() {
        let signed = 1_800_000_000;
        assert!(!is_behind(3, 4, signed, signed + 600, 600), "an interval to the second isn't past it");
        assert!(is_behind(3, 4, signed, signed + 601, 600));
        assert!(is_behind(0, 4, signed, signed + 601, 600), "never pulled: since the signing");
        assert!(!is_behind(4, 4, signed, signed + 10_000, 600), "holding it");
        assert!(!is_behind(5, 4, signed, signed + 10_000, 600), "holding more");
        // Pulled since the signing without it: counted from that pull.
        assert!(!is_behind(3, 4, signed + 500, signed + 1000, 600));
        assert!(is_behind(3, 4, signed + 500, signed + 1101, 600));
        assert!(!is_behind(3, 4, i64::MAX, 0, 600), "a clock behind a pull's time");
    }
}
