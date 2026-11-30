//! Homebrew for an agent, run by Claktory outside its containment: a
//! contained command can't install with brew (Homebrew's folders are kept
//! from it, and its own sandbox can't start inside another). Once the person
//! lets the agent (`super::granted`), its `brew install` goes, through its
//! stand-in, to `factoryd brew` (`client_main`), which asks factoryd
//! (BrokerRun, with the agent's key) to run it (`run`): only what
//! `validate` allows, with this computer's own Homebrew (`resolve`), only
//! while its folders are kept from agents' commands (`protected`), in an
//! environment of Claktory's (`environment`), one run at a time. What it
//! installs that wasn't there is recorded (`homebrew_installs`): all the
//! agent may upgrade or uninstall later.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use factory_protocol::v1;

use crate::factory::Factory;

/// The capability's id (`super::granted`).
pub const CAPABILITY: &str = "homebrew";

/// The program BrokerRun runs.
pub const PROGRAM: &str = "brew";

/// What a run may take before it's stopped.
const MOST_TIME: Duration = Duration::from_secs(30 * 60);
/// Between asking a run to stop and making it.
#[cfg(unix)]
const GRACE: Duration = Duration::from_secs(5);
/// What's kept of a run's output: its start and its end, half each.
#[cfg(unix)]
const MOST_OUTPUT: usize = 1024 * 1024;
/// The longest name brew is given.
const MOST_NAME: usize = 255;

/// The variables `factoryd brew` finds its Claktory by, in an agent's
/// commands: its home, and the port it listens on.
pub const HOME_VARIABLE: &str = "CLAKTORY_BROKER_HOME";
pub const PORT_VARIABLE: &str = "CLAKTORY_BROKER_PORT";
/// The variable that names the factoryd that asks (`factoryd brew`).
#[cfg(unix)]
pub(crate) const BROKER_VARIABLE: &str = "CLAKTORY_BROKER";

pub const NOT_ON: &str = "Homebrew isn't on for you: ask the person with ask_for_homebrew to let Claktory run it for you.";
pub const UNKNOWN_KEY: &str =
    "Claktory doesn't know whose command this is: it may have restarted since the command started. Run it again.";
pub const NOT_BREW: &str = "Claktory runs only brew for agents.";
pub const NOT_CONTAINED: &str = "Claktory runs Homebrew for agents only while it contains their commands.";
pub const UNPROTECTED: &str = "Homebrew's folders aren't protected on this computer, so Claktory doesn't run it for agents.";
pub const NO_HOMEBREW: &str = "This computer has no Homebrew of its own that Claktory runs: it looks in /opt/homebrew, /usr/local and /home/linuxbrew.";
/// What a contained `brew install` says when the agent isn't let have
/// Homebrew run for it.
pub const ASK: &str = "Homebrew can't install while Claktory contains agents' commands. Ask the person to let Claktory run Homebrew for you with ask_for_homebrew, or to run this brew command with an Execute request (ask_person with command).";

/// What brew is asked to do, as `validate` allows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verb {
    Install,
    Upgrade,
    Uninstall,
    Info,
    Search,
    List,
    Outdated,
}

impl Verb {
    fn parse(word: &str) -> Option<Verb> {
        Some(match word {
            "install" => Verb::Install,
            "upgrade" => Verb::Upgrade,
            "uninstall" | "remove" | "rm" => Verb::Uninstall,
            "info" => Verb::Info,
            "search" => Verb::Search,
            "list" | "ls" => Verb::List,
            "outdated" => Verb::Outdated,
            _ => return None,
        })
    }

    fn word(self) -> &'static str {
        match self {
            Verb::Install => "install",
            Verb::Upgrade => "upgrade",
            Verb::Uninstall => "uninstall",
            Verb::Info => "info",
            Verb::Search => "search",
            Verb::List => "list",
            Verb::Outdated => "outdated",
        }
    }

    /// Whether it needs names.
    fn names_needed(self) -> bool {
        matches!(self, Verb::Install | Verb::Upgrade | Verb::Uninstall | Verb::Search)
    }
}

