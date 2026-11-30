//! Landlock only grants: a right on a folder holds for everything beneath
//! it, and nothing under it can be taken back. So "everything but these"
//! is made by listing: a folder with nothing denied beneath it gets one
//! rule; one with something denied beneath it gets only what nothing
//! beneath it is denied, and each of its entries is looked at in turn.
//! A folder split so can't have entries made in it or taken out of it, so
//! nothing denied is made, renamed or replaced there, and the folders above
//! a denied path can't be moved out from under it.

use std::path::{Path, PathBuf};

use super::Profile;

/// What a rule grants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Rights(u8);

impl Rights {
    pub(super) const NONE: Rights = Rights(0);
    /// Reading files, listing folders and running programs.
    pub(super) const READ: Rights = Rights(1);
    /// Changing files and folders, but for making sockets and links.
    pub(super) const FILES: Rights = Rights(2);
    /// Making a socket: where a server listens.
    pub(super) const SOCKET: Rights = Rights(4);
    /// Making a symbolic link.
    pub(super) const LINK: Rights = Rights(8);
    /// Everything that changes a file or a folder, sockets and links too.
    pub(super) const WRITE: Rights = Rights(Rights::FILES.0 | Rights::SOCKET.0 | Rights::LINK.0);
    pub(super) const ALL: Rights = Rights(Rights::READ.0 | Rights::WRITE.0);

    pub(super) fn minus(self, other: Rights) -> Rights {
        Rights(self.0 & !other.0)
    }

    fn and(self, other: Rights) -> Rights {
        Rights(self.0 & other.0)
    }

    fn or(self, other: Rights) -> Rights {
        Rights(self.0 | other.0)
    }

    pub(super) fn has(self, other: Rights) -> bool {
        self.0 & other.0 == other.0
    }

    fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// A contained command is denied `removes` on `path`, or on the names
/// beside it `names` says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Denial {
    pub(super) path: PathBuf,
    pub(super) names: Names,
    pub(super) removes: Rights,
}

/// Which paths a `Denial` is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Names {
    /// Its path.
    Path,
    /// Its path and every name beside it that starts with its name.
    Starting,
    /// Every name beside its path, but not the path itself.
    Beside,
    /// Everything beneath its path but `kept` (with `true`, a file and
    /// every name beside it that starts with its name) and the folders
    /// above what's kept, which are split instead.
    Except(Vec<(PathBuf, bool)>),
    /// Nothing itself: the folders above its path, from the one given
    /// down, are split, so its path can't be moved or replaced.
    Above(PathBuf),
}

impl Denial {
    pub(super) fn of(path: PathBuf, removes: Rights) -> Denial {
        Denial { path, names: Names::Path, removes }
    }

    fn starting(path: PathBuf, removes: Rights) -> Denial {
        Denial { path, names: Names::Starting, removes }
    }

    fn beside(path: PathBuf, removes: Rights) -> Denial {
        Denial { path, names: Names::Beside, removes }
    }

    fn except(path: PathBuf, kept: Vec<(PathBuf, bool)>, removes: Rights) -> Denial {
        Denial { path, names: Names::Except(kept), removes }
    }

    fn above(path: PathBuf, from: PathBuf, removes: Rights) -> Denial {
        Denial { path, names: Names::Above(from), removes }
    }

    /// For `Except`: whether `path` is kept, or a folder above what is.
    fn spared(kept: &[(PathBuf, bool)], path: &Path) -> (bool, bool) {
        let inside = kept.iter().any(|(kept, whole_name)| {
            path.starts_with(kept)
                || (*whole_name
                    && path.parent() == kept.parent()
                    && path
                        .file_name()
                        .zip(kept.file_name())
                        .is_some_and(|(name, start)| name.as_encoded_bytes().starts_with(start.as_encoded_bytes())))
        });
        let above = kept.iter().any(|(kept, _)| kept.starts_with(path) && kept != path);
        (inside, above)
    }

    fn matches(&self, path: &Path) -> bool {
        let beside = || path.parent() == self.path.parent() && path != self.path;
        match &self.names {
            Names::Path => self.path == path,
            Names::Starting => {
                self.path == path
                    || (beside()
                        && match (path.file_name(), self.path.file_name()) {
                            (Some(name), Some(start)) => name.as_encoded_bytes().starts_with(start.as_encoded_bytes()),
                            _ => false,
                        })
            }
            Names::Beside => beside(),
            Names::Except(kept) => {
                let (inside, above) = Denial::spared(kept, path);
                path != self.path && path.starts_with(&self.path) && !inside && !above
            }
            Names::Above(_) => false,
        }
    }

