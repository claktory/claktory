//! The App grants extension (U2): Rivet proposes giving an agent access to an
//! app kept at the person's account, such as their direct messages, and the
//! person decides on the card it opens (`crate::user_apps`); and Rivet sets up
//! the apps installed in this Claktory (`crate::apps::access`), with a card
//! only where the access rules need the person. Only Rivet (`proposals::rivet`, the
//! settings' admin agent, never a tool argument) can propose, and only for
//! agents of this Claktory: never a chat.
//! Nothing is ever given without the person's approval, and the account service
//! enforces what was.

use std::fmt::Write as _;
use std::sync::Arc;

use factory_agent::{Tool, ToolResult};
use factory_protocol::v1;
use serde::Deserialize;
use serde_json::json;

use super::{Extension, Manifest, PromptKind, PromptSection};
use crate::account::apps::Resource;
use crate::config::AgentConfig;
use crate::factory::{Factory, Inner};
use crate::transcript::now_ms;
use crate::user_apps::{self, Card};

pub(crate) const ID: &str = "app_grants";

static MANIFEST: Manifest = Manifest {
    id: ID,
    name: "App grants",
    icon: "key-round",
    description: "Lets Rivet set up what your apps can read and which agents can use them, such as Charts or your direct messages, when you ask. Rivet asks you first before anything private or anything that can reach the internet, and you can undo any change in Needs you's History.",
    default_enabled: false,
    options: &[],
};

const UNINSTALL: &str = "Ask the person to uninstall an app installed in this Claktory, when they ask: app, its id, as apps_list gives it; keep_data: true to keep what it stored, for a later install; reason: why, in a sentence they read in the request. A request opens in your conversation (and their Needs you), and only their approval uninstalls it; you're told which in an event. To stop an app for a while instead, use apps_set_running. proposal: the id of an approved proposal whose grants name it (keep_data true), once you've reviewed it: then it's made without a request when it's within one of them; otherwise the request opens as usual and the answer says why.";
const RUNNING: &str = "Start or stop an app installed in this Claktory, as the person's switch in Marketplace → Apps does, when they ask (or to start again one Claktory paused after it crashed). app: its id, as apps_list gives it. running: true to start it, false to stop it. Stopped, it stays installed and set up, and its agents can't use it until it starts again.";

const INSPECT: &str = "Look at an app before asking to install or update it, as the person's Marketplace → Apps does: path, an app file (.clapp) on this Claktory's computer, absolute (a file the person attached to your conversation is in your uploads folder); bundled, the id of one of Claktory's own apps that apps_list says this release offers; or url, a GitHub repository or release link the person gave you (https://github.com/owner/repo, …/releases/latest or …/releases/tag/v1.2.0, with #key=… when they gave one): Claktory downloads its release's app file from GitHub and keeps it an hour for apps_install. It says what the app is (publisher, version, its file's sha256), what it can reach (sites, scopes, events, the secrets its setup asks for, the data it asks to read, memory and storage) and, for an update, what's new. It installs, changes and starts nothing.";
const INSTALL: &str = "Ask the person to install an app, or update an installed one, when they ask: path, bundled or url as for apps_inspect, which you look with first (a url's file is the one apps_inspect downloaded, so look again after an hour); sha256, the file's as apps_inspect gave it; reason, why, in a sentence they read in the request. A request opens in your conversation (and their Needs you) showing exactly what the app can reach, and only their approval installs it, that file and no other: if the file or the installed app changes meanwhile, nothing is installed. You're told which in an event. Installed, it starts with nothing to read and no agent using it: then give it what the work needs with apps_set_access, and its secrets with apps_set_secret.";
const UNDO: &str = "Ask the person to undo a change to what an app reads or which agents use it, when they ask: change, its id from apps_list (with app); reason, why, in a sentence they read in the request. Only their approval undoes it, as their own Undo in History does: each part still as the change left it goes back, and parts changed since stay as they are. You're told which in an event. To take something away now, apps_set_access does it at once instead.";
const SECRET: &str = "Ask the person to give an installed app one of the secrets its setup asks for (apps_list lists them), when they ask: app, its id; name, the secret's name there; reason, why, in a sentence they read in the request; and either vault_secret, the name of a secret already in their vault to give the app (never copied: the app reads it from the vault), or entry: true, for them to type it on the request. Never put a secret's value in any argument or message. The request says which sites the app can send it to; only their approval (or their typing it) sets it, replacing the one it had. You're told which in an event, never the value.";

const PROPOSE: &str = "Propose giving an agent access to an app at the person's account, when they ask for it: agent, its id or name; app, \"dms\" (direct messages); scopes, what it may do there (dm.read, dm.draft, dm.send, dm.subscribe); resources, what it reaches ([{\"kind\": \"conversation\", \"id\": …}], at least one); days, how long it lasts (left out: until the person takes it back); reason, why, for the person. It opens a request in your conversation where the person approves or declines it, and you're told which. Ask only for what the work needs. Approved, it replaces what that agent had in the app.";