/// A brew command `validate` allows: what brew is given, as it was asked.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Asked {
    pub verb: Verb,
    /// Apps (`--cask`) rather than formulae.
    pub cask: bool,
    pub flags: Vec<String>,
    /// The formulae or apps named, or search's terms.
    pub names: Vec<String>,
}

impl Asked {
    /// brew's arguments.
    fn args(&self) -> Vec<String> {
        let mut args = vec![self.verb.word().to_owned()];
        args.extend(self.flags.iter().cloned());
        args.extend(self.names.iter().cloned());
        args
    }
}

/// Whether `name` is one brew takes for a formula or an app: lowercase
/// letters, digits and `@ + . _ -`, starting with a letter or a digit. No
/// path (`/`), tap, URL, `~`, space or quote.
fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= MOST_NAME
        && chars.next().is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "@+._-".contains(c))
        && !is_package_file(name)
}

/// A formula's or cask's file, or a bottle, which older brews load from
/// the folder they run in rather than looking the name up.
fn is_package_file(name: &str) -> bool {
    [".rb", ".json", ".tar.gz"].iter().any(|ending| name.ends_with(ending)) || name.contains(".bottle.")
}

/// Checks a brew command's arguments, before anything runs: its verb
/// first, then only the flags allowed with it (`--cask` only when `casks`
/// are on), and plain names. Why not, when it isn't allowed.
pub(crate) fn validate(args: &[String], casks: bool) -> Result<Asked, String> {
    let Some((first, rest)) = args.split_first() else {
        return Err("Say what brew should do: install, upgrade, uninstall, info, search, list or outdated.".to_owned());
    };
    let Some(verb) = Verb::parse(first) else {
        return Err(format!(
            "Claktory runs brew install, upgrade, uninstall, info, search, list and outdated for agents, not {}.",
            if first.starts_with('-') { format!("{first} first") } else { format!("brew {first}") }
        ));
    };
    let (mut cask, mut formula) = (false, false);
    let mut flags = Vec::new();
    let mut names = Vec::new();
    for arg in rest {
        match arg.as_str() {
            "-q" | "--quiet" => flags.push(arg.clone()),
            "--formula" | "--formulae" => {
                formula = true;
                flags.push("--formula".to_owned());
            }
            "--cask" | "--casks" if casks => {
                cask = true;
                flags.push("--cask".to_owned());
            }
            "--cask" | "--casks" => return Err("Apps (--cask) aren't on for you: ask the person with ask_for_homebrew to let you install apps too.".to_owned()),
            "--json=v2" | "--installed" | "--versions" | "-1" if matches!(verb, Verb::Info | Verb::List) => flags.push(arg.clone()),
            flag if flag.starts_with('-') => return Err(format!("brew {} {flag} isn't allowed: Claktory runs it with -q, --formula and --cask only.", verb.word())),
            name if is_name(name) => names.push(name.to_owned()),
            name => {
                return Err(format!(
                    "{name:?} isn't a name Claktory gives brew: only a formula's or an app's own name (lowercase letters, digits and @ + . _ -), with no tap, path or URL."
                ));
            }
        }
    }
    if cask && formula {
        return Err("Ask for formulae or apps (--cask), not both.".to_owned());
    }
    if verb.names_needed() && names.is_empty() {
        return Err(format!("Name what brew {} should take.", verb.word()));
    }
    // brew takes a name only an app has as the app's: what changes this
    // computer always says which, so Apps too holds without --cask.
    if matches!(verb, Verb::Install | Verb::Upgrade | Verb::Uninstall) && !cask && !formula {
        flags.push("--formula".to_owned());
    }
    Ok(Asked { verb, cask, flags, names })
}

/// Homebrew as this computer has it: `brew` where it's installed, and its
/// prefix and repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Brew {
    pub program: PathBuf,
    pub prefix: PathBuf,
    pub repository: PathBuf,
}

