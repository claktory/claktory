//! Tasks: the agent sees and stops background tasks (bash's
//! run_in_background), its own or, with `see_all`, every agent's. The owner
//! of a stopped task gets the usual event saying it finished, stopped by
//! whom. Factory also watches for tasks that run long: once one has run
//! `task_alert_hours`, every admin agent is told, once.

use std::io::{Read, Seek, SeekFrom};
use std::sync::{Arc, Weak};

use factory_agent::{Tool, ToolResult};
use factory_protocol::v1;
use serde::Deserialize;
use serde_json::json;

use super::{Extension, Manifest, OptionKind, OptionSpec, PromptSection, factory_tool, switch};
use crate::config::{AgentConfig, Config};
use crate::factory::{Factory, Inner, host_event};
use crate::store::TaskRow;
use crate::transcript::now_ms;

pub(crate) const ID: &str = "tasks";

/// Finished tasks are listed for this long.
const RECENT_MS: i64 = 24 * 60 * 60 * 1000;
/// At most this many finished tasks are listed.
const RECENT_SHOWN: usize = 20;
/// The panel shows this many of a task's last lines of output…
const TAIL_LINES: usize = 20;
/// …read from at most this much of the end of its log.
const TAIL_BYTES: u64 = 16 * 1024;

static MANIFEST: Manifest = Manifest {
    id: ID,
    name: "Tasks",
    icon: "terminal",
    description: "Lets it see and stop its background tasks.",
    default_enabled: true,
    options: &[OptionSpec {
        id: "see_all",
        label: "See all agents' tasks",
        description: "It can also see and stop other agents' tasks.",
        kind: OptionKind::Switch,
        default_on: false,
        includes_project: false,
    }],
};

const PROMPT: &str = "## Tasks

Background tasks (bash with run_in_background) run until they end or are stopped, even across restarts. tasks_list shows your running ones, one line each (`all`: recently finished ones too), and where a heavy job waits for a build slot; tasks_stop stops one, and you get the usual event when it ends. Stop servers and watchers once you no longer need them.
";

/// For an agent that leads others: it can move their waiting heavy jobs.
const LEADS: &str = "As a lead, you can move a heavy job of an agent you lead to the front of the queue for build slots with tasks_prioritize (`task`, `agent`), instead of asking others to wait.
";

const SEE_ALL: &str = "You can see and stop every agent's tasks: `agent` (an id, or \"*\" for everyone) in tasks_list, and `agent` in tasks_stop. The owner of a task you stop is told who stopped it.
";

/// Sees and stops every agent's tasks.
fn sees_all(agent: &AgentConfig) -> bool {
    switch(agent, ID, "see_all") || is_admin(agent)
}

fn is_admin(agent: &AgentConfig) -> bool {
    super::enabled(agent, super::agents::ID) && switch(agent, super::agents::ID, "admin")
}

pub(crate) struct Tasks;

