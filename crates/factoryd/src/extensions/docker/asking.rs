//! One step to give an agent Docker: the agent asks with `ask_for_docker`
//! (an admin agent for another), and the person's Approve on the card it
//! opens (`crate::card_actions::Action::Docker`) is all that turns it on,
//! for the agent the card was asked for.

use std::sync::Arc;

use factory_agent::{Tool, ToolResult};
use factory_protocol::v1;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::card_actions::Action;
use crate::factory::{AgentChange, Factory};
use crate::transcript::now_ms;

pub(crate) const TOOL: &str = "ask_for_docker";

/// After a dismissed card, how long before it's asked for again.
const COOLDOWN_MS: i64 = 24 * 60 * 60 * 1000;

/// The most a card's reason holds, in characters.
const MAX_REASON: usize = 300;

const ABOUT: &str = "Ask the person to let your commands use Docker on this computer, through Claktory: your containers see only your own folders on this computer and can reach the internet. They get one request, and only their approval turns it on. Use it when a job needs docker or docker compose while your commands are contained. reason: one sentence on what you need it for. Once it's on, docker works from your next command.";
const ABOUT_ADMIN: &str = "Ask the person to let another agent's commands use Docker on this computer, through Claktory: its containers see only its own folders on this computer and can reach the internet. agent: its id or name; reason: one sentence on what it needs Docker for. They get one request, and only their approval turns it on.";

#[derive(Deserialize)]
pub(crate) struct Args {
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    reason: String,
}

/// The agent a card turns Docker on for, as it was asked for: a new agent
/// given its id since isn't it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Whose {
    pub(crate) agent: String,
    /// `crate::user_apps::incarnation` when it was asked.
    pub(crate) incarnation: String,
}

/// Whether `agent` has Docker on now.
fn has_docker(factory: &Factory, agent: &str) -> bool {
    factory.lock().config.agent(agent).is_some_and(|me| crate::extensions::enabled(me, super::ID))
}

/// The tool, where Docker for agents is part of this Claktory, for an agent
/// not limited to a pipe: one without Docker, or an admin agent (for
/// others).
pub(crate) fn tool(factory: &Arc<Factory>, agent: &str) -> Option<Tool> {
    if !super::available() || factory.pipes.contained(agent) {
        return None;
    }
    let admin = {
        let inner = factory.lock();
        let me = inner.config.agent(agent)?;
        let admin = crate::proposals::is_admin(me);
        if !admin && crate::extensions::enabled(me, super::ID) {
            return None;
        }
        admin
    };
    let reason = json!({"type": "string", "minLength": 1, "maxLength": MAX_REASON});
    let (about, parameters) = if admin {
        let parameters = json!({
            "type": "object",
            "required": ["agent", "reason"],
            "properties": {"agent": {"type": "string", "minLength": 1}, "reason": reason},
            "additionalProperties": false,
        });
        (ABOUT_ADMIN, parameters)
    } else {
        let parameters = json!({
            "type": "object",
            "required": ["reason"],
            "properties": {"reason": reason},
            "additionalProperties": false,
        });
        (ABOUT, parameters)
    };
    Some(crate::extensions::async_tool(factory, agent, TOOL, "Ask for Docker", about, parameters, ask))
}

async fn ask(factory: Arc<Factory>, asker: String, args: Args) -> Result<ToolResult, String> {
    let reason = args.reason.split_whitespace().collect::<Vec<_>>().join(" ");
    if reason.is_empty() {
        return Err("Give a reason: one sentence on what you need Docker for. Nothing was asked.".to_owned());
    }
    let reason: String = reason.chars().take(MAX_REASON).collect();
    let (person, admin, asker_name) = {
        let inner = factory.lock();
        let me = crate::extensions::caller(&inner.config, &asker)?;
        (inner.config.person().to_owned(), crate::proposals::is_admin(me), me.name.clone())
    };
    let agent = match (admin, args.agent.as_deref().map(str::trim)) {
        (true, Some(named)) if !named.is_empty() => named_agent(&factory, named)?,
        (true, _) => return Err("Name the agent: agent, its id or name. Nothing was asked.".to_owned()),
        (false, Some(_)) => return Err("You can ask for Docker for yourself only. Nothing was asked.".to_owned()),
        (false, None) => asker.clone(),
    };
    let for_me = agent == asker;
    let name = factory.agent_name(&agent);
    if factory.pipes.contained(&agent) {
        return Err(format!("{name} is limited to a pipe, so it can't have Docker. Nothing was asked."));
    }
    if !crate::sandbox::on(&factory) {
        return Err(format!(
            "Claktory doesn't contain agents' commands here, so {} docker as it is. Nothing was asked.",
            if for_me { "run" } else { "they run" }
        ));
    }
    if has_docker(&factory, &agent) {
        return Err(if for_me {
            "Docker is on for you already: run docker.".to_owned()
        } else {
            format!("Docker is on for {name} already.")
        });
    }
    if cards(&factory, "pending").iter().any(|(whose, _)| whose.agent == agent) {
        return Err(format!("A request for {name}'s Docker already waits for {person}. Nothing new was asked."));
    }
    let since = now_ms() - COOLDOWN_MS;
    if cards(&factory, "dismissed").iter().any(|(whose, at)| whose.agent == agent && *at >= since) {
        return Err(format!(
            "{} dismissed a Docker request for {name} less than a day ago. Ask them to turn it on in {}Agent settings → Docker. Nothing was asked.",
            factory.person_capitalized(),
            if for_me { "your ".to_owned() } else { format!("{name}'s ") }
        ));
    }
    let incarnation = crate::user_apps::incarnation(&factory.home, &agent).map_err(|error| format!("Couldn't ask: {error}"))?;
    let whose = Whose { agent, incarnation };
    let title = if for_me { format!("{name} asks to use Docker") } else { format!("{asker_name} asks to let {name} use Docker") };
    let description = format!(
        "Approving lets {name}'s commands use Docker on this computer through Claktory. {name}'s containers see only {name}'s own folders here and can reach the internet. Their ports stay on this computer, and none of them gets full access to it. Turning Docker off for {name} later stops and removes {name}'s containers."
    );
    crate::card_actions::ask(&factory, &asker, &title, &description, &reason, &Action::Docker(whose))
}