/// Tests: the brew run instead of this computer's (`set_brew_for_test`).
#[derive(Default)]
pub(crate) struct ForTest(std::sync::Mutex<Option<PathBuf>>);

/// Tests: `brew` is run instead of this computer's Homebrew, in the same
/// environment; None goes back to finding it.
#[cfg(feature = "test-hooks")]
pub fn set_brew_for_test(factory: &Factory, brew: Option<PathBuf>) {
    *crate::locking::lock(&factory.brew_for_test.0) = brew;
}

/// This computer's own Homebrew: the first of its usual places with a
/// `brew` that's really `<repository>/bin/brew`, the repository holding
/// Homebrew's library and owned by root or this user. Never the agent's
/// PATH, or a brew it names.
#[cfg(unix)]
pub(crate) fn resolve() -> Option<Brew> {
    use std::os::unix::fs::MetadataExt;
    let me = nix_uid();
    ["/opt/homebrew", "/usr/local", "/home/linuxbrew/.linuxbrew"].iter().map(PathBuf::from).find_map(|prefix| {
        let program = prefix.join("bin/brew");
        let real = std::fs::canonicalize(&program).ok()?;
        let repository = real.parent().filter(|bin| bin.ends_with("bin"))?.parent()?.to_path_buf();
        let owner = std::fs::metadata(&repository).ok()?.uid();
        (repository.join("Library/Homebrew").is_dir() && (owner == 0 || owner == me)).then_some(Brew { program: real, prefix, repository })
    })
}

#[cfg(not(unix))]
pub(crate) fn resolve() -> Option<Brew> {
    None
}

#[cfg(unix)]
fn nix_uid() -> u32 {
    // SAFETY: getuid can't fail.
    unsafe { libc::getuid() }
}

/// The places a run of `brew` reads what it runs from, in the person's
/// `user` home: its prefix and repository, Homebrew's settings, cache,
/// logs and `.netrc`, and where it unpacks, builds and stages in
/// Claktory's `home`.
fn places(brew: Option<&Brew>, user: &Path, home: &Path) -> Vec<PathBuf> {
    let mut places: Vec<PathBuf> = brew.map(|brew| vec![brew.prefix.clone(), brew.repository.clone()]).unwrap_or_default();
    places.push(temporary(home));
    #[cfg(unix)]
    {
        places.extend(crate::sandbox::HOMEBREW_FOLDERS.iter().map(|folder| user.join(folder)));
        places.extend(crate::sandbox::HOMEBREW_FILES.iter().map(|file| user.join(file)));
    }
    #[cfg(not(unix))]
    let _ = user;
    places
}

/// Why not, when what a run of brew reads isn't all kept from `agent`'s
/// commands, which could have changed what it runs.
fn protected(factory: &Factory, agent: &str, brew: Option<&Brew>, user: &Path) -> Result<(), &'static str> {
    if !crate::sandbox::on(factory) {
        return Err(NOT_CONTAINED);
    }
    match places(brew, user, factory.home.root()).iter().all(|place| crate::sandbox::writes_denied(factory, Some(agent), place)) {
        true => Ok(()),
        false => Err(UNPROTECTED),
    }
}

