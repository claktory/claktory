//! Linux: a user and mount namespace, then Landlock.
//!
//! Landlock keeps files (`super::listing`), but it can't refuse connecting
//! to a socket by its path, and some sockets run what they're asked
//! outside any sandbox: the user's systemd and its bus (`systemd-run
//! --user`), container engines, the display, and any server of the
//! person's own (tmux, an ssh ControlMaster, an editor's). So the command
//! first enters a mount namespace of its own, where each of them is
//! covered: folders by an empty, read-only tmpfs, sockets by /dev/null. Landlock then forbids
//! changing mounts, so nothing uncovers them. Where the system refuses the
//! namespace (Ubuntu does, until an AppArmor profile allows it for
//! factoryd), containing commands is unavailable: never contained halfway.

use std::collections::HashMap;
use std::ffi::CString;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};

use landlock::{ABI, Access, AccessFs, BitFlags, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus, Scope};

use super::listing::{self, Rights};
use super::{NO_NAMESPACE, Profile};

/// The least Landlock ABI: 3 brought truncation under its rules, without
/// which a command could empty factory.db or config.json.
const LEAST: u32 = 3;

/// The kernel's Landlock ABI; 0 when it has none (or it's off).
pub(super) fn abi() -> u32 {
    // SAFETY: LANDLOCK_CREATE_RULESET_VERSION with no attributes only asks.
    let version = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<u8>(), 0usize, 1u32) };
    u32::try_from(version).unwrap_or(0)
}

/// Whether this computer can contain commands: its Landlock, then
/// whether `exe` (factoryd) is given a namespace, asked of a fresh process
/// (`probe`), since only a process with one thread may enter one.
pub(super) fn availability(exe: Option<&Path>) -> super::Availability {
    let version = abi();
    if version < LEAST {
        let why = "This computer's Linux is too old: containing commands needs Linux 6.2 or later.".to_owned();
        return super::Availability { why: Some(why), setup: newer_kernel(LEAST), restarts: true };
    }
    let held = held_now();
    if held.as_ref().is_some_and(|held| held.names.iter().any(|name| name == UNLISTED)) {
        let why =
            format!("Claktory can't contain agents' commands here: it can't check which of your programs listen for commands {UNLISTED}.");
        return super::Availability { why: Some(why), ..super::Availability::default() };
    }
    if let Some(why) = abstract_escape_here(version, held.as_ref()) {
        return super::Availability { why: Some(why), setup: newer_kernel(SCOPED), restarts: true };
    }
    let Some(exe) = exe else { return super::Availability { why: Some(NO_NAMESPACE.to_owned()), ..super::Availability::default() } };
    if probe_from(exe) {
        return super::Availability::default();
    }
    match apparmor_setup(&super::real(exe)) {
        Some(setup) => super::Availability { why: Some(APPARMOR_BLOCKS.to_owned()), setup: Some(setup), restarts: false },
        None => super::Availability { why: Some(NO_NAMESPACE.to_owned()), ..super::Availability::default() },
    }
}

/// Why containing is unavailable where Ubuntu's AppArmor refuses factoryd
/// the namespace until its profile is installed (`apparmor_setup`).
const APPARMOR_BLOCKS: &str = "Ubuntu blocks what containing commands needs until you allow it, once.";

/// Why containing is unavailable where an abstract socket would run a
/// command outside it (where only the session bus's address is to blame, a
/// bus named by a path fixes it too).
const ABSTRACT_SOCKET: &str = "On this version of Linux, your desktop could run commands for agents outside their sandbox. Linux 6.12 or later, such as Ubuntu's newer kernel, can block it.";

/// Abstract sockets' names that take orders to run something: an X
/// server's (Xwayland's too), a session manager's (XSMP runs a client's
/// restart command), a session bus's, an older containerd shim's.
const ABSTRACT_ESCAPES: [&str; 4] = ["@/tmp/.X11-unix/", "@/tmp/.ICE-unix/", "@/tmp/dbus-", "@/containerd-shim"];

/// The Landlock ABI that keeps commands from abstract sockets made outside.
const SCOPED: u32 = 6;

/// The command that gives this computer a kernel with Landlock `least` or
/// later, when its system has one to install: on Ubuntu, its hardware
/// enablement kernel, then a restart.
fn newer_kernel(least: u32) -> Option<String> {
    let release = std::fs::read_to_string("/etc/os-release").ok()?;
    newer_kernel_for(&release, least)
}

/// `newer_kernel`, for `/etc/os-release` as `release`. Ubuntu 24.04's
/// hardware enablement kernel is Linux 7.0 (Landlock 8); 22.04's, 6.8
/// (Landlock 4).
fn newer_kernel_for(release: &str, least: u32) -> Option<String> {
    let field =
        |name: &str| release.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix('=')).map(|value| value.trim_matches('"'));
    if field("ID") != Some("ubuntu") {
        return None;
    }
    let (version, gives) = match field("VERSION_ID")? {
        "24.04" => ("24.04", 8),
        "22.04" => ("22.04", 4),
        _ => return None,
    };
    (gives >= least).then(|| format!("sudo apt-get install -y --install-recommends linux-generic-hwe-{version} && sudo reboot"))
}

/// /proc/net/unix's flag for a listening socket.
const LISTENING: u32 = 0x0001_0000;

/// Below ABI 6, Landlock can't keep a command from an abstract socket,
/// and a namespace can't hide one: why, when one that could run commands
/// outside is there: any abstract entry of the session bus's address
/// (`bus`); one of the `listening` abstract sockets (by inode) by a name
/// that takes such orders, whoever's it is; or any of them a process of
/// this user's holds (`held` says which), which may be a server that does.
/// Root's and other users' others are left alone: a contained command is
/// no one else than the person to them.
fn abstract_escape(
    version: u32,
    bus: Option<&str>,
    listening: &HashMap<u64, String>,
    held: &dyn Fn(&HashMap<u64, String>) -> Vec<String>,
) -> Option<String> {
    if version >= SCOPED {
        return None;
    }
    let abstract_bus = bus.is_some_and(|address| {
        address
            .split(';')
            .filter_map(|one| one.strip_prefix("unix:"))
            .any(|keys| keys.split(',').any(|key| key.starts_with("abstract=") || key.starts_with("tmpdir=")))
    });
    let named = listening.values().any(|name| ABSTRACT_ESCAPES.iter().any(|escape| name.starts_with(escape)));
    if abstract_bus || named {
        return Some(ABSTRACT_SOCKET.to_owned());
    }
    let mut held = held(listening);
    held.retain(|name| !name.starts_with('/'));
    held.sort();
    held.dedup();
    let (whose, it) = if held.len() == 1 { ("a program of yours", "it") } else { ("programs of yours", "them") };
    (!held.is_empty()).then(|| {
        format!(
            "{}, {whose}, could run commands for agents outside their sandbox, and this version of Linux can't block it. Quit {it}, or update to Linux 6.12 or later.",
            held.join(", ")
        )
    })
}

/// The listening sockets with a name in `unix` (as /proc/net/unix lists
/// them), abstract (`@…`) and by path, by inode. A line whose flags don't
/// read counts as listening.
fn listening(unix: &str) -> HashMap<u64, String> {
    unix.lines()
        .skip(1)
        .filter_map(|line| {
            let mut rest = line;
            let mut fields = Vec::new();
            for _ in 0..7 {
                rest = rest.trim_start();
                let end = rest.find(' ').unwrap_or(rest.len());
                fields.push(&rest[..end]);
                rest = &rest[end..];
            }
            let flags = u32::from_str_radix(fields[3], 16).unwrap_or(LISTENING);
            let name = rest.strip_prefix(' ').filter(|name| name.starts_with('@') || name.starts_with('/'))?;
            let inode = fields[6].parse().unwrap_or(0);
            (flags & LISTENING != 0).then(|| (inode, name.to_owned()))
        })
        .collect()
}

