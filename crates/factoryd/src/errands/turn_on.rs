//! One step to give an agent the browser: an agent without it asks with
//! `ask_for_browser`, and the person's Approve on the card it opens is the
//! only thing that turns it on. The card is an action card
//! (`crate::card_actions::Action::Browser`), or, when this computer needs
//! setting up first and a fixed command does it without a password, an
//! Execute card whose command is that one (`Command::browser`): run, it
//! turns the browser on. Approving either is the person's alone
//! (`crate::authority::Class::LocalUnlessBrowserCard`); what it turns on,
//! and for whom, is read from the card as it was asked, never from the
//! answer.

use std::sync::Arc;

use factory_agent::{Tool, ToolResult};
use factory_protocol::v1;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::card_actions::Action;
use crate::factory::{AgentChange, Factory};
use crate::transcript::now_ms;

pub(crate) const TOOL: &str = "ask_for_browser";

/// After a dismissed card, how long before its agent may ask again.
const COOLDOWN_MS: i64 = 24 * 60 * 60 * 1000;

/// The most a card's reason holds, in characters.
const MAX_REASON: usize = 300;

/// How long a card's setup may run, in seconds: installing the container
/// tool downloads it.
const SETUP_SECONDS: u32 = crate::command_cards::MAX_TIMEOUT;

const ABOUT: &str = "Ask the person to let you use websites in Claktory's browser, your own Chrome: they get one request, and only their approval turns it on. Use it when they ask you to use a website, or a job needs one, and you have no browser tools. reason: one sentence on what you need it for. If this computer still needs the browser set up, the request also sets it up. You're told when they answer; once it's on, your browser tools work from your next step.";
const ABOUT_ADMIN: &str = "Ask the person to let another agent use websites in Claktory's browser: they get one request, and only their approval turns it on. agent: its id or name; reason: one sentence on what it needs the browser for. Admin agents can't have the browser themselves. If this computer still needs the browser set up, the request also sets it up. You're told when they answer.";

#[derive(Deserialize)]
pub(crate) struct Args {
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    reason: String,
}

/// The tool, for an agent without the browser that may have it, or for an
/// admin agent (for others); None for anyone else, or where Claktory's
/// browser isn't part of this Claktory.
pub(crate) fn tool(factory: &Arc<Factory>, agent: &str) -> Option<Tool> {
    if !super::available() || factory.pipes.contained(agent) {
        return None;
    }
    let admin = {
        let inner = factory.lock();
        let me = inner.config.agent(agent)?;
        let admin = crate::proposals::is_admin(me);
        if !admin && crate::config::browser_on(me) {
            return None;
        }
        admin
    };
    if !admin && super::refused(factory, agent).is_some() {
        return None;
    }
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
    Some(crate::extensions::async_tool(factory, agent, TOOL, "Ask for the browser", about, parameters, ask))
}

/// The agent a card turns the browser on for, as it was asked for: a new
/// agent given its id since isn't it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Whose {
    pub(crate) agent: String,
    /// `crate::user_apps::incarnation` when it was asked.
    pub(crate) incarnation: String,
}

/// The agent a card turns the browser on for, if it's such a card.
pub(crate) fn target(action: &Action) -> Option<&str> {
    whose(action).map(|whose| whose.agent.as_str())
}

fn whose(action: &Action) -> Option<&Whose> {
    match action {
        Action::Browser(whose) => Some(whose),
        Action::Execute(command) => command.browser.as_ref(),
        _ => None,
    }
}

/// `target` of a card's action as kept (`asks.action`).
fn target_of(action: &str) -> Option<String> {
    serde_json::from_str::<Action>(action).ok().as_ref().and_then(target).map(str::to_owned)
}

