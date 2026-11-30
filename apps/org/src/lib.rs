//! Claktory's org app: the organization's admin panel, on its org
//! Claktory. It reads and publishes the organization's documents (who can
//! join, its people and their devices, its Claktories and who's in each,
//! their settings and updates) and decides waiting devices, all through
//! Claktory's `claktory:org` interface.
//!
//! The app holds no power of its own: factoryd checks every read and
//! publish against whoever drives the call (the agent calling a tool, the
//! person acting in a view), so an agent is refused exactly where a person
//! without the grant is. Nothing read through it is kept in the app's
//! store: each document is read again under the driver that shows it.
//!
//! The logic speaks to the host only through [`Host`], so it's tested
//! natively with a stand-in ([`tests`]); `wasm.rs` is the real host.

pub mod chat;
pub mod doc;
pub mod edit;
pub mod tools;
pub mod topics;
pub mod view;

#[cfg(test)]
mod tests;
#[cfg(target_arch = "wasm32")]
mod wasm;

use serde_json::Value;

/// The catalog its views are made of.
pub const CATALOG: &str = "https://claktory.com/a2ui/catalog/v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
}

/// What this Claktory is in its organization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Membership {
    /// The organization's key.
    pub org: String,
    pub role: Role,
    /// This Claktory's endpoint id.
    pub here: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Org,
    Member,
}

/// A document in force here.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub version: u64,
    pub body: Value,
}

/// A device waiting for an admin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingDevice {
    pub id: String,
    pub email: String,
    pub name: String,
    pub platform: String,
    /// When it asked, unix seconds.
    pub asked: u64,
    /// It signed in with a Google account other than the one pinned to
    /// `email`'s person: Claktory won't let it in as theirs, only turn it
    /// away.
    pub another_account: bool,
}

/// A document in force and where each of the organization's Claktories it's
/// for stands with it, as each said when it last pulled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pulled {
    pub current: u64,
    /// When the version in force was signed, unix seconds.
    pub signed_at: i64,
    /// How often a member pulls when nothing nudges it, seconds.
    pub every: u64,
    pub claktories: Vec<PulledClaktory>,
}

/// Where one Claktory stands with a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PulledClaktory {
    /// Its endpoint, as the directory lists it.
    pub claktory: String,
    /// The version it holds; 0 for none.
    pub holds: u64,
    /// When it last pulled, unix seconds; none if it never has.
    pub seen_at: Option<i64>,
    /// It doesn't hold the version in force, a whole pull interval after it
    /// could have.
    pub behind: bool,
}

/// Why the organization's interface refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrgError {
    /// The driver doesn't hold this permission.
    NotGranted(String),
    /// No one drives this call.
    NoDriver,
    /// Not the org Claktory, or not in an organization.
    NotHere,
    /// The vault is locked: nothing can be signed.
    Locked,
    /// The body breaks the topic's rules; says why.
    Invalid(String),
    /// Someone published since: the version in force now.
    Stale(u64),
    Failed(String),
}

/// What the app can ask of Claktory: its own store and views, and the
/// organization's documents.
pub trait Host {
    fn kv_get(&mut self, key: &str) -> Option<Vec<u8>>;
    fn kv_set(&mut self, key: &str, value: &[u8]) -> Result<(), String>;
    fn push_view(&mut self, surface: &str, message: &Value) -> Result<(), String>;
    /// Now, unix seconds.
    fn now(&mut self) -> u64;
    fn log(&mut self, level: Level, message: &str);

