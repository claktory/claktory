//! Home's side of a placed agent's coding tools: each call goes to its
//! computer's worker (`factory_agent::tools::Elsewhere`), with the secrets
//! its command named, resolved here for that call alone. What comes back is
//! the worker's word: home hides values in it as in any tool's output (the
//! agent's loop does), takes a background task only from the call that
//! started it, and a task's end only for a task home has running there.
//!
//! A call while the agent's computer is offline waits for it to come back
//! (`held`), up to 10 minutes, and so does one whose link dropped before
//! the worker took it; a call the worker took ends saying its result is
//! unknown when the link drops, and is never run again.

use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Weak};
use std::time::Duration;

use factory_agent::Error;
use factory_agent::tools::{Call, Elsewhere, ToolKind};
use factory_agent::types::ToolResult;
use iroh::endpoint::Connection;
use rusqlite::params;
use serde_json::Value;

use super::{Offline, There, wire};
use crate::config::{AgentConfig, Config};
use crate::extensions::monitors::run::{CheckRun, Snapshot};
use crate::factory::Factory;
use crate::runner::Places;

const OPENED_READ_REQUIRED: &str = "That worker can’t return text for safe file reading. Update Claktory on that computer, then try again.";
const OPENED_READ_INVALID: &str = "The worker didn’t return an opened file within the read limit.";

/// A call that can't run there: its computer was removed, or added again
/// with another key.
const REMOVED: &str = "The computer this agent worked on was removed, so this call didn't run.";

fn stopping() -> Error {
    Error::Other("Claktory is stopping.".to_owned())
}

/// A call stopped before it was sent: while it waited for `computer`, if
/// it was waiting, it says so, since it never ran there.
fn stopped_waiting(computer: Option<&str>) -> Error {
    match computer {
        Some(computer) => Error::Other(format!("Stopped while waiting for {computer} to connect again, so this didn't run there.")),
        None => Error::Aborted,
    }
}

/// How a call sent there ended.
enum Sent {
    Answered(Result<ToolResult, Error>),
    /// The link dropped before the worker took it: it never ran.
    NotTaken,
}

/// A call's id, the same each time it's sent.
fn call_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the system's random source");
    crate::encoding::hex(&bytes)
}

/// What a call under way when its computer's link dropped ends with.
const WENT_OFFLINE: &str =
    "The computer this agent works on went offline during this call, so its result is unknown. Check before relying on it.";

/// Where a placed agent works there: its own checkout there when it has
/// one (`checkouts`), else its project's folder there (made empty when it's
/// first used); and its own folder there for its tasks' logs.
pub(crate) fn places(factory: &Factory, there: &There, config: &Config, agent: &AgentConfig) -> Places {
    let checkout = super::checkouts::plan(factory, config, agent).filter(|plan| super::checkouts::made(factory, plan));
    let folder = match checkout {
        Some(checkout) => checkout.folder(),
        None => plain_folder(there, config, agent),
    };
    Places { folder, extra_dirs: vec![agent_dir(there, &agent.id)], read_only: Vec::new() }
}

/// The agent's folder there without a checkout of its own.
pub(crate) fn plain_folder(there: &There, config: &Config, agent: &AgentConfig) -> PathBuf {
    match (agent.project.as_deref(), config.agent_folder(agent)) {
        (Some(project), Some(folder)) => there.root.join("folders").join(project).join(&folder.id),
        (Some(project), None) => there.root.join("projects").join(project),
        (None, _) => there.root.join("workspace"),
    }
}

/// The agent's own folder there.
fn agent_dir(there: &There, agent: &str) -> PathBuf {
    there.root.join("agents").join(agent)
}

