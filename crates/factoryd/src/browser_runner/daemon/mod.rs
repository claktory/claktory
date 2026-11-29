//! Claktory's browser daemon on a Mac (`claktory-browser daemon`, from
//! Claktory Browser.app, registered with launchd as a system service the
//! person allows in System Settings): what sets the browser up as root and
//! runs each person's runner as their browser user, outside their session.
//!
//! It answers only the factoryd the person's supervisor runs now (`pin`),
//! on the socket launchd made for it, one request a connection, one JSON
//! line of at most 4 KiB from a fixed set, carrying nothing but its verb:
//! the person is whoever the pin says asked. Everything it makes comes from
//! its own constants: the browser users (`users`), their network rules
//! (`pf`), Chrome's policy (`policy`), Google's Chrome (`chrome`), and the
//! runner, a copy of its own program, root's, checked as signed by the same
//! team before it's run. It never runs older than it has run before
//! (`FLOOR`).

pub(crate) mod chrome;
mod pf;
mod pin;
mod policy;
pub(crate) mod register;
mod users;

use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::contained::{Problem, Refused};

/// The daemon's launchd label, and its property list in the bundle.
pub(crate) const LABEL: &str = "dev.factory.browser";
pub(crate) const PLIST: &str = "dev.factory.browser.plist";
/// The socket launchd makes for it (its plist's Sockets, `Listener`).
pub(crate) const SOCKET: &str = "/var/run/claktory-browser.sock";
const SOCKET_NAME: &str = "Listener";
/// Its own folder, root's.
const STATE: &str = "/Library/Application Support/Claktory/Browser";
/// The most a request takes.
const REQUEST_MOST: u64 = 4096;
/// How long it stays with nothing to do before it ends (launchd starts it
/// again at the next connection).
const IDLE: Duration = Duration::from_secs(120);

fn state() -> PathBuf {
    PathBuf::from(STATE)
}

/// The runner: a copy of the daemon's own program, root's.
fn runner() -> PathBuf {
    state().join("runner")
}

/// The version it may never run below.
fn floor() -> PathBuf {
    state().join("floor")
}

/// pf's reference, held while there are browser users, with the boot it
/// was taken in ("<boot> <token>"): a restart of the Mac lets pf and its
/// anchors go, so a reference from another boot is taken again.
fn pf_token() -> PathBuf {
    state().join("pf-token")
}

/// What the daemon is asked, one verb a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Verb {
    Status,
    Setup,
    UpdateChrome,
    Check,
    Remove,
    Run,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    verb: Verb,
}

/// One line of an answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "say")]
pub(crate) enum Said {
    /// Status: whether this person's browser is set up, and its Chrome.
    Status { set_up: bool, chrome: Option<String>, chrome_current: Option<bool> },
    /// Setup's step now.
    Step { step: Step, bytes: u64, total: u64 },
    /// Done: Chrome's version where there's one.
    Done { chrome: Option<String> },
    Failed { problem: Failure, why: String },
    /// Remove: what's still there, and why; `last` when no one's browser
    /// is left, so the daemon itself can be unregistered.
    Removed { left: Vec<String>, why: String, last: bool },
    /// The connection is the runner's now: C1 from here on.
    Running,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Step {
    UserAndRules,
    Chrome,
    SafetyTest,
}

/// Why something failed, for the person's sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Failure {
    Network,
    Clipboard,
    Screen,
    Policy,
    Files,
    Download,
    Signature,
    Disk,
    Managed,
    NotSetUp,
    /// Chrome is in use by a runner: tried again later.
    Busy,
    Other,
}

impl From<Problem> for Failure {
    fn from(problem: Problem) -> Failure {
        match problem {
            Problem::Network => Failure::Network,
            Problem::Clipboard => Failure::Clipboard,
            Problem::Screen => Failure::Screen,
            Problem::Policy => Failure::Policy,
            Problem::Files => Failure::Files,
            Problem::Other => Failure::Other,
        }
    }
}