/// The longest reason a card shows, and the longest a grant lasts.
const MAX_REASON: usize = 500;
const MAX_DAYS: i64 = 365;

pub(crate) struct AppGrants;

impl Extension for AppGrants {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }

    fn prompt(&self, _factory: &Factory, inner: &Inner, _agent: &AgentConfig) -> Vec<PromptSection> {
        let person = inner.config.person();
        let text = format!(
            "## App grants\n\nSome of {person}'s apps live at their account rather than in this Claktory, such as their direct messages. An agent uses one only with a grant {person} approved. When they ask you to give an agent access, propose it with app_grants_propose: it opens a request for them to approve or decline. You never approve it yourself, and nothing is given by default.\n\nThe apps installed in this Claktory, such as Charts, start with nothing: no data to read and no agent to use them. {person} doesn't set them up: they tell you what they want (\"have Ingrid keep a chart of her bugs by severity\"), and you set it up with apps_list and apps_set_access, giving the least that does it: the sources it needs (activity, with no message text, for most charts; conversations or an agent's database only when what they want is in there) and the agents that make or keep up its dashboards, with their scopes; then tell those agents what to keep up. Taking away, and giving what isn't private to an app that reaches no site, is applied at once; private data or an app that reaches the internet go in a request for {person} to approve: apps_list says which, so tell them before. Every change shows in their History, where they can undo it. Change what apps read and who uses them only with these tools, never by editing config.json.\n\nWhen {person} asks for an app to be installed or updated, look at it with apps_inspect and ask with apps_install; for its secrets, ask with apps_set_secret (a secret in their vault, or for them to type it: never a value yourself); to undo a change, ask with apps_undo. Each opens a request only {person}'s answer acts on.\n"
        );
        vec![PromptSection { kind: PromptKind::Static, text }]
    }

    fn tools(&self, factory: &Arc<Factory>, agent: &str) -> Vec<Tool> {
        let parameters = json!({
            "type": "object",
            "required": ["agent", "app", "scopes", "reason"],
            "properties": {
                "agent": {"type": "string", "minLength": 1},
                "app": {"type": "string", "enum": user_apps::APPS.iter().map(|app| app.id).collect::<Vec<_>>()},
                "scopes": {"type": "array", "items": {"type": "string"}, "minItems": 1},
                "resources": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": ["kind", "id"],
                        "properties": {"kind": {"type": "string"}, "id": {"type": "string"}},
                    },
                },
                "days": {"type": "integer", "minimum": 1, "maximum": MAX_DAYS},
                "reason": {"type": "string", "minLength": 1},
            },
            "additionalProperties": false,
        });
        let list = json!({
            "type": "object",
            "properties": {"app": {"type": "string"}, "check": {"type": "boolean"}},
            "additionalProperties": false,
        });
        let set = json!({
            "type": "object",
            "required": ["app", "reason"],
            "properties": {
                "app": {"type": "string", "minLength": 1},
                "sources": {"type": "object", "additionalProperties": {"type": "boolean"}},
                "proposal": {"type": "string"},
                "agents": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": ["agent", "scopes"],
                        "properties": {
                            "agent": {"type": "string", "minLength": 1},
                            "scopes": {"type": "array", "items": {"type": "string"}},
                            "hears": {"type": "array", "items": {"type": "string"}},
                        },
                        "additionalProperties": false,
                    },
                },
                "reason": {"type": "string", "minLength": 1},
            },
            "additionalProperties": false,
        });
        let running = json!({
            "type": "object",
            "required": ["app", "running"],
            "properties": {"app": {"type": "string", "minLength": 1}, "running": {"type": "boolean"}},
            "additionalProperties": false,
        });
        let uninstall = json!({
            "type": "object",
            "required": ["app", "reason"],
            "properties": {
                "app": {"type": "string", "minLength": 1},
                "keep_data": {"type": "boolean"},
                "reason": {"type": "string", "minLength": 1, "maxLength": MAX_REASON},
                "proposal": {"type": "string"},
            },
            "additionalProperties": false,
        });
        let source = |more: serde_json::Value| {
            let mut properties = json!({"path": {"type": "string"}, "bundled": {"type": "string"}, "url": {"type": "string"}});
            let mut required = Vec::new();
            if let (Some(properties), serde_json::Value::Object(more)) = (properties.as_object_mut(), more) {
                for (key, value) in more {
                    required.push(key.clone());
                    properties.insert(key, value);
                }
            }
            json!({"type": "object", "required": required, "properties": properties, "additionalProperties": false})
        };
        let inspect = source(json!({}));
        let install = source(json!({
            "sha256": {"type": "string", "minLength": 64, "maxLength": 64},
            "reason": {"type": "string", "minLength": 1, "maxLength": MAX_REASON},
        }));
        let undo = json!({
            "type": "object",
            "required": ["change", "reason"],
            "properties": {"change": {"type": "integer"}, "reason": {"type": "string", "minLength": 1, "maxLength": MAX_REASON}},
            "additionalProperties": false,
        });
        let secret = json!({
            "type": "object",
            "required": ["app", "name", "reason"],
            "properties": {
                "app": {"type": "string", "minLength": 1},
                "name": {"type": "string", "minLength": 1},
                "vault_secret": {"type": "string", "minLength": 1},
                "entry": {"type": "boolean"},
                "reason": {"type": "string", "minLength": 1, "maxLength": MAX_REASON},
            },
            "additionalProperties": false,
        });
        vec![
            super::tool(user_apps::TOOL, "Propose app access", PROPOSE, parameters, super::typed_handler(factory, agent, propose)),
            super::async_tool(factory, agent, INSPECT_TOOL, "Look at an app", INSPECT, inspect, inspect_app),
            super::async_tool(factory, agent, INSTALL_TOOL, "Install an app", INSTALL, install, install_app),
            super::async_tool(factory, agent, UNDO_TOOL, "Undo an app change", UNDO, undo, undo_change),
            super::async_tool(factory, agent, SECRET_TOOL, "Set an app's secret", SECRET, secret, set_secret),
            super::async_tool(factory, agent, RUNNING_TOOL, "Start or stop an app", RUNNING, running, set_running),
            super::async_tool(factory, agent, crate::card_actions::UNINSTALL_TOOL, "Uninstall an app", UNINSTALL, uninstall, uninstall_app),
            super::tool(
                crate::apps::access::LIST_TOOL,
                "Apps",
                crate::apps::access::LIST_DESCRIPTION,
                list,
                super::typed_handler(factory, agent, list_apps),
            ),
            super::async_tool(
                factory,
                agent,
                crate::apps::access::SET_TOOL,
                "Set up an app",
                crate::apps::access::SET_DESCRIPTION,
                set,
                set_access,
            ),
        ]
    }

    fn admin_default(&self) -> bool {
        true
    }
}

