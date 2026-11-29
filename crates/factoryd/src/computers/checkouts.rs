//! A placed agent's own checkout, there: the "tree" extension's checkout,
//! made on the computer the agent works on instead of beside the main
//! checkout here.
//!
//! The worker keeps a bare repository of each project's repository there,
//! holding home's main branch as home last sent it, and the agent's checkout
//! is a worktree of it on the agent's branch (`repos`). Home sends main as a
//! git bundle when the agent starts working and when it lands, only what
//! the worker lacks. `tree_land` brings the agent's branch home as a bundle
//! too, checked object by object as git fetches it into the main checkout's
//! repository, and lands it as any checkout's (`trees::land_tip`).
//!
//! Which agents have one there is kept in factory.db (`SCHEMA`); a checkout
//! that couldn't be made isn't tried again until Claktory restarts.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use iroh::endpoint::Connection;
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

use super::{Offline, There, repos, wire};
use crate::config::{AgentConfig, Config};
use crate::factory::Factory;
use crate::trees::{self, git};

pub(crate) const SCHEMA: &str = "
-- Agents on another computer with their own checkout there: the computer,
-- and the main checkout's repository here it's of.
CREATE TABLE remote_checkouts (
    agent TEXT PRIMARY KEY,
    computer TEXT NOT NULL,
    repo TEXT NOT NULL
);
";

/// The most a branch a worker sends home may hold, in bytes.
pub(super) const LAND_MOST: u64 = 2 * 1024 * 1024 * 1024;

/// An agent's checkout there, made or not.
pub(crate) struct Plan {
    pub(crate) there: There,
    pub(crate) agent: String,
    /// The checkout it would have here: its repository, branch and where
    /// in it the agent works.
    pub(crate) checkout: trees::Checkout,
    /// The repository's name there (`repos/<key>.git`).
    pub(super) key: String,
    /// The checkout's folder name there (`trees/<agent>/<name>`).
    pub(super) name: String,
}

impl Plan {
    /// The checkout's top folder there.
    fn tree(&self) -> PathBuf {
        self.there.root.join("trees").join(&self.agent).join(&self.name)
    }

    /// Where the agent works there: the same place in the checkout as its
    /// folder is in the repository here.
    pub(crate) fn folder(&self) -> PathBuf {
        let inside = self.checkout.folder.strip_prefix(&self.checkout.tree).unwrap_or(Path::new(""));
        if inside.as_os_str().is_empty() { self.tree() } else { self.tree().join(inside) }
    }

    pub(super) fn repo(&self) -> String {
        self.checkout.repo.to_string_lossy().into_owned()
    }
}

/// The checkout `agent` would have on its computer: when it's placed, its
/// "tree" extension is on, it isn't contained, and its folder here is in a
/// git repository.
pub(crate) fn plan(factory: &Factory, config: &Config, agent: &AgentConfig) -> Option<Plan> {
    plan_on(factory, config, agent, factory.computers.there(factory, &agent.id)?)
}

/// The checkout `agent` would have on the computer `there`.
pub(super) fn plan_on(factory: &Factory, config: &Config, agent: &AgentConfig, there: There) -> Option<Plan> {
    if !crate::extensions::enabled(agent, crate::extensions::tree::ID) || factory.pipes.contained(&agent.id) {
        return None;
    }
    let checkout = trees::plan(&factory.home, &agent.id, &crate::runner::source_folder(&factory.home, config, agent)).ok()?;
    let name: String = checkout
        .tree
        .file_name()
        .map(|name| name.to_string_lossy().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).collect())
        .unwrap_or_default();
    let name = name.trim_start_matches('.').to_owned();
    let name = if name.is_empty() { "repository".to_owned() } else { name.chars().take(80).collect() };
    let digest = crate::encoding::hex(&Sha256::digest(checkout.repo.to_string_lossy().as_bytes())[..4]);
    let key = format!("{name}-{digest}");
    Some(Plan { there, agent: agent.id.clone(), checkout, key, name })
}