/// What a run of brew gets: nothing of the agent's or of factoryd's own,
/// and Homebrew told not to update itself, clean up or check dependents.
fn environment(prefix: Option<&Path>, user: &Path, temporary: &Path) -> Vec<(String, String)> {
    let mut path = prefix.map(|prefix| format!("{}:{}:", prefix.join("bin").display(), prefix.join("sbin").display())).unwrap_or_default();
    path.push_str("/usr/bin:/bin:/usr/sbin:/sbin");
    let (cache, logs) = if cfg!(target_os = "macos") {
        (user.join("Library/Caches/Homebrew"), user.join("Library/Logs/Homebrew"))
    } else {
        (user.join(".cache/Homebrew"), user.join(".cache/Homebrew/Logs"))
    };
    let lang = std::env::var("LANG").ok().filter(|lang| !lang.is_empty()).unwrap_or_else(|| "en_US.UTF-8".to_owned());
    let mut environment = vec![
        ("HOME".to_owned(), user.display().to_string()),
        ("LANG".to_owned(), lang),
        ("PATH".to_owned(), path),
        ("HOMEBREW_CACHE".to_owned(), cache.display().to_string()),
        ("HOMEBREW_LOGS".to_owned(), logs.display().to_string()),
        ("HOMEBREW_TEMP".to_owned(), temporary.display().to_string()),
        ("TMPDIR".to_owned(), temporary.display().to_string()),
    ];
    for quiet in [
        "HOMEBREW_NO_AUTO_UPDATE",
        "HOMEBREW_NO_ENV_HINTS",
        "HOMEBREW_NO_INSTALL_CLEANUP",
        "HOMEBREW_NO_INSTALL_UPGRADE",
        "HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK",
        "HOMEBREW_FORBID_PACKAGES_FROM_PATHS",
    ] {
        environment.push((quiet.to_owned(), "1".to_owned()));
    }
    environment
}

/// A refusal: nothing ran.
fn refused(why: impl Into<String>) -> v1::BrokerResult {
    v1::BrokerResult { refused: why.into(), ..Default::default() }
}

/// One run of brew at a time, for the whole Claktory.
static RUNNING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// BrokerRun: runs brew for the agent whose key `request` has, when the
/// person let it, as `validate` allows. Waits for a run going on.
pub(crate) async fn run(factory: &std::sync::Arc<Factory>, request: v1::BrokerRun) -> v1::BrokerResult {
    let Some(agent) = super::agent_of(factory, &request.key) else { return refused(UNKNOWN_KEY) };
    if request.program != PROGRAM {
        return refused(NOT_BREW);
    }
    let Some(options) = super::granted(factory, &agent, CAPABILITY) else {
        return v1::BrokerResult { run_here: true, refused: NOT_ON.to_owned(), ..Default::default() };
    };
    let asked = match validate(&request.args, options.casks) {
        Ok(asked) => asked,
        Err(why) => return said_refused(factory, &agent, why),
    };
    let Some(user) = crate::sandbox::user_home(&factory.home) else { return said_refused(factory, &agent, "Claktory can't tell whose home folder this is.") };
    let for_test = crate::locking::lock(&factory.brew_for_test.0).clone();
    let brew = match &for_test {
        Some(_) => None,
        None => match resolve() {
            Some(brew) => Some(brew),
            None => return said_refused(factory, &agent, NO_HOMEBREW),
        },
    };
    if let Err(why) = protected(factory, &agent, brew.as_ref(), &user) {
        return said_refused(factory, &agent, why);
    }
    if matches!(asked.verb, Verb::Upgrade | Verb::Uninstall)
        && let Some(name) = asked.names.iter().find(|name| !installed_for(factory, &agent, name, asked.cask))
    {
        return said_refused(
            factory,
            &agent,
            format!("brew {} {name}: Claktory didn't install {name} for you, so it doesn't {} it.", asked.verb.word(), asked.verb.word()),
        );
    }
    let program = for_test.or_else(|| brew.as_ref().map(|brew| brew.program.clone())).unwrap_or_default();
    let home = factory.home.root().to_path_buf();
    let environment = environment(brew.as_ref().map(|brew| brew.prefix.as_path()), &user, &temporary(&home));
    let _running = RUNNING.lock().await;
    let ran = {
        let (program, environment, home) = (program.clone(), environment.clone(), home.clone());
        let before = if asked.verb == Verb::Install { Some(asked.names.clone()) } else { None };
        let cask = asked.cask;
        let args = asked.args();
        tokio::task::spawn_blocking(move || {
            fresh_temporary(&home).map_err(|error| format!("Claktory couldn't make brew's temporary folder: {error}"))?;
            let had: Vec<bool> = before.iter().flatten().map(|name| is_installed(&program, &environment, name, cask)).collect();
            let ran = run_brew(&program, &args, &environment);
            Ok::<_, String>((had, ran))
        })
        .await
        .unwrap_or_else(|error| Err(format!("Claktory couldn't run brew: {error}")))
    };
    let after = {
        let (names, cask, home) = (asked.names.clone(), asked.cask, home.clone());
        tokio::task::spawn_blocking(move || {
            let after = names.iter().map(|name| is_installed(&program, &environment, name, cask)).collect::<Vec<bool>>();
            empty_temporary(&home);
            after
        })
        .await
        .unwrap_or_default()
    };
    let (had, (exit_code, output, took)) = match ran {
        Ok(ran) => ran,
        Err(why) => return said_refused(factory, &agent, why),
    };
    record(factory, &agent, &asked, &had, &after);
    told(factory, &agent, &asked, exit_code, took);
    v1::BrokerResult { exit_code, output, ..Default::default() }
}

