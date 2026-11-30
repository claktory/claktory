//! The landing queue: `tree_land` puts an agent's branch in line for the
//! branch it lands on in its repository, and each line lands one branch at
//! a time. It rebases the branch onto the target in the agent's checkout
//! (here, or on the computer the agent works on: `computers::checkouts`),
//! runs the project's check (`ProjectConfig::land_check`) there, and
//! fast-forwards the target as `trees::land_onto` does, rewind guard and
//! all; the agent hears how it went in an event. A branch with nothing
//! ahead of it, in a project with no check, lands at once instead, and
//! tree_land says how it went.
//!
//! A hold (`tree_hold`, the app's SetLandHold) stops a line except for the
//! branches it lets through, until it's lifted. Lines and holds are kept in
//! factory.db (`SCHEMA`), so they outlast a restart (`resume`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use factory_protocol::v1;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::{Unrebased, git};
use crate::config::{AgentConfig, Config};
use crate::factory::Factory;
use crate::programs::Program;

pub(crate) const SCHEMA: &str = "
-- Branches in line to land, one per agent: its repository (the main
-- checkout's folder), the branch it lands on, and how far it got: '' while
-- it waits, else 'rebasing', 'checking' or 'landing', since step_at (ms).
CREATE TABLE land_queue (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    agent TEXT NOT NULL UNIQUE,
    repo TEXT NOT NULL,
    target TEXT NOT NULL,
    allow_rewinds INTEGER NOT NULL DEFAULT 0,
    queued INTEGER NOT NULL,
    step TEXT NOT NULL DEFAULT '',
    step_at INTEGER NOT NULL DEFAULT 0
);
-- Lines that land only what `allow` names (agents' ids or names, or
-- branches, as JSON) until lifted: why, who held it ('' for the person),
-- since when (ms), and the project it was held from.
CREATE TABLE land_holds (
    repo TEXT NOT NULL,
    target TEXT NOT NULL,
    reason TEXT NOT NULL,
    by_agent TEXT NOT NULL,
    allow TEXT NOT NULL DEFAULT '[]',
    since INTEGER NOT NULL,
    project TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (repo, target)
);
";

/// The migration that kept the checklist item a branch in line lands for.
pub(crate) const ITEM: &str = "
-- The item's key ('agent#12'), recorded on once the branch lands; '' for none.
ALTER TABLE land_queue ADD COLUMN item TEXT NOT NULL DEFAULT '';
";

/// A check's time limit when the project sets none, in minutes.
pub(crate) const CHECK_MINUTES: u32 = 20;
/// How many times a branch is rebased and checked again when its target
/// moved meanwhile, before it's sent back.
pub(crate) const TRIES: usize = 3;
/// How much of a check's output is kept, from its end, and the most of one
/// of its lines: what comes home, hidden before it's cut any shorter.
const TAIL_BYTES: usize = 64 * 1024;
const LINE_KEPT: usize = 4096;
/// The most of a check's last lines an agent is told.
const TAIL_LINES: usize = 30;
/// The most of one of them it's told.
const LINE_CHARS: usize = 300;
/// The most of a hold's reason kept, and of the names it lets through.
const REASON_CHARS: usize = 300;
const ALLOW_MOST: usize = 50;

/// The project's check: a command run in the checkout once it's rebased,
/// stopped after `minutes`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Check {
    pub(crate) command: String,
    pub(crate) minutes: u32,
}

impl Check {
    /// The check of the project `agent` is in, if it sets one.
    pub(crate) fn of(config: &Config, agent: &AgentConfig) -> Option<Check> {
        let project = config.project(agent.project.as_deref()?)?;
        let command = project.land_check.trim();
        let minutes = if project.land_check_minutes == 0 { CHECK_MINUTES } else { project.land_check_minutes };
        (!command.is_empty()).then(|| Check { command: command.to_owned(), minutes })
    }
}

/// How rebasing a checkout and running the check in it went.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Prepared {
    /// Ready to land: the commit that was checked.
    Ready {
        tip: String,
    },
    Unrebased(Unrebased),
    CheckFailed {
        code: Option<i32>,
        tail: String,
    },
    TimedOut {
        minutes: u32,
        tail: String,
    },
    /// It left the line meanwhile.
    Cancelled,
    Failed(String),
}

impl Prepared {
    /// Why it isn't landed, for the agent, of a branch landing on `target`
    /// with `check`; None when it's ready. The check's output is hidden
    /// with `hide` before it's cut, so no cut leaves a piece of a value.
    pub(crate) fn refusal(&self, target: &str, check: Option<&Check>, hide: &dyn Fn(&str) -> String) -> Option<String> {
        let command = check.map(|check| check.command.as_str()).unwrap_or_default();
        let shown = |tail: &str| last_lines(&hide(tail));
        Some(match self {
            Prepared::Ready { .. } => return None,
            Prepared::Unrebased(why) => format!("Not landed: {}", why.words(target)),
            Prepared::CheckFailed { code, tail } => {
                let code = code.map_or_else(|| "it was stopped".to_owned(), |code| format!("it exited with {code}"));
                format!(
                    "Not landed on {target}: the project's check ({command}) failed after rebasing onto {target}; {code}. Its last lines:\n\n{}\n\nFix it, commit, and call tree_land again.",
                    shown(tail)
                )
            }
            Prepared::TimedOut { minutes, tail } => format!(
                "Not landed on {target}: the project's check ({command}) took longer than its {minutes} minutes and was stopped. Its last lines:\n\n{}\n\nMake it pass faster, or ask for a longer time limit in the project's settings, then call tree_land again.",
                shown(tail)
            ),
            Prepared::Cancelled => format!("Not landed on {target}: you left the line."),
            Prepared::Failed(why) => format!("Not landed on {target}: {why}"),
        })
    }
}

/// Rebases the checkout at `tree` onto `onto` (the target's commit, or
/// the name it has there) and runs `check` in it, with `path` as its PATH:
/// `checking` is called as the check starts. `cancel` stops it. Its git and
/// the check run as `run` says, as the agent's commands do.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn prepare(
    tree: &Path,
    onto: &str,
    check: Option<&Check>,
    agent: &str,
    path: &str,
    cancel: &CancellationToken,
    checking: impl FnOnce(),
    run: &Program,
) -> Prepared {
    let rebased = {
        let (tree, onto, run) = (tree.to_path_buf(), onto.to_owned(), run.clone());
        tokio::task::spawn_blocking(move || {
            super::rebase(&tree, &onto, &run).and_then(|_| git(&tree, &["rev-parse", "HEAD"], &run).map_err(Unrebased::Failed))
        })
        .await
    };
    let tip = match rebased {
        Ok(Ok(tip)) => tip,
        Ok(Err(why)) => return Prepared::Unrebased(why),
        Err(error) => return Prepared::Failed(error.to_string()),
    };
    if cancel.is_cancelled() {
        return Prepared::Cancelled;
    }
    let Some(check) = check else { return Prepared::Ready { tip } };
    checking();
    match run_check(agent, tree, check, path, cancel, run.contained()).await {
        Checked::Passed => Prepared::Ready { tip },
        Checked::Failed { code, tail } => Prepared::CheckFailed { code, tail },
        Checked::TimedOut(tail) => Prepared::TimedOut { minutes: check.minutes, tail },
        Checked::Cancelled => Prepared::Cancelled,
        Checked::Couldnt(why) => Prepared::Failed(format!("the project's check couldn't run: {why}")),
    }
}