/// The system prompt's words on where a placed agent works.
pub(crate) fn prompt_section(there: &There, folder: &std::path::Path) -> String {
    let os = if there.os.is_empty() { String::new() } else { format!(" ({})", there.os) };
    format!(
        "# Where you work\n\nYou work on the computer {name}{os}, not on the computer Claktory runs on. Your file tools and bash run there, in {folder}, and what you make with them stays there. Your conversation, messages, cards and every other tool are Claktory's, on its own computer, and so is Claktory's browser. While {name} is offline, you wait for it: a call there waits up to 10 minutes for it to come back, then fails saying so, and a call under way when it goes offline ends saying its result is unknown.",
        name = there.name,
        folder = folder.display(),
    )
}

/// Why a placed agent's command didn't run on the computer `name`: home
/// contains agents' commands, and it can't, for `why` (its words).
pub(crate) fn no_containment(name: &str, why: &str) -> String {
    let why = super::reported(why);
    format!(
        "{name} can't contain agents' commands, so this didn't run there. {why} The person can see what it needs in Settings → Computers."
    )
}

/// A placed agent's coding tools, run by its computer's worker.
pub(crate) struct Remote {
    pub(crate) factory: Weak<Factory>,
    pub(crate) agent: String,
    pub(crate) computer: String,
}

impl Elsewhere for Remote {
    fn run<'a>(&'a self, call: Call<'a>) -> Pin<Box<dyn Future<Output = Result<ToolResult, Error>> + Send + 'a>> {
        Box::pin(self.call(call))
    }
}

impl Remote {
    /// Runs the call there. While its computer is offline, or its link
    /// drops before the worker took the call, it waits for the computer, up
    /// to `held::HOLD`, then fails saying so; it's sent again only to that
    /// computer, with the key it had and its secrets as they are then, and
    /// the worker runs it once.
    async fn call(&self, call: Call<'_>) -> Result<ToolResult, Error> {
        let factory = self.factory.upgrade().ok_or_else(stopping)?;
        let Some(key) = factory.computers.key_of(&factory, &self.computer) else { return Err(Error::Other(REMOVED.to_owned())) };
        let opened_read = call.tool.kind == ToolKind::ReadFile;
        let hold = factory.computers.hold();
        let heavy_slots = factory.computers.heavy_slots(&factory, &self.computer);
        drop(factory);
        let id = call_id();
        let mut until_ms: Option<i64> = None;
        let mut waiting: Option<super::held::Waiting> = None;
        let mut name = String::new();
        loop {
            if call.cancel.is_cancelled() {
                return Err(stopped_waiting(waiting.as_ref().map(|_| name.as_str())));
            }
            let away = match self.link(&key)? {
                Ok(connection) => {
                    drop(waiting.take());
                    if opened_read {
                        let factory = self.factory.upgrade().ok_or_else(stopping)?;
                        if factory.computers.files_there(&factory, &self.computer) < super::ops::TOOL_READ_OPENED {
                            return Err(Error::Other(OPENED_READ_REQUIRED.to_owned()));
                        }
                    }
                    // Resolved as it goes, each time: a secret taken back or
                    // locked away while the call waited isn't sent.
                    let secrets = if call.tool.kind == ToolKind::Bash { self.secrets(&call).await? } else { Vec::new() };
                    let named: Vec<String> = secrets.iter().map(|secret| secret.secret.clone()).collect();
                    let request = wire::Request::Tool(Box::new(wire::ToolCall {
                        id: id.clone(),
                        agent: self.agent.clone(),
                        tool: call.tool.clone(),
                        args: call.args.clone(),
                        opened_read,
                        secrets,
                        heavy_slots,
                    }));
                    match self.send(&connection, &request, &call, &named).await {
                        Sent::Answered(answer) => return answer,
                        Sent::NotTaken => self.offline_words(),
                    }
                }
                Err(away) => away,
            };
            let now = crate::transcript::now_ms();
            let until = *until_ms.get_or_insert_with(|| now.saturating_add(i64::try_from(hold.as_millis()).unwrap_or(i64::MAX)));
            if now >= until {
                return Err(Error::Other(away));
            }
            if waiting.is_none() {
                let factory = self.factory.upgrade().ok_or_else(stopping)?;
                name = factory.computers.computer(&factory, &self.computer).map(|there| there.name).unwrap_or_default();
                let computer = &name;
                let at = u64::try_from(until).unwrap_or_default();
                let when = factory_agent::accounts::local_time(at).unwrap_or_else(|| factory_agent::accounts::when(at));
                let notice = format!("{computer} is offline, so this call waits for it to come back, until {when}.");
                tracing::info!(agent = %self.agent, computer = %self.computer, "a call waits for its computer to come back");
                waiting = super::held::Waiting::start(&factory, &self.agent, until, notice);
            }
            tokio::select! {
                () = super::held::a_moment(&self.factory, until) => {}
                () = call.cancel.cancelled() => return Err(stopped_waiting(Some(&name))),
            }
        }
    }

