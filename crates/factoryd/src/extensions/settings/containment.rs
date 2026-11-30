//! "Contain agents' commands" for an admin agent: the settings tool reads
//! it (`line`), and settings_containment turns it on at once, since that
//! only narrows what agents' commands can do, or asks the person to turn it
//! off on a card (`crate::card_actions::Action::ContainmentOff`), which
//! only their Approve makes, through their own request's path.

use std::sync::Arc;

use factory_agent::{Tool, ToolResult};
use factory_protocol::v1;
use serde::Deserialize;
use serde_json::json;

use crate::card_actions::Action;
use crate::factory::Factory;
use crate::transcript::now_ms;

pub(crate) const TOOL: &str = "settings_containment";

/// After a dismissed card, how long before it's asked for again.
const COOLDOWN_MS: i64 = 24 * 60 * 60 * 1000;

/// The most a card's reason holds, in characters.
const MAX_REASON: usize = 300;

const ABOUT: &str = "Turn Settings → Security → Contain agents' commands on or off, only when the person asks. on: true turns it on at once (refused where this computer can't contain commands, saying why); turning it on stops every agent's background tasks, which ran uncontained, each agent told. on: false asks the person on a request, with reason (one sentence they read with it): only their approval turns it off, and a dismissed one can't be asked again for a day. The settings tool says whether it's on now.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Args {
    on: bool,
    #[serde(default)]
    reason: String,
}

/// Where Claktory can contain agents' commands at all: a Mac or Linux.
pub(crate) const OFFERED: bool = cfg!(any(target_os = "macos", target_os = "linux"));

pub(crate) fn tool(factory: &Arc<Factory>, agent: &str) -> Option<Tool> {
    if !OFFERED {
        return None;
    }
    let parameters = json!({
        "type": "object",
        "required": ["on"],
        "properties": {
            "on": {"type": "boolean"},
            "reason": {"type": "string", "maxLength": MAX_REASON},
        },
        "additionalProperties": false,
    });
    Some(crate::extensions::async_tool(factory, agent, TOOL, "Contain agents' commands", ABOUT, parameters, containment))
}

/// The settings tool's line on it.
pub(crate) fn line(factory: &Factory) -> String {
    if !OFFERED {
        return "Contain agents' commands: not offered (Claktory contains them only on a Mac or Linux)".to_owned();
    }
    let whose = if crate::sandbox::chosen(factory) { "as the person chose" } else { "Claktory's default, until the person chooses" };
    if crate::sandbox::on(factory) {
        return format!("Contain agents' commands: on ({whose})");
    }
    match crate::sandbox::unavailable(&factory.home) {
        Some(why) => format!("Contain agents' commands: off ({whose}); this computer can't contain them: {why}"),
        None => format!("Contain agents' commands: off ({whose})"),
    }
}

async fn containment(factory: Arc<Factory>, caller: String, args: Args) -> Result<ToolResult, String> {
    let (admin, asker, person) = {
        let inner = factory.lock();
        let me = crate::extensions::caller(&inner.config, &caller)?;
        (crate::proposals::is_admin(me), me.name.clone(), inner.config.person().to_owned())
    };
    if !admin {
        return Err(format!("Only an admin agent can change this; {person} can, in Settings → Security."));
    }
    if args.on {
        return turn_on(&factory, &caller);
    }
    if !crate::sandbox::on(&factory) {
        return Err("Contain agents' commands is off already. Nothing was asked.".to_owned());
    }
    let reason = args.reason.split_whitespace().collect::<Vec<_>>().join(" ");
    if reason.is_empty() {
        return Err(format!("Give a reason: one sentence {person} reads with the request. Nothing was asked."));
    }
    let reason: String = reason.chars().take(MAX_REASON).collect();
    if !cards(&factory, "pending").is_empty() {
        return Err(format!("A request to turn off Contain agents' commands already waits for {person}. Nothing new was asked."));
    }
    let since = now_ms() - COOLDOWN_MS;
    if cards(&factory, "dismissed").iter().any(|at| *at >= since) {
        return Err(format!(
            "{} dismissed a request to turn off Contain agents' commands less than a day ago. Nothing was asked.",
            factory.person_capitalized()
        ));
    }
    let title = format!("{asker} asks to turn off Contain agents' commands");
    let description = "Approving turns off Contain agents' commands for every agent here: their commands, and everything those start, run as you again, so they can read and change whatever your account can, Claktory's own keys and other agents' conversations included. You can turn it on again in Settings → Security.";
    crate::card_actions::ask(&factory, &caller, &title, description, &reason, &Action::ContainmentOff)
}

/// Turns it on at once, through the person's own path, which refuses it
/// where this computer can't contain commands.
fn turn_on(factory: &Arc<Factory>, caller: &str) -> Result<ToolResult, String> {
    if crate::sandbox::on(factory) {
        return Err("Contain agents' commands is on already.".to_owned());
    }
    crate::sandbox::set_request(factory, true).map_err(|error| format!("{error} Nothing was changed."))?;
    tracing::info!(agent = %caller, "an agent turned on Contain agents' commands");
    Ok(ToolResult::text(
        "Contain agents' commands is on: every agent's commands run contained from their next one, and agents' background tasks, which ran uncontained, were stopped, each agent told.",
        json!({"on": true}),
    ))
}

/// When each card to turn it off in `state` ("pending", "dismissed") was
/// decided.
fn cards(factory: &Factory, state: &str) -> Vec<i64> {
    let read = crate::store::query(
        &factory.store.db(),
        "SELECT action, COALESCE(decided, 0) FROM asks WHERE state = ?1 AND action LIKE '%containment_off%'",
        [state],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
    );
    match read {
        Ok(rows) => rows
            .into_iter()
            .filter(|(action, _)| matches!(serde_json::from_str::<Action>(action), Ok(Action::ContainmentOff)))
            .map(|(_, at)| at)
            .collect(),
        Err(error) => {
            tracing::error!(%error, "couldn't read the requests to turn off containment");
            Vec::new()
        }
    }
}

/// Checked before the person's approval is kept: it's still on.
pub(crate) fn check(factory: &Factory) -> Result<(), String> {
    match crate::sandbox::on(factory) {
        true => Ok(()),
        false => Err("Contain agents' commands is off already: dismiss this request. Nothing was changed.".to_owned()),
    }
}

/// The request approving the card stands for: the person turning it off.
pub(crate) fn underlying() -> v1::client_message::Body {
    v1::client_message::Body::SetCommandContainment(v1::SetCommandContainment { on: false })
}

/// Turns it off, as the person's own switch does: what it did, or why not.
pub(crate) fn turn_off(factory: &Arc<Factory>) -> Result<String, String> {
    check(factory)?;
    crate::sandbox::set_request(factory, false).map_err(|error| format!("{error} Nothing was changed."))?;
    Ok("Contain agents' commands is off: agents' commands run uncontained from their next one.".to_owned())
}