/// A refusal, said in the agent's conversation too.
fn said_refused(factory: &Factory, agent: &str, why: impl Into<String>) -> v1::BrokerResult {
    let why = why.into();
    note(factory, agent, format!("Homebrew refused: {why}"), v1::NoticeLevel::Error);
    refused(why)
}

/// A run, said in the agent's conversation: it has the output already.
fn told(factory: &Factory, agent: &str, asked: &Asked, exit_code: i32, took: Duration) {
    let what = match asked.verb {
        Verb::Install => "installed",
        Verb::Upgrade => "upgraded",
        Verb::Uninstall => "uninstalled",
        Verb::Info => "looked up",
        Verb::Search => "searched for",
        Verb::List => "listed",
        Verb::Outdated => "listed what's outdated",
    };
    let named = if asked.names.is_empty() { String::new() } else { format!(" {}", asked.names.join(", ")) };
    note(factory, agent, format!("Homebrew: {what}{named} (exit {exit_code}, {}s)", took.as_secs()), v1::NoticeLevel::Info);
}

/// A note from Claktory in `agent`'s conversation, shown only.
fn note(factory: &Factory, agent: &str, text: String, level: v1::NoticeLevel) {
    let mut inner = factory.lock();
    let Some(transcript) = inner.agents.get_mut(agent).and_then(|runtime| runtime.transcript.as_mut()) else { return };
    let entry = transcript.notice(text, level);
    factory.send_change(&inner, agent, crate::transcript::Change::Entry(entry));
}

/// Whether `agent` installed `name` with Claktory, as a formula or an app.
fn installed_for(factory: &Factory, agent: &str, name: &str, cask: bool) -> bool {
    factory
        .store
        .db()
        .query_row("SELECT 1 FROM homebrew_installs WHERE agent = ?1 AND name = ?2 AND cask = ?3", rusqlite::params![agent, name, cask], |_| Ok(()))
        .is_ok()
}

/// Records what an install added (installed after, not before) and what an
/// uninstall took away.
fn record(factory: &Factory, agent: &str, asked: &Asked, had: &[bool], after: &[bool]) {
    let db = factory.store.db();
    for (at, name) in asked.names.iter().enumerate() {
        let now = after.get(at).copied().unwrap_or(false);
        let changed = match asked.verb {
            Verb::Install if now && !had.get(at).copied().unwrap_or(true) => db.execute(
                "INSERT OR IGNORE INTO homebrew_installs (agent, name, cask, installed) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![agent, name, asked.cask, crate::transcript::now_ms()],
            ),
            Verb::Uninstall if !now => {
                db.execute("DELETE FROM homebrew_installs WHERE agent = ?1 AND name = ?2 AND cask = ?3", rusqlite::params![agent, name, asked.cask])
            }
            _ => Ok(0),
        };
        if let Err(error) = changed {
            tracing::error!(%agent, %name, %error, "could not record what Homebrew installed for an agent");
        }
    }
}