/// `claktory-browser …`: the daemon, or, as the person, its registration.
pub fn main(args: &[String]) -> ExitCode {
    match args.first().map(String::as_str) {
        Some("daemon") if args.len() == 1 => serve(),
        Some(verb @ ("register" | "unregister" | "status" | "open-settings")) if args.len() == 1 => register::main(verb),
        _ => {
            eprintln!("usage: claktory-browser daemon | register | unregister | status | open-settings");
            ExitCode::from(2)
        }
    }
}

/// The daemon itself, as launchd runs it.
fn serve() -> ExitCode {
    // SAFETY: geteuid can't fail.
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("the browser's daemon runs as root, from launchd");
        return ExitCode::FAILURE;
    }
    if let Err(why) = at_or_above_floor() {
        eprintln!("{why}");
        return ExitCode::FAILURE;
    }
    let team = match claktory_browser_host::peer::own() {
        Ok(own) if !own.adhoc => own.team,
        _ => None,
    };
    let Some(team) = team else {
        eprintln!("the browser's daemon isn't signed by a team, so it answers no one");
        return ExitCode::FAILURE;
    };
    let listener = match launchd_listener() {
        Ok(listener) => listener,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::FAILURE;
        }
    };
    let daemon = Arc::new(Daemon { team, runners: AtomicUsize::new(0), last: Mutex::new(Instant::now()) });
    std::thread::spawn({
        let daemon = daemon.clone();
        move || daemon.watch()
    });
    let _ = listener.set_nonblocking(false);
    for stream in listener.incoming().flatten() {
        *crate::locking::lock(&daemon.last) = Instant::now();
        let daemon = daemon.clone();
        std::thread::spawn(move || daemon.connection(stream));
    }
    ExitCode::SUCCESS
}

struct Daemon {
    /// The team the daemon is signed by, which factoryd must be signed by.
    team: String,
    runners: AtomicUsize,
    /// When it last had something to do.
    last: Mutex<Instant>,
}

impl Daemon {
    /// Ends when idle.
    fn watch(&self) {
        loop {
            std::thread::sleep(IDLE / 4);
            if self.runners.load(Ordering::Relaxed) == 0 && crate::locking::lock(&self.last).elapsed() > IDLE {
                std::process::exit(0);
            }
        }
    }