enum Checked {
    Passed,
    Failed { code: Option<i32>, tail: String },
    TimedOut(String),
    Cancelled,
    Couldnt(String),
}

/// The end of a command's output, as it comes.
#[derive(Default)]
struct Tail(Vec<u8>);

impl Tail {
    fn push(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
        if self.0.len() > 2 * TAIL_BYTES {
            self.0.drain(..self.0.len() - TAIL_BYTES);
        }
    }

    /// What comes home: its last TAIL_BYTES from the start of a line, each
    /// line cut to LINE_KEPT.
    fn kept(&self) -> String {
        let start = self.0.len().saturating_sub(TAIL_BYTES);
        let text = String::from_utf8_lossy(&self.0[start..]);
        let text = if start > 0 { text.split_once('\n').map_or("", |(_, rest)| rest) } else { &text };
        text.lines().map(|line| cut(line.trim_end_matches('\r'), LINE_KEPT)).collect::<Vec<_>>().join("\n")
    }
}

/// `line`, cut to `most` characters with an ellipsis.
fn cut(line: &str, most: usize) -> String {
    if line.chars().count() > most { format!("{}…", line.chars().take(most).collect::<String>()) } else { line.to_owned() }
}

/// The last lines of a check's output, hidden already, each cut short, in
/// a block.
fn last_lines(output: &str) -> String {
    let lines: Vec<&str> = output.trim_end().lines().collect();
    let shown: Vec<String> = lines[lines.len().saturating_sub(TAIL_LINES)..].iter().map(|line| cut(line, LINE_CHARS)).collect();
    if shown.is_empty() { "(it printed nothing)".to_owned() } else { format!("```\n{}\n```", shown.join("\n")) }
}

/// Runs the check's command in `folder` as agents' commands run (contained
/// as `contained` says, or else under `confine`, in a process group of its
/// own, and what asks who you are stopped), its output and errors
/// together, until it ends, its time limit passes or `cancel` fires.
async fn run_check(
    agent: &str,
    folder: &Path,
    check: &Check,
    path: &str,
    cancel: &CancellationToken,
    contained: Option<&factory_agent::sandbox::Contained>,
) -> Checked {
    use tokio::io::AsyncReadExt;
    #[cfg(windows)]
    if contained.is_some() {
        return Checked::Couldnt(format!("{}: Claktory can't contain commands on Windows yet", factory_agent::sandbox::REFUSED));
    }
    #[cfg(windows)]
    let spawned = factory_agent::windows::shell::Shell::get().and_then(|shell| {
        let extra = [("PATH".to_owned(), zeroize::Zeroizing::new(path.to_owned()))];
        let environment = shell.environment(std::env::vars_os(), &extra)?;
        shell.spawn_check(folder, &check.command, environment).map(|(child, _)| child)
    });
    #[cfg(unix)]
    let script = format!("exec 2>&1\n{}", check.command);
    #[cfg(unix)]
    let spawned = factory_agent::sandbox::spawn("bash", contained, |spawning| {
        spawning
            .args(["--noprofile", "--norc", "-o", "pipefail", "-c", &script])
            .env("PATH", path)
            .current_dir(folder)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
    });
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => return Checked::Couldnt(error.to_string()),
    };
    let pid = child.id();
    let guard = pid.map(|pid| factory_agent::tools::asking::Guard::watch(pid, agent, None));
    let Some(mut stdout) = child.stdout.take() else { return Checked::Couldnt("it has no output".to_owned()) };
    let tail = Mutex::new(Tail::default());
    let ran = async {
        let mut buffer = vec![0u8; 8192];
        while let Ok(read) = stdout.read(&mut buffer).await {
            if read == 0 {
                break;
            }
            locked(&tail).push(&buffer[..read]);
        }
        child.wait().await
    };
    let limit = Duration::from_secs(u64::from(check.minutes.max(1)) * 60);
    let stop = || {
        if let Some(pid) = pid {
            factory_agent::tools::bash::stop_group(pid);
        }
    };
    let status = tokio::select! {
        status = ran => status,
        () = tokio::time::sleep(limit) => {
            stop();
            return Checked::TimedOut(locked(&tail).kept());
        }
        () = cancel.cancelled() => {
            stop();
            return Checked::Cancelled;
        }
    };
    let said = guard.map(|guard| guard.said()).unwrap_or_default();
    let mut tail = locked(&tail);
    if !said.is_empty() {
        tail.push(format!("\n{said}\n").as_bytes());
    }
    match status {
        Ok(status) if status.success() => Checked::Passed,
        Ok(status) => Checked::Failed { code: status.code(), tail: tail.kept() },
        Err(error) => Checked::Couldnt(error.to_string()),
    }
}

/// A branch in line.
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    id: i64,
    pub(crate) agent: String,
    pub(crate) repo: String,
    pub(crate) target: String,
    allow_rewinds: bool,
    pub(crate) queued: i64,
    pub(crate) step: String,
    pub(crate) step_at: i64,
    /// The checklist item it lands for ("agent#12"); empty for none.
    item: String,
}

/// A line on hold.
#[derive(Clone, Debug)]
pub(crate) struct Hold {
    pub(crate) repo: String,
    pub(crate) target: String,
    pub(crate) reason: String,
    /// The agent that held it; empty for the person.
    pub(crate) by: String,
    pub(crate) allow: Vec<String>,
    pub(crate) since: i64,
    project: String,
}

const ENTRY: &str = "SELECT id, agent, repo, target, allow_rewinds, queued, step, step_at, item FROM land_queue";

fn entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        id: row.get(0)?,
        agent: row.get(1)?,
        repo: row.get(2)?,
        target: row.get(3)?,
        allow_rewinds: row.get(4)?,
        queued: row.get(5)?,
        step: row.get(6)?,
        step_at: row.get(7)?,
        item: row.get(8)?,
    })
}

/// The branches in line, in order: in the line `of` (its repository and
/// target), or all of them.
fn entries(db: &rusqlite::Connection, of: Option<(&str, &str)>) -> Vec<Entry> {
    let read = || -> rusqlite::Result<Vec<Entry>> {
        let mut statement = db.prepare(&format!("{ENTRY} WHERE ?1 IS NULL OR (repo = ?1 AND target = ?2) ORDER BY id"))?;
        statement.query_map(params![of.map(|of| of.0), of.map(|of| of.1)], entry)?.collect()
    };
    read().unwrap_or_else(|error| {
        tracing::error!(%error, "could not read the landing queue");
        Vec::new()
    })
}

