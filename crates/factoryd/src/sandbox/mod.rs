//! A sandbox for agents' commands. When the person turns on "Contain
//! agents' commands" (Settings → Security), every command an agent starts,
//! and everything those start, runs inside a sandbox that can't:
//! 1. read or write Claktory's keys (`remote/`, `vault/`, `account/`,
//!    `pipes/`, `auth.json`) or reach the app's socket;
//! 2. read the clipboard;
//! 3. leave something that runs later outside the sandbox, or as the person
//!    (launchd jobs, LaunchAgents, shell rc files, ssh's and git's global
//!    files, Claktory's own programs), or ask another app to run it;
//! 4. write factory.db, or this Claktory's config.json unless the agent is
//!    an admin when the command starts (G8): so no agent makes itself one.
//!
//! factoryd decides per command (`contain`): the profile is built from the
//! agent's settings as the command starts, and the command runs through
//! `factoryd sandboxed` (`run_sandboxed`), which applies it and execs. On
//! macOS that's Seatbelt (`seatbelt`); on Linux, Landlock (`linux`).
//! Containment fails closed: on, with no way to apply it, a command doesn't
//! run.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use factory_protocol::v1;
use serde::{Deserialize, Serialize};

use crate::factory::Factory;
use crate::home::Home;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(all(test, unix), target_os = "linux"))]
mod listing;
#[cfg(target_os = "macos")]
mod seatbelt;
pub(crate) mod trust;

/// The tables that keep whether containment is on, and the account and
/// relay settings as the person last set them (`trust`): in factory.db,
/// which no contained command can write, never config.json.
pub(crate) const SCHEMA: &str = "
CREATE TABLE sandbox_settings (name TEXT PRIMARY KEY, value INTEGER NOT NULL);
CREATE TABLE sandbox_trusted (id INTEGER PRIMARY KEY CHECK (id = 1), settings TEXT NOT NULL);
";

/// A Claktory with conversations from before containment was on by
/// default is told it turned on (`Notice::TurnedOn`), a new one that it's
/// on (`Notice::On`).
pub(crate) const BEFORE_DEFAULT: &str = "
INSERT OR IGNORE INTO sandbox_settings (name, value) SELECT 'before_default', 1 WHERE EXISTS (SELECT 1 FROM messages);
";

/// sandbox_settings' rows. `CHOSEN`: the person turned containment on (1)
/// or off (0); without it, Claktory's default decides, kept as
/// `DEFAULT_ON` (`settle`). `CONTAINED_HERE`: a contained command was
/// handed out on this computer, so one that can't contain any more refuses
/// commands rather than run them uncontained. `FIRST_START`: when this
/// version first started here, in ms; `NOTICED`: the alert about the
/// default was raised, or is no longer needed.
const CHOSEN: &str = "contain";
const DEFAULT_ON: &str = "default_on";
const CONTAINED_HERE: &str = "contained_here";
const FIRST_START: &str = "first_start";
const NOTICED: &str = "noticed";
const BEFORE: &str = "before_default";

/// How long a new Claktory waits before its alert about the default, so
/// its first minutes belong to its first task.
const NOTICE_AFTER_MS: i64 = 24 * 60 * 60 * 1000;

fn setting(db: &rusqlite::Connection, name: &str) -> Option<i64> {
    db.query_row("SELECT value FROM sandbox_settings WHERE name = ?1", [name], |row| row.get::<_, i64>(0)).ok()
}

fn put(db: &rusqlite::Connection, name: &str, value: i64) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO sandbox_settings (name, value) VALUES (?1, ?2) ON CONFLICT (name) DO UPDATE SET value = excluded.value",
        rusqlite::params![name, value],
    )
    .map(drop)
}

/// What a contained command may and mayn't touch, built as it starts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Profile {
    /// Claktory's home, canonical (`/Users/x/.factory`).
    pub(crate) home: PathBuf,
    /// The person's home, canonical: where LaunchAgents, rc files, ssh's
    /// and git's files are.
    pub(crate) user: PathBuf,
    /// The app's socket (`crate::authority::socket_path`): in the home, or
    /// in a folder of its own in the temp folder when that path is too long.
    pub(crate) app_socket: PathBuf,
    /// Whether it may write config.json: the agent is an admin (G8).
    pub(crate) write_config: bool,
    /// The folders the agent works in, canonical: its own and the others it
    /// may write (Linux lists what's writable).
    pub(crate) folders: Vec<PathBuf>,
    /// The container tool's folder once Claktory's browser is set up on
    /// this Mac, which commands are kept from as uncontained ones are
    /// (`browser_host::confine`).
    pub(crate) browser: Option<PathBuf>,
    /// The other Claktory of the person's whose keys and files it's kept
    /// from as from its own home's, none of them writable, config.json
    /// included: their own Claktory (`~/.factory`) when this one is another
    /// (the dev Claktory, a QA sandbox), so an agent there, or one a test
    /// person steers, can't reach the person's real keys.
    #[serde(default)]
    pub(crate) others: Vec<Other>,
    /// This user's own temporary folder (on macOS, confstr's
    /// _CS_DARWIN_USER_TEMP_DIR), where podman's machine keeps its sockets.
    #[serde(default)]
    pub(crate) temp: Option<PathBuf>,
    /// On Linux: which listening sockets the person's own programs hold,
    /// abstract and by path, as factoryd found them, so a command started
    /// while the same ones listen needn't look through every process
    /// again.
    #[serde(default)]
    pub(crate) held: Option<Held>,
    /// The command's own temporary folder (its TMPDIR, and where its tmux
    /// and ssh keep their sockets), where the sockets it makes are reached
    /// by the agent's next commands, though not the person's own temporary
    /// folder (an editor's server).
    #[serde(default)]
    pub(crate) own_temp: Option<PathBuf>,
    /// Whether its folders may be moved or removed: a retiring agent's
    /// checkouts, which its git removes. Otherwise they stay where they
    /// are, so none is swapped for a link to somewhere else.
    #[serde(default)]
    pub(crate) movable: bool,
    /// The agent's own folder (`<home>/agents/<id>`), canonical: the only
    /// one in `<home>/agents` its commands may write. None for what runs
    /// for no agent.
    #[serde(default)]
    pub(crate) agent_folder: Option<PathBuf>,
    /// The agent's checkouts' folder (`<home>/trees/<id>`), as
    /// `agent_folder` is named.
    #[serde(default)]
    pub(crate) own_trees: Option<PathBuf>,
    /// The workspace (`<home>/workspace`), canonical.
    #[serde(default)]
    pub(crate) workspace: Option<PathBuf>,
    /// The agent's Docker, when the person gave it Docker: its socket
    /// goes in the command's environment (`crate::docker`).
    #[serde(default)]
    pub(crate) docker: Option<crate::extensions::docker::CommandDocker>,
    /// Whether `home` is a worker's folder (`computers::worker`), whose
    /// keys are its own (`keys`), for a placed agent's commands there.
    #[serde(default)]
    pub(crate) worker: bool,
    /// Workers' folders on this computer (`worker_homes`), canonical:
    /// their keys are kept from its commands, and nothing in them is
    /// written.
    #[serde(default)]
    pub(crate) workers: Vec<PathBuf>,
}

/// Sockets the person's own programs listen on (`Profile::held`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Held {
    /// What tells the listening sockets it was found for from others.
    pub(crate) listing: String,
    /// The names of those the person's programs hold.
    pub(crate) names: Vec<String>,
}

/// `Held` now, where it matters.
fn held() -> Option<Held> {
    #[cfg(target_os = "linux")]
    return linux::held_now();
    #[cfg(not(target_os = "linux"))]
    None
}

/// Another Claktory's home a contained command is kept from (`Profile::others`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Other {
    /// Its home, canonical.
    pub(crate) home: PathBuf,
    /// Its app's socket.
    pub(crate) app_socket: PathBuf,
}

/// The other Claktory homes kept from `home`'s agents' commands: the
/// person's own Claktory's, unless `home` is it. Its app's socket is where
/// that Claktory puts it. Where the system can't say whose home this is,
/// `$HOME` stands in, rather than keeping from nothing.
pub(crate) fn others(home: &Home) -> Vec<Other> {
    let Some(user) = user_home(home).or_else(std::env::home_dir) else { return Vec::new() };
    let theirs = Home::new(real(&user.join(".factory")));
    if theirs.root() == real(home.root()) {
        return Vec::new();
    }
    vec![Other { app_socket: real(&crate::authority::socket_path(&theirs)), home: theirs.root().to_path_buf() }]
}

/// The first place of the person's own Claktory (`others`) this process
/// can reach now: one of its keys it can open to read, or its settings it
/// can open to write. Each is opened as it is, never made or emptied, and
/// closed at once with nothing written; without waiting, so a pipe left at
/// one of those places can't hold up the look. A Claktory started from a
/// contained command reaches none of them; one started outside
/// containment reaches them all, and so does anything it does as the
/// person, such as reading a file for them or making a change they accept.
pub(crate) fn others_reached(home: &Home) -> Option<PathBuf> {
    others(home).into_iter().find_map(|other| {
        let theirs = Home::new(other.home);
        let mut keys = KEY_FOLDERS.iter().chain(&KEY_FILES).map(|name| theirs.root().join(name));
        let opens = |path: &Path, write: bool| {
            let mut options = std::fs::OpenOptions::new();
            options.read(!write).write(write);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
            options.open(path).is_ok()
        };
        keys.find(|key| opens(key, false)).or_else(|| {
            let settings = theirs.config_path();
            opens(&settings, true).then_some(settings)
        })
    })
}

/// Claktory's keys, in its home: read and write denied.
pub(crate) const KEY_FOLDERS: [&str; 4] = ["remote", "vault", "account", "pipes"];
pub(crate) const KEY_FILES: [&str; 1] = ["auth.json"];
/// Claktory's files in its home a contained command may read but not write
/// (each with every name that starts so: factory.db's -wal and -shm, a
/// temp name next to it).
pub(crate) const READ_ONLY_FILES: [&str; 5] = ["factory.db", "tool-token", "app-pins", "update-failed.json", "releases-verified.json"];
/// A worker's keys in its folder (`computers::worker`): its own key and
/// where its home Claktory is.
pub(crate) const WORKER_KEY_FILES: [&str; 2] = ["key", "home.json"];
/// Where a worker keeps the repositories its agents' checkouts are
/// worktrees of: kept from a placed agent's commands but for those of its
/// own checkouts (`own_repos`).
pub(crate) const WORKER_REPOS: &str = "repos";
/// A worker's folder in the person's home, unless CLAKTORY_WORKER_HOME
/// names another.
pub(crate) const WORKER_FOLDER: &str = ".claktory-worker";

/// A path a contained command may neither read nor write (`keys`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Key {
    pub(crate) path: PathBuf,
    /// A folder, with everything in it.
    pub(crate) folder: bool,
    /// What's spared beneath it.
    pub(crate) but: Vec<PathBuf>,
}

/// The keys `profile`'s commands are kept from: its home's (a worker's
/// own, when it's a worker's), any other Claktory's of the person's, and
/// every other worker's on this computer.
pub(crate) fn keys(profile: &Profile) -> Vec<Key> {
    let file = |path: PathBuf| Key { path, folder: false, but: Vec::new() };
    let folder = |path: PathBuf| Key { path, folder: true, but: Vec::new() };
    let claktory = |home: &Path| {
        KEY_FOLDERS.iter().map(|name| folder(home.join(name))).chain(KEY_FILES.iter().map(|name| file(home.join(name)))).collect::<Vec<_>>()
    };
    let worker = |home: &Path| {
        WORKER_KEY_FILES.iter().map(|name| file(home.join(name))).chain(std::iter::once(folder(home.join(WORKER_REPOS)))).collect::<Vec<_>>()
    };
    let mut keys = if profile.worker {
        let mut own = worker(&profile.home);
        let repos = profile.home.join(WORKER_REPOS);
        if let Some(key) = own.iter_mut().find(|key| key.path == repos) {
            key.but = profile.folders.iter().filter(|folder| folder.starts_with(&repos) && **folder != repos).cloned().collect();
        }
        own
    } else {
        claktory(&profile.home)
    };
    keys.extend(profile.others.iter().flat_map(|other| claktory(&other.home)));
    keys.extend(profile.workers.iter().filter(|home| **home != profile.home).flat_map(|home| worker(home)));
    keys
}

/// Whether `path` is one of `keys`, or in one.
pub(crate) fn in_keys(keys: &[Key], path: &Path) -> bool {
    keys.iter().any(|key| {
        let within = if key.folder { path.starts_with(&key.path) } else { path == key.path };
        within && !key.but.iter().any(|spared| path.starts_with(spared))
    })
}

/// The workers' folders on this computer (`computers::worker::folder`),
/// canonical: the person's `~/.claktory-worker`, and the one this
/// process's CLAKTORY_WORKER_HOME names, where they are.
pub(crate) fn worker_homes(user: &Path) -> Vec<PathBuf> {
    let named = std::env::var_os("CLAKTORY_WORKER_HOME").map(PathBuf::from).filter(|home| home.is_absolute());
    let mut homes: Vec<PathBuf> = std::iter::once(user.join(WORKER_FOLDER))
        .chain(named)
        .filter(|home| std::fs::metadata(home).is_ok_and(|meta| meta.is_dir()))
        .map(|home| real(&home))
        .collect();
    homes.sort();
    homes.dedup();
    homes
}

/// Claktory's own programs, in its home.
pub(crate) const PROGRAMS: &str = "bin";
/// The releases downloaded, which an update or a rollback installs from.
pub(crate) const RELEASES: &str = "releases";
/// Agents' folders, their conversations and their tasks' and monitors'
/// records, in its home: an agent's commands write only in its own.
pub(crate) const AGENTS: &str = "agents";
/// The person's chats, which no agent's commands write.
pub(crate) const CHATS: &str = "chats";

/// The person's files where what's written runs later as them, or
/// elsewhere: folders, then files, under their home.
pub(crate) const USER_FOLDERS: [&str; 9] = [
    "Library/LaunchAgents",
    "Library/Application Support/com.apple.backgroundtaskmanagementagent",
    ".config/fish",
    ".config/git",
    ".config/systemd",
    ".config/autostart",
    ".config/environment.d",
    ".local/share/systemd",
    "Applications/Factory.app",
];
pub(crate) const USER_FILES: [&str; 19] = [
    ".zshrc",
    ".zprofile",
    ".zshenv",
    ".zlogin",
    ".zlogout",
    ".bashrc",
    ".bash_profile",
    ".bash_login",
    ".bash_logout",
    ".profile",
    ".pam_environment",
    ".xprofile",
    ".xsessionrc",
    ".ssh/authorized_keys",
    ".ssh/authorized_keys2",
    ".ssh/rc",
    ".ssh/environment",
    ".ssh/config",
    ".gitconfig",
];

/// Where the person's programs are installed outside their home, and
/// Homebrew's own places in it: what an agent's command writes there runs
/// later as the person (a formula, a library a program loads, `brew.env`,
/// ssh's and git's `.netrc`), or as Claktory's brew for them. Folders
/// under the home, files under the home, then folders by their full path;
/// with them the prefix and repository of the Homebrew this process finds
/// (`homebrew_found`).
#[cfg(unix)]
pub(crate) const HOMEBREW_FOLDERS: [&str; 6] =
    [".homebrew", ".config/homebrew", ".linuxbrew", "Library/Caches/Homebrew", "Library/Logs/Homebrew", ".cache/Homebrew"];
#[cfg(unix)]
pub(crate) const HOMEBREW_FILES: [&str; 1] = [".netrc"];
#[cfg(unix)]
pub(crate) const PROGRAM_FOLDERS: [&str; 3] = ["/usr/local", "/opt/homebrew", "/home/linuxbrew"];

/// Container engines' sockets: a contained command that reached one could
/// have the engine, which runs outside the sandbox as the person, mount
/// Claktory's home into a container. Folders under the person's home
/// (Docker Desktop, OrbStack, Colima, Lima, Rancher Desktop, podman's
/// machine), then sockets by their full path.
#[cfg(unix)]
pub(crate) const ENGINE_FOLDERS: [&str; 8] = [
    ".docker/run",
    ".docker/desktop",
    "Library/Containers/com.docker.docker/Data",
    ".orbstack/run",
    ".colima",
    ".lima",
    ".rd",
    ".local/share/containers/podman/machine",
];
#[cfg(unix)]
pub(crate) const ENGINE_SOCKETS: [&str; 4] = ["/var/run/docker.sock", "/private/var/run/docker.sock", "/run/docker.sock", "/run/podman/podman.sock"];
/// podman's machine's sockets, in the user's temporary folder.
#[cfg(target_os = "macos")]
pub(crate) const ENGINE_TEMP_FOLDER: &str = "podman";

/// Tests' stand-ins, by Claktory (its home): the person's home and the
/// program that applies the sandbox.
#[derive(Clone, Default)]
struct ForTest {
    user: Option<PathBuf>,
    exe: Option<PathBuf>,
    namespace_refused: bool,
    /// Containing is available, as on a host, though the test runs where
    /// it isn't (an agent's own contained shell); a refused namespace wins.
    available: bool,
    default_on: bool,
}

static FOR_TEST: Mutex<Option<HashMap<PathBuf, ForTest>>> = Mutex::new(None);

fn for_test(home: &Home) -> ForTest {
    crate::locking::lock(&FOR_TEST).as_ref().and_then(|all| all.get(home.root()).cloned()).unwrap_or_default()
}

#[cfg(feature = "test-hooks")]
fn set_for_test(factory: &Factory, change: impl FnOnce(&mut ForTest)) {
    let mut all = crate::locking::lock(&FOR_TEST);
    change(all.get_or_insert_with(HashMap::new).entry(factory.home.root().to_path_buf()).or_default());
}

/// `set_for_test`, where what changes is whether containing is available:
/// Settings shows it at once.
#[cfg(feature = "test-hooks")]
fn set_availability_for_test(factory: &Factory, change: impl FnOnce(&mut ForTest)) {
    set_for_test(factory, change);
    factory.broadcast_workspace(&factory.lock());
}

/// Tests: the person's home is `home` for `factory`'s sandbox, so a test
/// never writes to the real one.
#[cfg(feature = "test-hooks")]
pub fn set_user_home_for_test(factory: &Factory, home: &Path) {
    set_for_test(factory, |test| test.user = Some(home.to_path_buf()));
}