/// What tells one list of listening sockets from another.
fn listing_key(listening: &HashMap<u64, String>) -> String {
    use sha2::Digest;
    let mut entries: Vec<String> = listening.iter().map(|(inode, name)| format!("{inode} {name}\n")).collect();
    entries.sort();
    let hash = sha2::Sha256::digest(entries.concat().as_bytes());
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The listening sockets now, read from /proc/net/unix.
fn listening_now() -> Result<HashMap<u64, String>, String> {
    std::fs::read_to_string("/proc/net/unix").map(|unix| listening(&unix)).map_err(|error| format!("/proc/net/unix: {error}"))
}

/// The sockets of `listening` this user's processes hold: `known`'s, when
/// it was found for the same list, else `walk`'s.
fn held_or_walk(
    listening: &HashMap<u64, String>,
    known: Option<&super::Held>,
    walk: &dyn Fn(&HashMap<u64, String>) -> Vec<String>,
) -> Vec<String> {
    match known {
        Some(known) if known.listing == listing_key(listening) => known.names.clone(),
        _ => walk(listening),
    }
}

/// What factoryd found of the sockets its person's programs hold, for the
/// profiles it gives commands (`Profile::held`); looked for again only when
/// the list of listening sockets changes. None when they can't be listed.
pub(super) fn held_now() -> Option<super::Held> {
    static FOUND: std::sync::Mutex<Option<super::Held>> = std::sync::Mutex::new(None);
    let listening = listening_now().ok()?;
    let listing = listing_key(&listening);
    let mut found = crate::locking::lock(&FOUND);
    if let Some(known) = found.as_ref().filter(|known| known.listing == listing) {
        return Some(known.clone());
    }
    let held = super::Held { listing, names: held_by_us(&listening) };
    *found = Some(held.clone());
    Some(held)
}

/// The names of the sockets among `listening` (by inode) that a process of
/// this user's holds in this process's own user and mount namespaces:
/// agents' contained commands each have their own, so what they start
/// never counts, however it was started. A process whose descriptors can't
/// be read (ssh-agent, which makes itself non-dumpable, or factoryd) can't
/// be told apart, so every socket of this user's by path that no process
/// read holds counts too (`unattributed`).
fn held_by_us(listening: &HashMap<u64, String>) -> Vec<String> {
    if listening.is_empty() {
        return Vec::new();
    }
    // SAFETY: getuid only reads this process's id.
    let uid = unsafe { libc::getuid() };
    let namespaces = |process: &Path| ["ns/user", "ns/mnt"].map(|ns| std::fs::read_link(process.join(ns)).ok());
    let ours = namespaces(Path::new("/proc/self"));
    let Ok(processes) = std::fs::read_dir("/proc") else { return vec![UNLISTED.to_owned()] };
    let mut held = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for process in processes.flatten() {
        let path = process.path();
        if !process.file_name().to_string_lossy().bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let mine = std::os::unix::fs::MetadataExt::uid(&match std::fs::metadata(&path) {
            Ok(meta) => meta,
            Err(_) => continue,
        }) == uid;
        let ours = mine && namespaces(&path) == ours;
        let Ok(fds) = std::fs::read_dir(path.join("fd")) else { continue };
        for fd in fds.flatten() {
            let Ok(target) = std::fs::read_link(fd.path()) else { continue };
            let Some(inode) = target.to_str().and_then(|target| target.strip_prefix("socket:[")?.strip_suffix(']')?.parse::<u64>().ok())
            else {
                continue;
            };
            seen.insert(inode);
            if let Some(name) = listening.get(&inode).filter(|_| ours) {
                held.push(name.clone());
            }
        }
    }
    held.extend(unattributed(listening, &seen, uid));
    held
}

/// The sockets of `listening` by path whose file is `uid`'s that no process
/// whose descriptors were read (`seen`) holds: a server of this user's that
/// keeps them from being read.
fn unattributed(listening: &HashMap<u64, String>, seen: &std::collections::HashSet<u64>, uid: u32) -> Vec<String> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    listening
        .iter()
        .filter(|(inode, name)| name.starts_with('/') && !seen.contains(*inode))
        .filter(|(_, name)| std::fs::symlink_metadata(name).is_ok_and(|meta| meta.file_type().is_socket() && meta.uid() == uid))
        .map(|(_, name)| name.clone())
        .collect()
}

/// What `held_by_us` names when this computer's processes can't be listed.
const UNLISTED: &str = "(this computer's processes can't be listed)";

/// `abstract_escape` of this computer now, taking `known` for what this
/// user's processes hold if it was found for the same sockets. Sockets
/// that can't be listed count as one that runs commands.
pub(super) fn abstract_escape_here(version: u32, known: Option<&super::Held>) -> Option<String> {
    if version >= SCOPED {
        return None;
    }
    let bus = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
    let Ok(listening) = listening_now() else { return Some(ABSTRACT_SOCKET.to_owned()) };
    abstract_escape(version, bus.as_deref(), &listening, &|listening| held_or_walk(listening, known, &held_by_us))
}

/// What `factoryd sandboxed` is given to only try the namespace.
pub(super) const PROBE: &str = "--probe";

/// What `factoryd sandboxed` is given to print the command that installs
/// its AppArmor profile, when this computer needs it (`setup`).
pub(super) const APPARMOR_SETUP: &str = "--apparmor-setup";

/// Where AppArmor keeps a profile.
const APPARMOR_FOLDER: &str = "/etc/apparmor.d";

/// The AppArmor profile that lets `exe`, and only it, make a user
/// namespace (Ubuntu's documented way, for a system that restricts them),
/// confining it no further. Its name is `apparmor_name`'s.
fn apparmor_profile(exe: &Path) -> Result<String, String> {
    let attached = attachment(exe);
    let path = attached
        .to_str()
        .filter(|path| !path.contains(['"', '\\', '\n', '\0']))
        .ok_or_else(|| format!("{} can't be named in an AppArmor profile", exe.display()))?;
    Ok(format!(
        "# Claktory: lets {path} give agents' commands a namespace of their own, which containing them needs.\nabi <abi/4.0>,\ninclude <tunables/global>\n\nprofile {name} \"{path}\" flags=(unconfined) {{\n  userns,\n\n  include if exists <local/{name}>\n}}\n",
        name = apparmor_name(exe),
    ))
}

/// The profile's name, and its file's: one per factoryd's path, so each
/// person's Claktory on a computer, and a dev one, has its own; a worker's
/// one for all its versions (`attachment`).
fn apparmor_name(exe: &Path) -> String {
    use sha2::Digest;
    let hash = sha2::Sha256::digest(attachment(exe).as_os_str().as_encoded_bytes());
    format!("claktory-factoryd-{}", hash.iter().take(4).map(|byte| format!("{byte:02x}")).collect::<String>())
}

/// The path the profile attaches to: `exe`'s; for a worker's factoryd,
/// which each update puts in a folder of its version
/// (`~/.claktory-worker/releases/<version>/factoryd`), every version's, so
/// the person allows it once.
fn attachment(exe: &Path) -> PathBuf {
    let named = |path: Option<&Path>, name: &str| path.and_then(Path::file_name).is_some_and(|found| found == name);
    let version = exe.parent();
    let releases = version.and_then(Path::parent);
    let worker = releases.and_then(Path::parent);
    match worker {
        Some(worker) if named(Some(exe), "factoryd") && named(releases, super::RELEASES) && named(Some(worker), super::WORKER_FOLDER) => {
            worker.join(super::RELEASES).join("*").join("factoryd")
        }
        _ => exe.to_path_buf(),
    }
}