fn entry_of(db: &rusqlite::Connection, agent: &str) -> Option<Entry> {
    db.query_row(&format!("{ENTRY} WHERE agent = ?1"), [agent], entry).optional().ok().flatten()
}

/// The holds on the line `of`, or all of them.
fn holds(db: &rusqlite::Connection, of: Option<(&str, &str)>) -> Vec<Hold> {
    let read = || -> rusqlite::Result<Vec<Hold>> {
        let mut statement = db.prepare(
            "SELECT repo, target, reason, by_agent, allow, since, project FROM land_holds \
             WHERE ?1 IS NULL OR (repo = ?1 AND target = ?2) ORDER BY since",
        )?;
        statement
            .query_map(params![of.map(|of| of.0), of.map(|of| of.1)], |row| {
                Ok(Hold {
                    repo: row.get(0)?,
                    target: row.get(1)?,
                    reason: row.get(2)?,
                    by: row.get(3)?,
                    allow: serde_json::from_str(&row.get::<_, String>(4)?).unwrap_or_default(),
                    since: row.get(5)?,
                    project: row.get(6)?,
                })
            })?
            .collect()
    };
    read().unwrap_or_else(|error| {
        tracing::error!(%error, "could not read the holds on landing");
        Vec::new()
    })
}

fn hold_of(factory: &Factory, repo: &str, target: &str) -> Option<Hold> {
    holds(&factory.store.db(), Some((repo, target))).into_iter().next()
}

/// Whether `hold` lets `agent`'s branch through: it names the agent, by id
/// or name, or its branch.
fn lets_through(factory: &Factory, config: &Config, hold: &Hold, agent: &str) -> bool {
    let name = config.agent(agent).map(|agent| agent.name.as_str()).unwrap_or_default();
    let branch = format!("{}/{agent}", super::branch_prefix(&factory.home));
    hold.allow.iter().any(|allowed| allowed == agent || allowed == &branch || (!name.is_empty() && allowed.eq_ignore_ascii_case(name)))
}

/// A line: the home it's in, its repository and the branch it lands on.
type Key = (PathBuf, String, String);

fn key(factory: &Factory, repo: &str, target: &str) -> Key {
    (factory.home.root().to_path_buf(), repo.to_owned(), target.to_owned())
}

/// The lines landing now, each by one task (`run`) or a tree_land that
/// lands at once.
static RUNNING: Mutex<Option<HashSet<Key>>> = Mutex::new(None);
/// What stops what runs for a branch in line, by its home and entry.
static CANCELS: Mutex<Option<HashMap<(PathBuf, i64), CancellationToken>>> = Mutex::new(None);

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The line `key` is the caller's to land from until the guard goes.
struct Running(Key);

impl Running {
    fn claim(key: Key) -> Option<Running> {
        locked(&RUNNING).get_or_insert_with(HashSet::new).insert(key.clone()).then(|| Running(key))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(running) = locked(&RUNNING).as_mut() {
            running.remove(&self.0);
        }
    }
}

/// Lets go of the line, and starts it again if a branch in it can land:
/// one queued while it let go is never left waiting.
fn release(factory: &Arc<Factory>, running: Running) {
    let Running(key) = &running;
    let (repo, target) = (key.1.clone(), key.2.clone());
    drop(running);
    if next(factory, &repo, &target).is_some() {
        kick(factory, &repo, &target);
    }
}

/// Starts landing the line, unless it's landing already.
fn kick(factory: &Arc<Factory>, repo: &str, target: &str) {
    if let Some(running) = Running::claim(key(factory, repo, target)) {
        tokio::spawn(run(Arc::downgrade(factory), running));
    }
}

/// The first branch in the line that can land now: the first, or under a
/// hold the first it lets through.
fn next(factory: &Factory, repo: &str, target: &str) -> Option<Entry> {
    let line = entries(&factory.store.db(), Some((repo, target)));
    let first = line.first()?.clone();
    let Some(hold) = hold_of(factory, repo, target) else { return Some(first) };
    let inner = factory.lock();
    line.into_iter().find(|entry| lets_through(factory, &inner.config, &hold, &entry.agent))
}

/// Lands the line's branches, one at a time, until none can land.
async fn run(factory: Weak<Factory>, running: Running) {
    let (repo, target) = (running.0.1.clone(), running.0.2.clone());
    loop {
        let Some(factory) = factory.upgrade() else { return };
        let Some(entry) = next(&factory, &repo, &target) else {
            release(&factory, running);
            return;
        };
        let cancel = CancellationToken::new();
        let home = factory.home.root().to_path_buf();
        locked(&CANCELS).get_or_insert_with(HashMap::new).insert((home.clone(), entry.id), cancel.clone());
        let check = {
            let inner = factory.lock();
            inner.config.agent(&entry.agent).and_then(|agent| Check::of(&inner.config, agent))
        };
        let job = Job {
            agent: entry.agent.clone(),
            target: entry.target.clone(),
            allow_rewinds: entry.allow_rewinds,
            entry: Some(entry.id),
            item: entry.item.clone(),
        };
        let landed = land_job(&factory, &job, check.as_ref(), &cancel).await;
        if let Some(cancels) = locked(&CANCELS).as_mut() {
            cancels.remove(&(home, entry.id));
        }
        let removed = factory.store.db().execute("DELETE FROM land_queue WHERE id = ?1", [entry.id]).unwrap_or_else(|error| {
            tracing::error!(%error, "could not take a branch out of the landing queue");
            0
        });
        if removed > 0 && !cancel.is_cancelled() {
            tell(&factory, &entry.agent, &entry.target, landed);
        }
        factory.broadcast_workspace(&factory.lock());
    }
}

/// Tells the agent how landing its branch went.
fn tell(factory: &Arc<Factory>, agent: &str, target: &str, landed: Result<String, String>) {
    if factory.lock().config.agent(agent).is_none() {
        return;
    }
    let (summary, text) = match landed {
        Ok(text) if text.starts_with("Landed") => (format!("Your branch landed on {target}"), text),
        Ok(text) => (format!("Nothing to land on {target}"), text),
        Err(why) => (format!("Your branch didn't land on {target}"), why),
    };
    factory.deliver_event(agent, text, crate::factory::host_event(summary));
}

/// What to land: the agent's branch on `target`, its entry in line when
/// it's in one, and the checklist item it lands for ("agent#12"; empty for
/// none).
struct Job {
    agent: String,
    target: String,
    allow_rewinds: bool,
    entry: Option<i64>,
    item: String,
}

/// How far landing a branch got, for the app.
#[derive(Clone, Copy)]
pub(crate) enum Step {
    Rebasing,
    Checking,
    Landing,
}