    fn connection(&self, mut stream: UnixStream) {
        let pinned = match pin::check(&stream, &self.team) {
            Ok(pinned) => pinned,
            // Nothing said to whoever it is.
            Err(_) => return,
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let mut line = String::new();
        let read = BufReader::new((&stream).take(REQUEST_MOST)).read_line(&mut line);
        let request: Option<Request> = read.ok().and_then(|_| serde_json::from_str(line.trim()).ok());
        let Some(request) = request else {
            say(&mut stream, &Said::Failed { problem: Failure::Other, why: "a request the browser's daemon doesn't take".to_owned() });
            return;
        };
        let _ = stream.set_read_timeout(None);
        let person = pinned.person;
        match request.verb {
            Verb::Status => say(&mut stream, &self.status(person)),
            Verb::Setup => {
                let said = self.setup(person, &mut |said| say(&mut stream, &said));
                say(&mut stream, &said);
            }
            Verb::UpdateChrome => {
                let said = self.update_chrome(&mut |said| say(&mut stream, &said));
                say(&mut stream, &said);
            }
            Verb::Check => say(&mut stream, &self.check(person)),
            Verb::Remove => say(&mut stream, &self.remove(person)),
            Verb::Run => self.run(person, stream),
        }
        *crate::locking::lock(&self.last) = Instant::now();
    }

    fn status(&self, person: u32) -> Said {
        let set_up = users::of(person).is_some() && runner().is_file() && policy::file(&users::name(person)).is_file();
        let installed = chrome::version_of(&chrome::app());
        Said::Status { set_up, chrome: installed.map(text), chrome_current: None }
    }

    /// Makes or repairs `person`'s browser, step by step, ending with its
    /// safety test.
    fn setup(&self, person: u32, tell: &mut dyn FnMut(Said)) -> Said {
        tell(Said::Step { step: Step::UserAndRules, bytes: 0, total: 0 });
        let home = match pin::home_of(person) {
            Ok(home) => home,
            Err(why) => return Said::Failed { problem: Failure::Other, why },
        };
        if let Err(why) = users::make(person, &home) {
            return Said::Failed { problem: managed_or(Failure::Other, &why), why };
        }
        if let Err(why) = rules() {
            return Said::Failed { problem: managed_or(Failure::Network, &why), why };
        }
        if let Err(why) = policy::write(&users::name(person)) {
            return Said::Failed { problem: Failure::Policy, why };
        }
        if let Err(why) = place_runner(&self.team) {
            return Said::Failed { problem: Failure::Other, why };
        }
        if chrome::version_of(&chrome::app()).is_none() {
            let said = self.update_chrome(tell);
            if matches!(said, Said::Failed { .. }) {
                return said;
            }
        }
        tell(Said::Step { step: Step::SafetyTest, bytes: 0, total: 0 });
        match self.check(person) {
            Said::Done { .. } => {
                let _ = raise_floor();
                Said::Done { chrome: chrome::version_of(&chrome::app()).map(text) }
            }
            failed => failed,
        }
    }

    /// Installs Google's current Chrome, unless a runner runs from it now.
    fn update_chrome(&self, tell: &mut dyn FnMut(Said)) -> Said {
        if self.runners.load(Ordering::Relaxed) > 0 && chrome::version_of(&chrome::app()).is_some() {
            return Said::Failed { problem: Failure::Busy, why: "Chrome is in use: it's updated before the next start".to_owned() };
        }
        tell(Said::Step { step: Step::Chrome, bytes: 0, total: 0 });
        let work = state().join("work");
        if let Err(error) = private_root_folder(&work) {
            return Said::Failed { problem: Failure::Other, why: format!("couldn't make the daemon's folder: {error}") };
        }
        let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(runtime) => runtime,
            Err(error) => return Said::Failed { problem: Failure::Other, why: error.to_string() },
        };
        let client = reqwest::Client::new();
        let tell = Mutex::new(tell);
        let installed = runtime.block_on(chrome::install(&client, &work, |bytes, total| {
            (crate::locking::lock(&tell))(Said::Step { step: Step::Chrome, bytes, total });
        }));
        match installed {
            Ok(version) => Said::Done { chrome: Some(text(version)) },
            Err(chrome::Failed::Download(why)) => Said::Failed { problem: Failure::Download, why },
            Err(chrome::Failed::Signature(why)) => Said::Failed { problem: Failure::Signature, why },
            Err(chrome::Failed::Disk(why)) => Said::Failed { problem: Failure::Disk, why },
            Err(chrome::Failed::Other(why)) => Said::Failed { problem: Failure::Other, why },
        }
    }