/// The command that installs `apparmor_profile` and loads it, when it's
/// what this computer needs: AppArmor restricts user namespaces here and
/// its parser is installed. The profile is written out in the command, so
/// the person sees all of what they run.
fn apparmor_setup(exe: &Path) -> Option<String> {
    let restricted =
        std::fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns").is_ok_and(|value| value.trim() == "1");
    let parser = ["/usr/sbin/apparmor_parser", "/sbin/apparmor_parser"].into_iter().find(|parser| Path::new(parser).is_file())?;
    if !restricted {
        return None;
    }
    let profile = apparmor_profile(exe).ok()?;
    let file = format!("{APPARMOR_FOLDER}/{}", apparmor_name(exe));
    let lines: Vec<String> = profile.lines().map(crate::browser_host::setup::shell_word).collect();
    Some(format!("printf '%s\\n' {} | sudo tee {file} >/dev/null && sudo {parser} -r {file}", lines.join(" ")))
}

/// `factoryd sandboxed --apparmor-setup`: the command that makes this
/// factoryd able to contain commands, for an installer to run; None when
/// it already can, or no command would.
pub(super) fn setup(exe: &Path) -> Option<String> {
    if abi() < LEAST || probe_from(exe) {
        return None;
    }
    apparmor_setup(exe)
}

