//! The worker's side of home's calls: an agent's coding tool run here as
//! home made it (`factory_agent::tools::there`), its background tasks
//! watched here and their ends reported home, and a task stopped when home
//! says.
//!
//! Each command runs contained when home's request says to, or home said
//! last that it contains its agents' commands (`Here::contain`): in the
//! agent's sandbox there (`sandbox::worker_profile`), refused when this
//! computer can't contain it. Turned on, what runs here uncontained stops.
//!
//! A command's secrets come with its call alone and live only in its
//! process's environment (and its file secrets' 0600 files, removed when it
//! ends); this computer keeps none of them, and its log holds none.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use factory_agent::secrets::{Redaction, Redactor, SecretVariable, Secrets};
use factory_agent::tools::ToolKind;
use factory_agent::tools::bash::Background;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::wire;
use crate::locking::lock;

/// What the worker keeps while it runs: the tasks it watches, and what it
/// has yet to tell home.
pub(crate) struct Here {
    /// The worker's folder.
    pub(super) dir: PathBuf,
    /// The tasks it watches, by agent and task: each one's process group,
    /// and whether it runs contained.
    watched: Mutex<HashMap<(String, String), (u32, bool)>>,
    /// Whether home contains its agents' commands, as it said last.
    contain: AtomicBool,
    /// Tasks it stops because they run uncontained: their end says so.
    stopping: Mutex<HashSet<(String, String)>>,
    /// Reports not sent yet, kept while the link is down.
    reports: Mutex<VecDeque<wire::Report>>,
    more: tokio::sync::Notify,
    /// The ids of the latest tool calls it took, so one sent again after
    /// its link dropped isn't run twice, also after the worker restarts.
    taken: Mutex<Taken>,
    /// How many tool calls are under way.
    calls: std::sync::atomic::AtomicUsize,
    /// It joined as a host: it runs whole Claktories, so none of an
    /// agent's requests.
    host: bool,
    /// It moved to another home (`deploy::Op::Rehome`): the link to this
    /// one ends, and the worker starts again with the new one.
    moved: std::sync::atomic::AtomicBool,
    moving: tokio::sync::Notify,
    /// This computer's build slots for its agents' heavy jobs.
    slots: Arc<crate::heavy::Slots>,
}

/// How many tool calls' ids the worker keeps.
const TAKEN_KEPT: usize = 1024;

/// The ids of the tool calls the worker took, kept in its folder too: one
/// a line, appended as it takes them, and written afresh with only the
/// latest `TAKEN_KEPT` once as many more were appended.
#[derive(Default)]
struct Taken {
    ids: VecDeque<String>,
    appended: usize,
}

/// A call id as home makes them: hex, so it's one line of the file.
fn call_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

impl Here {
    pub(crate) fn new(dir: &Path, host: bool) -> Arc<Here> {
        Arc::new(Here {
            dir: dir.to_path_buf(),
            watched: Mutex::default(),
            contain: AtomicBool::new(false),
            stopping: Mutex::default(),
            reports: Mutex::default(),
            more: tokio::sync::Notify::new(),
            taken: Mutex::new(Taken { ids: read_taken(&taken_file(dir)), appended: 0 }),
            calls: std::sync::atomic::AtomicUsize::new(0),
            host,
            moved: std::sync::atomic::AtomicBool::new(false),
            moving: tokio::sync::Notify::new(),
            slots: crate::heavy::Slots::new(crate::heavy::automatic()),
        })
    }

    /// Whether to contain what a request starts that says `asked`: as it
    /// says, or as home said last, whichever contains.
    pub(crate) fn contains(&self, asked: bool) -> bool {
        asked || self.contain.load(Ordering::SeqCst)
    }

    /// Home contains its agents' commands from now on (`on`), or not.
    /// Turned on, the tasks and watches here that run uncontained stop,
    /// each task's end saying why. Whether this computer can contain them
    /// is reported home.
    pub(crate) fn set_contain(&self, on: bool) {
        self.contain.store(on, Ordering::SeqCst);
        if on {
            let uncontained: Vec<((String, String), u32)> =
                lock(&self.watched).iter().filter(|(_, (_, contained))| !contained).map(|(key, (pid, _))| (key.clone(), *pid)).collect();
            for (key, pid) in uncontained {
                lock(&self.stopping).insert(key);
                factory_agent::tools::bash::stop_group(pid);
            }
            super::checks::stop_uncontained(&self.dir);
        }
    }

