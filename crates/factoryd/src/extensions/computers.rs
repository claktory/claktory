//! The Computers extension: an agent asks the person to add a computer
//! for agents to work on (over ssh too) and to place agents on one, each in
//! a request in its conversation the person approves
//! (`crate::computers::requests`). Admin agents such as Rivet have it unless
//! it's turned off; another agent only when it's turned on, and then only
//! for itself and the agents of its own project.

use std::sync::Arc;

use factory_agent::{Tool, ToolResult};
use serde::Deserialize;
use serde_json::json;

use super::{Extension, Manifest, PromptSection, async_tool};
use crate::computers::org_create;
use crate::computers::requests::{self, ADD_TOOL, LIST_TOOL, PLACE_TOOL};
use crate::config::AgentConfig;
use crate::factory::{Factory, Inner};

pub(crate) const ID: &str = "computers";

static MANIFEST: Manifest = Manifest {
    id: ID,
    name: "Computers",
    icon: "server",
    description: "Lets it ask you to add computers for agents to work on, over ssh too, and to move agents onto them. You approve each in a request.",
    default_enabled: false,
    options: &[],
};

const LIST: &str = "List the computers agents work on besides this one (home): each with its id, whether it's connected, waiting to join or offline, its host name and system, its ssh address if it has one, and the agents on it.";
const ADD: &str = "Ask the person to add a computer for agents to work on, in a request in your conversation. name: what to show it by, such as \"Build box\". ssh: where to ssh to, as typed after ssh (user@host, or an alias from the person's ssh config, with :port if it needs one), to have Claktory join it over ssh with the person's own keys once they approve; leave it out to have the person run the command to join it on the computer themselves. reason: why, in a sentence for the person. The request shows where ssh resolves it and the host's key; nothing is added until the person approves, and you never see the command or its code. You're told when it waits to join, then when it joins or why not. Asking again replaces your request still waiting.";
const ORG_CREATE: &str = "Admin agents only. Ask the person to create an organization on a server they reach over ssh, in a request in your conversation. servers: exactly one, as typed after ssh (user@host, or an alias from the person's ssh config, with :port if it needs one); the organization's Claktory starts there, and other servers are added from the organization once it runs. starter: the full path of the starter file the organization's provider gave the person (such as ~/Downloads/acme-claktory-starter.json); Claktory reads it, you never do. reason: why, in a sentence for the person. The request shows the organization and the server; nothing happens until the person approves. Approved, Claktory keeps the starter file in the vault and deletes yours, joins the server, starts the organization's Claktory, waits for its door, and hands the server over to it; you're told how it goes. A server without Podman or Docker gets a command on the request for the person to run there: never install one yourself.";
const PLACE: &str = "Ask the person to move an agent onto another computer, in a request in your conversation. agent: its id or name (yourself, or an agent of your project; an admin agent may name any agent but an admin). computer: the computer's id or name from computers_list, or \"home\" to bring it back to this computer, which needs no request. reason: why, in a sentence for the person. The request shows what goes with it (its checkout with the repository's history, the secrets its commands use there); its conversation, memory, checklist and database stay here. It moves once the person approves, when it's idle with no background task running.";

pub(crate) struct Computers;

impl Extension for Computers {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }

    fn prompt(&self, _factory: &Factory, inner: &Inner, agent: &AgentConfig) -> Vec<PromptSection> {
        let person = inner.config.person();
        let mut text = format!(
            "## Computers\n\nAgents can work on other computers {person} has (a build box, a server), while their conversations stay here. computers_list lists them. computers_add asks {person} to add one, joined over ssh with their own keys if you give where; computers_place asks them to move an agent onto one, or brings it home. Each asks in a request {person} approves; nothing changes before. Ask only when {person} wants it.\n"
        );
        if crate::proposals::is_admin(agent) {
            text.push_str(&format!(
                "\norg_create asks {person} to create an organization on their server from the starter file its provider gave them: name only the file's path, and never open, copy or show it, since it holds the key to the organization's door. Ask them to pick the file and approve soon: until then it's in their Downloads.\n"
            ));
        }
        vec![PromptSection::static_text(text)]
    }

    fn tools(&self, factory: &Arc<Factory>, agent: &str) -> Vec<Tool> {
        let none = json!({"type": "object", "properties": {}, "additionalProperties": false});
        let add = json!({
            "type": "object",
            "required": ["name", "reason"],
            "properties": {
                "name": {"type": "string", "minLength": 1},
                "ssh": {"type": "string"},
                "reason": {"type": "string"},
            },
            "additionalProperties": false,
        });
        let place = json!({
            "type": "object",
            "required": ["agent", "computer", "reason"],
            "properties": {
                "agent": {"type": "string", "minLength": 1},
                "computer": {"type": "string", "minLength": 1},
                "reason": {"type": "string"},
            },
            "additionalProperties": false,
        });
        let mut tools = vec![
            async_tool(factory, agent, LIST_TOOL, "List computers", LIST, none, list),
            async_tool(factory, agent, ADD_TOOL, "Add a computer", ADD, add, add_computer),
            async_tool(factory, agent, PLACE_TOOL, "Move an agent", PLACE, place, place_agent),
        ];
        if factory.lock().config.agent(agent).is_some_and(crate::proposals::is_admin) {
            let org = json!({
                "type": "object",
                "required": ["servers", "starter", "reason"],
                "properties": {
                    "servers": {"type": "array", "items": {"type": "string", "minLength": 1}, "minItems": 1},
                    "starter": {"type": "string", "minLength": 1},
                    "reason": {"type": "string"},
                },
                "additionalProperties": false,
            });
            tools.push(async_tool(factory, agent, org_create::TOOL, "Create an organization", ORG_CREATE, org, create_org));
        }
        tools
    }

    fn admin_default(&self) -> bool {
        true
    }
}

#[derive(Deserialize)]
struct ListArgs {}

#[derive(Deserialize)]
struct AddArgs {
    name: String,
    #[serde(default)]
    ssh: String,
    #[serde(default)]
    reason: String,
}

#[derive(Deserialize)]
struct PlaceArgs {
    agent: String,
    computer: String,
    #[serde(default)]
    reason: String,
}

#[derive(Deserialize)]
struct OrgArgs {
    servers: Vec<String>,
    starter: String,
    #[serde(default)]
    reason: String,
}

async fn list(factory: Arc<Factory>, _agent: String, _args: ListArgs) -> Result<ToolResult, String> {
    Ok(requests::list(&factory))
}

async fn add_computer(factory: Arc<Factory>, agent: String, args: AddArgs) -> Result<ToolResult, String> {
    requests::ask_add(&factory, &agent, &args.name, &args.ssh, &args.reason).await
}

async fn place_agent(factory: Arc<Factory>, agent: String, args: PlaceArgs) -> Result<ToolResult, String> {
    requests::ask_place(&factory, &agent, &args.agent, &args.computer, &args.reason).await
}

async fn create_org(factory: Arc<Factory>, agent: String, args: OrgArgs) -> Result<ToolResult, String> {
    org_create::ask(&factory, &agent, &args.servers, &args.starter, &args.reason).await
}