fn probe_from(exe: &Path) -> bool {
    std::process::Command::new(exe)
        .args(["sandboxed", PROBE])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// `factoryd sandboxed --probe`: whether this process can enter the
/// namespace and change its mounts there.
pub(super) fn probe() -> bool {
    enter_namespace().is_ok()
}

/// Applies `profile` to this process for good: the namespace and its
/// covers, then Landlock: why the person's gpg-agent is out of reach, if
/// it is (`super::GpgProblem`).
pub(super) fn apply(profile: &Profile) -> Result<Option<String>, String> {
    let version = abi();
    if version < LEAST {
        return Err(format!("this computer's Landlock is {version}, and containing commands needs 3 or later"));
    }
    let listening = listening_now()?;
    let held = held_or_walk(&listening, profile.held.as_ref(), &held_by_us);
    let bus = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
    if let Some(why) = abstract_escape(version, bus.as_deref(), &listening, &|_| held.clone()) {
        return Err(why);
    }
    if held.iter().any(|name| name == UNLISTED) {
        return Err(format!("it can't check which of your programs listen for commands {UNLISTED}"));
    }
    if let Some(why) = super::shared_name(&profile.user) {
        return Err(why);
    }
    make_tool_folders(&profile.user);
    // SAFETY: getuid only reads this process's id.
    let uid = unsafe { libc::getuid() };
    let (gpg, gpg_folders, gpg_refused) = gpg_settings(profile, other_gpg_homes(profile, uid, &listening))?;
    let mut denials = listing::denials(profile);
    if gpg_refused.is_some() {
        // Linked: every path gpg's settings are reached through, kept as it
        // is (its folder split, so no link in it is replaced).
        denials.extend(super::gpg_hops(&profile.user).into_iter().map(|hop| listing::Denial::of(hop, Rights::WRITE)));
    }
    let ssh_agent = ssh_agent(std::env::var_os("SSH_AUTH_SOCK").map(PathBuf::from), &mut denials);
    // Listed before the covers go on, as the files really are.
    let mut rules = listing::rules(&denials, &listing::list);
    rules.extend(listing::own(profile, &denials, &listing::list));
    enter_namespace().map_err(|why| format!("{NO_NAMESPACE} ({why})"))?;
    cover(profile, &held, ssh_agent, &gpg, &gpg_folders, gpg_refused.is_none())?;
    restrict(version, &rules).map(|()| gpg_refused)
}

/// gpg's settings files (`super::gpg_settings`), each to be bound read-only
/// over itself, its folders above kept in place (`pinned`): each with the
/// device and inode it has, to find it again in the command's namespace,
/// where a mount can be made only from what's open there. Those of the
/// homes in `others` (`other_gpg_homes`) too, and the socket folders of
/// those whose settings could be kept so: the others' sockets aren't kept.
/// Where the person's own are linked (`super::GpgProblem`), none, and why.
#[allow(clippy::type_complexity)]
fn gpg_settings(
    profile: &Profile,
    others: Vec<(PathBuf, PathBuf)>,
) -> Result<(Vec<(PathBuf, (u64, u64))>, Vec<PathBuf>, Option<String>), String> {
    let identified = |found: Vec<(PathBuf, OwnedFd)>| -> Result<Vec<(PathBuf, (u64, u64))>, String> {
        found
            .into_iter()
            .map(|(path, file)| {
                let meta = std::fs::File::from(file).metadata().map_err(|error| format!("{}: {error}", path.display()))?;
                Ok((path, (std::os::unix::fs::MetadataExt::dev(&meta), std::os::unix::fs::MetadataExt::ino(&meta))))
            })
            .collect()
    };
    let (mut files, refused) = match super::gpg_settings(&profile.user, true) {
        Ok(found) => (identified(found)?, None),
        Err(problem) if problem.shared => return Err(problem.why),
        Err(problem) => (Vec::new(), Some(problem.why)),
    };
    let known: Vec<PathBuf> = super::gnupg_homes(&profile.user).iter().filter_map(|home| std::fs::canonicalize(home).ok()).collect();
    let user = std::fs::canonicalize(&profile.user).ok();
    let mut folders = Vec::new();
    for (folder, home) in others {
        let linked = std::fs::symlink_metadata(&home).is_ok_and(|meta| meta.file_type().is_symlink());
        if linked && home.parent().and_then(|parent| std::fs::canonicalize(parent).ok()) != user {
            tracing::warn!(home = %home.display(), "a gpg-agent's home is a link: its sockets are covered");
            continue;
        }
        if std::fs::canonicalize(&home).is_ok_and(|real| known.contains(&real)) {
            if refused.is_none() {
                folders.push(folder);
            }
            continue;
        }
        match super::gpg_settings_in(std::slice::from_ref(&home), true).map_err(String::from).and_then(identified) {
            Ok(found) => {
                files.extend(found);
                folders.push(folder);
            }
            Err(why) => tracing::warn!(home = %home.display(), %why, "a gpg-agent's settings can't be kept: its sockets are covered"),
        }
    }
    Ok((files, folders, refused))
}

/// gpg's socket folders for homes other than the default
/// (`/run/user/<uid>/gnupg/d.*`), each with its home: learned from the
/// gpg-agent or keyboxd listening there (its --homedir, else its
/// GNUPGHOME), and confirmed by an administrator's gpgconf naming that same
/// folder for it. A folder whose home can't be learned or confirmed isn't
/// among them, so its sockets are covered like any other of the person's.
fn other_gpg_homes(profile: &Profile, uid: u32, listening: &HashMap<u64, String>) -> Vec<(PathBuf, PathBuf)> {
    let runtime = PathBuf::from(format!("/run/user/{uid}/gnupg"));
    let Ok(entries) = std::fs::read_dir(&runtime) else { return Vec::new() };
    let folders: Vec<PathBuf> =
        entries.flatten().filter(|entry| entry.file_name().to_string_lossy().starts_with("d.")).map(|entry| entry.path()).collect();
    let in_folder: HashMap<u64, &PathBuf> = listening
        .iter()
        .filter_map(|(inode, name)| Some((*inode, folders.iter().find(|folder| Path::new(name).parent() == Some(folder.as_path()))?)))
        .collect();
    if in_folder.is_empty() {
        return Vec::new();
    }
    let holders = holders(&in_folder.keys().copied().collect(), uid);
    let mut found = Vec::new();
    for folder in &folders {
        let home =
            in_folder.iter().filter(|(_, of)| **of == folder).filter_map(|(inode, _)| holders.get(inode)).find_map(|pid| gpg_home_of(*pid));
        let Some(home) = home else { continue };
        let named = super::gpgconf(&["--homedir", &home.to_string_lossy(), "--list-dirs", "socketdir"], &profile.user);
        if named.is_some_and(|named| Path::new(named.trim().replace("%3a", ":").as_str()) == folder.as_path()) {
            found.push((folder.clone(), home));
        }
    }
    found
}

/// The processes of `uid`'s that hold the sockets `inodes`, by inode.
fn holders(inodes: &std::collections::HashSet<u64>, uid: u32) -> HashMap<u64, u32> {
    let mut holders = HashMap::new();
    let Ok(processes) = std::fs::read_dir("/proc") else { return holders };
    for process in processes.flatten() {
        let Ok(pid) = process.file_name().to_string_lossy().parse::<u32>() else { continue };
        if !std::fs::metadata(process.path()).is_ok_and(|meta| std::os::unix::fs::MetadataExt::uid(&meta) == uid) {
            continue;
        }
        let Ok(fds) = std::fs::read_dir(process.path().join("fd")) else { continue };
        for fd in fds.flatten() {
            let Ok(target) = std::fs::read_link(fd.path()) else { continue };
            let inode = target.to_str().and_then(|target| target.strip_prefix("socket:[")?.strip_suffix(']')?.parse::<u64>().ok());
            if let Some(inode) = inode.filter(|inode| inodes.contains(inode)) {
                holders.insert(inode, pid);
            }
        }
    }
    holders
}

/// The gpg home process `pid` serves: its --homedir, else its GNUPGHOME.
fn gpg_home_of(pid: u32) -> Option<PathBuf> {
    let split =
        |bytes: Vec<u8>| -> Vec<String> { bytes.split(|byte| *byte == 0).map(|part| String::from_utf8_lossy(part).into_owned()).collect() };
    let args = split(std::fs::read(format!("/proc/{pid}/cmdline")).ok()?);
    let from_args = args.iter().enumerate().find_map(|(at, arg)| match arg.strip_prefix("--homedir") {
        Some("") => args.get(at + 1).cloned(),
        Some(rest) => rest.strip_prefix('=').map(str::to_owned),
        None => None,
    });
    let home = from_args.or_else(|| {
        split(std::fs::read(format!("/proc/{pid}/environ")).ok()?)
            .into_iter()
            .find_map(|pair| pair.strip_prefix("GNUPGHOME=").map(str::to_owned))
    })?;
    Some(PathBuf::from(home)).filter(|home| home.is_absolute())
}

/// gpg's settings file at `path` opened again, never through a link, if
/// it's still the file of the person's `id` names (device and inode), with
/// no other name.
fn gpg_setting_again(path: &Path, id: (u64, u64), uid: u32) -> Result<OwnedFd, String> {
    use std::os::fd::FromRawFd;
    use std::os::unix::fs::MetadataExt;
    let moved = || format!("gpg's settings file {} changed as the command started", path.display());
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else { return Err(moved()) };
    let c = |text: &std::ffi::OsStr| CString::new(text.as_encoded_bytes()).map_err(|_| moved());
    let (folder, name) = (c(folder.as_os_str())?, c(name)?);
    // SAFETY: a NUL-terminated path.
    let dir = unsafe { libc::open(folder.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    if dir < 0 {
        return Err(moved());
    }
    // SAFETY: a descriptor open just now, ours alone.
    let dir = unsafe { OwnedFd::from_raw_fd(dir) };
    // SAFETY: a NUL-terminated name in a folder we hold open.
    let fd =
        unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(moved());
    }
    // SAFETY: a descriptor open just now, ours alone.
    let file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    let meta = file.metadata().map_err(|_| moved())?;
    if !meta.is_file() || meta.uid() != uid || meta.nlink() != 1 || (meta.dev(), meta.ino()) != id {
        return Err(moved());
    }
    Ok(file.into())
}

/// The ssh agent's socket SSH_AUTH_SOCK names (`named`), kept reachable for
/// git over ssh: a socket itself, or a link to one (`~/.ssh/ssh_auth_sock`,
/// which tmux reattaches through) in a folder `denials` already split, the
/// link added to them so no command changes where it leads. Elsewhere a
/// link would split a folder that wasn't (no entry made directly in it any
/// more), so it isn't kept.
fn ssh_agent(named: Option<PathBuf>, denials: &mut Vec<listing::Denial>) -> Option<PathBuf> {
    use std::os::unix::fs::FileTypeExt;
    let named = named?;
    let meta = std::fs::symlink_metadata(&named).ok()?;
    if meta.file_type().is_socket() {
        return std::fs::canonicalize(&named).ok();
    }
    if !meta.file_type().is_symlink() {
        return None;
    }
    let link = std::fs::canonicalize(named.parent()?).ok()?.join(named.file_name()?);
    let folder = link.parent()?;
    if !denials.iter().any(|denial| denial.path != folder && denial.path.starts_with(folder)) {
        return None;
    }
    let socket = std::fs::canonicalize(&link).ok()?;
    if !std::fs::symlink_metadata(&socket).is_ok_and(|meta| meta.file_type().is_socket()) {
        return None;
    }
    denials.push(listing::Denial::of(link, Rights::WRITE));
    Some(socket)
}

/// Folders tools make in the person's home on first use, made here when
/// missing: a command can't make an entry directly in the home itself.
const TOOL_FOLDERS: [&str; 19] = [
    ".cache",
    ".config",
    ".local/share",
    ".local/bin",
    ".local/state",
    ".cargo",
    ".rustup",
    ".npm",
    ".bun",
    ".deno",
    ".yarn",
    ".pnpm-store",
    ".gradle",
    ".m2",
    ".gem",
    ".docker",
    ".kube",
    ".aws",
    ".ipython",
];

fn make_tool_folders(user: &Path) {
    for folder in TOOL_FOLDERS {
        if std::fs::symlink_metadata(user.join(folder)).is_err()
            && let Err(why) = super::folders_made(user, Path::new(folder), 0o700)
        {
            tracing::debug!(%why, "a tool's folder wasn't made");
        }
    }
}

/// A user namespace with this user's ids mapped to themselves, and a mount
/// namespace whose mounts no longer reach the system's.
fn enter_namespace() -> Result<(), String> {
    // SAFETY: plain calls on this process, which has one thread.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    // SAFETY: as above.
    if unsafe { libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS) } != 0 {
        return Err(format!("unshare: {}", std::io::Error::last_os_error()));
    }
    let write = |file: &str, text: String| std::fs::write(file, text).map_err(|error| format!("{file}: {error}"));
    write("/proc/self/setgroups", "deny".to_owned())?;
    write("/proc/self/uid_map", format!("{uid} {uid} 1"))?;
    write("/proc/self/gid_map", format!("{gid} {gid} 1"))?;
    mount(None, Path::new("/"), None, libc::MS_REC | libc::MS_SLAVE, None).map_err(|error| format!("its mounts: {error}"))
}

fn mount(source: Option<&Path>, target: &Path, kind: Option<&str>, flags: libc::c_ulong, data: Option<&str>) -> Result<(), String> {
    let c = |text: &str| CString::new(text).map_err(|_| format!("{text} holds a NUL"));
    let source = source.map(|source| c(&source.to_string_lossy())).transpose()?;
    let target_c = c(&target.to_string_lossy())?;
    let kind = kind.map(c).transpose()?;
    let data = data.map(c).transpose()?;
    let ptr = |text: &Option<CString>| text.as_ref().map_or(std::ptr::null(), |text| text.as_ptr());
    // SAFETY: NUL-terminated strings, or null where mount(2) takes null.
    let done = unsafe { libc::mount(ptr(&source), target_c.as_ptr(), ptr(&kind), flags, ptr(&data).cast()) };
    if done != 0 {
        return Err(format!("{}: {}", target.display(), std::io::Error::last_os_error()));
    }
    Ok(())
}

/// The folders and sockets covered, as they are on this computer.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Covers {
    pub(super) folders: Vec<PathBuf>,
    pub(super) sockets: Vec<PathBuf>,
}