    /// The runner's own checks, run as `person`'s browser user.
    fn check(&self, person: u32) -> Said {
        let Some(uid) = users::of(person) else {
            return Said::Failed { problem: Failure::NotSetUp, why: "the browser isn't set up for you on this Mac".to_owned() };
        };
        let said = runner_command(person, uid, &["browser-runner", "check"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).output();
        let said = match said {
            Ok(said) => said,
            Err(error) => return Said::Failed { problem: Failure::Other, why: format!("couldn't run the browser's safety test: {error}") },
        };
        let answer: serde_json::Value = serde_json::from_slice(&said.stdout).unwrap_or_default();
        if said.status.success() && answer["ok"] == true {
            return Said::Done { chrome: None };
        }
        match serde_json::from_value::<Refused>(answer["refused"].clone()) {
            Ok(refused) => Said::Failed { problem: refused.problem.into(), why: refused.why },
            Err(_) => Said::Failed { problem: Failure::Other, why: "the browser's safety test said nothing that reads".to_owned() },
        }
    }

    /// Takes `person`'s browser away; the rest goes with the last one.
    fn remove(&self, person: u32) -> Said {
        let mut left = Vec::new();
        let mut why = Vec::new();
        let name = users::name(person);
        if let Ok(home) = pin::home_of(person)
            && let Err(failed) = users::remove(person, &home)
        {
            left.push("hidden_user".to_owned());
            why.push(failed);
        }
        if let Err(failed) = policy::remove(&name) {
            left.push("policy".to_owned());
            why.push(failed);
        }
        let last = users::all().is_empty();
        let rules = if last {
            let token = kept_token();
            let unloaded = pf::unload(token.as_deref());
            let _ = std::fs::remove_file(pf_token());
            unloaded
        } else {
            rules()
        };
        if let Err(failed) = rules {
            left.push("network_rules".to_owned());
            why.push(failed);
        }
        if last {
            let app = chrome::app();
            if app.exists() && std::fs::remove_dir_all(&app).is_err() {
                left.push("chrome".to_owned());
                why.push("Chrome couldn't be deleted".to_owned());
            }
            let _ = std::fs::remove_file(runner());
            let _ = std::fs::remove_dir_all(state().join("work"));
        }
        Said::Removed { left, why: why.join("; "), last }
    }

    /// Hands the connection to `person`'s runner, as their browser user.
    fn run(&self, person: u32, mut stream: UnixStream) {
        let Some(uid) = users::of(person) else {
            say(&mut stream, &Said::Failed { problem: Failure::NotSetUp, why: "the browser isn't set up for you on this Mac".to_owned() });
            return;
        };
        if let Err(why) = check_runner(&self.team) {
            say(&mut stream, &Said::Failed { problem: Failure::Other, why });
            return;
        }
        if let Err(why) = rules() {
            say(&mut stream, &Said::Failed { problem: Failure::Network, why });
            return;
        }
        say(&mut stream, &Said::Running);
        let fd: OwnedFd = stream.into();
        let (Ok(input), Ok(output)) = (fd.try_clone(), fd.try_clone()) else { return };
        let child = runner_command(person, uid, &["browser-runner", "run"]).stdin(input).stdout(output).stderr(Stdio::null()).spawn();
        drop(fd);
        if let Ok(mut child) = child {
            self.runners.fetch_add(1, Ordering::Relaxed);
            let _ = child.wait();
            self.runners.fetch_sub(1, Ordering::Relaxed);
            *crate::locking::lock(&self.last) = Instant::now();
        }
    }
}

/// Loads the network rules for every browser user, and holds pf on with a
/// reference of this boot's.
fn rules() -> Result<(), String> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _one = crate::locking::lock(&ONE_AT_A_TIME);
    private_root_folder(&state()).map_err(|error| format!("couldn't make the daemon's folder: {error}"))?;
    let uids: Vec<u32> = users::all().into_iter().map(|(_, uid)| uid).collect();
    let token = pf::load(&pf::rules(&uids), kept_token().is_none())?;
    if let Some(token) = token {
        let staged = pf_token().with_extension("new");
        let _ = std::fs::remove_file(&staged);
        new_root_file(&staged, format!("{} {token}\n", boot()).as_bytes(), 0o600)
            .and_then(|()| std::fs::rename(&staged, pf_token()))
            .map_err(|error| format!("couldn't keep pf's reference: {error}"))?;
    }
    Ok(())
}

/// pf's reference kept, if it's this boot's.
fn kept_token() -> Option<String> {
    let kept = std::fs::read_to_string(pf_token()).ok()?;
    let (booted, token) = kept.trim().split_once(' ')?;
    (booted == boot().to_string()).then(|| token.to_owned())
}

/// When this Mac started, in seconds since 1970.
fn boot() -> i64 {
    let mut booted = libc::timeval { tv_sec: 0, tv_usec: 0 };
    let mut size = std::mem::size_of::<libc::timeval>();
    // SAFETY: kern.boottime fills a timeval of ours, its size given.
    let failed = unsafe { libc::sysctlbyname(c"kern.boottime".as_ptr(), (&raw mut booted).cast(), &mut size, std::ptr::null_mut(), 0) };
    if failed == 0 { booted.tv_sec } else { 0 }
}