    /// How a task that ended reports: stopped as it ran uncontained, when
    /// it was.
    fn ended(&self, agent: &str, mut done: factory_agent::tools::bash::Finished) -> wire::Report {
        if lock(&self.stopping).remove(&(agent.to_owned(), done.id.clone())) {
            done.status = format!("stopped by {}", crate::sandbox::STOPPED_BY);
        }
        wire::Report::TaskFinished { agent: agent.to_owned(), finished: done.into() }
    }

    /// How this computer is, for home.
    async fn status(&self) -> wire::Report {
        let dir = self.dir.clone();
        let containing = tokio::task::spawn_blocking(move || containing(&dir)).await.unwrap_or_default();
        wire::Report::Status { disk_free: crate::uploads::available(&self.dir).unwrap_or(0), containing }
    }

    /// Takes the call `id`: false when it took it already, here or before
    /// the worker last started.
    fn take(&self, id: &str) -> bool {
        if !call_id(id) {
            return true;
        }
        let mut taken = lock(&self.taken);
        if taken.ids.iter().any(|kept| kept == id) {
            return false;
        }
        if taken.ids.len() == TAKEN_KEPT {
            taken.ids.pop_front();
        }
        taken.ids.push_back(id.to_owned());
        taken.appended += 1;
        let kept = if taken.appended >= TAKEN_KEPT {
            taken.appended = 0;
            write_taken(&taken_file(&self.dir), &taken.ids)
        } else {
            append_taken(&taken_file(&self.dir), id)
        };
        if let Err(error) = kept {
            tracing::warn!(%error, "could not keep a call's id: after a restart, it could run again if home sends it again");
        }
        true
    }

    /// Forgets the call `id`, which it took but never ran.
    fn untake(&self, id: &str) {
        let mut taken = lock(&self.taken);
        taken.ids.retain(|kept| kept != id);
        taken.appended = 0;
        if let Err(error) = write_taken(&taken_file(&self.dir), &taken.ids) {
            tracing::warn!(%error, "could not forget a call's id");
        }
    }