impl Extension for Tasks {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }

    fn prompt(&self, _factory: &Factory, inner: &Inner, agent: &AgentConfig) -> Vec<PromptSection> {
        let mut text = PROMPT.to_owned();
        if sees_all(agent) {
            text.push_str(SEE_ALL);
        }
        if leads_any(&inner.config, agent) {
            text.push_str(LEADS);
        }
        vec![PromptSection::static_text(text)]
    }

    fn tools(&self, factory: &Arc<Factory>, agent: &str) -> Vec<Tool> {
        // Optional parameters are the ones left out of `required` (see `super::tool`).
        let list = json!({
            "type": "object",
            "properties": {"agent": {"type": "string"}, "all": {"type": "boolean"}},
            "additionalProperties": false,
        });
        let stop = json!({
            "type": "object",
            "required": ["task"],
            "properties": {"task": {"type": "string"}, "agent": {"type": "string"}},
            "additionalProperties": false,
        });
        let prioritize = json!({
            "type": "object",
            "required": ["task", "agent"],
            "properties": {"task": {"type": "string"}, "agent": {"type": "string"}},
            "additionalProperties": false,
        });
        vec![
            factory_tool(factory, agent, "tasks_list", "List tasks", LIST, list, run_list),
            factory_tool(factory, agent, "tasks_stop", "Stop task", STOP, stop, run_stop),
            factory_tool(factory, agent, "tasks_prioritize", "Move task to the front", PRIORITIZE, prioritize, run_prioritize),
        ]
    }

    fn view(&self, factory: &Factory, inner: &Inner, agent: &str) -> Option<v1::ExtensionView> {
        let me = inner.config.agent(agent)?;
        let whose = (!sees_all(me)).then_some(agent);
        let tasks = match listed(factory, whose, true, now_ms()) {
            Ok(tasks) => tasks,
            Err(error) => {
                tracing::error!(%error, "could not read tasks for the panel");
                Vec::new()
            }
        };
        let tasks = tasks
            .into_iter()
            .map(|task| (waiting(factory, &task), task))
            .map(|(waiting, task)| v1::BackgroundTask {
                // The log on disk holds whatever the command printed. One
                // on another computer is that computer's: never read here.
                log_tail: match crate::computers::calls::runs_there(factory, &task.agent, &task.task) {
                    Some(_) => String::new(),
                    None => log_tail(&factory.redaction.current(), &task.log),
                },
                id: task.task,
                agent_id: task.agent,
                command: task.command,
                started: task.started,
                ended: task.ended.unwrap_or_default(),
                running: task.ended.is_none(),
                status: waiting.map(waiting_text).or(task.status).unwrap_or_default(),
                log_path: task.log,
                waiting_place: waiting.map_or(0, |place| u32::try_from(place).unwrap_or(u32::MAX)),
            })
            .collect();
        Some(v1::ExtensionView {
            extension_id: ID.to_owned(),
            agent_id: agent.to_owned(),
            title: MANIFEST.name.to_owned(),
            body: Some(v1::extension_view::Body::Tasks(v1::Tasks { tasks })),
        })
    }
}

/// The last lines of a task's log, the vault's values hidden before it's
/// cut; empty when it can't be read.
fn log_tail(redactor: &factory_agent::Redactor, path: &str) -> String {
    let read = || -> std::io::Result<(Vec<u8>, bool)> {
        let path = std::path::Path::new(path);
        let mut file = factory_agent::tools::task_logs::own_folder_of(path).open(path, factory_agent::own_files::How::Read)?;
        let length = file.seek(SeekFrom::End(0))?;
        let from = length.saturating_sub(TAIL_BYTES);
        file.seek(SeekFrom::Start(from))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok((bytes, from > 0))
    };
    let Ok((bytes, cut)) = read() else { return String::new() };
    let text = String::from_utf8_lossy(&bytes);
    // Read from inside the log, it may start inside a value: what can't be
    // recognized of one there goes too.
    let mut text =
        if cut { redactor.quote_end_of_cut(&text, factory_agent::Length::Bytes(usize::MAX)).text } else { redactor.redact(&text).into_owned() };
    // A cut first line is dropped, unless it's all there is.
    if cut
        && let Some(newline) = text.find('\n')
        && newline + 1 < text.len()
    {
        text.drain(..=newline);
    }
    let text = text.trim_end_matches('\n');
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n")
}

/// Whether an app shows the Tasks panel now.
fn shown(factory: &Factory) -> bool {
    factory.clients() > 0 && crate::panels::shows(&factory.lock(), ID)
}

/// Shows the Tasks panels shown as they are now: tasks started or ended,
/// and running ones' output grew. Sent only when it changed.
pub(crate) fn refresh_view(factory: &Factory) {
    let mut inner = factory.lock();
    if !crate::panels::shows(&inner, ID) {
        return;
    }
    crate::panels::refresh(factory, &mut inner, &|_, key| key == ID);
}

const LIST: &str = "Background tasks, one line each: your running ones; all: recently finished ones too. agent: another agent's id, or \"*\" for everyone's, if you can see all tasks.";
const STOP: &str = "Stop a background task (its whole process group), e.g. task: \"task-3\". agent: whose, if not yours and you can see all tasks. You get the usual event when it ends.";
const PRIORITIZE: &str = "Move a heavy job waiting for a build slot to the front of the queue, so it starts next: task, e.g. \"task-3\", and agent, whose (an agent you lead). Only a lead or the person can.";