/// Where brew unpacks, builds and stages, in Claktory's `home`: never the
/// computer's shared temporary folder, where agents' commands could change
/// what it builds or moves into its prefix.
fn temporary(home: &Path) -> PathBuf {
    home.join("homebrew").join("tmp")
}

/// `temporary`, made empty for a run, and only the person's (0700) on the
/// way: nothing an earlier run left is there.
#[cfg(unix)]
fn fresh_temporary(home: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let folder = home.join("homebrew");
    match std::fs::DirBuilder::new().mode(0o700).create(&folder) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    only_the_persons(&folder)?;
    empty_temporary(home);
    let own = factory_agent::own_files::OwnFolder::new(&folder);
    own.create_dir_all(&temporary(home))?;
    only_the_persons(&temporary(home))
}

#[cfg(not(unix))]
fn fresh_temporary(_home: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Gives the folder, never what a link there leads to, mode 0700.
#[cfg(unix)]
fn only_the_persons(folder: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let opened = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(folder)?;
    opened.set_permissions(std::fs::Permissions::from_mode(0o700))
}

/// Removes what a run left in `temporary`, and the folder.
fn empty_temporary(home: &Path) {
    let own = factory_agent::own_files::OwnFolder::new(home.join("homebrew"));
    match own.remove_dir_all(&temporary(home)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => tracing::warn!(%error, "couldn't empty brew's temporary folder"),
        _ => {}
    }
}

/// Where brew runs: a folder no agent's command writes, so nothing there
/// can pass for what an agent named.
const WORKING_FOLDER: &str = "/";

/// Whether `name` is installed, as brew lists it.
fn is_installed(program: &Path, environment: &[(String, String)], name: &str, cask: bool) -> bool {
    let mut command = std::process::Command::new(program);
    command.arg("list").arg("--versions").arg(if cask { "--cask" } else { "--formula" });
    command
        .arg(name)
        .env_clear()
        .envs(environment.iter().map(|(name, value)| (name, value)))
        .current_dir(WORKING_FOLDER)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    command.status().is_ok_and(|status| status.success())
}

/// Runs brew with `args`: its exit code, what it printed (its start and end
/// when long) and how long it took. Stopped, with all it started, after
/// `MOST_TIME`.
#[cfg(unix)]
fn run_brew(program: &Path, args: &[String], environment: &[(String, String)]) -> (i32, String, Duration) {
    use std::io::Read;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    let started = std::time::Instant::now();
    let failed = |why: String| (-1, why, started.elapsed());
    let (mut reader, writer) = match std::io::pipe() {
        Ok(pipe) => pipe,
        Err(error) => return failed(format!("Claktory couldn't start brew: {error}")),
    };
    let errors = match writer.try_clone() {
        Ok(errors) => errors,
        Err(error) => return failed(format!("Claktory couldn't start brew: {error}")),
    };
    let mut command = std::process::Command::new(program);
    command
        .args(args)
        .env_clear()
        .envs(environment.iter().map(|(name, value)| (name, value)))
        .current_dir(WORKING_FOLDER)
        .stdin(std::process::Stdio::null())
        .stdout(writer)
        .stderr(errors)
        .process_group(0);
    let spawned = command.spawn();
    drop(command);
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => return failed(format!("brew didn't start: {error}")),
    };
    let group = i32::try_from(child.id()).unwrap_or(0);
    let reading = std::thread::spawn(move || {
        let mut kept = Capped::default();
        let mut buffer = vec![0_u8; 16 * 1024];
        while let Ok(read) = reader.read(&mut buffer) {
            if read == 0 {
                break;
            }
            kept.push(&buffer[..read]);
        }
        kept.text()
    });
    let deadline = started + MOST_TIME;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if std::time::Instant::now() >= deadline => break None,
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => break None,
        }
    };
    let exit_code = match status {
        Some(status) => status.code().or_else(|| status.signal().map(|signal| 128 + signal)).unwrap_or(-1),
        None => {
            // SAFETY: signals to the run's own process group.
            unsafe { libc::kill(-group, libc::SIGTERM) };
            let until = std::time::Instant::now() + GRACE;
            while child.try_wait().ok().flatten().is_none() && std::time::Instant::now() < until {
                std::thread::sleep(Duration::from_millis(100));
            }
            // SAFETY: as above.
            unsafe { libc::kill(-group, libc::SIGKILL) };
            let _ = child.wait();
            124
        }
    };
    // What it left running goes too, so the output ends.
    // SAFETY: as above; a group that's gone says ESRCH.
    unsafe { libc::kill(-group, libc::SIGKILL) };
    let mut output = reading.join().unwrap_or_default();
    if status.is_none() {
        output.push_str("\nClaktory stopped brew: it ran for 30 minutes.\n");
    }
    (exit_code, output, started.elapsed())
}

