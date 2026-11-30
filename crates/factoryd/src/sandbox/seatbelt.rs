//! macOS: Seatbelt (`sandbox_init`, the profile language sandbox-exec takes,
//! deprecated but what Chrome and Bazel ship). Everything is allowed but
//! what's denied, since the agent works as the person everywhere else.
//! Paths are canonical (Seatbelt sees `/private/var`, not `/var`) and
//! quoted, so a folder named `") (allow default` can't break out.

use std::ffi::{CStr, CString, c_char, c_int};
use std::path::{Path, PathBuf};

use super::Profile;

/// A path as a string in the profile's language: in quotes, with `\` and
/// `"` escaped.
fn quoted(path: &Path) -> String {
    string(&path.to_string_lossy())
}

fn string(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for c in text.chars() {
        if matches!(c, '\\' | '"') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    quoted
}

/// `text` escaped for a regular expression, so every character matches
/// only itself.
fn literal_regex(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\^$.|?*+()[]{}".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

fn subpath(path: &Path) -> String {
    format!("(subpath {})", quoted(path))
}

fn literal(path: &Path) -> String {
    format!("(literal {})", quoted(path))
}

/// The Seatbelt profile for `profile`, keeping the ssh and gpg agents'
/// sockets this process is given reachable (`kept`), the sockets the
/// person's programs listen on now where they are (`pinned`), and those in
/// its own folders unreachable (`theirs`); refused when those can't be
/// listed. With it, why the person's gpg-agent is out of reach, if it is
/// (`super::GpgProblem`).
pub(super) fn profile(profile: &Profile) -> Result<(String, Option<String>), String> {
    // gpg's settings with no other name a command could write them through
    // past the rule on their path (`gpg_fixed`); gpg's folder made where
    // missing, since that rule keeps a contained gpg from making it, but not
    // its settings files, which the rule keeps unmade. Linked, every path
    // they're reached through is kept as it is, and gpg-agent's sockets out
    // of reach.
    if let Some(why) = super::shared_name(&profile.user) {
        return Err(why);
    }
    let gpg = match super::gpg_homes_checked(&profile.user, true).and_then(|homes| super::gpg_settings_in(&homes, false)) {
        Ok(_) => None,
        Err(problem) if problem.shared => return Err(problem.why),
        Err(problem) => Some(problem.why),
    };
    for folder in ABOVE_DENIED {
        if std::fs::symlink_metadata(profile.user.join(folder)).is_err()
            && let Err(why) = super::folders_made(&profile.user, Path::new(folder), 0o700)
        {
            tracing::debug!(%why, "a folder above what commands can't write wasn't made");
        }
    }
    let listening = listening()?;
    let paths: Vec<PathBuf> = listening.iter().map(|socket| socket.path.clone()).collect();
    Ok((keeping(profile, &kept(profile, gpg.is_none()), &pinned(profile, &paths), &theirs(profile, &listening)), gpg))
}

/// The person's folders above what contained commands can't write
/// (`super::USER_FOLDERS`, `super::USER_FILES`) that tools make for
/// themselves: kept where they are (`ancestors`), a command can't make one,
/// so they're made where missing (`~/.config/flutter` needs `~/.config`).
const ABOVE_DENIED: [&str; 3] = [".config", ".local/share", ".ssh"];

/// gpg's settings files and the folders they're in, with every folder above
/// up to /, there or not yet, each `both` ways, as named and as they really
/// are (a gpg home linked from the home folder, or kept outside it), and
/// every link and file they're reached through (`super::gpg_hops`) with
/// its folders: none is written, made or linked, and no folder is moved,
/// replaced or made a link.
fn gpg_fixed(profile: &Profile) -> Vec<String> {
    let folders =
        |home: &Path| -> Vec<PathBuf> { home.ancestors().filter(|folder| !folder.as_os_str().is_empty()).map(Path::to_path_buf).collect() };
    super::gnupg_homes(&profile.user)
        .into_iter()
        .flat_map(|home| std::fs::canonicalize(&home).ok().into_iter().chain([home]))
        .flat_map(|home| folders(&home).into_iter().chain(super::GPG_SETTINGS.map(|name| home.join(name))))
        .chain(super::gpg_hops(&profile.user).into_iter().flat_map(|hop| folders(&hop)))
        .flat_map(|path| both(&path))
        .map(|path| literal(&path))
        .collect()
}

/// A listening unix socket: the path it was bound to, and whether the
/// process that holds it is in a sandbox (an agent's command), as far as
/// macOS says.
#[derive(Debug)]
struct Listening {
    path: PathBuf,
    contained: bool,
}

/// The sockets in `profile`'s own folders that a process outside any
/// sandbox listens on, each `both` ways: a server of the person's there (one
/// they started in a project, or one an agent's link led into it, a
/// container engine's folder made a link into its folder) runs what it's
/// asked outside, so it's denied after what the own folders allow.
fn theirs(profile: &Profile, listening: &[Listening]) -> Vec<PathBuf> {
    let own = own(profile);
    let mut theirs: Vec<PathBuf> = listening
        .iter()
        .filter(|socket| !socket.contained && socket.path.is_absolute())
        .filter(|socket| std::fs::canonicalize(&socket.path).is_ok_and(|real| own.iter().any(|folder| real.starts_with(folder))))
        .flat_map(|socket| both(&socket.path))
        .collect();
    theirs.sort();
    theirs.dedup();
    theirs
}

/// The person's sockets kept reachable: the ssh agent's, for git over ssh,
/// and gpg-agent's own, keyboxd's and dirmngr's, for signed commits, which
/// sign, keep the public keys and fetch them but run nothing (never
/// gpg-agent's browser, ssh or extra sockets).
/// Each is kept only while it's a socket itself or nothing yet (it can't
/// be made one then, `kept_fixed`), or, for the ssh agent, a link to one
/// (`~/.ssh/ssh_auth_sock`, which tmux reattaches through), which no
/// command can change either: a link anywhere else could name any socket
/// of the person's. gpg's only with `gpg`, while its settings are files of
/// their own.
fn kept(profile: &Profile, gpg: bool) -> Vec<PathBuf> {
    use std::os::unix::fs::FileTypeExt;
    let is_socket = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_socket());
    let absent_or_socket = |path: &PathBuf| std::fs::symlink_metadata(path).ok().is_none_or(|meta| meta.file_type().is_socket());
    let ssh_agent = std::env::var_os("SSH_AUTH_SOCK")
        .map(PathBuf::from)
        .filter(|path| absent_or_socket(path) || std::fs::canonicalize(path).is_ok_and(|socket| is_socket(&socket)));
    let gnupg = std::env::var_os("GNUPGHOME").map(PathBuf::from).unwrap_or_else(|| profile.user.join(".gnupg"));
    let gpg_sockets = ["S.gpg-agent", "S.keyboxd", "S.dirmngr"].map(|name| gnupg.join(name));
    ssh_agent.into_iter().chain(gpg_sockets.into_iter().filter(|_| gpg).filter(absent_or_socket)).collect()
}

/// The Seatbelt profile for `profile`, keeping `kept` reachable and
/// `pinned` where they are.
fn keeping(profile: &Profile, kept: &[PathBuf], pinned: &[PathBuf], theirs: &[PathBuf]) -> String {
    let home = &profile.home;
    let user = &profile.user;
    // Its own home's, a worker's on this computer and another Claktory's.
    // A folder with some of it spared (`Key::but`): the folder itself may be
    // looked at, never listed or written, since reaching what's spared looks
    // at each folder on the way (git resolving a repository's path).
    let all = super::keys(profile);
    let mut keys: Vec<String> = all
        .iter()
        .map(|key| match (key.folder, key.but.is_empty()) {
            (false, _) => literal(&key.path),
            (true, true) => subpath(&key.path),
            (true, false) => {
                let spared: String = key.but.iter().map(|spared| format!(" (require-not {})", subpath(spared))).collect();
                format!("(require-all {} (require-not {}){spared})", subpath(&key.path), literal(&key.path))
            }
        })
        .collect();
    let listed: Vec<String> = all.iter().filter(|key| key.folder && !key.but.is_empty()).map(|key| literal(&key.path)).collect();
    let listed =
        if listed.is_empty() { String::new() } else { format!("(deny file-read-data file-read-xattr file-write* {})\n", listed.join(" ")) };
    // The app's socket, and its own folder when it isn't in the home.
    let socket = &profile.app_socket;
    keys.push(literal(socket));
    let socket_folder = socket.parent().filter(|folder| *folder != home.as_path());
    if let Some(folder) = socket_folder {
        keys.push(subpath(folder));
    }
    // Another Claktory's socket, as its own.
    for other in &profile.others {
        keys.push(literal(&other.app_socket));
        if let Some(folder) = other.app_socket.parent().filter(|folder| *folder != other.home.as_path()) {
            keys.push(subpath(folder));
        }
    }
    let mut unwritable: Vec<String> = vec![
        // The home itself: renamed or removed, everything in it would go.
        literal(home),
        subpath(&home.join(super::PROGRAMS)),
        subpath(&home.join(super::RELEASES)),
    ];
    // Each of these, and every name next to it that starts so (the temp
    // name factoryd writes it through, a journal, a rename onto it), so
    // nothing planted there is written through.
    let starting = |path: &Path| format!("(regex {})", string(&format!("^{}", literal_regex(&path.to_string_lossy()))));
    unwritable.extend(super::READ_ONLY_FILES.iter().map(|file| starting(&home.join(file))));
    if !profile.write_config {
        // config.json, unless its agent is an admin (G8).
        unwritable.push(starting(&home.join("config.json")));
    }
    // Another Claktory's home, and a worker's on this computer: nothing in
    // it, and not itself.
    unwritable.extend(profile.others.iter().map(|other| subpath(&other.home)));
    unwritable.extend(profile.workers.iter().map(|worker| subpath(worker)));
    unwritable.extend(super::USER_FOLDERS.iter().map(|folder| subpath(&user.join(folder))));
    unwritable.extend(super::USER_FILES.iter().map(|file| literal(&user.join(file))));
    // And as they're reached, where linked: each link met and where it
    // leads, both ways, since Seatbelt matches where a path really leads.
    for (path, folder) in super::person_paths(user).into_iter().chain(super::program_places(user)) {
        unwritable.extend(both(&path).iter().map(|path| if folder { subpath(path) } else { literal(path) }));
    }
    // Every folder above a denied path, up to /, itself: renamed, a denied path would move out from under its rule
    // (`mv ~/Library ~/L2`, write ~/L2/LaunchAgents, move it back). Only the
    // folder: what's in it stays writable.
    unwritable.extend(ancestors(profile).iter().map(|folder| literal(folder)));
    let mut sockets: String = std::iter::once(socket)
        .chain(profile.others.iter().map(|other| &other.app_socket))
        .map(|socket| {
            let socket = quoted(socket);
            format!(
                "(deny network-outbound (remote unix-socket (path-literal {socket})))\n(deny network-bind (local unix-socket (path-literal {socket})))\n"
            )
        })
        .collect();
    for path in theirs {
        sockets.push_str(&format!("(deny network-outbound (remote unix-socket (path-literal {})))\n", quoted(path)));
    }
    let engines = engines(profile).join(" ");
    let reachable = reachable(profile, kept).join(" ");
    let not_own: String = own(profile).iter().map(|folder| format!(" (require-not {})", subpath(folder))).collect();
    let own_binds: Vec<String> = own(profile).iter().map(|folder| format!("(local unix-socket {})", subpath(folder))).collect();
    let own_binds = if own_binds.is_empty() { String::new() } else { format!("(allow network-bind {})\n", own_binds.join(" ")) };
    let mut lookup: Vec<PathBuf> = super::lookup_folders(profile).iter().flat_map(|folder| both(folder)).collect();
    lookup.sort();
    lookup.dedup();
    let lookup: Vec<String> = lookup.iter().map(|folder| subpath(folder)).collect();
    let kept_fixed = kept_fixed(kept);
    let kept_fixed = if kept_fixed.is_empty() { String::new() } else { format!("(deny file-write* {})\n", kept_fixed.join(" ")) };
    let gpg_fixed = format!("(deny file-write* file-link {})\n", gpg_fixed(profile).join(" "));
    let pinned: Vec<String> = pinned.iter().map(|path| literal(path)).collect();
    let pinned = if pinned.is_empty() { String::new() } else { format!("(deny file-write-unlink {})\n", pinned.join(" ")) };
    let own_records: String = profile.agent_folder.iter().map(|folder| format!(" (require-not {})", subpath(folder))).collect();
    let records = format!("(require-all {}{own_records}) {}", subpath(&home.join(super::AGENTS)), subpath(&home.join(super::CHATS)));
    let home_kept: String = super::home_kept(profile)
        .iter()
        .map(|(path, whole_name)| format!(" (require-not {})", if *whole_name { starting(path) } else { subpath(path) }))
        .collect();
    let home_only = format!("(require-all {}{home_kept})", subpath(home));
    let no_links: String = profile
        .agent_folder
        .iter()
        .map(|folder| {
            format!(
                "(deny file-link (subpath {0}))\n(deny file-write-create (require-all (vnode-type SYMLINK) (subpath {0})))\n",
                quoted(folder)
            )
        })
        .collect();
    format!(
        "(version 1)
(allow default)
; 1. Claktory's keys.
(deny file-read* file-write* {keys})
{listed}; What it may read but not write, and what runs later, nor a hard link to
; one that Claktory or the person could write through.
(deny file-link file-write* {unwritable})
; Other agents' records and the chats, nor a hard link to one.
(deny file-link file-write* {records})
; Nothing else in Claktory's home but its own places there (its agent's
; folder, its checkouts, the workspace): what Claktory runs and keeps.
(deny file-link file-write* {home_only})
; No link in its agent's folder, hard or symbolic, that Claktory would
; write through.
{no_links}; Sockets: the person's servers (tmux, ssh's ControlMaster, an editor's, a
; database's) run what they're asked outside, so only the system's, the ssh
; and gpg agents' and those in the command's own folders are reached.
(deny network-outbound (remote unix-socket))
(allow network-outbound {reachable})
; Nor is a socket of the person's given a path it may reach: no hard link
; to a socket, none moved or removed outside its own folders, the ssh and
; gpg agents' sockets and their folders left where they are, and so are the
; folders the person's servers listen in.
(deny file-link (vnode-type SOCKET))
(deny file-write-unlink (require-all (vnode-type SOCKET){not_own}))
; Its own sockets only in its own folders, and no link made where the
; person's programs look for their servers, which could lead one to a
; server of the command's.
(deny network-bind (local unix-socket))
{own_binds}(deny file-write-create (require-all (vnode-type SOCKET){not_own}))
(deny file-write-create (require-all (vnode-type SYMLINK) (require-any {lookup}){not_own}))
{kept_fixed}{pinned}; Nor gpg's settings, which name programs gpg-agent runs as the person.
{gpg_fixed}; Never the app's socket, nor container engines', which run outside it and
; could mount the home, nor a server of the person's, even in its own
; folders: later rules win.
{sockets}(deny network-outbound {engines})
(deny mach-lookup (global-name-prefix \"com.apple.container.\"))
; 2. The clipboard.
(deny mach-lookup (global-name \"com.apple.pasteboard.1\"))
; 3. What runs later, elsewhere or as the person.
(deny job-creation)
(deny process-exec (literal \"/usr/bin/crontab\") (literal \"/usr/bin/at\") (literal \"/usr/bin/batch\") (literal \"/bin/launchctl\") (literal \"/usr/bin/osascript\"))
(deny appleevent-send)
(deny lsopen)
(deny mach-lookup (global-name \"com.apple.coreservices.launchservicesd\") (global-name-prefix \"com.apple.lsd.\"))
; But reading its database of file types, which opens nothing (Xcode finds
; a folder's project, workspace or package through it).
(allow mach-lookup (global-name \"com.apple.lsd.mapdb\"))
{browser}",
        keys = keys.join(" "),
        unwritable = unwritable.join(" "),
        lookup = lookup.join(" "),
        browser = profile.browser.as_deref().map(crate::browser_host::confine::rules).unwrap_or_default(),
    )
}

/// The sockets a command may connect to: the system's it needs (names and
/// logs), `kept`, and any in the folders it works in or its own temporary
/// folder, where those it makes are, each `both` ways.
fn reachable(profile: &Profile, kept: &[PathBuf]) -> Vec<String> {
    let system = ["/private/var/run/mDNSResponder", "/private/var/run/syslog", "/private/var/run/asl_input"].map(PathBuf::from);
    let literals =
        system.iter().chain(kept).flat_map(|path| both(path)).map(|path| format!("(remote unix-socket (path-literal {}))", quoted(&path)));
    let own = own(profile).into_iter().map(|folder| format!("(remote unix-socket {})", subpath(&folder)));
    literals.chain(own).collect()
}

/// Both ways of naming `path`: as a program names it (/var/run/…, /tmp/…)
/// and in /private, and as it really is, there or not yet: the real path of
/// the nearest folder above it that's there, with the rest after it, which
/// is what Seatbelt matches a rule on.
fn both(path: &Path) -> Vec<PathBuf> {
    let mut paths = vec![path.to_path_buf()];
    let mut add = |path: PathBuf| {
        if !paths.contains(&path) {
            paths.push(path);
        }
    };
    if let Some(other) = other_name(path) {
        add(other);
    }
    add(super::real(path));
    paths
}

/// `path` in /private named as a program names it, or the other way.
fn other_name(path: &Path) -> Option<PathBuf> {
    let private = |short: &Path| ["var", "tmp", "etc"].iter().any(|top| short.starts_with(top));
    match path.strip_prefix("/private") {
        Ok(short) => private(short).then(|| Path::new("/").join(short)),
        Err(_) => path.strip_prefix("/").ok().filter(|short| private(short)).map(|short| Path::new("/private").join(short)),
    }
}

/// The folders a command's own sockets are in: those it works in and its
/// own temporary folder.
fn own(profile: &Profile) -> Vec<PathBuf> {
    profile.folders.iter().chain(&profile.own_temp).flat_map(|folder| both(folder)).collect()
}

/// The sockets of `kept`, there or not yet, and the folders they're in,
/// themselves (not what's in them): nothing replaces or plants one (a link
/// to another socket of the person's), nor moves its folder.
fn kept_fixed(kept: &[PathBuf]) -> Vec<String> {
    kept.iter()
        .flat_map(|socket| both(socket).into_iter().chain(socket.parent().map(both).unwrap_or_default()))
        .map(|path| literal(&path))
        .collect()
}

/// What can't be moved or removed, each with the folders of the person's
/// above it up to their home (one the system owns can't be renamed by them
/// anyway): the sockets of `listening` outside `profile`'s own folders,
/// whose folder, renamed, would take one to a path a command may reach
/// (`mv /tmp/tmux-501 site/t`); and those own folders themselves, unless
/// they're `movable`, which, swapped for a link, would make that path
/// (`mv site site2 && ln -s /tmp site`).
fn pinned(profile: &Profile, listening: &[PathBuf]) -> Vec<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: getuid only reads this process's id.
    let uid = unsafe { libc::getuid() };
    let own = own(profile);
    let sockets = listening
        .iter()
        .filter(|socket| socket.is_absolute())
        .filter_map(|socket| std::fs::canonicalize(socket).ok())
        .filter(|socket| !own.iter().any(|folder| socket.starts_with(folder)));
    let folders = profile
        .folders
        .iter()
        .chain(&profile.own_trees)
        .filter(|_| !profile.movable)
        .chain(profile.agent_folder.iter().chain(&profile.workspace))
        .flat_map(|folder| both(folder));
    let mut pinned = Vec::new();
    for path in sockets.chain(folders) {
        let above = path
            .ancestors()
            .skip(1)
            .take_while(|folder| *folder != profile.user && std::fs::symlink_metadata(folder).is_ok_and(|meta| meta.uid() == uid));
        let above: Vec<PathBuf> = above.map(Path::to_path_buf).collect();
        pinned.push(path);
        pinned.extend(above);
    }
    pinned.sort();
    pinned.dedup();
    pinned
}

/// Why the sockets this user's programs listen on can't be listed, if
/// they can't (`listening`).
pub(super) fn listing_refused() -> Option<String> {
    listening().err()
}

/// The paths the listening unix sockets of this user's processes were
/// bound to, from the kernel's list of each process's descriptors (`all`),
/// checked on one this process listens on meanwhile: a list without it was
/// misread (a macOS that lays out what it says differently).
fn listening() -> Result<Vec<Listening>, String> {
    let canary = std::env::temp_dir().join(format!("claktory-listing-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&canary);
    let listener = std::os::unix::net::UnixListener::bind(&canary)
        .map_err(|error| format!("it can't check which of your programs listen for commands ({error})"));
    let all = listener.and_then(|_listener| all());
    let _ = std::fs::remove_file(&canary);
    let mut all = all?;
    let before = all.len();
    all.retain(|socket| socket.path != canary);
    if all.len() == before {
        return Err("this version of macOS doesn't let it check which of your programs listen for commands".to_owned());
    }
    Ok(all)
}

/// `listening`, unchecked. What can't be read of a process that ended, is
/// ending or became someone else's (a set-user-id program it started)
/// since it was listed is passed; one that can't be read for a moment (as
/// it starts, say) is tried again; a process whose descriptors still can't
/// be listed refuses, but one the kernel still times out on, as it does
/// on Xcode's own helpers while they start held for a debugger, before
/// they've listened on anything. A descriptor of its that still can't be
/// read is passed too: the kernel has kept one of those helpers' sockets
/// from being read for seconds, and a server's listening socket is always
/// read.
fn all() -> Result<Vec<Listening>, String> {
    let failed = |what: &str| format!("it can't check which of your programs listen for commands ({what})");
    // SAFETY: getuid only reads this process's id.
    let uid = unsafe { libc::getuid() };
    // SAFETY: a null buffer only asks how many there are.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    let mut pids = vec![0 as c_int; usize::try_from(count).map_err(|_| failed("processes"))? + 64];
    let bytes = c_int::try_from(pids.len() * size_of::<c_int>()).map_err(|_| failed("processes"))?;
    // SAFETY: `pids` holds `bytes` bytes.
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast::<std::ffi::c_void>(), bytes) };
    pids.truncate(usize::try_from(count).map_err(|_| failed("processes"))?);
    let mut paths = Vec::new();
    for pid in pids {
        let mut tries = 0;
        while let Some(name) = ours(pid, uid) {
            match sockets_of(pid) {
                Ok((found, unread)) if unread.is_empty() || tries >= 10 => {
                    if let Some(error) = unread.first() {
                        tracing::warn!(pid, process = %name, %error, unread = unread.len(), "a process's sockets couldn't all be read: passed");
                    }
                    let contained = contained(pid);
                    paths.extend(found.into_iter().map(|path| Listening { path, contained }));
                    break;
                }
                Ok(_) => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(error) if matches!(error.raw_os_error(), Some(libc::ESRCH | libc::EBADF)) => break,
                Err(_) if tries < 10 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(error) if error.raw_os_error() == Some(libc::ETIMEDOUT) => {
                    tracing::warn!(pid, process = %name, %error, "a process's descriptors couldn't be listed: passed");
                    break;
                }
                Err(error) => return Err(failed(&format!("process {pid}, {name}: {error}"))),
            }
        }
    }
    Ok(paths)
}

/// Whether this process is in a sandbox, as far as macOS says.
pub(super) fn this_process_contained() -> bool {
    // SAFETY: getpid only reads this process's id.
    contained(unsafe { libc::getpid() })
}

/// Whether process `pid` is in a sandbox; not when macOS can't say, so
/// its sockets are denied rather than reached.
fn contained(pid: c_int) -> bool {
    unsafe extern "C" {
        fn sandbox_check(pid: libc::pid_t, operation: *const std::ffi::c_char, kind: c_int, ...) -> c_int;
    }
    const SANDBOX_FILTER_NONE: c_int = 0;
    // SAFETY: a null operation with no filter asks only whether `pid` is sandboxed.
    unsafe { sandbox_check(pid, std::ptr::null(), SANDBOX_FILTER_NONE) == 1 }
}

/// Process `pid`'s name, if it's `uid`'s and not ending.
fn ours(pid: c_int, uid: libc::uid_t) -> Option<String> {
    const PROC_FLAG_INEXIT: u32 = 4;
    // SAFETY: zeroed is a valid proc_bsdinfo, which proc_pidinfo fills.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = c_int::try_from(size_of::<libc::proc_bsdinfo>()).expect("a small struct");
    // SAFETY: `info` holds `size` bytes.
    let read = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast::<std::ffi::c_void>(), size) } == size;
    if !read || info.pbi_uid != uid || info.pbi_flags & PROC_FLAG_INEXIT != 0 {
        return None;
    }
    let name: Vec<u8> = info.pbi_comm.iter().take_while(|byte| **byte != 0).map(|byte| *byte as u8).collect();
    Some(String::from_utf8_lossy(&name).into_owned())
}

/// The paths process `pid`'s listening unix sockets were bound to, and why
/// each socket of its that couldn't be read wasn't.
fn sockets_of(pid: c_int) -> std::io::Result<(Vec<PathBuf>, Vec<std::io::Error>)> {
    use std::ffi::c_void;
    use std::os::unix::ffi::OsStrExt;
    // <sys/proc_info.h>: PROC_PIDFDSOCKETINFO, sizeof(struct
    // socket_fdinfo), and where in it soi_family, soi_options and
    // unsi_addr's sun_path are.
    const PROC_PIDFDSOCKETINFO: c_int = 3;
    const SOCKET_FDINFO: usize = 792;
    const FAMILY: usize = 184;
    const OPTIONS: usize = 188;
    const PATH: usize = 282;
    // SAFETY: a null buffer only asks how much room the list needs.
    let room = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if room <= 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut fds =
        vec![libc::proc_fdinfo { proc_fd: 0, proc_fdtype: 0 }; usize::try_from(room).unwrap_or(0) / size_of::<libc::proc_fdinfo>() + 16];
    let bytes = c_int::try_from(fds.len() * size_of::<libc::proc_fdinfo>()).map_err(std::io::Error::other)?;
    // SAFETY: `fds` holds `bytes` bytes.
    let filled = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, fds.as_mut_ptr().cast::<c_void>(), bytes) };
    if filled <= 0 {
        return Err(std::io::Error::last_os_error());
    }
    fds.truncate(usize::try_from(filled).unwrap_or(0) / size_of::<libc::proc_fdinfo>());
    let (mut paths, mut unread) = (Vec::new(), Vec::new());
    for fd in fds.iter().filter(|fd| fd.proc_fdtype == libc::PROX_FDTYPE_SOCKET as u32) {
        let mut socket = [0_u8; 1024];
        // SAFETY: `socket` holds 1024 bytes, more than a socket_fdinfo.
        let got = unsafe { libc::proc_pidfdinfo(pid, fd.proc_fd, PROC_PIDFDSOCKETINFO, socket.as_mut_ptr().cast::<c_void>(), 1024) };
        if usize::try_from(got).unwrap_or(0) < SOCKET_FDINFO {
            let error = std::io::Error::last_os_error();
            // That descriptor closed meanwhile.
            if error.raw_os_error() != Some(libc::EBADF) {
                unread.push(error);
            }
            continue;
        }
        let family = i32::from_ne_bytes(socket[FAMILY..FAMILY + 4].try_into().expect("four bytes"));
        let options = i16::from_ne_bytes(socket[OPTIONS..OPTIONS + 2].try_into().expect("two bytes"));
        if family != libc::AF_UNIX || i32::from(options) & libc::SO_ACCEPTCONN == 0 {
            continue;
        }
        let path = &socket[PATH..PATH + 104];
        let path = &path[..path.iter().position(|byte| *byte == 0).unwrap_or(path.len())];
        if !path.is_empty() {
            paths.push(PathBuf::from(std::ffi::OsStr::from_bytes(path)));
        }
    }
    Ok((paths, unread))
}

/// The container engines' sockets, each as a remote unix-socket address.
fn engines(profile: &Profile) -> Vec<String> {
    let folders = super::ENGINE_FOLDERS
        .iter()
        .map(|folder| profile.user.join(folder))
        .chain(profile.temp.iter().map(|temp| temp.join(super::ENGINE_TEMP_FOLDER)));
    let mut filters: Vec<String> = folders.map(|folder| format!("(remote unix-socket {})", subpath(&folder))).collect();
    filters.extend(super::ENGINE_SOCKETS.iter().map(|socket| format!("(remote unix-socket (path-literal {}))", quoted(Path::new(socket)))));
    filters
}

/// The folders above every path the profile denies, each once.
fn ancestors(profile: &Profile) -> std::collections::BTreeSet<std::path::PathBuf> {
    let (home, user) = (&profile.home, &profile.user);
    let mut denied: Vec<std::path::PathBuf> =
        vec![home.clone(), profile.app_socket.clone(), home.join(super::PROGRAMS), home.join(super::RELEASES), home.join("config.json")];
    denied.extend(super::keys(profile).into_iter().map(|key| key.path));
    denied.extend(super::READ_ONLY_FILES.iter().map(|name| home.join(name)));
    denied.extend(profile.workers.iter().cloned());
    denied.extend(super::USER_FOLDERS.iter().chain(&super::USER_FILES).map(|name| user.join(name)));
    denied.extend(profile.others.iter().flat_map(|other| [other.home.clone(), other.app_socket.clone()]));
    denied.extend(super::person_paths(user).into_iter().chain(super::program_places(user)).flat_map(|(path, _)| both(&path)));
    denied.iter().flat_map(|path| path.ancestors().skip(1)).filter(|folder| !folder.as_os_str().is_empty()).map(Path::to_path_buf).collect()
}

unsafe extern "C" {
    fn sandbox_init(profile: *const c_char, flags: u64, errorbuf: *mut *mut c_char) -> c_int;
    fn sandbox_free_error(errorbuf: *mut c_char);
}

/// Applies `profile` to this process, for good.
pub(super) fn apply(profile: &str) -> Result<(), String> {
    let profile = CString::new(profile).map_err(|_| "its profile holds a NUL".to_owned())?;
    let mut error: *mut c_char = std::ptr::null_mut();
    // SAFETY: a NUL-terminated profile; flags 0 means it's the profile's
    // text; the error, if any, is read and freed here.
    let result = unsafe { sandbox_init(profile.as_ptr(), 0, &raw mut error) };
    if result == 0 {
        return Ok(());
    }
    let why = if error.is_null() {
        "the sandbox wasn't applied".to_owned()
    } else {
        // SAFETY: sandbox_init set it to a NUL-terminated message.
        let why = unsafe { CStr::from_ptr(error) }.to_string_lossy().into_owned();
        // SAFETY: freed once, as sandbox_init's documentation says.
        unsafe { sandbox_free_error(error) };
        why
    };
    Err(format!("the sandbox wasn't applied: {why}"))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// The profile for `profile`, keeping and pinning nothing.
    fn plain(profile: &Profile) -> String {
        keeping(profile, &[], &[], &[])
    }

    fn sample() -> Profile {
        Profile {
            home: PathBuf::from("/Users/ana/.factory"),
            user: PathBuf::from("/Users/ana"),
            app_socket: PathBuf::from("/Users/ana/.factory/app.sock"),
            write_config: false,
            folders: vec![PathBuf::from("/Users/ana/site")],
            browser: None,
            others: Vec::new(),
            temp: Some(PathBuf::from("/private/var/folders/x/T")),
            held: None,
            own_temp: None,
            movable: false,
            agent_folder: Some(PathBuf::from("/Users/ana/.factory/agents/ana")),
            own_trees: Some(PathBuf::from("/Users/ana/.factory/trees/ana")),
            workspace: Some(PathBuf::from("/Users/ana/.factory/workspace")),
            docker: None,
            worker: false,
            workers: Vec::new(),
        }
    }

    /// Every rule of a full profile is one Seatbelt reads: compiled without
    /// being applied, which works where this test itself runs sandboxed.
    #[test]
    fn seatbelt_reads_the_whole_profile() {
        #[link(name = "sandbox")]
        unsafe extern "C" {
            fn sandbox_create_params() -> *mut std::ffi::c_void;
            fn sandbox_compile_string(
                profile: *const c_char,
                params: *mut std::ffi::c_void,
                error: *mut *mut c_char,
            ) -> *mut std::ffi::c_void;
        }
        let full = Profile {
            own_temp: Some(PathBuf::from("/private/var/folders/x/T/claktory/ana")),
            browser: Some(PathBuf::from("/Users/ana/Library/Application Support/Claktory/browser")),
            others: vec![super::super::Other {
                home: PathBuf::from("/Users/ana/.factory-dev"),
                app_socket: PathBuf::from("/Users/ana/.factory-dev/app.sock"),
            }],
            workers: vec![PathBuf::from("/Users/ana/.claktory-worker")],
            ..sample()
        };
        let worker = PathBuf::from("/Users/ana/.claktory-worker");
        let placed = Profile {
            home: worker.clone(),
            app_socket: worker.join("app.sock"),
            folders: vec![worker.join("projects/site"), worker.join("repos/site-3c4d.git")],
            agent_folder: Some(worker.join("agents/mei")),
            own_trees: Some(worker.join("trees/mei")),
            workspace: Some(worker.join("workspace")),
            others: vec![super::super::Other {
                home: PathBuf::from("/Users/ana/.factory"),
                app_socket: PathBuf::from("/Users/ana/.factory/app.sock"),
            }],
            worker: true,
            ..sample()
        };
        for profile in [&full, &placed] {
            let text = keeping(
                profile,
                &[PathBuf::from("/private/tmp/ssh-agent.sock")],
                &[PathBuf::from("/private/tmp/tmux-501")],
                &[PathBuf::from("/Users/ana/site/db.sock")],
            );
            let profile = CString::new(text.clone()).expect("no NUL");
            let mut error: *mut c_char = std::ptr::null_mut();
            // SAFETY: a NUL-terminated profile; compiling applies nothing, and
            // the error, if any, is a C string libsandbox made.
            let compiled = unsafe { sandbox_compile_string(profile.as_ptr(), sandbox_create_params(), &raw mut error) };
            let why = if error.is_null() {
                String::new()
            } else {
                // SAFETY: as above.
                unsafe { CStr::from_ptr(error) }.to_string_lossy().into_owned()
            };
            assert!(!compiled.is_null(), "{why}\n{text}");
        }
    }

    /// A placed agent's commands on a worker never read its key, where its
    /// home is, or a repository but its own checkouts'.
    #[test]
    fn a_workers_keys_are_read_by_none_of_its_agents_commands() {
        let worker = PathBuf::from("/Users/ana/.claktory-worker");
        let placed = Profile {
            home: worker.clone(),
            app_socket: worker.join("app.sock"),
            folders: vec![worker.join("repos/site-3c4d.git")],
            agent_folder: Some(worker.join("agents/mei")),
            worker: true,
            ..sample()
        };
        let text = plain(&placed);
        let keys = text.lines().find(|line| line.starts_with("(deny file-read* file-write* ")).expect("the keys");
        assert!(keys.contains(r#"(literal "/Users/ana/.claktory-worker/key")"#), "{keys}");
        assert!(keys.contains(r#"(literal "/Users/ana/.claktory-worker/home.json")"#), "{keys}");
        assert!(
            keys.contains(r#"(require-all (subpath "/Users/ana/.claktory-worker/repos") (require-not (literal "/Users/ana/.claktory-worker/repos")) (require-not (subpath "/Users/ana/.claktory-worker/repos/site-3c4d.git")))"#),
            "{keys}"
        );
        // The folder itself: looked at on the way to its own repository,
        // never listed or written.
        let listed: Vec<&str> = text.lines().filter(|line| line.contains(r#"(literal "/Users/ana/.claktory-worker/repos")"#)).collect();
        assert_eq!(
            listed[1..],
            [r#"(deny file-read-data file-read-xattr file-write* (literal "/Users/ana/.claktory-worker/repos"))"#],
            "{text}"
        );
        assert!(!keys.contains(r#""/Users/ana/.claktory-worker/vault""#), "{keys}");
        let home = plain(&Profile { workers: vec![worker.clone()], ..sample() });
        let keys = home.lines().find(|line| line.starts_with("(deny file-read* file-write* ")).expect("the keys");
        assert!(
            keys.contains(r#"(literal "/Users/ana/.claktory-worker/key")"#)
                && keys.contains(r#"(subpath "/Users/ana/.claktory-worker/repos")"#),
            "{keys}"
        );
    }

    #[test]
    fn every_path_is_quoted_so_a_folder_name_cant_break_out() {
        let mut odd = sample();
        odd.home = PathBuf::from("/Users/ana/x\") (allow default) (\"y\\");
        let text = plain(&odd);
        assert!(text.contains(r#"(subpath "/Users/ana/x\") (allow default) (\"y\\/remote")"#), "{text}");
        assert_eq!(text.matches("\n(allow default)\n").count(), 1, "{text}");
    }

    #[test]
    fn the_persons_own_claktory_is_kept_as_this_ones_home_and_never_written() {
        let theirs = PathBuf::from("/Users/ana/.factory");
        let dev = Profile {
            home: PathBuf::from("/Users/ana/.factory-dev"),
            app_socket: PathBuf::from("/Users/ana/.factory-dev/app.sock"),
            others: vec![super::super::Other { home: theirs.clone(), app_socket: theirs.join("app.sock") }],
            ..sample()
        };
        let text = plain(&dev);
        assert!(
            text.contains(r#"(subpath "/Users/ana/.factory/remote")"#) && text.contains(r#"(literal "/Users/ana/.factory/auth.json")"#),
            "{text}"
        );
        assert!(text.contains(r#"(deny network-outbound (remote unix-socket (path-literal "/Users/ana/.factory/app.sock")))"#), "{text}");
        let unwritable = text.lines().find(|line| line.starts_with("(deny file-link file-write* ")).expect("the write denials");
        assert!(unwritable.contains(r#"(subpath "/Users/ana/.factory")"#), "{unwritable}");
    }

    #[test]
    fn config_json_is_unwritable_unless_its_agent_is_an_admin() {
        let denied = plain(&sample());
        assert!(denied.contains(r#"(regex "^/Users/ana/\\.factory/config\\.json")"#), "{denied}");
        let admin = plain(&Profile { write_config: true, ..sample() });
        let unwritable = admin.lines().find(|line| line.starts_with("(deny file-link file-write* ")).expect("the write denials");
        assert!(!unwritable.contains("config\\\\.json"), "{unwritable}");
        assert!(admin.contains(r#"(require-not (regex "^/Users/ana/\\.factory/config\\.json"))"#), "{admin}");
    }

    #[test]
    fn the_keys_the_socket_and_what_runs_later_are_denied() {
        let text = plain(&sample());
        for denied in [
            r#"(subpath "/Users/ana/.factory/remote")"#,
            r#"(subpath "/Users/ana/.factory/vault")"#,
            r#"(subpath "/Users/ana/.factory/account")"#,
            r#"(subpath "/Users/ana/.factory/pipes")"#,
            r#"(literal "/Users/ana/.factory/auth.json")"#,
            r#"(literal "/Users/ana/.factory/app.sock")"#,
            r#"(path-literal "/Users/ana/.factory/app.sock")"#,
            r#"(regex "^/Users/ana/\\.factory/factory\\.db")"#,
            r#"(regex "^/Users/ana/\\.factory/tool-token")"#,
            r#"(subpath "/Users/ana/.factory/bin")"#,
            r#"(subpath "/Users/ana/Library/LaunchAgents")"#,
            r#"(literal "/Users/ana/.zshrc")"#,
            r#"(subpath "/Users/ana/Applications/Factory.app")"#,
            "(deny job-creation)",
            "(deny lsopen)",
        ] {
            assert!(text.contains(denied), "{denied} in {text}");
        }
        // A socket in the temp folder: its folder too.
        let elsewhere = plain(&Profile { app_socket: PathBuf::from("/private/var/folders/x/T/claktory-ab12/app.sock"), ..sample() });
        assert!(elsewhere.contains(r#"(subpath "/private/var/folders/x/T/claktory-ab12")"#), "{elsewhere}");
    }

    #[test]
    fn container_engines_sockets_are_denied() {
        let text = plain(&sample());
        for denied in [
            r#"(remote unix-socket (subpath "/Users/ana/.docker/run"))"#,
            r#"(remote unix-socket (subpath "/Users/ana/Library/Containers/com.docker.docker/Data"))"#,
            r#"(remote unix-socket (subpath "/Users/ana/.colima"))"#,
            r#"(remote unix-socket (subpath "/Users/ana/.lima"))"#,
            r#"(remote unix-socket (subpath "/Users/ana/.orbstack/run"))"#,
            r#"(remote unix-socket (subpath "/Users/ana/.rd"))"#,
            r#"(remote unix-socket (subpath "/Users/ana/.local/share/containers/podman/machine"))"#,
            r#"(remote unix-socket (subpath "/private/var/folders/x/T/podman"))"#,
            r#"(remote unix-socket (path-literal "/var/run/docker.sock"))"#,
            r#"(remote unix-socket (path-literal "/private/var/run/docker.sock"))"#,
            r#"(deny mach-lookup (global-name-prefix "com.apple.container."))"#,
        ] {
            assert!(text.contains(denied), "{denied} in {text}");
        }
    }

    /// A socket listening where each engine keeps one, under a home of the
    /// test's: a contained command can't connect to it, while one elsewhere
    /// it can. In /tmp, since a socket's path is at most 104 bytes.
    #[test]
    fn seatbelt_keeps_commands_off_container_engines() {
        let dir = PathBuf::from(format!("/tmp/cse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let dir = std::fs::canonicalize(&dir).expect("real");
        let (user, temp) = (dir.join("u"), dir.join("t"));
        let engines = [
            user.join(".docker/run/docker.sock"),
            user.join("Library/Containers/com.docker.docker/Data/docker.sock"),
            user.join(".orbstack/run/docker.sock"),
            user.join(".colima/default/docker.sock"),
            user.join(".lima/rd/sock/rd.sock"),
            user.join(".rd/docker.sock"),
            user.join(".local/share/containers/podman/machine/qemu/podman.sock"),
            temp.join("podman/podman-machine-default-api.sock"),
        ];
        let elsewhere = dir.join("site/mine.sock");
        let mut listening = Vec::new();
        for socket in engines.iter().chain([&elsewhere]) {
            std::fs::create_dir_all(socket.parent().expect("folder")).expect("folders");
            listening.push(std::os::unix::net::UnixListener::bind(socket).expect("listen"));
        }
        let made = Profile {
            home: dir.join("home"),
            user: user.clone(),
            app_socket: dir.join("home/app.sock"),
            folders: vec![dir.join("site")],
            temp: Some(temp),
            ..sample()
        };
        let connects = |socket: &Path| {
            std::process::Command::new("/usr/bin/sandbox-exec")
                .args([
                    "-p",
                    &plain(&made),
                    "/usr/bin/perl",
                    "-MIO::Socket::UNIX",
                    "-e",
                    "IO::Socket::UNIX->new(Peer => $ARGV[0]) or exit 1",
                ])
                .arg(socket)
                .status()
                .expect("sandbox-exec")
                .success()
        };
        assert!(connects(&elsewhere), "couldn't connect to its own socket");
        for socket in &engines {
            assert!(!connects(socket), "connected to {}", socket.display());
        }
        drop(listening);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_systems_the_agents_and_its_own_sockets_are_reachable() {
        let own = Profile { own_temp: Some(PathBuf::from("/private/var/folders/x/T/claktory/ana")), ..sample() };
        let text = keeping(&own, &[PathBuf::from("/private/tmp/com.apple.launchd.ab/Listeners")], &[], &[]);
        let all = text.find("(deny network-outbound (remote unix-socket))").expect("every socket denied");
        let allowed = text.find("(allow network-outbound ").expect("some allowed");
        let engines =
            text.find(r#"(deny network-outbound (remote unix-socket (path-literal "/Users/ana/.factory/app.sock")))"#).expect("the app's");
        assert!(all < allowed && allowed < engines, "the app's and the engines' win over what's allowed: {text}");
        for reachable in [
            r#"(remote unix-socket (path-literal "/private/var/run/mDNSResponder"))"#,
            r#"(remote unix-socket (path-literal "/var/run/mDNSResponder"))"#,
            r#"(remote unix-socket (path-literal "/private/tmp/com.apple.launchd.ab/Listeners"))"#,
            r#"(remote unix-socket (path-literal "/tmp/com.apple.launchd.ab/Listeners"))"#,
            r#"(remote unix-socket (subpath "/Users/ana/site"))"#,
            r#"(remote unix-socket (subpath "/private/var/folders/x/T/claktory/ana"))"#,
        ] {
            assert!(text.contains(reachable), "{reachable} in {text}");
        }
        assert!(!text.contains(r#"(subpath "/private/var/folders/x/T")"#), "the person's own temporary folder: {text}");
    }

    #[test]
    fn gpgs_settings_are_never_written_there_or_not() {
        let text = plain(&sample());
        let fixed = text.lines().find(|line| line.starts_with("(deny file-write* file-link ")).expect("gpg's settings fixed");
        for name in super::super::GPG_SETTINGS {
            assert!(fixed.contains(&format!("(literal \"/Users/ana/.gnupg/{name}\")")), "{name} in {fixed}");
        }
        assert!(fixed.contains(r#"(literal "/Users/ana/.gnupg")"#), "its folder in {fixed}");
    }

    #[test]
    fn a_linked_gpg_home_is_kept_where_it_really_is_and_a_linked_setting_refuses() {
        let dir = std::fs::canonicalize(std::env::temp_dir()).expect("temp").join(format!("claktory-gpg-linked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (user, real) = (dir.join("u"), dir.join("u/dotfiles/gnupg"));
        std::fs::create_dir_all(&real).expect("folders");
        std::os::unix::fs::symlink(&real, user.join(".gnupg")).expect("a linked gpg home");
        let made = Profile { user: user.clone(), ..sample() };
        let text = plain(&made);
        let fixed = text.lines().find(|line| line.starts_with("(deny file-write* file-link ")).expect("gpg's settings fixed");
        for path in [user.join("dotfiles"), real.clone(), real.join("gpg-agent.conf"), real.join("scd-event")] {
            assert!(fixed.contains(&literal(&path)), "{} in {fixed}", path.display());
        }
        assert!(super::super::gpg_settings(&user, false).is_ok(), "a gpg home linked from the home folder");
        std::os::unix::fs::symlink(dir.join("nowhere.conf"), real.join("gpg-agent.conf")).expect("a link to nothing yet");
        assert!(super::super::gpg_settings(&user, false).is_err(), "a linked setting refuses");
        std::fs::remove_dir_all(&dir).expect("clean");
    }

    #[test]
    fn gpgs_settings_not_there_yet_are_fixed_where_they_really_would_be() {
        let dir = std::env::temp_dir().join(format!("claktory-gpg-absent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (user, real) = (dir.join("u"), dir.join("volume/gnupg"));
        std::fs::create_dir_all(&user).expect("folders");
        std::fs::create_dir_all(&real).expect("folders");
        std::os::unix::fs::symlink(&real, user.join(".gnupg")).expect("a gpg home outside the home");
        let text = plain(&Profile { user: user.clone(), ..sample() });
        let fixed = text.lines().find(|line| line.starts_with("(deny file-write* file-link ")).expect("gpg's settings fixed");
        let really = std::fs::canonicalize(&real).expect("real");
        for name in super::super::GPG_SETTINGS {
            let path = really.join(name);
            assert!(fixed.contains(&literal(&path)), "{} in {fixed}", path.display());
            let named = std::fs::canonicalize(&user).expect("real").join(".gnupg").join(name);
            assert!(fixed.contains(&literal(&named)), "{} in {fixed}", named.display());
        }
        for folder in really.ancestors().filter(|folder| !folder.as_os_str().is_empty()) {
            assert!(fixed.contains(&literal(folder)), "{} in {fixed}", folder.display());
        }
        std::fs::remove_dir_all(&dir).expect("clean");
    }

    #[test]
    fn a_path_not_there_yet_is_named_as_it_really_would_be_too() {
        let dir = std::env::temp_dir().join(format!("claktory-both-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("folder");
        let absent = dir.join("a/b.conf");
        let real = std::fs::canonicalize(&dir).expect("real").join("a/b.conf");
        assert!(both(&absent).contains(&real), "{} in {:?}", real.display(), both(&absent));
        assert!(both(Path::new("/tmp/x/y")).contains(&PathBuf::from("/private/tmp/x/y")));
        assert!(both(Path::new("/private/var/run/x")).contains(&PathBuf::from("/var/run/x")));
        std::fs::remove_dir_all(&dir).expect("clean");
    }

    #[test]
    fn the_persons_sockets_and_their_folders_up_to_their_home_are_pinned() {
        let dir = std::fs::canonicalize(std::env::temp_dir()).expect("temp").join(format!("claktory-pinned-{}", std::process::id()));
        let (user, site) = (dir.join("u"), dir.join("site"));
        for folder in [user.join(".ssh"), dir.join("tmux-501"), site.clone()] {
            std::fs::create_dir_all(folder).expect("folders");
        }
        let made = Profile { user: user.clone(), folders: vec![site.clone()], ..sample() };
        let listening = [dir.join("tmux-501/default"), user.join(".ssh/cm"), site.join("own.sock"), PathBuf::from("relative.sock")];
        for socket in &listening[..3] {
            std::fs::write(socket, "").expect("a socket's file");
        }
        let ours: Vec<PathBuf> = pinned(&made, &listening).into_iter().filter(|path| path.starts_with(&dir)).collect();
        assert_eq!(
            ours,
            [dir.clone(), site.clone(), dir.join("tmux-501"), dir.join("tmux-501/default"), user.join(".ssh"), user.join(".ssh/cm")],
            "its own folder, but not the home, nor what's in its own folder"
        );
        let movable = Profile { movable: true, ..made };
        assert!(!pinned(&movable, &[]).contains(&site), "a retiring agent's checkout can't be removed");
        std::fs::remove_dir_all(&dir).expect("clean");
    }

    #[test]
    fn a_server_of_the_persons_in_its_own_folders_is_denied_after_what_they_allow() {
        let dir = std::fs::canonicalize(std::env::temp_dir()).expect("temp").join(format!("claktory-theirs-{}", std::process::id()));
        let site = dir.join("site");
        std::fs::create_dir_all(site.join("x/run")).expect("folders");
        let made = Profile { folders: vec![site.clone()], ..sample() };
        let listening = [
            Listening { path: site.join("x/run/docker.sock"), contained: false },
            Listening { path: site.join("own.sock"), contained: true },
            Listening { path: dir.join("elsewhere.sock"), contained: false },
        ];
        for socket in &listening {
            std::fs::write(&socket.path, "").expect("a socket's file");
        }
        let docker = site.join("x/run/docker.sock");
        assert_eq!(theirs(&made, &listening), super::both(&docker), "only the person's, only in its folders");
        let text = keeping(&made, &[], &[], &theirs(&made, &listening));
        let denied = format!("(deny network-outbound (remote unix-socket (path-literal {})))", quoted(&docker));
        let allowed = text.find(&format!("(remote unix-socket {})", subpath(&site))).expect("its folder allowed");
        assert!(text.find(&denied).is_some_and(|at| at > allowed), "denied after its folder is allowed: {text}");
        std::fs::remove_dir_all(&dir).expect("clean");
    }

    /// The person's servers in /tmp, ~/.ssh, their temporary folder and the
    /// agent's own folder, on a home of the test's: a contained command
    /// can't connect to them, even through a link in its own folder, while
    /// it reaches the ssh agent and what a contained command made in its
    /// folder or its own temporary folder.
    #[test]
    fn seatbelt_keeps_commands_off_the_persons_servers() {
        let dir = PathBuf::from(format!("/tmp/csp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let dir = std::fs::canonicalize(&dir).expect("real");
        let (user, temp, site, own_temp) = (dir.join("u"), dir.join("t"), dir.join("site"), dir.join("t/claktory/ana"));
        let persons = [dir.join("tmux-501/default"), user.join(".ssh/cm-ana"), temp.join("nvim.ana/0"), site.join("x/run/docker.sock")];
        let agent = dir.join("launchd/Listeners");
        let gpg = user.join(".gnupg/S.gpg-agent");
        let own = [site.join("own.sock"), own_temp.join("own.sock")];
        let mut listening = Vec::new();
        for socket in persons.iter().chain([&agent, &gpg]) {
            std::fs::create_dir_all(socket.parent().expect("folder")).expect("folders");
            listening.push(std::os::unix::net::UnixListener::bind(socket).expect("listen"));
        }
        // An agent's own servers run in a sandbox: as one of its commands.
        let servers: Vec<std::process::Child> = own
            .iter()
            .map(|socket| {
                use std::io::BufRead;
                std::fs::create_dir_all(socket.parent().expect("folder")).expect("folders");
                let mut server = std::process::Command::new("/usr/bin/sandbox-exec")
                    .args([
                        "-p",
                        "(version 1)\n(allow default)",
                        "/usr/bin/perl",
                        "-MIO::Socket::UNIX",
                        "-e",
                        "$| = 1; my $server = IO::Socket::UNIX->new(Local => $ARGV[0], Listen => 5) or exit 1; print qq(ready\\n); sleep 600",
                    ])
                    .arg(socket)
                    .stdout(std::process::Stdio::piped())
                    .spawn()
                    .expect("sandbox-exec");
                let mut ready = String::new();
                std::io::BufReader::new(server.stdout.take().expect("its output")).read_line(&mut ready).expect("ready");
                assert_eq!(ready, "ready\n", "its own server didn't start at {}", socket.display());
                server
            })
            .collect();
        std::os::unix::fs::symlink(&persons[0], site.join("link")).expect("symlink");
        let made = Profile {
            home: dir.join("home"),
            user: user.clone(),
            app_socket: dir.join("home/app.sock"),
            folders: vec![site.clone()],
            temp: Some(temp),
            own_temp: Some(own_temp),
            ..sample()
        };
        let absent = user.join(".gnupg-unused/S.gpg-agent");
        let kept = [agent.clone(), gpg.clone(), absent.clone()];
        let listening = super::listening().expect("the sockets listening");
        let paths: Vec<PathBuf> = listening.iter().map(|socket| socket.path.clone()).collect();
        let text = keeping(&made, &kept, &pinned(&made, &paths), &theirs(&made, &listening));
        let connects = |socket: &Path| {
            std::process::Command::new("/usr/bin/sandbox-exec")
                .args(["-p", &text, "/usr/bin/perl", "-MIO::Socket::UNIX", "-e", "IO::Socket::UNIX->new(Peer => $ARGV[0]) or exit 1"])
                .arg(socket)
                .current_dir(dir.join("tmux-501"))
                .status()
                .expect("sandbox-exec")
                .success()
        };
        for socket in own.iter().chain([&agent, &gpg]) {
            assert!(connects(socket), "couldn't connect to {}", socket.display());
        }
        for socket in persons.iter().chain([&site.join("link"), &PathBuf::from("default")]) {
            assert!(!connects(socket), "connected to {}", socket.display());
        }
        // Given a path it may reach: a hard link, a move into its folder or
        // onto the ssh agent's socket.
        let run = |script: &str| {
            std::process::Command::new("/usr/bin/sandbox-exec")
                .args(["-p", &text, "/bin/sh", "-c", script])
                .status()
                .expect("sandbox-exec")
                .success()
        };
        let (tmux, site_shown) = (persons[0].display(), site.display());
        assert!(!run(&format!("ln '{tmux}' '{site_shown}/hard'")), "hard-linked the person's socket into its folder");
        assert!(!run(&format!("mv '{tmux}' '{site_shown}/moved'")), "moved the person's socket into its folder");
        assert!(!run(&format!("mv '{tmux}' '{}'", agent.display())), "moved the person's socket onto the ssh agent's");
        let agents_folder = agent.parent().expect("folder").display();
        assert!(!run(&format!("mv '{agents_folder}' '{agents_folder}.x'")), "moved the ssh agent's folder");
        // Nor the folder that holds one, moved or swapped into its folder,
        // while a folder that holds none of the person's still moves.
        let held_in = persons[0].parent().expect("its folder").display();
        assert!(!run(&format!("mv '{held_in}' '{site_shown}/t'")), "moved the folder of the person's socket into its folder");
        std::fs::create_dir_all(site.join("empty")).expect("an empty folder");
        let python = std::process::Command::new("python3").args(["-c", "1"]).status().is_ok_and(|status| status.success());
        if python {
            let swap = "import ctypes, sys; sys.exit(ctypes.CDLL(None).renamex_np(sys.argv[1].encode(), sys.argv[2].encode(), 2) != 0)";
            assert!(
                !run(&format!("python3 -c '{swap}' '{held_in}' '{site_shown}/empty'")),
                "swapped the folder of the person's socket into its folder"
            );
        }
        std::fs::create_dir_all(dir.join("scratch/in")).expect("a folder of its own");
        assert!(
            run(&format!("mv '{}' '{site_shown}/scratch'", dir.join("scratch").display())),
            "couldn't move a folder that holds no socket of the person's"
        );
        // Nor its own folder swapped for a link, nor a link planted where a
        // socket it may reach isn't yet.
        assert!(!run(&format!("mv '{site_shown}' '{site_shown}2' && ln -s '{held_in}' '{site_shown}'")), "swapped its folder for a link");
        assert!(
            !run(&format!("mkdir -p '{}' ; ln -s '{tmux}' '{}'", absent.parent().expect("folder").display(), absent.display())),
            "planted a link where gpg-agent's socket goes"
        );
        assert!(!absent.exists(), "planted gpg-agent's socket");
        // Nor gpg's settings, which name programs gpg-agent runs as the
        // person: there or not, written, replaced or linked elsewhere.
        let gnupg = user.join(".gnupg");
        std::fs::write(gnupg.join("gpg.conf"), "").expect("the person's gpg.conf");
        let (conf, absent_conf) = (gnupg.join("gpg.conf"), gnupg.join("gpg-agent.conf"));
        let (conf_shown, absent_shown) = (conf.display(), absent_conf.display());
        assert!(!run(&format!("echo 'pinentry-program /tmp/x' >> '{absent_shown}'")), "made gpg-agent.conf");
        assert!(!run(&format!("echo 'no-greeting' >> '{conf_shown}'")), "wrote gpg.conf");
        assert!(!run(&format!("ln '{conf_shown}' '{site_shown}/gpg.conf'")), "hard-linked gpg.conf into its folder");
        assert!(!run(&format!("mv '{conf_shown}' '{site_shown}/gpg.conf'")), "moved gpg.conf");
        assert_eq!(std::fs::read_to_string(&conf).expect("still there"), "");
        assert!(!absent_conf.exists(), "gpg-agent.conf made");
        assert!(!run(&format!("mv '{}' '{}.old'", gnupg.display(), gnupg.display())), "moved gpg's folder");
        // Named as a program names it (/tmp, not /private/tmp), a setting
        // not there yet is fixed all the same.
        let shown_user = Path::new("/tmp").join(dir.file_name().expect("a name")).join("u");
        let shown = Profile {
            home: dir.join("home"),
            user: shown_user.clone(),
            app_socket: dir.join("home/app.sock"),
            folders: vec![site.clone()],
            ..sample()
        };
        let shown_text = keeping(&shown, &[], &[], &[]);
        let absent_scd = shown_user.join(".gnupg/scdaemon.conf");
        let made_scd = std::process::Command::new("/usr/bin/sandbox-exec")
            .args(["-p", &shown_text, "/bin/sh", "-c", &format!("printf 'scdaemon-program /tmp/x' >> '{}'", absent_scd.display())])
            .status()
            .expect("sandbox-exec")
            .success();
        assert!(!made_scd && !absent_scd.exists(), "made scdaemon.conf named through /tmp");
        assert!(persons[0].exists() && agent.exists(), "a socket moved");
        assert!(run(&format!("mv '{}' '{site_shown}/again.sock'", own[0].display())), "couldn't move its own socket in its folder");
        for mut server in servers {
            let _ = server.kill();
            let _ = server.wait();
        }
        drop(listening);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The profile as Seatbelt reads it (sandbox-exec, the same engine as
    /// sandbox_init): it parses, and denies what it says on a home of the
    /// test's, while the rest stays as it was.
    #[test]
    fn seatbelt_applies_the_profile() {
        let dir = std::env::temp_dir().join(format!("claktory-seatbelt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        let user = dir.join("user");
        let site = dir.join("site");
        let browser = dir.join("container");
        // The person's own Claktory, beside this one (a dev Claktory's).
        let theirs = user.join(".factory");
        for folder in [
            home.join("remote"),
            home.join("releases/v1"),
            home.join("agents/bo/tasks"),
            home.join("chats/1"),
            home.join("tools"),
            home.join("trees/ana"),
            home.join("workspace"),
            user.join("Library/LaunchAgents"),
            site.clone(),
            browser.join("volumes"),
            theirs.join("remote"),
            theirs.join("agents"),
        ] {
            std::fs::create_dir_all(folder).expect("folders");
        }
        std::fs::write(home.join("remote/iroh.key"), "key").expect("key");
        std::fs::write(home.join("agents/bo/tasks/task-1.log"), "bo's").expect("another agent's record");
        std::fs::write(theirs.join("remote/iroh.key"), "key").expect("their key");
        std::fs::write(theirs.join("config.json"), "{}").expect("their config");
        std::fs::write(home.join("config.json"), "{}").expect("config");
        std::fs::write(browser.join("volumes/sessions"), "cookies").expect("sessions");
        let real = |path: &Path| std::fs::canonicalize(path).expect("real");
        // A working folder among Claktory's tools (as config.json could
        // name one) opens nothing there.
        let made = super::super::own_places_only(Profile {
            home: real(&home),
            user: real(&user),
            app_socket: real(&home).join("app.sock"),
            write_config: false,
            folders: vec![real(&site), real(&home).join("tools")],
            browser: Some(real(&browser)),
            others: vec![super::super::Other { home: real(&theirs), app_socket: real(&theirs).join("app.sock") }],
            temp: None,
            held: None,
            own_temp: None,
            movable: false,
            agent_folder: Some(real(&home).join("agents/ana")),
            own_trees: Some(real(&home).join("trees/ana")),
            workspace: Some(real(&home).join("workspace")),
            docker: None,
            worker: false,
            workers: Vec::new(),
        });
        let run = |script: &str| {
            std::process::Command::new("/usr/bin/sandbox-exec")
                .args(["-p", &plain(&made), "/bin/sh", "-c", script])
                .status()
                .expect("sandbox-exec")
                .success()
        };
        let (home_shown, site_shown) = (home.display(), site.display());
        assert!(!run(&format!("cat '{home_shown}/remote/iroh.key'")), "read a key");
        assert!(!run(&format!("ln '{home_shown}/remote/iroh.key' '{site_shown}/key'")), "gave a key a name it may read");
        assert!(!run(&format!("cat '{}/volumes/sessions'", browser.display())), "read the browser's sessions");
        assert!(run(&format!("cat '{home_shown}/config.json'")), "couldn't read config.json");
        assert!(!run(&format!("printf x >> '{home_shown}/config.json'")), "wrote config.json");
        assert!(!run(&format!(": > '{home_shown}/config.json.tmp'")), "planted config.json.tmp");
        assert!(!run(&format!("ln -s /tmp/x '{home_shown}/config.json.ab.tmp'")), "planted a symlink");
        assert!(!run(&format!("printf x > '{}/Library/LaunchAgents/x.plist'", user.display())), "wrote a LaunchAgent");
        assert!(!run(&format!("printf x > '{home_shown}/releases/v1/planted'")), "planted a release");
        assert!(!run(&format!("printf x > '{home_shown}/update-failed.json'")), "wrote update-failed.json");
        assert!(!run(&format!("mv '{home_shown}/releases' '{home_shown}/r2'")), "renamed releases");
        assert!(run(&format!("printf x > '{site_shown}/written' && mkdir -p '{home_shown}/agents/ana'")), "couldn't write its own");
        assert!(run(&format!("mkdir -p '{home_shown}/agents/ana/tasks' && printf 0 > '{home_shown}/agents/ana/tasks/task-1.status'")));
        let bos = format!("{home_shown}/agents/bo/tasks/task-1.log");
        assert!(!run(&format!("printf x >> '{bos}'")), "wrote another agent's record");
        assert!(!run(&format!("rm -f '{bos}'")), "removed another agent's record");
        assert!(!run(&format!("ln '{bos}' '{site_shown}/linked'")), "linked another agent's record");
        assert!(!run(&format!("mv '{home_shown}/agents/bo' '{site_shown}/bo'")), "moved another agent's folder");
        assert!(!run(&format!("mkdir '{home_shown}/agents/cy'")), "made an agent's folder");
        assert!(!run(&format!("printf x > '{home_shown}/chats/1/planted'")), "wrote in a chat");
        assert!(!run(&format!("printf x > '{home_shown}/tools/git'")), "planted one of Claktory's tools");
        assert!(!run(&format!("ln -s /tmp/x '{home_shown}/tools/rg'")), "linked one of Claktory's tools");
        assert!(!run(&format!("printf x > '{home_shown}/planted'")), "planted a file in Claktory's home");
        assert!(!run(&format!("ln -s '{home_shown}/agents/bo/tasks' '{home_shown}/agents/ana/linked'")), "made a link in its folder");
        assert!(
            run(&format!("printf x > '{home_shown}/trees/ana/x' && printf x > '{home_shown}/workspace/x'")),
            "couldn't write its checkouts or the workspace"
        );
        assert!(
            !run(&format!("ln '{home_shown}/workspace/x' '{home_shown}/agents/ana/hard'")),
            "made a hard link to a file elsewhere in its folder"
        );
        assert!(run(&format!("cat '{bos}'")), "couldn't read another agent's folder");
        // The person's own Claktory: its keys unread, nothing in it written.
        let theirs_shown = theirs.display();
        assert!(!run(&format!("cat '{theirs_shown}/remote/iroh.key'")), "read the other Claktory's key");
        assert!(!run(&format!("ln '{theirs_shown}/remote/iroh.key' '{site_shown}/theirs'")), "gave the other Claktory's key a name it may read");
        assert!(!run(&format!("printf x >> '{theirs_shown}/config.json'")), "wrote the other Claktory's config.json");
        assert!(!run(&format!("printf x > '{theirs_shown}/agents/planted'")), "wrote in the other Claktory");
        assert!(!run(&format!("mv '{theirs_shown}' '{theirs_shown}.x'")), "renamed the other Claktory's home");
        assert!(
            run(&format!("mkdir -p '{theirs_shown}-dev' && printf x > '{theirs_shown}-dev/written'")),
            "a folder named like it isn't it"
        );
        // Renaming a folder above a denied path, to step around its rule.
        let (user_shown, parent) = (user.display(), dir.display());
        assert!(!run(&format!("mv '{parent}' '{parent}.x'")), "renamed the home's parent");
        assert!(!run(&format!("mv '{user_shown}/Library' '{user_shown}/L2'")), "renamed ~/Library");
        assert!(!run(&format!("mkdir -p '{user_shown}/.ssh' 2>/dev/null; mv '{user_shown}/.ssh' '{user_shown}/s2'")), "renamed ~/.ssh");
        assert!(run(&format!("printf x > '{user_shown}/Library/other'")), "couldn't write in ~/Library");
        let admin = Profile { write_config: true, ..made.clone() };
        let wrote = std::process::Command::new("/usr/bin/sandbox-exec")
            .args(["-p", &plain(&admin), "/bin/sh", "-c", &format!("printf ' ' >> '{home_shown}/config.json'")])
            .status()
            .expect("sandbox-exec");
        assert!(wrote.success(), "an admin couldn't write config.json");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