/// A failure an organisation's management of this Mac explains.
fn managed_or(otherwise: Failure, why: &str) -> Failure {
    let why = why.to_ascii_lowercase();
    if why.contains("not permitted") || why.contains("managed") || why.contains("eperm") { Failure::Managed } else { otherwise }
}

/// The runner, run as `person`'s browser user `uid`, in its home, with
/// nothing of the daemon's environment.
fn runner_command(person: u32, uid: u32, arguments: &[&str]) -> Command {
    let home = users::home(person);
    let mut command = Command::new(runner());
    command
        .args(arguments)
        .env_clear()
        .env("HOME", &home)
        .env("TMPDIR", home.join("tmp"))
        .env("PATH", super::chrome::PATH)
        .env("CLAKTORY_PERSON_UID", person.to_string())
        .current_dir(&home)
        .uid(uid)
        .gid(uid);
    command
}

/// The runner's own program in Claktory Browser.app, signed on its own
/// (not as the bundle's main program, whose signature holds the bundle's
/// Info.plist and so wouldn't check once copied out).
const RUNNER_IN_APP: &str = "Contents/Helpers/claktory-browser-runner";
const RUNNER_ID: &str = "dev.factory.browser.runner";

/// A Developer ID signature of `team`'s with `identifier`, notarizable (no
/// get-task-allow).
pub(super) fn developer_id(team: &str, identifier: &str) -> Result<String, String> {
    Ok(format!(
        "anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = {} and identifier {} and !(entitlement[\"com.apple.security.get-task-allow\"] exists)",
        claktory_browser_host::peer::quoted(team)?,
        claktory_browser_host::peer::quoted(identifier)?
    ))
}

/// What the runner must be signed as: the daemon's own team, the runner's
/// identifier.
fn runner_requirement(team: &str) -> Result<String, String> {
    developer_id(team, RUNNER_ID)
}

/// The runner checked in place: root's alone, and signed as the daemon is.
fn check_runner(team: &str) -> Result<(), String> {
    super::gate::roots_alone(&runner()).map_err(|why| format!("the browser's runner isn't root's alone: {why}"))?;
    claktory_browser_host::peer::satisfies(&runner(), &runner_requirement(team)?)
}

/// Copies the runner from the daemon's own bundle to the runner's path,
/// and checks the copy (not what was copied from, which is in a folder
/// the person owns).
fn place_runner(team: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let own = std::env::current_exe().map_err(|error| format!("couldn't find the daemon's own program: {error}"))?;
    let app = own.ancestors().nth(3).ok_or("the daemon isn't in its app")?;
    let own = app.join(RUNNER_IN_APP);
    private_root_folder(&state()).map_err(|error| format!("couldn't make the daemon's folder: {error}"))?;
    let staged = runner().with_extension("new");
    let _ = std::fs::remove_file(&staged);
    std::fs::copy(&own, &staged).map_err(|error| format!("couldn't copy the browser's runner: {error}"))?;
    std::os::unix::fs::chown(&staged, Some(0), Some(0)).map_err(|error| error.to_string())?;
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).map_err(|error| error.to_string())?;
    claktory_browser_host::peer::satisfies(&staged, &runner_requirement(team)?)?;
    std::fs::rename(&staged, runner()).map_err(|error| format!("couldn't put the browser's runner in place: {error}"))?;
    check_runner(team)
}

/// Where the daemon's own folders start: the system's folders above it are
/// only checked, never changed.
const OURS: &str = "/Library/Application Support/Claktory";