/// What's covered for `profile`'s command: this user's runtime folder (its
/// systemd, bus, display, podman and rootless docker), the X server's and
/// session manager's sockets, the container engines' folders and sockets,
/// the session bus a path names, the app's socket, and every socket by
/// path the person's own programs listen on (`held`), each where it
/// exists, but those `kept` reachable.
pub(super) fn covers(profile: &Profile, uid: u32, session_bus: Option<&str>, held: &[String], kept: &[PathBuf]) -> Covers {
    use std::os::unix::fs::FileTypeExt;
    let mut folders: Vec<PathBuf> =
        vec![PathBuf::from(format!("/run/user/{uid}")), PathBuf::from("/tmp/.X11-unix"), PathBuf::from("/tmp/.ICE-unix")];
    folders.extend(super::ENGINE_FOLDERS.iter().map(|folder| profile.user.join(folder)));
    let mut sockets: Vec<PathBuf> = super::ENGINE_SOCKETS.iter().map(PathBuf::from).collect();
    sockets.push(profile.app_socket.clone());
    sockets.extend(profile.others.iter().map(|other| other.app_socket.clone()));
    if let Some(path) = session_bus.and_then(bus_path) {
        sockets.push(path);
    }
    sockets.extend(
        held.iter()
            .filter(|name| name.starts_with('/'))
            .map(PathBuf::from)
            .filter(|path| std::fs::metadata(path).is_ok_and(|meta| meta.file_type().is_socket())),
    );
    let real = |paths: Vec<PathBuf>, folder: bool| {
        let mut paths: Vec<PathBuf> = paths
            .into_iter()
            .filter_map(|path| std::fs::canonicalize(&path).ok())
            .filter(|path| std::fs::metadata(path).is_ok_and(|meta| meta.is_dir() == folder))
            .collect();
        paths.sort();
        paths.dedup();
        paths
    };
    let folders = real(folders, true);
    let sockets = real(sockets, false)
        .into_iter()
        .filter(|socket| !kept.contains(socket) && !folders.iter().any(|folder| socket.starts_with(folder)))
        .collect();
    Covers { folders, sockets }
}

/// gpg's sockets kept reachable, for signed commits: gpg-agent's own,
/// keyboxd's and dirmngr's, which sign, keep the public keys and fetch
/// them but run nothing (never gpg-agent's browser, ssh or extra sockets).
const GPG_SOCKETS: [&str; 3] = ["S.gpg-agent", "S.keyboxd", "S.dirmngr"];

/// The person's sockets kept reachable, each opened once and named as
/// that descriptor really is: the ssh agent's (`ssh_agent`), for git over
/// ssh, and gpg's (`GPG_SOCKETS`).
fn kept(profile: &Profile, uid: u32, ssh_agent: Option<PathBuf>, gpg_folders: &[PathBuf], gpg: bool) -> Vec<(PathBuf, OwnedFd)> {
    let mut kept = Vec::new();
    let gnupg = std::env::var_os("GNUPGHOME").map(PathBuf::from).unwrap_or_else(|| profile.user.join(".gnupg"));
    // The default home's, and those of other homes whose settings are kept.
    let mut folders = if gpg { vec![gnupg, PathBuf::from(format!("/run/user/{uid}/gnupg"))] } else { Vec::new() };
    folders.extend_from_slice(gpg_folders);
    kept.extend(folders.iter().flat_map(|folder| GPG_SOCKETS.map(|name| folder.join(name))));
    kept.into_iter().chain(ssh_agent).filter_map(|path| socket_of(&path, uid)).collect()
}

/// `path` opened without following a link, if it's a socket of `uid`'s,
/// and its real path as the kernel names that descriptor: a link there (an
/// agent's command can make one in ~/.gnupg, even as this looks) could
/// name any socket of the person's.
fn socket_of(path: &Path, uid: u32) -> Option<(PathBuf, OwnedFd)> {
    let fd = open_path(path).ok()?;
    // SAFETY: fstat fills `stat` for a descriptor we hold.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    let socket =
        unsafe { libc::fstat(fd.as_raw_fd(), &raw mut stat) == 0 } && stat.st_mode & libc::S_IFMT == libc::S_IFSOCK && stat.st_uid == uid;
    let real = std::fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd())).ok()?;
    (socket && real.is_absolute()).then_some((real, fd))
}

/// The socket a D-Bus address names by path (`unix:path=/run/user/1000/bus`).
fn bus_path(address: &str) -> Option<PathBuf> {
    address
        .split(';')
        .flat_map(|one| one.strip_prefix("unix:"))
        .flat_map(|keys| keys.split(','))
        .find_map(|key| key.strip_prefix("path="))
        .map(PathBuf::from)
}

/// Covers what `covers` names, keeping what `kept` names reachable where
/// it's in a covered folder, and in place everywhere: each kept socket is
/// bound onto itself, so no command removes it or puts another server of
/// its own at its path. gpg's settings files (`gpg`) are bound read-only
/// over themselves, so none is written, replaced or linked elsewhere
/// (a link across mounts fails). gpg-agent's own sockets are kept only
/// with `gpg_kept`, while its settings are files of their own.
fn cover(
    profile: &Profile,
    held: &[String],
    ssh_agent: Option<PathBuf>,
    gpg: &[(PathBuf, (u64, u64))],
    gpg_folders: &[PathBuf],
    gpg_kept: bool,
) -> Result<(), String> {
    // SAFETY: getuid only reads this process's id.
    let uid = unsafe { libc::getuid() };
    let kept = kept(profile, uid, ssh_agent, gpg_folders, gpg_kept);
    let kept_paths: Vec<PathBuf> = kept.iter().map(|(path, _)| path.clone()).collect();
    let covers = covers(profile, uid, std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().as_deref(), held, &kept_paths);
    let from = |fd: &OwnedFd| PathBuf::from(format!("/proc/self/fd/{}", fd.as_raw_fd()));
    let gpg: Vec<&(PathBuf, (u64, u64))> =
        gpg.iter().filter(|(path, _)| !covers.folders.iter().any(|folder| path.starts_with(folder))).collect();
    // A container has the agent's folders bound by path, by an engine
    // outside this namespace: each is a mount here too, which its commands
    // can't rename (EBUSY) to put a link at its path.
    // One that isn't a folder now has nothing to bind: the proxy refuses it.
    let bound: Vec<PathBuf> = match profile.docker {
        Some(_) => profile.folders.iter().filter(|folder| std::fs::symlink_metadata(folder).is_ok_and(|meta| meta.is_dir())).cloned().collect(),
        None => Vec::new(),
    };
    let pins = pinned(covers.folders.iter().chain(&covers.sockets).chain(&kept_paths).chain(gpg.iter().map(|(path, _)| path)).chain(&bound));
    for folder in pins.iter().chain(&bound) {
        mount(Some(folder.as_path()), folder, None, libc::MS_BIND | libc::MS_REC, None)
            .map_err(|why| format!("its folders couldn't be kept in place: {why}"))?;
    }
    for folder in &covers.folders {
        let inside: Vec<&(PathBuf, OwnedFd)> = kept.iter().filter(|(socket, _)| socket.starts_with(folder)).collect();
        let flags = libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
        mount(Some(Path::new("tmpfs")), folder, Some("tmpfs"), flags, Some("size=64k,mode=0700"))?;
        for (socket, file) in inside {
            let inside = socket.strip_prefix(folder).map_err(|_| format!("{} moved", socket.display()))?;
            let target = folder.join(inside);
            // Only the person's, as gpg wants its socket folder.
            if let Some(parent) = target.parent() {
                std::os::unix::fs::DirBuilderExt::mode(std::fs::DirBuilder::new().recursive(true), 0o700)
                    .create(parent)
                    .map_err(|error| format!("{}: {error}", parent.display()))?;
            }
            std::fs::File::create(&target).map_err(|error| format!("{}: {error}", target.display()))?;
            mount(Some(&from(file)), &target, None, libc::MS_BIND, None)?;
        }
        mount(None, folder, None, libc::MS_REMOUNT | libc::MS_RDONLY | flags, None)?;
    }
    for socket in &covers.sockets {
        if let Err(why) = mount(Some(Path::new("/dev/null")), socket, None, libc::MS_BIND, None) {
            // A server that stopped since it was listed: nothing to cover.
            if std::fs::symlink_metadata(socket).is_ok() {
                return Err(why);
            }
        }
    }
    for (socket, file) in kept.iter().filter(|(socket, _)| !covers.folders.iter().any(|folder| socket.starts_with(folder))) {
        if let Err(why) = mount(Some(&from(file)), socket, None, libc::MS_BIND, None)
            && std::fs::symlink_metadata(socket).is_ok()
        {
            return Err(format!("the ssh or gpg agent's socket couldn't be kept in place: {why}"));
        }
    }
    for (path, id) in gpg {
        let file = gpg_setting_again(path, *id, uid)?;
        mount(Some(&from(&file)), path, None, libc::MS_BIND, None)
            .and_then(|()| read_only(path))
            .map_err(|why| format!("gpg's settings couldn't be kept from changing: {why}"))?;
    }
    Ok(())
}