    fn beneath(&self, folder: &Path) -> bool {
        match &self.names {
            Names::Except(kept) => {
                let (inside, above) = Denial::spared(kept, folder);
                self.path.starts_with(folder) || (folder.starts_with(&self.path) && above && !inside)
            }
            Names::Above(from) => self.path != folder && self.path.starts_with(folder) && folder.starts_with(from),
            _ => self.path != folder && self.path.starts_with(folder),
        }
    }
}

/// What `profile` denies, as Seatbelt's profile does (`super::seatbelt`):
/// Claktory's keys and the app's socket, read and write, its own and any
/// other Claktory's; written, Claktory's programs, releases and the files
/// it keeps, config.json unless the agent is an admin, another Claktory's
/// home, and the person's files where what's written runs later.
#[cfg(target_os = "linux")]
pub(super) fn denials(profile: &Profile) -> Vec<Denial> {
    denials_on(profile, &|path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()))
}

/// `denials`, with `is_folder` saying whether a path is a folder now.
fn denials_on(profile: &Profile, is_folder: &dyn Fn(&Path) -> bool) -> Vec<Denial> {
    let mut denials: Vec<Denial> = super::keys(profile)
        .into_iter()
        .map(|key| match key.but.is_empty() {
            true => Denial::of(key.path, Rights::ALL),
            false => Denial::except(key.path, key.but.into_iter().map(|spared| (spared, false)).collect(), Rights::ALL),
        })
        .collect();
    let homes =
        std::iter::once((&profile.home, &profile.app_socket)).chain(profile.others.iter().map(|other| (&other.home, &other.app_socket)));
    for (home, socket) in homes {
        denials.push(Denial::of(socket.clone(), Rights::ALL));
        if let Some(folder) = socket.parent().filter(|folder| *folder != home.as_path()) {
            denials.push(Denial::of(folder.to_path_buf(), Rights::ALL));
        }
    }
    let home = &profile.home;
    denials.push(Denial::of(home.join(super::PROGRAMS), Rights::WRITE));
    denials.push(Denial::of(home.join(super::RELEASES), Rights::WRITE));
    denials.extend(super::READ_ONLY_FILES.iter().map(|name| Denial::starting(home.join(name), Rights::WRITE)));
    if !profile.write_config {
        denials.push(Denial::starting(home.join("config.json"), Rights::WRITE));
    }
    denials.extend(profile.others.iter().map(|other| Denial::of(other.home.clone(), Rights::WRITE)));
    denials.extend(profile.workers.iter().map(|worker| Denial::of(worker.clone(), Rights::WRITE)));
    denials.extend(super::USER_FOLDERS.iter().chain(&super::USER_FILES).map(|name| Denial::of(profile.user.join(name), Rights::WRITE)));
    // And as they're reached, where linked: each link met (its folder
    // split, so no link is replaced) and where it leads.
    denials.extend(super::person_paths(&profile.user).into_iter().map(|(path, _)| Denial::of(path, Rights::WRITE)));
    // And where the person's programs are; Homebrew's folders in their home
    // only where they are, since one kept while missing keeps anything from
    // being made beside it, and `.cache` must take every tool's folder.
    // Claktory's own file tools keep them either way (`writes_denied`).
    let homebrew: Vec<PathBuf> = super::HOMEBREW_FOLDERS.iter().map(|folder| profile.user.join(folder)).collect();
    denials.extend(
        super::program_places(&profile.user)
            .into_iter()
            .filter(|(path, _)| !homebrew.contains(path) || is_folder(path))
            .map(|(path, _)| Denial::of(path, Rights::WRITE)),
    );
    // Other agents' records and the chats; the agents' folder itself split,
    // so none is made, moved or replaced.
    let agents = home.join(super::AGENTS);
    denials.push(match &profile.agent_folder {
        Some(own) if own.parent() == Some(agents.as_path()) => Denial::beside(own.clone(), Rights::WRITE),
        _ => Denial::of(agents, Rights::WRITE),
    });
    denials.push(Denial::of(home.join(super::CHATS), Rights::WRITE));
    // The folders it works in inside its agent's folder or checkouts stay
    // where they are, so none is swapped for a link to somewhere else that
    // Claktory would then work in; but a retiring agent's, which its git
    // removes, and one not made yet, which its git makes.
    if !profile.movable {
        for place in profile.agent_folder.iter().chain(&profile.own_trees) {
            let inside = profile.folders.iter().filter(|folder| folder.starts_with(place) && *folder != place && is_folder(folder));
            denials.extend(inside.map(|folder| Denial::above(folder.clone(), place.clone(), Rights::WRITE)));
        }
    }
    // Nothing else in Claktory's home but its own places there; and no link
    // in its agent's folder that Claktory would write through.
    denials.push(Denial::except(home.clone(), super::home_kept(profile), Rights::WRITE));
    denials.extend(profile.agent_folder.iter().map(|folder| Denial::of(folder.clone(), Rights::LINK)));
    // Sockets only in its own folders (`own`), and no link where the
    // person's programs look for their servers, which a link could lead to
    // one of its own.
    denials.push(Denial::of(PathBuf::from("/"), Rights::SOCKET));
    denials.extend(super::lookup_folders(profile).into_iter().map(|folder| Denial::of(folder, Rights::LINK)));
    denials
}