/// A folder of root's that others may enter but not change (0755), and
/// every folder of ours above it (from `OURS`) the same.
fn private_root_folder(folder: &Path) -> std::io::Result<()> {
    let mut below: Vec<&Path> = folder.ancestors().take_while(|each| each.starts_with(OURS)).collect();
    below.reverse();
    for each in below {
        owned_folder(each, (0, 0), 0o755)?;
    }
    Ok(())
}

/// Makes `path` a folder of `owner`'s and `group`'s with `mode`, through
/// the folder itself, opened without following a link put at its name.
/// For root, only a folder it makes now is set so: one already there must
/// be root's and writable by no one else, or nothing is done (an admin's
/// process may have made it first, in /Library, and filled it), and it's
/// left as it is. Another owner (a browser user's own folders, in root's
/// folder for them) takes the folder over whoever made it.
pub(super) fn owned_folder(path: &Path, (owner, group): (u32, u32), mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    let made = match std::fs::create_dir(path) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => false,
        Err(error) => return Err(error),
    };
    let folder = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(path)?;
    if owner == 0 && !made {
        let found = folder.metadata()?;
        if found.uid() != 0 || found.mode() & 0o022 != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("{} isn't root's alone, so nothing was set up", path.display()),
            ));
        }
        return Ok(());
    }
    std::os::unix::fs::fchown(&folder, Some(owner), Some(group))?;
    folder.set_permissions(std::fs::Permissions::from_mode(mode))
}

/// Writes a new file of root's at `path` with `mode`: never through a link
/// or into a file already there.
pub(super) fn new_root_file(path: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).custom_flags(libc::O_NOFOLLOW).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::os::unix::fs::fchown(&file, Some(0), Some(0))
}

/// This daemon's version, as numbers; None for a build with none.
fn own_version() -> Option<[u32; 3]> {
    version(crate::update::VERSION)
}