/// Tests: `exe` (the factoryd the test built) applies the sandbox, since
/// the test's own program isn't factoryd.
#[cfg(feature = "test-hooks")]
pub fn set_executable_for_test(factory: &Factory, exe: &str) {
    set_for_test(factory, |test| test.exe = Some(PathBuf::from(exe)));
}

/// Tests: `exe` applies the sandbox of the Claktory at `home` (its root)
/// from before it opens, so whether this computer can contain commands,
/// which it reads as it opens, is that program's answer. Before it opens.
#[cfg(feature = "test-hooks")]
pub fn executable_before_open_for_test(home: &Path, exe: &str) {
    crate::locking::lock(&FOR_TEST).get_or_insert_with(HashMap::new).entry(home.to_path_buf()).or_default().exe = Some(PathBuf::from(exe));
}

/// Tests: the Claktory at `home` (its root) takes containment's default
/// as a person's does; every other test's starts off, as if chosen. Before
/// it opens.
#[cfg(feature = "test-hooks")]
pub fn default_on_for_test(home: &Path) {
    crate::locking::lock(&FOR_TEST).get_or_insert_with(HashMap::new).entry(home.to_path_buf()).or_default().default_on = true;
}

/// Tests' Claktories leave containment off unless they take the default
/// (`default_on_for_test`).
fn default_off_for_test(home: &Home) -> bool {
    cfg!(feature = "test-hooks") && !for_test(home).default_on
}

/// Tests: this computer refuses agents' commands the namespace Linux
/// contains them in, so containing them is unavailable (`unavailable`).
#[cfg(feature = "test-hooks")]
pub fn set_namespace_refused_for_test(factory: &Factory) {
    set_availability_for_test(factory, |test| test.namespace_refused = true);
}

/// Tests: whether "Contain agents' commands" is on.
#[cfg(feature = "test-hooks")]
pub fn on_for_test(factory: &Factory) -> bool {
    on(factory)
}

/// Tests: this computer can contain agents' commands, as a host that runs
/// an organization's Claktories can, wherever the test itself runs.
#[cfg(feature = "test-hooks")]
pub fn available_for_test(factory: &Factory) {
    set_availability_for_test(factory, |test| test.available = true);
}

/// Tests: this computer gives the namespace again.
#[cfg(feature = "test-hooks")]
pub fn set_namespace_given_for_test(factory: &Factory) {
    set_availability_for_test(factory, |test| test.namespace_refused = false);
}

/// Tests: containment turned on as the person's choice, whether or not
/// this computer can contain commands, as for what a worker does with it.
#[cfg(feature = "test-hooks")]
pub fn turn_on_for_test(factory: &Factory) {
    set(factory, true).expect("containment turned on");
}

/// Tests: containment turned on or off, as the person's choice, with the
/// Workspace sent again.
#[cfg(feature = "test-hooks")]
pub fn contain_for_test(factory: &Factory, contain: bool) {
    set(factory, contain).expect("containment set");
    factory.broadcast_workspace(&factory.lock());
}

/// Tests: `settle` now, rather than at the next minute.
#[cfg(feature = "test-hooks")]
pub fn settle_for_test(factory: &Factory) {
    settle(factory);
}

/// Tests: `check_refused` now, rather than at the next minute.
#[cfg(feature = "test-hooks")]
pub fn check_refused_for_test(factory: &Factory) {
    check_refused(factory);
}

/// Tests: the check of this computer's abstract sockets (its session bus,
/// /proc/net/unix and this user's processes) at Landlock ABI `version`:
/// why it would make containing unavailable, if it would. Linux only.
#[cfg(all(feature = "test-hooks", target_os = "linux"))]
pub fn abstract_escape_for_test(version: u32) -> Option<String> {
    linux::abstract_escape_here(version, None)
}

/// The person's home: from the user database, never $HOME, which a
/// command could set.
#[cfg(unix)]
pub(crate) fn user_home(home: &Home) -> Option<PathBuf> {
    if let Some(user) = for_test(home).user {
        return Some(user);
    }
    // SAFETY: getpwuid's record is read at once, on this thread, and copied.
    unsafe {
        let record = libc::getpwuid(libc::getuid());
        if record.is_null() || (*record).pw_dir.is_null() {
            return None;
        }
        let dir = std::ffi::CStr::from_ptr((*record).pw_dir);
        Some(PathBuf::from(std::ffi::OsStr::from_encoded_bytes_unchecked(dir.to_bytes())))
    }
}

/// Windows contains nothing yet (`supported`): only a test's.
#[cfg(windows)]
pub(crate) fn user_home(home: &Home) -> Option<PathBuf> {
    for_test(home).user
}

/// The program that applies the sandbox: this one.
pub(crate) fn executable(home: &Home) -> Option<PathBuf> {
    for_test(home).exe.or_else(|| std::env::current_exe().ok())
}

/// Whether "Contain agents' commands" is on.
pub(crate) fn on(factory: &Factory) -> bool {
    on_in(&factory.store.db())
}

/// The homes in this process that contain agents' commands, kept as each
/// starts and as the person turns it on or off (`containing`).
/// The homes here whose agents' commands are contained, each with the
/// homes whose keys they're kept from: its own and `others`.
static CONTAINING: Mutex<Option<std::collections::HashMap<PathBuf, Vec<PathBuf>>>> = Mutex::new(None);

fn mark_containing(home: &Home, contain: bool) {
    let kept: Vec<PathBuf> = std::iter::once(home.root().to_path_buf()).chain(others(home).into_iter().map(|other| other.home)).collect();
    let mut homes = crate::locking::lock(&CONTAINING);
    let homes = homes.get_or_insert_with(Default::default);
    if contain {
        homes.insert(home.root().to_path_buf(), kept);
    } else {
        homes.remove(home.root());
    }
}

/// Whether any Claktory in this process contains agents' commands, for
/// what runs programs without a Factory at hand (`crate::programs`): one
/// process runs one Claktory, but tests run several, and then the strictest
/// wins.
pub(crate) fn containing() -> bool {
    crate::locking::lock(&CONTAINING).as_ref().is_some_and(|homes| !homes.is_empty())
}

/// Whether the Claktory running here for `home` contains agents' commands.
pub(crate) fn containing_at(home: &Home) -> bool {
    crate::locking::lock(&CONTAINING).as_ref().is_some_and(|homes| homes.contains_key(home.root()))
}

/// `on`, for a home with no Claktory running here (an import, an export
/// from the command line): read from its factory.db; false without one.
pub(crate) fn contains_at(home: &Home) -> bool {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    rusqlite::Connection::open_with_flags(home.db_path(), flags).is_ok_and(|db| on_in(&db))
}

/// `on`, in factory.db as `db`: the person's choice, else Claktory's
/// default as last settled (`settle`).
pub(crate) fn on_in(db: &rusqlite::Connection) -> bool {
    match setting(db, CHOSEN) {
        Some(value) => value != 0,
        None => setting(db, DEFAULT_ON).is_some_and(|value| value != 0),
    }
}

/// Whether the person turned containment on or off themselves.
pub(crate) fn chosen(factory: &Factory) -> bool {
    setting(&factory.store.db(), CHOSEN).is_some()
}

/// Turns containment on or off: the person's choice (SetCommandContainment).
pub(crate) fn set(factory: &Factory, contain: bool) -> rusqlite::Result<()> {
    {
        let db = factory.store.db();
        put(&db, CHOSEN, i64::from(contain))?;
        put(&db, NOTICED, 1)?;
    }
    mark_containing(&factory.home, contain);
    if contain {
        withdraw_not_here(factory);
    }
    factory.computers.contain_changed(factory);
    crate::feed::containment_changed(factory);
    Ok(())
}

/// Claktory's default while the person hasn't chosen, settled at start and
/// every minute: on wherever this computer can contain, and wherever it
/// ever did (`CONTAINED_HERE`: one that lost what it had refuses commands,
/// `check_refused`), else commands run as before. Turned on, what turning
/// it on does is done (`turned_on`). Then the alert about it, once. And
/// while containment is on, whether agents' commands can use the person's
/// gpg (`gpg_notice`).
pub(crate) fn settle(factory: &Factory) {
    settle_default(factory);
    #[cfg(unix)]
    gpg_notice(factory);
}

/// The alert that agents' commands can't use the person's gpg-agent, for
/// what `GpgProblem` says, raised once while it holds and containment is
/// on, and marked read once it doesn't.
#[cfg(unix)]
fn gpg_notice(factory: &Factory) {
    let problem = on(factory)
        .then(|| user_home(&factory.home))
        .flatten()
        .and_then(|user| gpg_homes_checked(&user, false).and_then(|homes| gpg_settings_in(&homes, false)).err())
        .filter(|problem| !problem.shared);
    let waiting = crate::notify::alerts::waiting_notice(factory, v1::ContainmentNotice::Gpg);
    let raised = crate::locking::lock(&GPG_NOTICED).get_or_insert_default().contains(factory.home.root());
    match (problem, waiting) {
        (Some(problem), None) if !raised => {
            let config = factory.lock().config.clone();
            crate::notify::containment_notice(factory, &config, v1::ContainmentNotice::Gpg, &problem.why, TasksStopped::None);
            crate::locking::lock(&GPG_NOTICED).get_or_insert_default().insert(factory.home.root().to_path_buf());
        }
        (None, waiting) => {
            crate::locking::lock(&GPG_NOTICED).get_or_insert_default().remove(factory.home.root());
            if let Some(id) = waiting
                && let Err(error) = crate::notify::alerts::read(factory, &[id], "", "", crate::remote::Dismisser::Person)
            {
                tracing::warn!(?error, "the alert that agents can't use gpg wasn't marked read");
            }
        }
        _ => {}
    }
}

/// The homes whose alert that agents can't use gpg was raised this
/// stretch: one the person marked read doesn't come back until it's fixed
/// and comes back.
#[cfg(unix)]
static GPG_NOTICED: Mutex<Option<std::collections::HashSet<PathBuf>>> = Mutex::new(None);

fn settle_default(factory: &Factory) {
    let now = crate::transcript::now_ms();
    let (chosen, here, was_on, since, before, noticed) = {
        let db = factory.store.db();
        let since = setting(&db, FIRST_START).unwrap_or_else(|| {
            if let Err(error) = put(&db, FIRST_START, now) {
                tracing::warn!(%error, "when containment's default first applied wasn't kept");
            }
            now
        });
        (
            setting(&db, CHOSEN),
            setting(&db, CONTAINED_HERE).is_some(),
            setting(&db, DEFAULT_ON).is_some_and(|value| value != 0),
            since,
            setting(&db, BEFORE).is_some(),
            setting(&db, NOTICED).is_some(),
        )
    };
    if chosen.is_some() || default_off_for_test(&factory.home) {
        return;
    }
    let availability = availability(&factory.home);
    // A file of the person's with another name can't be kept: until a
    // command was contained here, the default waits for it to be one of
    // its own rather than refuse every command.
    #[cfg(unix)]
    let setup = user_home(&factory.home).and_then(|user| shared_name(&user));
    #[cfg(not(unix))]
    let setup: Option<String> = None;
    let why = availability.why.clone().or(setup);
    let on = why.is_none() || here;
    let mut stopped = TasksStopped::None;
    if on != was_on {
        if let Err(error) = put(&factory.store.db(), DEFAULT_ON, i64::from(on)) {
            tracing::error!(%error, "containment's default wasn't kept");
            return;
        }
        mark_containing(&factory.home, on);
        factory.computers.contain_changed(factory);
        crate::feed::containment_changed(factory);
        if on {
            tracing::info!("agents' commands are contained from now on: Claktory's default, as this computer can contain them");
            let config = factory.lock().config.clone();
            trust::record_now(&factory.store.db(), &config);
            stopped = turned_on(factory);
            withdraw_not_here(factory);
        }
        factory.broadcast_workspace(&factory.lock());
    }
    if noticed || !(before || now >= since.saturating_add(NOTICE_AFTER_MS)) {
        return;
    }
    let notice = match (on, &why) {
        (true, None) if before => v1::ContainmentNotice::TurnedOn,
        (true, None) => v1::ContainmentNotice::On,
        (false, Some(why)) => {
            let config = factory.lock().config.clone();
            crate::notify::containment_notice(factory, &config, v1::ContainmentNotice::NotHere, why, TasksStopped::None);
            mark_noticed(factory);
            return;
        }
        // Contained before, and not now: check_refused says so.
        _ => return,
    };
    let config = factory.lock().config.clone();
    crate::notify::containment_notice(factory, &config, notice, "", stopped);
    mark_noticed(factory);
}

fn mark_noticed(factory: &Factory) {
    if let Err(error) = put(&factory.store.db(), NOTICED, 1) {
        tracing::warn!(%error, "that the alert about containment was raised wasn't kept: it may be raised again");
    }
}

/// The calm alert that containment's default couldn't apply here, marked
/// read once it does.
fn withdraw_not_here(factory: &Factory) {
    if let Some(id) = crate::notify::alerts::waiting_notice(factory, v1::ContainmentNotice::NotHere)
        && let Err(error) = crate::notify::alerts::read(factory, &[id], "", "", crate::remote::Dismisser::Person)
    {
        tracing::warn!(?error, "the alert that agents' commands aren't contained wasn't marked read");
    }
}

/// A contained command was handed out here: from now on a start that
/// can't contain refuses commands (`settle`).
fn contained_here(factory: &Factory) {
    let db = factory.store.db();
    if setting(&db, CONTAINED_HERE).is_none()
        && let Err(error) = put(&db, CONTAINED_HERE, 1)
    {
        tracing::warn!(%error, "that this computer contained a command wasn't kept");
    }
}

/// Claktory refused one of its agents' commands before the alert about the
/// default: it's raised at the next `settle`, not a day after.
fn refused_before_notice(factory: &Factory) {
    let db = factory.store.db();
    if setting(&db, CHOSEN).is_none()
        && setting(&db, NOTICED).is_none()
        && let Err(error) = put(&db, FIRST_START, 0)
    {
        tracing::warn!(%error, "the alert about containment wasn't brought forward");
    }
}

/// On a Claktory just pinned to an organization: its agents' commands are
/// contained from now on, turned on as the person turns it on, as the
/// organization holds containment (`OrgHere.managed`) and its traffic goes
/// only while they are (`crate::feed::traffic`). Where this computer can't
/// contain them, nothing changes and it says why: the person's agents work
/// as before, and the Claktory stays out of its organization.
pub(crate) fn contain_for_organization(factory: &Factory) -> Result<(), String> {
    if on(factory) {
        return Ok(());
    }
    set_request(factory, true).map_err(|error| match error {
        crate::factory::RequestError::Containment(why) => why,
        other => other.to_string(),
    })
}

/// SetCommandContainment: the person turns containment on or off. Turned
/// on, what an uncontained command could have taken or held goes stale:
/// the tool token gets a new value and config.json a new file (each a new
/// inode, so a hard link made before keeps only what was), and the agents'
/// background tasks, which ran uncontained, are stopped, each agent told.
pub(crate) fn set_request(factory: &Factory, contain: bool) -> Result<(), crate::factory::RequestError> {
    let was = on(factory);
    // Never a switch that would stop every agent's commands: agents'
    // safety costs the person nothing.
    if contain
        && !was
        && let Some(why) = unavailable(&factory.home)
    {
        return Err(crate::factory::RequestError::Containment(why));
    }
    set(factory, contain)?;
    if contain && !was {
        let config = factory.lock().config.clone();
        trust::record_now(&factory.store.db(), &config);
        turned_on(factory);
    }
    if !contain {
        check_refused(factory);
    }
    factory.broadcast_workspace(&factory.lock());
    Ok(())
}

/// The alert raised that agents' commands stop (`check_refused`), by home:
/// kept after the person marks it read, so it's raised once per stretch.
static REFUSED: Mutex<Option<HashMap<PathBuf, String>>> = Mutex::new(None);

/// Every minute from the start: `settle` and `check_refused`.
pub(crate) async fn watch_refused(factory: Weak<Factory>) {
    loop {
        let Some(strong) = factory.upgrade() else { return };
        let _ = tokio::task::spawn_blocking(move || {
            settle(&strong);
            check_refused(&strong);
        })
        .await;
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
}

/// While containment is on and this computer can't contain agents'
/// commands now (a kernel booted without what it needs, a program that
/// listens where it can't be blocked), every command is refused: Claktory
/// tells the person once, in Needs you, and marks it read itself once it
/// can again or containment is off.
pub(crate) fn check_refused(factory: &Factory) {
    let why = if on(factory) { unavailable(&factory.home) } else { None };
    let home = factory.home.root().to_path_buf();
    let raised = crate::locking::lock(&REFUSED).get_or_insert_default().get(&home).cloned();
    match (why, raised) {
        (Some(why), None) => {
            let id = crate::notify::alerts::waiting_containment(factory).unwrap_or_else(|| {
                tracing::warn!(%why, "containment is on, and agents' commands can't be contained here now: each is refused");
                let config = factory.lock().config.clone();
                crate::notify::containment_alert(factory, &config, &why)
            });
            crate::locking::lock(&REFUSED).get_or_insert_default().insert(home, id);
        }
        (None, raised) => {
            let waiting = raised.or_else(|| crate::notify::alerts::waiting_containment(factory));
            if let Some(id) = waiting {
                crate::locking::lock(&REFUSED).get_or_insert_default().remove(&home);
                if let Err(error) = crate::notify::alerts::read(factory, &[id], "", "", crate::remote::Dismisser::Person) {
                    tracing::warn!(?error, "the alert that agents' commands stopped wasn't marked read");
                }
            }
        }
        (Some(_), Some(_)) => {}
    }
}

/// What turning containment on does (`set_request`).
fn turned_on(factory: &Factory) -> TasksStopped {
    if let Err(error) = crate::authority::rotate_tool_token(&factory.home) {
        tracing::error!(%error, "the tool token wasn't given a new value as containment turned on");
    }
    if let Err(error) = new_file(&factory.home.config_path()) {
        tracing::error!(%error, "config.json wasn't given a new file as containment turned on");
    }
    crate::channel::forget_verified(&factory.home);
    #[cfg(unix)]
    if let Err(why) = write_stand_ins(factory.home.root()) {
        tracing::warn!(%why, "the programs that stand in for the person's in contained commands weren't written");
    }
    let mut stopped = TasksStopped::None;
    match factory.store.running_tasks() {
        Ok(tasks) => {
            for (agent, task) in tasks {
                match crate::extensions::tasks::stop(factory, &agent, &task.id, STOPPED_BY) {
                    Ok(_) => stopped = TasksStopped::Some,
                    Err(error) => tracing::warn!(%agent, task = %task.id, %error, "a task that ran uncontained wasn't stopped"),
                }
            }
        }
        Err(error) => tracing::error!(%error, "couldn't read the tasks that ran uncontained"),
    }
    // Monitors' checks and watches that ran uncontained run again, contained.
    if let Err(error) = crate::extensions::monitors::run::contain_running(factory) {
        tracing::error!(%error, "monitors' commands that ran uncontained weren't restarted");
    }
    stopped
}

/// Whether turning containment on stopped agents' background tasks, which
/// ran uncontained: the alert that it turned on says so then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TasksStopped {
    None,
    Some,
}