#[derive(Deserialize)]
struct ProposeArgs {
    agent: String,
    app: String,
    scopes: Vec<String>,
    #[serde(default)]
    resources: Vec<Resource>,
    #[serde(default)]
    days: Option<i64>,
    reason: String,
}

/// The agent named, by id or else by name, of this Claktory's agents.
fn named(factory: &Factory, wanted: &str) -> Result<(String, String), String> {
    let inner = factory.lock();
    let wanted = wanted.trim();
    if crate::chats::is_chat(wanted) {
        return Err("Only an agent can be given access to an app, not a chat.".to_owned());
    }
    if let Some(agent) = inner.config.agent(wanted) {
        return Ok((agent.id.clone(), agent.name.clone()));
    }
    let matching: Vec<&AgentConfig> = inner.config.agents.iter().filter(|agent| agent.name.eq_ignore_ascii_case(wanted)).collect();
    match matching.as_slice() {
        [agent] => Ok((agent.id.clone(), agent.name.clone())),
        [] => Err(format!("There's no agent \"{wanted}\" in this Claktory.")),
        several => {
            let ids: Vec<&str> = several.iter().map(|agent| agent.id.as_str()).collect();
            Err(format!("More than one agent is called {wanted}: name one by its id ({}).", ids.join(", ")))
        }
    }
}