    /// Once no tool call is under way, or after `within`.
    pub(crate) async fn calls_ended(&self, within: std::time::Duration) {
        let until = tokio::time::Instant::now() + within;
        while self.calls.load(std::sync::atomic::Ordering::Relaxed) > 0 && tokio::time::Instant::now() < until {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    }

    /// Its new home is kept: the link to the old one ends.
    pub(crate) fn rehomed(&self) {
        self.moved.store(true, std::sync::atomic::Ordering::SeqCst);
        self.moving.notify_one();
    }

    /// Whether it moved to another home since it started.
    pub(crate) fn has_moved(&self) -> bool {
        self.moved.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(crate) fn report(&self, report: wire::Report) {
        lock(&self.reports).push_back(report);
        self.more.notify_one();
    }

    /// This computer was removed from its Claktory: its agents' tasks stop.
    pub(crate) fn stop_all(&self) {
        for ((agent, task), (pid, _)) in lock(&self.watched).drain() {
            self.slots.cancel(&agent, &task);
            factory_agent::tools::bash::stop_group(pid);
        }
        super::checks::stop_all(&self.dir);
    }

    /// The agent's folder here: its tasks' logs.
    fn agent_dir(&self, agent: &str) -> PathBuf {
        self.dir.join("agents").join(agent)
    }

    /// Where the worker keeps its record of the agent's tasks: in its own
    /// folder, out of the agent's reach, so a record says only what the
    /// worker itself started.
    fn records(&self, agent: &str) -> PathBuf {
        self.dir.join("tasks").join(agent)
    }

    fn record(&self, agent: &str, task: &str) -> PathBuf {
        self.records(agent).join(format!("{task}.task"))
    }
}

/// Whether the worker in `dir` can contain its agents' commands now, as
/// it tells home.
pub(crate) fn containing(dir: &Path) -> wire::Containing {
    let availability = crate::sandbox::worker_availability(dir);
    wire::Containing { able: availability.why.is_none(), why: availability.why, setup: availability.setup }
}

fn taken_file(dir: &Path) -> PathBuf {
    dir.join("taken-calls")
}

/// The latest `TAKEN_KEPT` call ids the file holds; none when there's none.
fn read_taken(file: &Path) -> VecDeque<String> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let ids: Vec<&str> = text.lines().filter(|line| call_id(line)).collect();
    ids[ids.len().saturating_sub(TAKEN_KEPT)..].iter().map(|id| (*id).to_owned()).collect()
}

fn append_taken(file: &Path, id: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(file)?.write_all(format!("{id}\n").as_bytes())
}

fn write_taken(file: &Path, ids: &VecDeque<String>) -> std::io::Result<()> {
    let text: String = ids.iter().map(|id| format!("{id}\n")).collect();
    crate::remote::write_private(file, text.as_bytes())
}

/// An agent id home sent, as a path part: what Claktory's ids are made of.
pub(crate) fn plain_id(agent: &str) -> bool {
    !agent.is_empty() && agent.len() <= 128 && agent.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// Keeps the link: serves home's requests, sends what there is to report
/// and how this computer is now and then, until the link ends.
pub(crate) async fn keep(connection: &Connection, here: &Arc<Here>) {
    here.report(here.status().await);
    let mut status = tokio::time::interval(super::STATUS_EVERY);
    status.tick().await;
    loop {
        tokio::select! {
            accepted = connection.accept_bi() => match accepted {
                Ok((send, receive)) => {
                    tokio::spawn(serve(here.clone(), send, receive));
                }
                Err(_) => return,
            },
            _ = status.tick() => here.report(here.status().await),
            () = here.more.notified() => {}
            () = here.moving.notified() => {
                connection.close(0u32.into(), b"moved to another home");
                return;
            }
        }
        loop {
            let Some(report) = lock(&here.reports).pop_front() else { break };
            if let Err(why) = send_report(connection, &report).await {
                tracing::debug!(why, "home didn't take a report: kept for later");
                lock(&here.reports).push_front(report);
                here.more.notify_one();
                break;
            }
        }
    }
}

async fn send_report(connection: &Connection, report: &wire::Report) -> Result<(), String> {
    let (mut send, mut receive) = connection.open_bi().await.map_err(|error| error.to_string())?;
    wire::write(&mut send, report).await?;
    let _ = send.finish();
    wire::read::<serde_json::Value>(&mut receive, 1024).await.map(drop)
}

/// One request from home, on its own stream.
async fn serve(here: Arc<Here>, mut send: SendStream, mut receive: RecvStream) {
    let (asked, request) = match wire::read::<wire::Received>(&mut receive, wire::MOST).await {
        Ok(wire::Received { contain, request }) => (contain, request),
        Err(why) => {
            tracing::warn!(why, "a request from home that doesn't read");
            return;
        }
    };
    // A host takes none of an agent's requests, and a worker none of a
    // host's: the stream ends unanswered.
    let request = match (here.host, request) {
        (true, wire::Request::Claktory(op)) => return super::deploy::serve(&here, *op, send).await,
        (false, wire::Request::Claktory(_)) => {
            tracing::warn!("home asked a worker for a host's request: refused");
            return;
        }
        (true, request @ wire::Request::Ping) | (false, request) => request,
        (true, _) => {
            tracing::warn!("home asked a host for an agent's request: refused");
            return;
        }
    };
    let contain = here.contains(asked);
    match request {
        wire::Request::Tool(call) => tool(&here, *call, contain, send, receive).await,
        wire::Request::Contain { on } => {
            here.set_contain(on);
            here.report(here.status().await);
            let _ = wire::write(&mut send, &serde_json::json!({})).await;
            let _ = send.finish();
        }
        wire::Request::Files(call) => super::ops::serve(&here, *call, contain, send).await,
        wire::Request::RepoState { repo, main, branch } => {
            let state = tokio::task::spawn_blocking({
                let dir = here.dir.clone();
                move || super::repos::state(&dir, &repo, &main, &branch)
            })
            .await
            .unwrap_or_default();
            let _ = wire::write(&mut send, &state).await;
            let _ = send.finish();
        }
        wire::Request::RepoSync { repo, main } => {
            let synced = super::repos::sync(&here.dir, &repo, &main, &mut receive).await;
            let _ = wire::write(&mut send, &synced).await;
            let _ = send.finish();
        }
        wire::Request::Worktree { repo, agent, name, branch, main } => {
            let made = tokio::task::spawn_blocking({
                let dir = here.dir.clone();
                move || super::repos::worktree(&dir, &repo, &agent, &name, &branch, &main, contain)
            })
            .await
            .unwrap_or_else(|error| Err(error.to_string()));
            let _ = wire::write(&mut send, &wire::Answer::of(made)).await;
            let _ = send.finish();
        }
        wire::Request::RepoHeads { repo, heads, bundle } => {
            let taken = super::repos::heads(&here.dir, &repo, heads, bundle, &mut receive).await;
            let _ = wire::write(&mut send, &wire::Answer::of(taken)).await;
            let _ = send.finish();
        }
        wire::Request::Bundle { repo, branch, not, also } => {
            super::repos::bundle(&here.dir, &repo, &branch, &also, &not, &mut send).await;
        }
        wire::Request::Arrive { repo, agent, name, branch, work } => {
            let arrived = super::repos::arrive(&here.dir, &repo, &agent, &name, &branch, work.as_deref(), &mut receive, contain).await;
            let _ = wire::write(&mut send, &wire::Answer::of(arrived)).await;
            let _ = send.finish();
        }
        wire::Request::Forget { repo, agent, name, branch } => {
            let forgot = tokio::task::spawn_blocking({
                let dir = here.dir.clone();
                move || super::repos::forget(&dir, &repo, &agent, &name, &branch)
            })
            .await
            .unwrap_or_else(|error| Err(error.to_string()));
            let _ = wire::write(&mut send, &wire::Answer::of(forgot)).await;
            let _ = send.finish();
        }
        wire::Request::Prepare { repo, agent, name, main, onto, check } => {
            let cancel = tokio_util::sync::CancellationToken::new();
            let stopped = send.stopped();
            let work = super::repos::prepare(&here.dir, &repo, &agent, &name, &main, onto.as_deref(), check, &cancel, contain);
            tokio::pin!(work);
            let prepared = tokio::select! {
                prepared = &mut work => prepared,
                _ = stopped => {
                    cancel.cancel();
                    work.await
                }
            };
            let _ = wire::write(&mut send, &prepared).await;
            let _ = send.finish();
        }
        wire::Request::Depart { repo, agent, name, branch, not } => {
            super::repos::depart(&here.dir, &repo, &agent, &name, &branch, &not, &mut send, contain).await;
        }
        wire::Request::Check(call) => {
            let done = super::checks::check(&here.dir, *call, contain).await;
            let _ = wire::write(&mut send, &done).await;
            let _ = send.finish();
        }
        wire::Request::Snapshot { paths, glob } => {
            let _ = wire::write(&mut send, &super::checks::snapshot(paths, glob).await).await;
            let _ = send.finish();
        }
        wire::Request::WatchPoll { agent, monitor, command, folder, start, from } => {
            let dir = here.dir.clone();
            let state = tokio::task::spawn_blocking(move || {
                super::checks::watch_poll(&dir, &agent, monitor, &command, &folder, start, from, contain)
            })
            .await
            .unwrap_or_default();
            let _ = wire::write(&mut send, &state).await;
            let _ = send.finish();
        }
        wire::Request::StopWatch { agent, monitor } => {
            super::checks::stop_watch(&here.dir, &agent, monitor);
            let _ = wire::write(&mut send, &serde_json::json!({})).await;
            let _ = send.finish();
        }
        wire::Request::Ping => {
            let _ = wire::write(&mut send, &serde_json::json!({})).await;
            let _ = send.finish();
        }
        wire::Request::ReadFile(read) => super::files::serve_read(&here.dir, *read, &mut send).await,
        wire::Request::Resolve { folder, paths } => {
            let dir = here.dir.clone();
            let found = tokio::task::spawn_blocking(move || super::files::resolve(&dir, &folder, &paths)).await.unwrap_or_default();
            let _ = wire::write(&mut send, &found).await;
            let _ = send.finish();
        }
        wire::Request::List { root, view } => {
            let dir = here.dir.clone();
            let listing = tokio::task::spawn_blocking(move || super::files::list(&dir, &root, &view)).await.unwrap_or_default();
            let _ = wire::write(&mut send, &listing).await;
            let _ = send.finish();
        }
        wire::Request::Write { path, expected_sha256, text } => {
            let dir = here.dir.clone();
            let written = tokio::task::spawn_blocking(move || super::files::write(&dir, &path, &expected_sha256, text.as_bytes()))
                .await
                .unwrap_or_else(|_| Err("The write stopped.".to_owned()));
            let _ = wire::write(&mut send, &written).await;
            let _ = send.finish();
        }
        wire::Request::Fingerprint { path } => {
            let dir = here.dir.clone();
            let print = tokio::task::spawn_blocking(move || super::files::fingerprint(&dir, &path)).await.unwrap_or_default();
            let _ = wire::write(&mut send, &print).await;
            let _ = send.finish();
        }
        wire::Request::Stamps { paths } => {
            let dir = here.dir.clone();
            let stamps = tokio::task::spawn_blocking(move || super::files::stamps(&dir, &paths)).await.unwrap_or_default();
            let _ = wire::write(&mut send, &stamps).await;
            let _ = send.finish();
        }
        wire::Request::Put { agent, date, name } => {
            let placed = match super::files::put(&here.dir, &agent, &date, &name, &mut receive).await {
                Ok(path) => wire::Placed { path: Some(path), error: None },
                Err(error) => wire::Placed { path: None, error: Some(error) },
            };
            let _ = wire::write(&mut send, &placed).await;
            let _ = send.finish();
        }
        wire::Request::Sample => super::resources::serve(&here.dir, &mut send).await,
        // The person's own command: uncontained here as at home.
        wire::Request::Card(call) => super::cards::serve(&here.dir, *call, send, receive).await,
        wire::Request::Claktory(_) => {}
        wire::Request::TasksAfter { agent, after } => {
            let _ = wire::write(&mut send, &wire::Answer::of(super::repos::tasks_after(&here.dir, &agent, after))).await;
            let _ = send.finish();
        }
        wire::Request::HeavySlots { slots } => {
            here.slots.set_capacity(crate::heavy::slots_for(slots.min(crate::heavy::MOST_SLOTS)));
            let _ = wire::write(&mut send, &serde_json::json!({})).await;
            let _ = send.finish();
        }
        wire::Request::StopTask { agent, task } => {
            // One waiting for a build slot leaves the queue, and never runs.
            if !here.slots.cancel(&agent, &task) {
                let pid = lock(&here.watched).get(&(agent, task)).map(|(pid, _)| *pid);
                if let Some(pid) = pid {
                    factory_agent::tools::bash::stop_group(pid);
                }
            }
            let _ = wire::write(&mut send, &serde_json::json!({})).await;
            let _ = send.finish();
        }
    }
}

/// What the worker keeps of a background task it started (`Here::record`),
/// to watch it again after it restarts: its own record, never home's word
/// or the agent's.
#[derive(serde::Serialize, serde::Deserialize)]
struct Kept {
    pid: u32,
    command: String,
    started: u64,
    deadline: u64,
    folder: PathBuf,
    /// It runs contained.
    #[serde(default)]
    contained: bool,
}

impl Here {
    /// The tasks it started before it restarted that haven't ended:
    /// watched again until they do.
    pub(crate) fn resume(self: &Arc<Here>) {
        let own = factory_agent::own_files::OwnFolder::new(&self.dir);
        let agents = std::fs::read_dir(self.dir.join("tasks")).into_iter().flatten().flatten();
        for agent in agents {
            let name = agent.file_name().to_string_lossy().into_owned();
            if !plain_id(&name) {
                continue;
            }
            for entry in std::fs::read_dir(agent.path()).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|extension| extension != "task") {
                    continue;
                }
                let Some(id) = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()) else { continue };
                let read = own.read(&path).ok().and_then(|bytes| serde_json::from_slice::<Kept>(&bytes).ok());
                // pid 0: still waiting for a build slot when the worker
                // stopped, which ends it as never started (`Task::lost`).
                let Some(kept) = read.filter(|kept| (kept.pid > 1 || kept.pid == 0) && super::calls::task_id(&id)) else {
                    let _ = own.remove_file(&path);
                    continue;
                };
                let task = factory_agent::tools::bash::Task {
                    log: self.agent_dir(&name).join("tasks").join(format!("{id}.log")),
                    id,
                    command: kept.command,
                    pid: kept.pid,
                    started: kept.started,
                    folder: kept.folder,
                    deadline: kept.deadline,
                };
                if task.lost() {
                    let _ = own.remove_file(&path);
                    let done = task.lost_end(&Redaction::default());
                    self.report(wire::Report::TaskFinished { agent: name.clone(), finished: done.into() });
                } else {
                    watch(self, name.clone(), task, kept.contained);
                }
            }
        }
    }
}