/// Who stopped a task as containment turned on, as its agent's event says
/// ("stopped by …").
pub(crate) const STOPPED_BY: &str = "Claktory, which now contains agents' commands: start it again if you still need it";

/// Writes `path` again as a new file with what it holds, renamed into
/// place: a hard link made to it before keeps only the old file.
pub(crate) fn new_file(path: &Path) -> std::io::Result<()> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    use std::io::Write;
    let permissions = std::fs::metadata(path)?.permissions();
    let (tmp, mut file) = crate::factory::fresh_partial(path)?;
    let written = file.write_all(&bytes).and_then(|()| file.set_permissions(permissions)).and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// At start, with containment on: config.json gets a new file when
/// something has a hard link to it (made while Claktory was stopped), so
/// writing through the link changes nothing.
pub(crate) fn at_start(factory: &Factory) {
    if !on(factory) {
        return;
    }
    mark_containing(&factory.home, true);
    #[cfg(unix)]
    if let Err(why) = write_stand_ins(factory.home.root()) {
        tracing::warn!(%why, "the programs that stand in for the person's in contained commands weren't written");
    }
    let config = factory.home.config_path();
    if std::fs::metadata(&config).is_ok_and(|meta| links(&meta) > 1) {
        tracing::warn!("config.json had another name (a hard link): it's a new file now");
        if let Err(error) = new_file(&config) {
            tracing::error!(%error, "config.json, linked elsewhere, wasn't given a new file");
        }
    }
}

/// A path as the kernel sees it: canonical when it exists; else its
/// nearest existing folder's canonical path with the rest added, so a file
/// not made yet is named the way it will be.
pub(crate) fn real(path: &Path) -> PathBuf {
    if let Ok(path) = std::fs::canonicalize(path) {
        return path;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if parent != path => real(parent).join(name),
        _ => path.to_path_buf(),
    }
}

/// The profile for `agent`'s next command, from the settings now.
pub(crate) fn profile(factory: &Factory, agent: &str) -> Result<Profile, String> {
    let config = factory.lock().config.clone();
    let me = config.agent(agent).ok_or_else(|| "this agent is no longer in Claktory".to_owned())?;
    profile_in(factory, &config, me)
}

/// The profile for `me`'s commands under `config`.
fn profile_in(factory: &Factory, config: &crate::config::Config, me: &crate::config::AgentConfig) -> Result<Profile, String> {
    let user = user_home(&factory.home).ok_or_else(|| "Claktory can't tell where your home folder is".to_owned())?;
    let places = crate::runner::placed(factory, config, me);
    let folders = std::iter::once(&places.folder).chain(&places.extra_dirs).map(|folder| real(folder)).collect();
    Ok(own_places_only(Profile {
        home: real(factory.home.root()),
        user: real(&user),
        app_socket: real(&crate::authority::socket_path(&factory.home)),
        write_config: crate::proposals::is_admin(me),
        folders,
        browser: crate::browser_host::confine::set_up_root(),
        others: others(&factory.home),
        temp: Some(real(&crate::authority::user_temp())),
        held: held(),
        own_temp: own_temp(&own_temp_name(&me.id, &real(factory.home.root())), &real(&user)),
        movable: false,
        agent_folder: own_place(&real(&factory.home.root().join(AGENTS)), &me.id),
        own_trees: own_place(&real(&crate::trees::trees_dir(&factory.home)), &me.id),
        workspace: Some(real(&factory.home.workspace())),
        docker: None,
        worker: false,
        workers: worker_homes(&real(&user)),
    }))
}

/// `profile` without the folders it works in that are in Claktory's home
/// but outside its own places there (its agent's folder, its checkouts, the
/// workspace): the settings name them, which an admin's commands may write,
/// so one there would open the rest of the home to its commands. It works
/// in such a folder only reading it.
pub(crate) fn own_places_only(mut profile: Profile) -> Profile {
    let places: Vec<PathBuf> = profile.agent_folder.iter().chain(&profile.own_trees).chain(&profile.workspace).cloned().collect();
    let home = profile.home.clone();
    profile.folders.retain(|folder| !folder.starts_with(&home) || places.iter().any(|place| folder.starts_with(place)));
    profile
}

/// `id`'s own folder in `parent` (canonical), its last part as named: none
/// when that's a link or anything but a folder, which its commands then
/// can't write in.
fn own_place(parent: &Path, id: &str) -> Option<PathBuf> {
    let path = parent.join(id);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if !meta.is_dir() => None,
        _ if Path::new(id).components().count() != 1 || id.starts_with('.') => None,
        _ => Some(path),
    }
}

/// The name of `agent`'s own temporary folder: its id, and which Claktory
/// (by its `home`), since every Claktory of the person's (the dev one, a
/// QA sandbox) shares their temporary folder, and an agent of one with the
/// same id as another's would otherwise reach the sockets of its commands.
fn own_temp_name(agent: &str, home: &Path) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(home.as_os_str().as_encoded_bytes());
    let tag: String = digest.iter().take(4).map(|byte| format!("{byte:02x}")).collect();
    format!("{agent}-{tag}")
}

/// `Profile::own_temp`: the folder `name` (`own_temp_name`) in the
/// person's temporary folder (on Linux, the computer's, so in a folder of
/// this user's there first; where someone else has that name, in `user`'s
/// `.cache` instead, so no one else can keep the person's agents from
/// running).
fn own_temp(name: &str, user: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let _ = user;
        Some(real(&crate::authority::user_temp()).join("claktory").join(name))
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        static TAKEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        // SAFETY: getuid only reads this process's id.
        let uid = unsafe { libc::getuid() };
        let shared = real(&crate::authority::user_temp()).join(format!("claktory-{uid}"));
        let taken = std::fs::symlink_metadata(&shared)
            .is_ok_and(|meta| !meta.is_dir() || meta.uid() != uid || meta.permissions().mode() & 0o7777 != 0o700);
        if !taken {
            return Some(shared.join(name));
        }
        if !TAKEN.swap(true, std::sync::atomic::Ordering::Relaxed) {
            tracing::warn!(folder = %shared.display(), "agents' temporary folders are in the home folder: someone else has theirs");
        }
        Some(user.join(".cache/claktory/tmp").join(name))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (name, user);
        None
    }
}

/// What contained `brew` says when asked to install: Homebrew runs its own
/// sandbox to install, which can't start inside another, and it allows
/// going without for no one in the staff group, which every Mac user is.
#[cfg(unix)]
pub(crate) const HOMEBREW: &str = "Homebrew can't install while Claktory contains agents' commands. Ask the person to run this brew command with an Execute request (ask_person with command). If it asks for a password, ask them to run it in Terminal instead.";

/// The folder of programs that stand in for the person's in contained
/// commands, at the front of their PATH: inside `PROGRAMS`, which agents
/// can't write.
#[cfg(unix)]
fn stand_ins(home: &Path) -> PathBuf {
    home.join(PROGRAMS).join("contained")
}

/// A program of the person's a contained command finds a stand-in for
/// first: its name, the variable that gives the stand-in the person's own
/// (the first other on PATH), and the stand-in's script.
#[cfg(unix)]
struct StandIn {
    name: &'static str,
    real: &'static str,
    script: fn() -> String,
}

/// The stand-ins here: `brew` on a Mac; `docker` and `docker-compose`,
/// whose engine runs what it starts outside containment, and on a Mac
/// `podman` too, whose engine is a machine of its own (on Linux it starts
/// containers itself, inside the command's containment); `gpg`; on a Mac
/// `xcodebuild`, `xcrun` and `swift`; and `ssh`, `scp` and `sftp` (scp and
/// sftp run ssh by its full path).
#[cfg(unix)]
fn stand_ins_here() -> Vec<StandIn> {
    let mac = cfg!(target_os = "macos");
    [
        (mac, StandIn { name: "brew", real: "CLAKTORY_REAL_BREW", script: brew_stand_in }),
        (true, StandIn { name: "docker", real: "CLAKTORY_REAL_DOCKER", script: || engine_stand_in("CLAKTORY_REAL_DOCKER") }),
        (
            true,
            StandIn {
                name: "docker-compose",
                real: "CLAKTORY_REAL_DOCKER_COMPOSE",
                script: || engine_stand_in("CLAKTORY_REAL_DOCKER_COMPOSE"),
            },
        ),
        (mac, StandIn { name: "podman", real: "CLAKTORY_REAL_PODMAN", script: || engine_stand_in("CLAKTORY_REAL_PODMAN") }),
        (true, StandIn { name: "gpg", real: "CLAKTORY_REAL_GPG", script: gpg_stand_in }),
        (mac, StandIn { name: "xcodebuild", real: "CLAKTORY_REAL_XCODEBUILD", script: xcodebuild_stand_in }),
        (mac, StandIn { name: "xcrun", real: "CLAKTORY_REAL_XCRUN", script: xcrun_stand_in }),
        (mac, StandIn { name: "swift", real: "CLAKTORY_REAL_SWIFT", script: swift_stand_in }),
        (true, StandIn { name: "ssh", real: "CLAKTORY_REAL_SSH", script: || ssh_stand_in("CLAKTORY_REAL_SSH", "ssh") }),
        (true, StandIn { name: "scp", real: "CLAKTORY_REAL_SCP", script: || ssh_stand_in("CLAKTORY_REAL_SCP", "scp") }),
        (true, StandIn { name: "sftp", real: "CLAKTORY_REAL_SFTP", script: || ssh_stand_in("CLAKTORY_REAL_SFTP", "sftp") }),
    ]
    .into_iter()
    .filter_map(|(here, stand_in)| here.then_some(stand_in))
    .collect()
}

/// The `brew` in `stand_ins`: what changes what's installed goes to its
/// Claktory (`factoryd brew`, `capabilities::homebrew`), which runs it when
/// the person let the agent, else says `HOMEBREW`; everything else (`brew
/// --prefix`, `brew list`) runs the person's own (CLAKTORY_REAL_BREW, which
/// the command is given), contained.
#[cfg(unix)]
fn brew_stand_in() -> String {
    use crate::capabilities::homebrew::{BROKER_VARIABLE, HANDED};
    format!(
        "#!/bin/sh\ncase \"$1\" in {}) [ -n \"${BROKER_VARIABLE}\" ] && exec \"${BROKER_VARIABLE}\" brew -- \"$@\"; echo {} >&2; exit 1;; esac\nexec \"$CLAKTORY_REAL_BREW\" \"$@\"\n",
        HANDED.join("|"),
        crate::browser_host::setup::shell_word(HOMEBREW),
    )
}

/// What a contained `docker`, `docker-compose` or `podman` says: what its
/// engine starts would run outside containment, which agents otherwise
/// read as an engine that's down.
#[cfg(unix)]
pub(crate) const ENGINE: &str = "Docker can't run while Claktory contains agents' commands: what it starts would run outside them. Ask the person to run it with an Execute request (ask_person with command), with everything written out (docker run and its options), not docker compose, make or a script: those run what a file says, which the request doesn't show.";

/// The stand-in for an engine's program, whose real one `real` names: it
/// runs it only to say its version or its help, which ask nothing of the
/// engine, and says `ENGINE` for everything else.
#[cfg(unix)]
fn engine_stand_in(real: &str) -> String {
    format!(
        "#!/bin/sh\ncase \"$*\" in -v|--version|version\\ --client|-h|--help|help) [ -n \"${real}\" ] && exec \"${real}\" \"$@\";; esac\necho {} >&2\nexit 1\n",
        crate::browser_host::setup::shell_word(ENGINE),
    )
}

/// The stand-in for `gpg`: it says why when the person's gpg-agent is out
/// of agents' reach (`GPG_REFUSED`), rather than failing to find it, and
/// runs the person's own gpg (CLAKTORY_REAL_GPG) otherwise.
#[cfg(unix)]
fn gpg_stand_in() -> String {
    format!(
        "#!/bin/sh\nif [ -n \"${GPG_REFUSED}\" ]; then echo \"${GPG_REFUSED}\" >&2; exit 2; fi\n[ -n \"$CLAKTORY_REAL_GPG\" ] || {{ echo \"gpg: command not found\" >&2; exit 127; }}\nexec \"$CLAKTORY_REAL_GPG\" \"$@\"\n"
    )
}

/// What xcodebuild takes to build Swift packages without their own
/// sandbox, which macOS can't start inside the command's: the command's
/// still holds what they run.
#[cfg(unix)]
const NO_PACKAGE_SANDBOX: &str = "-IDEPackageSupportDisableManifestSandbox=YES -IDEPackageSupportDisablePluginExecutionSandbox=YES";

/// The stand-in for `xcodebuild`: the person's, without Swift packages'
/// own sandbox (`NO_PACKAGE_SANDBOX`).
#[cfg(unix)]
fn xcodebuild_stand_in() -> String {
    format!(
        "#!/bin/sh\n[ -n \"$CLAKTORY_REAL_XCODEBUILD\" ] || {{ echo \"xcodebuild: command not found\" >&2; exit 127; }}\nexec \"$CLAKTORY_REAL_XCODEBUILD\" {NO_PACKAGE_SANDBOX} \"$@\"\n"
    )
}

/// The stand-in for `xcrun`, as Flutter runs xcodebuild and swift through
/// it: those without Swift packages' own sandbox, anything else as it is.
#[cfg(unix)]
fn xcrun_stand_in() -> String {
    format!(
        "#!/bin/sh\n[ -n \"$CLAKTORY_REAL_XCRUN\" ] || {{ echo \"xcrun: command not found\" >&2; exit 127; }}\ncase \"$1 $2\" in\nxcodebuild\\ *) shift; exec \"$CLAKTORY_REAL_XCRUN\" xcodebuild {NO_PACKAGE_SANDBOX} \"$@\";;\nswift\\ build|swift\\ test|swift\\ run|swift\\ package) command=$2; shift 2; exec \"$CLAKTORY_REAL_XCRUN\" swift \"$command\" --disable-sandbox \"$@\";;\nesac\nexec \"$CLAKTORY_REAL_XCRUN\" \"$@\"\n"
    )
}

/// The stand-in for `swift`: its commands that start a Swift package's own
/// sandbox without it, anything else as it is.
#[cfg(unix)]
fn swift_stand_in() -> String {
    "#!/bin/sh\n[ -n \"$CLAKTORY_REAL_SWIFT\" ] || { echo \"swift: command not found\" >&2; exit 127; }\ncase \"$1\" in build|test|run|package) command=$1; shift; exec \"$CLAKTORY_REAL_SWIFT\" \"$command\" --disable-sandbox \"$@\";; esac\nexec \"$CLAKTORY_REAL_SWIFT\" \"$@\"\n".to_owned()
}

/// The stand-in for `ssh`, `scp` or `sftp`, whose real one `real` names:
/// it runs it with its shared connections (ControlMaster) in the command's
/// own folder (`SSH_CONTROL`), or with none where a socket's path there
/// would be too long, never where the person's settings put theirs, which
/// a command can't make a socket in, and where the person's own ssh would
/// take one of the agent's for theirs.
#[cfg(unix)]
fn ssh_stand_in(real: &str, name: &str) -> String {
    format!(
        "#!/bin/sh\n[ -n \"${real}\" ] || {{ echo \"{name}: command not found\" >&2; exit 127; }}\nif [ -n \"${SSH_CONTROL}\" ]; then exec \"${real}\" -o \"ControlPath=${SSH_CONTROL}\" \"$@\"; fi\nexec \"${real}\" -o ControlMaster=no \"$@\"\n"
    )
}

/// The variable that gives a contained command's `ssh` stand-in where its
/// shared connections go (`ssh_control`), empty for none.
#[cfg(unix)]
const SSH_CONTROL: &str = "CLAKTORY_SSH_CONTROL";

/// ssh's ControlPath in `temp`, one per connection (`%C`, 40 characters),
/// when the longest name ssh binds there (that, then a dot and 16 random
/// characters) fits in a socket's address; None when it doesn't.
#[cfg(unix)]
fn ssh_control(temp: &Path) -> Option<String> {
    // sun_path's size, its last byte the closing NUL.
    let room = if cfg!(target_os = "macos") { 104 } else { 108 };
    let control = format!("{}/ssh-%C", temp.display());
    (control.len() - 2 + 40 + 17 < room).then_some(control)
}

/// Writes `stand_ins` once, as factoryd, where agents can't write: each a
/// new file renamed into place, so whatever was at its path (a link, say)
/// is replaced, never written through.
#[cfg(unix)]
pub(crate) fn write_stand_ins(home: &Path) -> Result<(), String> {
    folders_made(home, &Path::new(PROGRAMS).join("contained"), 0o755)?;
    for stand_in in stand_ins_here() {
        let path = stand_ins(home).join(stand_in.name);
        let script = (stand_in.script)();
        let same = || {
            use std::os::unix::fs::PermissionsExt;
            std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o7777 == 0o755)
                && std::fs::read(&path).is_ok_and(|bytes| bytes == script.as_bytes())
        };
        if !same() {
            crate::factory::replace_file(&path, script.as_bytes(), Some(0o755)).map_err(|error| format!("{}: {error}", path.display()))?;
        }
    }
    Ok(())
}

