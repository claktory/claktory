//! Moving an agent that has worked: to a computer, home, or from one
//! computer to another (home, then there). Its conversation and everything
//! else of Claktory's stay home; what moves is where its tools run, and its
//! own checkout: its branch and its work not committed, as a git bundle
//! (`repos::work_commit`), put back as work not committed on the other
//! side. Its folder without a checkout doesn't move: there it starts empty,
//! here it's the project's folder as it is.
//!
//! The agent waits while it moves: the move holds its run (as a run would),
//! so what comes for it meanwhile is read once it's moved. Only an idle
//! agent with no background task running moves; one whose move fails
//! stays where the move left it, saying why (`Agent.placement`).

use std::path::Path;
use std::sync::Arc;

use factory_protocol::v1;
use rusqlite::params;

use super::checkouts::{self, Plan, said};
use super::{Offline, There, repos, wire};
use crate::factory::{Factory, RequestError};
use crate::programs::Program;
use crate::trees;

/// PlaceAgent: starts moving `agent_id` to `computer_id` (home when empty),
/// once it's idle with no task running. How it goes shows in the agent's
/// placement.
pub(crate) fn place(factory: &Arc<Factory>, request: &v1::PlaceAgent) -> Result<v1::PlacementProgress, RequestError> {
    let (agent, to) = (request.agent_id.clone(), request.computer_id.clone());
    let refused = |text: String| Err(RequestError::Computer(text));
    let from = factory.computers.there(factory, &agent).map(|there| there.computer);
    {
        let mut inner = factory.lock();
        let Some(config) = inner.config.agent(&agent) else { return Err(RequestError::UnknownAgent(agent)) };
        let name = config.name.clone();
        if crate::proposals::is_admin(config) {
            return refused(format!("{name} is an admin agent, which stays on this computer."));
        }
        if from.as_deref().unwrap_or("") == to {
            return refused(format!("{name} is there already."));
        }
        if !to.is_empty() {
            let Some(there) = factory.computers.computer(factory, &to) else {
                return refused("That computer isn't one that joined this Claktory.".to_owned());
            };
            if factory.computers.role(factory, &to) == Some(v1::ComputerRole::Host) {
                return refused(super::host_takes_no_agents(&there.name));
            }
            match factory.computers.link(factory, &to) {
                Ok(_) => {}
                Err(Offline::NoContainment(why)) => {
                    let computer = &there.name;
                    return refused(format!(
                        "{name} can't move to {computer}: {computer} can't contain agents' commands. {}",
                        super::reported(&why)
                    ));
                }
                Err(_) => return refused(format!("{} isn't online, so {name} can't move there now.", there.name)),
            }
        }
        let running = factory.store.running_counts().unwrap_or_default().get(&agent).copied().unwrap_or(0);
        if running > 0 {
            return refused(format!("{name} has background tasks running. Stop them, or wait for them to end, then try again."));
        }
        if factory.computers.moving(factory).get(&agent).is_some_and(|placement| placement.stage() != v1::PlacementStage::Failed) {
            return refused(format!("{name} is moving already."));
        }
        let runtime = inner.agents.entry(agent.clone()).or_default();
        if runtime.running {
            return refused(format!("{name} is working. Wait until {name} is idle, or stop {name}, then try again."));
        }
        // Held as a run holds it: nothing starts it until it's moved.
        runtime.running = true;
        stage(factory, &agent, &to, v1::PlacementStage::Preparing, "");
        factory.broadcast_workspace(&inner);
    }
    tracing::info!(
        agent,
        from = from.as_deref().unwrap_or("home"),
        to = if to.is_empty() { "home" } else { to.as_str() },
        "an agent moves"
    );
    tokio::spawn(run(factory.clone(), agent.clone(), from, to));
    Ok(v1::PlacementProgress { agent_id: request.agent_id.clone(), stage: v1::PlacementStage::Preparing.into(), error: String::new() })
}

fn stage(factory: &Factory, agent: &str, to: &str, stage: v1::PlacementStage, error: &str) {
    let placement = v1::Placement { computer_id: to.to_owned(), stage: stage.into(), error: error.to_owned() };
    factory.computers.set_moving(factory, agent, Some(placement));
}

fn moved_to(factory: &Factory, agent: &str, to: &str, stage: v1::PlacementStage) {
    self::stage(factory, agent, to, stage, "");
    factory.broadcast_workspace(&factory.lock());
}