#[cfg(not(unix))]
fn run_brew(_program: &Path, _args: &[String], _environment: &[(String, String)]) -> (i32, String, Duration) {
    (-1, NO_HOMEBREW.to_owned(), Duration::ZERO)
}

/// Output kept to `MOST_OUTPUT`: its start, and its end as it goes.
#[cfg(unix)]
#[derive(Default)]
struct Capped {
    start: Vec<u8>,
    end: std::collections::VecDeque<u8>,
    left_out: usize,
}

#[cfg(unix)]
impl Capped {
    fn push(&mut self, mut bytes: &[u8]) {
        let half = MOST_OUTPUT / 2;
        if self.start.len() < half {
            let take = (half - self.start.len()).min(bytes.len());
            self.start.extend_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
        }
        self.end.extend(bytes);
        while self.end.len() > half {
            self.end.pop_front();
            self.left_out += 1;
        }
    }

    fn text(self) -> String {
        let mut text = String::from_utf8_lossy(&self.start).into_owned();
        if self.left_out > 0 {
            text.push_str(&format!("\n… {} bytes left out …\n", self.left_out));
        }
        let end: Vec<u8> = self.end.into_iter().collect();
        text.push_str(&String::from_utf8_lossy(&end));
        text
    }
}

/// What `agent`'s own commands get for their `brew` to ask its Claktory
/// (`client_main`): the agent's key, and where factoryd is and listens.
pub(crate) fn broker_environment(factory: &Factory, agent: &str) -> Vec<(String, String)> {
    let key = (super::KEY_VARIABLE.to_owned(), super::key_for(factory, agent).to_string());
    #[cfg(unix)]
    if let (Some(port), Some(factoryd)) = (factory.remote.listener_port(), crate::sandbox::executable(&factory.home)) {
        return vec![
            key,
            (BROKER_VARIABLE.to_owned(), factoryd.display().to_string()),
            (HOME_VARIABLE.to_owned(), factory.home.root().display().to_string()),
            (PORT_VARIABLE.to_owned(), port.to_string()),
        ];
    }
    vec![key]
}

/// The verbs a contained `brew` hands to factoryd, which change what's
/// installed; the rest run contained.
#[cfg(unix)]
pub(crate) const HANDED: [&str; 8] = ["install", "reinstall", "upgrade", "uninstall", "remove", "rm", "postinstall", "bundle"];

