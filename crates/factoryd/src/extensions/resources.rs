//! The Resources extension: how the machine and Factory use its processors,
//! memory and disk, for admin agents such as Rivet to look into and tell the
//! person about. Never to act on: the alert says so.
//!
//! A sampler started with Factory reads the machine and its processes every
//! minute (`sample`) and keeps the last hour in memory; what Factory's data and
//! projects take on disk is measured in the background every 20 minutes
//! (`disk`). When memory stays above `resources.ram_percent`, a volume Factory
//! uses runs short of space, or (if set) the processors stay busier than
//! `cpu_percent`, the agents that hear the alerts are told once, as a Factory
//! event; it's said again only after the machine is clearly back under the
//! line, and not soon after unless clearly worse (`tell_again`). What was
//! said and still holds, and when each thing was last said, are kept in
//! factory.db, so a restart doesn't say it again. A process that uses a full
//! core for an hour, owned by no agent's task, watch or running command (a
//! leftover `cat /dev/zero`, say), is told the same way, once while it lives
//! and once a week per program. Each alert says whether Claktory causes it
//! or is affected (`Relevance`), and to tell the person only then. Other
//! agents with it on can look, but aren't told. When no agent can take an
//! alert that matters to Claktory, Claktory notifies the person itself.
//! Each computer agents are placed on is checked against the same lines as
//! it answers (`computers_sampled`), and every computer's numbers are kept
//! over time for charts (`series`).

mod disk;
pub(crate) mod sample;
pub(crate) mod series;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use factory_agent::{Tool, ToolResult};
use factory_protocol::v1;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Extension, Manifest, PromptSection, enabled, factory_tool};
use crate::config::{AgentConfig, Config, ResourcesConfig};
use crate::factory::{Factory, Inner, host_event};
use crate::transcript::now_ms;

pub(crate) const ID: &str = "resources";