/// app_grants_propose: checks what Rivet asks for as the service would,
/// and opens the card.
fn propose(factory: &Arc<Factory>, agent: &str, args: ProposeArgs) -> Result<ToolResult, String> {
    only_rivet(factory, agent)?;
    let person = {
        let inner = factory.lock();
        if factory.account.signed_in_as(&inner.config.account).is_none() {
            return Err(format!(
                "This Claktory isn't signed in to {}'s account, so its agents can't be given access to apps there. Nothing was proposed.",
                inner.config.person()
            ));
        }
        inner.config.person().to_owned()
    };
    let (grantee, name) = named(factory, &args.agent)?;
    // A liaison, limited to a pipe, would bridge the other Claktory to the
    // person's app.
    if factory.pipes.contained(&grantee) {
        return Err(format!("{name} is limited to a pipe, so it can't be given access to {person}'s apps. Nothing was proposed."));
    }
    let Some(app) = user_apps::app(args.app.trim()) else {
        let known: Vec<&str> = user_apps::APPS.iter().map(|app| app.id).collect();
        return Err(format!("There's no app \"{}\": the apps are {}.", args.app.trim(), known.join(", ")));
    };
    let mut scopes: Vec<String> = args.scopes.iter().map(|scope| scope.trim().to_owned()).collect();
    scopes.sort();
    scopes.dedup();
    if scopes.is_empty() || scopes.len() > user_apps::MAX_SCOPES {
        return Err(format!("Name 1 to {} scopes.", user_apps::MAX_SCOPES));
    }
    if let Some(unknown) = scopes.iter().find(|scope| !app.scopes.iter().any(|(id, _)| id == scope)) {
        let known: Vec<&str> = app.scopes.iter().map(|(id, _)| *id).collect();
        return Err(format!("{} has no scope \"{unknown}\": its scopes are {}.", app.name, known.join(", ")));
    }
    let mut resources: Vec<Resource> = args
        .resources
        .iter()
        .map(|resource| Resource { kind: resource.kind.trim().to_owned(), id: resource.id.trim().to_owned() })
        .collect();
    resources.sort_by(|a, b| (&a.kind, &a.id).cmp(&(&b.kind, &b.id)));
    resources.dedup();
    if resources.len() > user_apps::MAX_RESOURCES {
        return Err(format!("Name {} resources at most.", user_apps::MAX_RESOURCES));
    }
    if app.needs_resources && resources.is_empty() {
        return Err(format!("Name what it would reach in {} (resources): a grant there that names nothing gives nothing.", app.name));
    }
    if let Some(bad) = resources
        .iter()
        .find(|resource| !app.resource_kinds.contains(&resource.kind.as_str()) || !user_apps::valid_resource_id(&resource.id))
    {
        return Err(format!(
            "\"{}\" \"{}\" isn't something in {}: name {} by their ids.",
            bad.kind,
            bad.id,
            app.name,
            app.resource_kinds.join(", ")
        ));
    }
    let reason = args.reason.trim().to_owned();
    if reason.is_empty() || reason.chars().count() > MAX_REASON {
        return Err(format!("Say why in 1 to {MAX_REASON} characters."));
    }
    let created = now_ms();
    let expires = match args.days {
        None => 0,
        Some(days) if (1..=MAX_DAYS).contains(&days) => created + days * 86_400_000,
        Some(_) => return Err(format!("days is 1 to {MAX_DAYS}, or left out for until {person} takes it back.")),
    };
    if !user_apps::valid_name(&grantee, 64) {
        return Err(format!("{name}'s id can't be named at the account, so it can't be given access."));
    }
    let incarnation = user_apps::incarnation(&factory.home, &grantee).map_err(|error| format!("Couldn't propose it: {error}"))?;
    let card = Card {
        id: format!("g{}", crate::encoding::hex(&crate::vault::crypto::random::<6>())),
        app: app.id.to_owned(),
        agent: grantee.clone(),
        scopes,
        resources,
        expires_ms: expires,
        reason,
        created_ms: created,
    };
    user_apps::open(&factory.store, agent, &incarnation, &card)?;
    let mut text = format!(
        "Opened a request in your conversation for {person} to approve or decline giving {name} access to {}. You'll be told which.",
        app.name
    );
    for (held_app, held_scopes, held_resources) in user_apps::held(&factory.store, &grantee) {
        if held_app == app.id {
            let _ = write!(
                text,
                " {name} already has {} on {} there; approved, this replaces it.",
                held_scopes.join(", "),
                held_resources.iter().map(|resource| resource.id.as_str()).collect::<Vec<_>>().join(", ")
            );
        }
    }
    let details = json!({"app_grant": card});
    Ok(ToolResult::text(text, details))
}

/// apps_list: only Rivet.
fn list_apps(factory: &Arc<Factory>, agent: &str, args: crate::apps::access::ListArgs) -> Result<ToolResult, String> {
    only_rivet_sets(factory, agent)?;
    crate::apps::access::list(factory, agent, args)
}

/// apps_set_access: only Rivet; what needs the person goes on a card
/// (`crate::apps::access`).
async fn set_access(factory: Arc<Factory>, agent: String, args: crate::apps::access::SetArgs) -> Result<ToolResult, String> {
    only_rivet_sets(&factory, &agent)?;
    crate::apps::access::set_access(&factory, &agent, args).await
}

/// apps_set_running's name.
pub(crate) const RUNNING_TOOL: &str = "apps_set_running";

#[derive(Deserialize)]
struct RunningArgs {
    app: String,
    running: bool,
}

/// apps_set_running: only Rivet starts or stops an installed app, as the
/// person's switch does (`Factory::set_app_running`), crashes before
/// forgotten when it starts.
async fn set_running(factory: Arc<Factory>, agent: String, args: RunningArgs) -> Result<ToolResult, String> {
    only_rivet_sets(&factory, &agent)?;
    let wanted = args.app.trim().to_owned();
    if !factory.apps.available() {
        return Err("Apps aren't available in this Claktory yet. Nothing was changed.".to_owned());
    }
    let (installed, was) = {
        let inner = factory.lock();
        let app = inner.config.apps.iter().find(|app| app.id == wanted);
        (app.is_some(), app.is_some_and(|app| app.running))
    };
    if !installed {
        return Err(format!("There's no app \"{wanted}\" installed: apps_list gives their ids. Nothing was changed."));
    }
    let name = factory.apps.manifest(&wanted).map_or_else(|| wanted.clone(), |manifest| manifest.name.clone());
    if !args.running && !was {
        return Ok(ToolResult::text(format!("{name} is stopped already."), json!({"app": wanted, "running": false})));
    }
    let request = v1::SetAppRunning { id: wanted.clone(), running: args.running };
    factory.set_app_running(&request).await.map_err(|error| format!("{error} Nothing was changed."))?;
    let said = if args.running {
        format!("Started {name}: it's starting now, and apps_list shows how it's doing.")
    } else {
        format!("Stopped {name}. It stays installed and set up; its agents can't use it until it starts again.")
    };
    Ok(ToolResult::text(said, json!({"app": wanted, "running": args.running})))
}

