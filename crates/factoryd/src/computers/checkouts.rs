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
//! repository, and lands it as any checkout's, in the landing queue's turn
//! (`trees::queue`), once the worker has rebased it and run the project's
//! check there.
//!
//! Home's other branches go there too, to a worker that keeps them
//! (`repos::BRANCHES`), as `refs/remotes/home/*`: those of the agents with
//! checkouts there, and those an agent named (`NAMED`: tree_fetch, or the
//! branch it lands on), never the rest of the repository's. `tree_land`
//! lands on main or on a branch it names (`trees::land_onto`), and brings
//! the agent's other branches there home under `refs/claktory/fetched/<agent>/`,
//! where nothing but Claktory writes.
//!
//! Which agents have one there is kept in factory.db (`SCHEMA`); a checkout
//! that couldn't be made isn't tried again until Claktory restarts.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

use super::{Offline, There, repos, wire};
use crate::config::{AgentConfig, Config};
use crate::factory::Factory;
use crate::programs::Program;
use crate::trees::{self, queue};

pub(crate) const SCHEMA: &str = "
-- Agents on another computer with their own checkout there: the computer,
-- and the main checkout's repository here it's of.
CREATE TABLE remote_checkouts (
    agent TEXT PRIMARY KEY,
    computer TEXT NOT NULL,
    repo TEXT NOT NULL
);
";

pub(crate) const NAMED: &str = "
-- Branches of the main checkout's repository an agent with a checkout on
-- another computer asked to have there: with tree_fetch, or by landing on it.
CREATE TABLE remote_branches (
    agent TEXT NOT NULL,
    branch TEXT NOT NULL,
    PRIMARY KEY (agent, branch)
);
";

/// The most a branch a worker sends home may hold, in bytes.
pub(super) const LAND_MOST: u64 = 2 * 1024 * 1024 * 1024;

/// The most of an agent's other branches there that come home.
const OTHERS_MOST: usize = 200;

/// Where an agent's other branches there are, here.
fn fetched_refs(agent: &str) -> String {
    format!("refs/claktory/fetched/{agent}/")
}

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

/// The agents told main there couldn't be brought up to date, until it is.
static SYNC_TOLD: Mutex<Option<std::collections::HashSet<String>>> = Mutex::new(None);

/// Whether `agent` should hear that main there couldn't be brought up to
/// date (`failed`): once until it is, whatever each try says, since the
/// event wakes it and each run tries again; once it is, a failure after
/// that is told again.
pub(crate) fn tell_sync(agent: &str, failed: bool) -> bool {
    let mut told = SYNC_TOLD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let told = told.get_or_insert_with(Default::default);
    if failed {
        told.insert(agent.to_owned())
    } else {
        told.remove(agent);
        false
    }
}

#[cfg(test)]
mod tests {
    /// A failure to bring main there up to date wakes its agent once, however
    /// each try words it (a new bundle's name each time), until one works.
    #[test]
    fn a_failing_sync_is_told_once_until_one_works() {
        let agent = "a-failing-sync-agent";
        assert!(super::tell_sync(agent, true));
        assert!(!super::tell_sync(agent, true), "the next try fails too");
        assert!(!super::tell_sync(agent, false));
        assert!(super::tell_sync(agent, true), "failing again after it worked");
    }
}

/// Forgets `agent`'s checkouts there: it was deleted, or came home.
pub(crate) fn forget(factory: &Factory, agent: &str) {
    set_failure(agent, None);
    tell_sync(agent, false);
    let db = factory.store.db();
    let forgotten = db
        .execute("DELETE FROM remote_checkouts WHERE agent = ?1", [agent])
        .and_then(|_| db.execute("DELETE FROM remote_branches WHERE agent = ?1", [agent]));
    if let Err(error) = forgotten {
        tracing::error!(%error, agent, "could not forget an agent's checkout on another computer");
    }
}

