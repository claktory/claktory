//! One sample of the machine and its processes, with Factory's told apart:
//! its backend, supervisor and app, and what agents started (background
//! tasks and monitors' watches by their process groups, anything else under
//! the backend as commands running now).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use factory_protocol::v1;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// How many other processes a sample keeps.
pub(crate) const OTHERS: usize = 10;

/// A process group of Factory's to tell apart: a task or a monitor's watch.
pub(crate) struct Group {
    pub pgid: u32,
    pub label: String,
    pub kind: &'static str,
    pub agent: String,
}

/// What Factory knows of its own when it samples.
pub(crate) struct Known {
    /// The app's bundle name, e.g. "Factory.app".
    pub app: &'static str,
    pub groups: Vec<Group>,
    /// Paths Factory uses, each with what it is: "Factory's data", a project's name.
    pub paths: Vec<(PathBuf, String)>,
    /// Percent of one core that counts as a full one: `FULL_CORE`.
    pub full_core: f32,
}

/// Whose a busy process is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Origin {
    /// Not Claktory's, as far as it can tell.
    Elsewhere,
    /// One of Claktory's own: its service, supervisor or app.
    Claktory(&'static str),
    /// Left over from an agent's command: the id its environment names
    /// (`FACTORY_AGENT_ID`), though nothing of Claktory's holds it now.
    Agent(String),
}

/// A process busy in this sample (`BUSY` of a core or more) that no
/// agent's task or watch, and no command running now, owns:
/// whether it's a stray is judged by its processor time over the hour.
#[derive(Clone, Debug)]
pub(crate) struct Busy {
    /// Its pid and when it started, in seconds: a pid alone may be reused.
    pub id: (u32, u64),
    pub name: String,
    /// Its command line, shortened.
    pub command: String,
    /// Percent of one core, since the last sample.
    pub cpu_percent: f32,
    /// Processor time it used since it started, all its threads, in ms.
    pub cpu_ms: u64,
    pub origin: Origin,
}

/// The share of one core, in percent, a process uses on average over the
/// hour for it to count as using a full one: a little under, since even a
/// runaway loses some to the rest.
pub(crate) const FULL_CORE: f32 = 90.0;
/// Percent of one core a process uses in a sample to be watched: a runaway
/// on a loaded machine still gets that much, and an idle one doesn't.
const BUSY: f32 = 10.0;

pub(crate) struct Sample {
    pub machine: v1::Machine,
    /// Busy now, owned by no agent's task.
    pub busy: Vec<Busy>,
    /// Every process alive now, by pid and start.
    pub alive: std::collections::HashSet<(u32, u64)>,
    /// Biggest first.
    pub factory: Vec<v1::ResourceProcess>,
    /// The top `OTHERS` by memory.
    pub others: Vec<v1::ResourceProcess>,
}

/// Keeps what CPU use is measured against between samples.
pub(crate) struct Sampler {
    system: System,
}

/// The volume `path` is on: where it's mounted, its size and what's free
/// for this user, in bytes.
#[cfg(target_os = "macos")]
pub(crate) fn volume_of(path: &Path) -> Option<(String, u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: statfs fills the zeroed struct it's given, for a valid C string.
    let mut stats: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(path.as_ptr(), &raw mut stats) } != 0 {
        return None;
    }
    // SAFETY: f_mntonname is a NUL-terminated string.
    let mount = unsafe { std::ffi::CStr::from_ptr(stats.f_mntonname.as_ptr()) }.to_string_lossy().into_owned();
    // The startup disk's data half shares its space with "/".
    let mount = if mount == "/System/Volumes/Data" { "/".to_owned() } else { mount };
    let block = u64::from(stats.f_bsize);
    Some((mount, stats.f_blocks * block, stats.f_bavail * block))
}

/// On Windows: the volume's root (`C:\`), its size and room for this user.
#[cfg(windows)]
pub(crate) fn volume_of(path: &Path) -> Option<(String, u64, u64)> {
    let space = crate::windows::fs::space(path).ok()?;
    let mount = crate::windows::fs::volume_root(path).ok()?;
    Some((mount.display().to_string(), space.total, space.available))
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn volume_of(path: &Path) -> Option<(String, u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs fills the zeroed struct it's given, for a valid C string.
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c_path.as_ptr(), &raw mut stats) } != 0 {
        return None;
    }
    // Where it's mounted: the last folder up on the same device.
    let device = std::fs::metadata(path).ok()?.dev();
    let mut mount = path.to_owned();
    while let Some(parent) = mount.parent() {
        if std::fs::metadata(parent).map(|metadata| metadata.dev()).ok() != Some(device) {
            break;
        }
        mount = parent.to_owned();
    }
    #[allow(clippy::useless_conversion)] // u32 or u64 depending on the platform
    let block = u64::from(stats.f_frsize);
    #[allow(clippy::useless_conversion)]
    let (blocks, available) = (u64::from(stats.f_blocks), u64::from(stats.f_bavail));
    Some((mount.display().to_string(), blocks * block, available * block))
}