/// The PATH and the variables a contained command gets for the stand-ins
/// of the programs it has (`stand_ins_here`): `stand_ins` in front of
/// `path`, and each stand-in's variable naming the person's own, the first
/// on `path`. Reads only; None when it has none of them, or they aren't
/// written.
#[cfg(unix)]
fn with_stand_ins(home: &Path, path: &std::ffi::OsStr) -> Option<(std::ffi::OsString, Vec<(&'static str, PathBuf)>)> {
    let folder = stand_ins(home);
    let paths: Vec<PathBuf> = std::env::split_paths(path).filter(|one| *one != folder).collect();
    let reals: Vec<(&'static str, PathBuf)> = stand_ins_here()
        .into_iter()
        .filter(|stand_in| std::fs::symlink_metadata(folder.join(stand_in.name)).is_ok_and(|meta| meta.is_file()))
        .filter_map(|stand_in| Some((stand_in.real, paths.iter().map(|one| one.join(stand_in.name)).find(|real| real.is_file())?)))
        .collect();
    if reals.is_empty() {
        return None;
    }
    let path = std::env::join_paths(std::iter::once(folder).chain(paths)).ok()?;
    Some((path, reals))
}

/// Makes the folders of `relative` in `base`, `mode` where new, without
/// following a link anywhere: each is made and opened from the one before
/// it, and must be a folder of this user's, else nothing more is made.
#[cfg(unix)]
pub(crate) fn folders_made(base: &Path, relative: &Path, mode: u32) -> Result<(), String> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let surprise = |path: &Path| format!("{} isn't a folder of yours", path.display());
    let open = |at: Option<&OwnedFd>, name: &std::ffi::CStr| -> Option<OwnedFd> {
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: a NUL-terminated name, from a descriptor we hold or as a path.
        let fd = unsafe {
            match at {
                Some(at) => libc::openat(at.as_raw_fd(), name.as_ptr(), flags),
                None => libc::open(name.as_ptr(), flags),
            }
        };
        // SAFETY: a descriptor open just now, ours alone.
        (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
    };
    let ours = |fd: &OwnedFd| {
        // SAFETY: fstat fills `stat` for a descriptor we hold.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: as above; getuid only reads this process's id.
        unsafe { libc::fstat(fd.as_raw_fd(), &raw mut stat) == 0 && stat.st_mode & libc::S_IFMT == libc::S_IFDIR && stat.st_uid == libc::getuid() }
    };
    let c = |text: &std::ffi::OsStr| std::ffi::CString::new(text.as_encoded_bytes()).map_err(|_| format!("{} holds a NUL", text.display()));
    let mut at = open(None, &c(base.as_os_str())?).filter(|fd| ours(fd)).ok_or_else(|| surprise(base))?;
    let mut path = base.to_path_buf();
    for name in relative.components() {
        let std::path::Component::Normal(name) = name else {
            return Err(surprise(&path.join(name)));
        };
        path.push(name);
        let name = c(name)?;
        // SAFETY: a NUL-terminated name in a folder we hold open.
        if unsafe { libc::mkdirat(at.as_raw_fd(), name.as_ptr(), mode as libc::mode_t) } != 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(format!("{}: {error}", path.display()));
            }
        }
        at = open(Some(&at), &name).filter(|fd| ours(fd)).ok_or_else(|| surprise(&path))?;
    }
    Ok(())
}

/// gpg's settings files in each of its homes: they name programs gpg runs
/// as the person (gpg-agent.conf's pinentry-program, say), which a command
/// that wrote one, then asked the person's gpg-agent to read its settings
/// again, would have run outside its sandbox; and scd-event, which
/// scdaemon runs itself as a card reader changes.
#[cfg(unix)]
pub(crate) const GPG_SETTINGS: [&str; 6] = ["gpg-agent.conf", "scdaemon.conf", "gpg.conf", "common.conf", "dirmngr.conf", "scd-event"];

/// gpg's homes: ~/.gnupg, and GNUPGHOME where it's set elsewhere.
#[cfg(unix)]
pub(crate) fn gnupg_homes(user: &Path) -> Vec<PathBuf> {
    let mut homes = vec![user.join(".gnupg")];
    if let Some(home) = std::env::var_os("GNUPGHOME").map(PathBuf::from).filter(|home| home.is_absolute() && !homes.contains(home)) {
        homes.push(home);
    }
    homes
}

/// gpg's settings files (`GPG_SETTINGS`) in each of gpg's homes, as the
/// next command finds them, each open (never through a link) at its real
/// path. One with another name too (a hard link, which would write it past
/// a rule on its path) refuses the command, as does a link, as
/// a settings file or as a gpg home anywhere but directly in the home
/// folder (where no command changes an entry), refuses the command, since
/// a command could change where it leads; so does anything else there (a
/// folder, a pipe, someone else's file). With `make`, a missing gpg home
/// is made (0700) and a missing settings file made empty (which changes
/// nothing for gpg), never through a link, so no command makes its own.
#[cfg(any(target_os = "linux", all(unix, test)))]
pub(crate) fn gpg_settings(user: &Path, make: bool) -> Result<Vec<(PathBuf, std::os::fd::OwnedFd)>, GpgProblem> {
    gpg_settings_in(&gpg_homes_checked(user, make)?, make)
}

/// Why gpg's settings can't be kept as `gpg_settings` keeps them: `why`,
/// in the person's words. `shared`: a settings file with another name,
/// which no rule on its paths keeps from being written; otherwise a link
/// or something else where a file or folder should be, whose every path is
/// kept instead (`gpg_hops`) while agents' commands go without the
/// person's gpg-agent (`GPG_REFUSED`).
#[derive(Debug)]
pub(crate) struct GpgProblem {
    pub(crate) why: String,
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) shared: bool,
}

impl From<String> for GpgProblem {
    fn from(why: String) -> GpgProblem {
        GpgProblem { why, shared: false }
    }
}

impl From<GpgProblem> for String {
    fn from(problem: GpgProblem) -> String {
        problem.why
    }
}

/// The variable a contained command's `gpg` stand-in reads why it can't
/// reach the person's gpg-agent from (`gpg_stand_in`).
#[cfg(unix)]
const GPG_REFUSED: &str = "CLAKTORY_GPG_REFUSED";

/// What an agent's gpg says when gpg's settings are links (`GpgProblem`).
#[cfg(unix)]
fn gpg_refused(why: &str) -> String {
    format!("gpg can't reach the person's gpg-agent from agents' commands until they fix this: {why}")
}

/// Every path gpg's homes and settings files are reached through, each as
/// named on the way: each link (its own path), each folder or file it
/// leads to, there or not yet. With all of these kept unchanged, no command
/// changes what gpg reads, however its settings are linked.
#[cfg(unix)]
pub(crate) fn gpg_hops(user: &Path) -> Vec<PathBuf> {
    let mut hops: Vec<PathBuf> = Vec::new();
    for home in gnupg_homes(user) {
        let mut add = |found: Vec<PathBuf>| {
            for path in found {
                if !hops.contains(&path) {
                    hops.push(path);
                }
            }
        };
        add(hops_to(&home));
        for name in GPG_SETTINGS {
            add(hops_to(&home.join(name)));
        }
    }
    hops
}

/// The folders where the person's programs look for a server's socket by
/// name (tmux's, ssh's shared connections, gpg's, a database's, the
/// container engines'): a contained command makes no link in them, which
/// could lead one of those programs to a server of its own, there or not
/// yet, as named and as they really are.
#[cfg(unix)]
pub(crate) fn lookup_folders(profile: &Profile) -> Vec<PathBuf> {
    let user = &profile.user;
    let mut folders: Vec<PathBuf> = ["/tmp", "/var/tmp"].iter().map(PathBuf::from).collect();
    // The person's own temporary folders (a Mac's T and C, side by side).
    folders.extend(profile.temp.iter().map(|temp| if cfg!(target_os = "macos") { temp.parent().unwrap_or(temp).to_path_buf() } else { temp.clone() }));
    folders.extend(gnupg_homes(user));
    folders.push(user.join(".ssh"));
    folders.extend(ENGINE_FOLDERS.iter().map(|folder| user.join(folder)));
    let mut all: Vec<PathBuf> = Vec::new();
    for folder in folders {
        for path in [real(&folder), folder] {
            if !all.contains(&path) {
                all.push(path);
            }
        }
    }
    all
}

/// The places where the person's programs are (`HOMEBREW_FOLDERS`,
/// `HOMEBREW_FILES`, `PROGRAM_FOLDERS`, `homebrew_found`), each as named
/// and as it really is, with whether everything in it is kept too (a
/// folder) or only itself (a file). On Linux, folders by their full path
/// only where they are (no command can make one there).
#[cfg(unix)]
pub(crate) fn program_places(user: &Path) -> Vec<(PathBuf, bool)> {
    let mut places: Vec<(PathBuf, bool)> = HOMEBREW_FOLDERS.iter().map(|folder| (user.join(folder), true)).collect();
    places.extend(HOMEBREW_FILES.iter().map(|file| (user.join(file), false)));
    places.extend(
        PROGRAM_FOLDERS
            .iter()
            .map(PathBuf::from)
            .filter(|folder| cfg!(target_os = "macos") || folder.exists())
            .map(|folder| (folder, true)),
    );
    places.extend(homebrew_found().into_iter().map(|folder| (folder, true)));
    let mut all: Vec<(PathBuf, bool)> = Vec::new();
    for (path, whole) in places {
        for path in [real(&path), path] {
            if !all.iter().any(|(kept, _)| *kept == path) {
                all.push((path, whole));
            }
        }
    }
    all
}

/// The prefix and the repository of the Homebrew on this process's PATH or
/// in its usual places (`<prefix>/bin/brew`, a link into the repository on
/// an Intel Mac), when it's Homebrew's: a prefix with its Cellar, or a
/// repository with its Library. Found once.
#[cfg(unix)]
fn homebrew_found() -> Vec<PathBuf> {
    static FOUND: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            let usual = ["/opt/homebrew/bin", "/usr/local/bin", "/home/linuxbrew/.linuxbrew/bin"].map(PathBuf::from);
            let on_path: Vec<PathBuf> = std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect()).unwrap_or_default();
            let mut found = Vec::new();
            for brew in on_path.iter().chain(&usual).map(|folder| folder.join("brew")).filter(|brew| brew.is_file()) {
                let above = |brew: &Path| brew.parent().and_then(Path::parent).map(Path::to_path_buf);
                let named = above(&brew).filter(|prefix| prefix.join("Cellar").is_dir());
                let repository = std::fs::canonicalize(&brew).ok().and_then(|real| above(&real)).filter(|repo| repo.join("Library/Homebrew").is_dir());
                for folder in named.into_iter().chain(repository) {
                    if folder.parent().is_some() && !found.contains(&folder) {
                        found.push(folder);
                    }
                }
            }
            found
        })
        .clone()
}

/// Whether `agent`'s commands can't write `path` here now (with no
/// `agent`, what every agent's can't): containment is on, and it's among
/// what they're kept from writing (in Claktory's home everything but the
/// agent's own folder, its checkouts and the workspace (`home_kept`),
/// another Claktory's home, the person's files that run later and where
/// their programs are), as it really is.
pub fn writes_denied(factory: &Factory, agent: Option<&str>, path: &Path) -> bool {
    if !on(factory) {
        return false;
    }
    #[cfg(unix)]
    {
        let Some(user) = user_home(&factory.home) else { return false };
        let path = real(path);
        let home = real(factory.home.root());
        let profile = writing(factory, agent, &home, &user);
        if home_denies(&profile, &path) || others_records(&home, profile.agent_folder.as_deref(), &path) {
            return true;
        }
        let mut denied: Vec<(PathBuf, bool)> = vec![(home.join(PROGRAMS), true), (home.join(RELEASES), true)];
        denied.extend(KEY_FOLDERS.iter().map(|folder| (home.join(folder), true)));
        denied.extend(KEY_FILES.iter().chain(&READ_ONLY_FILES).map(|file| (home.join(file), false)));
        denied.extend(others(&factory.home).into_iter().map(|other| (real(&other.home), true)));
        let user = real(&user);
        denied.extend(worker_homes(&user).into_iter().map(|home| (home, true)));
        denied.extend(USER_FOLDERS.iter().map(|folder| (real(&user.join(folder)), true)));
        denied.extend(USER_FILES.iter().map(|file| (real(&user.join(file)), false)));
        denied.extend(person_paths(&user).into_iter().map(|(path, whole)| (real(&path), whole)));
        denied.extend(program_places(&user).into_iter().map(|(path, whole)| (real(&path), whole)));
        denied.iter().any(|(denied, whole)| path == *denied || (*whole && path.starts_with(denied)))
    }
    #[cfg(not(unix))]
    {
        let _ = (agent, path);
        false
    }
}

/// The person's files and folders where what's written runs later
/// (`USER_FILES`, `USER_FOLDERS`) as they're reached: each link met on the
/// way, at any part of the path (its own path), and where it leads in the
/// end, with whether that's a folder whose whole contents are kept. All
/// kept as they are, a linked `.zshrc` or `.ssh` is kept like one that
/// isn't.
/// So is every link in those folders (Stow links each file when the folder
/// is there already) and where it leads (`in_person_folders`).
#[cfg(unix)]
pub(crate) fn person_paths(user: &Path) -> Vec<(PathBuf, bool)> {
    let mut paths: Vec<(PathBuf, bool)> = Vec::new();
    let named = USER_FOLDERS.iter().map(|name| (user.join(name), true)).chain(USER_FILES.iter().map(|name| (user.join(name), false)));
    let linked = in_person_folders(user).links.into_iter().map(|link| (link, false));
    for (path, folder) in named.chain(linked) {
        let hops = hops_to(&path);
        let last = hops.len() - 1;
        for (at, hop) in hops.into_iter().enumerate() {
            let whole = at == last && (folder || std::fs::metadata(&hop).is_ok_and(|meta| meta.is_dir()));
            let entry = (hop, whole);
            if !paths.contains(&entry) {
                paths.push(entry);
            }
        }
    }
    paths
}

/// What's in the person's folders where what's written runs later
/// (`USER_FOLDERS`, where they really are), but for Claktory's app: each
/// link, and each file with another name (a hard link), which no rule on
/// the folder keeps from being written through those names; and the first
/// folder that couldn't be looked through whole (too much in it, or one of
/// theirs that couldn't be read), past which links aren't known.
#[cfg(unix)]
#[derive(Debug, Default)]
pub(crate) struct InFolders {
    pub(crate) links: Vec<PathBuf>,
    pub(crate) shared: Vec<PathBuf>,
    pub(crate) unread: Option<PathBuf>,
}

/// `InFolders` for `user`, looked through as they are now: folders and
/// folders links lead to, 8 deep and 4096 entries at most.
#[cfg(unix)]
pub(crate) fn in_person_folders(user: &Path) -> InFolders {
    use std::os::unix::fs::MetadataExt;
    const DEEPEST: usize = 8;
    const MOST: usize = 4096;
    let mut found = InFolders::default();
    let mut folders: Vec<(PathBuf, usize)> = USER_FOLDERS
        .iter()
        .filter(|name| !name.ends_with(".app"))
        .filter_map(|name| hops_to(&user.join(name)).pop())
        .map(|folder| (folder, 0))
        .collect();
    let mut looked: Vec<PathBuf> = Vec::new();
    let mut seen = 0;
    while let Some((folder, depth)) = folders.pop() {
        if looked.contains(&folder) {
            continue;
        }
        looked.push(folder.clone());
        // SAFETY: getuid only reads this process's id.
        let theirs = std::fs::symlink_metadata(&folder).is_ok_and(|meta| meta.uid() == unsafe { libc::getuid() });
        let Ok(entries) = std::fs::read_dir(&folder) else {
            if theirs {
                found.unread.get_or_insert(folder);
            }
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                if theirs {
                    found.unread.get_or_insert(folder.clone());
                }
                continue;
            };
            seen += 1;
            if seen > MOST {
                found.unread.get_or_insert(folder);
                return found;
            }
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            let deeper = |found: &mut InFolders, folders: &mut Vec<(PathBuf, usize)>, inner: PathBuf| {
                if depth < DEEPEST {
                    folders.push((inner, depth + 1));
                } else {
                    found.unread.get_or_insert(inner);
                }
            };
            if meta.file_type().is_symlink() {
                if let Some(end) = hops_to(&path).pop().filter(|end| end.is_dir()) {
                    deeper(&mut found, &mut folders, end);
                }
                found.links.push(path);
            } else if meta.is_dir() {
                deeper(&mut found, &mut folders, path);
            } else if meta.is_file() && meta.nlink() > 1 {
                found.shared.push(path);
            }
        }
    }
    found
}

/// Why agents' commands can't be contained with the person's files as they
/// are: a file where what's written runs later as them (`USER_FILES`, or in
/// `USER_FOLDERS`) with another name, a folder of those that couldn't be
/// looked through whole, or a gpg settings file with another name (`GpgProblem::shared`), which no
/// rule on its paths keeps from being written through that name.
#[cfg(unix)]
pub(crate) fn shared_name(user: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    for name in USER_FILES {
        let real = hops_to(&user.join(name)).pop()?;
        if std::fs::symlink_metadata(&real).is_ok_and(|meta| meta.is_file() && meta.nlink() > 1) {
            return Some(format!(
                "{} also has another name, and what's in it runs as you later: Claktory can't keep agents from changing it through that name. Make it a file of its own.",
                user.join(name).display()
            ));
        }
    }
    let inside = in_person_folders(user);
    if let Some(path) = inside.shared.first() {
        return Some(format!(
            "{} also has another name, and what's in it runs as you later: Claktory can't keep agents from changing it through that name. Make it a file of its own.",
            path.display()
        ));
    }
    if let Some(folder) = inside.unread {
        return Some(format!(
            "Claktory couldn't check everything in {}, whose files run later as you, so it can't tell what agents could change there. Keep only your own settings in it, readable by you, with no link to a big folder such as your home folder.",
            folder.display()
        ));
    }
    match gpg_homes_checked(user, false).and_then(|homes| gpg_settings_in(&homes, false)) {
        Err(problem) if problem.shared => Some(problem.why),
        _ => None,
    }
}

