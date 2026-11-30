//! Own checkout: the agent works in a copy-on-write checkout of its
//! project's git repository of its own, on its own branch, and lands its
//! work with `tree_land`. The checkouts themselves are `crate::trees`; the
//! runner makes one before a run (`Factory::ensure_checkout`) and points the
//! agent's tools at it (`runner::places`).

pub(crate) mod caches;

use std::path::Path;
use std::sync::Arc;

use factory_agent::{Tool, ToolResult};
use serde_json::json;

use super::{Extension, Manifest, PromptSection};
use crate::config::AgentConfig;
use crate::factory::{Factory, Inner};
use crate::home::Home;
use crate::trees;

pub(crate) const ID: &str = "tree";

static MANIFEST: Manifest = Manifest {
    id: ID,
    name: "Own checkout",
    icon: "git-branch",
    description: "Gives it its own copy of the project's code, so agents working at the same time don't get in each other's way. It merges its work back when it's ready. For projects kept in git.",
    default_enabled: true,
    options: &[],
};

const NEVER: &str = "Never make a git worktree, clone or copy of the repository yourself.";

const LAND: &str = "Land your work on the main checkout's branch, or on the branch onto (such as \"org\": one the repository has, with no checkout on it). Commit first. With nothing ahead of you and no project check, it lands at once and says how it went; otherwise your branch joins the line for that branch and you hear in an event when it lands or why it didn't. In its turn Claktory rebases your checkout onto the branch, runs the project's check if it has one, and fast-forwards the branch. It refuses a branch that would put files back to versions the branch had before (undoing others' work); allow_rewinds: true lands it anyway, only for a revert you mean. item: the checklist item the work is for (12 for #12, or Ana#12 for one assigned to you on Ana's checklist): what lands is recorded on it, and with none it's recorded on your one item in progress, if you have just one. cancel: true leaves the line.";

const QUEUE: &str =
    "The lines of branches waiting to land in your repository: who is in each, since when, what's running now, and any hold.";

const HOLD: &str = "Hold landing on a branch (target; the main checkout's branch if left out) with a reason: its line lands only the agents or branches in allow until you lift the hold with off: true. Queued agents are told when a hold starts and ends. project (an id or name) holds that project's repositories instead of your own. Only the person, an admin agent or an agent that leads others in the project may.";

const FETCH: &str = "Bring branches of the repository on Claktory's computer to your checkout's, as home/<branch> (git rebase home/org), now and each time you start working: main, your team's there and those you name in branches.";

pub(crate) struct Tree;

impl Extension for Tree {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }

    fn prompt(&self, factory: &Factory, inner: &Inner, agent: &AgentConfig) -> Vec<PromptSection> {
        if let Some(plan) = crate::computers::checkouts::plan(factory, &inner.config, agent) {
            return vec![PromptSection::static_text(crate::computers::checkouts::section(factory, &inner.config, agent, &plan, NEVER))];
        }
        let source = crate::runner::source_folder(&factory.home, &inner.config, agent);
        vec![PromptSection::static_text(section(&factory.home, &agent.id, &source))]
    }

    fn tools(&self, factory: &Arc<Factory>, agent: &str) -> Vec<Tool> {
        // Only an agent whose folder is in a git repository can have a checkout to land.
        let in_repo = {
            let inner = factory.lock();
            inner.config.agent(agent).is_some_and(|me| {
                trees::plan(&factory.home, agent, &crate::runner::source_folder(&factory.home, &inner.config, me)).is_ok()
            })
        };
        if !in_repo {
            let admin = factory.lock().config.agent(agent).is_some_and(crate::proposals::is_admin);
            return if admin { vec![hold(factory, agent)] } else { Vec::new() };
        }
        let handler: factory_agent::Handler = super::agent_handler(factory, agent, move |factory, agent, args| async move {
            let factory = super::live(factory)?;
            if args.get("cancel").and_then(serde_json::Value::as_bool).unwrap_or(false) {
                return Ok(ToolResult::text(trees::queue::cancel(&factory, &agent), json!({})));
            }
            let allow_rewinds = args.get("allow_rewinds").and_then(serde_json::Value::as_bool).unwrap_or(false);
            let (onto, item) = (text(&args, "onto"), text(&args, "item"));
            let text = trees::queue::land(&factory, &agent, onto.as_deref(), allow_rewinds, item.as_deref())
                .await
                .map_err(factory_agent::Error::Other)?;
            Ok(ToolResult::text(text, json!({})))
        });
        let parameters = json!({
            "type": "object",
            "properties": {
                "allow_rewinds": {"type": "boolean"},
                "onto": {"type": "string"},
                "item": {"type": "string"},
                "cancel": {"type": "boolean"},
            },
            "additionalProperties": false,
        });
        let mut tools = vec![super::tool("tree_land", "Land work", LAND, parameters, handler)];
        let handler: factory_agent::Handler = super::agent_handler(factory, agent, move |factory, agent, _args| async move {
            let factory = super::live(factory)?;
            let text = trees::queue::listing(&factory, &agent).await.map_err(factory_agent::Error::Other)?;
            Ok(ToolResult::text(text, json!({})))
        });
        let parameters = json!({"type": "object", "properties": {}, "additionalProperties": false});
        tools.push(super::tool("tree_queue", "Landing queue", QUEUE, parameters, handler));
        tools.push(hold(factory, agent));
        if factory.computers.there(factory, agent).is_some() {
            let handler: factory_agent::Handler = super::agent_handler(factory, agent, move |factory, agent, args| async move {
                let branches: Vec<String> = args
                    .get("branches")
                    .and_then(serde_json::Value::as_array)
                    .map(|names| names.iter().filter_map(serde_json::Value::as_str).map(|name| name.trim().to_owned()).collect())
                    .unwrap_or_default();
                let factory = super::live(factory)?;
                let text = crate::computers::checkouts::fetch(&factory, &agent, &branches).await.map_err(factory_agent::Error::Other)?;
                Ok(ToolResult::text(text, json!({})))
            });
            let parameters = json!({
                "type": "object",
                "properties": {"branches": {"type": "array", "items": {"type": "string"}}},
                "additionalProperties": false,
            });
            tools.push(super::tool("tree_fetch", "Fetch branches", FETCH, parameters, handler));
        }
        tools
    }
}