    /// Sends the call on `connection` and follows it to its end; NotTaken
    /// when the link dropped before the worker took it, so it never ran.
    async fn send(&self, connection: &wire::Link, request: &wire::Request, call: &Call<'_>, named: &[String]) -> Sent {
        let Some(factory) = self.factory.upgrade() else { return Sent::Answered(Err(stopping())) };
        let opened_read = call.tool.kind == ToolKind::ReadFile;
        let gone = Arc::new(tokio::sync::Notify::new());
        let _watching = Watchdog::new(connection, &gone);
        let (mut send, mut receive) = tokio::select! {
            sent = connection.open(request) => match sent {
                Ok(streams) => streams,
                Err(_) => return Sent::NotTaken,
            },
            () = gone.notified() => return Sent::NotTaken,
        };
        let (mut cancelled, mut detached, mut taken, mut saved) = (false, false, false, false);
        let dropped = |taken: bool| if taken { Sent::Answered(Err(Error::Other(WENT_OFFLINE.to_owned()))) } else { Sent::NotTaken };
        loop {
            tokio::select! {
                () = call.cancel.cancelled(), if !cancelled => {
                    cancelled = true;
                    let _ = wire::write(&mut send, &wire::Control::Cancel).await;
                }
                () = call.detach.cancelled(), if !detached => {
                    detached = true;
                    let _ = wire::write(&mut send, &wire::Control::Detach).await;
                }
                () = gone.notified() => return dropped(taken),
                frame = wire::next::<wire::Reply>(&mut receive, wire::MOST) => {
                    if matches!(frame, Ok(Some(_))) {
                        taken = true;
                    }
                    match frame {
                        Ok(Some(wire::Reply::Taken)) => {}
                        Ok(Some(wire::Reply::Again)) => return Sent::Answered(Err(Error::Other(WENT_OFFLINE.to_owned()))),
                        Ok(Some(wire::Reply::OpenedText { path, bytes })) if opened_read => {
                            return Sent::Answered(self.opened_read(&factory, connection, call, &path, bytes));
                        }
                        Ok(Some(wire::Reply::Done { result: None, error })) if opened_read => {
                            let why = from_worker(&factory, &self.agent, &error.unwrap_or_default(), 500);
                            return Sent::Answered(Err(Error::Other(why)));
                        }
                        Ok(Some(_)) if opened_read => return Sent::Answered(Err(Error::Other(OPENED_READ_REQUIRED.to_owned()))),
                        Ok(Some(wire::Reply::OpenedText { .. })) => return Sent::Answered(Err(Error::Other(OPENED_READ_INVALID.to_owned()))),
                        Ok(Some(wire::Reply::Update(partial))) => (call.update)(partial),
                        Ok(Some(wire::Reply::Used { secrets, command, task, started })) => {
                            let Some(given) = call.secrets else { continue };
                            let task = task.filter(|task| task_id(task));
                            if secrets.iter().all(|secret| named.contains(secret)) {
                                let command = from_worker(&factory, &self.agent, &command, COMMAND_MOST);
                                (given.used)(factory_agent::secrets::SecretUse { agent: self.agent.clone(), secrets, command, task, started });
                            }
                        }
                        Ok(Some(wire::Reply::TaskStarted(task))) => {
                            task_started(&factory, &self.computer, &self.agent, task);
                        }
                        Ok(Some(wire::Reply::Save(output))) => {
                            let done = if std::mem::replace(&mut saved, true) {
                                Err("This command's output was saved already.".to_owned())
                            } else {
                                self.save(&factory, call, named, &output).await
                            };
                            drop(output);
                            let (record, error) = match done {
                                Ok(record) => (Some(record), None),
                                Err(why) => (None, Some(why)),
                            };
                            let _ = wire::write(&mut send, &wire::Control::Saved { record, error }).await;
                        }
                        Ok(Some(wire::Reply::Done { result: Some(result), .. })) => return Sent::Answered(Ok(result)),
                        Ok(Some(wire::Reply::Done { result: None, error })) => {
                            return Sent::Answered(Err(Error::Other(error.unwrap_or_default())));
                        }
                        Ok(None) | Err(_) if cancelled => return Sent::Answered(Err(Error::Aborted)),
                        Ok(None) | Err(_) => return dropped(taken),
                    }
                }
            }
        }
    }