async fn run(factory: Arc<Factory>, agent: String, from: Option<String>, to: String) {
    let moved = async {
        if let Some(from) = &from {
            come_home(&factory, &agent, from, &to).await?;
        }
        if !to.is_empty() {
            go_there(&factory, &agent, &to).await?;
        }
        Ok::<(), String>(())
    }
    .await;
    match &moved {
        Ok(()) => factory.computers.set_moving(&factory, &agent, None),
        Err(error) => {
            tracing::warn!(agent, %error, "an agent's move failed");
            stage(&factory, &agent, &to, v1::PlacementStage::Failed, error);
        }
    }
    let mut inner = factory.lock();
    if let Some(runtime) = inner.agents.get_mut(&agent) {
        runtime.running = false;
    }
    factory.wake(&mut inner, &agent);
    factory.broadcast_workspace(&inner);
}

fn agent_name(factory: &Factory, agent: &str) -> String {
    factory.lock().config.agent(agent).map_or_else(|| agent.to_owned(), |config| config.name.clone())
}

/// The highest task number `agent` has had, here or on any computer.
fn highest_task(factory: &Factory, agent: &str) -> u64 {
    let db = factory.store.db();
    let Ok(mut statement) = db.prepare("SELECT task FROM tasks WHERE agent = ?1") else { return 0 };
    let tasks = statement.query_map([agent], |row| row.get::<_, String>(0));
    tasks.map(|rows| rows.flatten().filter_map(|task| task.strip_prefix("task-")?.parse::<u64>().ok()).max().unwrap_or(0)).unwrap_or(0)
}

fn offline(there: &There, name: &str, why: Offline) -> String {
    let computer = &there.name;
    match why {
        Offline::Away => format!(
            "{computer} is offline, so {name} can't move with its work there. Try again once {computer} is back, or remove {computer} to bring its agents home without their work there."
        ),
        Offline::OtherVersion => format!("{computer} runs a newer version of Claktory than this one. Update Claktory, then try again."),
        Offline::Removed => format!("{computer} was removed from Claktory."),
        Offline::NoContainment(why) => super::calls::no_containment(computer, &why),
    }
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.map_err(|error| error.to_string())?
}

/// The agent comes home from `from`, with its checkout there.
async fn come_home(factory: &Arc<Factory>, agent: &str, from: &str, to: &str) -> Result<(), String> {
    let name = agent_name(factory, agent);
    let there = factory.computers.there(factory, agent).ok_or_else(|| format!("{name} isn't on another computer."))?;
    let (plan, home_checkout) = {
        let inner = factory.lock();
        let config = inner.config.agent(agent).ok_or_else(|| format!("{name} was deleted."))?;
        let plan = checkouts::plan(factory, &inner.config, config).filter(|plan| checkouts::made(factory, plan));
        let source = crate::runner::source_folder(&factory.home, &inner.config, config);
        let home_checkout = trees::plan(&factory.home, agent, &source).ok();
        (plan, home_checkout)
    };
    if let (Some(plan), Some(checkout)) = (&plan, home_checkout) {
        let connection = factory.computers.link(factory, from).map_err(|why| offline(&there, &name, why))?;
        moved_to(factory, agent, to, v1::PlacementStage::Copying);
        let main = checkouts::main_branch(factory, plan).await.map_err(said)?;
        let main_tip = checkouts::sync_main(factory, &connection, plan, &main).await.map_err(said)?;
        let (shared, as_agent) = gits(factory, agent)?;
        let file = repos::temporary(&factory.home.root().join("computers"), "checkout")?;
        let received = async {
            let request = wire::Request::Depart {
                repo: plan.key.clone(),
                agent: agent.to_owned(),
                name: plan.name.clone(),
                branch: plan.checkout.branch.clone(),
                not: vec![main_tip],
            };
            let (mut send, mut receive) = connection.open(&request).await?;
            let _ = send.finish();
            wire::read::<wire::Answer>(&mut receive, wire::SMALL).await?.into_result()?;
            wire::receive_file(&mut receive, &file, checkouts::LAND_MOST).await
        }
        .await
        .map_err(|why| format!("{name}'s checkout didn't come from {}: {why}", there.name));
        let settled = match received {
            Ok(()) => {
                let (agent, file) = (agent.to_owned(), file.clone());
                blocking(move || settle_home(&checkout, &agent, &file, &shared, &as_agent)).await
            }
            Err(why) => Err(why),
        };
        let _ = std::fs::remove_file(&file);
        settled?;
        let others = async {
            let request = wire::Request::RepoState { repo: plan.key.clone(), main: main.clone(), branch: plan.checkout.branch.clone() };
            let state: wire::RepoState = checkouts::ask(&connection, &request).await?;
            checkouts::bring_others(factory, &connection, plan, &main, &state).await
        };
        if let Err(error) = others.await {
            tracing::warn!(agent, %error, "could not bring an agent's other branches home with it");
        }
        if factory.computers.git_there(factory, from) >= repos::FORGETS {
            let request = wire::Request::Forget {
                repo: plan.key.clone(),
                agent: agent.to_owned(),
                name: plan.name.clone(),
                branch: plan.checkout.branch.clone(),
            };
            let forgot = checkouts::ask::<wire::Answer>(&connection, &request).await.and_then(wire::Answer::into_result);
            if let Err(error) = forgot {
                tracing::warn!(agent, %error, "could not remove the checkout an agent left on another computer");
            }
        }
    }
    moved_to(factory, agent, to, v1::PlacementStage::Starting);
    let tasks = factory.home.agent_dir(agent).join("tasks");
    let after = highest_task(factory, agent);
    if let Err(error) = repos::seed_tasks(&tasks, after) {
        tracing::warn!(agent, %error, "could not seed an agent's task numbers");
    }
    {
        let db = factory.store.db();
        db.execute("DELETE FROM placements WHERE agent = ?1", [agent]).map_err(|error| error.to_string())?;
    }
    checkouts::forget(factory, agent);
    factory.computers.place(factory, agent, None);
    if let Err(error) = crate::extensions::monitors::moved(factory, agent) {
        tracing::error!(agent, %error, "could not move an agent's monitors with it");
    }
    tracing::info!(agent, from, "an agent came home");
    Ok(())
}