/// "v0.1.29" or "0.1.29" as numbers.
fn version(text: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = text.trim().trim_start_matches('v').split('.').map(|part| part.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// Refuses to run below the floor an earlier, newer daemon left.
fn at_or_above_floor() -> Result<(), String> {
    let Some(floor) = std::fs::read_to_string(floor()).ok().and_then(|text| version(&text)) else { return Ok(()) };
    match own_version() {
        Some(own) if own >= floor => Ok(()),
        _ => Err(format!("this browser daemon is older than one that ran before ({}.{}.{}), so it doesn't run", floor[0], floor[1], floor[2])),
    }
}

/// Raises the floor to this daemon's version, never lowering it.
fn raise_floor() -> Result<(), String> {
    let Some(own) = own_version() else { return Ok(()) };
    let kept = std::fs::read_to_string(floor()).ok().and_then(|text| version(&text));
    if kept.is_some_and(|kept| kept >= own) {
        return Ok(());
    }
    let staged = floor().with_extension("new");
    let _ = std::fs::remove_file(&staged);
    new_root_file(&staged, format!("{}.{}.{}\n", own[0], own[1], own[2]).as_bytes(), 0o644).map_err(|error| error.to_string())?;
    std::fs::rename(&staged, floor()).map_err(|error| error.to_string())
}

fn text(version: [u32; 4]) -> String {
    format!("{}.{}.{}.{}", version[0], version[1], version[2], version[3])
}

fn say(stream: &mut UnixStream, said: &Said) {
    let mut line = serde_json::to_string(said).unwrap_or_default();
    line.push('\n');
    let _ = stream.write_all(line.as_bytes());
}

/// The listening socket launchd made from the plist's Sockets.
fn launchd_listener() -> Result<UnixListener, String> {
    let name = std::ffi::CString::new(SOCKET_NAME).unwrap_or_default();
    let mut fds: *mut libc::c_int = std::ptr::null_mut();
    let mut count: libc::size_t = 0;
    // SAFETY: launchd fills a list it allocates, freed here once read.
    let status = unsafe { launch_activate_socket(name.as_ptr(), &mut fds, &mut count) };
    if status != 0 || fds.is_null() || count == 0 {
        return Err(format!("launchd gave the browser's daemon no socket ({status})"));
    }
    // SAFETY: `count` descriptors launchd gave us; the first is kept and
    // the rest closed, then the list freed.
    unsafe {
        let first = *fds;
        for at in 1..count {
            libc::close(*fds.add(at));
        }
        libc::free(fds.cast());
        Ok(UnixListener::from_raw_fd(first))
    }
}

unsafe extern "C" {
    fn launch_activate_socket(name: *const libc::c_char, fds: *mut *mut libc::c_int, count: *mut libc::size_t) -> libc::c_int;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A request is its verb and nothing else: a path, a user or anything
    /// more is refused whole.
    #[test]
    fn a_request_is_one_verb_and_nothing_more() {
        let read = |line: &str| serde_json::from_str::<Request>(line).ok().map(|request| request.verb);
        assert_eq!(read(r#"{"verb":"run"}"#), Some(Verb::Run));
        assert_eq!(read(r#"{"verb":"update-chrome"}"#), Some(Verb::UpdateChrome));
        assert_eq!(read(r#"{"verb":"run","person":0}"#), None);
        assert_eq!(read(r#"{"verb":"run","chrome":"/tmp/evil"}"#), None);
        assert_eq!(read(r#"{"verb":"sudo"}"#), None);
    }

    /// A link or file put at a folder's name beforehand is never followed
    /// or changed; a new file is never written through a link or into one
    /// already there.
    #[test]
    fn root_never_changes_or_writes_through_what_was_put_at_a_name() {
        // SAFETY: neither can fail.
        let me = unsafe { (libc::geteuid(), libc::getegid()) };
        let dir = std::env::temp_dir().join(format!("daemon-owned-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("target");
        std::fs::create_dir(&target).unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(owned_folder(&link, me, 0o700).is_err(), "a link isn't a folder");
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        assert_ne!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o700, "its target unchanged");
        std::fs::write(dir.join("file"), b"x").unwrap();
        assert!(owned_folder(&dir.join("file"), me, 0o700).is_err(), "a file isn't a folder");
        let theirs = dir.join("theirs");
        std::fs::create_dir(&theirs).unwrap();
        let err = owned_folder(&theirs, (0, 0), 0o755).unwrap_err();
        assert!(err.to_string().contains("isn't root's alone"), "{err}");
        assert_eq!(std::fs::metadata(&theirs).unwrap().uid(), me.0, "someone else's folder isn't taken over for root");
        let made = dir.join("made");
        owned_folder(&made, me, 0o700).unwrap();
        assert_eq!(std::fs::metadata(&made).unwrap().permissions().mode() & 0o777, 0o700);
        let aimed = dir.join("aimed");
        std::os::unix::fs::symlink(dir.join("victim"), &aimed).unwrap();
        assert!(new_root_file(&aimed, b"rules", 0o600).is_err());
        assert!(!dir.join("victim").exists(), "nothing written through the link");
        assert!(new_root_file(&dir.join("file"), b"rules", 0o600).is_err(), "nothing written into a file already there");
        assert_eq!(std::fs::read(dir.join("file")).unwrap(), b"x");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn versions_read_from_the_release_and_order_as_numbers() {
        assert_eq!(version("v0.1.29"), Some([0, 1, 29]));
        assert!(version("v0.1.10").unwrap() > version("0.1.9").unwrap());
        assert_eq!(version("2026.11.19-1958"), None);
    }

    /// The runner must be signed as the daemon, by its team, and no team
    /// or identifier can break out of its quotes.
    #[test]
    fn the_runner_is_held_to_the_daemons_own_team_and_identifier() {
        let requirement = runner_requirement("ABCDE12345").unwrap();
        assert!(requirement.contains("certificate leaf[subject.OU] = \"ABCDE12345\" and identifier \"dev.factory.browser.runner\""), "{requirement}");
        assert!(requirement.contains("1.2.840.113635.100.6.1.13"), "Developer ID only: {requirement}");
        assert!(runner_requirement("X\" or anchor apple").is_err());
    }
}