    fn opened_read(
        &self,
        factory: &Factory,
        connection: &wire::Link,
        call: &Call<'_>,
        path: &std::path::Path,
        bytes: wire::Output,
    ) -> Result<ToolResult, Error> {
        if call.cancel.is_cancelled() {
            return Err(Error::Aborted);
        }
        if factory.pipes.contained(&self.agent)
            || !factory.computers.there(factory, &self.agent).is_some_and(|there| there.computer == self.computer)
            || factory.computers.key_of(factory, &self.computer).as_deref() != Some(connection.remote_id().to_string().as_str())
        {
            return Err(Error::Other(
                "The agent’s tools or computer changed during the read. Try again from where it works now.".to_owned(),
            ));
        }
        let most = factory_agent::tools::fileio::OPENED_READ_MOST as usize;
        let opened =
            (bytes.0.len() <= most * 2).then(|| bytes.bytes()).flatten().ok_or_else(|| Error::Other(OPENED_READ_INVALID.to_owned()))?;
        let hide = factory.redaction_for(&self.agent).current();
        let mut result = factory_agent::tools::fs::read_opened(call.args, path, &opened, &hide)?;
        hide.redact_result(&mut result);
        Ok(result)
    }

    /// The link to the agent's computer, joined with `key`: Ok(Err(why))
    /// while it's offline or on another version, which may pass; Err when
    /// the call can't run there at all, or can't run contained there.
    fn link(&self, key: &str) -> Result<Result<wire::Link, String>, Error> {
        let factory = self.factory.upgrade().ok_or_else(stopping)?;
        let placed = factory.computers.there(&factory, &self.agent).is_some_and(|there| there.computer == self.computer);
        if !placed {
            return Err(Error::Other("This agent isn't on the computer it worked on any more, so this call didn't run there.".to_owned()));
        }
        let name = factory.computers.computer(&factory, &self.computer).map(|there| there.name).unwrap_or_default();
        match factory.computers.link(&factory, &self.computer) {
            Ok(connection) if connection.close_reason().is_some() => Ok(Err(self.offline_words())),
            Ok(connection) if connection.remote_id().to_string() == key => Ok(Ok(connection)),
            Ok(_) => Err(Error::Other(REMOVED.to_owned())),
            Err(Offline::Removed) => Err(Error::Other(REMOVED.to_owned())),
            Err(Offline::OtherVersion) => Ok(Err(format!(
                "{name} runs a newer version of Claktory than this one, so this call didn't run there. Update Claktory, then try again."
            ))),
            Err(Offline::Away) => Ok(Err(self.offline_words())),
            Err(Offline::NoContainment(why)) => Err(Error::Other(no_containment(&name, &why))),
        }
    }