impl Step {
    fn name(self) -> &'static str {
        match self {
            Step::Rebasing => "rebasing",
            Step::Checking => "checking",
            Step::Landing => "landing",
        }
    }
}

/// Records how far the branch in line `entry` got, and shows it.
pub(crate) fn set_step(factory: &Factory, entry: Option<i64>, step: Step) {
    let Some(entry) = entry else { return };
    let set = factory
        .store
        .db()
        .execute("UPDATE land_queue SET step = ?1, step_at = ?2 WHERE id = ?3", params![step.name(), crate::transcript::now_ms(), entry]);
    if let Err(error) = set {
        tracing::error!(%error, "could not record how far a landing got");
    }
    factory.broadcast_workspace(&factory.lock());
}

/// Rebases the agent's branch onto the target, checks it and lands it, in
/// its checkout here or on its computer.
async fn land_job(factory: &Arc<Factory>, job: &Job, check: Option<&Check>, cancel: &CancellationToken) -> Result<String, String> {
    if factory.computers.there(factory, &job.agent).is_some() {
        let prepare = Prepare { check: check.cloned(), cancel: cancel.clone(), entry: job.entry, item: job.item.clone() };
        return crate::computers::checkouts::land(factory, &job.agent, Some(&job.target), job.allow_rewinds, &prepare).await;
    }
    let checkout = {
        let inner = factory.lock();
        let me = crate::extensions::caller(&inner.config, &job.agent)?;
        crate::runner::checkout(&factory.home, &inner.config, me)
    };
    let checkout = checkout.ok_or("You have no checkout of your own to land.")?;
    // Its git and the check run as the agent's commands do; one that can't
    // be contained doesn't land.
    let run = crate::sandbox::git_for(factory, &job.agent).map_err(|why| format!("Not landed: {}: {why}", factory_agent::sandbox::REFUSED))?;
    let path = crate::update::agents_path(&factory.home);
    let target = &job.target;
    for attempt in 1..=TRIES {
        let before = target_tip(&checkout.repo, target, &run).await?;
        set_step(factory, job.entry, Step::Rebasing);
        let checking = || set_step(factory, job.entry, Step::Checking);
        let prepared = prepare(&checkout.tree, &before, check, &job.agent, &path, cancel, checking, &run).await;
        let tip = match prepared {
            Prepared::Ready { tip } => tip,
            refused => {
                return Err(refused.refusal(target, check, &|text| factory.redaction_for(&job.agent).redact(text)).unwrap_or_default());
            }
        };
        set_step(factory, job.entry, Step::Landing);
        if target_tip(&checkout.repo, target, &run).await? != before && attempt < TRIES {
            continue;
        }
        return finish(factory, &job.agent, &checkout.repo, target, &tip, job.allow_rewinds, target, &job.item, &run).await;
    }
    Err(format!("Not landed: {target} kept moving while Claktory rebased and checked your branch. Call tree_land again."))
}

/// The commit `target` is at in `repo`, read with `run`.
pub(crate) async fn target_tip(repo: &Path, target: &str, run: &Program) -> Result<String, String> {
    let (repo, head, run) = (repo.to_path_buf(), format!("refs/heads/{target}^{{commit}}"), run.clone());
    tokio::task::spawn_blocking(move || git(&repo, &["rev-parse", "-q", "--verify", &head], &run))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|_| format!("There's no branch {target} to land on."))
}

/// What the landing queue gives a placed agent's landing
/// (`computers::checkouts::land`): the check to run there, what stops it,
/// its entry in line and the checklist item it lands for.
pub(crate) struct Prepare {
    pub(crate) check: Option<Check>,
    pub(crate) cancel: CancellationToken,
    pub(crate) entry: Option<i64>,
    pub(crate) item: String,
}

/// Lands `tip` on `target` in `repo` (`trees::land_onto`), saying which
/// files others claimed it touches; `rebase` is what the agent rebases
/// onto to catch up with the target. What landed is recorded on checklist
/// item `item` ("agent#12"), or with none the agent is told how to record
/// it. Its git runs as `run` says.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn finish(
    factory: &Arc<Factory>,
    agent: &str,
    repo: &Path,
    target: &str,
    tip: &str,
    allow_rewinds: bool,
    rebase: &str,
    item: &str,
    run: &Program,
) -> Result<String, String> {
    let (factory, agent, repo, target, tip, rebase, item, run) = (
        factory.clone(),
        agent.to_owned(),
        repo.to_path_buf(),
        target.to_owned(),
        tip.to_owned(),
        rebase.to_owned(),
        item.to_owned(),
        run.clone(),
    );
    tokio::task::spawn_blocking(move || {
        let head = format!("refs/heads/{target}");
        let paths: Vec<String> = git(&repo, &["diff", "--name-only", "-z", &head, &tip], &run)
            .map(|names| names.split('\0').filter(|name| !name.is_empty()).map(str::to_owned).collect())
            .unwrap_or_default();
        let warnings = claims::touched(&factory, &agent, &repo, &paths);
        let before = git(&repo, &["rev-parse", "-q", "--verify", &format!("{head}^{{commit}}")], &run).ok();
        let mut landed = super::land_onto(&repo, &target, &tip, allow_rewinds, &rebase, &run)?;
        if landed.starts_with("Landed") {
            claims::landed(&factory, &agent, &repo, &paths);
            let commits = before.map(|before| landed_commits(&repo, &before, &tip, &run)).unwrap_or_default();
            landed.push(' ');
            landed.push_str(&record(&factory, &agent, &item, &repo, &target, &commits));
        }
        Ok(if warnings.is_empty() { landed } else { format!("{landed}\n\n{}", warnings.join("\n")) })
    })
    .await
    .map_err(|error| error.to_string())?
}

/// The commits from `before` to `tip`, oldest first: each one's hash and
/// subject line.
fn landed_commits(repo: &Path, before: &str, tip: &str, run: &Program) -> Vec<(String, String)> {
    git(repo, &["log", "--reverse", "--format=%H%x1f%s", &format!("{before}..{tip}")], run)
        .map(|listed| {
            listed.lines().filter_map(|line| line.split_once('\x1f')).map(|(hash, subject)| (hash.to_owned(), subject.to_owned())).collect()
        })
        .unwrap_or_default()
}

/// Records `commits` as landed on `target` for checklist item `item`, and
/// says so; with no item, says how to record them.
fn record(factory: &Arc<Factory>, agent: &str, item: &str, repo: &Path, target: &str, commits: &[(String, String)]) -> String {
    use crate::extensions::checklist::team;
    if item.is_empty() {
        return unrecorded(factory, agent, target, commits.last());
    }
    let mut problems = Vec::new();
    for (hash, message) in commits {
        let landed = team::Landed {
            hash: hash.clone(),
            message: message.clone(),
            onto: target.to_owned(),
            repo: repo.to_string_lossy().into_owned(),
            at_ms: crate::transcript::now_ms(),
        };
        if let Err(problem) = team::record_landed(factory, agent, item, landed) {
            problems.push(problem);
        }
    }
    let named = team::reference(factory, agent, item);
    match problems.first() {
        None => format!("Recorded on {named}."),
        Some(problem) => format!("Not recorded on {named}: {problem}"),
    }
}