/// Watches a task this worker started before it restarted, until it ends.
fn watch(here: &Arc<Here>, agent: String, task: factory_agent::tools::bash::Task, contained: bool) {
    let key = (agent.clone(), task.id.clone());
    {
        let mut watched = lock(&here.watched);
        if watched.contains_key(&key) {
            return;
        }
        watched.insert(key.clone(), (task.pid, contained));
    }
    let here = here.clone();
    tokio::spawn(async move {
        let record = here.record(&agent, &task.id);
        let done = task.wait_detached(&Redaction::default()).await;
        lock(&here.watched).remove(&key);
        let _ = factory_agent::own_files::OwnFolder::new(&here.dir).remove_file(&record);
        here.report(here.ended(&agent, done));
    });
}

/// One tool call: run here, its output and what it started streamed home,
/// then its result.
async fn tool(here: &Arc<Here>, call: wire::ToolCall, contain: bool, mut send: SendStream, mut receive: RecvStream) {
    let wire::ToolCall { id, agent, tool, args, opened_read, secrets, heavy_slots } = call;
    here.slots.set_capacity(crate::heavy::slots_for(heavy_slots.min(crate::heavy::MOST_SLOTS)));
    if !here.take(&id) {
        let _ = wire::write(&mut send, &wire::Reply::Again).await;
        let _ = send.finish();
        return;
    }
    // Home never heard it was taken: it isn't run, and may come again.
    if wire::write(&mut send, &wire::Reply::Taken).await.is_err() {
        here.untake(&id);
        return;
    }
    let _call = CallUnderWay::start(here);
    let (replies, mut out) = mpsc::unbounded_channel::<wire::Reply>();
    let result = if plain_id(&agent) {
        let own = factory_agent::own_files::OwnFolder::new(&here.dir);
        for folder in std::iter::once(&tool.cwd).chain(&tool.extra_dirs).filter(|folder| folder.starts_with(&here.dir)) {
            let _ = own.create_dir_all(folder);
        }
        let bash = tool.kind == ToolKind::Bash;
        let (contain, contained) = self::contain(here, &agent, &tool, contain);
        let background = background(here, &agent, &replies, contain.clone(), contained);
        match factory_agent::tools::there(tool, Some(background), Some(contain)) {
            Some(tool) => {
                let variables: Vec<SecretVariable> = secrets.into_iter().map(Into::into).collect();
                let saving: Saving = Arc::new(Mutex::new(None));
                let secrets = bash.then(|| self::secrets(&agent, variables, &replies, &saving));
                let (cancel, detach) = (CancellationToken::new(), CancellationToken::new());
                let update = {
                    let replies = replies.clone();
                    move |partial| {
                        let _ = replies.send(wire::Reply::Update(partial));
                    }
                };
                let run = async {
                    if opened_read {
                        let (path, bytes) = tool.open_for_worker_read(&args, &cancel).await?;
                        Ok(wire::Reply::OpenedText { path, bytes: wire::Output::of(&bytes) })
                    } else {
                        let result = tool.execute_with(&args, &cancel, &detach, &update, secrets.as_ref()).await?;
                        Ok(wire::Reply::Done { result: Some(result), error: None })
                    }
                };
                tokio::pin!(run);
                let mut listening = true;
                loop {
                    tokio::select! {
                        result = &mut run => break result.map_err(|error: factory_agent::Error| error.to_string()),
                        control = wire::next::<wire::Control>(&mut receive, 1024), if listening => match control {
                            Ok(Some(wire::Control::Detach)) => detach.cancel(),
                            Ok(Some(wire::Control::Saved { record, error })) => {
                                if let Some(saved) = lock(&saving).take() {
                                    let _ = saved.send(record.ok_or_else(|| error.unwrap_or_default()));
                                }
                            }
                            Ok(Some(wire::Control::Cancel)) | Err(_) => {
                                cancel.cancel();
                                lock(&saving).take();
                            }
                            Ok(None) => {
                                listening = false;
                                lock(&saving).take();
                            }
                        },
                        Some(reply) = out.recv() => {
                            if write_reply(&mut send, &reply).await.is_err() {
                                cancel.cancel();
                                lock(&saving).take();
                            }
                        }
                    }
                }
            }
            None => Err("That tool doesn't run on another computer.".to_owned()),
        }
    } else {
        Err("That isn't an agent of Claktory's.".to_owned())
    };
    drop(replies);
    while let Ok(reply) = out.try_recv() {
        let _ = write_reply(&mut send, &reply).await;
    }
    let done = match result {
        Ok(reply) => reply,
        Err(error) => wire::Reply::Done { result: None, error: Some(error) },
    };
    let _ = wire::write(&mut send, &done).await;
    let _ = send.finish();
}