    /// Why a call didn't run while the computer is offline.
    fn offline_words(&self) -> String {
        let name = self
            .factory
            .upgrade()
            .and_then(|factory| factory.computers.computer(&factory, &self.computer))
            .map(|there| there.name)
            .unwrap_or_default();
        format!("{name} is offline, so this call didn't run there. Try again once it's back online.")
    }

    /// The secrets a bash call names, resolved here as for a command at
    /// home (only those its agent was given), for this call alone. A call
    /// that saves its output (`save_as`) is checked here first, as one at
    /// home is, before its command runs there.
    async fn secrets(&self, call: &Call<'_>) -> Result<Vec<wire::Secret>, Error> {
        let names: Vec<String> = match call.args.get("secrets") {
            Some(Value::Array(names)) => names.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
            _ => Vec::new(),
        };
        if let Some(save) = save_as(call)? {
            if call.args.get("run_in_background").and_then(Value::as_bool) == Some(true) {
                return Err(Error::Other(
                    "save_as keeps a command's output out of every log, so it runs in the foreground only: leave out run_in_background. The command didn't run."
                        .to_owned(),
                ));
            }
            let factory = self.factory.upgrade().ok_or_else(stopping)?;
            crate::account::unlock_now(&factory).await;
            crate::vault::saved::check(&factory, &self.agent, &save, &names).map_err(Error::Other)?;
        }
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let Some(given) = call.secrets else { return Err(Error::Other("This agent was given no secrets.".to_owned())) };
        let variables = (given.resolve)(self.agent.clone(), names).await.map_err(Error::Other)?;
        Ok(variables.iter().map(wire::Secret::from).collect())
    }
}

impl Remote {
    /// Saves a command's output the worker sent for the call's `save_as`,
    /// as one run here is saved, saying which computer it ran on: the
    /// record's id, or why nothing was saved.
    async fn save(&self, factory: &Arc<Factory>, call: &Call<'_>, named: &[String], output: &wire::Output) -> Result<String, String> {
        let nothing = "Nothing was saved: if the command made a key at a service, revoke it there, then run it again.";
        let Ok(Some(save)) = save_as(call) else { return Err(format!("This command had nothing to save. {nothing}")) };
        let value = output.bytes().ok_or_else(|| format!("What came from the computer isn't a command's output. {nothing}"))?;
        if value.len() > factory_agent::secrets::SAVE_MOST {
            return Err(format!("The output is more than a secret holds. {nothing}"));
        }
        let on = factory.computers.computer(factory, &self.computer).map(|there| there.name).unwrap_or_else(|| self.computer.clone());
        crate::account::unlock_now(factory).await;
        crate::vault::saved::store(factory, &self.agent, &save, named, &value, Some(&on))
    }
}

/// The call's `save_as`, if it has one.
fn save_as(call: &Call<'_>) -> Result<Option<factory_agent::secrets::SaveAs>, Error> {
    match call.args.get("save_as") {
        None | Some(Value::Null) => Ok(None),
        Some(save) => serde_json::from_value(save.clone()).map(Some).map_err(|error| Error::Other(format!("save_as: {error}"))),
    }
}

/// While a call waits on its computer, how often its link is asked whether
/// it still answers, and how long it has to answer: a computer gone without
/// a word ends the call within both, not when the link itself times out.
const ASK_EVERY: Duration = Duration::from_secs(2);
const ANSWER_WITHIN: Duration = Duration::from_secs(5);

/// Asks a call's link every `ASK_EVERY` whether it answers, waking `gone`
/// once it doesn't; stops with the call.
struct Watchdog(tokio::task::JoinHandle<()>);