/// What tree_land says when what landed is on no checklist item: the
/// agent's items in progress, and the checklist_update that records it.
fn unrecorded(factory: &Factory, agent: &str, target: &str, last: Option<&(String, String)>) -> String {
    use crate::extensions::checklist::team;
    let working = team::in_progress(factory, agent);
    let hash = last.map_or("…", |(hash, _)| hash.as_str());
    let landed = serde_json::json!({"hash": hash, "onto": target});
    let (have, update) = match working.first() {
        None => (
            "you have none in progress".to_owned(),
            format!("{{\"updates\":[{{\"id\":N,\"landed\":{landed}}}]}}, N being the item's number"),
        ),
        Some((key, _)) => {
            let (list, id) = key.rsplit_once('#').unwrap_or_default();
            let mut update = serde_json::json!({"updates": [{"id": id.parse::<u32>().unwrap_or_default(), "landed": landed}]});
            if list != agent {
                update["agent"] = serde_json::json!(list);
            }
            let named: Vec<String> = working.iter().map(|(key, _)| team::reference(factory, agent, key)).collect();
            let n = working.len();
            (format!("you have {n} in progress ({})", named.join(", ")), format!("{update} for {}", named[0]))
        }
    };
    format!("Not recorded on an item: {have}. Record it with checklist_update {update}, and pass item to tree_land next time.")
}

/// Claims on paths (`crate::claims`, coming): what a landing touches that
/// others claimed, and what it landed.
mod claims {
    use std::path::Path;
    use std::sync::Arc;

    use crate::factory::Factory;

    pub(super) fn touched(_factory: &Arc<Factory>, _agent: &str, _repo: &Path, _paths: &[String]) -> Vec<String> {
        Vec::new()
    }

    pub(super) fn landed(_factory: &Arc<Factory>, _agent: &str, _repo: &Path, _paths: &[String]) {}
}