/// `factoryd brew -- ARGS`, a contained command's `brew` (its stand-in)
/// for what changes what's installed: asks its Claktory to run it, and
/// prints what it printed with its exit code; where the agent isn't let
/// have it, says how to ask.
pub fn client_main(args: &[String]) -> ExitCode {
    let args: &[String] = match args.split_first() {
        Some((dashes, rest)) if dashes == "--" => rest,
        _ => args,
    };
    let key = std::env::var(super::KEY_VARIABLE).unwrap_or_default();
    let home = std::env::var_os(HOME_VARIABLE).map(PathBuf::from);
    let port = std::env::var(PORT_VARIABLE).ok().and_then(|port| port.parse::<u16>().ok());
    let (Some(home), Some(port)) = (home, port) else {
        eprintln!("{ASK}");
        return ExitCode::FAILURE;
    };
    let request = v1::BrokerRun { key, program: PROGRAM.to_owned(), args: args.to_vec() };
    match crate::cli::broker_run(&crate::home::Home::new(home), port, request, MOST_TIME + Duration::from_secs(5 * 60)) {
        Ok(result) if result.run_here => {
            eprintln!("{ASK}");
            ExitCode::FAILURE
        }
        Ok(result) if !result.refused.is_empty() => {
            eprintln!("brew: {}", result.refused);
            ExitCode::FAILURE
        }
        Ok(result) => {
            use std::io::Write;
            let _ = std::io::stdout().write_all(result.output.as_bytes());
            ExitCode::from(u8::try_from(result.exit_code).unwrap_or(1))
        }
        Err(why) => {
            eprintln!("brew: Claktory couldn't run it: {why}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(line: &str, casks: bool) -> Result<Asked, String> {
        validate(&line.split_whitespace().map(str::to_owned).collect::<Vec<_>>(), casks)
    }

    #[test]
    fn only_the_verbs_flags_and_names_allowed_reach_brew() {
        let install = asked("install -q ripgrep python@3.12", false).expect("allowed");
        assert_eq!(install.args(), ["install", "-q", "--formula", "ripgrep", "python@3.12"]);
        assert_eq!(asked("rm jq", false).expect("allowed").args(), ["uninstall", "--formula", "jq"]);
        assert_eq!(asked("upgrade --cask firefox", true).expect("allowed").args(), ["upgrade", "--cask", "firefox"]);
        assert_eq!(asked("info firefox", false).expect("allowed").args(), ["info", "firefox"]);
        assert_eq!(asked("ls --versions", false).expect("allowed").args(), ["list", "--versions"]);
        assert!(asked("install --cask firefox", true).expect("apps on").cask);
        for refused in [
            "",
            "tap homebrew/cask-versions",
            "--prefix install jq",
            "reinstall jq",
            "bundle",
            "postinstall jq",
            "sh",
            "install",
            "install --cask firefox",
            "install --formula --cask jq",
            "install --HEAD jq",
            "install -s jq",
            "install --formula=jq",
            "install --env=std jq",
            "install --ignore-dependencies jq",
            "install --force jq",
            "install --json=v2 jq",
            "install user/tap/jq",
            "install ./jq.rb",
            "install https://example.com/jq.rb",
            "install ~jq",
            "install Jq",
            "install .hidden",
            "install jq;rm",
            "search /regex/",
            "upgrade",
        ] {
            let casks = refused == "install --formula --cask jq";
            assert!(asked(refused, casks).is_err(), "{refused:?} was allowed");
        }
        assert!(asked(&format!("install {}", "a".repeat(MOST_NAME + 1)), false).is_err());
        assert!(asked(&format!("install {}", "a".repeat(MOST_NAME)), false).is_ok());
    }

    #[test]
    fn a_package_file_is_never_taken_for_a_name() {
        for file in ["jq.rb", "firefox.json", "jq-1.7.tar.gz", "jq--1.7.arm64_sonoma.bottle.tar.gz", "jq.bottle.json"] {
            assert!(asked(&format!("install {file}"), true).is_err(), "{file} was allowed");
        }
        for name in ["node.js", "python@3.12", "rb", "json-c", "gz.rb-tools"] {
            assert!(asked(&format!("install {name}"), false).is_ok(), "{name} was refused");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_long_output_keeps_its_start_and_its_end() {
        let mut capped = Capped::default();
        capped.push(b"first line\n");
        capped.push(&vec![b'x'; MOST_OUTPUT * 2]);
        capped.push(b"\nlast line\n");
        let text = capped.text();
        assert!(text.starts_with("first line\n") && text.ends_with("\nlast line\n"), "{}", &text[..40]);
        assert!(text.contains(" bytes left out "));
        assert!(text.len() < MOST_OUTPUT + 100);
    }
}