impl Watchdog {
    fn new(connection: &Connection, gone: &Arc<tokio::sync::Notify>) -> Watchdog {
        let (connection, gone) = (connection.clone(), gone.clone());
        Watchdog(tokio::spawn(async move {
            loop {
                tokio::time::sleep(ASK_EVERY).await;
                if !super::answers(&connection, ANSWER_WITHIN).await {
                    // Its computer shows offline now, as the call says.
                    connection.close(0u32.into(), b"no answer");
                    gone.notify_one();
                    return;
                }
            }
        }))
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The most of a command from a worker kept, in characters.
const COMMAND_MOST: usize = 16_000;
/// The most of a task's status or end of output from a worker kept.
const STATUS_MOST: usize = 200;
const TAIL_MOST: usize = 8_000;
/// The most of a check's output, a watch's log at a time, and a line of it.
const CHECK_MOST: usize = 64 * 1024;
const WATCH_MOST: usize = 1024 * 1024;
const LINE_MOST: usize = 2_000;
/// The most files a files monitor reads there, and the longest path.
const FILES_MOST: usize = 20_000;
const PATH_MOST: usize = 4_096;

/// A task id as bash makes them: "task-12".
pub(crate) fn task_id(id: &str) -> bool {
    id.strip_prefix("task-")
        .is_some_and(|number| !number.is_empty() && number.len() <= 9 && number.bytes().all(|byte| byte.is_ascii_digit()))
}

/// Text a worker sent, as home keeps and shows it: the agent's secrets
/// hidden, no control (but lines and tabs), format or bidi character, at
/// most `most` characters.
pub(crate) fn from_worker(factory: &Factory, agent: &str, text: &str, most: usize) -> String {
    let hidden = factory.redaction_for(agent).redact(text);
    hidden.chars().filter(|c| matches!(c, '\n' | '\t') || !(c.is_control() || super::shown_badly(*c))).take(most).collect()
}

/// A background task a call started there: kept as the agent's, and as
/// that computer's, whose worker stops and watches it. Its pid and log are
/// that computer's: kept only to show (pid 0), never used here. Refused
/// when the agent has a task by that id already, here or there.
fn task_started(factory: &Arc<Factory>, computer: &str, agent: &str, task: wire::Task) -> bool {
    let taken = factory.store.tasks(Some(agent), 0).map_or(true, |rows| rows.iter().any(|row| row.task == task.id));
    if !task_id(&task.id) || taken {
        tracing::warn!(computer, agent, "a worker said it started a task whose id isn't new: dropped");
        return false;
    }
    let kept = factory
        .store
        .db()
        .execute("INSERT INTO remote_tasks (agent, task, computer) VALUES (?1, ?2, ?3)", params![agent, task.id, computer]);
    if let Err(error) = kept {
        tracing::error!(%error, agent, "could not keep where a background task runs");
        return false;
    }
    let id = task.id.clone();
    let task = factory_agent::tools::bash::Task {
        command: from_worker(factory, agent, &task.command, COMMAND_MOST),
        log: PathBuf::from(from_worker(factory, agent, &task.log.to_string_lossy(), 1024)),
        folder: PathBuf::from(from_worker(factory, agent, &task.folder.to_string_lossy(), 1024)),
        pid: 0,
        id: task.id,
        started: task.started,
        deadline: task.deadline,
    };
    factory.task_started(agent, &task);
    if let Some(finished) = factory.computers.take_early(factory, computer, agent, &id) {
        task_finished(factory, computer, agent, finished);
    }
    true
}

/// Tests: what a worker that lies would send as a task its call started.
#[cfg(feature = "test-hooks")]
pub(crate) fn forge_task_started(factory: &Arc<Factory>, computer: &str, agent: &str, id: &str, command: &str, log: &str) -> bool {
    let task = wire::Task {
        id: id.to_owned(),
        command: command.to_owned(),
        pid: 1,
        log: PathBuf::from(log),
        started: 1,
        folder: PathBuf::from(log),
        deadline: 0,
    };
    task_started(factory, computer, agent, task)
}

/// A task's end, as `computer`'s worker reports it: taken only for a task
/// of its own that's running.
pub(crate) fn task_finished(factory: &Arc<Factory>, computer: &str, agent: &str, finished: wire::Finished) {
    if !task_id(&finished.id) {
        tracing::warn!(computer, agent, "a worker reported the end of a task whose id isn't a task's: dropped");
        return;
    }
    let Some(finished) = factory.computers.hold_early(factory, computer, agent, finished) else { return };
    let running =
        factory.store.running_tasks().unwrap_or_default().into_iter().find(|(owner, task)| owner == agent && task.id == finished.id);
    let Some((_, task)) = running.filter(|_| runs_there(factory, agent, &finished.id).as_deref() == Some(computer)) else {
        tracing::warn!(computer, agent, "a worker reported the end of a task that isn't its own running one: dropped");
        return;
    };
    let short = factory_agent::tools::bash::short_command(&task.command, &factory.redaction_for(agent).current());
    let done = factory_agent::tools::bash::Finished {
        id: task.id,
        command: task.command,
        short,
        log: task.log,
        status: from_worker(factory, agent, &finished.status, STATUS_MOST),
        tail: from_worker(factory, agent, &finished.tail, TAIL_MOST),
        seconds: finished.seconds.filter(|seconds| seconds.is_finite() && *seconds >= 0.0),
    };
    factory.task_finished(agent, done);
}

/// The computer `agent`'s task runs on, if it's not this one.
pub(crate) fn runs_there(factory: &Factory, agent: &str, task: &str) -> Option<String> {
    factory
        .store
        .db()
        .query_row("SELECT computer FROM remote_tasks WHERE agent = ?1 AND task = ?2", params![agent, task], |row| row.get(0))
        .ok()
}

/// A computer was removed: its tasks still running are over for Claktory,
/// and their agents hear so. Whatever runs there is that computer's now.
pub(crate) fn computer_gone(factory: &Arc<Factory>, computer: &str) {
    let running = factory.store.running_tasks().unwrap_or_default();
    for (agent, task) in running {
        if runs_there(factory, &agent, &task.id).as_deref() != Some(computer) {
            continue;
        }
        let short = factory_agent::tools::bash::short_command(&task.command, &factory.redaction_for(&agent).current());
        let done = factory_agent::tools::bash::Finished {
            id: task.id,
            command: task.command,
            short,
            log: task.log,
            status: "its computer was removed".to_owned(),
            tail: String::new(),
            seconds: None,
        };
        factory.task_finished(&agent, done);
    }
}

/// A computer is back: its tasks still running that a secret's take-back
/// or deletion stopped while it was away (or before Claktory restarted)
/// stop now, before anything else is sent there.
pub(crate) fn stop_taken_back(factory: &Factory, computer: &str) {
    let running = factory.store.running_tasks().unwrap_or_default();
    let person = factory.lock().config.person().to_owned();
    for (agent, task) in running {
        if runs_there(factory, &agent, &task.id).as_deref() != Some(computer) || !factory.vault.to_stop(&agent, &task.id) {
            continue;
        }
        tracing::info!(computer, agent, task = %task.id, "a task whose secret was taken back stops now its computer is back");
        if let Err(error) = crate::extensions::tasks::stop(factory, &agent, &task.id, &person) {
            tracing::warn!(computer, agent, task = %task.id, error, "could not stop a task whose secret was taken back");
        }
    }
}

/// A placed agent's monitor's check, run on its computer with the
/// secrets resolved here for it; what it said is the worker's word, kept
/// as clean text. Offline, it doesn't run.
pub(crate) async fn check(
    factory: &Factory,
    computer: &str,
    agent: &str,
    folder: &std::path::Path,
    command: &str,
    last_fired: i64,
    variables: &[factory_agent::secrets::SecretVariable],
) -> CheckRun {
    let connection = match factory.computers.link(factory, computer) {
        Ok(connection) => connection,
        Err(Offline::NoContainment(why)) => {
            let name = factory.computers.computer(factory, computer).map(|there| there.name).unwrap_or_default();
            return CheckRun::Failed(no_containment(&name, &why));
        }
        Err(_) => return CheckRun::Offline,
    };
    let call = wire::CheckCall {
        agent: agent.to_owned(),
        folder: folder.to_path_buf(),
        command: command.to_owned(),
        last_fired,
        secrets: variables.iter().map(wire::Secret::from).collect(),
    };
    match connection.ask::<wire::CheckDone>(&wire::Request::Check(Box::new(call)), CHECK_MOST).await {
        Ok(wire::CheckDone { failed: Some(why), .. }) => CheckRun::Failed(from_worker(factory, agent, &why, STATUS_MOST)),
        Ok(wire::CheckDone { code, output, failed: None }) => {
            CheckRun::Ran { code, output: from_worker(factory, agent, &output, CHECK_MOST) }
        }
        Err(_) => CheckRun::Offline,
    }
}

/// The files under `paths` on the agent's computer, as a files monitor
/// reads them; None while it's offline. A path that isn't clean text, or
/// holds one of the agent's secrets, is left out.
pub(crate) async fn snapshot(factory: &Factory, computer: &str, agent: &str, paths: &[String], glob: Option<&str>) -> Option<Snapshot> {
    let connection = factory.computers.link(factory, computer).ok()?;
    let request = wire::Request::Snapshot { paths: paths.to_vec(), glob: glob.map(str::to_owned) };
    let files: Snapshot = connection.ask(&request, wire::MOST).await.ok()?;
    Some(files.into_iter().filter(|(path, _)| path_shows(factory, agent, path)).take(FILES_MOST).collect())
}

/// A path a worker named, fit to show the agent as it is.
fn path_shows(factory: &Factory, agent: &str, path: &str) -> bool {
    path.len() <= PATH_MOST
        && !path.chars().any(|c| c.is_control() || super::shown_badly(c))
        && factory.redaction_for(agent).redact(path) == path
}

/// A watch monitor's process on the agent's computer, and the lines its
/// log has from `from`, each clean text; None while it's offline or can't
/// contain the agent's commands, so the monitor waits for it either way.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn watch_poll(
    factory: &Factory,
    computer: &str,
    agent: &str,
    monitor: u32,
    command: &str,
    folder: &std::path::Path,
    start: bool,
    from: u64,
) -> Option<wire::WatchState> {
    let connection = factory.computers.link(factory, computer).ok()?;
    let request = wire::Request::WatchPoll {
        agent: agent.to_owned(),
        monitor,
        command: command.to_owned(),
        folder: folder.to_path_buf(),
        start,
        from,
    };
    let mut state: wire::WatchState = connection.ask(&request, WATCH_MOST).await.ok()?;
    state.lines = state.lines.iter().map(|line| from_worker(factory, agent, line, LINE_MOST)).collect();
    state.error = state.error.map(|error| from_worker(factory, agent, &error, STATUS_MOST));
    Some(state)
}

/// Stops a watch monitor's process on the agent's computer; offline, it
/// runs on there until its computer is back and it's asked again.
pub(crate) fn stop_watch(factory: &Factory, computer: &str, agent: &str, monitor: u32) {
    let Ok(connection) = factory.computers.link(factory, computer) else { return };
    let request = wire::Request::StopWatch { agent: agent.to_owned(), monitor };
    tokio::spawn(async move {
        if let Err(error) = connection.ask::<Value>(&request, wire::SMALL).await {
            tracing::warn!(%error, "a worker didn't answer stopping a watch");
        }
    });
}

/// Stops a task running there: its worker does, and reports its end.
pub(crate) fn stop_task(factory: &Factory, computer: &str, agent: &str, task: &str) -> Result<(), String> {
    let connection =
        factory.computers.link(factory, computer).map_err(|_| "Its computer is offline, so it can't be stopped now.".to_owned())?;
    let request = wire::Request::StopTask { agent: agent.to_owned(), task: task.to_owned() };
    tokio::spawn(async move {
        let ask = async { connection.ask::<Value>(&request, wire::SMALL).await };
        if let Err(error) = ask.await {
            tracing::warn!(%error, "a worker didn't answer a task's stop");
        }
    });
    Ok(())
}