async fn ask(factory: Arc<Factory>, asker: String, args: Args) -> Result<ToolResult, String> {
    let reason = args.reason.split_whitespace().collect::<Vec<_>>().join(" ");
    if reason.is_empty() {
        return Err("Give a reason: one sentence on what the browser is for. Nothing was asked.".to_owned());
    }
    let reason: String = reason.chars().take(MAX_REASON).collect();
    let (person, the_person, admin, asker_name) = {
        let inner = factory.lock();
        let me = crate::extensions::caller(&inner.config, &asker)?;
        (inner.config.person_capitalized().to_owned(), inner.config.person().to_owned(), crate::proposals::is_admin(me), me.name.clone())
    };
    let agent = match (admin, args.agent.as_deref().map(str::trim)) {
        (true, Some(named)) if !named.is_empty() => named_agent(&factory, named)?,
        (true, _) => return Err("Name the agent: agent, its id or name. Nothing was asked.".to_owned()),
        (false, Some(_)) => return Err("You can ask for your own browser only. Nothing was asked.".to_owned()),
        (false, None) => asker.clone(),
    };
    let for_me = agent == asker;
    let (name, on) = {
        let inner = factory.lock();
        let them = inner.config.agent(&agent).ok_or_else(|| "There's no such agent. Nothing was asked.".to_owned())?;
        (them.name.clone(), crate::config::browser_on(them))
    };
    if let Some(why) = super::refused(&factory, &agent) {
        return Err(format!("{why} Nothing was asked."));
    }
    if on {
        return Err(if for_me { "Your browser is already on: use it.".to_owned() } else { format!("{name}'s browser is already on.") });
    }
    if pending(&factory, &agent) {
        return Err(if for_me {
            format!("You already asked {the_person} for your browser; it's waiting for them. Nothing new was asked.")
        } else {
            format!("{person} already has a request to turn on {name}'s browser. Nothing new was asked.")
        });
    }
    if cooling(&factory, &agent) {
        return Err(if for_me {
            format!("{person} dismissed your browser request less than a day ago. Ask them to turn it on in your Agent settings → Browser. Nothing was asked.")
        } else {
            format!("{person} dismissed a browser request for {name} less than a day ago. Ask them to turn it on in {name}'s Agent settings → Browser. Nothing was asked.")
        });
    }
    let incarnation = crate::user_apps::incarnation(&factory.home, &agent).map_err(|error| format!("Couldn't ask: {error}"))?;
    let whose = Whose { agent, incarnation };
    let setup = Setup::asked(&factory).await;
    let title = if for_me { format!("{name} asks to use Claktory's browser") } else { format!("{asker_name} asks to give {name} Claktory's browser") };
    let gives = format!(
        "{title}. Approving it lets {name} use websites in a Chrome of its own, which starts with no sign-ins: a login from your vault fills in only once you've approved it for that site."
    );
    let quoted = reason;
    match setup {
        Setup::Unsupported(why) => Err(format!("{why} Nothing was asked.")),
        Setup::Ready | Setup::ByHand => {
            let description = match setup {
                Setup::ByHand => format!("{gives} This computer still needs the browser set up: the first time {name} opens it, {the_person} gets a request to run its setup."),
                _ => gives,
            };
            crate::card_actions::ask(&factory, &asker, &title, &description, &quoted, &Action::Browser(whose))
        }
        Setup::Runs(command) => {
            let mut prepared = crate::command_cards::prepare(&command, &home_folder(), Some(SETUP_SECONDS)).map_err(|why| format!("{why} Nothing was asked."))?;
            prepared.browser = Some(whose);
            let action = serde_json::to_string(&Action::Execute(Box::new(prepared.clone()))).map_err(|error| format!("Couldn't ask: {error}"))?;
            let description = format!("{gives} This Mac needs Apple's container tool for it: Execute runs the command below, once, as you, then turns the browser on.");
            let body = format!("{description} {quoted}");
            let id = crate::extensions::ask::ask_to_approve_with(&factory, &asker, &title, &body, (&description, &quoted), &action)?;
            let said = format!(
                "Asked {person}: their request shows the command that sets this Mac up for the browser. If they tap Execute, it runs once, as them, and the browser is turned on once it has worked; you're told how it went. Its id is {id}: if it stops applying before they answer, take it back with ask_withdraw."
            );
            let details = json!({"ask": id, "title": title, "body": body, "wants_text": false, "command": prepared, "action_description": description, "action_reason": quoted});
            Ok(ToolResult::text(said, details))
        }
    }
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

/// The person's home folder, where a card's setup runs.
fn home_folder() -> std::path::PathBuf {
    std::env::home_dir().unwrap_or_else(|| std::path::PathBuf::from("/"))
}

/// Whether a card to turn on `agent`'s browser waits, whoever asked.
fn pending(factory: &Factory, agent: &str) -> bool {
    browser_cards(factory, "pending").iter().any(|(target, _)| target == agent)
}

/// Whether the person dismissed a card for `agent` less than a day ago:
/// meanwhile they turn it on themselves, in its Agent settings.
fn cooling(factory: &Factory, agent: &str) -> bool {
    let since = now_ms() - COOLDOWN_MS;
    browser_cards(factory, "dismissed").iter().any(|(target, at)| target == agent && *at >= since)
}

/// The browser cards in `state` ("pending", "dismissed"): whom each is
/// for, and when it was decided. One withdrawn by its agent isn't
/// dismissed by the person.
fn browser_cards(factory: &Factory, state: &str) -> Vec<(String, i64)> {
    let db = factory.store.db();
    let read = db.prepare("SELECT action, COALESCE(decided, 0) FROM asks WHERE state = ?1 AND action LIKE '%browser%'").and_then(|mut statement| {
        statement.query_map([state], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()
    });
    match read {
        Ok(rows) => rows.into_iter().filter_map(|(action, at)| target_of(&action).map(|target| (target, at))).collect(),
        Err(error) => {
            tracing::error!(%error, "couldn't read the browser requests");
            Vec::new()
        }
    }
}

/// What this computer needs before its browser runs, as a card can do it.
#[derive(Debug, PartialEq)]
enum Setup {
    /// Nothing, or nothing the person must run (the image is fetched on
    /// first use).
    Ready,
    /// This fixed command, run once without a password.
    Runs(String),
    /// What it needs, the agent's first use asks for (an administrator's
    /// password, a download from a page).
    ByHand,
    /// Nothing here can run it: why.
    Unsupported(String),
}

impl Setup {
    async fn asked(factory: &Factory) -> Setup {
        if super::set_up_for_test(factory) {
            return Setup::Ready;
        }
        let home = factory.home().root().to_path_buf();
        tokio::task::spawn_blocking(move || Setup::now(&home)).await.unwrap_or(Setup::ByHand)
    }

    /// Asked now: it may run the container tool, so never under the
    /// Factory's lock.
    fn now(home: &std::path::Path) -> Setup {
        if !cfg!(target_os = "macos") || crate::browser_host::standin_here(home) {
            return match crate::browser_host::setup::check_now(home) {
                Some(problem) if problem.unsupported => Setup::Unsupported(problem.problem),
                Some(_) => Setup::ByHand,
                None => Setup::Ready,
            };
        }
        match crate::browser_host::mac::problem(home) {
            None => Setup::Ready,
            Some(problem) if problem.unsupported => Setup::Unsupported(problem.problem),
            Some(problem) => crate::browser_host::mac::setup_command(&problem).map_or(Setup::ByHand, Setup::Runs),
        }
    }
}

/// Checked when the person approves a card that runs `command` for
/// `whose` browser: the agent may still have it, and the command is still
/// the one this computer needs, else nothing runs.
pub(crate) fn check_setup(factory: &Factory, whose: &Whose, command: &str) -> Result<(), String> {
    allowed(factory, whose)?;
    match Setup::now(factory.home().root()) {
        Setup::Runs(now) if now == command => Ok(()),
        _ => Err("This computer changed since the request: ask again. Nothing was run.".to_owned()),
    }
}

/// Checked before the person's approval of a card for `whose` browser is
/// kept: the agent is still the one asked for. Whether it may have the
/// browser is `turn_on`'s, which says why not on the card.
pub(crate) fn check(factory: &Factory, whose: &Whose) -> Result<(), String> {
    let here = factory.lock().config.agent(&whose.agent).is_some();
    let same = crate::user_apps::current_incarnation(&factory.home, &whose.agent).is_some_and(|now| now == whose.incarnation);
    match here && same {
        true => Ok(()),
        false => Err("The agent this request was for is no longer in this Claktory: dismiss this request. Nothing was turned on.".to_owned()),
    }
}

/// Withdraws the waiting cards for a browser that no longer hold: their
/// agent went (or another has its id now), or has the browser already.
/// One for an agent that may no longer have it waits, and its Approve says
/// why on the card.
pub(crate) fn settle(factory: &Factory) {
    let db = factory.store.db();
    let read = db.prepare("SELECT id, action FROM asks WHERE state = 'pending' AND action LIKE '%browser%'").and_then(|mut statement| {
        statement.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()
    });
    drop(db);
    let cards = match read {
        Ok(cards) => cards,
        Err(error) => {
            tracing::error!(%error, "couldn't read the browser requests");
            return;
        }
    };
    for (id, action) in cards {
        let Some(whose) = serde_json::from_str::<Action>(&action).ok().as_ref().and_then(whose).cloned() else { continue };
        let void = match check(factory, &whose) {
            Err(_) => Some("the agent it was for is no longer in this Claktory".to_owned()),
            Ok(()) if factory.lock().config.agent(&whose.agent).is_some_and(crate::config::browser_on) => {
                Some(format!("{}'s browser is on already", factory.agent_name(&whose.agent)))
            }
            Ok(()) => None,
        };
        if let Some(why) = void {
            crate::extensions::ask::withdraw_for(factory, id, &format!("This request is void: {why}."));
        }
    }
}

/// Whether `whose` agent may have the browser now.
fn allowed(factory: &Factory, whose: &Whose) -> Result<(), String> {
    check(factory, whose)?;
    match super::refused(factory, &whose.agent) {
        Some(why) => Err(format!("{why} Nothing was turned on.")),
        None => Ok(()),
    }
}

/// Turns `whose` browser on, as the person's Agent settings do: what it
/// did, or why not.
pub(crate) async fn turn_on(factory: &Arc<Factory>, whose: &Whose) -> Result<String, String> {
    allowed(factory, whose)?;
    let agent = whose.agent.as_str();
    let name = factory.agent_name(agent);
    if factory.lock().config.agent(agent).is_some_and(crate::config::browser_on) {
        return Ok(format!("{name}'s browser was already on."));
    }
    let change = v1::ExtensionChange { id: crate::extensions::browser::ID.to_owned(), enabled: Some(true), ..Default::default() };
    factory
        .update_agent(agent, AgentChange { extension: Some(&change), ..Default::default() })
        .await
        .map_err(|error| format!("{error} Nothing was turned on."))?;
    Ok(format!("{name}'s browser is on: its browser tools work from its next step."))
}

/// A card's setup ended (`crate::command_cards`): worked, the browser is
/// turned on, and `asker` (and the agent, if another) told.
pub(crate) async fn after_setup(factory: &Arc<Factory>, asker: &str, whose: &Whose, worked: bool) {
    let person = factory.person_capitalized();
    let agent = whose.agent.as_str();
    let name = factory.agent_name(agent);
    let (summary, text) = if worked {
        match turn_on(factory, whose).await {
            Ok(done) => ("The browser is on".to_owned(), format!("The setup worked. {done}")),
            Err(why) => ("The browser isn't on".to_owned(), format!("The setup worked, but {name}'s browser couldn't be turned on: {why}")),
        }
    } else {
        ("The browser isn't on".to_owned(), format!("The setup didn't work, so {name}'s browser wasn't turned on. Tell {person} what it printed."))
    };
    factory.deliver_event(asker, text.clone(), crate::factory::host_event(summary.clone()));
    if agent != asker && worked {
        told_target(factory, agent, &text, &summary);
    }
}

/// `agent`, whose browser another's card asked for, hears how it went.
pub(crate) fn told_target(factory: &Arc<Factory>, agent: &str, text: &str, summary: &str) {
    let person = factory.person_capitalized();
    factory.deliver_event(agent, format!("{person} approved a request to give you Claktory's browser. {text}"), crate::factory::host_event(summary.to_owned()));
}

/// Whether `request` approves a card that turns a browser on: the person's
/// alone (`crate::authority::Class::LocalUnlessBrowserCard`). Read from the
/// card as kept; when it can't be found, any such card of that agent's
/// waiting counts.
pub(crate) fn answer_turns_browser_on(factory: &Factory, request: &v1::AnswerAsk) -> bool {
    if request.dismiss || request.reply || request.resolve {
        return false;
    }
    let id = {
        let inner = factory.lock();
        let entry = inner.agents.get(&request.agent_id).and_then(|runtime| runtime.transcript.as_ref()).and_then(|transcript| transcript.entry(request.seq));
        match entry.and_then(|entry| entry.kind.as_ref()) {
            Some(v1::entry::Kind::AskPerson(ask)) => ask.id.parse::<i64>().ok(),
            _ => None,
        }
    };
    let db = factory.store.db();
    let actions: rusqlite::Result<Vec<String>> = match id {
        Some(id) => db.query_row("SELECT action FROM asks WHERE id = ?1", [id], |row| row.get::<_, Option<String>>(0)).map(|action| action.into_iter().collect()),
        None => db
            .prepare("SELECT action FROM asks WHERE agent = ?1 AND state = 'pending' AND action IS NOT NULL")
            .and_then(|mut statement| statement.query_map([&request.agent_id], |row| row.get::<_, String>(0))?.collect()),
    };
    match actions {
        Ok(actions) => actions.iter().any(|action| target_of(action).is_some()),
        Err(rusqlite::Error::QueryReturnedNoRows) => false,
        Err(_) => true,
    }
}