/// Where `agent` lands: its repository (the main checkout's folder), and
/// the branch `onto` or the main checkout's.
async fn line_of(factory: &Arc<Factory>, agent: &str, onto: Option<&str>) -> Result<(PathBuf, String), String> {
    let repo = {
        let inner = factory.lock();
        let me = crate::extensions::caller(&inner.config, agent)?;
        match crate::computers::checkouts::plan(factory, &inner.config, me) {
            Some(plan) if crate::computers::checkouts::made(factory, &plan) => Some(plan.checkout.repo),
            Some(_) => None,
            None => crate::runner::checkout(&factory.home, &inner.config, me).map(|checkout| checkout.repo),
        }
    };
    let repo = repo.ok_or("You have no checkout of your own to land.")?;
    let onto = onto.map(str::to_owned);
    let run = crate::programs::git(&factory.home).map_err(|why| format!("Claktory can't run git safely here: {why}"))?;
    tokio::task::spawn_blocking(move || {
        let target = match onto {
            Some(onto) => onto,
            None => super::main_branch(&repo, &run)
                .ok_or_else(|| format!("The main checkout, {}, isn't on a branch, so there's nothing to land on.", repo.display()))?,
        };
        if !crate::computers::repos::plain_branch(&target) {
            return Err(format!("{target} isn't a branch name tree_land lands on."));
        }
        if git(&repo, &["rev-parse", "-q", "--verify", &format!("refs/heads/{target}^{{commit}}")], &run).is_err() {
            return Err(format!(
                "There's no branch {target} in {} to land on: tree_land moves a branch that's there, and never makes one.",
                repo.display()
            ));
        }
        Ok((repo, target))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// The checklist item a landing is for, as its key ("agent#12"): the one
/// tree_land names, which the agent may update, or with none its one item
/// in progress; empty for none.
fn item_of(factory: &Factory, agent: &str, given: Option<&str>) -> Result<String, String> {
    use crate::extensions::checklist;
    let Some(given) = given.map(str::trim).filter(|given| !given.is_empty()) else {
        let working = checklist::team::in_progress(factory, agent);
        return Ok(match working.as_slice() {
            [(key, _)] => key.clone(),
            _ => String::new(),
        });
    };
    let named =
        checklist::resolve_item(factory, agent, given).and_then(|key| checklist::team::may_update(factory, agent, &key).map(|_| key));
    named.map_err(|problem| format!("item: {}. Nothing was landed.", problem.trim_end_matches('.')))
}

/// tree_land: lands the agent's branch at once when nothing is ahead of it
/// and the project has no check, or puts it in line and says its place.
/// What lands is recorded on checklist item `item` (12, or Ana#12), or
/// with none on the agent's one item in progress.
pub(crate) async fn land(
    factory: &Arc<Factory>,
    agent: &str,
    onto: Option<&str>,
    allow_rewinds: bool,
    item: Option<&str>,
) -> Result<String, String> {
    let (repo, target) = line_of(factory, agent, onto).await?;
    let item = item_of(factory, agent, item)?;
    let repo_name = repo.to_string_lossy().into_owned();
    let queued = entry_of(&factory.store.db(), agent);
    if let Some(entry) = queued {
        if entry.repo == repo_name && entry.target == target {
            let place = place(factory, &entry);
            return Ok(format!(
                "You're in line already: {} for {target}. You'll hear when your branch lands or why it didn't.",
                ordinal(place)
            ));
        }
        return Err(format!(
            "You're in line for {} already. Leave it first (tree_land with cancel: true), then land on {target}.",
            entry.target
        ));
    }
    let (check, through) = {
        let hold = hold_of(factory, &repo_name, &target);
        let inner = factory.lock();
        let check = inner.config.agent(agent).and_then(|me| Check::of(&inner.config, me));
        (check, hold.is_none_or(|hold| lets_through(factory, &inner.config, &hold, agent)))
    };
    if check.is_none()
        && through
        && let Some(running) = Running::claim(key(factory, &repo_name, &target))
    {
        if entries(&factory.store.db(), Some((&repo_name, &target))).is_empty() {
            let job = Job { agent: agent.to_owned(), target: target.clone(), allow_rewinds, entry: None, item };
            let landed = land_job(factory, &job, None, &CancellationToken::new()).await;
            release(factory, running);
            return landed;
        }
        release(factory, running);
    }
    let queued = factory.store.db().execute(
        "INSERT INTO land_queue (agent, repo, target, allow_rewinds, queued, item) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![agent, repo_name, target, allow_rewinds, crate::transcript::now_ms(), item],
    );
    queued.map_err(|error| format!("Claktory couldn't put your branch in line: {error}"))?;
    let entry = entry_of(&factory.store.db(), agent).ok_or("Claktory couldn't put your branch in line.")?;
    kick(factory, &repo_name, &target);
    factory.broadcast_workspace(&factory.lock());
    let mut said = format!(
        "{} in line for {target}; you'll hear when your branch lands or why it didn't. Leave your checkout as it is until then: Claktory rebases it onto {target}",
        ordinal(place(factory, &entry))
    );
    match &check {
        Some(check) => said.push_str(&format!(" and runs the project's check ({}) in it first.", check.command)),
        None => said.push_str(" first."),
    }
    if !through && hold_of(factory, &repo_name, &target).is_some() {
        said.push_str(&format!(" Landing on {target} is on hold, so your branch waits until the hold is lifted; tree_queue says why."));
    }
    Ok(said)
}

/// Its place in line, from 1.
fn place(factory: &Factory, entry: &Entry) -> usize {
    entries(&factory.store.db(), Some((&entry.repo, &entry.target))).iter().position(|other| other.id == entry.id).map_or(1, |at| at + 1)
}

fn ordinal(place: usize) -> String {
    let suffix = match (place % 10, place % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{place}{suffix}")
}

/// tree_land with cancel: takes the agent's branch out of line, stopping
/// what runs for it.
pub(crate) fn cancel(factory: &Arc<Factory>, agent: &str) -> String {
    let entry = entry_of(&factory.store.db(), agent);
    let Some(entry) = entry else { return "You aren't in line to land.".to_owned() };
    if let Err(error) = factory.store.db().execute("DELETE FROM land_queue WHERE id = ?1", [entry.id]) {
        return format!("Claktory couldn't take your branch out of line: {error}");
    }
    let token = locked(&CANCELS).as_ref().and_then(|cancels| cancels.get(&(factory.home.root().to_path_buf(), entry.id)).cloned());
    if let Some(token) = &token {
        token.cancel();
    }
    factory.broadcast_workspace(&factory.lock());
    if token.is_some() && entry.step != Step::Landing.name() {
        format!(
            "You left the line for {}. Claktory had started on your branch: it may be rebased onto {} already, so look at your checkout before going on.",
            entry.target, entry.target
        )
    } else {
        format!("You left the line for {}.", entry.target)
    }
}

/// tree_queue: the lines of the agent's repository, and their holds.
pub(crate) async fn listing(factory: &Arc<Factory>, agent: &str) -> Result<String, String> {
    let (repo, _) = line_of(factory, agent, None).await?;
    let repo = repo.to_string_lossy().into_owned();
    let (line, held) = {
        let db = factory.store.db();
        let line: Vec<Entry> = entries(&db, None).into_iter().filter(|entry| entry.repo == repo).collect();
        let held: Vec<Hold> = holds(&db, None).into_iter().filter(|hold| hold.repo == repo).collect();
        (line, held)
    };
    let inner = factory.lock();
    let name = |id: &str| inner.config.agent(id).map_or_else(|| id.to_owned(), |agent| agent.name.clone());
    let time = |ms: i64| crate::transcript::local_time(ms, "%H:%M");
    let mut targets: Vec<&str> =
        line.iter().map(|entry| entry.target.as_str()).chain(held.iter().map(|hold| hold.target.as_str())).collect();
    targets.sort();
    targets.dedup();
    if targets.is_empty() {
        return Ok(format!("No one is in line to land in {repo}, and nothing is on hold."));
    }
    let mut out = Vec::new();
    for target in targets {
        out.push(format!("{target}, in {repo}:"));
        if let Some(hold) = held.iter().find(|hold| hold.target == target) {
            let by = if hold.by.is_empty() { inner.config.person().to_owned() } else { name(&hold.by) };
            let allow = if hold.allow.is_empty() { String::new() } else { format!("; it lets through {}", hold.allow.join(", ")) };
            out.push(format!("- On hold since {} by {by}{allow}{}", time(hold.since), why(hold, &by)));
        }
        for (at, entry) in line.iter().filter(|entry| entry.target == target).enumerate() {
            let doing = if entry.step.is_empty() { "waiting".to_owned() } else { format!("{} since {}", entry.step, time(entry.step_at)) };
            let you = if entry.agent == agent { " (you)" } else { "" };
            out.push(format!("{}. {}{you}: {doing}, in line since {}", at + 1, name(&entry.agent), time(entry.queued)));
        }
    }
    Ok(out.join("\n"))
}

/// Whether `agent` may hold and lift landings: an admin agent, or one that
/// leads others in its project. Else why not, saying who may.
pub(crate) fn may_hold(config: &Config, agent: &AgentConfig) -> Result<(), String> {
    if crate::proposals::is_admin(agent) || leads_in_project(config, agent) {
        return Ok(());
    }
    let names = |pick: &dyn Fn(&AgentConfig) -> bool| {
        let names: Vec<&str> = config.agents.iter().filter(|other| pick(other)).map(|other| other.name.as_str()).collect();
        if names.is_empty() { String::new() } else { format!(" ({})", names.join(", ")) }
    };
    let admins = names(&|other| crate::proposals::is_admin(other));
    let leads = names(&|other| other.project == agent.project && leads_in_project(config, other));
    Err(format!(
        "Only {}, an admin agent{admins} or an agent that leads others in this project{leads} can hold or lift landings. Ask one of them.",
        config.person()
    ))
}

fn leads_in_project(config: &Config, agent: &AgentConfig) -> bool {
    agent.project.is_some()
        && config.agents.iter().any(|other| {
            other.id != agent.id && other.project == agent.project && config.lead(other).is_some_and(|lead| lead.id == agent.id)
        })
}

/// A hold to set: why, and what it lets through.
#[derive(Clone)]
pub(crate) struct Holding {
    pub(crate) reason: String,
    pub(crate) allow: Vec<String>,
    /// The agent holding it; None for the person.
    pub(crate) by: Option<String>,
    pub(crate) project: String,
}

/// Holds the line of `repo` and `target`, or holds it again with what's
/// given, and tells the branches in it it holds back.
pub(crate) fn hold(factory: &Arc<Factory>, repo: &str, target: &str, holding: Holding) -> Result<String, String> {
    let reason: String = holding.reason.trim().chars().take(REASON_CHARS).collect();
    if reason.is_empty() {
        return Err("Say why landing stops: tree_hold needs a reason.".to_owned());
    }
    let allow: Vec<String> =
        holding.allow.iter().map(|name| name.trim().to_owned()).filter(|name| !name.is_empty()).take(ALLOW_MOST).collect();
    let set = factory.store.db().execute(
        "INSERT OR REPLACE INTO land_holds (repo, target, reason, by_agent, allow, since, project) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            repo,
            target,
            reason,
            holding.by.clone().unwrap_or_default(),
            serde_json::to_string(&allow).unwrap_or_else(|_| "[]".to_owned()),
            crate::transcript::now_ms(),
            holding.project
        ],
    );
    set.map_err(|error| format!("Claktory couldn't hold landing: {error}"))?;
    let hold = hold_of(factory, repo, target).ok_or("Claktory couldn't hold landing.")?;
    let line = entries(&factory.store.db(), Some((repo, target)));
    let held_back: Vec<String> = {
        let inner = factory.lock();
        line.iter().filter(|entry| !lets_through(factory, &inner.config, &hold, &entry.agent)).map(|entry| entry.agent.clone()).collect()
    };
    let by = holder(factory, &hold);
    for agent in &held_back {
        if Some(agent) == holding.by.as_ref() {
            continue;
        }
        factory.deliver_event(
            agent,
            format!(
                "{by} put landing on {target} on hold{}\nYour branch stays in line and lands once the hold is lifted; you'll hear then. To leave the line, call tree_land with cancel: true.",
                why(&hold, &by)
            ),
            crate::factory::host_event(format!("Landing on {target} is on hold")),
        );
    }
    kick(factory, repo, target);
    factory.broadcast_workspace(&factory.lock());
    let allowed = if allow.is_empty() { String::new() } else { format!(" except for {}", allow.join(", ")) };
    Ok(format!("Landing on {target} in {repo} is on hold{allowed}: {} Lift it with tree_hold and off: true.", sentence(&reason)))
}

/// Why `hold` stops a line, as others read it: the person's words as they
/// are, an agent's fenced as that agent's.
fn why(hold: &Hold, by: &str) -> String {
    if hold.by.is_empty() {
        format!(": {}", sentence(&hold.reason))
    } else {
        format!(". Why, in {by}'s words:\n{}", crate::errands::fenced("reason", &hold.reason))
    }
}

/// A hold's reason as a sentence: ended with a full stop unless it ends
/// with one of its own.
fn sentence(reason: &str) -> String {
    if reason.ends_with(['.', '!', '?', '…']) { reason.to_owned() } else { format!("{reason}.") }
}

fn holder(factory: &Factory, hold: &Hold) -> String {
    let inner = factory.lock();
    if hold.by.is_empty() {
        return inner.config.person_capitalized().to_owned();
    }
    inner.config.agent(&hold.by).map_or_else(|| hold.by.clone(), |agent| agent.name.clone())
}

/// Lifts the hold on the line of `repo` and `target`, and tells the
/// branches it held back.
pub(crate) fn lift(factory: &Arc<Factory>, repo: &str, target: &str, by: Option<&str>) -> Result<String, String> {
    let Some(hold) = hold_of(factory, repo, target) else { return Ok(format!("Landing on {target} isn't on hold.")) };
    factory
        .store
        .db()
        .execute("DELETE FROM land_holds WHERE repo = ?1 AND target = ?2", params![repo, target])
        .map_err(|error| format!("Claktory couldn't lift the hold: {error}"))?;
    let line = entries(&factory.store.db(), Some((repo, target)));
    let held_back: Vec<String> = {
        let inner = factory.lock();
        line.iter().filter(|entry| !lets_through(factory, &inner.config, &hold, &entry.agent)).map(|entry| entry.agent.clone()).collect()
    };
    let lifter = {
        let inner = factory.lock();
        match by {
            None => inner.config.person_capitalized().to_owned(),
            Some(id) => inner.config.agent(id).map_or_else(|| id.to_owned(), |agent| agent.name.clone()),
        }
    };
    for agent in &held_back {
        if Some(agent.as_str()) == by {
            continue;
        }
        factory.deliver_event(
            agent,
            format!("{lifter} lifted the hold on landing on {target}. Your branch lands in its turn; you'll hear how it went."),
            crate::factory::host_event(format!("Landing on {target} is open again")),
        );
    }
    kick(factory, repo, target);
    factory.broadcast_workspace(&factory.lock());
    Ok(format!("The hold on landing on {target} in {repo} is lifted."))
}

/// tree_hold: holds or lifts landing on `target` (the main checkout's
/// branch when None) in the agent's repository, or in those of `project`'s
/// folders, if it may.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn hold_tool(
    factory: &Arc<Factory>,
    agent: &str,
    project: Option<&str>,
    target: Option<&str>,
    off: bool,
    reason: String,
    allow: Vec<String>,
) -> Result<String, String> {
    let named = {
        let inner = factory.lock();
        let me = crate::extensions::caller(&inner.config, agent)?;
        match project {
            Some(named) => {
                let project = inner
                    .config
                    .projects
                    .iter()
                    .find(|project| project.id == named || project.name.eq_ignore_ascii_case(named))
                    .ok_or_else(|| format!("There's no project {named}."))?;
                let mine = me.project.as_deref() == Some(project.id.as_str());
                if !(crate::proposals::is_admin(me) || (mine && leads_in_project(&inner.config, me))) {
                    may_hold(&inner.config, me)?;
                    if !mine {
                        return Err(format!("Only {} or an admin agent can hold landing in another project.", inner.config.person()));
                    }
                }
                Some((project.id.clone(), project_repos(&inner.config, &project.id)))
            }
            None => {
                may_hold(&inner.config, me)?;
                None
            }
        }
    };
    let by = Some(agent.to_owned());
    if let Some((project, repos)) = named {
        return hold_repos(factory, &repos, target.unwrap_or_default(), off, Holding { reason, allow, by, project }).await;
    }
    let project = factory.lock().config.agent(agent).and_then(|me| me.project.clone()).unwrap_or_default();
    let (repo, target) = line_of(factory, agent, target).await?;
    let repo = repo.to_string_lossy().into_owned();
    if off {
        return lift(factory, &repo, &target, Some(agent));
    }
    hold(factory, &repo, &target, Holding { reason, allow, by, project })
}

/// The git repositories a project's folders are in.
fn project_repos(config: &Config, project: &str) -> Vec<PathBuf> {
    let Some(project) = config.project(project) else { return Vec::new() };
    let mut repos: Vec<PathBuf> = std::iter::once(&project.path)
        .chain(project.folders.iter().map(|folder| &folder.path))
        .filter_map(|path| path.ancestors().find(|dir| dir.join(".git").exists()).map(Path::to_path_buf))
        .collect();
    repos.sort();
    repos.dedup();
    repos
}

/// Holds or lifts (`off`) landing on `target` in each of `repos`: each
/// one's main checkout's branch when `target` is empty.
async fn hold_repos(factory: &Arc<Factory>, repos: &[PathBuf], target: &str, off: bool, holding: Holding) -> Result<String, String> {
    if repos.is_empty() {
        return Err("This project's folders aren't in a git repository, so there's no landing to hold.".to_owned());
    }
    let run = crate::programs::git(&factory.home).map_err(|why| format!("Claktory can't run git safely here: {why}"))?;
    let mut said = Vec::new();
    for repo in repos {
        let target = match target.trim() {
            "" => {
                let (found, run) = (repo.clone(), run.clone());
                match tokio::task::spawn_blocking(move || super::main_branch(&found, &run)).await.ok().flatten() {
                    Some(main) => main,
                    None => continue,
                }
            }
            named => named.to_owned(),
        };
        let repo = repo.to_string_lossy().into_owned();
        said.push(if off {
            lift(factory, &repo, &target, holding.by.as_deref())?
        } else {
            hold(factory, &repo, &target, holding.clone())?
        });
    }
    Ok(said.join("\n"))
}

/// SetLandHold: the person holds or lifts landing on `target` (each
/// repository's main checkout's branch when empty) in the repositories of
/// the project's folders.
pub(crate) async fn set_hold(factory: &Arc<Factory>, request: &v1::SetLandHold) -> Result<(), crate::factory::RequestError> {
    use crate::factory::RequestError;
    let repos = {
        let inner = factory.lock();
        if inner.config.project(&request.project_id).is_none() {
            return Err(RequestError::UnknownProject(request.project_id.clone()));
        }
        project_repos(&inner.config, &request.project_id)
    };
    let holding = Holding { reason: request.reason.clone(), allow: request.allow.clone(), by: None, project: request.project_id.clone() };
    hold_repos(factory, &repos, &request.target, request.off, holding).await.map(drop).map_err(RequestError::Command)
}

/// After a restart: what was under way starts again from the top, a rebase
/// left half done in a checkout here undone first, and every line lands on.
pub(crate) async fn resume(factory: Weak<Factory>) {
    let Some(factory) = factory.upgrade() else { return };
    let line = entries(&factory.store.db(), None);
    for entry in line.iter().filter(|entry| entry.step == Step::Rebasing.name()) {
        let checkout = {
            let inner = factory.lock();
            inner.config.agent(&entry.agent).and_then(|agent| crate::runner::checkout(&factory.home, &inner.config, agent))
        };
        if let Some(checkout) = checkout.filter(|_| factory.computers.there(&factory, &entry.agent).is_none()) {
            // As it was rebased: one that can't be contained now stays as
            // it is, and its next landing says why.
            let Ok(run) = crate::sandbox::git_for(&factory, &entry.agent) else { continue };
            let _ = tokio::task::spawn_blocking(move || super::abort_rebase(&checkout.tree, &run)).await;
        }
    }
    if let Err(error) = factory.store.db().execute("UPDATE land_queue SET step = '', step_at = 0 WHERE step != ''", []) {
        tracing::error!(%error, "could not start the landing queue again");
    }
    let mut lines: Vec<(String, String)> = line.into_iter().map(|entry| (entry.repo, entry.target)).collect();
    lines.sort();
    lines.dedup();
    for (repo, target) in lines {
        kick(&factory, &repo, &target);
    }
}

/// The lines and holds each project's view shows (Project.land_queues), by
/// project: those of its agents' branches, and those it holds.
pub(crate) fn views(factory: &Factory, config: &Config) -> HashMap<String, Vec<v1::LandQueue>> {
    let (line, held) = {
        let db = factory.store.db();
        (entries(&db, None), holds(&db, None))
    };
    if line.is_empty() && held.is_empty() {
        return HashMap::new();
    }
    let project_of = |agent: &str| config.agent(agent).and_then(|agent| agent.project.clone()).unwrap_or_default();
    let mut keys: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for entry in &line {
        keys.entry(project_of(&entry.agent)).or_default().push((entry.repo.clone(), entry.target.clone()));
    }
    for hold in &held {
        keys.entry(hold.project.clone()).or_default().push((hold.repo.clone(), hold.target.clone()));
    }
    keys.into_iter()
        .filter(|(project, _)| !project.is_empty())
        .map(|(project, mut lines)| {
            lines.sort();
            lines.dedup();
            let queues = lines
                .into_iter()
                .map(|(repo, target)| v1::LandQueue {
                    queued: line
                        .iter()
                        .filter(|entry| entry.repo == repo && entry.target == target)
                        .map(|entry| v1::LandQueued {
                            agent_id: entry.agent.clone(),
                            queued_ms: entry.queued,
                            running: !entry.step.is_empty(),
                            step: entry.step.clone(),
                            step_ms: entry.step_at,
                        })
                        .collect(),
                    hold: held.iter().find(|hold| hold.repo == repo && hold.target == target).map(|hold| v1::LandHold {
                        reason: hold.reason.clone(),
                        by_agent_id: hold.by.clone(),
                        allow: hold.allow.clone(),
                        since_ms: hold.since,
                    }),
                    repo,
                    target,
                })
                .collect();
            (project, queues)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_read_as_ordinals() {
        let read: Vec<String> = [1, 2, 3, 4, 11, 12, 13, 21, 22, 103, 111].into_iter().map(ordinal).collect();
        assert_eq!(read, ["1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "21st", "22nd", "103rd", "111th"]);
    }

    #[test]
    fn a_check_tells_its_last_lines_each_cut_short() {
        let mut tail = Tail::default();
        for line in 0..20_000 {
            tail.push(format!("line {line}\n").as_bytes());
        }
        tail.push(format!("{}\n", "x".repeat(5000)).as_bytes());
        let kept = tail.kept();
        assert!(kept.lines().next().is_some_and(|line| line.starts_with("line ")), "from a line's start");
        assert!(kept.ends_with(&format!("{}…", "x".repeat(LINE_KEPT))));
        let told = last_lines(&kept);
        assert!(told.starts_with("```\nline 19971\n") && told.ends_with(&format!("{}…\n```", "x".repeat(LINE_CHARS))), "{told}");
        assert_eq!(last_lines(&Tail::default().kept()), "(it printed nothing)");
    }

    /// A value across the 300th character of a line is hidden whole before
    /// the line is cut there, so no piece of it is told.
    #[test]
    fn a_value_across_a_cut_is_hidden_before_it() {
        const KEY: &str = "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY";
        let variable = factory_agent::SecretVariable {
            secret: "AWS".into(),
            variable: "AWS_SECRET_ACCESS_KEY".into(),
            value: zeroize::Zeroizing::new(KEY.into()),
            file: false,
            public: false,
            binary: false,
        };
        let redactor = factory_agent::Redactor::new(&[variable]);
        let mut tail = Tail::default();
        tail.push(format!("{}{KEY} and more\n", "a".repeat(LINE_CHARS - 10)).as_bytes());
        let prepared = Prepared::CheckFailed { code: Some(1), tail: tail.kept() };
        let check = Check { command: "make check".into(), minutes: 20 };
        let told = prepared.refusal("main", Some(&check), &|text| redactor.redact(text).into_owned()).expect("refused");
        assert!(!told.contains(&KEY[..10]), "{told}");
        assert!(told.contains(&"a".repeat(LINE_CHARS - 10)), "{told}");
    }
}
