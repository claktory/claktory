//! One step to have Claktory run Homebrew for an agent: the agent asks with
//! `ask_for_homebrew` (an admin agent for another), and the person's Approve
//! on the card it opens (`crate::card_actions::Action::Homebrew`) is all
//! that turns it on, for the agent the card was asked for and with apps
//! only if the card said so.

use std::sync::Arc;

use factory_agent::{Tool, ToolResult};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::homebrew::CAPABILITY;
use crate::card_actions::Action;
use crate::factory::Factory;
use crate::transcript::now_ms;

pub(crate) const TOOL: &str = "ask_for_homebrew";

/// After a dismissed card, how long before it's asked for again.
const COOLDOWN_MS: i64 = 24 * 60 * 60 * 1000;

/// The most a card's reason holds, in characters.
const MAX_REASON: usize = 300;

const ABOUT: &str = "Ask the person to let Claktory run Homebrew for you, outside your containment: brew install, upgrade and uninstall of what you install, for what a job needs (a formula; with casks: true, an app too). They get one request, and only their approval turns it on. Use it when brew install says Homebrew can't install while your commands are contained. reason: one sentence on what you need. Once it's on, run brew install as usual.";
const ABOUT_ADMIN: &str = "Ask the person to let Claktory run Homebrew for another agent, outside its containment. agent: its id or name; reason: one sentence on what it needs; casks: true to let it install apps too. They get one request, and only their approval turns it on.";

#[derive(Deserialize)]
pub(crate) struct Args {
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    casks: bool,
}

/// The agent a card turns Homebrew on for, as it was asked for: a new agent
/// given its id since isn't it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Whose {
    pub(crate) agent: String,
    /// `crate::user_apps::incarnation` when it was asked.
    pub(crate) incarnation: String,
    /// Apps too.
    #[serde(default)]
    pub(crate) casks: bool,
}

/// The tool, on a computer that can have it, for an agent not limited to
/// a pipe.
pub(crate) fn tool(factory: &Arc<Factory>, agent: &str) -> Option<Tool> {
    if !cfg!(unix) || factory.pipes.contained(agent) {
        return None;
    }
    let admin = crate::proposals::is_admin(factory.lock().config.agent(agent)?);
    let reason = json!({"type": "string", "minLength": 1, "maxLength": MAX_REASON});
    let (about, parameters) = if admin {
        let parameters = json!({
            "type": "object",
            "required": ["agent", "reason"],
            "properties": {"agent": {"type": "string", "minLength": 1}, "reason": reason, "casks": {"type": "boolean"}},
            "additionalProperties": false,
        });
        (ABOUT_ADMIN, parameters)
    } else {
        let parameters = json!({
            "type": "object",
            "required": ["reason"],
            "properties": {"reason": reason, "casks": {"type": "boolean"}},
            "additionalProperties": false,
        });
        (ABOUT, parameters)
    };
    Some(crate::extensions::async_tool(factory, agent, TOOL, "Ask for Homebrew", about, parameters, ask))
}