/// The agent an admin agent names: its id, or a name only one agent has.
fn named_agent(factory: &Factory, named: &str) -> Result<String, String> {
    let inner = factory.lock();
    if inner.config.agent(named).is_some() {
        return Ok(named.to_owned());
    }
    let found: Vec<&str> =
        inner.config.agents.iter().filter(|agent| agent.name.eq_ignore_ascii_case(named)).map(|agent| agent.id.as_str()).collect();
    match found.as_slice() {
        [one] => Ok((*one).to_owned()),
        [] => Err(format!("There's no agent called {named}. Nothing was asked.")),
        _ => Err(format!("More than one agent is called {named}: name it by its id ({}). Nothing was asked.", found.join(", "))),
    }
}

/// The Docker cards in `state` ("pending", "dismissed"): whom each is for,
/// and when it was decided.
fn cards(factory: &Factory, state: &str) -> Vec<(Whose, i64)> {
    let read = crate::store::query(
        &factory.store.db(),
        "SELECT action, COALESCE(decided, 0) FROM asks WHERE state = ?1 AND action LIKE '%docker%'",
        [state],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
    );
    match read {
        Ok(rows) => rows
            .into_iter()
            .filter_map(|(action, at)| match serde_json::from_str::<Action>(&action).ok()? {
                Action::Docker(whose) => Some((whose, at)),
                _ => None,
            })
            .collect(),
        Err(error) => {
            tracing::error!(%error, "couldn't read the Docker requests");
            Vec::new()
        }
    }
}

/// Checked before the person's approval of a card for `whose` is kept: the
/// agent is still the one asked for.
pub(crate) fn check(factory: &Factory, whose: &Whose) -> Result<(), String> {
    let here = factory.lock().config.agent(&whose.agent).is_some();
    let same = crate::user_apps::current_incarnation(&factory.home, &whose.agent).is_some_and(|now| now == whose.incarnation);
    match here && same {
        true => Ok(()),
        false => {
            Err("The agent this request was for is no longer in this Claktory: dismiss this request. Nothing was turned on.".to_owned())
        }
    }
}

/// The request approving a card for `whose` stands for: the person turning
/// its Docker on.
pub(crate) fn underlying(whose: &Whose) -> v1::client_message::Body {
    let change = v1::ExtensionChange { id: super::ID.to_owned(), enabled: Some(true), ..Default::default() };
    v1::client_message::Body::UpdateAgent(v1::UpdateAgent { agent_id: whose.agent.clone(), extension: Some(change), ..Default::default() })
}

/// Turns Docker on for `whose`, as the person's Agent settings do: what it
/// did, or why not.
pub(crate) async fn turn_on(factory: &Arc<Factory>, whose: &Whose) -> Result<String, String> {
    check(factory, whose)?;
    let name = factory.agent_name(&whose.agent);
    if has_docker(factory, &whose.agent) {
        return Ok(format!("Docker was already on for {name}."));
    }
    let change = v1::ExtensionChange { id: super::ID.to_owned(), enabled: Some(true), ..Default::default() };
    factory
        .update_agent(&whose.agent, AgentChange { extension: Some(&change), ..Default::default() })
        .await
        .map_err(|error| format!("{error} Nothing was turned on."))?;
    Ok(format!("Docker is on for {name}: its docker commands go through Claktory from its next command."))
}