/// statvfs's flag for relatime, which the libc crate leaves out for musl,
/// the static builds' C library; Linux's own value.
const ST_RELATIME: libc::c_ulong = 0x1000;

/// Makes the bind mount at `path` read-only, keeping the flags it has: in a
/// user namespace, those the mount it came from had are locked, and a
/// remount that drops one is refused.
fn read_only(path: &Path) -> Result<(), String> {
    let c = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| format!("{} holds a NUL", path.display()))?;
    // SAFETY: statvfs fills `stat` for a NUL-terminated path.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    if unsafe { libc::statvfs(c.as_ptr(), &raw mut stat) } != 0 {
        return Err(format!("{}: {}", path.display(), std::io::Error::last_os_error()));
    }
    let kept = [
        (libc::ST_NOSUID, libc::MS_NOSUID),
        (libc::ST_NODEV, libc::MS_NODEV),
        (libc::ST_NOEXEC, libc::MS_NOEXEC),
        (libc::ST_NOATIME, libc::MS_NOATIME),
        (libc::ST_NODIRATIME, libc::MS_NODIRATIME),
        (ST_RELATIME, libc::MS_RELATIME),
    ];
    let flags = kept
        .iter()
        .filter(|(has, _)| stat.f_flag & *has != 0)
        .fold(libc::MS_REMOUNT | libc::MS_BIND | libc::MS_RDONLY, |flags, (_, ms)| flags | ms);
    mount(None, path, None, flags, None)
}

/// The folders above `paths` (what's covered or kept), up to /, that a
/// command could rename (their own folder is the person's to write, even
/// above one that isn't), outermost first:
/// each is bound onto itself, a mount the command can't rename, so nothing
/// covered moves to a path that isn't (`mv /tmp/tmux-1000 /tmp/x`) and
/// nothing kept moves away.
fn pinned<'a>(paths: impl IntoIterator<Item = &'a PathBuf>) -> Vec<PathBuf> {
    let writable = |folder: &Path| {
        CString::new(folder.as_os_str().as_encoded_bytes())
            // SAFETY: a NUL-terminated path; access only asks.
            .is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) } == 0)
    };
    let mut pinned: Vec<PathBuf> = Vec::new();
    for path in paths {
        let mut folder = path.parent();
        while let Some(above) = folder.and_then(Path::parent) {
            let here = folder.expect("a folder with one above it");
            if writable(above) {
                pinned.push(here.to_path_buf());
            }
            folder = Some(above);
        }
    }
    pinned.sort_by(|one, other| one.components().count().cmp(&other.components().count()).then_with(|| one.cmp(other)));
    pinned.dedup();
    pinned
}

/// An O_PATH descriptor of `path`, to bind it once its folder is covered.
fn open_path(path: &Path) -> std::io::Result<OwnedFd> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_NOFOLLOW).open(path)?;
    Ok(file.into())
}

/// Whether the open `fd` is a folder.
fn is_folder(fd: &OwnedFd) -> bool {
    // SAFETY: fstat fills `stat` for a descriptor we hold.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    unsafe { libc::fstat(fd.as_raw_fd(), &raw mut stat) == 0 && stat.st_mode & libc::S_IFMT == libc::S_IFDIR }
}

/// Landlock's rights for `rights`, at ABI `version`: connecting to a socket
/// by its path (ABI 9) is left to the covers.
fn access(rights: Rights, version: ABI) -> BitFlags<AccessFs> {
    let handled = AccessFs::from_all(version) & !AccessFs::ResolveUnix;
    let read = AccessFs::from_read(version);
    let mut granted = BitFlags::empty();
    let made = AccessFs::MakeSock | AccessFs::MakeSym;
    if rights.has(Rights::READ) {
        granted |= read;
    }
    if rights.has(Rights::FILES) {
        granted |= handled & !read & !made;
    }
    if rights.has(Rights::SOCKET) {
        granted |= AccessFs::MakeSock;
    }
    if rights.has(Rights::LINK) {
        granted |= AccessFs::MakeSym;
    }
    granted & handled
}

