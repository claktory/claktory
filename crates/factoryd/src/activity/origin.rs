//! Where an agent's work came from: the device whose person message started
//! its run, carried along what that run does next. An agent's message
//! takes its sender's run's origin, with the sender added to `via`; a
//! monitor or a background task made in a run keeps the run's origin, and
//! so does what it brings back. A run started by anything else (an event, a
//! monitor or another agent with no device behind it) has none. A newer
//! person message gives the run its device.
//!
//! What an agent changes through its tools, in a run with an origin, is a
//! row on that device's log: "Rivet gave the secret AWS to Mista", asked
//! from Matt's iPad, via the agents it passed through. Changes an agent
//! makes by editing the settings file go through no tool, so they aren't
//! traced.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Actor, Entry, Place};
use crate::factory::Factory;
use factory_protocol::v1::{self, ActivityPlaceKind as Kind};

/// The columns that carry an origin: a message's, a run's, a background
/// task's and a monitor's (JSON, NULL for none).
pub(crate) const SCHEMA: &str = "
ALTER TABLE messages ADD COLUMN origin TEXT;
ALTER TABLE runs ADD COLUMN origin TEXT;
ALTER TABLE tasks ADD COLUMN origin TEXT;
ALTER TABLE monitors ADD COLUMN origin TEXT;
";

/// The device a run's work was asked from, and the agents it passed
/// through on the way, by their names then, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Origin {
    pub device_id: String,
    pub device_name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub via: Vec<String>,
}

impl Origin {
    /// A person message's, from the device of the connection it came on.
    pub(crate) fn of(actor: &Actor) -> Origin {
        Origin { device_id: actor.device_id.clone(), device_name: actor.device_name.clone(), via: Vec::new() }
    }

    /// Passed on by `agent` (its name), to an agent it messaged.
    pub(crate) fn via(&self, agent: &str) -> Origin {
        let mut passed = self.clone();
        passed.via.push(agent.to_owned());
        passed
    }

    pub(crate) fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// A stored origin; None for none, or one this version can't read.
    pub(crate) fn from_json(text: Option<&str>) -> Option<Origin> {
        text.and_then(|text| serde_json::from_str(text).ok())
    }
}

/// A monitor's origin, for its fires.
pub(crate) fn of_monitor(factory: &Factory, agent: &str, id: u32) -> Option<Origin> {
    let stored: Option<Option<String>> = factory
        .store
        .db()
        .query_row("SELECT origin FROM monitors WHERE agent = ?1 AND id = ?2", rusqlite::params![agent, id], |row| row.get(0))
        .ok();
    Origin::from_json(stored.flatten().as_deref())
}

/// New monitors keep the origin of the run that made them.
pub(crate) fn set_monitors(factory: &Factory, agent: &str, ids: &[u32], origin: Option<&Origin>) {
    let Some(origin) = origin else { return };
    let db = factory.store.db();
    for id in ids {
        if let Err(error) =
            db.execute("UPDATE monitors SET origin = ?3 WHERE agent = ?1 AND id = ?2", rusqlite::params![agent, id, origin.to_json()])
        {
            tracing::error!(%error, agent, id, "couldn't keep a monitor's origin");
        }
    }
}

/// The origin of `agent`'s run now, if it has one.
pub(crate) fn of_run(factory: &Factory, agent: &str) -> Option<Origin> {
    factory.lock().agents.get(agent).and_then(|runtime| runtime.origin.clone())
}

/// The tools whose calls are rows when their run has an origin.
fn traced(tool: &str) -> bool {
    matches!(
        tool,
        "secrets_grant"
            | "secrets_revoke"
            | "devices_add"
            | "devices_remove"
            | "apps_set_access"
            | "apps_set_running"
            | "models_set"
            | "agents_stop"
            | "settings"
            | "pipes_sender"
    )
}

/// The name a tool call's own arguments give a thing, as given.
fn text(args: &Value, key: &str) -> String {
    match &args[key] {
        Value::String(text) => text.clone(),
        Value::Array(items) => {
            let names: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
            super::describe::listed(&names)
        }
        _ => String::new(),
    }
}

/// The agent named in a call (an id or a name), by its name now.
fn agent_named(factory: &Factory, given: &str) -> String {
    let inner = factory.lock();
    inner
        .config
        .agents
        .iter()
        .find(|agent| agent.id == given || agent.name == given)
        .map_or_else(|| given.to_owned(), |agent| agent.name.clone())
}