/// What `profile`'s own folders (those it works in and its own temporary
/// folder) are granted besides, with `list` giving a folder's entries:
/// sockets, and links but in its agent's folder; nothing of either where
/// `denials` beneath one of them take it (Claktory's home in a project at
/// the home folder, say), since Landlock grants a folder's rights to
/// everything in it.
pub(super) fn own(profile: &Profile, denials: &[Denial], list: &dyn Fn(&Path) -> Vec<Entry>) -> Vec<(PathBuf, Rights)> {
    let mut rules = Vec::new();
    for folder in profile.folders.iter().chain(&profile.own_temp) {
        let records = profile.agent_folder.as_ref().is_some_and(|records| folder.starts_with(records));
        let granted = if records { Rights::SOCKET } else { Rights::SOCKET.or(Rights::LINK) };
        let beneath: Vec<Denial> =
            denials.iter().filter(|denial| denial.path != *folder && denial.path.starts_with(folder)).cloned().collect();
        walk(folder, true, granted, Rights::NONE, &beneath, list, &mut rules);
    }
    rules
}

/// An entry of a folder, as listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Entry {
    Folder(PathBuf),
    /// A file, a socket, a device: anything but a folder or a link.
    Other(PathBuf),
    /// A symbolic link: given no rule of its own, since what it reaches is
    /// judged by the rules where it really is.
    Link(PathBuf),
}

/// The rules that grant everything but `denials`, from `/` down, with
/// `list` giving a folder's entries.
pub(super) fn rules(denials: &[Denial], list: &dyn Fn(&Path) -> Vec<Entry>) -> Vec<(PathBuf, Rights)> {
    let mut rules = Vec::new();
    walk(Path::new("/"), true, Rights::ALL, Rights::NONE, denials, list, &mut rules);
    rules
}

/// The rules for `path` and what's in it, with `above` what the folders
/// above leave it and `inherited` what their rules grant it already: a
/// rule only where it adds to those, so the many folders beside one that's
/// split (every other agent's beside its own) cost none.
fn walk(
    path: &Path,
    folder: bool,
    above: Rights,
    inherited: Rights,
    denials: &[Denial],
    list: &dyn Fn(&Path) -> Vec<Entry>,
    rules: &mut Vec<(PathBuf, Rights)>,
) {
    let own = denials.iter().filter(|denial| denial.matches(path)).fold(above, |rights, denial| rights.minus(denial.removes));
    if own.is_empty() {
        return;
    }
    let beneath =
        denials.iter().filter(|denial| denial.beneath(path)).fold(Rights::NONE, |rights, denial| rights.or(denial.removes)).and(own);
    if beneath.is_empty() || !folder {
        if own != inherited {
            rules.push((path.to_path_buf(), own));
        }
        return;
    }
    let base = own.minus(beneath);
    if base != inherited && !base.is_empty() {
        rules.push((path.to_path_buf(), base));
    }
    for entry in list(path) {
        match entry {
            Entry::Folder(child) => walk(&child, true, own, base, denials, list, rules),
            Entry::Other(child) => walk(&child, false, own, base, denials, list, rules),
            Entry::Link(_) => {}
        }
    }
}