#[derive(Deserialize)]
struct UninstallArgs {
    app: String,
    #[serde(default)]
    keep_data: bool,
    reason: String,
    /// An approved proposal that names it (`crate::proposal_grants`).
    #[serde(default)]
    proposal: Option<String>,
}

/// apps_uninstall: asks the person, on a card, to uninstall an app;
/// only their approval does.
async fn uninstall_app(factory: Arc<Factory>, agent: String, args: UninstallArgs) -> Result<ToolResult, String> {
    let (factory, agent) = (&factory, agent.as_str());
    only_rivet_sets(factory, agent)?;
    let wanted = args.app.trim().to_owned();
    let reason = args.reason.split_whitespace().collect::<Vec<_>>().join(" ");
    let (installed, me, person) = {
        let inner = factory.lock();
        let me = inner.config.agent(agent).map(|me| me.name.clone()).unwrap_or_default();
        (inner.config.apps.iter().any(|app| app.id == wanted), me, inner.config.person_capitalized().to_owned())
    };
    if !installed {
        return Err(format!("There's no app \"{wanted}\" installed: apps_list gives their ids. Nothing was asked."));
    }
    if reason.is_empty() {
        return Err(format!("Give reason: why, in a sentence {person} reads in the request. Nothing was asked."));
    }
    let name = factory.apps.manifest(&wanted).map_or_else(|| wanted.clone(), |manifest| manifest.name.clone());
    let data = if args.keep_data { "what it stored is kept for a later install" } else { "what it stored is deleted too" };
    let description = format!(
        "{me} asks to uninstall {name}: it stops, and it's removed with its setup (what it reads and which agents use it); {data}. Its secrets stay in your vault."
    );
    let action = crate::card_actions::Action::UninstallApp { app: wanted, keep_data: args.keep_data };
    crate::card_actions::ask_or_proposed(
        factory,
        agent,
        &format!("Uninstall {name}"),
        &description,
        &reason,
        &action,
        args.proposal.as_deref(),
    )
    .await
}

/// B22's tools: installing or updating an app, undoing a change to one,
/// and its secrets, each on a card (`crate::card_actions::apps`).
pub(crate) const INSPECT_TOOL: &str = "apps_inspect";
pub(crate) const INSTALL_TOOL: &str = "apps_install";
pub(crate) const UNDO_TOOL: &str = "apps_undo";
pub(crate) const SECRET_TOOL: &str = "apps_set_secret";

#[derive(Deserialize)]
struct InspectArgs {
    #[serde(default)]
    path: String,
    #[serde(default)]
    bundled: String,
    #[serde(default)]
    url: String,
}

/// Where the app is read from: exactly one of a file, Claktory's own and a
/// GitHub link.
#[derive(Default)]
struct Source {
    path: String,
    bundled: String,
    link: String,
}

impl Source {
    fn from(&self) -> crate::card_actions::apps::From<'_> {
        crate::card_actions::apps::From { path: &self.path, bundled: &self.bundled, link: &self.link }
    }
}

fn source_of(path: &str, bundled: &str, url: &str, nothing: &str) -> Result<Source, String> {
    let (path, bundled, url) = (path.trim(), bundled.trim(), url.trim());
    match (path.is_empty(), bundled.is_empty(), url.is_empty()) {
        (false, true, true) => {
            if !std::path::Path::new(path).is_absolute() {
                return Err(format!("Give the app file's whole path, from /. {nothing}"));
            }
            Ok(Source { path: path.to_owned(), ..Source::default() })
        }
        (true, false, true) => Ok(Source { bundled: bundled.to_owned(), ..Source::default() }),
        (true, true, false) => {
            crate::apps::link::parse(url).map_err(|why| format!("{why} {nothing}"))?;
            Ok(Source { link: url.to_owned(), ..Source::default() })
        }
        _ => Err(format!(
            "Name the app with path (a .clapp file), bundled (one of Claktory's own) or url (a GitHub link), one of them. {nothing}"
        )),
    }
}