/// A tool call's row: `actor` (an agent's name) did what its arguments say.
/// Names only, never a value: a setting's name, not what it was set to.
pub(crate) fn describe(factory: &Factory, actor: &str, tool: &str, args: &Value) -> Option<Entry> {
    let agent_place = |id: &str| Place::new(Kind::Conversation, id);
    let entry = match tool {
        "secrets_grant" if !text(args, "request").is_empty() => {
            Entry::new(format!("agent-secret-request:{actor}"), format!("{actor} answered a request for a secret")).bold([actor])
        }
        "secrets_grant" | "secrets_revoke" => {
            let secret = text(args, "secret");
            let agents: Vec<String> = match &args["agents"] {
                Value::Array(items) => items.iter().filter_map(Value::as_str).map(|agent| agent_named(factory, agent)).collect(),
                Value::String(agent) => vec![agent_named(factory, agent)],
                _ => Vec::new(),
            };
            let to = super::describe::listed(&agents.iter().map(String::as_str).collect::<Vec<_>>());
            let line = if tool == "secrets_grant" {
                format!("{actor} gave the secret {secret} to {to}")
            } else {
                format!("{actor} took the secret {secret} from {to}")
            };
            let mut bold = vec![actor.to_owned(), secret.clone()];
            bold.extend(agents);
            Entry::new(format!("agent-{tool}:{actor}:{secret}:{to}"), line).bold(bold).at(Place::new(Kind::Secret, &secret))
        }
        "devices_add" => {
            let name = text(args, "name");
            Entry::new(format!("agent-device-add:{actor}"), format!("{actor} made a code to add a device, {name}"))
                .bold([actor.to_owned(), name])
                .at(Place::new(Kind::Settings, "devices"))
        }
        "devices_remove" => {
            let device = text(args, "device");
            Entry::new(format!("agent-device-remove:{actor}:{device}"), format!("{actor} removed the device {device}"))
                .bold([actor.to_owned(), device])
                .at(Place::new(Kind::Settings, "devices"))
        }
        "apps_set_access" => {
            let app = text(args, "app");
            Entry::new(format!("agent-app-access:{actor}:{app}"), format!("{actor} changed what the app {app} reads and who uses it"))
                .bold([actor.to_owned(), app.clone()])
                .at(Place::new(Kind::App, &app))
        }
        "apps_set_running" => {
            let app = text(args, "app");
            let line = if args["running"].as_bool() == Some(true) {
                format!("{actor} started the app {app}")
            } else {
                format!("{actor} stopped the app {app}")
            };
            Entry::new(format!("agent-app-running:{actor}:{app}"), line)
                .bold([actor.to_owned(), app.clone()])
                .at(Place::new(Kind::App, &app))
        }
        "models_set" => {
            let given = text(args, "agent");
            let agent = agent_named(factory, &given);
            let mut changed = Vec::new();
            if args.get("model").is_some_and(|model| !model.is_null()) {
                changed.push("model");
            }
            if args.get("effort").is_some_and(|effort| !effort.is_null()) {
                changed.push("effort");
            }
            let what = if changed.is_empty() { "model".to_owned() } else { super::describe::listed(&changed) };
            Entry::new(format!("agent-models-set:{actor}:{agent}:{what}"), format!("{actor} changed {agent}'s {what}"))
                .bold([actor.to_owned(), agent])
                .at(Place::new(Kind::AgentSettings, &given))
        }
        "agents_stop" => {
            let given = text(args, "agent");
            let agent = agent_named(factory, &given);
            Entry::new(format!("agent-stop:{actor}:{agent}"), format!("{actor} stopped {agent}"))
                .bold([actor.to_owned(), agent])
                .at(agent_place(&given))
        }
        "settings" => {
            let mut names: Vec<String> = args
                .as_object()
                .map(|fields| fields.keys().filter(|name| *name != "reason").map(|name| name.replace('_', " ")).collect())
                .unwrap_or_default();
            names.sort_unstable();
            let what = super::describe::listed(&names.iter().map(String::as_str).collect::<Vec<_>>());
            Entry::new(format!("agent-settings:{actor}:{what}"), format!("{actor} changed settings: {what}"))
                .bold([actor])
                .at(Place::new(Kind::Settings, "general"))
        }
        "pipes_sender" => {
            let pipe = text(args, "pipe");
            let agent = agent_named(factory, &text(args, "agent"));
            let line = if args["send"].as_bool() == Some(false) {
                format!("{actor} stopped {agent} sending to the pipe {pipe}")
            } else {
                format!("{actor} let {agent} send to the pipe {pipe}")
            };
            Entry::new(format!("agent-pipe-sender:{actor}:{pipe}:{agent}"), line).bold([actor.to_owned(), agent, pipe])
        }
        _ => return None,
    };
    Some(entry)
}

/// The tool a call runs, and its arguments: through `extension_call`, the
/// one it names.
fn unwrapped<'a>(tool: &'a str, args: &'a Value) -> (&'a str, &'a Value) {
    match tool {
        "extension_call" => (args["tool"].as_str().unwrap_or_default(), &args["args"]),
        _ => (tool, args),
    }
}

/// Whether a call starting now is one of the traced tools'.
pub(crate) fn traced_call(tool: &str, args: &Value) -> bool {
    let (tool, _) = unwrapped(tool, args);
    traced(tool)
}

/// `agent`'s tool call went through: a row on its run's origin device's log,
/// when it's a traced tool and the run has one.
pub(crate) fn tool_done(factory: &Factory, agent: &str, tool: &str, args: &Value) {
    let (tool, args) = unwrapped(tool, args);
    if !traced(tool) {
        return;
    }
    let Some(origin) = of_run(factory, agent) else { return };
    let actor = agent_named(factory, agent);
    let Some(mut entry) = describe(factory, &actor, tool, args) else { return };
    entry.asked = true;
    entry.via = origin.via.clone();
    let by = Actor { device_id: origin.device_id.clone(), device_name: origin.device_name.clone(), session_id: 0 };
    super::record(factory, &by, &entry, v1::ActivityOutcome::Done);
}