    fn membership(&mut self) -> Option<Membership>;
    /// Who drives this call: "person:…", "agent:…".
    fn driver(&mut self) -> Option<String>;
    fn may(&mut self, permission: &str) -> bool;
    fn read(&mut self, topic: &str, scope: &str) -> Result<Option<Document>, OrgError>;
    /// Publishes `body` if the version in force is still `after` (0: none).
    fn publish(&mut self, topic: &str, scope: &str, body: &Value, after: u64) -> Result<u64, OrgError>;
    fn waiting(&mut self) -> Result<Vec<WaitingDevice>, OrgError>;
    fn decide_device(&mut self, id: &str, approve: bool) -> Result<(), OrgError>;
    /// The org Claktory's own agents.
    fn agents(&mut self) -> Result<Vec<Agent>, OrgError>;
    /// The newest release the org Claktory's updater knows: "v0.1.40".
    fn release(&mut self) -> Result<Option<String>, OrgError>;
    /// Where each Claktory the latest `topic` for `scope` is for stands with
    /// it; none when no such document is in force.
    fn pulled(&mut self, topic: &str, scope: &str) -> Result<Option<Pulled>, OrgError>;
    /// Deploys a new Claktory on a host joined here, answering the deploy's
    /// id; factoryd checks who drives it.
    fn deploy(&mut self, name: &str, size: &str, host: &str, role: DeployRole) -> Result<String, OrgError>;
    /// The Claktories deployed from here, newest first.
    fn deploys(&mut self) -> Result<Vec<Deploying>, OrgError>;
}

/// What a deployed Claktory is to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeployRole {
    Member,
    /// The organization's chat Claktory, which hosts its groups.
    Chat,
}

/// Where a deploy is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeployState {
    Asking,
    Started,
    Joined,
    Failed,
}

/// A Claktory deployed from here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deploying {
    pub id: String,
    pub name: String,
    /// The host's computer id.
    pub host: String,
    pub role: DeployRole,
    pub state: DeployState,
    /// The host's words when it failed.
    pub why: String,
    /// When it was asked, unix seconds.
    pub at: i64,
}

/// One of the org Claktory's agents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub id: String,
    pub name: String,
    /// How grants name it.
    pub principal: String,
}

/// A tool's answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    pub text: String,
    pub data: Option<Value>,
    pub is_error: bool,
}

/// The app: the views open on it.
#[derive(Debug, Default)]
pub struct App {
    views: std::collections::BTreeMap<String, view::View>,
}

impl App {
    pub fn start(&mut self, _host: &mut impl Host) {}

    pub fn stop(&mut self, _host: &mut impl Host) {
        self.views.clear();
    }

    pub fn call(&mut self, host: &mut impl Host, tool: &str, args: &str) -> Output {
        tools::call(host, tool, args)
    }

    /// The person opened `view` as `surface`. It's drawn from the
    /// documents as they are, read as the person opening it.
    pub fn view_open(&mut self, host: &mut impl Host, view: &str, params: &str, surface: &str) -> Result<(), String> {
        if !view.is_empty() && view != view::MAIN {
            return Err(format!("The org app has no view \"{view}\"."));
        }
        let params: Value = serde_json::from_str(params).unwrap_or(Value::Null);
        let open = view::View::open(host, &params);
        self.views.insert(surface.to_owned(), open);
        let shown = self.show(host, surface);
        if shown.is_err() {
            self.views.remove(surface);
        }
        shown
    }

    pub fn view_closed(&mut self, _host: &mut impl Host, surface: &str) {
        self.views.remove(surface);
    }

    pub fn open_surfaces(&self) -> Vec<String> {
        self.views.keys().cloned().collect()
    }

    pub fn view_action(&mut self, host: &mut impl Host, surface: &str, message: &str) {
        let Ok(message) = serde_json::from_str::<Value>(message) else { return };
        let Some(action) = message.get("action") else {
            host.log(Level::Warn, &format!("{surface}: {message}"));
            return;
        };
        let Some(open) = self.views.get_mut(surface) else { return };
        let name = action["name"].as_str().unwrap_or_default();
        view::act(host, open, name, &action["context"]);
        self.redraw(host, surface);
    }

    /// A document changed: `surface` reads again, as its person.
    pub fn on_document(&mut self, host: &mut impl Host, surface: &str, _topic: &str, _scope: &str, _version: u64) {
        self.redraw(host, surface);
    }

    fn redraw(&mut self, host: &mut impl Host, surface: &str) {
        if let Err(why) = self.show(host, surface) {
            host.log(Level::Warn, &format!("Couldn't update {surface}: {why}"));
            self.views.remove(surface);
        }
    }

    fn show(&mut self, host: &mut impl Host, surface: &str) -> Result<(), String> {
        let Some(open) = self.views.get_mut(surface) else { return Ok(()) };
        view::show(host, surface, open)
    }
}