/// What an app can reach, for Rivet: as Marketplace → Apps reviews it. A
/// GitHub release's is fenced as untrusted, with what GitHub says of
/// it, since its developer wrote all of it; what Claktory itself checked
/// follows the fence.
fn permissions_text(factory: &Factory, permissions: &v1::AppPermissions) -> String {
    let text = review_text(permissions);
    let Some(origin) = &permissions.origin else { return text };
    let mut github = text;
    let _ = write!(github, "\nFrom GitHub: the repository {}, release {}", origin.repository, origin.tag);
    if origin.published_ms > 0 {
        let _ = write!(github, ", published {}", day(origin.published_ms));
    }
    github.push('.');
    if !origin.moved_from.is_empty() {
        let _ = write!(github, " It was installed from {}, which GitHub now calls {}.", origin.moved_from, origin.repository);
    }
    if !origin.says_by.is_empty() {
        let _ = write!(github, " Its file says it's by {}.", origin.says_by);
    }
    let person = factory.person_capitalized();
    let fenced = crate::extensions::web::fence::fenced("a GitHub release", "its developer", &person, &github);
    let immutable = if origin.immutable {
        "GitHub marks the release immutable: its files can't be replaced."
    } else {
        "The release isn't immutable on GitHub: its developer can replace its files."
    };
    let key = match v1::AppKeyMatch::try_from(origin.key_match) {
        Ok(v1::AppKeyMatch::Link) => "the key in the link it was given",
        Ok(v1::AppKeyMatch::Installed) => "the key of the version installed",
        _ => "a key nothing vouches for yet: the person can check the fingerprint with its developer",
    };
    format!(
        "{fenced}\nClaktory checked: its file's sha256 is {} and is what GitHub lists; its version is its release's tag; it's signed by {key} (fingerprint {}). {immutable} The file is kept an hour for apps_install.",
        permissions.sha256, origin.key_fingerprint
    )
}