/// The checkout here from a bundle its worker made: its branch and its
/// work not committed, put back as changes not committed.
fn settle_home(checkout: &trees::Checkout, agent: &str, file: &Path, shared: &Program, as_agent: &Program) -> Result<(), String> {
    let repo = &checkout.repo;
    let file = file.to_str().ok_or("Claktory's folder isn't a path git takes.")?;
    git(repo, &["bundle", "verify", "-q", file], shared).map_err(|why| format!("What came isn't a bundle git takes: {why}"))?;
    let moved = repos::work_ref(agent);
    let heads = git(repo, &["bundle", "list-heads", file, &moved], shared)?;
    let work = heads
        .lines()
        .filter_map(|line| line.split_once(' '))
        .find(|(_, name)| *name == moved)
        .map(|(id, _)| id.to_owned())
        .filter(|id| repos::commit_id(id))
        .ok_or("What came doesn't hold the agent's work.")?;
    // A checkout left here from before it moved is the branch's old state.
    if checkout.tree.exists() {
        trees::discard(checkout, as_agent)?;
    }
    let branch = format!("+refs/heads/{0}:refs/heads/{0}", checkout.branch);
    git(repo, &["-c", "fetch.fsckObjects=true", "fetch", "-q", "--no-tags", "--no-write-fetch-head", file, &branch, &moved], shared)?;
    trees::ensure(checkout, as_agent)?;
    repos::apply_work(&checkout.tree, &work, as_agent)
}