/// Forgets the checkouts on a computer that was removed.
pub(crate) fn forget_computer(db: &rusqlite::Connection, computer: &str) -> rusqlite::Result<usize> {
    db.execute("DELETE FROM remote_branches WHERE agent IN (SELECT agent FROM remote_checkouts WHERE computer = ?1)", [computer])?;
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
pub(crate) async fn ensure(factory: &Arc<Factory>, plan: &Plan) -> Result<(), Failed> {
    let connection = factory.computers.link(factory, &plan.there.computer).map_err(|_| Failed::Offline)?;
    let main = main_branch(factory, plan).await?;
    sync_main(factory, &connection, plan, &main).await?;
    if made(factory, plan) {
        sync_branches_or_say(factory, &connection, plan, &main).await;
        return Ok(());
    }
    let request = wire::Request::Worktree {
        repo: plan.key.clone(),
        agent: plan.agent.clone(),
        name: plan.name.clone(),
        branch: plan.checkout.branch.clone(),
        main: main.clone(),
    };
    let made = async {
        connection.ask::<wire::Answer>(&request, wire::SMALL).await?.into_result()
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
    sync_branches_or_say(factory, &connection, plan, &main).await;
    Ok(())
}

/// `sync_branches` before a run: what fails is logged, and the run goes on
/// with home's branches there as they were.
async fn sync_branches_or_say(factory: &Factory, connection: &wire::Link, plan: &Plan, main: &str) {
    if let Err(error) = sync_branches(factory, connection, plan, main).await {
        tracing::warn!(agent = plan.agent, computer = plan.there.computer, error, "could not bring home's branches to another computer");
    }
}

/// The branches of the main checkout's repository home sends there: those
/// of `placed`, and those the agents with checkouts of it there named
/// (`NAMED`).
fn wanted(factory: &Factory, plan: &Plan, main: &str) -> Vec<String> {
    let named = there_listed(
        factory,
        plan,
        "SELECT branch FROM remote_branches WHERE agent IN \
         (SELECT agent FROM remote_checkouts WHERE computer = ?1 AND repo = ?2 AND agent != ?3 UNION SELECT ?3)",
    );
    let mut wanted: Vec<String> =
        placed(factory, plan, main).into_iter().chain(named.into_iter().filter(|name| repos::plain_branch(name))).collect();
    wanted.sort();
    wanted.dedup();
    wanted
}

/// Main and the branches of the agents with checkouts of the main
/// checkout's repository there, this one's included.
fn placed(factory: &Factory, plan: &Plan, main: &str) -> Vec<String> {
    let prefix = plan.checkout.branch.rsplit_once('/').map_or("factory", |(prefix, _)| prefix);
    let agents =
        there_listed(factory, plan, "SELECT agent FROM remote_checkouts WHERE computer = ?1 AND repo = ?2 AND agent != ?3 UNION SELECT ?3");
    std::iter::once(main.to_owned()).chain(agents.iter().map(|agent| format!("{prefix}/{agent}"))).collect()
}

/// One column of what `sql` finds, given the computer, the repository and
/// the agent.
fn there_listed(factory: &Factory, plan: &Plan, sql: &str) -> Vec<String> {
    let db = factory.store.db();
    let rows = db.prepare(sql).and_then(|mut statement| {
        statement
            .query_map(params![plan.there.computer, plan.repo(), plan.agent], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<String>>>()
    });
    rows.unwrap_or_else(|error| {
        tracing::error!(%error, "could not read the branches an agent's computer has");
        Vec::new()
    })
}

/// Brings home's branches there that its agents need (`wanted`), as
/// `refs/remotes/home/*`, and no others: a bundle of what the repository
/// there lacks, when it lacks anything. Nothing for a worker that keeps
/// only main.
pub(super) async fn sync_branches(factory: &Factory, connection: &wire::Link, plan: &Plan, main: &str) -> Result<(), String> {
    if factory.computers.git_there(factory, &plan.there.computer) < repos::BRANCHES {
        return Ok(());
    }
    let wanted = wanted(factory, plan, main);
    let state: wire::RepoState =
        ask(connection, &wire::Request::RepoState { repo: plan.key.clone(), main: main.to_owned(), branch: plan.checkout.branch.clone() })
            .await?;
    let repo = plan.checkout.repo.clone();
    let run = shared_git(factory).map_err(said)?;
    let file = repos::temporary(&factory.home.root().join("computers"), "branches")?;
    let packed = {
        let (repo, file) = (repo.clone(), file.clone());
        tokio::task::spawn_blocking(move || pack_branches(&repo, &wanted, &state, &file, &run)).await.map_err(|error| error.to_string())?
    };
    let sent = match packed {
        Ok(None) => Ok(()),
        Ok(Some((heads, bundle))) => async {
            let (mut send, mut receive) = connection.open(&wire::Request::RepoHeads { repo: plan.key.clone(), heads, bundle }).await?;
            if bundle {
                wire::send_file(&mut send, &file).await?;
            } else {
                let _ = send.finish();
            }
            wire::read::<wire::Answer>(&mut receive, wire::SMALL).await?.into_result()
        }
        .await
        .map_err(|why| format!("Home's branches didn't reach {}: {why}", plan.there.name)),
        Err(why) => Err(why),
    };
    let _ = std::fs::remove_file(&file);
    sent
}

/// The branches `wanted` here and, when the repository there (`state`)
/// lacks any of their commits, a bundle of what it lacks in `file`; None
/// when it has them as they are here already.
fn pack_branches(
    repo: &Path,
    wanted: &[String],
    state: &wire::RepoState,
    file: &Path,
    run: &Program,
) -> Result<Option<(Vec<wire::Head>, bool)>, String> {
    let heads: Vec<wire::Head> = repos::listed(repo, "refs/heads/", run).into_iter().filter(|head| wanted.contains(&head.name)).collect();
    if heads == state.home {
        return Ok(None);
    }
    let theirs: Vec<String> = state
        .home
        .iter()
        .chain(&state.local)
        .map(|head| head.id.clone())
        .chain(state.main.clone())
        .filter(|id| repos::commit_id(id))
        .collect();
    let known = repos::held(repo, &theirs, run)?;
    let not: Vec<String> = known.iter().map(|id| format!("^{id}")).collect();
    let mut lacking = vec!["rev-list", "-n", "1"];
    lacking.extend(heads.iter().map(|head| head.id.as_str()));
    lacking.extend(not.iter().map(String::as_str));
    if heads.is_empty() || git(repo, &lacking, run)?.is_empty() {
        return Ok(Some((heads, false)));
    }
    let path = file.to_str().ok_or("Claktory's folder isn't a path git takes.")?;
    let refs: Vec<String> = heads.iter().map(|head| format!("refs/heads/{}", head.name)).collect();
    let mut args = vec!["bundle", "create", "-q", path];
    args.extend(refs.iter().map(String::as_str));
    args.extend(not.iter().map(String::as_str));
    git(repo, &args, run)?;
    Ok(Some((heads, true)))
}

/// The main checkout's branch here.
pub(super) async fn main_branch(factory: &Factory, plan: &Plan) -> Result<String, Failed> {
    let repo = plan.checkout.repo.clone();
    let run = shared_git(factory)?;
    let main = tokio::task::spawn_blocking(move || trees::main_branch(&repo, &run)).await.map_err(|error| error.to_string())?;
    match main {
        Some(main) if repos::plain_branch(&main) => Ok(main),
        Some(main) => Err(Failed::Said(format!("the main checkout's branch, {main}, isn't a name Claktory sends to another computer"))),
        None => Err(Failed::Said(format!("the main checkout, {}, isn't on a branch", plan.checkout.repo.display()))),
    }
}

/// One request, answered with one small frame.
pub(super) async fn ask<T: serde::de::DeserializeOwned>(connection: &wire::Link, request: &wire::Request) -> Result<T, String> {
    connection.ask(request, wire::SMALL).await
}

/// One sync of main at a time for each computer and repository there.
type SyncKey = (PathBuf, String, String);
static SYNCING: Mutex<Option<HashMap<SyncKey, Arc<tokio::sync::Mutex<()>>>>> = Mutex::new(None);

fn sync_turn(factory: &Factory, plan: &Plan) -> Arc<tokio::sync::Mutex<()>> {
    let key = (factory.home.root().to_path_buf(), plan.there.computer.clone(), plan.key.clone());
    crate::locking::lock(&SYNCING).get_or_insert_with(HashMap::new).entry(key).or_default().clone()
}

/// Brings main there up to the main checkout's here: a bundle of what the
/// repository there lacks, when it lacks anything. Main's commit here.
/// One at a time for each repository there, each reading main here once
/// it has its turn, so main there only follows main here; an agent whose
/// checkout there had main checked out hears that it was detached for it.
pub(super) async fn sync_main(factory: &Arc<Factory>, connection: &wire::Link, plan: &Plan, main: &str) -> Result<String, Failed> {
    let turn = sync_turn(factory, plan);
    let _turn = turn.lock().await;
    let repo = plan.checkout.repo.clone();
    let run = shared_git(factory)?;
    let tip = {
        let (repo, main, run) = (repo.clone(), main.to_owned(), run.clone());
        tokio::task::spawn_blocking(move || git(&repo, &["rev-parse", "-q", "--verify", &format!("refs/heads/{main}^{{commit}}")], &run))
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
        tokio::task::spawn_blocking(move || bundle_main(&repo, &main, &file, there.as_deref(), &run)).await.map_err(|error| error.to_string())?
    };
    let sent = match made {
        Ok(()) => async {
            let (mut send, mut receive) = connection.open(&wire::Request::RepoSync { repo: plan.key.clone(), main: main.to_owned() }).await?;
            wire::send_file(&mut send, &file).await?;
            let synced = wire::read::<wire::Synced>(&mut receive, wire::SMALL).await?;
            synced.error.map_or(Ok(synced.detached), Err)
        }
        .await
        .map_err(|why| format!("{main} didn't reach {}: {why}", plan.there.name)),
        Err(why) => Err(why),
    };
    let _ = std::fs::remove_file(&file);
    for agent in sent? {
        // The worker names them; only agents placed there hear it.
        if factory.computers.there(factory, &agent).is_none_or(|there| there.computer != plan.there.computer) {
            tracing::warn!(computer = plan.there.computer, agent, "a worker named an agent not placed on it as detached");
            continue;
        }
        let text = format!(
            "Your checkout on {} had {main} checked out, so Claktory detached it at the same commit to bring {main} there up to date with Claktory's computer; your files are as they were. Work on your own branch there, not on {main}: Claktory keeps {main} up to date itself.",
            plan.there.name
        );
        factory.deliver_event(
            &agent,
            text,
            crate::factory::host_event(format!("Your checkout on {} was detached from {main}", plan.there.name)),
        );
    }
    Ok(tip)
}

/// A bundle of main, without what `there` (main's commit there) holds when
/// it's a commit here too.
fn bundle_main(repo: &Path, main: &str, file: &Path, there: Option<&str>, run: &Program) -> Result<(), String> {
    let file = file.to_str().ok_or("Claktory's folder isn't a path git takes.")?;
    let head = format!("refs/heads/{main}");
    let known = there.filter(|id| repos::commit_id(id) && git(repo, &["cat-file", "-e", &format!("{id}^{{commit}}")], run).is_ok());
    if let Some(known) = known {
        // Main here behind its commit there makes an empty bundle: send it whole.
        if git(repo, &["bundle", "create", "-q", file, &head, &format!("^{known}")], run).is_ok() {
            return Ok(());
        }
        let _ = std::fs::remove_file(file);
    }
    git(repo, &["bundle", "create", "-q", file, &head], run).map(drop)
}

/// tree_land for a placed agent: brings main there up to date, rebases the
/// agent's branch onto main or the branch `onto` there and runs the
/// project's check (`prepare`, on a worker that can: `repos::QUEUES`),
/// brings the branch home and lands it (`queue::finish`); then its other
/// branches there come home too (`bring_others`).
pub(crate) async fn land(
    factory: &Arc<Factory>,
    agent: &str,
    onto: Option<&str>,
    allow_rewinds: bool,
    prepare: &queue::Prepare,
) -> Result<String, String> {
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
        Offline::OtherVersion => format!("{name} runs a newer version of Claktory than this one. Update Claktory, then land again."),
        Offline::Removed => format!("{name} was removed from Claktory."),
        Offline::NoContainment(why) => super::calls::no_containment(name, &why),
    })?;
    let main = main_branch(factory, &plan).await.map_err(said)?;
    let onto = onto.filter(|onto| *onto != main.as_str());
    if let Some(onto) = onto {
        if !repos::plain_branch(onto) {
            return Err(format!("{onto} isn't a branch name tree_land lands on."));
        }
        name_branches(factory, agent, &[onto.to_owned()])?;
    }
    let target = onto.unwrap_or(&main);
    let there = onto.map_or_else(|| main.clone(), |onto| format!("home/{onto}"));
    let rebases = factory.computers.git_there(factory, &plan.there.computer) >= repos::QUEUES;
    if !rebases && prepare.check.is_some() {
        return Err(format!(
            "Not landed: {name} runs an older version of Claktory, which can't run the project's check there. Update Claktory on {name}, then land again."
        ));
    }
    let repo = plan.checkout.repo.clone();
    let run = shared_git(factory).map_err(said)?;
    // Landing runs as the agent's commands do, as a checkout here lands.
    let as_agent = crate::sandbox::git_for(factory, agent).map_err(|why| format!("Not landed: {}: {why}", factory_agent::sandbox::REFUSED))?;
    let branch = &plan.checkout.branch;
    for attempt in 1..=queue::TRIES {
        let main_tip = sync_main(factory, &connection, &plan, &main).await.map_err(said)?;
        sync_branches(factory, &connection, &plan, &main).await?;
        let before = queue::target_tip(&repo, target, &run).await?;
        let prepared = if rebases {
            let step = if prepare.check.is_some() { queue::Step::Checking } else { queue::Step::Rebasing };
            queue::set_step(factory, prepare.entry, step);
            let request = wire::Request::Prepare {
                repo: plan.key.clone(),
                agent: agent.to_owned(),
                name: plan.name.clone(),
                main: main.clone(),
                onto: onto.map(str::to_owned),
                check: prepare.check.clone(),
            };
            let asked = tokio::select! {
                asked = ask::<queue::Prepared>(&connection, &request) => asked.map_err(|why| format!("Not landed: {name} didn't answer ({why}). Land again."))?,
                () = prepare.cancel.cancelled() => queue::Prepared::Cancelled,
            };
            match asked {
                queue::Prepared::Ready { tip } if repos::commit_id(&tip) => Some(tip),
                queue::Prepared::Ready { .. } => return Err(format!("Not landed: {name} answered with something that isn't a commit.")),
                refused => {
                    let hide = |text: &str| factory.redaction_for(agent).redact(text);
                    return Err(refused.refusal(&there, prepare.check.as_ref(), &hide).unwrap_or_default());
                }
            }
        } else {
            None
        };
        queue::set_step(factory, prepare.entry, queue::Step::Landing);
        let state: wire::RepoState =
            ask(&connection, &wire::Request::RepoState { repo: plan.key.clone(), main: main.clone(), branch: branch.clone() }).await?;
        let Some(head) = state.branch.clone().filter(|tip| repos::commit_id(tip)) else {
            return Err(format!("Your branch, {branch}, isn't in the repository on {name}."));
        };
        let tip = prepared.unwrap_or(head);
        if !held(&repo, &tip, &run).await? {
            fetch_branch(factory, &connection, &plan, &main_tip).await?;
            if !held(&repo, &tip, &run).await? {
                return Err(format!("Not landed: the commit {name} checked didn't come with your branch. Land again."));
            }
        }
        if queue::target_tip(&repo, target, &run).await? != before && attempt < queue::TRIES {
            continue;
        }
        let landed = queue::finish(factory, agent, &repo, target, &tip, allow_rewinds, &there, &prepare.item, &as_agent).await?;
        let others = match bring_others(factory, &connection, &plan, &main, &state).await {
            Ok(others) if others.is_empty() => String::new(),
            Ok(others) => format!(
                "\n\nYour other branches on {name} are on Claktory's computer too, under {}: {}.",
                fetched_refs(agent),
                others.join(", ")
            ),
            Err(why) => format!("\n\nYour other branches on {name} didn't come to Claktory's computer: {why}"),
        };
        return Ok(format!("{landed}{others}"));
    }
    Err(format!("Not landed: {target} kept moving while Claktory rebased and checked your branch. Call tree_land again."))
}

/// Whether the repository here holds the commit `tip`.
async fn held(repo: &Path, tip: &str, run: &Program) -> Result<bool, String> {
    let (repo, tip, run) = (repo.to_path_buf(), tip.to_owned(), run.clone());
    tokio::task::spawn_blocking(move || git(&repo, &["cat-file", "-e", &format!("{tip}^{{commit}}")], &run).is_ok())
        .await
        .map_err(|error| error.to_string())
}

/// Keeps the branches `names` coming to the computer `agent` works on, as
/// `home/<branch>` there (`sync_branches`).
fn name_branches(factory: &Factory, agent: &str, names: &[String]) -> Result<(), String> {
    let db = factory.store.db();
    for name in names {
        db.execute("INSERT OR IGNORE INTO remote_branches (agent, branch) VALUES (?1, ?2)", params![agent, name])
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// tree_fetch for a placed agent: home's branches `names` (each one the
/// main checkout's repository has) come there now and each time it starts
/// working, with main, its own and the other branches it named. What it
/// can use there.
pub(crate) async fn fetch(factory: &Arc<Factory>, agent: &str, names: &[String]) -> Result<String, String> {
    let plan = {
        let inner = factory.lock();
        let me = inner.config.agent(agent).ok_or("You have no checkout of your own.")?;
        plan(factory, &inner.config, me)
    };
    let Some(plan) = plan.filter(|plan| made(factory, plan)) else {
        return Err("You have no checkout of your own on another computer.".to_owned());
    };
    let name = &plan.there.name;
    if let Some(odd) = names.iter().find(|branch| !repos::plain_branch(branch)) {
        return Err(format!("{odd} isn't a branch name Claktory sends to another computer."));
    }
    let run = shared_git(factory).map_err(said)?;
    let missing: Vec<String> = {
        let (repo, names) = (plan.checkout.repo.clone(), names.to_vec());
        tokio::task::spawn_blocking(move || {
            let heads = repos::listed(&repo, "refs/heads/", &run);
            names.into_iter().filter(|branch| !heads.iter().any(|head| head.name == *branch)).collect()
        })
        .await
        .map_err(|error| error.to_string())?
    };
    if !missing.is_empty() {
        return Err(format!("There's no branch {} in {}.", missing.join(", "), plan.checkout.repo.display()));
    }
    if factory.computers.git_there(factory, &plan.there.computer) < repos::BRANCHES {
        return Err(format!("{name} runs a version of Claktory that keeps only main. It takes other branches once it updates."));
    }
    let connection =
        factory.computers.link(factory, &plan.there.computer).map_err(|_| format!("{name} is offline, so no branch can go there now."))?;
    name_branches(factory, agent, names)?;
    let main = main_branch(factory, &plan).await.map_err(said)?;
    sync_main(factory, &connection, &plan, &main).await.map_err(said)?;
    sync_branches(factory, &connection, &plan, &main).await?;
    let state: wire::RepoState =
        ask(&connection, &wire::Request::RepoState { repo: plan.key.clone(), main: main.clone(), branch: plan.checkout.branch.clone() })
            .await?;
    let there: Vec<String> = state.home.iter().map(|head| format!("home/{}", head.name)).collect();
    Ok(format!("Up to date on {name}, in your checkout's repository: {}.", there.join(", ")))
}

/// Brings the agent's other branches there home, under `fetched_refs`,
/// and no others there: the branches of the repository there (`state`)
/// that aren't main, its own, another placed agent's, or behind home's
/// branch of the same name, at most `OTHERS_MOST`. Their names.
pub(super) async fn bring_others(
    factory: &Factory,
    connection: &wire::Link,
    plan: &Plan,
    main: &str,
    state: &wire::RepoState,
) -> Result<Vec<String>, String> {
    if factory.computers.git_there(factory, &plan.there.computer) < repos::BRANCHES {
        return Ok(Vec::new());
    }
    let placed = placed(factory, plan, main);
    let candidates: Vec<wire::Head> = state
        .local
        .iter()
        .filter(|head| repos::plain_branch(&head.name) && repos::commit_id(&head.id))
        .filter(|head| !placed.contains(&head.name))
        .take(OTHERS_MOST)
        .cloned()
        .collect();
    let repo = plan.checkout.repo.clone();
    let run = shared_git(factory).map_err(said)?;
    let (others, lacking) = {
        let (repo, run) = (repo.clone(), run.clone());
        tokio::task::spawn_blocking(move || -> Result<_, String> {
            let others: Vec<wire::Head> = candidates
                .into_iter()
                .filter(|head| git(&repo, &["merge-base", "--is-ancestor", &head.id, &format!("refs/heads/{}", head.name)], &run).is_err())
                .collect();
            let ids: Vec<String> = others.iter().map(|head| head.id.clone()).collect();
            let held = repos::held(&repo, &ids, &run)?;
            let lacking: Vec<String> = others.iter().filter(|head| !held.contains(&head.id)).map(|head| head.name.clone()).collect();
            Ok((others, lacking))
        })
        .await
        .map_err(|error| error.to_string())??
    };
    if let Some((first, also)) = lacking.split_first() {
        let not: Vec<String> = state.main.iter().cloned().collect();
        let file = repos::temporary(&factory.home.root().join("computers"), "branches")?;
        let received = async {
            let request = wire::Request::Bundle { repo: plan.key.clone(), branch: first.clone(), not, also: also.to_vec() };
            let (mut send, mut receive) = connection.open(&request).await?;
            let _ = send.finish();
            wire::read::<wire::Answer>(&mut receive, wire::SMALL).await?.into_result()?;
            wire::receive_file(&mut receive, &file, LAND_MOST).await
        }
        .await;
        let taken = match received {
            Ok(()) => {
                let (repo, file, run) = (repo.clone(), file.clone(), run.clone());
                tokio::task::spawn_blocking(move || repos::take_objects(&repo, &file, &run)).await.map_err(|error| error.to_string())?
            }
            Err(why) => Err(why),
        };
        let _ = std::fs::remove_file(&file);
        taken?;
    }
    let names: Vec<String> = others.iter().map(|head| head.name.clone()).collect();
    let prefix = fetched_refs(&plan.agent);
    tokio::task::spawn_blocking(move || repos::set_refs(&repo, &prefix, &others, &run)).await.map_err(|error| error.to_string())??;
    Ok(names)
}

pub(super) fn said(failed: Failed) -> String {
    match failed {
        Failed::Said(said) => said,
        Failed::Offline => "the computer went offline".to_owned(),
    }
}

/// Brings the agent's branch from there into the main checkout's
/// repository, as git checks every object it takes; its commit.
async fn fetch_branch(factory: &Factory, connection: &wire::Link, plan: &Plan, main_tip: &str) -> Result<String, String> {
    let name = &plan.there.name;
    let file = repos::temporary(&factory.home.root().join("computers"), "branch")?;
    let received = async {
        let request = wire::Request::Bundle {
            repo: plan.key.clone(),
            branch: plan.checkout.branch.clone(),
            not: vec![main_tip.to_owned()],
            also: Vec::new(),
        };
        let (mut send, mut receive) = connection.open(&request).await?;
        let _ = send.finish();
        wire::read::<wire::Answer>(&mut receive, wire::SMALL).await?.into_result()?;
        wire::receive_file(&mut receive, &file, LAND_MOST).await
    }
    .await
    .map_err(|why| format!("Your branch didn't come from {name}: {why}"));
    let fetched = match received {
        Ok(()) => {
            let run = shared_git(factory).map_err(said)?;
            let (repo, branch, file) = (plan.checkout.repo.clone(), plan.checkout.branch.clone(), file.clone());
            tokio::task::spawn_blocking(move || take_branch(&repo, &branch, &file, &run))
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
fn take_branch(repo: &Path, branch: &str, file: &Path, run: &Program) -> Result<String, String> {
    let file = file.to_str().ok_or("Claktory's folder isn't a path git takes.")?;
    git(repo, &["bundle", "verify", "-q", file], run).map_err(|why| format!("The branch that came isn't a bundle git takes: {why}"))?;
    let head = format!("refs/heads/{branch}");
    let heads = git(repo, &["bundle", "list-heads", file, &head], run)?;
    let tip = heads
        .lines()
        .filter_map(|line| line.split_once(' '))
        .find(|(_, name)| *name == head)
        .map(|(id, _)| id.to_owned())
        .filter(|id| repos::commit_id(id))
        .ok_or("The branch that came doesn't hold your branch.")?;
    git(repo, &["-c", "fetch.fsckObjects=true", "fetch", "-q", "--no-tags", "--no-write-fetch-head", file, &head], run)?;
    git(repo, &["cat-file", "-e", &format!("{tip}^{{commit}}")], run)?;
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
    let main = crate::programs::git(&factory.home)
        .ok()
        .and_then(|run| trees::main_branch(&plan.checkout.repo, &run))
        .unwrap_or_else(|| "the main branch".to_owned());
    format!(
        "## Own checkout

You work in your own checkout of the repository at {repo} (on Claktory's computer), made on {name}: {folder}, on the branch {branch}. It's yours alone, and holds only what git tracks. Its {main} is Claktory's copy of the main checkout's {main}, brought up to date when you start working and when you call tree_land: never commit to it. {never}

Other branches of the repository on Claktory's computer are here as home/<branch>, brought up to date with {main}: those of the agents working on {name}, and those any of you named. To have another one here (`git rebase home/org`, `git log home/<branch>`), name it with tree_fetch, which also brings them all up to date now.

{land} Each landing also takes your other branches here to Claktory's computer, as {fetched}<branch>, where others can read them.
",
        land = if factory.computers.git_there(factory, &plan.there.computer) >= repos::QUEUES {
            format!(
                "Commit your work here. To land it, test, then call tree_land: it brings the new {main} here, rebases your branch onto it, brings your branch to Claktory's computer and fast-forwards {main} in the main checkout to it. When others are landing, or the project has a check to run first, your branch waits in line (tree_queue shows it) and you hear in an event how it went; leave your checkout as it is until then. To land on another branch, such as org, call tree_land with onto: \"org\": it rebases onto home/org and lands on org on Claktory's computer, which must have that branch, with no checkout on it."
            )
        } else {
            format!(
                "Commit your work here. To land it, rebase onto {main} (git rebase {main}), test, then call tree_land, which brings your branch to Claktory's computer and fast-forwards {main} in the main checkout to it. If {main} moved on meanwhile, tree_land brings the new {main} here and refuses: rebase and land again. To land on another branch, such as org, rebase onto home/org and call tree_land with onto: \"org\": it fast-forwards org on Claktory's computer, which must have that branch, with no checkout on it."
            )
        },
        folder = folder.display(),
        branch = plan.checkout.branch,
        fetched = fetched_refs(&plan.agent),
    )
}

/// factoryd's git for the main checkout's repository, which every agent
/// with a checkout shares (`crate::programs::git`), as a checkout here's
/// main branch is read.
pub(super) fn shared_git(factory: &Factory) -> Result<Program, Failed> {
    crate::programs::git(&factory.home).map_err(|why| Failed::Said(format!("Claktory can't run git safely here: {why}")))
}

fn git(dir: &Path, args: &[&str], run: &Program) -> Result<String, String> {
    repos::git_as(dir, args, run)
}