/// The links on the way to `path` (each its own path) and where it leads
/// in the end, resolved a part at a time as the kernel does; at most 40
/// links, as the kernel follows. Only links in a folder this user can
/// write, which a command could replace: not the system's (`/tmp` on a
/// Mac, `/home` where it's a link), which no command changes.
#[cfg(unix)]
fn hops_to(path: &Path) -> Vec<PathBuf> {
    let writable = |folder: &Path| {
        std::ffi::CString::new(folder.as_os_str().as_encoded_bytes())
            // SAFETY: a NUL-terminated path; access only asks.
            .is_ok_and(|folder| unsafe { libc::access(folder.as_ptr(), libc::W_OK) } == 0)
    };
    let mut found = Vec::new();
    let mut parts: std::collections::VecDeque<std::ffi::OsString> =
        path.components().filter_map(|part| match part {
            std::path::Component::Normal(name) => Some(name.to_os_string()),
            std::path::Component::ParentDir => Some("..".into()),
            _ => None,
        }).collect();
    let mut here = PathBuf::from("/");
    let mut links = 0;
    while let Some(part) = parts.pop_front() {
        if part == ".." {
            here.pop();
            continue;
        }
        let next = here.join(&part);
        match std::fs::read_link(&next) {
            Ok(target) if links < 40 => {
                links += 1;
                if writable(&here) {
                    found.push(next);
                }
                let target = if target.is_absolute() { target } else { here.join(target) };
                let mut rest: std::collections::VecDeque<std::ffi::OsString> = target
                    .components()
                    .filter_map(|part| match part {
                        std::path::Component::Normal(name) => Some(name.to_os_string()),
                        std::path::Component::ParentDir => Some("..".into()),
                        _ => None,
                    })
                    .collect();
                rest.extend(parts);
                parts = rest;
                here = PathBuf::from("/");
            }
            _ => here = next,
        }
    }
    found.push(here);
    found
}

/// gpg's homes (`gnupg_homes`), each refused where it's a link a command
/// could lead elsewhere, and made (0700) where missing with `make`.
#[cfg(unix)]
pub(crate) fn gpg_homes_checked(user: &Path, make: bool) -> Result<Vec<PathBuf>, GpgProblem> {
    let homes = gnupg_homes(user);
    for home in &homes {
        let (Some(parent), Some(name)) = (home.parent(), home.file_name()) else { continue };
        // A linked home with a setting of another name in it refuses as
        // that setting does.
        let linked = |why: String| -> GpgProblem {
            match gpg_settings_in(std::slice::from_ref(home), false) {
                Err(problem) if problem.shared => problem,
                _ => why.into(),
            }
        };
        match std::fs::symlink_metadata(home) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && make => {
                if let Ok(parent) = std::fs::canonicalize(parent) {
                    folders_made(&parent, Path::new(name), 0o700)?;
                }
            }
            Ok(meta) if meta.file_type().is_symlink() && std::fs::canonicalize(parent).ok() != std::fs::canonicalize(user).ok() => {
                return Err(linked(format!(
                    "gpg's folder {} is a link, and gpg runs the programs the settings in it name: Claktory can't keep agents from changing where the link leads. Replace the link with the folder itself.",
                    home.display()
                )));
            }
            Ok(meta) if meta.file_type().is_symlink() && !leads_straight(home) => {
                return Err(linked(format!(
                    "gpg's folder {} is a link that leads through another link, and gpg runs the programs the settings in it name: Claktory can't keep agents from changing where the links lead. Make the link lead to the folder itself.",
                    home.display()
                )));
            }
            _ => {}
        }
    }
    Ok(homes)
}

/// Whether the link `link` names where it leads as it really is (give or
/// take /private), so no other link on the way could be changed to lead it
/// elsewhere: only the link itself, which no command changes.
#[cfg(unix)]
fn leads_straight(link: &Path) -> bool {
    let unprivate = |path: &Path| -> PathBuf {
        match path.strip_prefix("/private") {
            Ok(short) if ["var", "tmp", "etc"].iter().any(|top| short.starts_with(top)) => Path::new("/").join(short),
            _ => path.to_path_buf(),
        }
    };
    let (Ok(target), Some(Ok(parent))) = (std::fs::read_link(link), link.parent().map(std::fs::canonicalize)) else { return false };
    let named = parent.join(target);
    let named: PathBuf = named.components().filter(|part| !matches!(part, std::path::Component::CurDir)).collect();
    std::fs::canonicalize(link).is_ok_and(|real| unprivate(&real) == unprivate(&named))
}

/// `gpg_settings`' files in the homes `homes`.
#[cfg(unix)]
pub(crate) fn gpg_settings_in(homes: &[PathBuf], make: bool) -> Result<Vec<(PathBuf, std::os::fd::OwnedFd)>, GpgProblem> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    // SAFETY: getuid only reads this process's id.
    let uid = unsafe { libc::getuid() };
    let c = |text: &std::ffi::OsStr| std::ffi::CString::new(text.as_encoded_bytes()).map_err(|_| format!("{} holds a NUL", text.display()));
    let surprise = |path: &Path| format!("{} isn't a file of yours, and gpg runs the programs it names", path.display());
    let shared = |path: &Path| GpgProblem {
        why: format!(
            "{} also has another name, and gpg runs the programs it names: Claktory can't keep agents from changing it through that name. Make it a file of its own.",
            path.display()
        ),
        shared: true,
    };
    let at = |dir: &OwnedFd, name: &std::ffi::CStr| -> Option<libc::stat> {
        // SAFETY: fstatat fills `stat` for a name in a folder we hold open.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        (unsafe { libc::fstatat(dir.as_raw_fd(), name.as_ptr(), &raw mut stat, libc::AT_SYMLINK_NOFOLLOW) } == 0).then_some(stat)
    };
    // Each home open, and every setting already there checked, before
    // anything is made: a refusal leaves the person's files as they were.
    // A setting with another name, here or where a link leads, comes before
    // any other problem: it refuses, where the others are kept by their
    // paths.
    let mut opened = Vec::new();
    let mut kept_by_paths: Option<GpgProblem> = None;
    for home in homes {
        let Ok(home) = std::fs::canonicalize(home) else { continue };
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: a NUL-terminated path.
        let dir = unsafe { libc::open(c(home.as_os_str())?.as_ptr(), flags) };
        if dir < 0 {
            return Err(format!("gpg's folder {} isn't a folder of yours", home.display()).into());
        }
        // SAFETY: a descriptor open just now, ours alone.
        let dir = unsafe { OwnedFd::from_raw_fd(dir) };
        for name in GPG_SETTINGS {
            let path = home.join(name);
            let Some(stat) = at(&dir, &c(std::ffi::OsStr::new(name))?) else { continue };
            match stat.st_mode & libc::S_IFMT {
                libc::S_IFLNK => {
                    use std::os::unix::fs::MetadataExt;
                    let end = hops_to(&path).pop().and_then(|end| std::fs::symlink_metadata(end).ok());
                    if end.is_some_and(|meta| meta.is_file() && meta.nlink() > 1) {
                        return Err(shared(&path));
                    }
                    kept_by_paths.get_or_insert_with(|| {
                        format!(
                            "{} is a link, and gpg runs the programs its settings name: Claktory can't keep agents from changing where the link leads. Replace the link with the file itself.",
                            path.display()
                        )
                        .into()
                    });
                }
                libc::S_IFREG if stat.st_uid == uid && stat.st_nlink > 1 => return Err(shared(&path)),
                libc::S_IFREG if stat.st_uid == uid => {}
                _ => {
                    kept_by_paths.get_or_insert_with(|| surprise(&path).into());
                }
            }
        }
        opened.push((home, dir));
    }
    if let Some(problem) = kept_by_paths {
        return Err(problem);
    }
    let mut found = Vec::new();
    for (home, dir) in &opened {
        for name in GPG_SETTINGS {
            let path = home.join(name);
            let name = c(std::ffi::OsStr::new(name))?;
            if make && at(dir, &name).is_none() {
                let made = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
                // SAFETY: a NUL-terminated name in a folder we hold open; closed at once.
                let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), made, 0o600 as libc::c_uint) };
                if fd >= 0 {
                    // SAFETY: a descriptor open just now, ours alone.
                    drop(unsafe { OwnedFd::from_raw_fd(fd) });
                }
            }
            if at(dir, &name).is_none() {
                continue;
            }
            let open = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
            // SAFETY: a NUL-terminated name in a folder we hold open.
            let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), open) };
            if fd < 0 {
                return Err(surprise(&path).into());
            }
            // SAFETY: a descriptor open just now, ours alone.
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            // SAFETY: fstat fills `stat` for a descriptor we hold.
            let mut stat: libc::stat = unsafe { std::mem::zeroed() };
            // SAFETY: as above.
            let file = unsafe { libc::fstat(fd.as_raw_fd(), &raw mut stat) } == 0
                && stat.st_mode & libc::S_IFMT == libc::S_IFREG
                && stat.st_uid == uid;
            if !file {
                return Err(surprise(&path).into());
            }
            if stat.st_nlink != 1 {
                return Err(shared(&path));
            }
            found.push((path, fd));
        }
    }
    Ok(found)
}

/// Starts the person's gpg-agent, keyboxd where gpg uses it, and dirmngr
/// (which fetches keys), when they aren't running, as the person's own
/// first gpg would: a contained command can't start them (their sockets are
/// kept, never made), so an agent's first signed commit since the person
/// logged in would fail. Only through a gpgconf an administrator installed,
/// starting the programs of that same install (`crate::programs::trusted`), with nothing of the
/// agent's in its environment; at most once a minute.
#[cfg(unix)]
fn gpg_started(user: &Path) {
    // It waits on gpgconf: a runtime's worker hands its other work on first.
    match tokio::runtime::Handle::try_current().map(|handle| handle.runtime_flavor()) {
        Ok(tokio::runtime::RuntimeFlavor::MultiThread) => tokio::task::block_in_place(|| gpg_started_now(user)),
        _ => gpg_started_now(user),
    }
}

#[cfg(unix)]
fn gpg_started_now(user: &Path) {
    static TRIED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    let home = std::env::var_os("GNUPGHOME").map(PathBuf::from).unwrap_or_else(|| user.join(".gnupg"));
    let keyboxd = std::fs::read_to_string(home.join("common.conf")).is_ok_and(|text| text.lines().any(|line| line.trim() == "use-keyboxd"));
    let wanted: Vec<&str> = [("gpg-agent", "S.gpg-agent", true), ("keyboxd", "S.keyboxd", keyboxd), ("dirmngr", "S.dirmngr", true)]
        .into_iter()
        .filter(|(_, socket, wanted)| *wanted && !gpg_listening(&home, socket))
        .map(|(component, _, _)| component)
        .collect();
    if wanted.is_empty() || !home.is_dir() {
        return;
    }
    {
        let mut tried = crate::locking::lock(&TRIED);
        if tried.is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(60)) {
            return;
        }
        *tried = Some(std::time::Instant::now());
    }
    let Some(components) = gpgconf(&["--list-components"], user) else { return };
    for component in wanted {
        let program = components.lines().find_map(|line| {
            let mut fields = line.split(':');
            (fields.next() == Some(component)).then(|| fields.nth(1)).flatten().map(|path| PathBuf::from(path.replace("%3a", ":")))
        });
        if program.is_some_and(|program| crate::programs::trusted(&program)) && gpgconf(&["--launch", component], user).is_none() {
            tracing::warn!(component, "gpg's {component} couldn't be started for agents' commands");
        }
    }
}

/// What an administrator's gpgconf (`crate::programs::trusted`: in the
/// system's folders, or GPG Suite's on a Mac; never Homebrew's) prints for
/// `args`, run by the path that was checked, with nothing of an agent's in
/// its environment; None without one, or when it fails or takes more than
/// 5 seconds.
#[cfg(unix)]
pub(crate) fn gpgconf(args: &[&str], user: &Path) -> Option<String> {
    let mut folders: Vec<PathBuf> = std::env::split_paths(crate::programs::SYSTEM_PATH).collect();
    if cfg!(target_os = "macos") {
        folders.push(PathBuf::from("/usr/local/MacGPG2/bin"));
    }
    let gpgconf = folders.iter().filter_map(|folder| std::fs::canonicalize(folder.join("gpgconf")).ok()).find(|path| crate::programs::trusted(path))?;
    let mut command = std::process::Command::new(&gpgconf);
    command.args(args).env_clear().env("HOME", user).env("PATH", crate::programs::SYSTEM_PATH);
    if let Some(home) = std::env::var_os("GNUPGHOME") {
        command.env("GNUPGHOME", home);
    }
    let mut child = command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().ok()?;
    let started = std::time::Instant::now();
    while child.try_wait().ok()?.is_none() {
        if started.elapsed() > std::time::Duration::from_secs(5) {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut out).ok()?;
    Some(out)
}

/// Whether gpg's `socket` listens where gpg puts it: in its home, or in
/// this user's runtime folder for the default home.
#[cfg(unix)]
fn gpg_listening(home: &Path, socket: &str) -> bool {
    use std::os::unix::fs::FileTypeExt;
    // SAFETY: getuid only reads this process's id.
    let uid = unsafe { libc::getuid() };
    [home.join(socket), PathBuf::from(format!("/run/user/{uid}/gnupg")).join(socket)]
        .iter()
        .any(|path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_socket()))
}

/// Makes `temp` (`Profile::own_temp`: `<the person's T>/claktory/<name>`
/// on a Mac, `/tmp/claktory-<uid>/<name>` on Linux, or in `user`'s home
/// folder), only the person's to
/// read, with no link on the way, which could have the allowance for the
/// command's own sockets name the person's.
#[cfg(unix)]
pub(crate) fn own_temp_made(temp: &Path, user: &Path) -> Result<(), String> {
    let not_its_own = || format!("its temporary folder {} isn't a folder of its own", temp.display());
    let (Some(agent), Some(parent)) = (temp.file_name(), temp.parent()) else {
        return Err(not_its_own());
    };
    let (Some(name), Some(base)) = (parent.file_name(), parent.parent()) else {
        return Err(not_its_own());
    };
    if let Ok(inside) = temp.strip_prefix(user) {
        folders_made(user, inside, 0o700)?;
    } else if cfg!(target_os = "linux") {
        // The computer's temporary folder, everyone's: the folder of this
        // user's in it is made where missing, and must be theirs.
        std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
            .create(parent)
            .or_else(|error| if error.kind() == std::io::ErrorKind::AlreadyExists { Ok(()) } else { Err(error) })
            .map_err(|error| format!("{}: {error}", parent.display()))?;
        folders_made(parent, Path::new(agent), 0o700)?;
    } else {
        folders_made(base, &Path::new(name).join(agent), 0o700)?;
    }
    if std::fs::canonicalize(temp).map_err(|_| not_its_own())? != temp {
        return Err(not_its_own());
    }
    Ok(())
}

/// How `agent`'s next command is contained: None while containment is off.
pub(crate) fn contained(factory: &Factory, agent: &str) -> Result<Option<factory_agent::sandbox::Contained>, String> {
    if !on(factory) {
        return Ok(None);
    }
    // This computer can't contain them now: each is refused here, rather
    // than left to fail as it starts.
    let ready = match unavailable(&factory.home) {
        Some(why) => Err(why),
        None => Ok(()),
    };
    let contained = ready.and_then(|()| profile(factory, agent)).and_then(|profile| {
        debug_assert!(!profile.movable, "an agent's own commands may never move its folders");
        #[cfg(unix)]
        let profile = {
            let mut profile = profile;
            let me = factory.lock().config.agent(agent).cloned();
            profile.docker = me.and_then(|me| {
                crate::docker::for_command(factory, &me, &profile.user, profile.temp.as_deref(), profile.own_temp.as_deref(), &profile.folders)
            });
            profile
        };
        #[cfg(unix)]
        gpg_started(&profile.user);
        framed(factory, &profile)
    });
    match &contained {
        Ok(_) => contained_here(factory),
        Err(_) => refused_before_notice(factory),
    }
    contained.map(Some)
}

/// git as factoryd runs it on `agent`'s checkout (gap 4): inside its
/// sandbox while containment is on.
pub(crate) fn git_for(factory: &Factory, agent: &str) -> Result<crate::programs::Program, String> {
    Ok(as_git(contained(factory, agent)?))
}

/// `git_for` an agent deleted or with Own checkout turned off
/// (`contained_retiring`).
pub(crate) fn git_retiring(
    factory: &Factory,
    config: &crate::config::Config,
    me: &crate::config::AgentConfig,
) -> Result<crate::programs::Program, String> {
    Ok(as_git(contained_retiring(factory, config, me)?))
}

fn as_git(contained: Option<factory_agent::sandbox::Contained>) -> crate::programs::Program {
    match contained {
        Some(contained) => crate::programs::Program::Contained("git".to_owned(), contained),
        None => crate::programs::Program::Plain("git".to_owned()),
    }
}

/// How factoryd's git is contained on the checkouts of `me`, an agent
/// deleted or with Own checkout turned off, as `config` had it (gap 4):
/// as its commands were, but never writing config.json, which removing a
/// checkout has no need of.
pub(crate) fn contained_retiring(
    factory: &Factory,
    config: &crate::config::Config,
    me: &crate::config::AgentConfig,
) -> Result<Option<factory_agent::sandbox::Contained>, String> {
    if !on(factory) {
        return Ok(None);
    }
    let mut profile = profile_in(factory, config, me)?;
    profile.write_config = false;
    profile.movable = true;
    framed(factory, &profile).map(Some)
}

/// How a program factoryd runs for no agent is contained when it can't be
/// trusted to run outside (`crate::programs`): as an agent's command is,
/// keys, socket and config.json and all, with no folder of its own.
pub(crate) fn nobody(home: &Home) -> Result<factory_agent::sandbox::Contained, String> {
    let profile = nobody_profile(home).ok_or_else(|| "Claktory can't tell where your home folder is".to_owned())?;
    framed_in(home, &profile)
}

/// The profile of what runs for no agent (`nobody`).
fn nobody_profile(home: &Home) -> Option<Profile> {
    let user = user_home(home)?;
    Some(Profile {
        home: real(home.root()),
        user: real(&user),
        app_socket: real(&crate::authority::socket_path(home)),
        write_config: false,
        folders: Vec::new(),
        browser: crate::browser_host::confine::set_up_root(),
        others: others(home),
        temp: Some(real(&crate::authority::user_temp())),
        held: held(),
        own_temp: None,
        movable: false,
        agent_folder: None,
        // Claktory's own git makes and moves agents' checkouts there.
        own_trees: Some(real(&crate::trees::trees_dir(home))),
        workspace: Some(real(&home.workspace())),
        docker: None,
        worker: false,
        workers: worker_homes(&real(&user)),
    })
}