/// Which of `groups` process `pid` is in, by its process group.
#[cfg(unix)]
fn groups_by_pid(groups: &[Group]) -> impl Fn(u32) -> Option<usize> + '_ {
    move |pid| process_group(pid).and_then(|pgid| groups.iter().position(|group| group.pgid == pgid))
}

/// On Windows, by the job each group's command runs in (named for its
/// shell's pid, as a process group is for its leader's), read once.
#[cfg(windows)]
fn groups_by_pid(groups: &[Group]) -> impl Fn(u32) -> Option<usize> + '_ {
    let members: HashMap<u32, usize> = groups
        .iter()
        .enumerate()
        .flat_map(|(index, group)| factory_agent::windows::job::processes(group.pgid).into_iter().map(move |(pid, _)| (pid, index)))
        .collect();
    move |pid| members.get(&pid).copied()
}

#[cfg(unix)]
fn process_group(pid: u32) -> Option<u32> {
    let pid = libc::pid_t::try_from(pid).ok()?;
    // SAFETY: getpgid only reads the process table.
    let group = unsafe { libc::getpgid(pid) };
    u32::try_from(group).ok()
}

/// The agent whose command a process's environment says it came from.
fn agent_of(environment: &[std::ffi::OsString]) -> Option<String> {
    environment.iter().find_map(|variable| {
        let id = variable.to_str()?.strip_prefix("FACTORY_AGENT_ID=")?;
        (!id.is_empty()).then(|| id.to_owned())
    })
}

/// The outermost app bundle a program is in ("Google Chrome" for
/// ".../Google Chrome.app/.../Google Chrome Helper"), so an app's helpers add up.
fn bundle(exe: &Path) -> Option<String> {
    exe.components().filter_map(|part| part.as_os_str().to_str()).find_map(|part| part.strip_suffix(".app")).map(str::to_owned)
}

fn add(entry: &mut v1::ResourceProcess, process: &sysinfo::Process) {
    entry.processes += 1;
    entry.cpu_percent += f64::from(process.cpu_usage());
    entry.memory += process.memory();
}

fn entry(label: impl Into<String>, kind: &str, agent: &str, pid: u32) -> v1::ResourceProcess {
    v1::ResourceProcess { label: label.into(), kind: kind.to_owned(), agent_id: agent.to_owned(), pid, ..Default::default() }
}

impl Sampler {
    /// Err when this system can't be read.
    pub(crate) fn new() -> Result<Sampler, String> {
        let system = System::new().map_err(|error| error.to_string())?;
        let mut sampler = Sampler { system };
        // CPU use is measured from one refresh to the next.
        sampler.refresh();
        Ok(sampler)
    }

    fn refresh(&mut self) {
        self.system.refresh_memory();
        self.system.refresh_cpu_usage();
        let kind = ProcessRefreshKind::nothing().with_cpu().with_memory().with_exe(UpdateKind::OnlyIfNotSet);
        self.system.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
    }