/// The agent goes to `to`, with its checkout here.
async fn go_there(factory: &Arc<Factory>, agent: &str, to: &str) -> Result<(), String> {
    let name = agent_name(factory, agent);
    let there = factory.computers.computer(factory, to).ok_or_else(|| "That computer was removed.".to_owned())?;
    let connection = factory.computers.link(factory, to).map_err(|why| offline(&there, &name, why))?;
    let (plan, local) = {
        let inner = factory.lock();
        let config = inner.config.agent(agent).ok_or_else(|| format!("{name} was deleted."))?;
        let plan = checkouts::plan_on(factory, &inner.config, config, there.clone());
        let local = crate::runner::checkout(&factory.home, &inner.config, config);
        (plan, local)
    };
    moved_to(factory, agent, to, v1::PlacementStage::Copying);
    let after = highest_task(factory, agent);
    let seeded: wire::Answer = checkouts::ask(&connection, &wire::Request::TasksAfter { agent: agent.to_owned(), after }).await?;
    seeded.into_result()?;
    let carried = match (&plan, &local) {
        (Some(plan), Some(local)) if local.repo == plan.checkout.repo => {
            carry(factory, &connection, plan, local)
                .await
                .map_err(|why| format!("{name}'s checkout didn't reach {}: {why}", there.name))?;
            true
        }
        _ => false,
    };
    moved_to(factory, agent, to, v1::PlacementStage::Starting);
    {
        let db = factory.store.db();
        db.execute("INSERT OR REPLACE INTO placements (agent, computer) VALUES (?1, ?2)", params![agent, to])
            .map_err(|error| error.to_string())?;
        if let (true, Some(plan)) = (carried, &plan) {
            db.execute(
                "INSERT OR REPLACE INTO remote_checkouts (agent, computer, repo) VALUES (?1, ?2, ?3)",
                params![agent, to, plan.repo()],
            )
            .map_err(|error| error.to_string())?;
        }
    }
    factory.computers.place(factory, agent, Some(to));
    if let Err(error) = crate::extensions::monitors::moved(factory, agent) {
        tracing::error!(agent, %error, "could not move an agent's monitors with it");
    }
    if let (true, Some(local)) = (carried, local)
        && let Err(error) = blocking({
            let as_agent = crate::sandbox::git_for(factory, agent);
            move || trees::discard(&local, &as_agent?)
        })
        .await
    {
        tracing::warn!(agent, %error, "could not remove a checkout whose agent moved to another computer");
    }
    tracing::info!(agent, to, "an agent moved to another computer");
    Ok(())
}

/// Sends the checkout here there: main first, then a bundle of its branch
/// and its work not committed.
async fn carry(factory: &Arc<Factory>, connection: &wire::Link, plan: &Plan, local: &trees::Checkout) -> Result<(), String> {
    let main = checkouts::main_branch(factory, plan).await.map_err(said)?;
    let main_tip = checkouts::sync_main(factory, connection, plan, &main).await.map_err(said)?;
    let (shared, as_agent) = gits(factory, &plan.agent)?;
    let file = repos::temporary(&factory.home.root().join("computers"), "checkout")?;
    let packed = {
        let (local, file, agent) = (local.clone(), file.clone(), plan.agent.clone());
        blocking(move || pack_here(&local, &agent, &file, &main_tip, &shared, &as_agent)).await
    };
    let sent = match packed {
        Ok(work) => {
            async {
                let request = wire::Request::Arrive {
                    repo: plan.key.clone(),
                    agent: plan.agent.clone(),
                    name: plan.name.clone(),
                    branch: plan.checkout.branch.clone(),
                    work: Some(work),
                };
                let (mut send, mut receive) = connection.open(&request).await?;
                wire::send_file(&mut send, &file).await?;
                wire::read::<wire::Answer>(&mut receive, wire::SMALL).await?.into_result()
            }
            .await
        }
        Err(why) => Err(why),
    };
    let _ = std::fs::remove_file(&file);
    sent
}

/// A bundle of the checkout's branch and its work not committed, without
/// what main there holds; the work's commit.
fn pack_here(
    local: &trees::Checkout,
    agent: &str,
    file: &Path,
    main_tip: &str,
    shared: &Program,
    as_agent: &Program,
) -> Result<String, String> {
    let work = repos::work_commit(&local.tree, as_agent)?;
    let moved = repos::work_ref(agent);
    git(&local.repo, &["update-ref", &moved, &work], shared)?;
    let path = file.to_str().ok_or("Claktory's folder isn't a path git takes.")?;
    let head = format!("refs/heads/{}", local.branch);
    let made = repos::bundle_checkout(&local.repo, path, &head, &moved, &[main_tip.to_owned()], shared);
    let _ = git(&local.repo, &["update-ref", "-d", &moved], shared);
    made.map(|_| work)
}

/// git for a move here: factoryd's for the main checkout's repository its
/// agents share, and the agent's own for its checkout (adding or removing
/// it, its work committed or put back), as its commands run.
fn gits(factory: &Factory, agent: &str) -> Result<(Program, Program), String> {
    let shared = checkouts::shared_git(factory).map_err(said)?;
    let as_agent = crate::sandbox::git_for(factory, agent).map_err(|why| format!("{}: {why}", factory_agent::sandbox::REFUSED))?;
    Ok((shared, as_agent))
}

fn git(dir: &Path, args: &[&str], run: &Program) -> Result<String, String> {
    repos::git_as(dir, args, run)
}