#[derive(Deserialize)]
struct ListArgs {
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    all: Option<bool>,
}

fn run_list(factory: &Factory, asker: &str, args: serde_json::Value) -> Result<ToolResult, String> {
    let args: ListArgs = serde_json::from_value(args).map_err(|error| error.to_string())?;
    let whose = whose(factory, asker, args.agent.as_deref())?;
    let all = args.all.unwrap_or(false);
    let now = now_ms();
    let tasks = listed(factory, whose.as_deref(), all, now)?;
    // Each command as its writer reads it (`Factory::redaction_for`).
    let redactor = |task: &TaskRow| factory.redaction_for(&task.agent).current();
    let shown: Vec<_> = tasks
        .iter()
        .map(|task| {
            let command = short(&redactor(task), &task.command);
            let mut shown = json!({"task": task.task, "agent": task.agent, "command": command, "running": task.ended.is_none()});
            if let Some(status) = &task.status {
                shown["status"] = json!(status);
            }
            if let Some(place) = waiting(factory, task) {
                shown["waiting_place"] = json!(place);
            }
            shown
        })
        .collect();
    let details = json!({"agent": whose.as_deref().unwrap_or("*"), "tasks": shown});
    if tasks.is_empty() {
        let what = if all { "No background tasks ran lately" } else { "No background tasks are running" };
        let said = match whose.as_deref() {
            Some(agent) if agent != asker => format!("{what} for {agent}."),
            _ => format!("{what}."),
        };
        return Ok(ToolResult::text(said, details));
    }
    Ok(ToolResult::text(tasks.iter().map(|task| line(&redactor(task), task, waiting(factory, task), now)).collect::<Vec<_>>().join("\n"), details))
}

/// Where a task of this computer's waits for a build slot (1 for the
/// next), while it does.
fn waiting(factory: &Factory, task: &TaskRow) -> Option<usize> {
    (task.ended.is_none() && task.pid == 0).then(|| factory.heavy.place(&task.agent, &task.task)).flatten()
}

/// "waiting for a build slot (2nd in line)".
fn waiting_text(place: usize) -> String {
    let suffix = match (place % 10, place % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("waiting for a build slot ({place}{suffix} in line)")
}

/// Whether `agent` leads any other agent.
fn leads_any(config: &Config, agent: &AgentConfig) -> bool {
    config.agents.iter().any(|other| config.leads(agent, other))
}

/// Whose tasks `asker` asks about: Some(agent), or None for everyone's.
fn whose(factory: &Factory, asker: &str, agent: Option<&str>) -> Result<Option<String>, String> {
    let inner = factory.lock();
    let me = super::caller(&inner.config, asker)?;
    let agent = agent.map(str::trim).filter(|agent| !agent.is_empty() && *agent != asker);
    match agent {
        None => Ok(Some(asker.to_owned())),
        Some(_) if !sees_all(me) => Err("You can see only your own tasks.".to_owned()),
        Some("*") => Ok(None),
        Some(agent) => find_agent(&inner.config, agent).map(|found| Some(found.id.clone())),
    }
}

fn find_agent<'a>(config: &'a Config, wanted: &str) -> Result<&'a AgentConfig, String> {
    config
        .agent(wanted)
        .or_else(|| config.agents.iter().find(|agent| agent.name.eq_ignore_ascii_case(wanted)))
        .ok_or_else(|| format!("No agent has the id \"{wanted}\"."))
}

/// Running tasks, newest first, then (with `all`) recently finished ones.
fn listed(factory: &Factory, agent: Option<&str>, all: bool, now: i64) -> Result<Vec<TaskRow>, String> {
    let rows = factory.store.tasks(agent, now - RECENT_MS).map_err(|error| format!("Couldn't read tasks: {error}"))?;
    let (running, finished): (Vec<TaskRow>, Vec<TaskRow>) = rows.into_iter().partition(|task| task.ended.is_none());
    let mut tasks = running;
    if all {
        tasks.extend(finished.into_iter().take(RECENT_SHOWN));
    }
    Ok(tasks)
}