/// The profile of a placed agent's commands on the worker whose folder is
/// `dir`: as at home, with the worker's folder as Claktory's home
/// (`Profile::worker`) and the agent's places there, and of `folders` (the
/// call's, and the repositories of the agent's own checkouts there) only
/// those `worker_folders` keeps.
pub(crate) fn worker_profile(dir: &Path, agent: &str, folders: &[PathBuf]) -> Result<Profile, String> {
    let home = Home::new(dir.to_path_buf());
    let user = real(&user_home(&home).ok_or_else(|| "the worker can't tell where your home folder is".to_owned())?);
    let dir = real(dir);
    Ok(Profile {
        app_socket: dir.join("app.sock"),
        write_config: false,
        folders: worker_folders(&dir, agent, folders),
        browser: crate::browser_host::confine::set_up_root(),
        others: others(&home),
        temp: Some(real(&crate::authority::user_temp())),
        held: held(),
        own_temp: own_temp(&own_temp_name(agent, &dir), &user),
        movable: false,
        agent_folder: own_place(&dir.join(AGENTS), agent),
        own_trees: own_place(&dir.join(WORKER_TREES), agent),
        workspace: Some(dir.join("workspace")),
        docker: None,
        worker: true,
        workers: worker_homes(&user).into_iter().filter(|home| *home != dir).collect(),
        home: dir,
        user,
    })
}

/// Where a worker keeps its agents' checkouts, a folder each.
const WORKER_TREES: &str = "trees";

/// Of `folders` on the worker in `dir`, the ones `agent`'s commands may
/// write: each as it really is (one named through a link is left out),
/// and strictly inside the worker's workspace, projects or project
/// folders, or in the agent's own folder or checkouts there, or a
/// repository of its own checkouts (`repos/<key>.git`, which the worker's
/// own records name, never the agent).
fn worker_folders(dir: &Path, agent: &str, folders: &[PathBuf]) -> Vec<PathBuf> {
    let shared = ["workspace", "projects", "folders"].map(|name| dir.join(name));
    let own: Vec<PathBuf> = [own_place(&dir.join(AGENTS), agent), own_place(&dir.join(WORKER_TREES), agent)].into_iter().flatten().collect();
    let repos = dir.join(WORKER_REPOS);
    let mut kept: Vec<PathBuf> = folders
        .iter()
        .filter(|folder| real(folder) == **folder)
        .filter(|folder| {
            shared.iter().any(|place| folder.starts_with(place) && *folder != place)
                || own.iter().any(|place| folder.starts_with(place))
                || folder.parent() == Some(repos.as_path())
        })
        .cloned()
        .collect();
    kept.sort();
    kept.dedup();
    kept
}

/// How a placed agent's next command on the worker in `dir` is contained:
/// None when home's call says not to (`contain`), refused when this
/// computer can't contain it now. `folders` as `worker_profile` takes them.
pub(crate) fn worker_contained(
    dir: &Path,
    agent: &str,
    folders: &[PathBuf],
    contain: bool,
) -> Result<Option<factory_agent::sandbox::Contained>, String> {
    if !contain {
        return Ok(None);
    }
    let home = Home::new(dir.to_path_buf());
    if let Some(why) = unavailable(&home) {
        return Err(why);
    }
    let profile = worker_profile(dir, agent, folders)?;
    #[cfg(unix)]
    gpg_started(&profile.user);
    framed_in(&home, &profile).map(Some)
}

/// What a placed agent's tools on the worker in `dir` ask before each
/// command and file call (`worker_contained`), `contain` saying whether
/// to as each asks.
pub(crate) fn worker_contain(
    dir: &Path,
    agent: &str,
    folders: Vec<PathBuf>,
    contain: impl Fn() -> bool + Send + Sync + 'static,
) -> factory_agent::sandbox::Contain {
    let (dir, agent) = (dir.to_path_buf(), agent.to_owned());
    Arc::new(move || worker_contained(&dir, &agent, &folders, contain()))
}

/// git as the worker in `dir` runs it on `agent`'s checkouts there: inside
/// the agent's sandbox when home's request says to contain (`contain`).
pub(crate) fn worker_git(dir: &Path, agent: &str, folders: &[PathBuf], contain: bool) -> Result<crate::programs::Program, String> {
    Ok(as_git(worker_contained(dir, agent, folders, contain)?))
}

/// Whether the worker in `dir` can contain its agents' commands, as it
/// tells home (`computers::wire::Containing`).
pub(crate) fn worker_availability(dir: &Path) -> Availability {
    availability(&Home::new(dir.to_path_buf()))
}

/// Tests: the worker in `dir` (its folder as it runs, canonical) takes
/// `user` as the person's home and `exe` (the factoryd the test built) as
/// what applies its sandbox, as `set_user_home_for_test` and
/// `set_executable_for_test` do for a Claktory.
#[cfg(feature = "test-hooks")]
pub fn worker_for_test(dir: &Path, user: &Path, exe: &str) {
    let mut all = crate::locking::lock(&FOR_TEST);
    let test = all.get_or_insert_with(HashMap::new).entry(dir.to_path_buf()).or_default();
    test.user = Some(user.to_path_buf());
    test.exe = Some(PathBuf::from(exe));
}

/// Tests: the worker in `dir` can contain commands, as a host can,
/// wherever the test itself runs; a refused namespace wins.
#[cfg(feature = "test-hooks")]
pub fn worker_available_for_test(dir: &Path) {
    crate::locking::lock(&FOR_TEST).get_or_insert_with(HashMap::new).entry(dir.to_path_buf()).or_default().available = true;
}

/// Tests: the worker in `dir` can't contain commands (`refused`), or can
/// again.
#[cfg(feature = "test-hooks")]
pub fn worker_namespace_refused_for_test(dir: &Path, refused: bool) {
    crate::locking::lock(&FOR_TEST).get_or_insert_with(HashMap::new).entry(dir.to_path_buf()).or_default().namespace_refused = refused;
}

fn framed(factory: &Factory, profile: &Profile) -> Result<factory_agent::sandbox::Contained, String> {
    framed_in(&factory.home, profile)
}

fn framed_in(home: &Home, profile: &Profile) -> Result<factory_agent::sandbox::Contained, String> {
    let exe = executable(home).ok_or_else(|| "Claktory can't find its own program".to_owned())?;
    let profile = serde_json::to_vec(profile).map_err(|error| error.to_string())?;
    Ok(factory_agent::sandbox::Contained { exe, profile })
}

/// What `agent`'s bash asks before each command.
pub(crate) fn contain(factory: &Arc<Factory>, agent: &str) -> factory_agent::sandbox::Contain {
    let factory: Weak<Factory> = Arc::downgrade(factory);
    let agent = agent.to_owned();
    Arc::new(move || {
        let Some(factory) = factory.upgrade() else { return Err("Claktory is stopping".to_owned()) };
        contained(&factory, &agent)
    })
}

/// What `agent`'s file tools ask before each call (D9, G8): while
/// containment is on, they keep to what its commands may, whatever folders
/// it works in (a project folder that holds Claktory's home, say): never
/// Claktory's keys, or a hard link to one; never writing factory.db, the
/// tool token, Claktory's programs or what runs later as the person; and
/// config.json only while the agent is an admin, read at each call.
pub(crate) fn file_guard(factory: &Arc<Factory>, agent: &str) -> factory_agent::tools::FileGuard {
    let factory: Weak<Factory> = Arc::downgrade(factory);
    let agent = agent.to_owned();
    Arc::new(move |written: &Path, real: &Path, writes: bool| {
        let Some(factory) = factory.upgrade() else { return Err("Claktory is stopping.".to_owned()) };
        if !on(&factory) {
            return Ok(());
        }
        let profile = profile(&factory, &agent).map_err(|why| format!("Claktory can't check that path: {why}."))?;
        checked(&profile, written, real, writes)
    })
}

/// Whether a file tool of an agent contained by `profile` may touch the
/// file at `written` (really at `real`), writing or not.
fn checked(profile: &Profile, written: &Path, real: &Path, writes: bool) -> Result<(), String> {
    let home = &profile.home;
    let within = |path: &Path| written.starts_with(path) || real.starts_with(path);
    let keys = keys(profile);
    let sockets = std::iter::once(&profile.app_socket).chain(profile.others.iter().map(|other| &other.app_socket));
    if in_keys(&keys, written) || in_keys(&keys, real) || sockets.into_iter().any(|socket| within(socket)) {
        return Err(format!("{} is one of Claktory's keys: no agent reads or changes it.", written.display()));
    }
    // A hard link to a key, made elsewhere: the same file by another name.
    #[cfg(unix)]
    if let Ok(meta) = std::fs::metadata(real) {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() > 1 && keys.iter().filter(|key| !key.path.ends_with(WORKER_REPOS)).any(|key| holds_inode(&key.path, meta.dev(), meta.ino())) {
            return Err(format!("{} is one of Claktory's keys by another name: no agent reads or changes it.", written.display()));
        }
    }
    if !writes {
        return Ok(());
    }
    let starts = |path: &Path| {
        let (written, real) = (written.to_string_lossy(), real.to_string_lossy());
        let path = path.to_string_lossy();
        written.starts_with(path.as_ref()) || real.starts_with(path.as_ref())
    };
    let config = home.join("config.json");
    if !profile.write_config && starts(&config) {
        return Err("Only an admin agent can change Claktory's settings file, config.json.".to_owned());
    }
    let elsewhere = profile.others.iter().any(|other| within(&other.home)) || profile.workers.iter().any(|worker| *worker != profile.home && within(worker));
    let unwritable = elsewhere
        || READ_ONLY_FILES.iter().map(|name| home.join(name)).any(|path| starts(&path))
        || within(&home.join(PROGRAMS))
        || within(&home.join(RELEASES))
        || USER_FOLDERS.iter().chain(&USER_FILES).any(|name| within(&profile.user.join(name)));
    if unwritable {
        return Err(format!("{} can't be changed by an agent: Claktory keeps it, or it runs later as the person.", written.display()));
    }
    let own = profile.agent_folder.as_deref();
    if others_records(home, own, written) || others_records(home, own, real) {
        return Err(format!("{} is another agent's or a chat's: an agent changes only its own folder there.", written.display()));
    }
    if home_denies(profile, written) || home_denies(profile, real) {
        return Err(format!(
            "{} is in Claktory's own folder, where an agent changes only its own folder, its checkouts and the workspace.",
            written.display()
        ));
    }
    Ok(())
}

/// What of a profile says where `agent`'s commands write (`writes_denied`);
/// with no agent, every agent's: the workspace only.
#[cfg(unix)]
fn writing(factory: &Factory, agent: Option<&str>, home: &Path, user: &Path) -> Profile {
    let mut profile = Profile {
        home: home.to_path_buf(),
        user: real(user),
        app_socket: PathBuf::new(),
        write_config: false,
        folders: Vec::new(),
        browser: None,
        others: Vec::new(),
        temp: None,
        held: None,
        own_temp: None,
        movable: false,
        agent_folder: None,
        own_trees: None,
        workspace: Some(real(&factory.home.workspace())),
        docker: None,
        worker: false,
        workers: Vec::new(),
    };
    if let Some(agent) = agent {
        profile.agent_folder = own_place(&real(&home.join(AGENTS)), agent);
        profile.own_trees = own_place(&real(&crate::trees::trees_dir(&factory.home)), agent);
    }
    let config = factory.lock().config.clone();
    if let Some(me) = agent.and_then(|agent| config.agent(agent)) {
        let places = crate::runner::placed(factory, &config, me);
        profile.folders = std::iter::once(&places.folder).chain(&places.extra_dirs).map(|folder| real(folder)).collect();
        profile.write_config = crate::proposals::is_admin(me);
    }
    own_places_only(profile)
}

/// What in Claktory's home `profile`'s commands may write: its agent's own
/// folder, its checkouts' folder and the workspace (the folders it works
/// in there are in them: `own_places_only`); and config.json, with the
/// names that start so, for an admin (the
/// `bool`). Nothing else there: what Claktory keeps and runs (its tools,
/// apps, models), other agents' and the chats.
pub(crate) fn home_kept(profile: &Profile) -> Vec<(PathBuf, bool)> {
    let home = &profile.home;
    let mut kept: Vec<(PathBuf, bool)> = profile
        .agent_folder
        .iter()
        .chain(&profile.own_trees)
        .chain(&profile.workspace)
        .filter(|folder| folder.starts_with(home) && *folder != home)
        .map(|folder| (folder.clone(), false))
        .collect();
    if profile.write_config {
        kept.push((home.join("config.json"), true));
    }
    // A worker's places for its agents (`worker_folders`): its project
    // folders there, and the repositories of the agent's own checkouts.
    if profile.worker {
        kept.extend(profile.folders.iter().filter(|folder| folder.starts_with(home) && *folder != home).map(|folder| (folder.clone(), false)));
    }
    kept
}

/// Whether `path` is in Claktory's home but none of the places `profile`'s
/// commands may write there (`home_kept`).
pub(crate) fn home_denies(profile: &Profile, path: &Path) -> bool {
    path.starts_with(&profile.home)
        && !home_kept(profile).iter().any(|(kept, starting)| {
            path.starts_with(kept)
                || (*starting
                    && path.parent() == kept.parent()
                    && path
                        .file_name()
                        .zip(kept.file_name())
                        .is_some_and(|(name, start)| name.as_encoded_bytes().starts_with(start.as_encoded_bytes())))
        })
}

/// Whether `path` (canonical) is among the records in Claktory's `home`
/// that the commands of an agent whose folder is `own` can't write: the
/// chats, the agents' folder itself and every agent's folder but its own.
/// With no `own` (what runs for no agent), every agent's.
pub(crate) fn others_records(home: &Path, own: Option<&Path>, path: &Path) -> bool {
    path.starts_with(home.join(CHATS)) || (path.starts_with(home.join(AGENTS)) && !own.is_some_and(|own| path.starts_with(own)))
}

/// How many names the file has.
#[cfg(unix)]
fn links(meta: &std::fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::nlink(meta)
}

#[cfg(windows)]
fn links(_meta: &std::fs::Metadata) -> u64 {
    1
}

/// The path the system has for the open `file`, links resolved; None when
/// it can't say.
#[cfg(unix)]
fn path_of(file: &std::fs::File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStringExt;
        let mut buf = vec![0u8; libc::PATH_MAX as usize];
        // SAFETY: `buf` holds PATH_MAX bytes, as F_GETPATH needs, for an fd we hold.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) } == -1 {
            return None;
        }
        let len = buf.iter().position(|byte| *byte == 0)?;
        buf.truncate(len);
        Some(PathBuf::from(std::ffi::OsString::from_vec(buf)))
    }
    #[cfg(not(target_os = "macos"))]
    {
        // A file unlinked since it was opened reads "<path> (deleted)": one
        // in a key folder still starts with it and fails closed (Giorno
        // 49013); a key file's other names are the inode check's. Keep it so.
        std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()
    }
}

/// Whether the open `file` is one of Claktory's keys, in a home whose
/// agents' commands are contained: by where the system says it is, or by
/// its inode, for a hard link to one made elsewhere. Checked on what was
/// opened, so nothing swapped in after a look at its path gets through.
/// One whose place can't be told counts as one.
#[cfg(unix)]
pub(crate) fn is_a_key(file: &std::fs::File) -> bool {
    use std::os::unix::fs::MetadataExt;
    let homes: Vec<PathBuf> = crate::locking::lock(&CONTAINING).iter().flat_map(|homes| homes.values().flatten()).cloned().collect();
    if homes.is_empty() {
        return false;
    }
    let Ok(meta) = file.metadata() else { return true };
    let Some(real) = path_of(file) else { return true };
    homes.iter().any(|home| {
        let real_home = home.canonicalize().unwrap_or_else(|_| home.clone());
        let keys: Vec<PathBuf> =
            KEY_FOLDERS.iter().chain(&KEY_FILES).flat_map(|name| [home.join(name), real_home.join(name)]).collect();
        keys.iter().any(|key| real.starts_with(key)) || (meta.nlink() > 1 && keys.iter().any(|key| holds_inode(key, meta.dev(), meta.ino())))
    })
}

/// Windows contains nothing yet, so no home there is containing; one that
/// were would fail closed.
#[cfg(windows)]
pub(crate) fn is_a_key(_file: &std::fs::File) -> bool {
    containing()
}

/// Opens `path` to read on an agent's behalf (a comment's file, a file it
/// sends through a pipe), without waiting on a pipe: refused when what it
/// opened is one of Claktory's keys while agents' commands are contained,
/// so factoryd never reads for an agent what its commands can't (Fugo
/// 47745). Read from the file it returns, never the path again.
pub(crate) fn open_unless_key(path: &Path) -> std::io::Result<std::fs::File> {
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut open, libc::O_NONBLOCK);
    let file = open.open(path)?;
    if is_a_key(&file) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("{} is one of Claktory's keys: no agent reads it.", path.display()),
        ));
    }
    Ok(file)
}

/// `open_unless_key`'s file read whole, as long as it's a plain file: at
/// most `most` bytes and one more, so a caller sees one that grew past it.
pub(crate) fn read_unless_key(path: &Path, most: u64) -> std::io::Result<Vec<u8>> {
    let file = open_unless_key(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("{} isn't a file", path.display())));
    }
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(file, most.saturating_add(1)), &mut bytes)?;
    Ok(bytes)
}

/// Whether the file or folder `path` holds, or is, the file (`dev`, `ino`).
#[cfg(unix)]
fn holds_inode(path: &Path, dev: u64, ino: u64) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::symlink_metadata(path) else { return false };
    if !meta.is_dir() {
        return meta.dev() == dev && meta.ino() == ino;
    }
    std::fs::read_dir(path).into_iter().flatten().flatten().any(|entry| holds_inode(&entry.path(), dev, ino))
}