    pub(crate) fn sample(&mut self, known: &Known) -> Sample {
        self.refresh();
        let me = std::process::id();
        #[cfg(unix)]
        let supervisor = std::env::var_os(crate::update::SUPERVISED).and_then(|_| {
            // SAFETY: getppid can't fail.
            u32::try_from(unsafe { libc::getppid() }).ok()
        });
        #[cfg(windows)]
        let supervisor = std::env::var_os(crate::update::SUPERVISED)
            .and_then(|_| self.system.process(sysinfo::Pid::from_u32(me))?.parent())
            .map(sysinfo::Pid::as_u32);
        let group_of = groups_by_pid(&known.groups);
        let processes = self.system.processes();
        let parents: HashMap<u32, u32> =
            processes.iter().filter_map(|(pid, process)| Some((pid.as_u32(), process.parent()?.as_u32()))).collect();
        let under_me = |pid: u32| {
            let mut at = pid;
            for _ in 0..64 {
                match parents.get(&at) {
                    Some(&parent) if parent == me => return true,
                    Some(&parent) if parent > 1 => at = parent,
                    _ => return false,
                }
            }
            false
        };
        let app_dir = format!("/{}/Contents/MacOS/", known.app);
        let mut backend = entry("Claktory service", "backend", "", me);
        let mut supervising = supervisor.map(|pid| entry("Supervisor", "supervisor", "", pid));
        let mut app: Option<v1::ResourceProcess> = None;
        let mut groups: Vec<v1::ResourceProcess> =
            known.groups.iter().map(|group| entry(group.label.clone(), group.kind, &group.agent, group.pgid)).collect();
        let mut commands: Option<v1::ResourceProcess> = None;
        let mut others: HashMap<String, v1::ResourceProcess> = HashMap::new();
        let mut busy = Vec::new();
        let mut alive = std::collections::HashSet::with_capacity(processes.len());
        for (pid, process) in processes {
            let pid = pid.as_u32();
            alive.insert((pid, process.start_time()));
            // Any process, Factory's own included, but an agent's task's or
            // watch's (its group) or a command running now: the agent sees those.
            if process.cpu_usage() >= BUSY.min(known.full_core)
                && !under_me(pid)
                && group_of(pid).is_none()
            {
                let name = process.name().to_string_lossy().into_owned();
                let (id, cpu_percent, cpu_ms) = ((pid, process.start_time()), process.cpu_usage(), process.accumulated_cpu_time());
                let origin = if pid == me {
                    Origin::Claktory("service")
                } else if supervisor == Some(pid) {
                    Origin::Claktory("supervisor")
                } else if process.exe().is_some_and(|exe| exe.to_string_lossy().contains(&app_dir)) {
                    Origin::Claktory("app")
                } else {
                    Origin::Elsewhere
                };
                busy.push(Busy { id, name, command: String::new(), cpu_percent, cpu_ms, origin });
            }
            if pid == me {
                add(&mut backend, process);
                continue;
            }
            if let Some(supervising) = supervising.as_mut().filter(|supervising| supervising.pid == pid) {
                add(supervising, process);
                continue;
            }
            let exe = process.exe();
            if exe.is_some_and(|exe| exe.to_string_lossy().contains(&app_dir)) {
                add(app.get_or_insert_with(|| entry("App", "app", "", pid)), process);
                continue;
            }
            if let Some(index) = group_of(pid) {
                add(&mut groups[index], process);
                continue;
            }
            if under_me(pid) {
                add(commands.get_or_insert_with(|| entry("Commands running now", "command", "", pid)), process);
                continue;
            }
            let name = exe.and_then(bundle).unwrap_or_else(|| process.name().to_string_lossy().into_owned());
            add(others.entry(name.clone()).or_insert_with(|| entry(name, "other", "", pid)), process);
        }
        if !busy.is_empty() {
            // Their command lines and environments, read only for them; of
            // an environment, only whether an agent's command left it.
            let pids: Vec<sysinfo::Pid> = busy.iter().map(|busy| sysinfo::Pid::from_u32(busy.id.0)).collect();
            let kind = ProcessRefreshKind::nothing().with_cmd(UpdateKind::OnlyIfNotSet).with_environ(UpdateKind::OnlyIfNotSet);
            self.system.refresh_processes_specifics(ProcessesToUpdate::Some(&pids), false, kind);
            for busy in &mut busy {
                if let Some(process) = self.system.process(sysinfo::Pid::from_u32(busy.id.0)) {
                    let command: Vec<String> = process.cmd().iter().map(|part| part.to_string_lossy().into_owned()).collect();
                    busy.command = command.join(" ");
                    if busy.origin == Origin::Elsewhere
                        && let Some(agent) = agent_of(process.environ())
                    {
                        busy.origin = Origin::Agent(agent);
                    }
                }
            }
        }
        let mut factory: Vec<v1::ResourceProcess> = std::iter::once(backend)
            .chain(supervising)
            .chain(app)
            .chain(groups.into_iter().filter(|group| group.processes > 0))
            .chain(commands)
            .collect();
        factory.sort_by_key(|process| std::cmp::Reverse(process.memory));
        let mut others: Vec<v1::ResourceProcess> = others.into_values().collect();
        others.sort_by_key(|process| std::cmp::Reverse(process.memory));
        others.truncate(OTHERS);
        let machine = v1::Machine {
            cpu_percent: f64::from(self.system.global_cpu_usage()),
            cores: u32::try_from(self.system.cpus().len()).unwrap_or(u32::MAX),
            memory_total: self.system.total_memory(),
            memory_used: self.system.used_memory(),
            swap_total: self.system.total_swap(),
            swap_used: self.system.used_swap(),
            volumes: self.volumes(&known.paths),
        };
        Sample { machine, busy, alive, factory, others }
    }

    /// The volumes `paths` are on, each with what of Factory's it holds.
    fn volumes(&self, paths: &[(PathBuf, String)]) -> Vec<v1::Volume> {
        let mut volumes: Vec<v1::Volume> = Vec::new();
        for (path, what) in paths {
            let Some((mount, total, available)) = volume_of(path) else { continue };
            let volume = match volumes.iter_mut().find(|volume| volume.mount == mount) {
                Some(volume) => volume,
                None => {
                    volumes.push(v1::Volume { mount, total, available, uses: Vec::new() });
                    volumes.last_mut().expect("just pushed")
                }
            };
            if !volume.uses.contains(what) {
                volume.uses.push(what.clone());
            }
        }
        volumes
    }
}