/// "task-3 builder: npm run dev — running 26h", "— exit 0 after 4m", or
/// "— waiting for a build slot (2nd in line) for 3m".
fn line(redactor: &factory_agent::Redactor, task: &TaskRow, waiting: Option<usize>, now: i64) -> String {
    let state = match (&task.status, task.ended, waiting) {
        (Some(status), Some(ended), _) => format!("{status} after {}", span(ended - task.started)),
        (_, None, Some(place)) => format!("{} for {}", waiting_text(place), span(now - task.started)),
        _ => format!("running {}", span(now - task.started)),
    };
    format!("{} {}: {} — {state}", task.task, task.agent, short(redactor, &task.command))
}

/// The command's first line, cut to 80 characters after the vault's
/// values are hidden.
fn short(redactor: &factory_agent::Redactor, command: &str) -> String {
    let first = command.lines().next().unwrap_or_default().trim();
    let quoted = redactor.quote(first, factory_agent::Length::Chars(80));
    if quoted.cut || first.len() < command.trim().len() { format!("{}…", quoted.text) } else { quoted.text }
}

/// "<1m", "4m", "26h", "3d".
fn span(ms: i64) -> String {
    let minutes = ms.max(0) / 60_000;
    match minutes {
        0 => "<1m".to_owned(),
        1..60 => format!("{minutes}m"),
        60..2880 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    }
}

#[derive(Deserialize)]
struct StopArgs {
    task: String,
    #[serde(default)]
    agent: Option<String>,
}

fn run_stop(factory: &Factory, asker: &str, args: serde_json::Value) -> Result<ToolResult, String> {
    let args: StopArgs = serde_json::from_value(args).map_err(|error| error.to_string())?;
    let owner = match whose(factory, asker, args.agent.as_deref())? {
        Some(owner) => owner,
        None => return Err("Say whose task: agent is an agent's id.".to_owned()),
    };
    let by = factory.agent_name(asker);
    let task = args.task.trim();
    stop(factory, &owner, task, &by)?;
    let said = if owner == asker {
        format!("Stopping {task}; you'll get an event when it ends.")
    } else {
        format!("Stopping {owner}'s {task}; {owner} gets an event when it ends.")
    };
    Ok(ToolResult::text(said, json!({"task": task, "agent": owner})))
}

/// Stops the agent's running task, noting who did; Err says why it can't.
pub(crate) fn stop(factory: &Factory, agent: &str, task: &str, by: &str) -> Result<(), String> {
    let running = factory.store.tasks(Some(agent), i64::MAX).map_err(|error| format!("Couldn't read tasks: {error}"))?;
    let Some(found) = running.into_iter().find(|row| row.task == task) else {
        return Err(format!("{agent} has no running task \"{task}\"."));
    };
    // One on another computer is stopped there, by its worker.
    if let Some(computer) = crate::computers::calls::runs_there(factory, agent, task) {
        crate::computers::calls::stop_task(factory, &computer, agent, task)?;
        factory.lock().stopping.insert((agent.to_owned(), task.to_owned()), by.to_owned());
        return Ok(());
    }
    // A heavy job still waiting for its slot leaves the queue and never
    // runs; one about to start can be stopped once it has.
    if found.pid == 0 {
        factory.lock().stopping.insert((agent.to_owned(), task.to_owned()), by.to_owned());
        if !factory.heavy.cancel(agent, task) {
            factory.lock().stopping.remove(&(agent.to_owned(), task.to_owned()));
            return Err(format!("{agent}'s {task} is starting now; stop it again in a moment."));
        }
        return Ok(());
    }
    factory.lock().stopping.insert((agent.to_owned(), task.to_owned()), by.to_owned());
    factory_agent::tools::bash::stop_group(found.pid);
    Ok(())
}

#[derive(Deserialize)]
struct PrioritizeArgs {
    task: String,
    agent: String,
}