/// `factoryd sandboxed --profile-fd N -- PROGRAM ARGS…`: reads the profile
/// from descriptor N, applies it to this process, then becomes PROGRAM.
/// Never returns on success; on any failure it says why and exits 126,
/// having run nothing.
#[cfg(unix)]
pub fn run_sandboxed(args: &[String]) -> std::process::ExitCode {
    let refuse = |why: String| {
        eprintln!("{}: {why}", factory_agent::sandbox::REFUSED);
        std::process::ExitCode::from(126)
    };
    #[cfg(target_os = "linux")]
    if let [probe] = args
        && probe == linux::PROBE
    {
        return if linux::probe() { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE };
    }
    #[cfg(target_os = "linux")]
    if let [flag] = args
        && flag == linux::APPARMOR_SETUP
    {
        return match std::env::current_exe().ok().and_then(|exe| linux::setup(&real(&exe))) {
            Some(command) => {
                println!("{command}");
                std::process::ExitCode::SUCCESS
            }
            None => std::process::ExitCode::FAILURE,
        };
    }
    let (fd, program) = match args {
        [flag, fd, dashes, program @ ..] if flag == "--profile-fd" && dashes == "--" && !program.is_empty() => match fd.parse::<i32>() {
            Ok(fd) => (fd, program),
            Err(_) => return refuse("the profile's descriptor isn't a number".to_owned()),
        },
        _ => return refuse("usage: factoryd sandboxed --profile-fd N -- PROGRAM [ARGS…]".to_owned()),
    };
    let profile = match factory_agent::sandbox::read_profile(fd) {
        Ok(bytes) => match serde_json::from_slice::<Profile>(&bytes) {
            Ok(profile) => profile,
            Err(error) => return refuse(format!("its profile doesn't read: {error}")),
        },
        Err(error) => return refuse(format!("its profile didn't arrive: {error}")),
    };
    // Nothing but the standard three goes on into the program: a descriptor another thread of factoryd's had open
    // without close-on-exec as this one was started (on macOS, a profile
    // pipe in the moment before its close-on-exec is set) would otherwise
    // reach agent code.
    if let Err(why) = close_on_exec_from(3) {
        return refuse(why);
    }
    let mut command = std::process::Command::new(&program[0]);
    command.args(&program[1..]);
    if let Some(temp) = &profile.own_temp {
        if let Err(why) = own_temp_made(temp, &profile.user) {
            return refuse(why);
        }
        command
            .env("TMPDIR", format!("{}/", temp.display()))
            .env("TMUX_TMPDIR", temp)
            .env("XDG_RUNTIME_DIR", temp)
            .env(SSH_CONTROL, ssh_control(temp).unwrap_or_default());
    }
    if let Some(docker) = &profile.docker {
        command.envs(docker.environment(&std::env::current_dir().unwrap_or_default()));
    }
    if let Some(path) = std::env::var_os("PATH")
        && let Some((path, reals)) = with_stand_ins(&profile.home, &path)
    {
        command.env("PATH", path).envs(reals);
    }
    match apply(&profile) {
        Ok(Some(gpg)) => {
            command.env(GPG_REFUSED, gpg_refused(&gpg));
        }
        Ok(None) => {}
        Err(why) => return refuse(why),
    }
    let error = std::os::unix::process::CommandExt::exec(&mut command);
    refuse(format!("{} didn't start: {error}", program[0]))
}

/// Windows contains nothing yet: it runs nothing.
#[cfg(windows)]
pub fn run_sandboxed(_args: &[String]) -> std::process::ExitCode {
    eprintln!("{}: {UNAVAILABLE}", factory_agent::sandbox::REFUSED);
    std::process::ExitCode::from(126)
}

/// Sets close-on-exec on every descriptor of this process from `first` up.
#[cfg(unix)]
fn close_on_exec_from(first: i32) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    let folder = "/proc/self/fd";
    #[cfg(not(target_os = "linux"))]
    let folder = "/dev/fd";
    let entries = std::fs::read_dir(folder).map_err(|error| format!("can't list its descriptors: {error}"))?;
    let open: Vec<i32> = entries.flatten().filter_map(|entry| entry.file_name().to_str()?.parse().ok()).filter(|fd| *fd >= first).collect();
    for fd in open {
        // SAFETY: a plain fcntl; one that's no longer open (the listing's
        // own) says EBADF, which is fine.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::EBADF) {
                return Err(format!("can't close descriptor {fd} for the program: {error}"));
            }
        }
    }
    Ok(())
}

/// What turning containment on says where it can't work.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) const UNAVAILABLE: &str = "Containing agents' commands isn't available on this computer yet.";

/// Whether this computer can contain `home`'s agents' commands (`apply`).
pub(crate) fn supported(home: &Home) -> bool {
    unavailable(home).is_none()
}

/// Why this computer can't contain `home`'s agents' commands, or None when
/// it can.
pub(crate) fn unavailable(home: &Home) -> Option<String> {
    availability(home).why
}

/// Whether this computer can contain agents' commands: if not, why, and
/// the command that would make it able to, when one would.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Availability {
    pub(crate) why: Option<String>,
    pub(crate) setup: Option<String>,
    /// `setup` restarts the computer (a newer kernel).
    pub(crate) restarts: bool,
}

pub(crate) fn availability(home: &Home) -> Availability {
    let test = for_test(home);
    if test.namespace_refused {
        return Availability { why: Some(NO_NAMESPACE.to_owned()), ..Availability::default() };
    }
    if test.available {
        return Availability::default();
    }
    availability_here(executable(home))
}

/// Why containing is unavailable without a namespace.
pub const NO_NAMESPACE: &str = "This computer blocks what containing commands needs.";

/// On a Mac, unless Claktory itself runs in a sandbox (started from a
/// contained command, say), where none can start inside it.
#[cfg(target_os = "macos")]
fn availability_here(_exe: Option<PathBuf>) -> Availability {
    if seatbelt::this_process_contained() {
        return Availability { why: Some(IN_A_SANDBOX.to_owned()), ..Availability::default() };
    }
    Availability { why: listing_refused(), ..Availability::default() }
}

/// Why no command can be contained here when the sockets this user's
/// programs listen on can't be listed, which every command's profile needs
/// (`seatbelt::profile`); asked at most once a minute, since listing reads
/// every process's descriptors.
#[cfg(target_os = "macos")]
fn listing_refused() -> Option<String> {
    static ASKED: Mutex<Option<(std::time::Instant, Option<String>)>> = Mutex::new(None);
    let mut asked = crate::locking::lock(&ASKED);
    if let Some((at, why)) = asked.as_ref()
        && at.elapsed() < std::time::Duration::from_secs(60)
    {
        return why.clone();
    }
    let why = seatbelt::listing_refused().map(|why| format!("Claktory can't contain agents' commands here: {why}."));
    *asked = Some((std::time::Instant::now(), why.clone()));
    why
}

/// Why containing is unavailable where Claktory itself runs in a sandbox.
#[cfg(target_os = "macos")]
const IN_A_SANDBOX: &str = "Claktory itself runs inside a sandbox here, so it can't contain agents' commands.";