/// What a call's tools ask before each command or file call: contained
/// as the request says or home said last (`Here::contains`), with its
/// folders there and the repositories of the agent's own checkouts
/// (`owned`); and what the last of them decided, contained or not.
pub(super) fn contain(
    here: &Arc<Here>,
    agent: &str,
    tool: &factory_agent::tools::Placed,
    asked: bool,
) -> (factory_agent::sandbox::Contain, Arc<AtomicBool>) {
    let folders: Vec<PathBuf> =
        std::iter::once(tool.cwd.clone()).chain(tool.extra_dirs.iter().cloned()).chain(super::owned::repos(&here.dir, agent)).collect();
    let wants = {
        let here = here.clone();
        move || here.contains(asked)
    };
    let decide = crate::sandbox::worker_contain(&here.dir, agent, folders, wants);
    let contained = Arc::new(AtomicBool::new(false));
    let last = contained.clone();
    let contain: factory_agent::sandbox::Contain = Arc::new(move || {
        let decided = decide();
        last.store(matches!(decided, Ok(Some(_))), Ordering::SeqCst);
        decided
    });
    (contain, contained)
}

/// Writes a reply to a tool call; one holding a command's output to save,
/// with no copy of it left behind.
async fn write_reply(send: &mut SendStream, reply: &wire::Reply) -> Result<(), String> {
    match reply {
        wire::Reply::Save(output) => wire::write_within(send, reply, output.0.len() + 64).await,
        _ => wire::write(send, reply).await,
    }
}