fn run_prioritize(factory: &Factory, asker: &str, args: serde_json::Value) -> Result<ToolResult, String> {
    let args: PrioritizeArgs = serde_json::from_value(args).map_err(|error| error.to_string())?;
    let task = args.task.trim();
    let owner = {
        let inner = factory.lock();
        let me = super::caller(&inner.config, asker)?;
        let owner = find_agent(&inner.config, args.agent.trim())?;
        if !inner.config.leads(me, owner) {
            return Err(format!(
                "Only {}'s lead or {} can move its heavy jobs to the front of the queue.",
                owner.name,
                inner.config.person()
            ));
        }
        (owner.id.clone(), owner.name.clone())
    };
    if !factory.heavy.prioritize(&owner.0, task) {
        return Err(format!("{}'s {task} isn't waiting for a build slot.", owner.1));
    }
    refresh_view(factory);
    let said = format!("Moved {}'s {task} to the front of the queue for build slots: it starts next.", owner.1);
    Ok(ToolResult::text(said, json!({"task": task, "agent": owner.0})))
}

/// Tells admin agents of tasks that have run long, once each, for as long
/// as Factory runs. An open Tasks panel follows its tasks' output every
/// second while an app shows it; otherwise it sleeps until the next check,
/// woken when that changes.
/// Logs of tasks that finished over a week ago go: at start, then
/// every day, off the async threads.
async fn prune_logs(factory: Weak<Factory>) {
    use factory_agent::tools::task_logs::{self, Ended};
    loop {
        let Some(strong) = factory.upgrade() else { return };
        let pruned = tokio::task::spawn_blocking(move || {
            let agents = strong.home.root().join("agents");
            // When each task ended, by agent and task: the newest row of
            // each, never a running one's log.
            let rows = match strong.store.tasks(None, 0) {
                Ok(rows) => rows,
                Err(error) => {
                    tracing::warn!(%error, "could not read tasks to remove old logs");
                    return 0;
                }
            };
            let mut ends = std::collections::HashMap::new();
            for row in rows {
                ends.entry((row.agent, row.task)).or_insert(row.ended);
            }
            let folders = std::fs::read_dir(&agents).into_iter().flatten().flatten();
            folders
                .map(|folder| {
                    let agent = folder.file_name().to_string_lossy().into_owned();
                    let ended = |task: &str| match ends.get(&(agent.clone(), task.to_owned())) {
                        Some(None) => Ended::Running,
                        Some(Some(ms)) => Ended::At(std::time::UNIX_EPOCH + std::time::Duration::from_millis(u64::try_from(*ms).unwrap_or(0))),
                        None => Ended::Unknown,
                    };
                    task_logs::prune(&folder.path().join("tasks"), std::time::SystemTime::now(), ended)
                })
                .sum::<usize>()
        });
        let removed = pruned.await.unwrap_or(0);
        if removed > 0 {
            tracing::info!(removed, "removed the logs of tasks that finished over a week ago");
        }
        tokio::time::sleep(std::time::Duration::from_secs(24 * 3600)).await;
    }
}

pub(crate) async fn monitor(factory: Weak<Factory>) {
    tokio::spawn(prune_logs(factory.clone()));
    let Some(mut woken) = factory.upgrade().map(|factory| factory.loops_woken()) else { return };
    let mut checked = tokio::time::Instant::now();
    loop {
        let Some((every, watched)) = factory.upgrade().map(|factory| (factory.task_check_every(), shown(&factory))) else { return };
        let due = every.saturating_sub(checked.elapsed());
        let nap = if watched { due.min(std::time::Duration::from_secs(1)) } else { due };
        tokio::select! {
            () = tokio::time::sleep(nap) => {}
            changed = woken.changed() => if changed.is_err() { return },
        }
        let Some(strong) = factory.upgrade() else { return };
        if shown(&strong) {
            refresh_view(&strong);
        }
        drop(strong);
        if checked.elapsed() < every {
            continue;
        }
        checked = tokio::time::Instant::now();
        let Some(factory) = factory.upgrade() else { return };
        if let Err(error) = alert(&factory) {
            tracing::error!(%error, "could not check for long-running tasks");
        }
    }
}