/// On Linux, asked of each program that applies the sandbox again at most
/// once a minute, since asking starts a process and an administrator may
/// have just made it possible.
#[cfg(target_os = "linux")]
fn availability_here(exe: Option<PathBuf>) -> Availability {
    type Asked = HashMap<Option<PathBuf>, (std::time::Instant, Availability)>;
    static ASKED: Mutex<Option<Asked>> = Mutex::new(None);
    let mut asked = crate::locking::lock(&ASKED);
    let asked = asked.get_or_insert_with(HashMap::new);
    match asked.get(&exe) {
        Some((at, availability)) if at.elapsed() < std::time::Duration::from_secs(60) => availability.clone(),
        _ => {
            let availability = linux::availability(exe.as_deref());
            asked.insert(exe, (std::time::Instant::now(), availability.clone()));
            availability
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn availability_here(_exe: Option<PathBuf>) -> Availability {
    Availability { why: Some(UNAVAILABLE.to_owned()), ..Availability::default() }
}

/// Applies `profile` to this process and everything it starts: why
/// agents' commands go without the person's gpg-agent, if they do
/// (`GpgProblem`).
#[cfg(target_os = "macos")]
fn apply(profile: &Profile) -> Result<Option<String>, String> {
    let (text, gpg) = seatbelt::profile(profile)?;
    seatbelt::apply(&text).map(|()| gpg)
}

#[cfg(target_os = "linux")]
fn apply(profile: &Profile) -> Result<Option<String>, String> {
    linux::apply(profile)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    #[cfg(unix)]
    use std::time::{Duration, SystemTime};

    use super::{Other, Profile, checked};

    #[cfg(target_os = "macos")]
    #[test]
    fn contained_brew_says_why_it_cant_install_and_runs_the_rest() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::fs::canonicalize(std::env::temp_dir()).expect("temp").join(format!("claktory-brew-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("homebrew")).expect("folders");
        let real = dir.join("homebrew/brew");
        std::fs::write(&real, "#!/bin/sh\necho real \"$@\"\n").expect("brew");
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).expect("its mode");
        let home = dir.join("home");
        let path = std::env::join_paths([dir.join("empty"), dir.join("homebrew")]).expect("PATH");
        assert_eq!(super::with_stand_ins(&home, &path), None, "no stand-in written yet");
        std::fs::create_dir_all(home.join("bin/contained")).expect("its folder");
        let planted = dir.join("planted");
        std::fs::write(&planted, "the person's").expect("a file of the person's");
        std::os::unix::fs::symlink(&planted, home.join("bin/contained/brew")).expect("a link where the stand-in goes");
        super::write_stand_ins(&home).expect("written");
        assert_eq!(std::fs::read_to_string(&planted).expect("still there"), "the person's", "written through a link");
        let (path, reals) = super::with_stand_ins(&home, &path).expect("a brew to stand in for");
        assert_eq!(reals, [("CLAKTORY_REAL_BREW", real)], "no docker here");
        let brew = reals[0].1.clone();
        assert_eq!(std::env::split_paths(&path).next(), Some(home.join("bin/contained")));
        let run = |arg: &str| {
            std::process::Command::new("brew").arg(arg).env("PATH", &path).env("CLAKTORY_REAL_BREW", &brew).output().expect("brew")
        };
        let install = run("install");
        assert!(!install.status.success());
        assert_eq!(String::from_utf8_lossy(&install.stderr).trim(), super::HOMEBREW);
        assert_eq!(String::from_utf8_lossy(&run("--prefix").stdout).trim(), "real --prefix");
        assert_eq!(super::with_stand_ins(&home, std::ffi::OsStr::new("/nowhere")), None, "no Homebrew");
        std::fs::remove_dir_all(&dir).expect("clean");
    }

    #[cfg(unix)]
    #[test]
    fn a_contained_engine_says_why_it_cant_run_and_still_gives_its_version() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::fs::canonicalize(std::env::temp_dir()).expect("temp").join(format!("claktory-engine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("tools")).expect("folders");
        let real = dir.join("tools/docker");
        std::fs::write(&real, "#!/bin/sh\necho real \"$@\"\n").expect("docker");
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).expect("its mode");
        let home = dir.join("home");
        std::fs::create_dir_all(&home).expect("Claktory's home");
        super::write_stand_ins(&home).expect("written");
        let (path, reals) = super::with_stand_ins(&home, std::ffi::OsStr::new(&dir.join("tools"))).expect("a docker to stand in for");
        assert_eq!(reals, [("CLAKTORY_REAL_DOCKER", real.clone())]);
        let run = |args: &[&str]| std::process::Command::new("docker").args(args).env("PATH", &path).envs(reals.clone()).output().expect("docker");
        for args in [&["run", "--rm", "alpine"][..], &["compose", "up"], &["ps"], &[]] {
            let refused = run(args);
            assert!(!refused.status.success(), "{args:?} ran");
            assert_eq!(String::from_utf8_lossy(&refused.stderr).trim(), super::ENGINE, "{args:?}");
            assert!(refused.stdout.is_empty(), "{args:?} reached the real docker");
        }
        assert_eq!(String::from_utf8_lossy(&run(&["--version"]).stdout).trim(), "real --version");
        let compose = std::process::Command::new(home.join("bin/contained/docker-compose")).arg("--version").output().expect("docker-compose");
        assert!(!compose.status.success() && compose.stdout.is_empty(), "no docker-compose of the person's to run");
        std::fs::remove_dir_all(&dir).expect("clean");
    }

    /// A contained xcodebuild, xcrun or swift builds Swift packages without
    /// their own sandbox, which can't start inside the command's, and runs
    /// anything else as asked.
    #[cfg(target_os = "macos")]
    #[test]
    fn contained_xcode_tools_build_packages_without_their_own_sandbox() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::fs::canonicalize(std::env::temp_dir()).expect("temp").join(format!("claktory-xcode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("tools")).expect("folders");
        for name in ["xcodebuild", "xcrun", "swift"] {
            let real = dir.join("tools").join(name);
            std::fs::write(&real, format!("#!/bin/sh\necho {name} \"$@\"\n")).expect("a tool");
            std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).expect("its mode");
        }
        let home = dir.join("home");
        std::fs::create_dir_all(&home).expect("Claktory's home");
        super::write_stand_ins(&home).expect("written");
        let (path, reals) = super::with_stand_ins(&home, dir.join("tools").as_os_str()).expect("tools to stand in for");
        let run = |args: &[&str]| {
            let output = std::process::Command::new(args[0]).args(&args[1..]).env("PATH", &path).envs(reals.clone()).output().expect("ran");
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        };
        let none = super::NO_PACKAGE_SANDBOX;
        let said = [
            run(&["xcodebuild", "-list"]),
            run(&["xcrun", "xcodebuild", "-list"]),
            run(&["xcrun", "swift", "build", "-c", "release"]),
            run(&["xcrun", "simctl", "list"]),
            run(&["swift", "test"]),
            run(&["swift", "--version"]),
        ];
        std::fs::remove_dir_all(&dir).expect("clean");
        assert_eq!(
            said,
            [
                format!("xcodebuild {none} -list"),
                format!("xcrun xcodebuild {none} -list"),
                "xcrun swift build --disable-sandbox -c release".to_owned(),
                "xcrun simctl list".to_owned(),
                "swift test --disable-sandbox".to_owned(),
                "swift --version".to_owned(),
            ]
        );
    }

    /// The dev Claktory's Rivet and the person's own Rivet share the
    /// person's temporary folder, never a folder of their own in it.
    #[test]
    fn agents_of_one_id_in_two_claktories_get_temporary_folders_of_their_own() {
        let real = super::own_temp_name("rivet", Path::new("/Users/ana/.factory"));
        let dev = super::own_temp_name("rivet", Path::new("/Users/ana/.factory-dev"));
        assert_ne!(real, dev);
        assert!(real.starts_with("rivet-") && dev.starts_with("rivet-"), "{real} {dev}");
    }

    /// A contained ssh keeps its shared connections in the command's own
    /// folder whatever the person's settings name, or makes none where a
    /// socket's path there would be too long.
    #[cfg(unix)]
    #[test]
    fn a_contained_ssh_shares_connections_only_in_its_own_folder() {
        let Some(ssh) = std::env::split_paths(crate::programs::SYSTEM_PATH).map(|folder| folder.join("ssh")).find(|ssh| ssh.is_file()) else {
            eprintln!("skipped: no ssh here");
            return;
        };
        let dir = std::fs::canonicalize("/tmp").expect("temp").join(format!("cl-ssh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        let own = dir.join("own");
        std::fs::create_dir_all(&home).expect("Claktory's home");
        std::fs::create_dir_all(&own).expect("its own folder");
        let settings = dir.join("config");
        std::fs::write(&settings, "Host *\n  ControlMaster auto\n  ControlPath ~/.ssh/cm-%C\n").expect("the person's ssh settings");
        super::write_stand_ins(&home).expect("written");
        let folder = ssh.parent().expect("its folder");
        let (path, reals) = super::with_stand_ins(&home, folder.as_os_str()).expect("an ssh to stand in for");
        let asked = |control: &str| {
            let output = std::process::Command::new("ssh")
                .args(["-F", &settings.to_string_lossy(), "-G", "example.invalid"])
                .env("PATH", &path)
                .envs(reals.clone())
                .env(super::SSH_CONTROL, control)
                .output()
                .expect("ssh");
            let said = String::from_utf8_lossy(&output.stdout).into_owned();
            let value = |key: &str| said.lines().find_map(|line| line.strip_prefix(&format!("{key} "))).map(str::to_owned);
            (value("controlmaster"), value("controlpath"))
        };
        let control = super::ssh_control(&own).expect("a short folder fits");
        let (master, at) = asked(&control);
        let long = dir.join("a".repeat(80));
        let (none, _) = asked(&super::ssh_control(&long).unwrap_or_default());
        std::fs::remove_dir_all(&dir).expect("clean");

        assert_eq!(master.as_deref(), Some("auto"), "its own ssh still shares connections");
        assert!(at.as_deref().is_some_and(|at| at.starts_with(&format!("{}/ssh-", own.display()))), "{at:?}");
        assert_eq!(none.as_deref(), Some("false"), "a socket's path too long to share connections in");
    }

    #[cfg(unix)]
    #[test]
    fn gpgs_settings_are_files_of_their_own_made_where_missing() {
        use std::os::unix::fs::MetadataExt;
        let dir = std::fs::canonicalize(std::env::temp_dir()).expect("temp").join(format!("claktory-gpg-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let gnupg = dir.join(".gnupg");
        std::fs::create_dir_all(&gnupg).expect("folders");
        std::fs::write(gnupg.join("gpg.conf"), "keyserver x\n").expect("gpg.conf");
        std::fs::hard_link(gnupg.join("gpg.conf"), dir.join("elsewhere")).expect("another name");
        let homes = [gnupg.clone(), dir.join("no-such-home")];
        let names = |found: Vec<(PathBuf, std::os::fd::OwnedFd)>| -> Vec<String> {
            found.into_iter().map(|(path, _)| path.file_name().expect("a name").to_string_lossy().into_owned()).collect()
        };
        assert!(super::gpg_settings_in(&homes, true).is_err(), "a setting with another name");
        assert_eq!(std::fs::metadata(gnupg.join("gpg.conf")).expect("gpg.conf").nlink(), 2, "the person's files changed");
        assert!(!gnupg.join("gpg-agent.conf").exists(), "made before refusing");
        std::fs::remove_file(dir.join("elsewhere")).expect("the other name gone");
        assert_eq!(names(super::gpg_settings_in(&homes, false).expect("found")), ["gpg.conf"], "only what's there");
        assert_eq!(
            names(super::gpg_settings_in(&homes, true).expect("made")),
            ["gpg-agent.conf", "scdaemon.conf", "gpg.conf", "common.conf", "dirmngr.conf", "scd-event"],
            "the missing made"
        );
        assert_eq!(std::fs::read(gnupg.join("gpg-agent.conf")).expect("made empty"), b"");
        std::fs::remove_file(gnupg.join("scdaemon.conf")).expect("removed");
        std::os::unix::fs::symlink(dir.join("dotfile"), gnupg.join("scdaemon.conf")).expect("a link, to nothing yet");
        assert!(super::gpg_settings_in(&homes, false).is_err(), "a link where a setting goes");
        assert!(!dir.join("dotfile").exists(), "made through a link");
        std::fs::remove_file(gnupg.join("scdaemon.conf")).expect("removed");
        std::fs::remove_file(gnupg.join("dirmngr.conf")).expect("removed");
        std::fs::create_dir(gnupg.join("dirmngr.conf")).expect("a folder there");
        assert!(super::gpg_settings_in(&homes, false).is_err(), "a folder where a setting goes");
        std::fs::remove_dir_all(&dir).expect("clean");
    }

    #[cfg(unix)]
    #[test]
    fn a_gpg_folder_linked_through_another_link_refuses() {
        let dir = std::fs::canonicalize(std::env::temp_dir()).expect("temp").join(format!("claktory-gpg-hops-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let user = dir.join("u");
        std::fs::create_dir_all(user.join("store/dotfiles/gnupg")).expect("folders");
        std::os::unix::fs::symlink(user.join("store/dotfiles"), user.join("dotfiles")).expect("the first hop");
        std::os::unix::fs::symlink(user.join("dotfiles/gnupg"), user.join(".gnupg")).expect("the second");
        assert!(super::gpg_settings(&user, false).is_err(), "led through another link");
        std::fs::remove_file(user.join(".gnupg")).expect("removed");
        std::os::unix::fs::symlink("store/dotfiles/gnupg", user.join(".gnupg")).expect("straight there");
        assert!(super::gpg_settings(&user, false).is_ok(), "a link straight to the folder");
        std::fs::remove_file(user.join(".gnupg")).expect("removed");
        std::os::unix::fs::symlink(user.join("store/dotfiles/gnupg"), user.join(".gnupg")).expect("straight there");
        assert!(super::gpg_settings(&user, false).is_ok(), "a link straight to the folder, named in full");
        std::fs::remove_dir_all(&dir).expect("clean");
    }

    #[cfg(unix)]
    #[test]
    fn every_path_a_linked_gpg_setting_is_reached_through_is_named() {
        let dir = std::fs::canonicalize(std::env::temp_dir()).expect("temp").join(format!("claktory-gpg-reached-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let user = dir.join("u");
        std::fs::create_dir_all(user.join(".gnupg")).expect("folders");
        std::fs::create_dir_all(user.join("store/dotfiles/gnupg")).expect("folders");
        std::fs::write(user.join("store/dotfiles/gnupg/gpg-agent.conf"), "").expect("the setting");
        std::os::unix::fs::symlink(user.join("store/dotfiles"), user.join("dotfiles")).expect("a link to a folder");
        std::os::unix::fs::symlink("../dotfiles/gnupg/gpg-agent.conf", user.join(".gnupg/gpg-agent.conf")).expect("a relative link");
        assert_eq!(
            super::hops_to(&user.join(".gnupg/gpg-agent.conf")),
            [user.join(".gnupg/gpg-agent.conf"), user.join("dotfiles"), user.join("store/dotfiles/gnupg/gpg-agent.conf")],
            "each link, then where it leads"
        );
        assert_eq!(super::hops_to(&user.join(".gnupg/gpg.conf")), [user.join(".gnupg/gpg.conf")], "not there yet: itself");
        let hops = super::gpg_hops(&user);
        assert!(hops.contains(&user.join("dotfiles")) && hops.contains(&user.join("store/dotfiles/gnupg/gpg-agent.conf")), "{hops:?}");
        let problem = super::gpg_settings(&user, false).expect_err("a linked setting");
        assert!(!problem.shared, "a link is kept by its paths, not refused");
        std::fs::write(user.join("store/dotfiles/gnupg/gpg.conf"), "").expect("a setting");
        std::fs::hard_link(user.join("store/dotfiles/gnupg/gpg.conf"), user.join(".gnupg/gpg.conf")).expect("another name");
        let both = super::gpg_settings(&user, false).expect_err("a link and a shared setting");
        assert!(both.shared && both.why.contains("gpg.conf"), "another name refuses, whatever comes before it: {both:?}");
        std::fs::remove_file(user.join(".gnupg/gpg.conf")).expect("that name gone");
        std::fs::hard_link(user.join("store/dotfiles/gnupg/gpg-agent.conf"), user.join("store/elsewhere.conf")).expect("another name");
        assert!(super::gpg_settings(&user, false).expect_err("a link to a shared file").shared, "where a link leads has another name");
        std::fs::remove_file(user.join("store/elsewhere.conf")).expect("that name gone");
        std::fs::remove_file(user.join(".gnupg/gpg-agent.conf")).expect("the link gone");
        std::fs::hard_link(user.join("store/dotfiles/gnupg/gpg-agent.conf"), user.join(".gnupg/gpg-agent.conf")).expect("another name");
        assert!(super::gpg_settings(&user, false).expect_err("a shared setting").shared, "no rule on a path keeps its other name");
        std::fs::remove_dir_all(&dir).expect("clean");
    }

    /// Files linked one by one into a folder where what's written runs
    /// later (as Stow links them when the folder is there already) are kept
    /// where they lead, as is a folder linked in, and one with another name
    /// keeps commands from being contained.
    #[cfg(unix)]
    #[test]
    fn links_and_other_names_in_the_persons_startup_folders_are_found() {
        let dir = std::fs::canonicalize(std::env::temp_dir()).expect("temp").join(format!("claktory-startup-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let user = dir.join("u");
        let dotfiles = user.join("dotfiles");
        for folder in [user.join(".config/fish"), user.join(".config/systemd"), dotfiles.join("fish"), dotfiles.join("units/user")] {
            std::fs::create_dir_all(folder).expect("folders");
        }
        std::fs::write(dotfiles.join("fish/config.fish"), "").expect("config.fish");
        std::os::unix::fs::symlink(dotfiles.join("fish/config.fish"), user.join(".config/fish/config.fish")).expect("a file linked in");
        std::os::unix::fs::symlink(dotfiles.join("units/user"), user.join(".config/systemd/user")).expect("a folder linked in");
        std::os::unix::fs::symlink(dotfiles.join("units/user/x.service"), user.join(".config/fish/later.fish")).expect("a dangling one");

        let paths = super::person_paths(&user);
        let kept = |path: &Path, whole: bool| paths.contains(&(path.to_path_buf(), whole));
        assert!(kept(&user.join(".config/fish/config.fish"), false) && kept(&dotfiles.join("fish/config.fish"), false), "{paths:?}");
        assert!(kept(&dotfiles.join("units/user"), true), "the folder a link leads to, all of it: {paths:?}");
        assert!(kept(&dotfiles.join("units/user/x.service"), false), "where a dangling link leads: {paths:?}");
        assert_eq!(super::shared_name(&user), None);

        std::fs::write(dotfiles.join("units/user/y.service"), "").expect("a unit");
        std::fs::hard_link(dotfiles.join("units/user/y.service"), dotfiles.join("y.service")).expect("another name");
        let shared = super::shared_name(&user);
        std::fs::remove_file(dotfiles.join("y.service")).expect("that name gone");

        use std::os::unix::fs::PermissionsExt;
        let locked = dotfiles.join("units/user/locked");
        std::fs::create_dir_all(&locked).expect("a folder");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("unreadable");
        let unread = super::shared_name(&user);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).expect("readable again");
        for at in 0..5000 {
            std::fs::write(dotfiles.join(format!("units/user/{at}")), "").expect("a file");
        }
        let too_much = super::shared_name(&user);
        std::fs::remove_dir_all(&dir).expect("clean");

        assert!(shared.as_deref().is_some_and(|why| why.contains("y.service") && why.contains("file of its own")), "{shared:?}");
        assert!(unread.as_deref().is_some_and(|why| why.contains("couldn't check everything in")), "a folder it can't read: {unread:?}");
        assert!(too_much.as_deref().is_some_and(|why| why.contains("couldn't check everything in")), "past what it looks through: {too_much:?}");
    }

    #[cfg(unix)]
    #[test]
    fn folders_are_made_only_through_folders_of_the_persons_never_a_link() {
        let dir = std::fs::canonicalize(std::env::temp_dir()).expect("temp").join(format!("claktory-folders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("elsewhere")).expect("folders");
        super::folders_made(&dir, Path::new("a/b"), 0o700).expect("made");
        assert!(dir.join("a/b").is_dir());
        super::folders_made(&dir, Path::new("a/b"), 0o700).expect("made again");
        std::os::unix::fs::symlink(dir.join("elsewhere"), dir.join("link")).expect("link");
        assert!(super::folders_made(&dir, Path::new("link/c"), 0o700).is_err());
        assert!(!dir.join("elsewhere/c").exists(), "made through a link");
        assert!(super::folders_made(&dir.join("link"), Path::new("c"), 0o700).is_err(), "a link as the base");
        assert!(super::folders_made(&dir, Path::new("../c"), 0o700).is_err());
        std::fs::remove_dir_all(&dir).expect("clean");
    }

    #[cfg(unix)]
    fn made(dir: &Path, name: &str, age: Duration) {
        let file = std::fs::File::create(dir.join(name)).expect("file");
        file.set_modified(SystemTime::now() - age).expect("age");
    }

    #[test]
    fn a_file_tool_keeps_from_the_persons_own_claktory_as_from_its_own_keys() {
        let theirs = PathBuf::from("/Users/ana/.factory");
        let dev = Profile {
            home: PathBuf::from("/Users/ana/.factory-dev"),
            user: PathBuf::from("/Users/ana"),
            app_socket: PathBuf::from("/Users/ana/.factory-dev/app.sock"),
            write_config: true,
            folders: vec![PathBuf::from("/Users/ana/site")],
            browser: None,
            others: vec![Other { home: theirs.clone(), app_socket: theirs.join("app.sock") }],
            temp: None,
            held: None,
            own_temp: None,
            movable: false,
            agent_folder: Some(PathBuf::from("/Users/ana/.factory-dev/agents/ana")),
            own_trees: Some(PathBuf::from("/Users/ana/.factory-dev/trees/ana")),
            workspace: Some(PathBuf::from("/Users/ana/.factory-dev/workspace")),
            docker: None,
            worker: false,
            workers: Vec::new(),
        };
        let check = |path: &str, writes: bool| checked(&dev, Path::new(path), Path::new(path), writes);
        assert!(check("/Users/ana/.factory/remote/iroh.key", false).is_err(), "read their key");
        assert!(check("/Users/ana/.factory/auth.json", false).is_err(), "read their sign-ins");
        assert!(check("/Users/ana/.factory/app.sock", false).is_err(), "their app's socket");
        assert!(check("/Users/ana/.factory/config.json", false).is_ok(), "reading their settings is as before");
        assert!(check("/Users/ana/.factory/config.json", true).is_err(), "wrote their settings, as an admin here");
        assert!(check("/Users/ana/.factory/agents/rivet/x", true).is_err(), "wrote in their Claktory");
        assert!(check("/Users/ana/.factory-dev/config.json", true).is_ok(), "an admin writes its own");
        assert!(check("/Users/ana/.factory-dev/agents/bo/tasks/task-1.log", true).is_err(), "wrote another agent's record");
        assert!(check("/Users/ana/.factory-dev/chats/1/segment-0001.jsonl", true).is_err(), "wrote a chat");
        assert!(check("/Users/ana/.factory-dev/agents/bo/notes.md", false).is_ok(), "reading another agent's folder is as before");
        assert!(check("/Users/ana/.factory-dev/agents/ana/reports/today.md", true).is_ok(), "wrote in its own");
        assert!(check("/Users/ana/site/x", true).is_ok());
    }

    /// A placed agent's file tools on a worker keep from its keys (its own
    /// key, where its home is, the repositories but its own checkouts') and
    /// from the person's own Claktory there, and write in the worker's folder
    /// only the agent's own places.
    #[test]
    fn a_placed_agents_file_tools_never_reach_a_workers_keys_or_its_other_files() {
        let worker = PathBuf::from("/home/ana/.claktory-worker");
        let theirs = PathBuf::from("/home/ana/.factory");
        let mei = Profile {
            home: worker.clone(),
            user: PathBuf::from("/home/ana"),
            app_socket: worker.join("app.sock"),
            folders: vec![worker.join("projects/site"), worker.join("repos/factory-1a2b.git")],
            others: vec![Other { home: theirs.clone(), app_socket: theirs.join("app.sock") }],
            agent_folder: Some(worker.join("agents/mei")),
            own_trees: Some(worker.join("trees/mei")),
            workspace: Some(worker.join("workspace")),
            worker: true,
            ..Profile::default()
        };
        let check = |path: &str, writes: bool| checked(&mei, Path::new(path), Path::new(path), writes);
        for key in ["key", "home.json", "repos/site-3c4d.git/config", "repos/site-3c4d.git"] {
            assert!(check(&format!("/home/ana/.claktory-worker/{key}"), false).is_err(), "read {key}");
        }
        assert!(check("/home/ana/.factory/remote/iroh.key", false).is_err(), "read the person's Claktory's key");
        assert!(check("/home/ana/.claktory-worker/repos/factory-1a2b.git/config", true).is_ok(), "its own checkout's repository");
        assert!(check("/home/ana/.claktory-worker/projects/site/notes.md", true).is_ok());
        assert!(check("/home/ana/.claktory-worker/trees/mei/factory/x", true).is_ok());
        assert!(check("/home/ana/.claktory-worker/agents/mei/reports/x", true).is_ok());
        assert!(check("/home/ana/.claktory-worker/workspace/x", true).is_ok());
        for kept in ["tasks/mei/task-1.task", "watches/mei/m1.json", "checkouts/mei/site", "bin/factoryd", "releases/0.1.31/factoryd", "agents/bo/x", "trees/bo/x", "projects/other/x", "worker.log"] {
            assert!(check(&format!("/home/ana/.claktory-worker/{kept}"), true).is_err(), "wrote {kept}");
        }
        assert!(check("/home/ana/.claktory-worker/projects/other/x", false).is_ok(), "reading another project there is as at home");
    }

    /// The commands of an agent of the Claktory on a computer that's also a
    /// worker's never read the worker's keys, nor write in its folder.
    #[test]
    fn a_contained_agent_keeps_from_a_worker_on_its_computer() {
        let worker = PathBuf::from("/home/ana/.claktory-worker");
        let ana = Profile {
            home: PathBuf::from("/home/ana/.factory"),
            user: PathBuf::from("/home/ana"),
            app_socket: PathBuf::from("/home/ana/.factory/app.sock"),
            folders: vec![PathBuf::from("/home/ana/site")],
            agent_folder: Some(PathBuf::from("/home/ana/.factory/agents/ana")),
            workers: vec![worker.clone()],
            ..Profile::default()
        };
        let check = |path: &str, writes: bool| checked(&ana, Path::new(path), Path::new(path), writes);
        assert!(check("/home/ana/.claktory-worker/key", false).is_err(), "read the worker's key");
        assert!(check("/home/ana/.claktory-worker/home.json", false).is_err());
        assert!(check("/home/ana/.claktory-worker/repos/site-3c4d.git/HEAD", false).is_err());
        assert!(check("/home/ana/.claktory-worker/agents/mei/x", true).is_err(), "wrote in the worker's folder");
        assert!(check("/home/ana/.claktory-worker/agents/mei/x", false).is_ok());
        assert!(check("/home/ana/site/x", true).is_ok());
    }

    /// Of a call's folders on a worker, a placed agent's commands write only
    /// its own places there, each as it really is: never one reached
    /// through a link, another agent's, or the worker's own.
    #[cfg(unix)]
    #[test]
    fn a_placed_agent_writes_only_its_own_places_on_a_worker() {
        let root = std::env::temp_dir().join(format!("claktory-worker-folders-{}-{}", std::process::id(), crate::transcript::now_ms()));
        let dir = {
            std::fs::create_dir_all(&root).expect("a folder");
            super::real(&root)
        };
        for folder in ["workspace/x", "projects/site", "folders/site/app", "agents/mei", "agents/bo", "trees/mei/factory", "trees/bo/x", "repos/factory-1a2b.git"] {
            std::fs::create_dir_all(dir.join(folder)).expect("a folder");
        }
        std::os::unix::fs::symlink(&dir, dir.join("projects/linked")).expect("a link");
        let given: Vec<PathBuf> = [
            "workspace", "workspace/x", "projects", "projects/site", "projects/linked", "folders/site/app", "agents/mei", "agents/bo",
            "trees/mei/factory", "trees/bo/x", "repos", "repos/factory-1a2b.git", "tasks", "bin", "releases", "releases/v0.1.31", "tmp", "",
        ]
        .iter()
        .map(|folder| if folder.is_empty() { dir.clone() } else { dir.join(folder) })
        .chain([PathBuf::from("/tmp")])
        .collect();

        let kept = super::worker_folders(&dir, "mei", &given);

        let mut wanted: Vec<PathBuf> = ["agents/mei", "folders/site/app", "projects/site", "repos/factory-1a2b.git", "trees/mei/factory", "workspace/x"]
            .iter()
            .map(|folder| dir.join(folder))
            .collect();
        wanted.sort();
        assert_eq!(kept, wanted);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// At start, only what a write through a random temp name left, an hour
    /// old or more, goes.
    #[cfg(unix)]
    #[test]
    fn only_old_leftovers_of_writes_are_swept() {
        let dir = std::env::temp_dir().join(format!("claktory-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let hour = Duration::from_secs(3600);
        made(&dir, "config.json.0123456789abcdef.tmp", hour * 2);
        made(&dir, "config.json.fedcba9876543210.tmp", Duration::from_secs(60));
        made(&dir, "other.json.0123456789ABCDEF.tmp", hour * 2);
        made(&dir, "notes.0123.tmp", hour * 2);
        made(&dir, "config.json", hour * 2);
        std::os::unix::fs::symlink("/nowhere", dir.join("x.aaaaaaaaaaaaaaaa.tmp")).expect("link");
        crate::factory::sweep_partials(&dir);
        let mut left: Vec<String> = std::fs::read_dir(&dir).expect("read").flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["config.json", "config.json.fedcba9876543210.tmp", "notes.0123.tmp", "other.json.0123456789ABCDEF.tmp", "x.aaaaaaaaaaaaaaaa.tmp"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