/// A folder's entries on this computer, links not followed; none when it
/// can't be read.
#[cfg(target_os = "linux")]
pub(super) fn list(folder: &Path) -> Vec<Entry> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut listed: Vec<Entry> = entries
        .flatten()
        .filter_map(|entry| {
            let kind = entry.file_type().ok()?;
            let path = entry.path();
            Some(if kind.is_symlink() {
                Entry::Link(path)
            } else if kind.is_dir() {
                Entry::Folder(path)
            } else {
                Entry::Other(path)
            })
        })
        .collect();
    listed.sort_by(|a, b| path_of(a).cmp(path_of(b)));
    listed
}

#[cfg(target_os = "linux")]
fn path_of(entry: &Entry) -> &Path {
    match entry {
        Entry::Folder(path) | Entry::Other(path) | Entry::Link(path) => path,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// A computer of the test's: each folder's entries, folders ending in /.
    fn tree(folders: &[(&str, &[&str])]) -> HashMap<PathBuf, Vec<Entry>> {
        folders
            .iter()
            .map(|(folder, entries)| {
                let folder = PathBuf::from(folder);
                let entries = entries
                    .iter()
                    .map(|name| match (name.strip_suffix('/'), name.strip_suffix('@')) {
                        (Some(name), _) => Entry::Folder(folder.join(name)),
                        (_, Some(name)) => Entry::Link(folder.join(name)),
                        _ => Entry::Other(folder.join(name)),
                    })
                    .collect();
                (folder, entries)
            })
            .collect()
    }

    fn profile() -> Profile {
        Profile {
            home: PathBuf::from("/home/ana/.factory"),
            user: PathBuf::from("/home/ana"),
            app_socket: PathBuf::from("/home/ana/.factory/app.sock"),
            write_config: false,
            folders: Vec::new(),
            browser: None,
            others: Vec::new(),
            temp: None,
            held: None,
            own_temp: None,
            movable: false,
            agent_folder: Some(PathBuf::from("/home/ana/.factory/agents/rivet")),
            own_trees: Some(PathBuf::from("/home/ana/.factory/trees/rivet")),
            workspace: Some(PathBuf::from("/home/ana/.factory/workspace")),
            docker: None,
            worker: false,
            workers: Vec::new(),
        }
    }

    fn computer() -> HashMap<PathBuf, Vec<Entry>> {
        tree(&[
            ("/", &["usr/", "home/", "tmp/", "lib@"]),
            ("/usr", &["bin/", "local/"]),
            ("/home", &["ana/", "bo/"]),
            ("/home/ana", &[".factory/", ".bashrc", ".netrc", ".cache/", ".config/", "code/", ".ssh/", "notes.txt"]),
            ("/home/ana/.cache", &["pip/"]),
            (
                "/home/ana/.factory",
                &[
                    "remote/",
                    "vault/",
                    "auth.json",
                    "agents/",
                    "chats/",
                    "bin/",
                    "config.json",
                    "config.json.0a1b.tmp",
                    "factory.db",
                    "factory.db-wal",
                    "trees/",
                    "workspace/",
                    "tools/",
                    "apps/",
                ],
            ),
            ("/home/ana/.factory/agents", &["rivet/", "bo/"]),
            ("/home/ana/.factory/trees", &["rivet/", "bo/"]),
            ("/home/ana/.factory/trees/rivet", &["factory/", "notes.md"]),
            ("/home/ana/.factory/trees/rivet/factory", &[]),
            ("/home/ana/.config", &["git/", "nvim/"]),
            ("/home/ana/.ssh", &["config", "known_hosts", "id_ed25519"]),
        ])
    }

    fn granted(rules: &[(PathBuf, Rights)], path: &str) -> Rights {
        // As Landlock does: every rule on the path or a folder above it.
        let path = Path::new(path);
        rules.iter().filter(|(rule, _)| path.starts_with(rule)).fold(Rights::NONE, |rights, (_, granted)| rights.or(*granted))
    }

    /// `denials` on the test's computer.
    fn denied(profile: &Profile) -> Vec<Denial> {
        let computer = computer();
        denials_on(profile, &|path| computer.contains_key(path))
    }

    fn made(profile: &Profile) -> Vec<(PathBuf, Rights)> {
        let computer = computer();
        rules(&denied(profile), &|folder: &Path| computer.get(folder).cloned().unwrap_or_default())
    }

    /// `made`, with what its own folders are granted besides.
    fn with_own(profile: &Profile) -> Vec<(PathBuf, Rights)> {
        let computer = computer();
        let list = |folder: &Path| computer.get(folder).cloned().unwrap_or_default();
        let mut rules = made(profile);
        rules.extend(own(profile, &denied(profile), &list));
        rules
    }

    #[test]
    fn the_keys_are_neither_read_nor_written() {
        let rules = made(&profile());
        for key in [
            "/home/ana/.factory/remote/iroh.key",
            "/home/ana/.factory/vault/vault.db",
            "/home/ana/.factory/auth.json",
            "/home/ana/.factory/app.sock",
        ] {
            assert_eq!(granted(&rules, key), Rights::NONE, "{key}");
        }
    }

    #[test]
    fn what_claktory_keeps_and_what_runs_later_are_read_but_not_written() {
        let rules = made(&profile());
        for kept in [
            "/home/ana/.factory/bin/factoryd",
            "/home/ana/.factory/config.json",
            "/home/ana/.factory/config.json.0a1b.tmp",
            "/home/ana/.factory/factory.db",
            "/home/ana/.factory/factory.db-wal",
            "/home/ana/.bashrc",
            "/home/ana/.ssh/config",
            "/home/ana/.config/git/config",
        ] {
            assert_eq!(granted(&rules, kept), Rights::READ, "{kept}");
        }
    }

    #[test]
    fn everything_else_is_read_and_written_but_sockets_are_made_only_in_its_own_folders() {
        let rules = made(&profile());
        for free in [
            "/usr/bin/git",
            "/home/bo/x",
            "/home/ana/code/app/main.rs",
            "/home/ana/notes.txt",
            "/home/ana/.config/nvim/init.lua",
            "/home/ana/.factory/trees/rivet/factory/x",
            "/home/ana/.factory/workspace/site/x",
        ] {
            assert_eq!(granted(&rules, free), Rights::ALL.minus(Rights::SOCKET), "{free}");
        }
    }

    /// Where the person's programs look for their servers' sockets, nothing
    /// is made that could lead one to a server of the command's, but in its
    /// own folders, wherever they are.
    #[test]
    fn no_link_is_made_where_the_persons_programs_look_for_their_servers() {
        let own = Profile {
            folders: vec![PathBuf::from("/home/ana/code/app")],
            own_temp: Some(PathBuf::from("/tmp/claktory-1000/ana")),
            ..profile()
        };
        let rules = with_own(&own);
        for lookup in ["/tmp/x", "/home/ana/.ssh/known_hosts"] {
            assert_eq!(granted(&rules, lookup), Rights::ALL.minus(Rights::SOCKET).minus(Rights::LINK), "{lookup}");
        }
        for mine in ["/tmp/claktory-1000/ana/tmux-1000/default", "/home/ana/code/app/server.sock"] {
            assert_eq!(granted(&rules, mine), Rights::ALL, "{mine}");
        }
    }

    /// The folders above what's denied get no write of their own: nothing is
    /// made, renamed or removed directly in them.
    #[test]
    fn the_folders_above_whats_denied_are_never_written() {
        let rules = made(&profile());
        for above in ["/", "/home", "/home/ana", "/home/ana/.factory", "/home/ana/.factory/new.txt", "/home/ana/new.txt"] {
            assert!(!granted(&rules, above).has(Rights::WRITE), "{above}");
        }
        assert_eq!(granted(&rules, "/home/ana/.config/new"), Rights::READ, "a folder with only writes denied beneath it is still read");
        assert_eq!(granted(&rules, "/home/ana/.ssh/authorized_keys"), Rights::READ, "one not made yet can't be made");
    }

    /// Where the person's programs are installed, and Homebrew's settings,
    /// what's written runs later as them.
    #[test]
    fn where_the_persons_programs_are_is_read_but_not_written() {
        let rules = made(&profile());
        let mut kept = vec!["/home/ana/.config/homebrew/brew.env", "/home/ana/.netrc"];
        if cfg!(target_os = "macos") || Path::new("/usr/local").exists() {
            kept.push("/usr/local/lib/libz.so");
        }
        for path in kept {
            assert_eq!(granted(&rules, path), Rights::READ, "{path}");
        }
        assert_eq!(granted(&rules, "/usr/bin/git"), Rights::ALL.minus(Rights::SOCKET), "the folder beside it");
    }

    /// Another agent's folder (its conversation, its tasks' logs, its
    /// monitors' files) and the chats are read but never written, and no
    /// folder is made in the agents' folder; what runs for no agent writes
    /// in none.
    #[test]
    fn an_agent_writes_only_its_own_folder_of_claktorys_records() {
        let rules = made(&profile());
        let mine = Rights::ALL.minus(Rights::SOCKET).minus(Rights::LINK);
        assert_eq!(granted(&rules, "/home/ana/.factory/agents/rivet/tasks/task-1.status"), mine, "its own, but no link there");
        for theirs in [
            "/home/ana/.factory/agents/bo/segment-0001.jsonl",
            "/home/ana/.factory/agents/bo/tasks/task-9.log",
            "/home/ana/.factory/agents/new",
            "/home/ana/.factory/chats/1/segment-0001.jsonl",
        ] {
            assert_eq!(granted(&rules, theirs), Rights::READ, "{theirs}");
        }
        let nobodys = made(&Profile { agent_folder: None, ..profile() });
        assert_eq!(granted(&nobodys, "/home/ana/.factory/agents/rivet/notes.md"), Rights::READ);
    }

    /// In Claktory's home, only its own places are written: what Claktory
    /// runs and keeps there (its tools, apps), other agents' checkouts and
    /// any new name are only read.
    #[test]
    fn claktorys_home_is_written_only_in_its_own_places() {
        let rules = made(&profile());
        for kept in ["/home/ana/.factory/tools/rg", "/home/ana/.factory/apps/telegram/1.0.0/app.wasm", "/home/ana/.factory/trees/bo/x"] {
            assert_eq!(granted(&rules, kept), Rights::READ, "{kept}");
        }
        for above in ["/home/ana/.factory/trees", "/home/ana/.factory/agents"] {
            assert!(!granted(&rules, above).has(Rights::FILES), "{above}");
        }
        let nobodys = made(&Profile { agent_folder: None, own_trees: None, ..profile() });
        assert_eq!(granted(&nobodys, "/home/ana/.factory/trees/rivet/factory/x"), Rights::READ);
        assert_eq!(granted(&nobodys, "/home/ana/.factory/workspace/site/x"), Rights::ALL.minus(Rights::SOCKET));
    }

    /// A tool makes its folder in `.cache` where Homebrew has none there;
    /// where it has, Homebrew's is kept and nothing is made beside it.
    #[test]
    fn tools_make_their_cache_folders_but_where_homebrews_is() {
        assert!(granted(&made(&profile()), "/home/ana/.cache").has(Rights::FILES));
        let mut with_homebrew = computer();
        with_homebrew.insert(PathBuf::from("/home/ana/.cache"), vec![Entry::Folder(PathBuf::from("/home/ana/.cache/Homebrew"))]);
        with_homebrew.insert(PathBuf::from("/home/ana/.cache/Homebrew"), Vec::new());
        let denials = denials_on(&profile(), &|path| with_homebrew.contains_key(path));
        let rules = rules(&denials, &|folder: &Path| with_homebrew.get(folder).cloned().unwrap_or_default());
        assert!(!granted(&rules, "/home/ana/.cache").has(Rights::FILES));
        assert_eq!(granted(&rules, "/home/ana/.cache/Homebrew/downloads/x"), Rights::READ);
    }

    /// The folders it works in inside its checkouts stay where they are:
    /// nothing is made, moved or replaced in the folder above them there,
    /// while what's beside and in each is its own. A retiring agent's go.
    #[test]
    fn the_checkouts_it_works_in_cant_be_moved_from_under_it() {
        let factory = PathBuf::from("/home/ana/.factory/trees/rivet/factory");
        let rules = made(&Profile { folders: vec![factory.clone()], ..profile() });
        assert!(!granted(&rules, "/home/ana/.factory/trees/rivet").has(Rights::FILES));
        for its_own in ["/home/ana/.factory/trees/rivet/factory/x", "/home/ana/.factory/trees/rivet/notes.md"] {
            assert_eq!(granted(&rules, its_own), Rights::ALL.minus(Rights::SOCKET), "{its_own}");
        }
        let retiring = made(&Profile { folders: vec![factory], movable: true, ..profile() });
        assert!(granted(&retiring, "/home/ana/.factory/trees/rivet").has(Rights::FILES));
        let to_make = made(&Profile { folders: vec![PathBuf::from("/home/ana/.factory/trees/rivet/site")], ..profile() });
        assert!(granted(&to_make, "/home/ana/.factory/trees/rivet").has(Rights::FILES), "a checkout not made yet can be made");
    }

    /// Its own folders' sockets and links reach nothing denied in them: no
    /// link in its agent's folder, even where it works, and none in
    /// Claktory's home from a project at the person's home folder.
    #[test]
    fn its_own_folders_grant_no_link_where_its_denied_beneath_them() {
        let rivet = Profile { folders: vec![PathBuf::from("/home/ana/.factory/agents/rivet"), PathBuf::from("/home/ana")], ..profile() };
        let rules = with_own(&rivet);
        assert_eq!(granted(&rules, "/home/ana/.factory/agents/rivet/tasks"), Rights::ALL.minus(Rights::LINK));
        assert_eq!(granted(&rules, "/home/ana/.factory/tools/rg"), Rights::READ);
        assert_eq!(granted(&rules, "/home/ana/.factory/agents/bo/tasks"), Rights::READ);
        assert_eq!(granted(&rules, "/home/ana/code/x"), Rights::ALL);
    }

    /// Every other agent's folder beside its own is read by the rule on the
    /// agents' folder, with no rule of its own.
    #[test]
    fn other_agents_folders_cost_no_rule_each() {
        let rules = made(&profile());
        assert!(!rules.iter().any(|(path, _)| path == Path::new("/home/ana/.factory/agents/bo")), "{rules:?}");
        assert_eq!(granted(&rules, "/home/ana/.factory/agents/bo/x"), Rights::READ);
    }

    #[test]
    fn an_admins_working_folder_elsewhere_in_claktorys_home_stays_unwritten() {
        let tools = PathBuf::from("/home/ana/.factory/tools");
        let site = PathBuf::from("/home/ana/.factory/workspace/site");
        let admin = super::super::own_places_only(Profile { write_config: true, folders: vec![tools.clone(), site.clone()], ..profile() });
        assert_eq!(admin.folders, std::slice::from_ref(&site));
        let rules = with_own(&admin);
        assert_eq!(granted(&rules, "/home/ana/.factory/tools/rg"), Rights::READ);
        assert_eq!(granted(&rules, "/home/ana/.factory/workspace/site/x"), Rights::ALL);
    }

    #[test]
    fn links_get_no_rule_of_their_own() {
        let rules = made(&profile());
        assert!(!rules.iter().any(|(path, _)| path == Path::new("/lib")), "{rules:?}");
    }

    #[test]
    fn an_admin_writes_config_json() {
        let rules = made(&Profile { write_config: true, ..profile() });
        assert_eq!(granted(&rules, "/home/ana/.factory/config.json"), Rights::ALL.minus(Rights::SOCKET));
        assert_eq!(granted(&rules, "/home/ana/.factory/factory.db"), Rights::READ);
    }

    #[test]
    fn another_claktory_is_read_but_never_written_and_its_keys_never_read() {
        let dev = Profile {
            home: PathBuf::from("/home/ana/.factory-dev"),
            app_socket: PathBuf::from("/home/ana/.factory-dev/app.sock"),
            others: vec![super::super::Other {
                home: PathBuf::from("/home/ana/.factory"),
                app_socket: PathBuf::from("/home/ana/.factory/app.sock"),
            }],
            ..profile()
        };
        let rules = made(&dev);
        assert_eq!(granted(&rules, "/home/ana/.factory/remote/iroh.key"), Rights::NONE);
        assert_eq!(granted(&rules, "/home/ana/.factory/agents/rivet/notes.md"), Rights::READ);
        assert_eq!(granted(&rules, "/home/ana/.factory/config.json"), Rights::READ);
    }
}