/// Where home's word on a call's saved output goes, while it's awaited.
type Saving = Arc<Mutex<Option<tokio::sync::oneshot::Sender<Result<String, String>>>>>;

/// A tool call under way, counted until it's dropped.
struct CallUnderWay(Arc<Here>);

impl CallUnderWay {
    fn start(here: &Arc<Here>) -> CallUnderWay {
        here.calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        CallUnderWay(here.clone())
    }
}

impl Drop for CallUnderWay {
    fn drop(&mut self) {
        self.0.calls.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Background tasks for `agent`'s commands: logs in its folder here, their
/// start told home on the call's stream, their end reported. `contained`:
/// whether the command that starts one runs contained.
fn background(
    here: &Arc<Here>,
    agent: &str,
    replies: &mpsc::UnboundedSender<wire::Reply>,
    contain: factory_agent::sandbox::Contain,
    contained: Arc<AtomicBool>,
) -> Background {
    let started = {
        let (here, agent, replies) = (here.clone(), agent.to_owned(), replies.clone());
        Arc::new(move |task: &factory_agent::tools::bash::Task| {
            let contained = contained.load(Ordering::SeqCst);
            // Told again once a heavy job that waited gets its slot: watched
            // with its pid from then on, home already told of it.
            let first = lock(&here.watched).insert((agent.clone(), task.id.clone()), (task.pid, contained)).is_none();
            let kept = Kept {
                pid: task.pid,
                command: task.command.clone(),
                started: task.started,
                deadline: task.deadline,
                folder: task.folder.clone(),
                contained,
            };
            let record = here.record(&agent, &task.id);
            let own = factory_agent::own_files::OwnFolder::new(&here.dir);
            let written = own
                .create_dir_all(&here.records(&agent))
                .and_then(|()| serde_json::to_vec(&kept).map_err(std::io::Error::other))
                .and_then(|bytes| own.replace(&record, &bytes, Some(0o600)));
            if let Err(error) = written {
                tracing::warn!(%agent, task = %task.id, %error, "could not keep a record of a task: it isn't watched after a restart");
            }
            if first {
                let _ = replies.send(wire::Reply::TaskStarted(task.into()));
            }
        })
    };
    let finished = {
        let (here, agent) = (here.clone(), agent.to_owned());
        Arc::new(move |done: factory_agent::tools::bash::Finished| {
            lock(&here.watched).remove(&(agent.clone(), done.id.clone()));
            let _ = factory_agent::own_files::OwnFolder::new(&here.dir).remove_file(&here.record(&agent, &done.id));
            here.report(here.ended(&agent, done));
        })
    };
    Background {
        dir: here.agent_dir(agent).join("tasks"),
        environment: vec![("FACTORY_AGENT_ID".to_owned(), agent.to_owned())],
        started,
        finished,
        contain: Some(contain),
        slots: Some(here.slots.clone()),
    }
}

/// A bash call's secrets: the ones home sent for it, and nothing more. A
/// command's output to save (`save_as`) goes home on the call's stream,
/// held only in memory: home checked the save before sending the call,
/// and saves it as a command of its own would (`calls::Remote::save`).
fn secrets(agent: &str, variables: Vec<SecretVariable>, replies: &mpsc::UnboundedSender<wire::Reply>, saving: &Saving) -> Secrets {
    let redaction = Redaction::new(Redactor::new(&variables));
    let given: Vec<String> = variables.iter().map(|variable| variable.secret.clone()).collect();
    let variables = Arc::new(variables);
    let resolve: factory_agent::secrets::Resolve = Arc::new(move |_, names: Vec<String>| {
        let (variables, given) = (variables.clone(), given.clone());
        Box::pin(async move {
            let same = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
            if names.iter().all(|name| given.iter().any(|secret| same(secret, name))) {
                Ok(variables.iter().filter(|variable| names.iter().any(|name| same(name, &variable.secret))).cloned().collect())
            } else {
                Err("Claktory didn't send that secret with this command.".to_owned())
            }
        })
    });
    let used: factory_agent::secrets::Used = {
        let replies = replies.clone();
        Arc::new(move |used: factory_agent::secrets::SecretUse| {
            let _ =
                replies.send(wire::Reply::Used { secrets: used.secrets, command: used.command, task: used.task, started: used.started });
        })
    };
    let filter = match crate::runner::filter_executable() {
        Some(factoryd) => vec![factoryd.into_os_string(), "redact".into()],
        None => Vec::new(),
    };
    let check: factory_agent::secrets::CheckSave = Arc::new(|_, _, _| Box::pin(async { Ok(()) }));
    let store: factory_agent::secrets::StoreSave = {
        let (replies, saving) = (replies.clone(), saving.clone());
        Arc::new(move |_, _, _, output| {
            let (replies, saving) = (replies.clone(), saving.clone());
            Box::pin(async move {
                let unanswered = "Claktory's computer didn't answer, so the secret may not have been saved: check Settings → Secrets before running the command again.";
                let (saved, answer) = tokio::sync::oneshot::channel();
                *lock(&saving) = Some(saved);
                replies.send(wire::Reply::Save(wire::Output::of(&output))).map_err(|_| unanswered.to_owned())?;
                drop(output);
                answer.await.map_err(|_| unanswered.to_owned())?
            })
        })
    };
    let save = Some(factory_agent::secrets::Save { check, store });
    Secrets { agent: agent.to_owned(), resolve, used, redaction, filter, save, outlives: None }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::process::CommandExt;

    use super::*;

    #[test]
    fn a_worker_runs_a_call_once_also_after_it_restarts() {
        let dir = std::env::temp_dir().join(format!("worker-taken-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let id = |n: usize| format!("{n:032x}");
        let here = Here::new(&dir, false);
        assert!(here.take(&id(1)) && !here.take(&id(1)));
        assert!(here.take(&id(2)));
        here.untake(&id(2));

        let again = Here::new(&dir, false);
        assert!(!again.take(&id(1)), "taken before the restart");
        assert!(again.take(&id(2)), "never run, so it may come again");
        for n in 3..TAKEN_KEPT + 10 {
            assert!(again.take(&id(n)));
        }
        let later = Here::new(&dir, false);
        assert!(!later.take(&id(TAKEN_KEPT + 9)) && !later.take(&id(20)));
        assert!(later.take(&id(1)), "only the latest are kept");
        assert!(later.take("not\none") && later.take("not\none"), "an id that isn't home's isn't kept");
        assert!(std::fs::read_to_string(dir.join("taken-calls")).unwrap().lines().count() < 2 * TAKEN_KEPT, "written afresh once it grows");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn kept(pid: u32, started: u64) -> Vec<u8> {
        serde_json::to_vec(&Kept {
            pid,
            command: "sleep 30".to_owned(),
            started,
            deadline: 0,
            folder: PathBuf::from("/"),
            contained: false,
        })
        .unwrap()
    }

    #[tokio::test]
    async fn after_a_restart_the_worker_watches_only_tasks_it_recorded_itself_that_still_run() {
        let dir = std::env::temp_dir().join(format!("worker-runs-{}", std::process::id()));
        let here = Here::new(&dir, false);
        let mut child = std::process::Command::new("sleep").arg("30").process_group(0).spawn().unwrap();
        let pid = child.id();
        let now = factory_agent::clock::now_ms();

        let planted = dir.join("agents/mei/tasks");
        std::fs::create_dir_all(&planted).unwrap();
        std::fs::write(planted.join("task-9.task"), kept(pid, now)).unwrap();
        std::fs::create_dir_all(here.records("mei")).unwrap();
        std::fs::write(here.record("mei", "task-3"), kept(pid, now)).unwrap();
        std::fs::write(here.record("mei", "task-4"), kept(pid, 1)).unwrap();
        std::fs::write(here.record("mei", "odd"), kept(pid, now)).unwrap();

        here.resume();

        let watched: Vec<(String, String)> = lock(&here.watched).keys().cloned().collect();
        assert_eq!(watched, [("mei".to_owned(), "task-3".to_owned())]);
        let reports: Vec<String> = lock(&here.reports)
            .iter()
            .filter_map(|report| match report {
                wire::Report::TaskFinished { finished, .. } => Some(finished.id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(reports, ["task-4"], "a task its computer's restart ended is told home as ended");
        assert!(!here.record("mei", "task-4").exists() && !here.record("mei", "odd").exists());
        assert!(child.try_wait().unwrap().is_none(), "a planted record stops nothing");
        here.stop_all();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