/// tree_hold.
fn hold(factory: &Arc<Factory>, agent: &str) -> Tool {
    let handler: factory_agent::Handler = super::agent_handler(factory, agent, move |factory, agent, args| async move {
        let factory = super::live(factory)?;
        let off = args.get("off").and_then(serde_json::Value::as_bool).unwrap_or(false);
        let allow: Vec<String> = args
            .get("allow")
            .and_then(serde_json::Value::as_array)
            .map(|names| names.iter().filter_map(serde_json::Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default();
        let reason = text(&args, "reason").unwrap_or_default();
        let (project, target) = (text(&args, "project"), text(&args, "target"));
        let text = trees::queue::hold_tool(&factory, &agent, project.as_deref(), target.as_deref(), off, reason, allow)
            .await
            .map_err(factory_agent::Error::Other)?;
        Ok(ToolResult::text(text, json!({})))
    });
    let parameters = json!({
        "type": "object",
        "properties": {
            "target": {"type": "string"},
            "reason": {"type": "string"},
            "allow": {"type": "array", "items": {"type": "string"}},
            "off": {"type": "boolean"},
            "project": {"type": "string"},
        },
        "additionalProperties": false,
    });
    super::tool("tree_hold", "Hold landing", HOLD, parameters, handler)
}

/// The argument `name`, trimmed, when it's there and not empty.
fn text(args: &serde_json::Value, name: &str) -> Option<String> {
    args.get(name).and_then(serde_json::Value::as_str).map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned)
}

/// What the agent's system prompt says of its checkout, as things are now.
pub(crate) fn section(home: &Home, agent: &str, source: &Path) -> String {
    let checkout = match trees::plan(home, agent, source) {
        Ok(checkout) => checkout,
        Err(why) => {
            return format!(
                "## Own checkout\n\nYou have no checkout of your own: {why}, so you work in {} directly. {NEVER}\n",
                source.display()
            );
        }
    };
    if !checkout.exists() {
        let why = trees::failure(&checkout).unwrap_or_else(|| "it isn't made yet".to_owned());
        return format!(
            "## Own checkout\n\nYou have no checkout of your own: making it failed ({why}), so you work in {} directly. {NEVER}\n",
            source.display()
        );
    }
    let repo = checkout.repo.display();
    // Outside any sandbox: symbolic-ref only reads, and SAFE_GIT leaves it
    // nothing planted to run; a git that can't be trusted then reads it
    // contained (`crate::programs`), or not at all.
    let main = crate::programs::git(home).ok().and_then(|git| trees::main_branch(&checkout.repo, &git));
    let on = main.as_deref().map(|main| format!(", on {main}")).unwrap_or_default();
    let main = main.unwrap_or_else(|| "the main branch".to_owned());
    format!(
        "## Own checkout

You work in your own checkout of the repository at {repo}: {folder}, on the branch {branch}. It's yours alone: it holds only what git tracks, so its build output (target/, node_modules/…) starts empty and the first build there is a full one, then stays between runs, unless it outgrows the build-cache budget while you're idle: then it's cleared, and you're told. The main checkout, {repo}{on}, is the person's and other agents': read it, but never change it, with bash either. {NEVER}

Commit your work here. To land it, test, then call tree_land: it rebases your branch onto {main} (your branch and {main} share one repository) and fast-forwards {main} in the main checkout to it. When others are landing, or the project has a check to run first, your branch waits in line (tree_queue shows it) and you hear in an event how it went; leave your checkout as it is until then. To land on another branch, such as org, call tree_land with onto: \"org\": it lands on that branch, which must be there, with no checkout on it.
",
        folder = checkout.folder.display(),
        branch = checkout.branch,
    )
}