/// What was said about the machine and still holds, by what it's
/// about, so a restart doesn't say it again.
pub(crate) const SCHEMA: &str = "
-- Alerts about this machine that were given and still hold (#455), by what
-- they're about (\"ram\", \"cpu\" or \"disk:<mount>\"), with what was said:
-- a restart doesn't give them again. Deleted once it recovers, so a later
-- crossing alerts again.
CREATE TABLE resource_alerts (about TEXT PRIMARY KEY, text TEXT NOT NULL, told INTEGER NOT NULL);
";

/// When each thing was last told (`Now::last`), so a restart doesn't make
/// it new again.
pub(crate) const TOLD: &str = "
-- When each thing about this machine was last told (\"ram\", \"cpu\",
-- \"disk:<mount>\" or \"program:<name>\") and how bad it was then (memory or
-- processors in percent, a volume's free bytes): the same thing crossing
-- its line again soon is told again only when clearly worse, and a
-- program once a week.
CREATE TABLE resource_told (about TEXT PRIMARY KEY, level REAL NOT NULL, told INTEGER NOT NULL);
";

static MANIFEST: Manifest = Manifest {
    id: ID,
    name: "Resources",
    icon: "gauge",
    description: "Shows how this computer's processors, memory and disk are used, and how much of them Claktory takes. Rivet hears when memory or disk runs low, or a program keeps a processor core busy for over an hour, and tells you.",
    default_enabled: false,
    options: &[],
};

const PROMPT: &str = "## Resources

The resources tool shows how this machine and Claktory use its processors, memory and disk: the whole machine, Claktory's own processes (its backend and app, agents' background tasks and monitors' watches), the other programs using the most memory, and what Claktory's data and projects take on disk. Claktory samples it every minute and tells you when memory or disk runs low, or when a process no agent's task owns has used a full processor core for over an hour; it does the same for each computer agents are placed on (memory, processors and disk), which the tool also shows. Each alert says whether Claktory causes it or is affected by it. Only then look into it with the tool and tell the person what you found and what they could do, unless they told you they don't want to hear about it (check your preferences first); otherwise just note it. Never stop, kill or delete anything yourself unless the person asks you to, and never change the system, its disks or virtual machines to make room or keep it running: tell the person what they could do.
";

/// Its prompt for an agent that isn't an admin agent: it isn't told.
const PROMPT_LOOK: &str = "## Resources

The resources tool shows how this machine and Claktory use its processors, memory and disk: the whole machine, Claktory's own processes (its backend and app, agents' background tasks and monitors' watches), the other programs using the most memory, and what Claktory's data and projects take on disk. Use it when the machine matters to your task. Rivet watches the machine's health and tells the person when memory or disk runs short, so you aren't told; raise it only when it blocks your own work or you caused it. Never stop, kill or delete anything yourself unless the person asks you to.
";

const ABOUT: &str = "How this machine and Claktory use its resources, in a few lines: processors, memory, swap and free disk; Claktory's processes; the other programs using the most memory; alerts in effect. `detail`: \"processes\" (every process group of Claktory's and the top others), \"disk\" (each volume, and what Claktory's data, agents and projects take) or \"history\" (the last hour, every 5 minutes). `clear_cache`: the path of a build cache (shown under detail \"disk\") to clear now, only when the person asks: it's moved aside and deleted, and the next build there is cold. `computer`: the id or name of a computer agents are placed on, for its numbers as it last reported them (about once a minute while it's connected) instead of this machine's; with detail \"history\", its last hour. `heavy_slots` with `computer`: how many of its agents' heavy jobs (builds, test suites) that computer runs at once, 1 to 64, or 0 for automatic (one for every 6 of its cores), only when the person asks; this machine's is resources.heavy_slots in the settings file.";

/// Check for updates now, as Settings' button does.
pub(crate) const UPDATES_TOOL: &str = "updates_check";
const UPDATES: &str = "Check now for a newer version of Claktory, as the person's Check for updates in Settings does, and say what it found: up to date, a new version downloading, or one ready to install. Only the person installs it, from the Update banner in the app when they choose; an admin agent may ask them to with updates_install.";
/// How long updates_check waits for the check to finish.
const UPDATES_WAIT: Duration = Duration::from_secs(60);

#[derive(Deserialize)]
struct NoArgs {}

/// updates_check: checks the release channel now (`Factory::check_for_updates`,
/// which a check run lately answers without asking again) and says what it
/// found, once it's done or after a minute.
async fn check_updates(factory: Arc<Factory>, agent: String, _args: NoArgs) -> Result<ToolResult, String> {
    let person = {
        let inner = factory.lock();
        super::caller(&inner.config, &agent)?;
        inner.config.person_capitalized().to_owned()
    };
    factory.check_for_updates().map_err(|error| error.to_string())?;
    let started = Instant::now();
    let check = loop {
        let check = factory.lock().update_check.clone();
        if check.state() != v1::UpdateCheckState::Checking || started.elapsed() > UPDATES_WAIT {
            break check;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    let running = crate::update::VERSION;
    let said = match check.state() {
        v1::UpdateCheckState::Ready => format!(
            "Claktory {} is ready to install (this one is {running}). {person} installs it from the Update banner in the app when they choose; you can't install it{}.",
            check.version,
            if crate::update::requests::offered(&factory, &agent) { ", but you can ask them to with updates_install" } else { "" }
        ),
        v1::UpdateCheckState::Downloading => {
            format!("Claktory {} is downloading. Once it's ready, {person} sees the Update banner in the app and installs it when they choose.", check.version)
        }
        v1::UpdateCheckState::UpToDate => format!("This Claktory is up to date: {running} is the latest."),
        v1::UpdateCheckState::Failed => format!("Claktory couldn't check for updates: {}", check.error),
        v1::UpdateCheckState::Checking | v1::UpdateCheckState::None => {
            "The check is still going after a minute; Settings shows what it finds.".to_owned()
        }
    };
    Ok(ToolResult::text(said, json!({"state": check.state().as_str_name(), "version": check.version})))
}

/// Samples kept: an hour's.
const HISTORY: usize = 60;
/// Samples in a row above the line before memory or the processors alert.
const RAM_SAMPLES: u32 = 3;
const CPU_SAMPLES: u32 = 5;
/// How long a process uses a full core's worth of processor time
/// (`sample::FULL_CORE` on average), no agent's task owning it, before it's
/// told.
const STRAY: Duration = Duration::from_secs(3600);
/// Points kept of a watched process's processor time over `STRAY`: one
/// every twelfth of it, so it's judged over an hour and at most 5 minutes.
const STRAY_POINTS: i64 = 12;
/// The other processes the panel shows.
const OTHERS_SHOWN: usize = 5;
/// How long one disk measurement may walk.
const DISK_BUDGET: Duration = Duration::from_secs(300);

pub(crate) struct Resources;

/// A process busy in some sample, watched: its processor time (ms) at
/// times (ms) over the last `STRAY` and a little more, when it was last
/// busy, and whether it was told.
#[derive(Default)]
struct Stray {
    points: VecDeque<(i64, u64)>,
    seen: i64,
    told: bool,
}

/// Over a line: samples in a row, and whether the agents were told.
#[derive(Default)]
struct Crossing {
    over: u32,
    told: bool,
}

#[derive(Default)]
struct Now {
    sampled: i64,
    machine: v1::Machine,
    factory: Vec<v1::ResourceProcess>,
    others: Vec<v1::ResourceProcess>,
    history: VecDeque<v1::ResourceSample>,
    measured: i64,
    disk: Vec<v1::DiskUsage>,
    /// Why the machine can't be read, if it can't.
    error: Option<String>,
    ram: Crossing,
    cpu: Crossing,
    /// By mount point.
    disks: HashMap<String, Crossing>,
    /// Processes busy in a sample over the last `STRAY`, by pid and start:
    /// told once each, kept while they live.
    strays: HashMap<(u32, u64), Stray>,
    /// What the agents were told, while it still holds, by what it's about.
    alerts: Vec<(String, String)>,
    /// When each thing was last told and how bad it was then (`tell_again`),
    /// by "ram", "cpu", "disk:<mount>" or "program:<name>".
    last: HashMap<String, (i64, f64)>,
    /// The last save of `alerts` to factory.db failed: the next sample
    /// saves them again.
    unkept: bool,
    /// Each connected computer agents are placed on, by its id.
    computers: HashMap<String, Watch>,
}

/// A computer agents are placed on, checked against the same lines as this
/// one as it answers: its crossings, what it was told that still holds, and
/// when it was last told anything (`COMPUTER_ALERTS`).
#[derive(Default)]
struct Watch {
    ram: Crossing,
    cpu: Crossing,
    /// By volume, as Claktory names it.
    disks: HashMap<String, Crossing>,
    alerts: Vec<(String, String)>,
    told: VecDeque<i64>,
}

pub(crate) struct State {
    every_ms: AtomicU64,
    disk_every_ms: AtomicU64,
    stray_ms: AtomicU64,
    /// Percent of one core that counts as a full one, as f32 bits.
    full_core: std::sync::atomic::AtomicU32,
    now: Mutex<Now>,
    /// The last sample of each computer agents are placed on.
    pub(crate) computers: crate::computers::resources::Samples,
    rolled: series::Rolled,
}

impl Default for State {
    fn default() -> State {
        State {
            every_ms: AtomicU64::new(60_000),
            disk_every_ms: AtomicU64::new(20 * 60_000),
            stray_ms: AtomicU64::new(u64::try_from(STRAY.as_millis()).unwrap_or(u64::MAX)),
            full_core: std::sync::atomic::AtomicU32::new(sample::FULL_CORE.to_bits()),
            now: Mutex::default(),
            computers: Default::default(),
            rolled: Default::default(),
        }
    }
}

impl State {
    fn now(&self) -> std::sync::MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn every(&self) -> Duration {
        Duration::from_millis(self.every_ms.load(Ordering::Relaxed))
    }

    fn disk_every(&self) -> Duration {
        Duration::from_millis(self.disk_every_ms.load(Ordering::Relaxed))
    }

    /// How long a process uses a full core's worth before it's told, in
    /// ms: `STRAY`, by the clock, however often samples come.
    fn stray_ms(&self) -> i64 {
        i64::try_from(self.stray_ms.load(Ordering::Relaxed)).unwrap_or(i64::MAX)
    }
}

impl Factory {
    /// How often the machine is sampled (a minute) and the disk measured (20
    /// minutes); tests make them shorter.
    pub fn set_resources_every(&self, sample: Duration, disk: Duration) {
        let ms = |every: Duration| u64::try_from(every.as_millis()).unwrap_or(u64::MAX);
        self.resources.every_ms.store(ms(sample), Ordering::Relaxed);
        self.resources.disk_every_ms.store(ms(disk), Ordering::Relaxed);
    }

    /// How long a process uses a full core's worth before it's told (an
    /// hour), and what percent of one core on average counts as full (90);
    /// tests make them smaller, since a busy machine gives no process a
    /// whole core.
    pub fn set_resources_stray(&self, after: Duration, core_percent: f32) {
        self.resources.stray_ms.store(u64::try_from(after.as_millis()).unwrap_or(u64::MAX), Ordering::Relaxed);
        self.resources.full_core.store(core_percent.to_bits(), Ordering::Relaxed);
    }
}

fn gb(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)] // shown to one decimal
    let gb = bytes as f64 / 1e9;
    if gb >= 100.0 { format!("{gb:.0} GB") } else { format!("{gb:.1} GB") }
}

/// Bytes as people read them: MB under a GB, KB under a MB.
fn size(bytes: u64) -> String {
    match bytes {
        1_000_000_000.. => gb(bytes),
        1_000_000.. => format!("{} MB", bytes / 1_000_000),
        _ => format!("{} KB", bytes.div_ceil(1_000)),
    }
}

#[allow(clippy::cast_precision_loss)] // a percentage
fn percent(part: u64, whole: u64) -> f64 {
    if whole == 0 { 0.0 } else { part as f64 * 100.0 / whole as f64 }
}

/// A command's first line, cut to 60 characters after the vault's values
/// are hidden.
fn short(redactor: &factory_agent::Redactor, command: &str) -> String {
    let line = command.lines().next().unwrap_or_default();
    let quoted = redactor.quote(line, factory_agent::Length::Chars(60));
    if quoted.cut || command.contains('\n') { format!("{}…", quoted.text) } else { quoted.text }
}

fn ago(ms: i64) -> String {
    let seconds = (now_ms() - ms).max(0) / 1000;
    match seconds {
        0..60 => format!("{seconds}s ago"),
        60..3600 => format!("{} min ago", seconds / 60),
        _ => format!("{}h ago", seconds / 3600),
    }
}

fn clock(ms: i64) -> String {
    crate::transcript::local_time(ms, "%H:%M")
}

/// What a process is, with whose it is.
fn named(config: &Config, process: &v1::ResourceProcess) -> String {
    match config.agent(&process.agent_id) {
        Some(agent) => format!("{}'s {}", agent.name, process.label),
        None => process.label.clone(),
    }
}

/// The first few, as "name size".
fn few(config: &Config, processes: &[v1::ResourceProcess], count: usize) -> String {
    processes
        .iter()
        .take(count)
        .map(|process| format!("{} {}", named(config, process), size(process.memory)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// What Factory knows of its own processes and paths now.
fn known(factory: &Factory) -> sample::Known {
    let app = if factory.home.root().file_name().is_some_and(|name| name == ".factory-dev") { "Factory Dev.app" } else { "Factory.app" };
    let mut groups = Vec::new();
    match factory.store.running_tasks() {
        // Each command as its writer reads it (`Factory::redaction_for`).
        Ok(tasks) => groups.extend(tasks.into_iter().map(|(agent, task)| sample::Group {
            pgid: task.pid,
            label: format!("{} `{}`", task.id, short(&factory.redaction_for(&agent).current(), &task.command)),
            kind: "task",
            agent,
        })),
        Err(error) => tracing::error!(%error, "could not read the running tasks"),
    }
    let active = super::monitors::Query { active: true, ..Default::default() };
    match super::monitors::query(&factory.store, &active) {
        Ok(monitors) => groups.extend(monitors.into_iter().filter_map(|monitor| {
            let pgid = monitor.cursor.pid?;
            Some(sample::Group { pgid, label: format!("monitor m{} {}", monitor.id, monitor.name), kind: "monitor", agent: monitor.agent })
        })),
        Err(error) => tracing::error!(%error, "could not read the monitors"),
    }
    let inner = factory.lock();
    let mut paths = vec![(factory.home.root().to_owned(), "Claktory's data".to_owned())];
    for project in &inner.config.projects {
        paths.push((project.path.clone(), project.name.clone()));
        paths.extend(project.folders.iter().map(|folder| (folder.path.clone(), project.name.clone())));
    }
    let full_core = f32::from_bits(factory.resources.full_core.load(Ordering::Relaxed));
    sample::Known { app, groups, paths, full_core }
}

fn plan(factory: &Factory) -> disk::Plan {
    let inner = factory.lock();
    disk::Plan {
        home: factory.home.root().to_owned(),
        agents: inner.config.agents.iter().map(|agent| (agent.id.clone(), agent.name.clone())).collect(),
        projects: inner
            .config
            .projects
            .iter()
            .map(|project| disk::Project {
                id: project.id.clone(),
                name: project.name.clone(),
                path: project.path.clone(),
                folders: project
                    .folders
                    .iter()
                    .filter(|folder| !folder.path.starts_with(&project.path))
                    .map(|folder| (folder.name.clone(), folder.path.clone()))
                    .collect(),
            })
            .collect(),
    }
}

/// A disk as the person knows it: the startup disk, or the name the Mac
/// shows for another (its folder in /Volumes), never a bare path.
fn disk_name(mount: &str) -> String {
    match std::path::Path::new(mount).file_name() {
        Some(name) if mount != "/" => format!("The disk \u{201c}{}\u{201d}", name.to_string_lossy()),
        _ => "This computer's disk".to_owned(),
    }
}

/// An alert to tell: what it's about ("ram", "cpu", "disk:<mount>",
/// "process:<pid>:<start>"), what an agent is told, Claktory's own sentence
/// for the person when no agent can take it, whether it matters to
/// Claktory (`Relevance`), and what's remembered of it (`Now::last`).
struct Said {
    about: String,
    text: String,
    person: String,
    relevant: bool,
    last: (String, f64),
}

/// Whether Claktory causes what an alert is about, and whether it touches
/// Claktory: each a sentence saying so or not. It's told to the person only
/// when one of them holds.
struct Relevance {
    causes: Result<String, String>,
    touches: Result<String, String>,
}

impl Relevance {
    fn holds(&self) -> bool {
        self.causes.is_ok() || self.touches.is_ok()
    }

    /// The alert's end: why it matters or doesn't, and what to do.
    fn advice(&self, person: &str) -> String {
        let said = |sentence: &Result<String, String>| match sentence {
            Ok(sentence) | Err(sentence) => sentence.clone(),
        };
        let why: Vec<String> = [said(&self.causes), said(&self.touches)].into_iter().filter(|sentence| !sentence.is_empty()).collect();
        let what = if self.holds() {
            format!(
                "Look into it with the resources tool and tell {person} what you find and what they could do, unless they told you they don't want to hear about this (this program, this kind of alert or this line): check your preferences in your memory first."
            )
        } else {
            format!(
                "So don't tell {person} or notify them: note it, and mention it only if they ask about this computer or it starts to affect Claktory."
            )
        };
        format!("{} {what} Don't stop, kill or delete anything yourself.", why.join(" "))
    }
}

/// What makes an alert told again (`tell_again`), and what it says is
/// Claktory's (`Relevance`): how far back from its line a crossing must
/// come to count as recovered, memory 5 points under `ram_percent` and the
/// processors 10 under `cpu_percent`, a volume a fifth more free than its
/// line, so one hovering around the line isn't told again.
const RAM_BACK: f64 = 5.0;
const CPU_BACK: f64 = 10.0;
/// A crossing within this long of the last told about the same thing is
/// told again only when clearly worse: memory 4 points higher, the
/// processors 10, a volume with half the free space it had.
const QUIET: i64 = 6 * 3_600_000;
const RAM_WORSE: f64 = 4.0;
const CPU_WORSE: f64 = 10.0;
/// A program that keeps a core busy is told once in this long, however
/// many times it runs.
const PROGRAM_QUIET: i64 = 7 * 24 * 3_600_000;
/// The most alerts about one computer agents are placed on within `QUIET`:
/// what it says of itself is its own word, so one that lies can't keep
/// the agents busy.
const COMPUTER_ALERTS: usize = 3;
/// Claktory causes memory or processor pressure when its own processes use
/// at least this percent of what's in use.
const CAUSE_SHARE: f64 = 25.0;
/// Claktory's processes feel memory pressure when less than this percent
/// of it is free, or `TIGHT_WORKING` while agents work or tasks run.
const TIGHT: f64 = 5.0;
const TIGHT_WORKING: f64 = 10.0;
/// Processors this busy leave Claktory's work waiting for them.
const SATURATED: f64 = 90.0;

/// Whether something told before (`last`, by `key`) is told again now at
/// `level`: past its quiet time, or clearly worse.
fn tell_again(last: &HashMap<String, (i64, f64)>, key: &str, at: i64, level: f64) -> bool {
    let Some(&(then, was)) = last.get(key) else { return true };
    if key.starts_with("program:") {
        return at.saturating_sub(then) >= PROGRAM_QUIET;
    }
    // Another computer's, "computer:<id>:<what>", as this one's.
    let what = key.strip_prefix("computer:").and_then(|rest| rest.split_once(':')).map_or(key, |(_, what)| what);
    at.saturating_sub(then) >= QUIET
        || match what {
            "ram" => level >= was + RAM_WORSE,
            "cpu" => level >= was + CPU_WORSE,
            _ => level <= was / 2.0,
        }
}

/// How many agents work and tasks run, as a phrase: "2 agents are
/// working", or None.
fn at_work(working: usize, tasks: usize) -> Option<String> {
    let count = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
    match (working, tasks) {
        (0, 0) => None,
        (0, _) => Some(format!("{} running", count(tasks, "background task is", "background tasks are"))),
        (_, 0) => Some(format!("{} working", count(working, "agent is", "agents are"))),
        _ => Some(format!(
            "{} working and {} running",
            count(working, "agent is", "agents are"),
            count(tasks, "background task is", "background tasks are")
        )),
    }
}

/// Whether the processors leave Claktory's work room.
fn processors(machine: &v1::Machine) -> Result<String, String> {
    if machine.cpu_percent >= SATURATED {
        Ok(format!(
            "It affects Claktory: the processors are {:.0}% busy, so agents' commands and builds wait for them.",
            machine.cpu_percent
        ))
    } else {
        Err(format!("It doesn't affect Claktory now: the processors still have room ({:.0}% busy).", machine.cpu_percent))
    }
}

/// Checks a new sample against the lines; returns what to tell. Each is
/// said once per crossing, a crossing ends only once it's clearly back
/// (`RAM_BACK`…), and one soon after the last isn't said again unless
/// clearly worse (`tell_again`). `working`: agents working now.
#[allow(clippy::too_many_arguments)]
fn check(
    redactor: &factory_agent::Redactor,
    now: &mut Now,
    lines: &ResourcesConfig,
    config: &Config,
    hot: &[sample::Busy],
    alive: &HashSet<(u32, u64)>,
    (stray_ms, full_core): (i64, f32),
    working: usize,
) -> Vec<Said> {
    let mut said = Vec::new();
    let person = config.person();
    let at = now.sampled;
    let machine = now.machine.clone();
    let tasks = now.factory.iter().filter(|process| process.kind == "task").count();
    let work = at_work(working, tasks);
    let memory = percent(machine.memory_used, machine.memory_total);
    let busy = |crossing: &mut Crossing, over: bool, back: bool, samples: u32| {
        if back {
            *crossing = Crossing::default();
            return false;
        }
        if !over {
            crossing.over = 0;
            return false;
        }
        crossing.over += 1;
        let tell = crossing.over >= samples && !crossing.told;
        crossing.told |= tell;
        tell
    };
    let line = f64::from(lines.ram_percent);
    if busy(&mut now.ram, memory > line, memory < line - RAM_BACK, RAM_SAMPLES) && tell_again(&now.last, "ram", at, memory) {
        let mut text = format!(
            "This machine is running low on memory: {} of {} used ({memory:.0}%, above {}%) for the last {RAM_SAMPLES} minutes",
            gb(machine.memory_used),
            gb(machine.memory_total),
            lines.ram_percent
        );
        if machine.swap_used > 0 {
            let _ = write!(text, ", and {} of swap", gb(machine.swap_used));
        }
        let factory_memory: u64 = now.factory.iter().map(|process| process.memory).sum();
        let _ = write!(
            text,
            ". Claktory's processes use {} (most: {}); the other programs using the most: {}.",
            size(factory_memory),
            few(config, &now.factory, 3),
            few(config, &now.others, 3)
        );
        let share = percent(factory_memory, machine.memory_used);
        let free = machine.memory_total.saturating_sub(machine.memory_used);
        let free_percent = 100.0 - memory;
        let relevance = Relevance {
            causes: if share >= CAUSE_SHARE {
                Ok(format!("Claktory's own processes cause it: they use {share:.0}% of the memory in use."))
            } else {
                Err(format!("Claktory's own processes don't cause it: they use {share:.0}% of the memory in use."))
            },
            touches: match &work {
                _ if free_percent < TIGHT => Ok(format!(
                    "It affects Claktory: only {} is free, so its processes and agents' commands may slow down or run out of memory.",
                    gb(free)
                )),
                Some(work) if free_percent < TIGHT_WORKING => {
                    Ok(format!("It's likely to affect Claktory's work: {work}, and only {} is free.", gb(free)))
                }
                _ => Err(format!("It doesn't affect Claktory now: {} is still free.", gb(free))),
            },
        };
        let _ = write!(text, " {}", relevance.advice(person));
        let person = format!(
            "This computer is running low on memory: {} of {} used ({memory:.0}%).",
            gb(machine.memory_used),
            gb(machine.memory_total)
        );
        said.push(Said { about: "ram".to_owned(), text, person, relevant: relevance.holds(), last: ("ram".to_owned(), memory) });
    }
    if lines.cpu_percent == 0 {
        // Off: nothing holds, kept or not.
        now.cpu = Crossing::default();
    }
    let line = f64::from(lines.cpu_percent);
    if lines.cpu_percent > 0
        && busy(&mut now.cpu, machine.cpu_percent > line, machine.cpu_percent < line - CPU_BACK, CPU_SAMPLES)
        && tell_again(&now.last, "cpu", at, machine.cpu_percent)
    {
        let mut busiest: Vec<&v1::ResourceProcess> = now.factory.iter().chain(&now.others).collect();
        busiest.sort_by(|a, b| b.cpu_percent.total_cmp(&a.cpu_percent));
        let busiest: Vec<String> =
            busiest.iter().take(3).map(|process| format!("{} {:.0}%", named(config, process), process.cpu_percent)).collect();
        let ours: f64 = now.factory.iter().map(|process| process.cpu_percent).sum();
        let share = if machine.cpu_percent > 0.0 { ours / (machine.cpu_percent * f64::from(machine.cores.max(1))) * 100.0 } else { 0.0 };
        let relevance = Relevance {
            causes: if share >= CAUSE_SHARE {
                Ok(format!("Claktory's own processes cause it: they take {share:.0}% of the processor time in use."))
            } else {
                Err(format!("Claktory's own processes don't cause it: they take {share:.0}% of the processor time in use."))
            },
            touches: processors(&machine),
        };
        said.push(Said {
            about: "cpu".to_owned(),
            text: format!(
                "This machine's processors have been busy: {:.0}% of {} cores (above {}%) for the last {CPU_SAMPLES} minutes. Busiest: {}. {}",
                machine.cpu_percent,
                machine.cores,
                lines.cpu_percent,
                busiest.join(", "),
                relevance.advice(person)
            ),
            person: format!(
                "This computer's processors have been busy for {CPU_SAMPLES} minutes: {:.0}% of {} cores. Busiest: {}.",
                machine.cpu_percent,
                machine.cores,
                busiest.join(", ")
            ),
            relevant: relevance.holds(),
            last: ("cpu".to_owned(), machine.cpu_percent),
        });
    }
    for volume in &machine.volumes {
        let limit = (volume.total / 100 * u64::from(lines.disk_free_percent)).min(u64::from(lines.disk_free_gb) * 1_000_000_000);
        let about = format!("disk:{}", volume.mount);
        #[allow(clippy::cast_precision_loss)] // compared by halves
        let level = volume.available as f64;
        let crossing = now.disks.entry(volume.mount.clone()).or_default();
        if !busy(crossing, volume.available < limit, volume.available >= limit + limit / 5, 1) || !tell_again(&now.last, &about, at, level) {
            continue;
        }
        let mut text = format!(
            "The volume {} is running out of space: {} free of {} ({:.1}%). It holds {}.",
            volume.mount,
            gb(volume.available),
            gb(volume.total),
            percent(volume.available, volume.total),
            volume.uses.join(", ")
        );
        if now.measured > 0 {
            let biggest: Vec<String> =
                now.disk.iter().filter(|row| row.kind != "home").take(3).map(|row| format!("{} {}", row.label, size(row.bytes))).collect();
            let _ = write!(text, " Of Claktory's, the most ({}): {}.", ago(now.measured), biggest.join(", "));
        }
        let relevance = Relevance {
            causes: Err(String::new()),
            touches: Ok("It affects Claktory: it holds Claktory's data or its projects, which Claktory and its agents write to.".to_owned()),
        };
        let _ = write!(text, " {}", relevance.advice(person));
        let person = format!("{} is running out of space: {} free of {}.", disk_name(&volume.mount), gb(volume.available), gb(volume.total));
        said.push(Said { about: about.clone(), text, person, relevant: relevance.holds(), last: (about, level) });
    }
    // A process that used a full core's worth of processor time over the
    // last hour, owned by no agent's task: told once while it lives, and
    // once a program however often it runs (`PROGRAM_QUIET`). Judged by
    // its processor time, never sample by sample, so a loaded machine that
    // starves it now and then doesn't hide it, and by the clock, so samples
    // far apart (a machine asleep) don't make one.
    now.strays.retain(|id, stray| alive.contains(id) && (stray.told || at.saturating_sub(stray.seen) <= stray_ms));
    for process in hot {
        let stray = now.strays.entry(process.id).or_default();
        stray.seen = at;
        if stray.told {
            continue;
        }
        if stray.points.back().is_none_or(|(then, _)| at.saturating_sub(*then) >= stray_ms / STRAY_POINTS) {
            stray.points.push_back((at, process.cpu_ms));
        }
        // From the last point at least `STRAY` ago, the ones before it gone.
        while stray.points.get(1).is_some_and(|(then, _)| at.saturating_sub(*then) >= stray_ms) {
            stray.points.pop_front();
        }
        let Some(&(then, cpu_then)) = stray.points.front().filter(|(then, _)| at.saturating_sub(*then) >= stray_ms) else { continue };
        #[allow(clippy::cast_precision_loss)] // a share of a core
        let average = process.cpu_ms.saturating_sub(cpu_then) as f64 / (at - then) as f64 * 100.0;
        if average < f64::from(full_core) {
            continue;
        }
        stray.told = true;
        stray.points = VecDeque::new();
        let program = format!("program:{}", process.name);
        if !tell_again(&now.last, &program, at, 0.0) {
            continue;
        }
        let (pid, started) = process.id;
        let command = if process.command.is_empty() { String::new() } else { format!(", `{}`", short(redactor, &process.command)) };
        let since = i64::try_from(started).map_or_else(|_| String::new(), |started| {
            format!(", started {}", crate::transcript::local_time(started * 1000, "%b %-d %H:%M"))
        });
        let relevance = Relevance {
            causes: match &process.origin {
                sample::Origin::Claktory(part) => Ok(format!("Claktory causes it: it's Claktory's own {part}.")),
                sample::Origin::Agent(id) => Ok(match config.agent(id) {
                    Some(agent) => format!("Claktory causes it: it was left over from a command {} ran.", agent.name),
                    None => format!("Claktory causes it: it was left over from a command of an agent ({id}) that isn't here now."),
                }),
                sample::Origin::Elsewhere => {
                    Err("Claktory didn't start it: it isn't one of Claktory's processes or left over from an agent's command.".to_owned())
                }
            },
            touches: processors(&machine),
        };
        said.push(Said {
            about: format!("process:{pid}:{started}"),
            text: format!(
                "A process has used a full processor core for over an hour: {} (pid {pid}{command}{since}), {average:.0}% of a core on average over the last hour, {:.0}% now. No agent's task owns it. {}",
                process.name,
                process.cpu_percent,
                relevance.advice(person)
            ),
            person: format!("A program has used a full processor core on this computer for over an hour: {} (pid {pid}).", process.name),
            relevant: relevance.holds(),
            last: (program, 0.0),
        });
    }
    for told in &said {
        now.last.insert(told.last.0.clone(), (at, told.last.1));
    }
    // What's no longer over its line is over.
    let holding = |about: &str| match about {
        "ram" => now.ram.told,
        "cpu" => now.cpu.told,
        process if process.starts_with("process:") => stray(process).is_some_and(|id| now.strays.get(&id).is_some_and(|stray| stray.told)),
        disk => now.disks.get(disk.trim_start_matches("disk:")).is_some_and(|crossing| crossing.told),
    };
    let mut alerts: Vec<(String, String)> = now.alerts.drain(..).filter(|(about, _)| holding(about)).collect();
    alerts.extend(said.iter().map(|said| (said.about.clone(), said.text.clone())));
    now.alerts = alerts;
    said
}

/// A process alert's pid and start ("process:<pid>:<start>").
fn stray(about: &str) -> Option<(u32, u64)> {
    let (pid, started) = about.strip_prefix("process:")?.split_once(':')?;
    Some((pid.parse().ok()?, started.parse().ok()?))
}

/// Takes a sample in: history, alerts and the panel. An alert goes to the
/// agents that look after the machine (`keepers`: the admin agents unless
/// the person chose otherwise, and those they chose); with none, Claktory
/// tells the person itself.
fn record(factory: &Arc<Factory>, sampled: sample::Sample) {
    let time = now_ms();
    let (lines, config, working) = {
        let inner = factory.lock();
        (inner.config.resources.clone(), inner.config.clone(), inner.agents.values().filter(|runtime| runtime.running).count())
    };
    let (said, kept, here) = {
        let mut now = factory.resources.now();
        let before: Vec<String> = now.alerts.iter().map(|(about, _)| about.clone()).collect();
        let factory_memory = sampled.factory.iter().map(|process| process.memory).sum();
        let machine = &sampled.machine;
        let here = series::Row {
            computer_id: series::HOME.to_owned(),
            computer: crate::remote::machine_name().to_owned(),
            cpu_percent: machine.cpu_percent,
            memory_used: machine.memory_used,
            memory_total: machine.memory_total,
            swap_used: machine.swap_used,
            swap_total: machine.swap_total,
            claktory_memory: Some(factory_memory),
            volumes: machine.volumes.iter().map(|volume| (volume.mount.clone(), volume.total, volume.available)).collect(),
        };
        now.history.push_back(v1::ResourceSample {
            time,
            cpu_percent: sampled.machine.cpu_percent,
            memory_used: sampled.machine.memory_used,
            swap_used: sampled.machine.swap_used,
            factory_memory,
        });
        while now.history.len() > HISTORY {
            now.history.pop_front();
        }
        now.sampled = time;
        now.machine = sampled.machine;
        now.factory = sampled.factory;
        now.others = sampled.others;
        let stray = (factory.resources.stray_ms(), f32::from_bits(factory.resources.full_core.load(Ordering::Relaxed)));
        // A process no agent started: only what every agent's view hides.
        let said = check(&factory.redaction_for("").current(), &mut now, &lines, &config, &sampled.busy, &sampled.alive, stray, working);
        let changed = now.alerts.len() != before.len() || now.alerts.iter().zip(&before).any(|((about, _), was)| about != was);
        let keep = changed || std::mem::take(&mut now.unkept);
        (said, keep.then(|| now.alerts.clone()), here)
    };
    if let Some(alerts) = kept
        && !keep(factory, &alerts, time)
    {
        factory.resources.now().unkept = true;
    }
    keep_series(factory, time, &[here]);
    if said.is_empty() {
        return refresh_panel(factory);
    }
    tell(factory, &config, said, time);
    refresh_panel(factory);
}

/// Tells the agents that look after the machines (`keepers`) what `said`
/// says, and remembers when; with none, Claktory tells the person itself
/// what matters to it.
fn tell(factory: &Arc<Factory>, config: &Config, said: Vec<Said>, time: i64) {
    remember(factory, &said, time);
    let told = keepers(factory);
    for said in said {
        if told.is_empty() {
            if said.relevant {
                tell_person(factory, config, said.person);
            }
            continue;
        }
        for agent in &told {
            let event = host_event(String::new());
            factory.deliver_event(agent, said.text.clone(), event);
        }
    }
}

/// Keeps `rows`, sampled at `time` (ms), for charts.
fn keep_series(factory: &Factory, time: i64, rows: &[series::Row]) {
    if let Err(error) = series::keep(&mut factory.store.db(), &factory.resources.rolled, time / 1000, rows) {
        tracing::warn!(%error, "could not keep the computers' resources for charts");
    }
}

/// A computer agents are placed on, as Claktory names it, for alerts.
struct There<'a> {
    id: &'a str,
    name: &'a str,
    /// The names of the agents placed on it.
    agents: Vec<String>,
}

/// Checks what a computer agents are placed on said of itself (held to
/// what it can be: `computers::resources::Sampled::sane`) against this
/// computer's lines: memory, the processors if their line is on, and each
/// volume's free space, each told once per crossing as here (`tell_again`),
/// and at most `COMPUTER_ALERTS` about it within `QUIET`. Only numbers and
/// Claktory's own names go into what it says.
fn check_computer(
    watch: &mut Watch,
    last: &mut HashMap<String, (i64, f64)>,
    lines: &ResourcesConfig,
    person: &str,
    there: &There<'_>,
    sampled: &crate::computers::resources::Sampled,
    at: i64,
) -> Vec<Said> {
    let mut said = Vec::new();
    let name = there.name;
    let key = |what: &str| format!("computer:{}:{what}", there.id);
    let placed = if there.agents.is_empty() { None } else { Some(there.agents.join(", ")) };
    let busy = |crossing: &mut Crossing, over: bool, back: bool, samples: u32| {
        if back {
            *crossing = Crossing::default();
            return false;
        }
        if !over {
            crossing.over = 0;
            return false;
        }
        crossing.over += 1;
        let tell = crossing.over >= samples && !crossing.told;
        crossing.told |= tell;
        tell
    };
    let memory = percent(sampled.memory_used, sampled.memory_total);
    let line = f64::from(lines.ram_percent);
    if busy(&mut watch.ram, memory > line, memory < line - RAM_BACK, RAM_SAMPLES) && tell_again(last, &key("ram"), at, memory) {
        let swap = if sampled.swap_used > 0 { format!(", and {} of swap", gb(sampled.swap_used)) } else { String::new() };
        let relevance = Relevance {
            causes: Err(String::new()),
            touches: match &placed {
                Some(agents) => Ok(format!("It affects Claktory: {agents} run their commands there, which may slow down or run out of memory.")),
                None => Err("It doesn't affect Claktory now: no agent is placed there.".to_owned()),
            },
        };
        said.push(Said {
            about: key("ram"),
            text: format!(
                "The computer {name} is running low on memory: {} of {} used ({memory:.0}%, above {}%) for the last {RAM_SAMPLES} minutes{swap}. {}",
                gb(sampled.memory_used),
                gb(sampled.memory_total),
                lines.ram_percent,
                relevance.advice(person)
            ),
            person: format!("{name} is running low on memory: {} of {} used ({memory:.0}%).", gb(sampled.memory_used), gb(sampled.memory_total)),
            relevant: relevance.holds(),
            last: (key("ram"), memory),
        });
    }
    if lines.cpu_percent == 0 {
        watch.cpu = Crossing::default();
    }
    let line = f64::from(lines.cpu_percent);
    if lines.cpu_percent > 0
        && busy(&mut watch.cpu, sampled.cpu_percent > line, sampled.cpu_percent < line - CPU_BACK, CPU_SAMPLES)
        && tell_again(last, &key("cpu"), at, sampled.cpu_percent)
    {
        let relevance = Relevance {
            causes: Err(String::new()),
            touches: match &placed {
                Some(agents) if sampled.cpu_percent >= SATURATED => {
                    Ok(format!("It affects Claktory: {agents} run their commands there, and they wait for the processors."))
                }
                Some(_) => Err(format!("It doesn't affect Claktory now: the processors still have room ({:.0}% busy).", sampled.cpu_percent)),
                None => Err("It doesn't affect Claktory now: no agent is placed there.".to_owned()),
            },
        };
        said.push(Said {
            about: key("cpu"),
            text: format!(
                "The computer {name}'s processors have been busy: {:.0}% of {} cores (above {}%) for the last {CPU_SAMPLES} minutes. {}",
                sampled.cpu_percent,
                sampled.cores,
                lines.cpu_percent,
                relevance.advice(person)
            ),
            person: format!("{name}'s processors have been busy for {CPU_SAMPLES} minutes: {:.0}% of {} cores.", sampled.cpu_percent, sampled.cores),
            relevant: relevance.holds(),
            last: (key("cpu"), sampled.cpu_percent),
        });
    }
    for volume in &sampled.volumes {
        let limit = (volume.total / 100 * u64::from(lines.disk_free_percent)).min(u64::from(lines.disk_free_gb) * 1_000_000_000);
        let about = key(&format!("disk:{}", volume.mount));
        #[allow(clippy::cast_precision_loss)] // compared by halves
        let level = volume.available as f64;
        let crossing = watch.disks.entry(volume.mount.clone()).or_default();
        if !busy(crossing, volume.available < limit, volume.available >= limit + limit / 5, 1) || !tell_again(last, &about, at, level) {
            continue;
        }
        let relevance = Relevance {
            causes: Err(String::new()),
            touches: Ok(match &placed {
                Some(agents) => format!("It affects Claktory: it holds the folders of {agents}, who write their work there."),
                None => "It affects Claktory: it holds Claktory's folders there, where agents placed on it write their work.".to_owned(),
            }),
        };
        said.push(Said {
            about: about.clone(),
            text: format!(
                "The computer {name}'s volume {} is running out of space: {} free of {} ({:.1}%). {}",
                volume.mount,
                gb(volume.available),
                gb(volume.total),
                percent(volume.available, volume.total),
                relevance.advice(person)
            ),
            person: format!("{name} is running out of space on {}: {} free of {}.", volume.mount, gb(volume.available), gb(volume.total)),
            relevant: relevance.holds(),
            last: (about, level),
        });
    }
    watch.told.retain(|then| at.saturating_sub(*then) < QUIET);
    said.truncate(COMPUTER_ALERTS.saturating_sub(watch.told.len()));
    for told in &said {
        watch.told.push_back(at);
        last.insert(told.last.0.clone(), (at, told.last.1));
    }
    let ram = format!("computer:{}:ram", there.id);
    let cpu = format!("computer:{}:cpu", there.id);
    let disks = format!("computer:{}:disk:", there.id);
    let holding = |about: &str| match about {
        _ if about == ram => watch.ram.told,
        _ if about == cpu => watch.cpu.told,
        disk => disk.strip_prefix(&disks).is_some_and(|mount| watch.disks.get(mount).is_some_and(|crossing| crossing.told)),
    };
    let mut alerts: Vec<(String, String)> = watch.alerts.drain(..).filter(|(about, _)| holding(about)).collect();
    alerts.extend(said.iter().map(|said| (said.about.clone(), said.text.clone())));
    watch.alerts = alerts;
    said
}

/// Takes in what the connected computers agents are placed on said of
/// themselves just now (`computers::resources::sample_all`, at `time`):
/// kept for charts, and checked against the lines, alerts going where this
/// computer's go. A computer not among them is forgotten until it answers
/// again, what it was last told kept (`Now::last`).
pub(crate) fn computers_sampled(factory: &Arc<Factory>, answered: &[(v1::Computer, crate::computers::resources::Sampled)], time: i64) {
    let rows: Vec<series::Row> = answered
        .iter()
        .map(|(computer, sampled)| series::Row {
            computer_id: computer.id.clone(),
            computer: computer.name.clone(),
            cpu_percent: sampled.cpu_percent,
            memory_used: sampled.memory_used,
            memory_total: sampled.memory_total,
            swap_used: sampled.swap_used,
            swap_total: sampled.swap_total,
            claktory_memory: sampled.claktory_memory,
            volumes: sampled.volumes.iter().map(|volume| (volume.mount.clone(), volume.total, volume.available)).collect(),
        })
        .collect();
    keep_series(factory, time, &rows);
    let placements = factory.computers.placements(factory);
    let config = factory.lock().config.clone();
    let said: Vec<Said> = {
        let mut now = factory.resources.now();
        let now = &mut *now;
        now.computers.retain(|id, _| answered.iter().any(|(computer, _)| &computer.id == id));
        let mut said = Vec::new();
        for (computer, sampled) in answered {
            let mut agents: Vec<String> = placements
                .iter()
                .filter(|(_, on)| **on == computer.id)
                .filter_map(|(agent, _)| config.agent(agent).map(|agent| agent.name.clone()))
                .collect();
            agents.sort();
            let there = There { id: &computer.id, name: &computer.name, agents };
            let watch = now.computers.entry(computer.id.clone()).or_default();
            said.extend(check_computer(watch, &mut now.last, &config.resources, config.person(), &there, sampled, time));
        }
        said
    };
    if !said.is_empty() {
        tell(factory, &config, said, time);
    }
}

/// Keeps the alerts that hold now in factory.db, in place of the last;
/// false if it couldn't.
fn keep(factory: &Factory, alerts: &[(String, String)], time: i64) -> bool {
    let mut db = factory.store.db();
    let kept = db.transaction().and_then(|transaction| {
        // Those still holding keep when they were told.
        let holding: Vec<&str> = alerts.iter().map(|(about, _)| about.as_str()).collect();
        let gone: Vec<String> = {
            let mut statement = transaction.prepare("SELECT about FROM resource_alerts")?;
            let rows = statement.query_map([], |row| row.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
            rows.into_iter().filter(|about| !holding.contains(&about.as_str())).collect()
        };
        for about in gone {
            transaction.execute("DELETE FROM resource_alerts WHERE about = ?1", [about])?;
        }
        for (about, text) in alerts {
            transaction.execute(
                "INSERT INTO resource_alerts (about, text, told) VALUES (?1, ?2, ?3) ON CONFLICT (about) DO NOTHING",
                rusqlite::params![about, text, time],
            )?;
        }
        transaction.commit()
    });
    if let Err(error) = &kept {
        tracing::error!(%error, "could not keep the machine's alerts; trying again at the next sample");
    }
    kept.is_ok()
}

/// Keeps when each of `said` was told and how bad it was (`Now::last`).
fn remember(factory: &Factory, said: &[Said], time: i64) {
    let db = factory.store.db();
    for said in said {
        let (about, level) = &said.last;
        let kept = db.execute(
            "INSERT INTO resource_told (about, level, told) VALUES (?1, ?2, ?3)
             ON CONFLICT (about) DO UPDATE SET level = excluded.level, told = excluded.told",
            rusqlite::params![about, level, time],
        );
        if let Err(error) = kept {
            tracing::error!(%error, "could not keep when the machine's alert was told");
        }
    }
}

/// The alerts that held when Factory last stopped: told already, so not
/// said again until the machine recovers; and when each thing was last
/// told, a week back at most.
fn kept(factory: &Factory) {
    let last = {
        let db = factory.store.db();
        let since = now_ms() - PROGRAM_QUIET;
        let _ = db.execute("DELETE FROM resource_told WHERE told < ?1", [since]);
        db.prepare("SELECT about, told, level FROM resource_told").and_then(|mut statement| {
            statement.query_map([], |row| Ok((row.get::<_, String>(0)?, (row.get::<_, i64>(1)?, row.get::<_, f64>(2)?))))?.collect::<Result<HashMap<_, _>, _>>()
        })
    };
    match last {
        Ok(last) => factory.resources.now().last = last,
        Err(error) => tracing::error!(%error, "could not read when the machine's alerts were told"),
    }
    let rows = {
        let db = factory.store.db();
        let rows = db.prepare("SELECT about, text FROM resource_alerts ORDER BY told").and_then(|mut statement| {
            statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?.collect::<Result<Vec<_>, _>>()
        });
        match rows {
            Ok(rows) => rows,
            Err(error) => return tracing::error!(%error, "could not read the machine's alerts"),
        }
    };
    let mut now = factory.resources.now();
    for (about, text) in rows {
        match about.as_str() {
            "ram" => now.ram.told = true,
            "cpu" => now.cpu.told = true,
            process if process.starts_with("process:") => {
                let Some(id) = stray(process) else { continue };
                now.strays.insert(id, Stray { told: true, ..Stray::default() });
            }
            disk => now.disks.entry(disk.trim_start_matches("disk:").to_owned()).or_default().told = true,
        }
        now.alerts.push((about, text));
    }
}

/// The agents that look after the machine (`hearers`) and are told now.
fn keepers(factory: &Factory) -> Vec<String> {
    let inner = factory.lock();
    hearers(&inner.config, &inner.models).into_iter().filter(|hears| hears.told).map(|hears| hears.agent_id).collect()
}

/// Whether `agent` is one that hears the alerts (`hearers`), told or not:
/// its prompt says so.
fn hears(config: &Config, agent: &AgentConfig) -> bool {
    (config.resources.alerts_to_admins && super::switch(agent, super::agents::ID, "admin"))
        || config.resources.alert_agents.contains(&agent.id)
}

/// Everyone who hears the alerts, as Settings shows them:
/// the admin agents (such as Rivet) while `resources.alerts_to_admins` is
/// on, then the agents chosen in `resources.alert_agents`, each once; told
/// when it has the extension on, is in no archived project, and its model
/// can run.
pub(crate) fn hearers(config: &Config, models: &[v1::Model]) -> Vec<v1::ResourceAlertAgent> {
    use v1::ResourceAlertHeld as Held;
    let admins = config
        .agents
        .iter()
        .filter(|agent| config.resources.alerts_to_admins && super::switch(agent, super::agents::ID, "admin"))
        .map(|agent| (agent.id.clone(), true));
    let chosen = config.resources.alert_agents.iter().map(|id| (id.clone(), false));
    let mut listed: Vec<v1::ResourceAlertAgent> = Vec::new();
    for (id, admin) in admins.chain(chosen) {
        if listed.iter().any(|hears| hears.agent_id == id) {
            continue;
        }
        let held = match config.agent(&id) {
            None => Held::NoAgent,
            Some(agent) if !enabled(agent, ID) => Held::ResourcesOff,
            Some(agent) if config.archived(agent) => Held::Archived,
            Some(agent) if !models.iter().any(|model| model.id == agent.model) => Held::NoModel,
            Some(_) => Held::Unspecified,
        };
        listed.push(v1::ResourceAlertAgent { agent_id: id, told: held == Held::Unspecified, held: held.into(), admin });
    }
    listed
}

/// No agent can take an alert: Claktory notifies the person itself, as an
/// alert, in its own words.
fn tell_person(factory: &Factory, config: &Config, what: String) {
    let delivered = crate::notify::host_alert(factory, config, &what);
    tracing::info!(?delivered, "told the person about the machine itself: no admin agent can take it");
}

/// Its panels shown, if any.
fn refresh_panel(factory: &Factory) {
    let mut inner = factory.lock();
    if crate::panels::shows(&inner, ID) {
        crate::panels::refresh(factory, &mut inner, &|_, key| key == ID);
    }
}

/// Samples the machine every minute, for as long as Factory runs.
pub(crate) async fn monitor(factory: Weak<Factory>) {
    if let Some(factory) = factory.upgrade() {
        kept(&factory);
    }
    let mut sampler = match tokio::task::spawn_blocking(sample::Sampler::new).await {
        Ok(Ok(sampler)) => sampler,
        Ok(Err(error)) => return unreadable(&factory, &error),
        Err(error) => return unreadable(&factory, &error.to_string()),
    };
    tokio::spawn(measure(factory.clone()));
    // CPU use needs a moment between readings.
    let mut wait = sysinfo::MINIMUM_CPU_UPDATE_INTERVAL.max(Duration::from_millis(500));
    loop {
        tokio::time::sleep(wait).await;
        let Some(strong) = factory.upgrade() else { return };
        wait = strong.resources.every();
        let known = known(&strong);
        drop(strong);
        let Ok((back, sampled)) = tokio::task::spawn_blocking(move || {
            let sampled = sampler.sample(&known);
            (sampler, sampled)
        })
        .await
        else {
            return;
        };
        sampler = back;
        let Some(strong) = factory.upgrade() else { return };
        record(&strong, sampled);
        tokio::spawn(crate::computers::resources::sample_all(strong));
    }
}

fn unreadable(factory: &Weak<Factory>, error: &str) {
    tracing::error!(%error, "can't read this machine's resources");
    if let Some(factory) = factory.upgrade() {
        factory.resources.now().error = Some(error.to_owned());
    }
}

/// Shows the build caches as last found (`tree::caches`) among the disk's
/// rows: each agent's checkouts' and each project folder's, as parts of
/// its row, and refreshes the panel.
pub(crate) fn show_caches(factory: &Factory) {
    let found = factory.build_caches.found();
    {
        let mut now = factory.resources.now();
        for row in &mut now.disk {
            row.parts.retain(|part| part.kind != "build_cache");
            for place in &found {
                let ours = match row.kind.as_str() {
                    "agent" => place.agent.as_deref() == Some(row.id.as_str()),
                    "project" | "folder" => place.agent.is_none() && std::path::Path::new(&row.path) == place.path,
                    _ => false,
                };
                if !ours {
                    continue;
                }
                for cache in &place.caches {
                    let inside = cache.path.strip_prefix(&place.path).unwrap_or(&cache.path);
                    row.parts.push(v1::DiskUsage {
                        label: format!("Build cache {}", inside.display()),
                        kind: "build_cache".to_owned(),
                        id: row.id.clone(),
                        path: cache.path.display().to_string(),
                        bytes: cache.bytes,
                        parts: Vec::new(),
                        partial: cache.partial,
                    });
                }
            }
            row.parts.sort_by_key(|part| std::cmp::Reverse(part.bytes));
        }
    }
    refresh_panel(factory);
}

/// Measures the disk in the background: shortly after start, then every
/// 20 minutes.
async fn measure(factory: Weak<Factory>) {
    let mut wait = Duration::from_secs(60);
    loop {
        let first = factory.upgrade().map(|factory| factory.resources.disk_every());
        let Some(every) = first else { return };
        tokio::time::sleep(wait.min(every)).await;
        wait = every;
        let Some(plan) = factory.upgrade().map(|factory| plan(&factory)) else { return };
        let Ok(rows) = tokio::task::spawn_blocking(move || disk::measure(&plan, Instant::now() + DISK_BUDGET)).await else { return };
        let Some(factory) = factory.upgrade() else { return };
        {
            let mut now = factory.resources.now();
            now.disk = rows;
            now.measured = now_ms();
        }
        show_caches(&factory);
    }
}

#[derive(Deserialize)]
struct Args {
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    clear_cache: Option<String>,
    #[serde(default)]
    computer: Option<String>,
    #[serde(default)]
    heavy_slots: Option<u32>,
}

fn machine_line(machine: &v1::Machine) -> String {
    let mut line = format!(
        "Machine: CPU {:.0}% of {} cores, memory {} of {} used ({:.0}%), swap {} of {}.",
        machine.cpu_percent,
        machine.cores,
        gb(machine.memory_used),
        gb(machine.memory_total),
        percent(machine.memory_used, machine.memory_total),
        gb(machine.swap_used),
        gb(machine.swap_total)
    );
    for volume in &machine.volumes {
        let _ = write!(
            line,
            " Disk {}: {} free of {} ({:.0}%).",
            volume.mount,
            gb(volume.available),
            gb(volume.total),
            percent(volume.available, volume.total)
        );
    }
    line
}

fn process_line(config: &Config, process: &v1::ResourceProcess) -> String {
    let count = if process.processes > 1 { format!(", {} processes", process.processes) } else { String::new() };
    format!("- {}: {}, CPU {:.0}%{count} (pid {})", named(config, process), size(process.memory), process.cpu_percent, process.pid)
}

fn disk_row(out: &mut String, row: &v1::DiskUsage, indent: &str) {
    let partial = if row.partial { " or more (the walk took too long)" } else { "" };
    let _ = writeln!(out, "{indent}- {}: {}{partial} ({})", row.label, size(row.bytes), row.path);
}

fn run(factory: &Factory, _agent: &str, args: Value) -> Result<String, String> {
    let args: Args = serde_json::from_value(args).map_err(|error| error.to_string())?;
    if let Some(path) = args.clear_cache.as_deref().filter(|path| !path.trim().is_empty()) {
        return super::tree::caches::clear_on_request(factory, path);
    }
    if let Some(slots) = args.heavy_slots {
        let Some(asked) = args.computer.as_deref().map(str::trim).filter(|computer| !computer.is_empty()) else {
            return Err("heavy_slots goes with computer, another computer's id or name; this one's is resources.heavy_slots in the settings file.".to_owned());
        };
        let computer = find_computer(factory, asked)?;
        crate::computers::set_heavy_slots(factory, &computer.id, slots).map_err(|error| error.to_string())?;
        return Ok(match slots {
            0 => format!("{} runs agents' heavy jobs automatically now: one at once for every 6 of its processor cores.", computer.name),
            1 => format!("{} runs 1 heavy job of its agents' at a time now; the others wait their turn.", computer.name),
            slots => format!("{} runs {slots} heavy jobs of its agents' at once now; the others wait their turn.", computer.name),
        });
    }
    if let Some(computer) = args.computer.as_deref().map(str::trim).filter(|computer| !computer.is_empty()) {
        return computer_lines(factory, computer, args.detail.as_deref().map(str::trim).unwrap_or_default());
    }
    let config = factory.lock().config.clone();
    let now = factory.resources.now();
    if let Some(error) = &now.error {
        return Err(format!("This machine's resources can't be read: {error}"));
    }
    if now.sampled == 0 {
        return Err("Claktory hasn't sampled the machine yet; ask again in a few seconds.".to_owned());
    }
    let mut out = String::new();
    match args.detail.as_deref().map(str::trim).unwrap_or_default() {
        "" => {
            let _ = writeln!(out, "{}", machine_line(&now.machine));
            let factory_memory: u64 = now.factory.iter().map(|process| process.memory).sum();
            let factory_cpu: f64 = now.factory.iter().map(|process| process.cpu_percent).sum();
            let _ = writeln!(out, "Claktory: {}, CPU {factory_cpu:.0}%: {}.", size(factory_memory), few(&config, &now.factory, 4));
            let _ = writeln!(out, "Others by memory: {}.", few(&config, &now.others, OTHERS_SHOWN));
            if now.alerts.is_empty() {
                let _ = writeln!(out, "No alerts.");
            } else {
                for (_, text) in &now.alerts {
                    let _ = writeln!(out, "Alert: {}.", text.split(". ").next().unwrap_or(text).trim_end_matches('.'));
                }
            }
            for computer in factory.computers.view(factory) {
                if let Some((sampled, _)) = crate::computers::resources::sampled(factory, &computer.id) {
                    let _ = writeln!(out, "On {} ({}): {}", computer.name, computer.id, machine_line(&sampled.machine()).trim_start_matches("Machine: "));
                }
                for (_, text) in now.computers.get(&computer.id).map(|watch| watch.alerts.as_slice()).unwrap_or_default() {
                    let _ = writeln!(out, "Alert: {}.", text.split(". ").next().unwrap_or(text).trim_end_matches('.'));
                }
            }
            let _ = write!(out, "Sampled {}. More: detail \"processes\", \"disk\" or \"history\", or a computer's.", ago(now.sampled));
        }
        "processes" => {
            let _ = writeln!(out, "{}", machine_line(&now.machine));
            let _ = writeln!(out, "Claktory's processes (CPU: 100% is one core, over the last minute):");
            for process in &now.factory {
                let _ = writeln!(out, "{}", process_line(&config, process));
            }
            let _ = writeln!(out, "Other programs using the most memory:");
            for process in &now.others {
                let _ = writeln!(out, "{}", process_line(&config, process));
            }
            let _ = write!(out, "Sampled {}.", ago(now.sampled));
        }
        "disk" => {
            for volume in &now.machine.volumes {
                let _ = writeln!(
                    out,
                    "Volume {}: {} free of {} ({:.0}%); holds {}.",
                    volume.mount,
                    gb(volume.available),
                    gb(volume.total),
                    percent(volume.available, volume.total),
                    volume.uses.join(", ")
                );
            }
            if now.measured == 0 {
                let _ = write!(
                    out,
                    "What Claktory's data and projects take isn't measured yet: it's measured in the background, first a minute after Claktory starts."
                );
                return Ok(out);
            }
            let _ = writeln!(
                out,
                "Measured {} (every 20 minutes). Checkouts are copy-on-write clones, so most of their bytes are shared. {} clear_cache clears one now.",
                ago(now.measured),
                if config.resources.build_cache_floor_gb > 0.0 {
                    format!(
                        "Build caches are cleared on their own only while a volume has less than {} free (or 15% of it, if that's less): first those where nothing works, written longest ago first.",
                        gb((config.resources.build_cache_floor_gb * 1e9) as u64)
                    )
                } else {
                    "Build caches are never cleared on their own (no floor set).".to_owned()
                }
            );
            for row in &now.disk {
                disk_row(&mut out, row, "");
                for part in &row.parts {
                    disk_row(&mut out, part, "  ");
                }
            }
        }
        "history" => {
            let _ = writeln!(out, "The last hour, every 5 minutes (memory used, swap used, Claktory's memory, CPU):");
            for sample in now.history.iter().rev().step_by(5).collect::<Vec<_>>().into_iter().rev() {
                let _ = writeln!(
                    out,
                    "- {}: memory {}, swap {}, Claktory {}, CPU {:.0}%",
                    clock(sample.time),
                    gb(sample.memory_used),
                    gb(sample.swap_used),
                    size(sample.factory_memory),
                    sample.cpu_percent
                );
            }
        }
        other => return Err(format!("detail is \"processes\", \"disk\" or \"history\", or left out; got \"{other}\".")),
    }
    Ok(out.trim_end().to_owned())
}

/// The computer agents are placed on that `asked` names, by id or name.
fn find_computer(factory: &Factory, asked: &str) -> Result<v1::Computer, String> {
    let computers = factory.computers.view(factory);
    let found = computers.iter().find(|computer| computer.id == asked).or_else(|| computers.iter().find(|computer| computer.name.eq_ignore_ascii_case(asked)));
    if let Some(computer) = found {
        return Ok(computer.clone());
    }
    let known: Vec<String> = computers.iter().map(|computer| format!("{} ({})", computer.name, computer.id)).collect();
    Err(match known.is_empty() {
        true => format!("There's no computer \"{asked}\": no agent can be placed on another computer yet."),
        false => format!("There's no computer \"{asked}\". The computers are {}.", known.join(", ")),
    })
}

/// What a computer agents are placed on last said of itself, or with
/// `detail` "history", over the last hour.
fn computer_lines(factory: &Factory, asked: &str, detail: &str) -> Result<String, String> {
    let computer = &find_computer(factory, asked)?;
    match detail {
        "" => {}
        "history" => return computer_history(factory, computer),
        other => return Err(format!("With a computer, detail is \"history\" or left out; got \"{other}\".")),
    }
    let Some((sampled, at)) = crate::computers::resources::sampled(factory, &computer.id) else {
        return Err(match computer.state == v1::ComputerState::Connected as i32 {
            true => format!("{} hasn't said how it's doing yet; ask again in a minute.", computer.name),
            false => format!("{} isn't connected, so there are no numbers from it.", computer.name),
        });
    };
    let mut out = String::new();
    let _ = writeln!(out, "{} ({}), as it reported itself: {}", computer.name, computer.id, machine_line(&sampled.machine()).trim_start_matches("Machine: "));
    // The programs' names are the computer's own words.
    let mut programs = String::new();
    for program in &sampled.programs {
        let count = if program.processes > 1 { format!(", {} processes", program.processes) } else { String::new() };
        let _ = writeln!(programs, "- {}: {}, CPU {:.0}%{count}", program.label, size(program.memory), program.cpu_percent);
    }
    let person = factory.lock().config.person().to_owned();
    let from = format!("the computer {}", computer.name);
    let _ = writeln!(out, "Programs using the most memory there, as {} named them (CPU: 100% is one core):", computer.name);
    let _ = writeln!(out, "{}", crate::extensions::web::fence::fenced_service(&from, &person, programs.trim_end()));
    let _ = write!(out, "Sampled {}.", ago(at));
    Ok(out)
}

/// A computer's last hour, every 5 minutes, as kept for charts.
fn computer_history(factory: &Factory, computer: &v1::Computer) -> Result<String, String> {
    let since = now_ms() / 1000 - 3600;
    let rows = series::since(&factory.store.db(), &computer.id, since).map_err(|error| format!("Its history can't be read: {error}"))?;
    if rows.is_empty() {
        return Err(format!("There's nothing from {} in the last hour: it hasn't answered while connected.", computer.name));
    }
    let mut out = format!("{} ({}), the last hour, every 5 minutes (memory used, swap used, Claktory's memory, CPU):\n", computer.name, computer.id);
    for point in rows.iter().rev().step_by(5).collect::<Vec<_>>().into_iter().rev() {
        let claktory = point.claktory_memory.map_or_else(|| "not said".to_owned(), size);
        let _ = writeln!(
            out,
            "- {}: memory {}, swap {}, Claktory {claktory}, CPU {:.0}%",
            clock(point.time * 1000),
            gb(point.memory_used),
            gb(point.swap_used),
            point.cpu_percent
        );
    }
    Ok(out.trim_end().to_owned())
}

impl Extension for Resources {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }

    fn admin_default(&self) -> bool {
        true
    }

    fn prompt(&self, _factory: &Factory, inner: &Inner, agent: &AgentConfig) -> Vec<PromptSection> {
        let text = if hears(&inner.config, agent) { PROMPT } else { PROMPT_LOOK };
        vec![PromptSection::static_text(text)]
    }

    fn tools(&self, factory: &Arc<Factory>, agent: &str) -> Vec<Tool> {
        let parameters = json!({
            "type": "object",
            "properties": {
                "detail": {"type": "string", "enum": ["processes", "disk", "history"]},
                "clear_cache": {"type": "string"},
                "computer": {"type": "string"},
                "heavy_slots": {"type": "integer", "minimum": 0, "maximum": crate::heavy::MOST_SLOTS},
            },
            "additionalProperties": false,
        });
        let nothing = json!({"type": "object", "properties": {}, "additionalProperties": false});
        let mut tools = vec![
            factory_tool(factory, agent, "resources", "Resources", ABOUT, parameters, run),
            super::async_tool(factory, agent, UPDATES_TOOL, "Check for updates", UPDATES, nothing, check_updates),
        ];
        // Asking the person to install the update that's ready: admin agents.
        if crate::update::requests::offered(factory, agent) {
            let install = json!({
                "type": "object",
                "properties": {"version": {"type": "string"}, "reason": {"type": "string"}},
                "required": ["version", "reason"],
                "additionalProperties": false,
            });
            use crate::update::requests::{ABOUT as INSTALL, TOOL as INSTALL_TOOL, ask};
            tools.push(super::async_tool(factory, agent, INSTALL_TOOL, "Install an update", INSTALL, install, ask));
        }
        tools
    }

    fn owns_tool(&self, name: &str) -> bool {
        name == ID || name == UPDATES_TOOL || name == crate::update::requests::TOOL
    }

    fn view(&self, factory: &Factory, _inner: &Inner, agent: &str) -> Option<v1::ExtensionView> {
        let now = factory.resources.now();
        let resources = v1::Resources {
            machine: Some(now.machine.clone()),
            factory: now.factory.clone(),
            others: now.others.iter().take(OTHERS_SHOWN).cloned().collect(),
            disk: now.disk.clone(),
            history: now.history.iter().cloned().collect(),
            sampled: now.sampled,
            measured: now.measured,
            alerts: now.alerts.iter().map(|(_, text)| text.clone()).collect(),
        };
        Some(v1::ExtensionView {
            extension_id: ID.to_owned(),
            agent_id: agent.to_owned(),
            title: MANIFEST.name.to_owned(),
            body: Some(v1::extension_view::Body::Resources(resources)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, Now, ResourcesConfig, Said, check, disk_name, sample, v1};
    use std::collections::HashSet;

    #[test]
    fn a_command_shows_no_piece_of_a_value_across_the_cut() {
        crate::straddle::no_piece_across(60, super::short);
    }

    const HOUR: (i64, f32) = (3_600_000, sample::FULL_CORE);

    /// A process `cat` busy in a sample at `minute` with `cpu_ms` used so
    /// far, or (None) not busy in it; what Rivet was told.
    fn at_minute(now: &mut Now, alive: &HashSet<(u32, u64)>, minute: i64, cpu_ms: Option<u64>) -> Vec<String> {
        let (config, lines) = (Config::default(), ResourcesConfig { ram_percent: 100, disk_free_gb: 0, cpu_percent: 0, ..ResourcesConfig::default() });
        now.sampled = minute * 60_000;
        let hot: Vec<sample::Busy> = cpu_ms
            .map(|cpu_ms| sample::Busy {
                id: CAT,
                name: "cat".into(),
                command: "cat /dev/zero".into(),
                cpu_percent: 99.6,
                cpu_ms,
                origin: sample::Origin::Elsewhere,
            })
            .into_iter()
            .collect();
        check(&factory_agent::Redactor::default(), now, &lines, &config, &hot, alive, HOUR, 0).into_iter().map(|said| said.text).collect()
    }

    const CAT: (u32, u64) = (3063, 1_795_000_000);

    /// A process is told once it used a full
    /// core's worth of processor time over an hour by the clock, though a
    /// loaded machine starved it in some samples (here 1.4 cores most
    /// minutes, a twentieth of one every fifth), once while it lives; gone,
    /// its alert goes.
    #[test]
    fn a_runaway_starved_now_and_then_is_told_once_after_an_hour_of_processor_time() {
        let (mut now, alive) = (Now::default(), HashSet::from([CAT]));
        let mut cpu_ms = 0;
        let mut told = Vec::new();
        for minute in 0..=70 {
            let starved = minute % 5 == 0;
            cpu_ms += if starved { 3_000 } else { 84_000 };
            let said = at_minute(&mut now, &alive, minute, (!starved).then_some(cpu_ms));
            assert!(minute >= 61 || said.is_empty(), "told at minute {minute}: {said:?}");
            told.extend(said.into_iter().map(|text| (minute, text)));
        }
        assert_eq!(told.len(), 1, "{told:?}");
        let (minute, text) = &told[0];
        assert!(*minute <= 66, "told only at minute {minute}");
        assert!(text.starts_with("A process has used a full processor core for over an hour: cat (pid 3063, `cat /dev/zero`, started "), "{text}");
        assert!(text.contains("% of a core on average over the last hour, 100% now. No agent's task owns it."), "{text}");
        let average: f64 = text.split("), ").nth(1).and_then(|rest| rest.split('%').next()).and_then(|n| n.parse().ok()).expect("average");
        assert!((100.0..=140.0).contains(&average), "{text}");
        // Once, busy or not, while it lives; its alert holds meanwhile.
        assert!(at_minute(&mut now, &alive, 71, Some(cpu_ms + 84_000)).is_empty() && at_minute(&mut now, &alive, 72, None).is_empty());
        assert!(at_minute(&mut now, &alive, 200, Some(cpu_ms + 9_000_000)).is_empty());
        assert_eq!(now.alerts.iter().map(|(about, _)| about.as_str()).collect::<Vec<_>>(), ["process:3063:1795000000"]);
        // Gone: its alert goes.
        assert!(at_minute(&mut now, &HashSet::new(), 201, None).is_empty());
        assert!(now.alerts.is_empty() && now.strays.is_empty());
    }

    /// Under a full core's worth over the hour, it's never told, however
    /// long it runs; nor across samples far apart (the machine asleep),
    /// busy as it is in each.
    #[test]
    fn half_a_core_or_a_machine_asleep_is_never_told() {
        let (mut now, alive) = (Now::default(), HashSet::from([CAT]));
        for minute in 0..=240 {
            assert!(at_minute(&mut now, &alive, minute, Some(u64::try_from(minute).unwrap_or(0) * 30_000)).is_empty(), "minute {minute}");
        }
        let mut now = Now::default();
        assert!(at_minute(&mut now, &alive, 0, Some(1_000)).is_empty());
        assert!(at_minute(&mut now, &alive, 90, Some(121_000)).is_empty(), "two busy minutes 90 apart");
        assert!(at_minute(&mut now, &alive, 91, Some(181_000)).is_empty());
    }

    const GB: u64 = 1_000_000_000;

    /// A machine with 32 GB, `used` of it in use, Claktory's processes
    /// using `ours`, the processors `cpu` percent busy.
    fn machine(now: &mut Now, minute: i64, used: u64, ours: u64, cpu: f64) {
        now.sampled = minute * 60_000;
        now.machine = v1::Machine { memory_total: 32 * GB, memory_used: used, cores: 10, cpu_percent: cpu, ..Default::default() };
        now.factory = vec![v1::ResourceProcess { label: "Claktory service".into(), kind: "backend".into(), memory: ours, ..Default::default() }];
        now.others = vec![v1::ResourceProcess { label: "Xcode".into(), kind: "other".into(), memory: used - ours, ..Default::default() }];
    }

    fn sample_at(now: &mut Now, minute: i64, used: u64, ours: u64, hot: &[sample::Busy], working: usize) -> Vec<Said> {
        let lines = ResourcesConfig { ram_percent: 90, disk_free_gb: 0, cpu_percent: 0, ..ResourcesConfig::default() };
        machine(now, minute, used, ours, 20.0);
        let alive: HashSet<(u32, u64)> = hot.iter().map(|busy| busy.id).collect();
        check(&factory_agent::Redactor::default(), now, &lines, &Config::default(), hot, &alive, HOUR, working)
    }

    /// Memory short because of another program, with room left, is noted
    /// and not for the person; Claktory's own use, too little left, or
    /// agents at work with little left, are. The event says which.
    #[test]
    fn a_memory_alert_says_whether_claktory_causes_it_or_feels_it() {
        let told = |used: u64, ours: u64, working: usize| {
            let mut now = Now::default();
            let said: Vec<Said> = (0..3).flat_map(|minute| sample_at(&mut now, minute, used, ours, &[], working)).collect();
            assert_eq!(said.len(), 1);
            let said = said.into_iter().next().expect("told");
            (said.relevant, said.text)
        };
        let (relevant, text) = told(29 * GB + GB / 2, GB, 0);
        assert!(!relevant, "{text}");
        assert!(text.contains("Claktory's own processes don't cause it: they use 3% of the memory in use."), "{text}");
        assert!(text.contains("It doesn't affect Claktory now: 2.5 GB is still free."), "{text}");
        assert!(text.contains("So don't tell the person or notify them"), "{text}");
        assert!(!text.contains("check your preferences"), "{text}");
        assert!(text.ends_with("Don't stop, kill or delete anything yourself."), "{text}");

        let (relevant, text) = told(29 * GB + GB / 2, 12 * GB, 0);
        assert!(relevant && text.contains("Claktory's own processes cause it: they use 41% of the memory in use."), "{text}");
        assert!(text.contains("tell the person what you find") && text.contains("check your preferences in your memory first"), "{text}");

        let (relevant, text) = told(31 * GB, GB, 0);
        assert!(relevant && text.contains("It affects Claktory: only 1.0 GB is free"), "{text}");

        let (relevant, text) = told(29 * GB + GB / 2, GB, 2);
        assert!(relevant && text.contains("It's likely to affect Claktory's work: 2 agents are working, and only 2.5 GB is free."), "{text}");
    }

    /// Memory hovering around its line is told once: it's over only once
    /// clearly back under it, and a new crossing soon after is told again
    /// only when clearly worse, or once the quiet time is past.
    #[test]
    fn memory_flapping_around_its_line_is_told_once() {
        let mut now = Now::default();
        let mut told = Vec::new();
        let mut minute = 0;
        let mut at = |now: &mut Now, told: &mut Vec<(i64, String)>, used_percent: u64| {
            minute += 1;
            for said in sample_at(now, minute, 32 * GB / 100 * used_percent, GB, &[], 0) {
                told.push((minute, said.about));
            }
        };
        for _ in 0..3 {
            at(&mut now, &mut told, 92);
        }
        // Across the line and back, but never clearly under it.
        for used in [89, 91, 92, 88, 91, 91, 91] {
            at(&mut now, &mut told, used);
        }
        // Clearly back, then over again: the same condition, soon after.
        for used in [80, 91, 91, 91, 80, 92, 92, 92] {
            at(&mut now, &mut told, used);
        }
        assert_eq!(told, [(3, "ram".to_owned())]);
        // Clearly worse is told.
        for used in [80, 96, 96, 96] {
            at(&mut now, &mut told, used);
        }
        assert_eq!(told.len(), 2, "{told:?}");
        // Past the quiet time, the same again is told.
        let mut later = Now { last: now.last.clone(), ..Now::default() };
        let quiet = super::QUIET / 60_000;
        let said: Vec<Said> = (0..3).flat_map(|step| sample_at(&mut later, quiet + 30 + step, 32 * GB / 100 * 96, GB, &[], 0)).collect();
        assert_eq!(said.len(), 1);
    }

    /// A program that keeps coming back is told once, not once per run; one
    /// left over from an agent's command is Claktory's.
    #[test]
    fn a_runaway_program_is_told_once_a_week_and_one_an_agent_left_is_claktorys() {
        let mut now = Now::default();
        let busy = |pid: u32, minute: i64, origin: sample::Origin| sample::Busy {
            id: (pid, 1_795_000_000),
            name: "train".into(),
            command: "python3 train.py".into(),
            cpu_percent: 100.0,
            cpu_ms: u64::try_from(minute).unwrap_or(0) * 60_000,
            origin,
        };
        let mut told = Vec::new();
        for (run, start) in [(100, 0), (200, 120), (300, 240)] {
            for minute in start..=start + 61 {
                let hot = [busy(run, minute - start, sample::Origin::Elsewhere)];
                told.extend(sample_at(&mut now, minute, 8 * GB, GB, &hot, 0));
            }
        }
        assert_eq!(told.len(), 1, "{:?}", told.iter().map(|said| &said.text).collect::<Vec<_>>());
        let text = &told[0].text;
        assert!(!told[0].relevant, "{text}");
        assert!(text.contains("No agent's task owns it. Claktory didn't start it: it isn't one of Claktory's processes or left over from an agent's command."), "{text}");
        assert!(text.contains("It doesn't affect Claktory now: the processors still have room (20% busy)."), "{text}");

        let mut config = Config::default();
        config.agents[0].name = "Lea".into();
        let id = config.agents[0].id.clone();
        let lines = ResourcesConfig { ram_percent: 100, disk_free_gb: 0, cpu_percent: 0, ..ResourcesConfig::default() };
        let mut now = Now::default();
        let mut told = Vec::new();
        for minute in 0..=61 {
            machine(&mut now, minute, 8 * GB, GB, 20.0);
            let hot = [busy(400, minute, sample::Origin::Agent(id.clone()))];
            told.extend(check(&factory_agent::Redactor::default(), &mut now, &lines, &config, &hot, &HashSet::from([hot[0].id]), HOUR, 0));
        }
        assert_eq!(told.len(), 1);
        assert!(told[0].relevant && told[0].text.contains("Claktory causes it: it was left over from a command Lea ran."), "{}", told[0].text);
    }

    #[test]
    fn a_disk_is_named_as_the_mac_shows_it_never_by_its_path() {
        assert_eq!(disk_name("/"), "This computer's disk");
        assert_eq!(disk_name("/Volumes/Backup"), "The disk \u{201c}Backup\u{201d}");
        assert_eq!(disk_name("/mnt/data"), "The disk \u{201c}data\u{201d}");
    }
}