fn alert(factory: &Arc<Factory>) -> rusqlite::Result<()> {
    let hours = factory.lock().config.task_alert_hours;
    let hours_ms = i64::try_from(hours).unwrap_or(i64::MAX / 3_600_000).saturating_mul(3_600_000);
    let now = now_ms();
    for task in factory.store.long_tasks(now.saturating_sub(hours_ms))? {
        let (owner, admins) = {
            let inner = factory.lock();
            let owner = inner.config.agent(&task.agent).map_or_else(|| task.agent.clone(), |agent| agent.name.clone());
            let admins: Vec<String> = inner.config.agents.iter().filter(|agent| is_admin(agent)).map(|agent| agent.id.clone()).collect();
            (owner, admins)
        };
        let text = format!(
            "{owner}'s {} `{}` has been running {} (log: {}).",
            task.task,
            short(&factory.redaction_for(&task.agent).current(), &task.command),
            span(now - task.started),
            task.log
        );
        for admin in admins {
            let event = host_event(String::new());
            factory.deliver_event(&admin, text.clone(), event);
        }
        factory.store.task_alerted(&task.agent, &task.task)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALUE: &str = "Rz5Kq8WmT2xLp7VbN4cHs9Dj";

    fn hiding() -> factory_agent::Redactor {
        factory_agent::Redactor::new(&[factory_agent::SecretVariable {
            secret: "Deploy".into(),
            variable: "DEPLOY_KEY".into(),
            value: zeroize::Zeroizing::new(VALUE.into()),
            file: false,
            public: false,
            binary: false,
        }])
    }

    /// The panel's tail of a log never shows a piece of a value, wherever
    /// the bytes it reads start: it's always part of the whole log hidden.
    #[test]
    fn a_log_tail_never_shows_a_piece_of_a_value_where_its_read_starts() {
        let redactor = hiding();
        let path = std::env::temp_dir().join(format!("tail-{}-{}.log", std::process::id(), now_ms()));
        let tail_bytes = usize::try_from(TAIL_BYTES).expect("small");
        for shift in 0..=VALUE.len() {
            // The panel starts reading `shift` bytes into the value.
            let head = format!("{}\nthe key {VALUE}", "x".repeat(100));
            let rest = tail_bytes + shift - VALUE.len();
            let tail = format!(" end\n{}\nlast\n", "z".repeat(rest - " end\n\nlast\n".len()));
            let whole = format!("{head}{tail}");
            assert_eq!(whole.len() - tail_bytes, head.len() - VALUE.len() + shift);
            std::fs::write(&path, &whole).expect("log");
            let shown = log_tail(&redactor, path.to_str().expect("utf-8"));
            let hidden = redactor.redact(&whole);
            assert!(hidden.contains(&shown), "{shift}: {shown:?}");
            for piece in VALUE.as_bytes().windows(4) {
                assert!(!shown.contains(std::str::from_utf8(piece).expect("ascii")), "{shift}: {shown:?}");
            }
            assert!(shown.ends_with("last"), "{shift}: {shown:?}");
        }
        // A short log is hidden whole, every line of it.
        std::fs::write(&path, format!("one\nthe key {VALUE}\nthree\n")).expect("log");
        assert_eq!(log_tail(&redactor, path.to_str().expect("utf-8")), "one\nthe key [secret Deploy/DEPLOY_KEY]\nthree");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_task_is_one_terse_line() {
        let task = TaskRow {
            agent: "builder".into(),
            task: "task-3".into(),
            command: "npm run dev\nmore".into(),
            pid: 1,
            log: "/l".into(),
            started: 0,
            ended: None,
            status: None,
        };
        let redactor = factory_agent::Redactor::default();
        assert_eq!(line(&redactor, &task, None, 26 * 3_600_000), "task-3 builder: npm run dev… — running 26h");
        assert_eq!(line(&redactor, &task, Some(2), 3 * 60_000), "task-3 builder: npm run dev… — waiting for a build slot (2nd in line) for 3m");
        let done = TaskRow { ended: Some(4 * 60_000), status: Some("exit 0".into()), command: "cargo test".into(), ..task };
        assert_eq!(line(&redactor, &done, None, 0), "task-3 builder: cargo test — exit 0 after 4m");
    }

    #[test]
    fn a_tasks_command_shows_no_piece_of_a_value_across_the_cut() {
        crate::straddle::no_piece_across(80, short);
    }
}