async fn ask(factory: Arc<Factory>, asker: String, args: Args) -> Result<ToolResult, String> {
    let reason = args.reason.split_whitespace().collect::<Vec<_>>().join(" ");
    if reason.is_empty() {
        return Err("Give a reason: one sentence on what you need Homebrew for. Nothing was asked.".to_owned());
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
        (false, Some(_)) => return Err("You can ask for Homebrew for yourself only. Nothing was asked.".to_owned()),
        (false, None) => asker.clone(),
    };
    let for_me = agent == asker;
    let name = factory.agent_name(&agent);
    if !crate::sandbox::on(&factory) {
        return Err(format!("Claktory doesn't contain agents' commands here, so {} brew as it is. Nothing was asked.", if for_me { "run" } else { "they run" }));
    }
    let now = super::granted(&factory, &agent, CAPABILITY);
    if now.is_some_and(|options| options.casks || !args.casks) {
        return Err(if for_me { "Homebrew is on for you already: run brew install.".to_owned() } else { format!("Homebrew is on for {name} already.") });
    }
    if cards(&factory, "pending").iter().any(|(whose, _)| whose.agent == agent) {
        return Err(format!("A request for {name}'s Homebrew already waits for {person}. Nothing new was asked."));
    }
    let since = now_ms() - COOLDOWN_MS;
    if cards(&factory, "dismissed").iter().any(|(whose, at)| whose.agent == agent && *at >= since) {
        return Err(format!(
            "{person} dismissed a Homebrew request for {name} less than a day ago. Ask them to turn it on in {}Agent settings → Homebrew. Nothing was asked.",
            if for_me { "your ".to_owned() } else { format!("{name}'s ") }
        ));
    }
    let incarnation = crate::user_apps::incarnation(&factory.home, &agent).map_err(|error| format!("Couldn't ask: {error}"))?;
    let whose = Whose { agent, incarnation, casks: args.casks };
    let apps = if whose.casks { ", apps too" } else { "" };
    let title = if for_me { format!("{name} asks to install with Homebrew{apps}") } else { format!("{asker_name} asks to let {name} install with Homebrew{apps}") };
    let description = format!(
        "Approving lets Claktory install command-line tools{} with Homebrew for {name}, outside containment. {name} can upgrade or remove only what {name} installed, and {name}'s commands still can't change Homebrew's own folders.",
        if whose.casks { " and apps" } else { "" }
    );
    crate::card_actions::ask(&factory, &asker, &title, &description, &reason, &Action::Homebrew(whose))
}

/// The agent an admin agent names: its id, or a name only one agent has.
fn named_agent(factory: &Factory, named: &str) -> Result<String, String> {
    let inner = factory.lock();
    if inner.config.agent(named).is_some() {
        return Ok(named.to_owned());
    }
    let found: Vec<&str> = inner.config.agents.iter().filter(|agent| agent.name.eq_ignore_ascii_case(named)).map(|agent| agent.id.as_str()).collect();
    match found.as_slice() {
        [one] => Ok((*one).to_owned()),
        [] => Err(format!("There's no agent called {named}. Nothing was asked.")),
        _ => Err(format!("More than one agent is called {named}: name it by its id ({}). Nothing was asked.", found.join(", "))),
    }
}

/// The Homebrew cards in `state` ("pending", "dismissed"): whom each is
/// for, and when it was decided.
fn cards(factory: &Factory, state: &str) -> Vec<(Whose, i64)> {
    let db = factory.store.db();
    let read = db.prepare("SELECT action, COALESCE(decided, 0) FROM asks WHERE state = ?1 AND action LIKE '%homebrew%'").and_then(|mut statement| {
        statement.query_map([state], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()
    });
    match read {
        Ok(rows) => rows
            .into_iter()
            .filter_map(|(action, at)| match serde_json::from_str::<Action>(&action).ok()? {
                Action::Homebrew(whose) => Some((whose, at)),
                _ => None,
            })
            .collect(),
        Err(error) => {
            tracing::error!(%error, "couldn't read the Homebrew requests");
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
        false => Err("The agent this request was for is no longer in this Claktory: dismiss this request. Nothing was turned on.".to_owned()),
    }
}

/// Turns Homebrew on for `whose`, as the person's Agent settings do: what
/// it did.
pub(crate) fn turn_on(factory: &Factory, whose: &Whose) -> Result<String, String> {
    check(factory, whose)?;
    let casks = whose.casks || super::granted(factory, &whose.agent, CAPABILITY).is_some_and(|options| options.casks);
    super::grant(factory, &whose.agent, CAPABILITY, super::Options { casks }).map_err(|error| format!("Couldn't turn it on: {error}"))?;
    factory.broadcast_workspace(&factory.lock());
    let name = factory.agent_name(&whose.agent);
    Ok(format!("Homebrew is on for {name}{}. {name}'s brew install now goes through Claktory.", if casks { ", apps too" } else { "" }))
}