/// Whether the checkout was made there.
pub(crate) fn made(factory: &Factory, plan: &Plan) -> bool {
    let db = factory.store.db();
    db.query_row(
        "SELECT 1 FROM remote_checkouts WHERE agent = ?1 AND computer = ?2 AND repo = ?3",
        params![plan.agent, plan.there.computer, plan.repo()],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

/// Checkouts there that couldn't be made, by agent, and why.
static FAILED: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

pub(crate) fn failure(agent: &str) -> Option<String> {
    FAILED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref()?.get(agent).cloned()
}

fn set_failure(agent: &str, why: Option<String>) {
    let mut failed = FAILED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let failed = failed.get_or_insert_with(HashMap::new);
    match why {
        Some(why) => failed.insert(agent.to_owned(), why),
        None => failed.remove(agent),
    };
}

/// Forgets `agent`'s checkouts there: it was deleted, or came home.
pub(crate) fn forget(factory: &Factory, agent: &str) {
    set_failure(agent, None);
    if let Err(error) = factory.store.db().execute("DELETE FROM remote_checkouts WHERE agent = ?1", [agent]) {
        tracing::error!(%error, agent, "could not forget an agent's checkout on another computer");
    }
}

/// Forgets the checkouts on a computer that was removed.
pub(crate) fn forget_computer(db: &rusqlite::Connection, computer: &str) -> rusqlite::Result<usize> {
    db.execute("DELETE FROM remote_checkouts WHERE computer = ?1", [computer])
}

/// Why a checkout there couldn't be made or brought up to date.
#[derive(Debug)]
pub(crate) enum Failed {
    /// The computer isn't connected now; nothing was tried.
    Offline,
    /// What went wrong.
    Said(String),
}

impl From<String> for Failed {
    fn from(said: String) -> Failed {
        Failed::Said(said)
    }
}

/// Before a run: brings main there up to date, and makes the checkout if
/// it isn't made. A checkout that can't be made is remembered
/// (`failure`); an offline computer only waits for the next run.
pub(crate) async fn ensure(factory: &Factory, plan: &Plan) -> Result<(), Failed> {
    let connection = factory.computers.link(factory, &plan.there.computer).map_err(|_| Failed::Offline)?;
    let main = main_branch(plan).await?;
    sync_main(factory, &connection, plan, &main).await?;
    if made(factory, plan) {
        return Ok(());
    }
    let request = wire::Request::Worktree {
        repo: plan.key.clone(),
        agent: plan.agent.clone(),
        name: plan.name.clone(),
        branch: plan.checkout.branch.clone(),
        main,
    };
    let made = async {
        let (mut send, mut receive) = connection.open_bi().await.map_err(|error| error.to_string())?;
        wire::write(&mut send, &request).await?;
        let _ = send.finish();
        wire::read::<wire::Answer>(&mut receive, wire::SMALL).await?.into_result()
    }
    .await;
    if let Err(why) = made {
        set_failure(&plan.agent, Some(why.clone()));
        return Err(Failed::Said(why));
    }
    set_failure(&plan.agent, None);
    factory
        .store
        .db()
        .execute(
            "INSERT OR REPLACE INTO remote_checkouts (agent, computer, repo) VALUES (?1, ?2, ?3)",
            params![plan.agent, plan.there.computer, plan.repo()],
        )
        .map_err(|error| Failed::Said(error.to_string()))?;
    Ok(())
}

/// The main checkout's branch here.
pub(super) async fn main_branch(plan: &Plan) -> Result<String, Failed> {
    let repo = plan.checkout.repo.clone();
    let main = tokio::task::spawn_blocking(move || trees::main_branch(&repo)).await.map_err(|error| error.to_string())?;
    match main {
        Some(main) if repos::plain_branch(&main) => Ok(main),
        Some(main) => Err(Failed::Said(format!("the main checkout's branch, {main}, isn't a name Claktory sends to another computer"))),
        None => Err(Failed::Said(format!("the main checkout, {}, isn't on a branch", plan.checkout.repo.display()))),
    }
}

/// One request, answered with one small frame.
pub(super) async fn ask<T: serde::de::DeserializeOwned>(connection: &Connection, request: &wire::Request) -> Result<T, String> {
    wire::ask(connection, request, wire::SMALL).await
}

/// Brings main there up to the main checkout's here: a bundle of what the
/// repository there lacks, when it lacks anything. Main's commit here.
pub(super) async fn sync_main(factory: &Factory, connection: &Connection, plan: &Plan, main: &str) -> Result<String, Failed> {
    let repo = plan.checkout.repo.clone();
    let tip = {
        let (repo, main) = (repo.clone(), main.to_owned());
        tokio::task::spawn_blocking(move || git(&repo, &["rev-parse", "-q", "--verify", &format!("refs/heads/{main}^{{commit}}")]))
            .await
            .map_err(|error| error.to_string())??
    };
    let state: wire::RepoState =
        ask(connection, &wire::Request::RepoState { repo: plan.key.clone(), main: main.to_owned(), branch: plan.checkout.branch.clone() })
            .await?;
    if state.main.as_deref() == Some(tip.as_str()) {
        return Ok(tip);
    }
    let file = repos::temporary(&factory.home.root().join("computers"), "bundle")?;
    let made = {
        let (repo, main, file, there) = (repo.clone(), main.to_owned(), file.clone(), state.main.clone());
        tokio::task::spawn_blocking(move || bundle_main(&repo, &main, &file, there.as_deref())).await.map_err(|error| error.to_string())?
    };
    let sent = match made {
        Ok(()) => async {
            let (mut send, mut receive) = connection.open_bi().await.map_err(|error| error.to_string())?;
            wire::write(&mut send, &wire::Request::RepoSync { repo: plan.key.clone(), main: main.to_owned() }).await?;
            wire::send_file(&mut send, &file).await?;
            wire::read::<wire::Answer>(&mut receive, wire::SMALL).await?.into_result()
        }
        .await
        .map_err(|why| format!("{main} didn't reach {}: {why}", plan.there.name)),
        Err(why) => Err(why),
    };
    let _ = std::fs::remove_file(&file);
    sent?;
    Ok(tip)
}

/// A bundle of main, without what `there` (main's commit there) holds when
/// it's a commit here too.
fn bundle_main(repo: &Path, main: &str, file: &Path, there: Option<&str>) -> Result<(), String> {
    let file = file.to_str().ok_or("Claktory's folder isn't a path git takes.")?;
    let head = format!("refs/heads/{main}");
    let known = there.filter(|id| repos::commit_id(id) && git(repo, &["cat-file", "-e", &format!("{id}^{{commit}}")]).is_ok());
    if let Some(known) = known {
        // Main here behind its commit there makes an empty bundle: send it whole.
        if git(repo, &["bundle", "create", "-q", file, &head, &format!("^{known}")]).is_ok() {
            return Ok(());
        }
        let _ = std::fs::remove_file(file);
    }
    git(repo, &["bundle", "create", "-q", file, &head]).map(drop)
}

/// tree_land for a placed agent: brings main there up to date, brings the
/// agent's branch home and lands it on the main checkout's branch.
pub(crate) async fn land(factory: &Factory, agent: &str, allow_rewinds: bool) -> Result<String, String> {
    let plan = {
        let inner = factory.lock();
        let me = inner.config.agent(agent).ok_or("You have no checkout of your own to land.")?;
        plan(factory, &inner.config, me)
    };
    let Some(plan) = plan.filter(|plan| made(factory, plan)) else {
        return Err("You have no checkout of your own to land.".to_owned());
    };
    let name = &plan.there.name;
    let connection = factory.computers.link(factory, &plan.there.computer).map_err(|why| match why {
        Offline::Away => {
            format!("{name} is offline, so your branch can't come to Claktory's computer to land. Land again once {name} is back.")
        }
        Offline::OtherVersion => format!("{name} runs another version of Claktory until it updates. Land again once it has."),
        Offline::Removed => format!("{name} was removed from Claktory."),
    })?;
    let main = main_branch(&plan).await.map_err(said)?;
    let main_tip = sync_main(factory, &connection, &plan, &main).await.map_err(said)?;
    let branch = &plan.checkout.branch;
    let state: wire::RepoState =
        ask(&connection, &wire::Request::RepoState { repo: plan.key.clone(), main: main.clone(), branch: branch.clone() }).await?;
    let Some(tip) = state.branch.filter(|tip| repos::commit_id(tip)) else {
        return Err(format!("Your branch, {branch}, isn't in the repository on {name}."));
    };
    let repo = plan.checkout.repo.clone();
    let have = {
        let (repo, tip) = (repo.clone(), tip.clone());
        tokio::task::spawn_blocking(move || git(&repo, &["cat-file", "-e", &format!("{tip}^{{commit}}")]).is_ok())
            .await
            .map_err(|error| error.to_string())?
    };
    let tip = if have { tip } else { fetch_branch(factory, &connection, &plan, &main_tip).await? };
    tokio::task::spawn_blocking(move || trees::land_tip(&repo, &main, &tip, allow_rewinds)).await.map_err(|error| error.to_string())?
}

pub(super) fn said(failed: Failed) -> String {
    match failed {
        Failed::Said(said) => said,
        Failed::Offline => "the computer went offline".to_owned(),
    }
}

/// Brings the agent's branch from there into the main checkout's
/// repository, as git checks every object it takes; its commit.
async fn fetch_branch(factory: &Factory, connection: &Connection, plan: &Plan, main_tip: &str) -> Result<String, String> {
    let name = &plan.there.name;
    let file = repos::temporary(&factory.home.root().join("computers"), "branch")?;
    let received = async {
        let (mut send, mut receive) = connection.open_bi().await.map_err(|error| error.to_string())?;
        let request =
            wire::Request::Bundle { repo: plan.key.clone(), branch: plan.checkout.branch.clone(), not: vec![main_tip.to_owned()] };
        wire::write(&mut send, &request).await?;
        let _ = send.finish();
        wire::read::<wire::Answer>(&mut receive, wire::SMALL).await?.into_result()?;
        wire::receive_file(&mut receive, &file, LAND_MOST).await
    }
    .await
    .map_err(|why| format!("Your branch didn't come from {name}: {why}"));
    let fetched = match received {
        Ok(()) => {
            let (repo, branch, file) = (plan.checkout.repo.clone(), plan.checkout.branch.clone(), file.clone());
            tokio::task::spawn_blocking(move || take_branch(&repo, &branch, &file))
                .await
                .map_err(|error| error.to_string())
                .and_then(|taken| taken)
        }
        Err(why) => Err(why),
    };
    let _ = std::fs::remove_file(&file);
    fetched
}

/// Takes the branch's objects from a bundle a worker made, without any of
/// its refs; the commit it says the branch is at.
fn take_branch(repo: &Path, branch: &str, file: &Path) -> Result<String, String> {
    let file = file.to_str().ok_or("Claktory's folder isn't a path git takes.")?;
    git(repo, &["bundle", "verify", "-q", file]).map_err(|why| format!("The branch that came isn't a bundle git takes: {why}"))?;
    let head = format!("refs/heads/{branch}");
    let heads = git(repo, &["bundle", "list-heads", file, &head])?;
    let tip = heads
        .lines()
        .filter_map(|line| line.split_once(' '))
        .find(|(_, name)| *name == head)
        .map(|(id, _)| id.to_owned())
        .filter(|id| repos::commit_id(id))
        .ok_or("The branch that came doesn't hold your branch.")?;
    git(repo, &["-c", "fetch.fsckObjects=true", "fetch", "-q", "--no-tags", "--no-write-fetch-head", file, &head])?;
    git(repo, &["cat-file", "-e", &format!("{tip}^{{commit}}")])?;
    Ok(tip)
}

/// What the "tree" extension's section of a placed agent's system prompt
/// says.
pub(crate) fn section(factory: &Factory, config: &Config, agent: &AgentConfig, plan: &Plan, never: &str) -> String {
    let name = &plan.there.name;
    let folder = plan.folder();
    if !made(factory, plan) {
        let why = failure(&plan.agent).map_or_else(|| "it isn't made yet".to_owned(), |why| format!("making it failed ({why})"));
        return format!(
            "## Own checkout\n\nYou have no checkout of your own on {name}: {why}, so you work in {} directly. {never}\n",
            super::calls::plain_folder(&plan.there, config, agent).display()
        );
    }
    let repo = plan.checkout.repo.display();
    let main = trees::main_branch(&plan.checkout.repo).unwrap_or_else(|| "the main branch".to_owned());
    format!(
        "## Own checkout

You work in your own checkout of the repository at {repo} (on Claktory's computer), made on {name}: {folder}, on the branch {branch}. It's yours alone, and holds only what git tracks. Its {main} is Claktory's copy of the main checkout's {main}, brought up to date when you start working and when you call tree_land: never commit to it. {never}

Commit your work here. To land it, rebase onto {main} (git rebase {main}), test, then call tree_land, which brings your branch to Claktory's computer and fast-forwards {main} in the main checkout to it. If {main} moved on meanwhile, tree_land brings the new {main} here and refuses: rebase and land again.
",
        folder = folder.display(),
        branch = plan.checkout.branch,
    )
}
