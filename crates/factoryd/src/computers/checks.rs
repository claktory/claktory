//! The worker's side of a placed agent's monitors: a check's command run
//! there, a files monitor's files looked at there, and a watch monitor's
//! process kept running there. Scheduling, firing and everything the
//! monitor keeps stay home (`extensions::monitors`), which asks for these
//! as it would do them on its own computer.
//!
//! Each runs contained as home's request says (`contain`), in the agent's
//! sandbox there, refused when this computer can't contain it.
//!
//! A watch's process is kept in the worker's own folder
//! (`watches/<agent>/m<id>.json`), out of its agent's reach, so the worker
//! stops only what it started; its log is the agent's, in its folder there.

use std::path::{Path, PathBuf};

use factory_agent::own_files::OwnFolder;
use factory_agent::secrets::SecretVariable;
use zeroize::Zeroizing;

use super::{repos, runs, wire};
use crate::extensions::monitors::run as monitors;

/// Check: runs it as home runs a check (`monitors::run_check_with`), with this
/// computer's PATH, and the secrets it came with in its environment alone
/// (a file secret in a 0600 file, removed when it ends).
pub(crate) async fn check(dir: &Path, call: wire::CheckCall, contain: bool) -> wire::CheckDone {
    if !runs::plain_id(&call.agent) {
        return wire::CheckDone { failed: Some("That isn't an agent of Claktory's.".to_owned()), ..wire::CheckDone::default() };
    }
    made(dir, &call.folder);
    let contained = {
        let (dir, folders, agent) = (dir.to_path_buf(), folders(dir, &call.agent, &call.folder), call.agent.clone());
        tokio::task::spawn_blocking(move || crate::sandbox::worker_contained(&dir, &agent, &folders, contain)).await
    };
    let contained = match contained {
        Ok(Ok(contained)) => contained,
        Ok(Err(why)) => {
            let failed = format!("{}: {why}", factory_agent::sandbox::REFUSED);
            return wire::CheckDone { failed: Some(failed), ..wire::CheckDone::default() };
        }
        Err(error) => return wire::CheckDone { failed: Some(error.to_string()), ..wire::CheckDone::default() },
    };
    let variables: Vec<SecretVariable> = call.secrets.into_iter().map(Into::into).collect();
    let files = match repos::temporary(dir, "check") {
        Ok(files) => files,
        Err(error) => return wire::CheckDone { failed: Some(error), ..wire::CheckDone::default() },
    };
    let environment =
        factory_agent::secrets::command_environment(&variables, &files, || crate::remote::private_dir(files.parent().unwrap_or(dir)));
    let environment: Vec<(String, Zeroizing<String>)> = match environment {
        Ok(environment) => environment,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&files);
            return wire::CheckDone {
                failed: Some(format!("its secrets' files couldn't be written: {error}")),
                ..wire::CheckDone::default()
            };
        }
    };
    let path = std::env::var("PATH").unwrap_or_default();
    let run =
        monitors::run_check_with(&call.agent, &call.folder, &call.command, call.last_fired, &path, &environment, contained.as_ref()).await;
    drop(environment);
    let _ = std::fs::remove_dir_all(&files);
    match run {
        monitors::CheckRun::Ran { code, output } => wire::CheckDone { code, output, failed: None },
        monitors::CheckRun::Failed(why) => wire::CheckDone { failed: Some(why), ..wire::CheckDone::default() },
        monitors::CheckRun::Held(_) | monitors::CheckRun::Offline | monitors::CheckRun::Restarted => {
            wire::CheckDone { failed: Some("it didn't run".to_owned()), ..wire::CheckDone::default() }
        }
    }
}

/// Snapshot: the files under `paths`, as a files monitor at home reads them.
pub(crate) async fn snapshot(paths: Vec<String>, glob: Option<String>) -> monitors::Snapshot {
    tokio::task::spawn_blocking(move || monitors::snapshot(&paths, glob.as_deref())).await.unwrap_or_default()
}

/// The folders a monitor's command of `agent`'s works in on the worker in
/// `dir`: its own, the agent's there, and the repositories of the agent's
/// own checkouts (`owned`).
fn folders(dir: &Path, agent: &str, folder: &Path) -> Vec<PathBuf> {
    [folder.to_path_buf(), dir.join("agents").join(agent)].into_iter().chain(super::owned::repos(dir, agent)).collect()
}

/// Makes `folder`, a command's, when it's in the worker's `dir`, never
/// through a link.
fn made(dir: &Path, folder: &Path) {
    if folder.starts_with(dir) {
        let _ = OwnFolder::new(dir).create_dir_all(folder);
    }
}

/// What the worker keeps of a watch's process.
#[derive(serde::Serialize, serde::Deserialize)]
struct Kept {
    pid: u32,
    started: i64,
    /// It runs contained.
    #[serde(default)]
    contained: bool,
}

fn record(dir: &Path, agent: &str, monitor: u32) -> PathBuf {
    dir.join("watches").join(agent).join(format!("m{monitor}.json"))
}

fn log(dir: &Path, agent: &str, monitor: u32) -> PathBuf {
    dir.join("agents").join(agent).join("monitors").join(format!("m{monitor}.log"))
}

fn kept(dir: &Path, agent: &str, monitor: u32) -> Option<Kept> {
    serde_json::from_slice(&OwnFolder::new(dir).read(&record(dir, agent, monitor)).ok()?).ok().filter(|kept: &Kept| kept.pid > 1)
}