/// "3 Mar 2026", in this computer's time zone.
fn day(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .map(|at| at.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%-d %b %Y").to_string())
        .unwrap_or_default()
}

fn review_text(permissions: &v1::AppPermissions) -> String {
    let tier = match v1::AppTier::try_from(permissions.tier) {
        Ok(v1::AppTier::Claktory) => "made by Claktory".to_owned(),
        _ => format!("signed by its developer's key {}", permissions.publisher_key),
    };
    let publisher = if permissions.publisher.is_empty() { String::new() } else { format!(" by {}", permissions.publisher) };
    let mut text = format!(
        "{} {} (app \"{}\"){publisher}, {tier}. Its file's sha256: {}.\n",
        permissions.name, permissions.version, permissions.id, permissions.sha256
    );
    if !permissions.description.is_empty() {
        let _ = writeln!(text, "{}", permissions.description);
    }
    if permissions.installed_version.is_empty() {
        text.push_str("Not installed: installing it is a new install.\n");
    } else if permissions.installed_version == permissions.version {
        let _ = writeln!(text, "Version {} is installed: this would install it again.", permissions.installed_version);
    } else {
        let _ = writeln!(text, "Version {} is installed: this updates it.", permissions.installed_version);
    }
    if permissions.hosts.is_empty() {
        text.push_str("Internet: none; it reaches no site.\n");
    } else {
        let _ = writeln!(text, "Internet: it can reach {}.", permissions.hosts.join(", "));
    }
    for scope in &permissions.scopes {
        let tools = if scope.tools.is_empty() { "none".to_owned() } else { scope.tools.join(", ") };
        let _ = writeln!(text, "Scope {}: {} (tools: {tools}).", scope.id, scope.label);
    }
    for event in &permissions.events {
        let _ = writeln!(text, "Event {}: {}.", event.kind, event.label);
    }
    for secret in &permissions.secrets {
        let label = if secret.label.is_empty() { &secret.name } else { &secret.label };
        let _ = writeln!(text, "Its setup asks for a secret, {}: {label}.", secret.name);
    }
    for source in &permissions.sources {
        let _ = writeln!(text, "It asks to read {}: {} (not given by installing).", source.label, source.holds);
    }
    let _ = writeln!(text, "Memory up to {} MB; storage up to {} MB.", permissions.memory_mb, permissions.storage_mb);
    if !permissions.added.is_empty() {
        let _ = writeln!(text, "New in this version: {}.", permissions.added.join("; "));
    }
    text.trim_end().to_owned()
}

/// apps_inspect: the app's review, writing nothing.
async fn inspect_app(factory: Arc<Factory>, agent: String, args: InspectArgs) -> Result<ToolResult, String> {
    only_rivet_sets(&factory, &agent)?;
    let source = source_of(&args.path, &args.bundled, &args.url, "Nothing was read.")?;
    let permissions = crate::card_actions::apps::review(&factory, source.from(), "").await?;
    let text = format!("{}\nTo ask the person to install it, use apps_install with this sha256.", permissions_text(&factory, &permissions));
    let details = json!({
        "id": permissions.id, "name": permissions.name, "version": permissions.version, "sha256": permissions.sha256,
        "installed_version": permissions.installed_version, "hosts": permissions.hosts,
    });
    Ok(ToolResult::text(text, details))
}

#[derive(Deserialize)]
struct InstallArgs {
    #[serde(default)]
    path: String,
    #[serde(default)]
    bundled: String,
    #[serde(default)]
    url: String,
    sha256: String,
    reason: String,
}

/// apps_install: the install card, bound to the file reviewed now.
async fn install_app(factory: Arc<Factory>, agent: String, args: InstallArgs) -> Result<ToolResult, String> {
    let (factory, agent) = (&factory, agent.as_str());
    only_rivet_sets(factory, agent)?;
    let source = source_of(&args.path, &args.bundled, &args.url, "Nothing was asked.")?;
    let reason = args.reason.split_whitespace().collect::<Vec<_>>().join(" ");
    let person = factory.person_capitalized();
    if reason.is_empty() {
        return Err(format!("Give reason: why, in a sentence {person} reads in the request. Nothing was asked."));
    }
    // A link's file is the one apps_inspect downloaded and kept, by its
    // sha256: never downloaded again here.
    let permissions = crate::card_actions::apps::review(factory, source.from(), args.sha256.trim())
        .await
        .map_err(|why| format!("{why} Nothing was asked."))?;
    if !permissions.sha256.eq_ignore_ascii_case(args.sha256.trim()) {
        return Err("That app's file isn't the one with that sha256 (it changed since you looked, or it's another): look at it again with apps_inspect. Nothing was asked.".to_owned());
    }
    if crate::card_actions::apps::installed_sha(factory, &permissions.id) == permissions.sha256 {
        return Err(format!("{} {} is installed already, from this very file. Nothing was asked.", permissions.name, permissions.version));
    }
    let me = factory.agent_name(agent);
    let words = crate::card_actions::apps::source_words(source.from(), &permissions);
    let (title, description) = if permissions.installed_version.is_empty() {
        (
            format!("Install {} {}", permissions.name, permissions.version),
            format!(
                "{me} asks to install {} {} from {words}. Once installed, it runs with nothing to read and no agents using it. {me} asks you for those separately.",
                permissions.name, permissions.version
            ),
        )
    } else {
        let added = if permissions.added.is_empty() {
            "It can reach nothing it couldn't before.".to_owned()
        } else {
            format!("New in this version: {}.", permissions.added.join("; "))
        };
        (
            format!("Update {} from {} to {}", permissions.name, permissions.installed_version, permissions.version),
            format!(
                "{me} asks to update {} from {} to {}, from {words}. {added} What it reads and which agents use it stay as they are.",
                permissions.name, permissions.installed_version, permissions.version
            ),
        )
    };
    let install = crate::card_actions::apps::install(factory, source.from(), permissions);
    let card = install.card.clone();
    let action = crate::card_actions::Action::InstallApp(Box::new(install));
    let mut asked = crate::card_actions::ask(factory, agent, &title, &description, &reason, &action)?;
    asked.details["app_install"] = json!(card);
    Ok(asked)
}

#[derive(Deserialize)]
struct UndoArgs {
    change: i64,
    reason: String,
}

/// apps_undo: a card to undo the change, as the person's Undo would.
async fn undo_change(factory: Arc<Factory>, agent: String, args: UndoArgs) -> Result<ToolResult, String> {
    let (factory, agent) = (&factory, agent.as_str());
    only_rivet_sets(factory, agent)?;
    let reason = args.reason.split_whitespace().collect::<Vec<_>>().join(" ");
    let person = factory.person_capitalized();
    if reason.is_empty() {
        return Err(format!("Give reason: why, in a sentence {person} reads in the request. Nothing was asked."));
    }
    let change = crate::card_actions::apps::check_undo(factory, args.change)
        .map_err(|why| why.replace(": dismiss this request.", ". Nothing was asked."))?;
    let names = crate::apps::changes::agent_names(factory);
    let me = factory.agent_name(agent);
    let changed = change.title(&names);
    let ago = age(change.at, now_ms());
    let title = format!("Undo a change to {}", change.labels.app);
    let description = format!(
        "{me} asks to undo this change to {}, made {ago}: {changed}. What hasn't changed since goes back to how it was before. Anything changed since stays as it is.",
        change.labels.app
    );
    let action = crate::card_actions::Action::UndoAppChange { change: change.id };
    crate::card_actions::ask(factory, agent, &title, &description, &reason, &action)
}

/// "3 h ago", as the app's formatAge says it.
fn age(since: i64, now: i64) -> String {
    let minutes = (now - since).max(0) / 60_000;
    match minutes {
        0 => "less than a minute ago".to_owned(),
        1..60 => format!("{minutes} min ago"),
        60..2880 => format!("{} h ago", minutes / 60),
        _ => format!("{} d ago", minutes / 1440),
    }
}

#[derive(Deserialize)]
struct SecretArgs {
    app: String,
    name: String,
    #[serde(default)]
    vault_secret: Option<String>,
    #[serde(default)]
    entry: bool,
    reason: String,
}

/// apps_set_secret: a card to give the app a vault secret, or for the
/// person to type it. No value ever comes from Rivet.
async fn set_secret(factory: Arc<Factory>, agent: String, args: SecretArgs) -> Result<ToolResult, String> {
    use crate::card_actions::apps::{self, Secret, VaultSecret};
    let (factory, agent) = (&factory, agent.as_str());
    only_rivet_sets(factory, agent)?;
    let person = factory.person_capitalized();
    let reason = args.reason.split_whitespace().collect::<Vec<_>>().join(" ");
    if reason.is_empty() {
        return Err(format!("Give reason: why, in a sentence {person} reads in the request. Nothing was asked."));
    }
    let wanted = args.app.trim();
    let Some((sha256, hosts, manifest)) = apps::app_now(factory, wanted) else {
        return Err(format!("There's no app \"{wanted}\" installed: apps_list gives their ids. Nothing was asked."));
    };
    let name = args.name.trim();
    let Some(spec) = manifest.secret(name) else {
        let names: Vec<&str> = manifest.secrets.iter().map(|secret| secret.name.as_str()).collect();
        return Err(if names.is_empty() {
            format!("{} asks for no secrets. Nothing was asked.", manifest.name)
        } else {
            format!("{} has no secret \"{name}\": it asks for {}. Nothing was asked.", manifest.name, names.join(", "))
        });
    };
    let label = if spec.label.is_empty() { spec.name.clone() } else { crate::apps::lower_first(&spec.label) };
    let me = factory.agent_name(agent);
    let goes = apps::where_it_goes(&manifest.name, &hosts);
    let vault_secret = args.vault_secret.as_deref().map(str::trim).filter(|wanted| !wanted.is_empty());
    let (secret, title, description) = match (vault_secret, args.entry) {
        (Some(wanted), false) => {
            let Some(kept) = apps::vault_secret(factory, wanted) else {
                return Err(format!("There's no secret \"{wanted}\" in {person}'s vault. Nothing was asked."));
            };
            if let Some(why) = apps::unfit(&kept, &person) {
                return Err(format!("{why} Nothing was asked."));
            }
            let secret = Secret {
                app: manifest.id.clone(),
                name: spec.name.clone(),
                sha256,
                hosts,
                vault: Some(VaultSecret { id: kept.id.clone(), name: kept.name.clone() }),
                card: String::new(),
            };
            let title = format!("Give {} the secret {}", manifest.name, kept.name);
            let description = format!(
                "{me} asks to give your secret {} to {} as its {label}. {goes} The value stays with your secrets, and {} reads it from there.",
                kept.name, manifest.name, manifest.name
            );
            (secret, title, description)
        }
        (None, true) => {
            let card = apps::entry_card(&manifest, &manifest.id, &spec.name, &hosts);
            let secret = Secret { app: manifest.id.clone(), name: spec.name.clone(), sha256, hosts, vault: None, card };
            let title = format!("{} asks for its {label}", manifest.name);
            let description = format!(
                "{me} asks you to type {}'s {label} here. {goes} It's kept with your secrets and given to {} alone. {me} never sees it.",
                manifest.name, manifest.name
            );
            (secret, title, description)
        }
        _ => {
            return Err(
                "Say where the secret comes from: vault_secret, a secret's name in the vault, or entry: true for the person to type it. Never its value. Nothing was asked."
                    .to_owned(),
            );
        }
    };
    let card = secret.card.clone();
    let action = crate::card_actions::Action::AppSecret(Box::new(secret));
    let mut asked = crate::card_actions::ask(factory, agent, &title, &description, &reason, &action)?;
    if !card.is_empty() {
        asked.details["app_secret"] = json!(card);
    }
    Ok(asked)
}

/// Only Rivet sets apps up: the settings' admin agent, whoever calls.
fn only_rivet_sets(factory: &Factory, agent: &str) -> Result<(), String> {
    let inner = factory.lock();
    super::caller(&inner.config, agent)?;
    if crate::proposals::rivet(&inner.config).is_some_and(|rivet| rivet.id == agent) {
        Ok(())
    } else {
        Err("Only Rivet, the admin agent, sets up the person's apps. Nothing was changed.".to_owned())
    }
}

/// Only Rivet proposes: the settings' admin agent, whoever calls.
fn only_rivet(factory: &Factory, agent: &str) -> Result<(), String> {
    let inner = factory.lock();
    super::caller(&inner.config, agent)?;
    if crate::proposals::rivet(&inner.config).is_some_and(|rivet| rivet.id == agent) {
        Ok(())
    } else {
        Err("Only Rivet, the admin agent, proposes access to the person's apps. Nothing was proposed.".to_owned())
    }
}