/// Landlock, with `rules`, every folder listed (as the folders above
/// what's denied must be for `ls` and the like), and from ABI 6 abstract
/// sockets made outside it out of reach (an X server's, a session bus's).
/// Signals stay as they were: an agent's command may stop one an earlier
/// command started.
fn restrict(version: u32, rules: &[(PathBuf, Rights)]) -> Result<(), String> {
    let level = ABI::from(i32::try_from(version).unwrap_or(i32::MAX));
    let fail = |error: &dyn std::fmt::Display| format!("the sandbox wasn't applied: {error}");
    let handled = AccessFs::from_all(level) & !AccessFs::ResolveUnix;
    let mut ruleset = Ruleset::default().handle_access(handled).map_err(|e| fail(&e))?;
    if version >= SCOPED {
        ruleset = ruleset.scope(Scope::AbstractUnixSocket).map_err(|e| fail(&e))?;
    }
    let mut created = ruleset.create().map_err(|e| fail(&e))?;
    created = created.add_rule(PathBeneath::new(PathFd::new("/").map_err(|e| fail(&e))?, AccessFs::ReadDir)).map_err(|e| fail(&e))?;
    for (path, rights) in rules {
        // Gone since it was listed, or a link now: nothing to grant.
        let Ok(fd) = open_path(path) else { continue };
        let mut granted = access(*rights, level);
        if !is_folder(&fd) {
            granted &= AccessFs::from_file(level);
        }
        if granted.is_empty() {
            continue;
        }
        created = created.add_rule(PathBeneath::new(fd, granted)).map_err(|e| fail(&e))?;
    }
    let status = created.restrict_self().map_err(|e| fail(&e))?;
    if status.ruleset != RulesetStatus::FullyEnforced || !status.no_new_privs {
        return Err("the sandbox wasn't applied: the kernel didn't enforce all of it".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A worker's factoryd, in its version's folder, is allowed once for
    /// every version; any other factoryd only at its own path.
    #[test]
    fn a_workers_apparmor_profile_covers_every_version_of_it() {
        let now = Path::new("/home/ana/.claktory-worker/releases/0.1.31/factoryd");
        let next = Path::new("/home/ana/.claktory-worker/releases/0.1.32/factoryd");
        let profile = apparmor_profile(now).expect("profile");
        assert!(profile.contains("\"/home/ana/.claktory-worker/releases/*/factoryd\" flags=(unconfined)"), "{profile}");
        assert_eq!(apparmor_name(now), apparmor_name(next));
        for elsewhere in ["/home/ana/.factory/bin/factoryd", "/home/ana/elsewhere/releases/0.1.31/factoryd", "/home/ana/.claktory-worker/bin/factoryd"] {
            assert_eq!(attachment(Path::new(elsewhere)), PathBuf::from(elsewhere), "{elsewhere}");
        }
    }

    #[test]
    fn the_apparmor_profile_lets_only_factoryd_make_a_namespace() {
        let exe = Path::new("/home/ana/claktory dev/bin/factoryd");
        let profile = apparmor_profile(exe).expect("profile");
        assert!(profile.contains("\"/home/ana/claktory dev/bin/factoryd\" flags=(unconfined) {\n  userns,\n"), "{profile}");
        assert!(profile.contains(&format!("profile {} ", apparmor_name(exe))), "{profile}");
        assert_ne!(apparmor_name(exe), apparmor_name(Path::new("/home/bo/.factory-dev/bin/factoryd")));
        assert!(
            apparmor_profile(Path::new("/tmp/x\" flags=(unconfined) {\n  capability,\n}\nprofile y \"/z")).is_err(),
            "a path that would end the profile's line"
        );
    }

    #[test]
    fn below_abi_6_an_abstract_bus_or_display_makes_containing_unavailable() {
        let none = "Num       RefCount Protocol Flags    Type St Inode Path\n0000: 00000002 00000000 00010000 0001 01 2001 /run/user/1000/bus\n0000: 00000002 00000000 00000000 0002 01 2002\n0000: 00000003 00000000 00000000 0001 03 2005 @/tmp/.X11-unix/X1\n0000: 00000002 00000000 00010000 0001 01 2007 @/org/kernel/linux/storage/multipathd\n0000: 00000002 00000000 00010000 0001 01 2008 @ISCSIADM_ABSTRACT_NAMESPACE\n";
        let display = format!("{none}0000: 00000002 00000000 00010000 0001 01 2003 @/tmp/.X11-unix/X0\n");
        let bus = format!("{none}0000: 00000002 00000000 00010000 0001 01 2004 @/tmp/dbus-AbCdEf\n");
        let shim = format!("{none}0000: 00000002 00000000 00010000 0001 01 2006 @/containerd-shim/k8s.io/abc.sock@\n");
        let path_bus = Some("unix:path=/run/user/1000/bus");
        let nobody = |_: &HashMap<u64, String>| Vec::new();
        let mixed = Some("unix:path=/run/user/1000/bus;unix:abstract=/tmp/dbus-AbCdEf,guid=1");
        assert_eq!(
            abstract_escape(5, path_bus, &listening(none), &nobody),
            None,
            "a path bus, an X socket only connected, not listening, and root's own daemons a stock Ubuntu server has"
        );
        assert!(abstract_escape(5, path_bus, &listening(&display), &nobody).is_some(), "an X server listening");
        assert!(abstract_escape(5, path_bus, &listening(&bus), &nobody).is_some());
        assert!(abstract_escape(5, path_bus, &listening(&shim), &nobody).is_some());
        assert!(abstract_escape(5, mixed, &listening(none), &nobody).is_some(), "a bus with any abstract name");
        assert!(abstract_escape(4, Some("unix:tmpdir=/tmp"), &listening(none), &nobody).is_some());
        let ours = format!("{none}0000: 00000002 00000000 00010000 0001 01 2009 @tool-1234\n");
        let mine = |listening: &HashMap<u64, String>| listening.get(&2009).cloned().into_iter().collect::<Vec<_>>();
        let why = abstract_escape(5, path_bus, &listening(&ours), &mine).expect("a server of the person's own");
        assert!(why.starts_with("@tool-1234, a program of yours,"), "{why}");
        assert_eq!(abstract_escape(5, path_bus, &listening(&ours), &nobody), None, "another user's");
        for unix in [none, &display, &bus, &shim, &ours] {
            assert_eq!(abstract_escape(6, mixed, &listening(unix), &mine), None, "scoped from ABI 6");
        }
    }

    #[test]
    fn the_persons_servers_by_path_are_listed_but_leave_containing_available() {
        let unix = "Num       RefCount Protocol Flags    Type St Inode Path\n0000000000000000: 00000002 00000000 00010000 0001 01 3001 /tmp/tmux-1000/default\n0000000000000000: 00000002 00000000 00010000 0001 01   302 /home/ana/my sockets/s\n0000000000000000: 00000003 00000000 00000000 0001 03 3003 /tmp/connected\n";
        let found = listening(unix);
        assert_eq!(found.get(&3001).map(String::as_str), Some("/tmp/tmux-1000/default"));
        assert_eq!(found.get(&302).map(String::as_str), Some("/home/ana/my sockets/s"), "a path with a space");
        assert_eq!(found.get(&3003), None, "only connected");
        let all = |listening: &HashMap<u64, String>| listening.values().cloned().collect::<Vec<_>>();
        assert_eq!(abstract_escape(5, None, &found, &all), None, "covered instead");
        let unlisted = |_: &HashMap<u64, String>| vec![UNLISTED.to_owned()];
        assert!(abstract_escape(5, None, &found, &unlisted).is_some(), "processes that can't be listed");
    }

    #[test]
    fn the_persons_sockets_are_covered_but_those_kept() {
        let dir = std::env::temp_dir().join(format!("claktory-covers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("user/.ssh")).expect("folder");
        let control = dir.join("user/.ssh/cm-ana");
        let agent = dir.join("user/.ssh/agent");
        let plain = dir.join("plain");
        std::fs::write(&plain, "").expect("file");
        let _listeners = [&control, &agent].map(|path| std::os::unix::net::UnixListener::bind(path).expect("listen"));
        let profile = Profile { user: dir.join("user"), app_socket: dir.join("home/app.sock"), ..Profile::default() };
        let name = |path: &Path| path.to_string_lossy().into_owned();
        let held = [name(&control), name(&agent), name(&plain), name(&dir.join("gone")), "@abstract".to_owned()];
        let real = |path: &Path| std::fs::canonicalize(path).expect("real");
        let covers = covers(&profile, 4_000_000, None, &held, &[real(&agent)]);
        let ours: Vec<&PathBuf> = covers.sockets.iter().filter(|socket| socket.starts_with(real(&dir))).collect();
        assert_eq!(ours, [&real(&control)], "a socket, not a file or one gone, and not the one kept");
        std::fs::remove_dir_all(&dir).expect("clean");
    }

    #[test]
    fn the_folders_above_whats_covered_are_kept_in_place_outermost_first() {
        let dir = std::env::temp_dir().join(format!("claktory-pinned-{}", std::process::id()));
        for folder in ["a/b", "c/d", "k"] {
            std::fs::create_dir_all(dir.join(folder)).expect("folders");
        }
        let covered_and_kept = [dir.join("c/d"), dir.join("a/b/s"), dir.join("a/t"), dir.join("k/S.gpg-agent")];
        let ours: Vec<PathBuf> = pinned(&covered_and_kept).into_iter().filter(|folder| folder.starts_with(&dir)).collect();
        assert_eq!(ours, [dir.clone(), dir.join("a"), dir.join("c"), dir.join("k"), dir.join("a/b")]);
        assert!(
            !pinned(&covered_and_kept).iter().any(|folder| folder == Path::new("/tmp") || folder == Path::new("/")),
            "a folder only root could rename"
        );
        std::fs::remove_dir_all(&dir).expect("clean");
    }

    #[test]
    fn a_socket_of_the_persons_no_process_read_holds_counts_as_held() {
        let dir = std::env::temp_dir().join(format!("claktory-unattributed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("folder");
        let agent = dir.join("agent.1");
        let _listener = std::os::unix::net::UnixListener::bind(&agent).expect("listen");
        std::fs::write(dir.join("plain"), "").expect("a file");
        let name = |path: &Path| path.to_string_lossy().into_owned();
        let listening: HashMap<u64, String> =
            [(1, name(&agent)), (2, name(&dir.join("plain"))), (3, name(&dir.join("gone"))), (4, "@abstract".to_owned())].into();
        // SAFETY: getuid only reads this process's id.
        let uid = unsafe { libc::getuid() };
        assert_eq!(unattributed(&listening, &std::collections::HashSet::new(), uid), [name(&agent)], "held by a process no one can read");
        assert!(unattributed(&listening, &[1].into(), uid).is_empty(), "held by a process read");
        assert!(unattributed(&listening, &std::collections::HashSet::new(), uid + 1).is_empty(), "someone else's");
        std::fs::remove_dir_all(&dir).expect("clean");
    }

    #[test]
    fn a_gpg_agents_home_is_its_homedir_else_its_gnupghome() {
        let mut named = std::process::Command::new("sh")
            .args(["-c", "sleep 30; :", "sh", "--homedir", "/home/ana/.local/share/gnupg"])
            .spawn()
            .expect("sh");
        let mut set = std::process::Command::new("sleep").arg("30").env("GNUPGHOME", "/home/ana/g").spawn().expect("sleep");
        let mut neither = std::process::Command::new("sleep").arg("30").env_remove("GNUPGHOME").spawn().expect("sleep");
        // Read once each has become its program: until its exec, /proc shows
        // this test's own arguments and environment.
        for (child, program) in [(&named, "sh"), (&set, "sleep"), (&neither, "sleep")] {
            let cmdline = format!("/proc/{}/cmdline", child.id());
            let started = std::time::Instant::now();
            while !std::fs::read(&cmdline).is_ok_and(|bytes| bytes.split(|byte| *byte == 0).next() == Some(program.as_bytes())) {
                assert!(started.elapsed() < std::time::Duration::from_secs(10), "{program} never started");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        assert_eq!(gpg_home_of(named.id()), Some(PathBuf::from("/home/ana/.local/share/gnupg")));
        assert_eq!(gpg_home_of(set.id()), Some(PathBuf::from("/home/ana/g")));
        assert_eq!(gpg_home_of(neither.id()), None);
        for child in [&mut named, &mut set, &mut neither] {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    #[test]
    fn a_kept_socket_is_only_a_socket_of_the_persons_itself_never_a_link() {
        let dir = std::env::temp_dir().join(format!("claktory-socket-of-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("folder");
        let dir = std::fs::canonicalize(&dir).expect("real");
        let socket = dir.join("S.gpg-agent");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).expect("listen");
        std::os::unix::fs::symlink(&socket, dir.join("S.keyboxd")).expect("link");
        std::fs::write(dir.join("plain"), "").expect("a file");
        // SAFETY: getuid only reads this process's id.
        let uid = unsafe { libc::getuid() };
        assert_eq!(socket_of(&socket, uid).map(|(path, _)| path), Some(socket.clone()), "the socket itself");
        assert!(socket_of(&dir.join("S.keyboxd"), uid).is_none(), "a link to it");
        assert!(socket_of(&dir.join("plain"), uid).is_none(), "a file");
        assert!(socket_of(&socket, uid + 1).is_none(), "someone else's");
        std::fs::remove_dir_all(&dir).expect("clean");
    }

    #[test]
    fn a_linked_ssh_agent_is_kept_only_where_the_link_cant_be_changed() {
        let dir = std::env::temp_dir().join(format!("claktory-ssh-agent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for folder in ["u/.ssh", "agent", "elsewhere"] {
            std::fs::create_dir_all(dir.join(folder)).expect("folders");
        }
        let dir = std::fs::canonicalize(&dir).expect("real");
        let socket = dir.join("agent/agent.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).expect("listen");
        std::fs::write(dir.join("agent/plain"), "").expect("a file");
        let split = || vec![listing::Denial::of(dir.join("u/.ssh/authorized_keys"), Rights::WRITE)];
        let link = |at: &str, to: &Path| {
            std::os::unix::fs::symlink(to, dir.join(at)).expect("link");
            Some(dir.join(at))
        };
        let mut denials = split();
        assert_eq!(ssh_agent(Some(socket.clone()), &mut denials), Some(socket.clone()), "the socket itself");
        assert_eq!(denials, split());
        assert_eq!(ssh_agent(link("u/.ssh/ssh_auth_sock", &socket), &mut denials), Some(socket.clone()), "linked from ~/.ssh");
        assert!(denials.contains(&listing::Denial::of(dir.join("u/.ssh/ssh_auth_sock"), Rights::WRITE)), "the link left changeable");
        let mut denials = split();
        assert_eq!(ssh_agent(link("elsewhere/sock", &socket), &mut denials), None, "linked from a folder that isn't split");
        assert_eq!(ssh_agent(link("u/.ssh/not-a-socket", &dir.join("agent/plain")), &mut denials), None, "a link to a file");
        assert_eq!(denials, split());
        std::fs::remove_dir_all(&dir).expect("clean");
    }

    #[test]
    fn what_factoryd_found_is_taken_only_for_the_same_sockets() {
        let unix = "Num RefCount Protocol Flags Type St Inode Path\n0000: 00000002 00000000 00010000 0001 01 2009 @tool-1234\n";
        let now = listening(unix);
        let walked = |_: &HashMap<u64, String>| vec!["@walked".to_owned()];
        let found = crate::sandbox::Held { listing: listing_key(&now), names: Vec::new() };
        assert_eq!(held_or_walk(&now, Some(&found), &walked), Vec::<String>::new(), "the same list: factoryd's finding");
        let later = listening(&format!("{unix}0000: 00000002 00000000 00010000 0001 01 2010 @tool-5678\n"));
        assert_eq!(held_or_walk(&later, Some(&found), &walked), ["@walked"], "a socket since: looked for again");
        assert_eq!(held_or_walk(&now, None, &walked), ["@walked"]);
    }

    #[test]
    fn ubuntu_is_offered_its_newer_kernel_where_it_has_one_new_enough() {
        let noble = "PRETTY_NAME=\"Ubuntu 24.04.3 LTS\"\nID=ubuntu\nVERSION_ID=\"24.04\"\n";
        let jammy = "ID=ubuntu\nVERSION_ID=\"22.04\"\n";
        assert_eq!(
            newer_kernel_for(noble, SCOPED).as_deref(),
            Some("sudo apt-get install -y --install-recommends linux-generic-hwe-24.04 && sudo reboot")
        );
        assert_eq!(
            newer_kernel_for(jammy, LEAST).as_deref(),
            Some("sudo apt-get install -y --install-recommends linux-generic-hwe-22.04 && sudo reboot")
        );
        assert_eq!(newer_kernel_for(jammy, SCOPED), None, "22.04's newer kernel still doesn't scope");
        assert_eq!(newer_kernel_for("ID=debian\nVERSION_ID=\"12\"\n", LEAST), None);
    }

    #[test]
    fn a_session_bus_named_by_path_is_found() {
        assert_eq!(bus_path("unix:path=/run/user/1000/bus"), Some(PathBuf::from("/run/user/1000/bus")));
        assert_eq!(bus_path("unix:abstract=/tmp/dbus-x,guid=1;unix:path=/tmp/bus,guid=2"), Some(PathBuf::from("/tmp/bus")));
        assert_eq!(bus_path("unix:abstract=/tmp/dbus-x"), None);
    }
}