fn forget(dir: &Path, agent: &str, monitor: u32) {
    let _ = OwnFolder::new(dir).remove_file(&record(dir, agent, monitor));
}

/// WatchPoll: whether the watch's process runs, started first when home
/// asks and it doesn't, and its log's whole lines from `from`. With
/// `contain`, one that runs uncontained is stopped first, and one started
/// runs contained.
#[allow(clippy::too_many_arguments)]
pub(crate) fn watch_poll(
    dir: &Path,
    agent: &str,
    monitor: u32,
    command: &str,
    folder: &Path,
    start: bool,
    from: u64,
    contain: bool,
) -> wire::WatchState {
    if !runs::plain_id(agent) {
        return wire::WatchState { error: Some("That isn't an agent of Claktory's.".to_owned()), ..wire::WatchState::default() };
    }
    let log = log(dir, agent, monitor);
    let mut kept_now = kept(dir, agent, monitor).filter(|kept| !monitors::process_ended(kept.pid, Some(kept.started), &log));
    if contain && kept_now.as_ref().is_some_and(|kept| !kept.contained) {
        stop_watch(dir, agent, monitor);
        kept_now = None;
    }
    let mut state = wire::WatchState { running: kept_now.is_some(), ..wire::WatchState::default() };
    if kept_now.is_none() {
        forget(dir, agent, monitor);
    }
    if kept_now.is_none() && start {
        match start_watch(dir, agent, monitor, command, folder, &log, contain) {
            Ok(()) => (state.running, state.started) = (true, true),
            Err(error) => state.error = Some(error),
        }
    }
    // The log is in the agent's folder: opened only as a file of its own.
    let opened = OwnFolder::new(dir.join("agents").join(agent)).open(&log, factory_agent::own_files::How::Read);
    state.size = opened.as_ref().ok().and_then(|file| file.metadata().ok()).map_or(0, |metadata| metadata.len());
    let from = if state.size < from { 0 } else { from };
    (state.lines, state.read_to) = match opened {
        Ok(file) => monitors::read_lines_in(file, from, state.size),
        Err(_) => (Vec::new(), from),
    };
    state
}

fn start_watch(dir: &Path, agent: &str, monitor: u32, command: &str, folder: &Path, log: &Path, contain: bool) -> Result<(), String> {
    made(dir, folder);
    let contained = crate::sandbox::worker_contained(dir, agent, &folders(dir, agent, folder), contain)
        .map_err(|why| format!("{}: {why}", factory_agent::sandbox::REFUSED))?;
    let own = OwnFolder::new(dir.join("agents").join(agent));
    if let Some(parent) = log.parent() {
        OwnFolder::new(dir).create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let environment = [("PATH".to_owned(), std::env::var("PATH").unwrap_or_default())];
    let (mut child, pid) =
        factory_agent::tools::bash::spawn_detached(folder, command, (&own, log), &environment, agent, contained.as_ref())
            .map_err(|error| format!("its command couldn't start: {error}"))?;
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    let kept = Kept { pid, started: factory_agent::clock::now_ms() as i64, contained: contained.is_some() };
    let path = record(dir, agent, monitor);
    let mine = OwnFolder::new(dir);
    let written = path
        .parent()
        .map_or(Ok(()), |parent| mine.create_dir_all(parent))
        .and_then(|()| serde_json::to_vec(&kept).map_err(std::io::Error::other))
        .and_then(|bytes| mine.replace(&path, &bytes, Some(0o600)));
    if let Err(error) = written {
        factory_agent::tools::bash::stop_group(pid);
        return Err(format!("the worker couldn't keep its process: {error}"));
    }
    Ok(())
}

/// StopWatch: stops the watch's process there, if it runs.
pub(crate) fn stop_watch(dir: &Path, agent: &str, monitor: u32) {
    if !runs::plain_id(agent) {
        return;
    }
    if let Some(kept) = kept(dir, agent, monitor)
        && !factory_agent::tools::bash::started_before_boot(kept.started.max(0) as u64)
    {
        factory_agent::tools::bash::stop_group(kept.pid);
    }
    forget(dir, agent, monitor);
}

/// This computer was removed: every watch's process there stops.
pub(crate) fn stop_all(dir: &Path) {
    for (agent, monitor) in watches(dir) {
        stop_watch(dir, &agent, monitor);
    }
}

/// Home contains its agents' commands now: every watch's process there
/// that runs uncontained stops; home's next poll starts it again,
/// contained.
pub(crate) fn stop_uncontained(dir: &Path) {
    for (agent, monitor) in watches(dir) {
        if kept(dir, &agent, monitor).is_some_and(|kept| !kept.contained) {
            stop_watch(dir, &agent, monitor);
        }
    }
}

/// The watches the worker in `dir` keeps, by agent and monitor.
fn watches(dir: &Path) -> Vec<(String, u32)> {
    let mut all = Vec::new();
    for agent in std::fs::read_dir(dir.join("watches")).into_iter().flatten().flatten() {
        let name = agent.file_name().to_string_lossy().into_owned();
        if !runs::plain_id(&name) {
            continue;
        }
        for entry in std::fs::read_dir(agent.path()).into_iter().flatten().flatten() {
            let monitor = entry.path().file_stem().and_then(|stem| stem.to_str()?.strip_prefix('m')?.parse::<u32>().ok());
            all.extend(monitor.map(|monitor| (name.clone(), monitor)));
        }
    }
    all
}
