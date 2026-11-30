//! Own checkouts: an agent with the "tree" extension on works in a checkout
//! of its project's git repository of its own, on its own branch, so agents
//! working in parallel don't step on each other's edits and builds.
//!
//! A checkout is a git worktree made copy-on-write: Factory registers the
//! worktree without writing any files, clones the files git tracks in the main
//! checkout into it where the filesystem can share blocks (APFS `clonefile`,
//! Linux reflinks), gives it the main checkout's index, then lets git rewrite
//! only the files that differ. Only tracked files: build output, dependencies
//! and anything else git ignores stay out, so making one takes about as long
//! as the repository has files, never as long as its build output (a Rust
//! target/ can hold millions). Where cloning isn't possible it's a plain
//! checkout, which git writes.
//!
//! Checkouts live in `<home>/trees/<agent>/<repository folder name>`, on the
//! branch `<home's name>/<agent>` (`factory/<agent>` for ~/.factory), each with a `<name>.json` beside it saying
//! which repository it belongs to. They persist with the agent; they're
//! removed when it's deleted or the extension is turned off, but only when
//! nothing would be lost: no uncommitted changes, and no commits that aren't
//! in the main checkout's branch.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::programs::Program;

use crate::home::Home;

pub(crate) mod queue;

/// The folder all checkouts are in.
pub(crate) fn trees_dir(home: &Home) -> PathBuf {
    home.root().join("trees")
}

/// An agent's checkout of the repository a folder is in, made or not.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Checkout {
    /// The checkout's top folder.
    pub(crate) tree: PathBuf,
    /// Where the agent works: the same place in the checkout as `source` is
    /// in the repository.
    pub(crate) folder: PathBuf,
    /// The folder it would work in otherwise.
    pub(crate) source: PathBuf,
    /// The main checkout's top folder.
    pub(crate) repo: PathBuf,
    pub(crate) branch: String,
}

/// What `<tree>.json` keeps about a checkout that was made.
#[derive(Serialize, Deserialize)]
struct Record {
    /// The main checkout's top folder, as it was found.
    repo: PathBuf,
    branch: String,
}

/// Why an agent has no checkout.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Unavailable {
    #[error("{0} isn't in a git repository")]
    NotGit(PathBuf),
    #[error("the git repository at {0} holds Claktory's own folder")]
    HoldsFactory(PathBuf),
}

/// The checkout `agent` would have of the repository `source` is in, without
/// making it.
pub(crate) fn plan(home: &Home, agent: &str, source: &Path) -> Result<Checkout, Unavailable> {
    let repo = source.ancestors().find(|dir| dir.join(".git").exists()).ok_or_else(|| Unavailable::NotGit(source.to_path_buf()))?;
    let trees = trees_dir(home);
    // A repository around Factory's home (a home folder kept in git, say)
    // would be cloned into itself.
    if trees.starts_with(repo) || home.root().starts_with(repo) {
        return Err(Unavailable::HoldsFactory(repo.to_path_buf()));
    }
    let name = repo.file_name().map_or_else(|| "repository".into(), |name| name.to_string_lossy().into_owned());
    let tree = trees.join(agent).join(&name);
    let inside = source.strip_prefix(repo).unwrap_or(Path::new(""));
    Ok(Checkout {
        folder: if inside.as_os_str().is_empty() { tree.clone() } else { tree.join(inside) },
        tree,
        source: source.to_path_buf(),
        repo: repo.to_path_buf(),
        branch: format!("{}/{agent}", branch_prefix(home)),
    })
}

/// The first part of a checkout's branch: the Factory's home folder's name,
/// "factory" for ~/.factory and "factory-dev" for ~/.factory-dev, so two
/// Factories working on one repository never take each other's branches.
fn branch_prefix(home: &Home) -> String {
    let name = home.root().file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let name: String = name.trim_start_matches('.').chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
    if name.is_empty() { "factory".to_owned() } else { name }
}

impl Checkout {
    fn record_path(&self) -> PathBuf {
        self.tree.with_extension("json")
    }

    /// Whether it was made, for this repository.
    pub(crate) fn exists(&self) -> bool {
        let Ok(text) = std::fs::read_to_string(self.record_path()) else { return false };
        let Ok(record) = serde_json::from_str::<Record>(&text) else { return false };
        record.repo == self.repo && self.tree.join(".git").is_file()
    }
}

/// Checkouts that couldn't be made, by `tree`, and why: they aren't tried
/// again until the extension is turned on again or Factory restarts.
static FAILED: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());

pub(crate) fn failure(checkout: &Checkout) -> Option<String> {
    let failed = FAILED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    failed.iter().find(|(tree, _)| *tree == checkout.tree).map(|(_, why)| why.clone())
}

fn set_failure(checkout: &Checkout, why: Option<String>) {
    let mut failed = FAILED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    failed.retain(|(tree, _)| *tree != checkout.tree);
    if let Some(why) = why {
        failed.push((checkout.tree.clone(), why));
    }
}

/// Forgets that `agent`'s checkouts couldn't be made, so they're tried again.
pub(crate) fn retry(home: &Home, agent: &str) {
    let dir = trees_dir(home).join(agent);
    FAILED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).retain(|(tree, _)| !tree.starts_with(&dir));
}

/// How a checkout was made.
#[derive(Debug, PartialEq)]
pub(crate) enum Made {
    /// It was there already.
    Existing,
    /// Its tracked files cloned copy-on-write.
    Cloned,
    /// Written out by git: the filesystem can't clone, or the checkout is on
    /// another volume than the repository.
    Plain,
}

/// Makes the checkout if it isn't there. Blocking, for about as long as the
/// repository has tracked files. A failure is remembered (see `failure`).
/// Its git runs as `run` says: as the agent's commands are, since
/// the agent can write the repository it reads.
pub(crate) fn ensure(checkout: &Checkout, run: &Program) -> Result<Made, String> {
    if checkout.exists() {
        return Ok(Made::Existing);
    }
    let made = make(checkout, true, run);
    if let Err(error) = &made {
        set_failure(checkout, Some(error.clone()));
        // Whatever was made of it goes, so the next try starts clean.
        let _ = git(&checkout.repo, &["worktree", "remove", "--force", &checkout.tree.to_string_lossy()], run);
        let _ = std::fs::remove_dir_all(&checkout.tree);
        let _ = git(&checkout.repo, &["worktree", "prune"], run);
    } else {
        set_failure(checkout, None);
    }
    made
}

/// Makes it, cloned where `clone` and the filesystem allow, else plain.
fn make(checkout: &Checkout, clone: bool, run: &Program) -> Result<Made, String> {
    let (repo, tree) = (&checkout.repo, &checkout.tree);
    let base = git(repo, &["rev-parse", "--verify", "-q", "HEAD"], run).map_err(|_| format!("{} has no commits yet", repo.display()))?;
    // Left over from an attempt that didn't finish.
    if tree.exists() {
        let _ = git(repo, &["worktree", "remove", "--force", &tree.to_string_lossy()], run);
        std::fs::remove_dir_all(tree).or_else(ignore_missing).map_err(|error| format!("Can't clear {}: {error}", tree.display()))?;
    }
    let _ = git(repo, &["worktree", "prune"], run);
    let parent = tree.parent().unwrap_or(tree);
    std::fs::create_dir_all(parent).map_err(|error| format!("Can't make {}: {error}", parent.display()))?;
    let path = tree.to_string_lossy();
    // The branch is kept from an earlier checkout that wasn't landed; the
    // work on it carries on.
    let branch_ref = format!("refs/heads/{}", checkout.branch);
    let (start, mut args) = match git(repo, &["rev-parse", "--verify", "-q", &branch_ref], run) {
        Ok(tip) => (tip, vec!["worktree", "add", "--no-checkout", &path, &checkout.branch]),
        Err(_) => (base, vec!["worktree", "add", "--no-checkout", "-b", &checkout.branch, &path, "HEAD"]),
    };
    args.insert(0, "-c");
    args.insert(1, "core.hooksPath=/dev/null");
    git(repo, &args, run)?;
    let made = if clone && same_volume(repo, parent) && clone_tracked(repo, tree, run).is_ok() && copy_index(repo, tree, run).is_ok() {
        Made::Cloned
    } else {
        // Nothing cloned stays: git writes every file.
        clear_except_git(tree)?;
        Made::Plain
    };
    // Rewrites what differs from the branch: the main checkout's uncommitted
    // changes, or the branch's own commits. The clones are new files with the
    // originals' times and sizes, which is all a minimal stat check compares,
    // so git trusts them instead of writing every file again.
    git(tree, &["-c", "core.checkStat=minimal", "reset", "-q", "--hard", &start], run)?;
    let record = Record { repo: repo.clone(), branch: checkout.branch.clone() };
    let text = serde_json::to_string_pretty(&record).map_err(|error| error.to_string())?;
    std::fs::write(checkout.record_path(), text).map_err(|error| format!("Can't write {}: {error}", checkout.record_path().display()))?;
    Ok(made)
}

fn ignore_missing(error: std::io::Error) -> std::io::Result<()> {
    if error.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(error) }
}

#[cfg(windows)]
fn same_volume(a: &Path, b: &Path) -> bool {
    use crate::windows::fs::identity;
    matches!((identity(a), identity(b)), (Ok(a), Ok(b)) if a.volume == b.volume)
}

#[cfg(unix)]
fn same_volume(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev(),
        _ => false,
    }
}

/// Clones the files git tracks in the main checkout into the checkout, as
/// they are there, a few threads at a time. A tracked file that's missing
/// there (deleted, not committed) or a submodule is left to git.
fn clone_tracked(repo: &Path, tree: &Path, run: &Program) -> std::io::Result<()> {
    let listed = run.output(|command| {
        command.args(SAFE_GIT).arg("-C").arg(repo).args(["ls-files", "-z"]);
    })?;
    if !listed.status.success() {
        return Err(std::io::Error::other("git ls-files failed"));
    }
    let files: Vec<&Path> = listed
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(git_path_bytes)
        .collect::<std::io::Result<_>>()?;
    let mut folders: Vec<&Path> = files.iter().filter_map(|file| file.parent()).filter(|folder| !folder.as_os_str().is_empty()).collect();
    folders.sort_unstable();
    folders.dedup();
    for folder in folders {
        std::fs::create_dir_all(tree.join(folder))?;
    }
    let threads = std::thread::available_parallelism().map_or(4, std::num::NonZero::get).min(8);
    std::thread::scope(|scope| {
        let workers: Vec<_> = files
            .chunks(files.len().div_ceil(threads).max(1))
            .map(|chunk| {
                scope.spawn(move || {
                    for file in chunk {
                        let from = repo.join(file);
                        match std::fs::symlink_metadata(&from) {
                            Ok(meta) if meta.is_dir() => continue,
                            Ok(_) => clone(&from, &tree.join(file))?,
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                            Err(error) => return Err(error),
                        }
                    }
                    Ok(())
                })
            })
            .collect();
        workers.into_iter().try_for_each(|worker| worker.join().unwrap_or_else(|_| Err(std::io::Error::other("a clone thread panicked"))))
    })
}

/// Clones a file or symbolic link with `clonefile`, sharing its blocks.
#[cfg(target_os = "macos")]
fn clone(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    unsafe extern "C" {
        fn clonefile(src: *const std::ffi::c_char, dst: *const std::ffi::c_char, flags: u32) -> std::ffi::c_int;
    }
    /// Copy symbolic links themselves, not what they point to.
    const CLONE_NOFOLLOW: u32 = 1;
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both are valid NUL-terminated paths for the call's duration.
    let result = unsafe { clonefile(from.as_ptr(), to.as_ptr(), CLONE_NOFOLLOW) };
    if result == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// Clones a file with a reflink (`FICLONE`), where the filesystem has them
/// (btrfs, XFS…); a symbolic link is made again.
#[cfg(all(unix, not(target_os = "macos")))]
fn clone(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::io::AsRawFd;
    /// `_IOW(0x94, 9, int)`, Linux's FICLONE.
    const FICLONE: libc::c_ulong = 0x4004_9409;
    let meta = std::fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        return std::os::unix::fs::symlink(std::fs::read_link(from)?, to);
    }
    let source = std::fs::File::open(from)?;
    let target = std::fs::File::create(to)?;
    // SAFETY: both descriptors are open for the call's duration.
    if unsafe { libc::ioctl(target.as_raw_fd(), FICLONE as _, source.as_raw_fd()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    target.set_permissions(std::fs::Permissions::from_mode(meta.permissions().mode()))
}

/// No reflinks on NTFS (only ReFS, a Dev Drive's, has block cloning): the
/// checkout is written plain.
#[cfg(windows)]
fn clone(_from: &Path, _to: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "files aren't cloned on Windows"))
}

/// A path as `git ls-files -z` gives it: its bytes on a Mac or Linux.
#[cfg(unix)]
fn git_path_bytes(path: &[u8]) -> std::io::Result<&Path> {
    use std::os::unix::ffi::OsStrExt;
    Ok(Path::new(std::ffi::OsStr::from_bytes(path)))
}

/// On Windows, Git for Windows gives UTF-8.
#[cfg(windows)]
fn git_path_bytes(path: &[u8]) -> std::io::Result<&Path> {
    std::str::from_utf8(path).map(Path::new).map_err(|_| std::io::Error::other("git listed a path that isn't UTF-8"))
}

/// Gives the checkout the main checkout's index, so git sees the cloned
/// files as what they are and rewrites only those that differ.
fn copy_index(repo: &Path, tree: &Path, run: &Program) -> Result<(), String> {
    let from = git_path(repo, "index", run)?;
    let to = git_path(tree, "index", run)?;
    // The checkout's git folder is the repository's, under its worktrees;
    // a `.git` in the checkout pointing elsewhere gets nothing written.
    let worktrees = std::fs::canonicalize(git_path(repo, "worktrees", run)?).map_err(|error| format!("Can't find the checkouts' git folders: {error}"))?;
    if !to.parent().and_then(|parent| std::fs::canonicalize(parent).ok()).is_some_and(|parent| parent.starts_with(&worktrees)) {
        return Err(format!("The checkout's git folder isn't the repository's: {}", to.display()));
    }
    std::fs::copy(&from, &to).map(|_| ()).map_err(|error| format!("Can't copy {}: {error}", from.display()))
}

/// A path in a checkout's git folder (`git rev-parse --git-path`).
fn git_path(dir: &Path, name: &str, run: &Program) -> Result<PathBuf, String> {
    let path = PathBuf::from(git(dir, &["rev-parse", "--git-path", name], run)?);
    Ok(if path.is_absolute() { path } else { dir.join(path) })
}

fn clear_except_git(tree: &Path) -> Result<(), String> {
    let entries = std::fs::read_dir(tree).map_err(|error| format!("Can't read {}: {error}", tree.display()))?;
    for entry in entries.flatten() {
        if entry.file_name() == ".git" {
            continue;
        }
        let path = entry.path();
        let removed =
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
        removed.map_err(|error| format!("Can't remove {}: {error}", path.display()))?;
    }
    Ok(())
}

/// What factoryd's own git runs with: none of what an agent could plant
/// in a repository's config or `.git` that runs a program (hooks, an
/// fsmonitor, the ext transport, an ssh command, a credential helper, a
/// signing program). With agents' commands contained, factoryd's git on an
/// agent's checkout also runs within that agent's bounds (`git`), which
/// holds the rest, such as a filter.
pub(crate) const SAFE_GIT: [&str; 12] = [
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "protocol.ext.allow=never",
    "-c",
    "core.sshCommand=",
    "-c",
    "credential.helper=",
    "-c",
    "gpg.program=",
];

/// Runs git in `dir` as `run` says: for an agent, inside its
/// sandbox, so what it planted in the repository runs within its bounds;
/// outside any while agents' commands are contained, with every filter the
/// repository names emptied (`no_filters`), since git runs those as it
/// writes and reads files. Its output, trimmed, or what it said went wrong.
pub(crate) fn git(dir: &Path, args: &[&str], run: &Program) -> Result<String, String> {
    git_with(dir, args, run, matches!(run, Program::Trusted(_)), &[])
}

/// `git`, with every filter emptied when `filters_off`, and `environment`
/// added to git's own.
pub(crate) fn git_with(
    dir: &Path,
    args: &[&str],
    run: &Program,
    filters_off: bool,
    environment: &[(&str, &std::ffi::OsStr)],
) -> Result<String, String> {
    let filters = if filters_off { no_filters(dir, run)? } else { Vec::new() };
    let output = run
        .output(|command| {
            command.args(SAFE_GIT).arg("-C").arg(dir).args(args).env("GIT_TERMINAL_PROMPT", "0").envs(filters);
            command.envs(environment.iter().copied());
        })
        .map_err(|error| format!("Can't run git: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        let said = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(if said.is_empty() { format!("git {} failed", args.join(" ")) } else { said })
    }
}

/// Every filter `dir`'s git config names, emptied, as git's own environment
/// settings (`GIT_CONFIG_COUNT`, so no name can be misread): git then runs
/// none of them. `run`: the git that reads the config. Refused when git
/// can't say which filters there are, so none runs unread.
pub(crate) fn no_filters(dir: &Path, run: &Program) -> Result<Vec<(String, String)>, String> {
    let output = run
        .output(|command| {
            command.args(SAFE_GIT).arg("-C").arg(dir).args(["config", "-z", "--name-only", "--get-regexp", r"^filter\."]);
        })
        .map_err(|error| format!("Can't run git: {error}"))?;
    // 1: no filter named.
    if !matches!(output.status.code(), Some(0 | 1)) {
        let said = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(format!("git can't read the filters {} names: {said}", dir.display()));
    }
    let names: std::collections::BTreeSet<String> = output
        .stdout
        .split(|byte| *byte == 0)
        .filter_map(|key| std::str::from_utf8(key).ok())
        .filter_map(|key| key.strip_prefix("filter.").and_then(|rest| rest.rsplit_once('.')).map(|(name, _)| name.to_owned()))
        .collect();
    let settings: Vec<(String, &str)> = names
        .iter()
        .flat_map(|name| {
            [("clean", ""), ("smudge", ""), ("process", ""), ("required", "false")].map(|(key, value)| (format!("filter.{name}.{key}"), value))
        })
        .collect();
    let mut environment = vec![("GIT_CONFIG_COUNT".to_owned(), settings.len().to_string())];
    for (n, (key, value)) in settings.into_iter().enumerate() {
        environment.push((format!("GIT_CONFIG_KEY_{n}"), key));
        environment.push((format!("GIT_CONFIG_VALUE_{n}"), value.to_owned()));
    }
    Ok(environment)
}

/// The main checkout's branch, such as "main"; None when it's detached.
pub(crate) fn main_branch(repo: &Path, run: &Program) -> Option<String> {
    git(repo, &["symbolic-ref", "--short", "-q", "HEAD"], run).ok().filter(|branch| !branch.is_empty())
}

/// How many of main's latest commits count when looking for files a landing
/// would put back.
const REWIND_HISTORY: &str = "500";
/// The most rewound files a refusal names.
const REWINDS_SHOWN: usize = 20;

/// The files `tip` would put back, against `main_tip`, to a version main had
/// before (contents a file had in main's recent history, or being absent
/// for one main added since, or there for one it deleted), sorted. A branch
/// squashed onto main from a tree based on an older main does this to every
/// file main changed meanwhile (c9a8000c), and a rebase can't see it: what's
/// rewound is in its own commit. A real revert does it on purpose.
fn rewinds(repo: &Path, main_tip: &str, tip: &str, run: &Program) -> Result<Vec<String>, String> {
    let changed = git(repo, &["diff", "--raw", "-z", "--no-abbrev", "--no-renames", main_tip, tip], run)?;
    let wanted: HashMap<String, String> = raw_entries(&changed).map(|(_, new, path)| (path.to_owned(), new.to_owned())).collect();
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let history = git(repo, &["log", "-n", REWIND_HISTORY, "--raw", "-z", "--no-abbrev", "--no-renames", "--format=", main_tip], run)?;
    let mut had: HashMap<&str, HashSet<&str>> = HashMap::new();
    for (old, new, path) in raw_entries(&history) {
        if wanted.contains_key(path) {
            let versions = had.entry(path).or_default();
            versions.insert(old);
            versions.insert(new);
        }
    }
    let mut rewound: Vec<String> =
        wanted.iter().filter(|(path, new)| had.get(path.as_str()).is_some_and(|versions| versions.contains(new.as_str()))).map(|(path, _)| path.clone()).collect();
    rewound.sort();
    Ok(rewound)
}

/// `git … --raw -z` output's entries: each file's old and new blob (all
/// zeros for none) and path.
fn raw_entries(raw: &str) -> impl Iterator<Item = (&str, &str, &str)> {
    let mut tokens = raw.split('\0');
    std::iter::from_fn(move || {
        loop {
            let token = tokens.next()?;
            let Some(meta) = token.trim_start_matches('\n').strip_prefix(':') else { continue };
            let path = tokens.next()?;
            let fields: Vec<&str> = meta.split(' ').collect();
            if let [_, _, old, new, ..] = fields.as_slice() {
                return Some((*old, *new, path));
            }
        }
    })
}

/// Lands the checkout's branch as it is: fast-forwards the main checkout's
/// branch to it, in the main checkout, or the branch `onto` (`land_onto`).
/// Says what happened, or why it can't. A branch that would put files back
/// to versions main had before is refused unless `allow_rewinds`
/// (`rewinds`). Agents land through the queue (`queue::land`), which
/// rebases first.
#[cfg(test)]
pub(crate) fn land(checkout: &Checkout, onto: Option<&str>, allow_rewinds: bool, run: &Program) -> Result<String, String> {
    if !checkout.exists() {
        return Err("You have no checkout of your own yet.".to_owned());
    }
    if let Some(onto) = onto {
        let tip = git(&checkout.tree, &["rev-parse", "HEAD"], run)?;
        return land_onto(&checkout.repo, onto, &tip, allow_rewinds, onto, run);
    }
    let Some(main) = main_branch(&checkout.repo, run) else {
        return Err(format!("The main checkout, {}, isn't on a branch, so there's nothing to land on.", checkout.repo.display()));
    };
    let tip = git(&checkout.tree, &["rev-parse", "HEAD"], run)?;
    land_tip(&checkout.repo, &main, &tip, allow_rewinds, run)
}

/// Lands the commit `tip`, which the repository holds: fast-forwards its
/// main checkout's branch, `main`, to it, as `land` does, with git run as
/// `run` says.
pub(crate) fn land_tip(repo: &Path, main: &str, tip: &str, allow_rewinds: bool, run: &Program) -> Result<String, String> {
    let before = git(repo, &["rev-parse", "HEAD"], run)?;
    let merge = || {
        git(repo, &["merge", "--ff-only", "-q", tip], run).map(drop).map_err(|said| format!("git refused to fast-forward {main}: {said}"))
    };
    fast_forward(repo, main, main, &before, tip, allow_rewinds, run, merge)
}

/// Lands the commit `tip` on the branch `onto`, which needn't be the main
/// checkout's: one the repository has (it never makes one), which no
/// checkout has checked out, since moving its ref alone would leave that
/// checkout's files behind it. Checked as `land_tip` does; `rebase` is
/// what the agent rebases onto to catch up with it.
pub(crate) fn land_onto(repo: &Path, onto: &str, tip: &str, allow_rewinds: bool, rebase: &str, run: &Program) -> Result<String, String> {
    if main_branch(repo, run).as_deref() == Some(onto) {
        return land_tip(repo, onto, tip, allow_rewinds, run);
    }
    if !crate::computers::repos::plain_branch(onto) {
        return Err(format!("{onto} isn't a branch name tree_land lands on."));
    }
    let head = format!("refs/heads/{onto}");
    let Ok(before) = git(repo, &["rev-parse", "-q", "--verify", &format!("{head}^{{commit}}")], run) else {
        return Err(format!(
            "There's no branch {onto} in {} to land on: tree_land moves a branch that's there, and never makes one.",
            repo.display()
        ));
    };
    if let Some(at) = checked_out(repo, &head, run)? {
        return Err(format!(
            "Not landed: {onto} is checked out in {}, and moving it would leave that checkout's files behind it. Land once it isn't checked out there.",
            at.display()
        ));
    }
    let moved = || {
        git(repo, &["update-ref", &head, tip, &before], run)
            .map(drop)
            .map_err(|said| format!("{onto} moved while you landed ({said}): land again."))
    };
    fast_forward(repo, onto, rebase, &before, tip, allow_rewinds, run, moved)
}

/// The checkout that has `head` (`refs/heads/…`) checked out, if any.
fn checked_out(repo: &Path, head: &str, run: &Program) -> Result<Option<PathBuf>, String> {
    let listed = git(repo, &["worktree", "list", "--porcelain"], run)?;
    let mut at = None;
    for line in listed.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            at = Some(PathBuf::from(path));
        } else if line.strip_prefix("branch ") == Some(head) {
            return Ok(at);
        }
    }
    Ok(None)
}

/// Moves `branch` from `before` to `tip` with `advance`, when that's a
/// fast-forward that puts nothing back (`rewinds`) unless `allow_rewinds`.
#[allow(clippy::too_many_arguments)]
fn fast_forward(
    repo: &Path,
    branch: &str,
    rebase: &str,
    before: &str,
    tip: &str,
    allow_rewinds: bool,
    run: &Program,
    advance: impl FnOnce() -> Result<(), String>,
) -> Result<String, String> {
    if tip == before {
        return Ok(format!("Nothing to land: {branch} is already at your branch's tip."));
    }
    if git(repo, &["merge-base", "--is-ancestor", tip, before], run).is_ok() {
        return Ok(format!("Nothing to land: your branch's commits are already in {branch}."));
    }
    if git(repo, &["merge-base", "--is-ancestor", before, tip], run).is_err() {
        return Err(format!(
            "{branch} has moved on since your branch left it. Rebase onto it first (git rebase {rebase}), test, then land again."
        ));
    }
    let rewound = rewinds(repo, before, tip, run)?;
    if !rewound.is_empty() && !allow_rewinds {
        let mut list: Vec<String> = rewound.iter().take(REWINDS_SHOWN).map(|path| format!("- {path}")).collect();
        if rewound.len() > REWINDS_SHOWN {
            list.push(format!("- and {} more", rewound.len() - REWINDS_SHOWN));
        }
        let (n, them) = if rewound.len() == 1 { ("1 file".to_owned(), "it") } else { (format!("{} files", rewound.len()), "them") };
        return Err(format!(
            "Not landed: your branch would put {n} back to a version {branch} had before, undoing what others landed since:\n{}\n\nIf you didn't mean to change {them}, your commit was probably made from a checkout behind {branch} (a squash with `git reset --soft {rebase}`, say). Go back to your own commits (git reflog), squash onto where your branch started instead (`git reset --soft $(git merge-base HEAD {rebase})`, then commit), rebase onto {rebase}, and land again. If you meant to revert {them}, call tree_land with allow_rewinds: true.",
            list.join("\n")
        ));
    }
    let count = git(repo, &["rev-list", "--count", &format!("{before}..{tip}")], run)?;
    advance()?;
    let s = if count == "1" { "" } else { "s" };
    Ok(format!("Landed {count} commit{s} on {branch} in {}: {}..{}.", repo.display(), short(before), short(tip)))
}

/// Why a checkout wasn't rebased.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Unrebased {
    /// It has changes to files git tracks that aren't committed: some of them.
    Changes(Vec<String>),
    /// These files conflicted, and the rebase was undone.
    Conflicts(Vec<String>),
    /// A rebase or merge is under way in it already.
    Busy,
    Failed(String),
}

impl Unrebased {
    /// Why not, for the agent: `onto` as it rebases onto it.
    pub(crate) fn words(&self, onto: &str) -> String {
        let list = |paths: &[String]| paths.join(", ");
        match self {
            Unrebased::Changes(paths) => format!(
                "your checkout has changes not committed ({}), so Claktory didn't rebase it onto {onto}. Commit them or put them aside, then land again.",
                list(paths)
            ),
            Unrebased::Conflicts(paths) => format!(
                "rebasing onto {onto} had conflicts in {}. Rebase yourself (git rebase {onto}), resolve them, test, and land again.",
                list(paths)
            ),
            Unrebased::Busy => "your checkout is in the middle of a rebase or merge. Finish or abort it, then land again.".to_owned(),
            Unrebased::Failed(said) => format!("rebasing onto {onto} failed: {said}"),
        }
    }
}

/// Rebases the checkout at `tree` (its HEAD) onto `onto`, which its
/// repository holds, unless HEAD has it already: whether it rebased. A
/// rebase that conflicts is undone, and nothing else in the checkout
/// changes; one with changes not committed isn't tried.
pub(crate) fn rebase(tree: &Path, onto: &str, run: &Program) -> Result<bool, Unrebased> {
    if git(tree, &["merge-base", "--is-ancestor", onto, "HEAD"], run).is_ok() {
        return Ok(false);
    }
    let under_way = ["rebase-merge", "rebase-apply", "MERGE_HEAD"].iter().any(|name| git_path(tree, name, run).is_ok_and(|path| path.exists()));
    if under_way {
        return Err(Unrebased::Busy);
    }
    let changed = git(tree, &["status", "--porcelain", "--untracked-files=no"], run).map_err(Unrebased::Failed)?;
    if !changed.is_empty() {
        return Err(Unrebased::Changes(changed.lines().take(10).map(|line| line.get(3..).unwrap_or(line).to_owned()).collect()));
    }
    let mut environment: Vec<(&str, &std::ffi::OsStr)> = vec![("GIT_EDITOR", "true".as_ref())];
    // Commits rewritten need a committer; one the person set stays theirs.
    if git(tree, &["config", "user.email"], run).is_err() {
        environment.extend([("GIT_COMMITTER_NAME", "Claktory".as_ref()), ("GIT_COMMITTER_EMAIL", "claktory@localhost".as_ref())]);
    }
    let rebased = git_with(tree, &["rebase", "-q", onto], run, matches!(run, Program::Trusted(_)), &environment);
    let Err(said) = rebased else { return Ok(true) };
    let conflicts: Vec<String> =
        git(tree, &["diff", "--name-only", "--diff-filter=U"], run).unwrap_or_default().lines().take(20).map(str::to_owned).collect();
    let _ = git(tree, &["rebase", "--abort"], run);
    if conflicts.is_empty() { Err(Unrebased::Failed(said)) } else { Err(Unrebased::Conflicts(conflicts)) }
}

/// Undoes a rebase left under way in the checkout at `tree` (one Claktory
/// started when it stopped).
pub(crate) fn abort_rebase(tree: &Path, run: &Program) {
    if ["rebase-merge", "rebase-apply"].iter().any(|name| git_path(tree, name, run).is_ok_and(|path| path.exists())) {
        let _ = git(tree, &["rebase", "--abort"], run);
    }
}

fn short(sha: &str) -> &str {
    sha.get(..10).unwrap_or(sha)
}

/// Why a checkout can't go without losing work; None when it can.
fn keeps_work(checkout: &Checkout, run: &Program) -> Option<String> {
    match git(&checkout.tree, &["status", "--porcelain"], run) {
        Ok(status) if !status.is_empty() => return Some("it has uncommitted changes".to_owned()),
        Ok(_) => {}
        Err(said) => return Some(format!("git can't read it ({said})")),
    }
    let tip = git(&checkout.tree, &["rev-parse", "HEAD"], run).ok()?;
    let landed = git(&checkout.repo, &["merge-base", "--is-ancestor", &tip, "HEAD"], run).is_ok();
    (!landed).then(|| "it has commits that aren't in the main checkout's branch".to_owned())
}

/// Removes the checkout and its branch if nothing would be lost. Ok(None)
/// when it went (or wasn't there); Ok(Some(why)) when it's kept.
pub(crate) fn remove(checkout: &Checkout, run: &Program) -> Result<Option<String>, String> {
    if !checkout.exists() {
        return Ok(None);
    }
    if let Some(why) = keeps_work(checkout, run) {
        return Ok(Some(why));
    }
    let path = checkout.tree.to_string_lossy();
    git(&checkout.repo, &["worktree", "remove", "--force", &path], run)?;
    let _ = git(&checkout.repo, &["branch", "-q", "-D", &checkout.branch], run);
    let _ = std::fs::remove_dir_all(&checkout.tree);
    let _ = std::fs::remove_file(checkout.record_path());
    Ok(None)
}

/// Removes the checkout whatever it holds, keeping its branch: its work
/// went with its agent to another computer.
pub(crate) fn discard(checkout: &Checkout, run: &Program) -> Result<(), String> {
    let path = checkout.tree.to_string_lossy();
    let _ = git(&checkout.repo, &["worktree", "remove", "--force", &path], run);
    std::fs::remove_dir_all(&checkout.tree)
        .or_else(ignore_missing)
        .map_err(|error| format!("Can't clear {}: {error}", checkout.tree.display()))?;
    let _ = std::fs::remove_file(checkout.record_path());
    let _ = git(&checkout.repo, &["worktree", "prune"], run);
    Ok(())
}

/// Every checkout `agent` has, of any repository.
fn all_of(home: &Home, agent: &str) -> Vec<Checkout> {
    let dir = trees_dir(home).join(agent);
    let Ok(entries) = std::fs::read_dir(&dir) else { return Vec::new() };
    let mut checkouts = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let Some(record) = std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str::<Record>(&text).ok()) else {
            continue;
        };
        let tree = path.with_extension("");
        checkouts.push(Checkout { folder: tree.clone(), tree, source: record.repo.clone(), repo: record.repo, branch: record.branch });
    }
    checkouts
}

/// Removes `agent`'s checkouts that can go without losing work; those kept
/// are logged, with why. Blocking.
pub(crate) fn retire(home: &Home, agent: &str, run: &Program) {
    for checkout in all_of(home, agent) {
        match remove(&checkout, run) {
            Ok(None) => tracing::info!(agent, tree = %checkout.tree.display(), "removed an own checkout"),
            Ok(Some(why)) => {
                tracing::warn!(agent, tree = %checkout.tree.display(), branch = %checkout.branch, why, "kept an own checkout")
            }
            Err(error) => tracing::error!(agent, tree = %checkout.tree.display(), %error, "could not remove an own checkout"),
        }
    }
    let _ = std::fs::remove_dir(trees_dir(home).join(agent));
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    fn plain() -> Program {
        Program::Plain("git".to_owned())
    }

    #[test]
    fn a_checkout_is_planned_for_the_repository_around_the_folder() {
        let home = Home::new(PathBuf::from("/h/.factory"));
        let planned = plan(&home, "builder", Path::new("/nope/surely-not-a-repo")).unwrap_err();
        assert!(matches!(planned, Unavailable::NotGit(_)));
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let checkout = plan(&home, "builder", here).expect("factoryd is in a repository");
        let repo = here.ancestors().nth(2).expect("the repository");
        assert_eq!(checkout.repo, repo);
        assert_eq!(checkout.tree, Path::new("/h/.factory/trees/builder").join(repo.file_name().expect("name")));
        assert_eq!(checkout.folder, checkout.tree.join("crates/factoryd"));
        assert_eq!(checkout.branch, "factory/builder");
        let dev = plan(&Home::new(PathBuf::from("/h/.factory-dev")), "builder", here).expect("plan");
        assert_eq!(dev.branch, "factory-dev/builder", "another Claktory's branches are its own");
    }

    #[test]
    fn a_repository_around_factory_gets_no_checkout() {
        let dir = temp();
        let home = Home::new(dir.join("home/.factory"));
        std::fs::create_dir_all(dir.join("home")).expect("home");
        run(&dir.join("home"), &["git", "init", "-q"]);
        let planned = plan(&home, "builder", &dir.join("home/.factory/workspace/site"));
        assert!(matches!(planned, Err(Unavailable::HoldsFactory(_))), "{planned:?}");
    }

    fn temp() -> PathBuf {
        crate::test_dir::create(&std::env::temp_dir())
    }

    fn run(dir: &Path, command: &[&str]) -> String {
        let output = Command::new(command[0]).args(&command[1..]).current_dir(dir).output().expect("run");
        assert!(output.status.success(), "{command:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn commit(dir: &Path, file: &str, text: &str) {
        std::fs::write(dir.join(file), text).expect("write");
        run(dir, &["git", "add", file]);
        run(dir, &["git", "-c", "user.name=T", "-c", "user.email=t@t", "commit", "-q", "-m", file]);
    }

    /// A repository on main with a commit, an ignored build folder, an
    /// uncommitted change and an untracked file, and a Factory home beside it.
    fn repository() -> (Home, PathBuf) {
        let dir = temp();
        let repo = dir.join("site");
        std::fs::create_dir_all(&repo).expect("repo");
        run(&repo, &["git", "init", "-q", "-b", "main"]);
        // Files as committed, and links as links, whatever Git for Windows
        // was installed with (checkouts share the repository's settings).
        #[cfg(windows)]
        {
            run(&repo, &["git", "config", "core.autocrlf", "false"]);
            run(&repo, &["git", "config", "core.symlinks", "true"]);
        }
        std::fs::write(repo.join(".gitignore"), "target/\n").expect("ignore");
        run(&repo, &["git", "add", ".gitignore"]);
        commit(&repo, "lib.rs", "one\n");
        std::fs::create_dir_all(repo.join("src/deep")).expect("src");
        commit(&repo, "src/deep/mod.rs", "nested\n");
        #[cfg(unix)]
        std::os::unix::fs::symlink("lib.rs", repo.join("link.rs")).expect("symlink");
        // Developer Mode lets this user make one.
        #[cfg(windows)]
        std::os::windows::fs::symlink_file("lib.rs", repo.join("link.rs")).expect("symlink");
        run(&repo, &["git", "add", "link.rs"]);
        run(&repo, &["git", "-c", "user.name=T", "-c", "user.email=t@t", "commit", "-q", "-m", "link"]);
        std::fs::create_dir_all(repo.join("target/debug")).expect("target");
        std::fs::write(repo.join("target/debug/built"), "warm").expect("built");
        std::fs::write(repo.join("lib.rs"), "changed, not committed\n").expect("dirty");
        std::fs::write(repo.join("scratch.txt"), "untracked").expect("untracked");
        (Home::new(dir.join("home")), repo)
    }

    #[test]
    fn a_checkout_is_the_branch_clean_with_only_tracked_files_and_made_once() {
        let (home, repo) = repository();
        let checkout = plan(&home, "builder", &repo).expect("plan");
        assert!(!checkout.exists());
        let made = ensure(&checkout, &plain()).expect("made");
        // APFS clones; elsewhere it depends on the filesystem.
        assert!(made == Made::Cloned || !cfg!(target_os = "macos"), "{made:?}");
        assert!(checkout.exists());
        let tree = &checkout.tree;
        assert_eq!(run(tree, &["git", "branch", "--show-current"]), checkout.branch);
        assert_eq!(run(tree, &["git", "status", "--porcelain"]), "", "clean: the main checkout's own changes stay there");
        assert_eq!(std::fs::read_to_string(tree.join("lib.rs")).expect("lib"), "one\n");
        assert!(!tree.join("scratch.txt").exists());
        assert!(!tree.join("target").exists(), "no build output: what git ignores stays out");
        assert_eq!(std::fs::read_to_string(tree.join("src/deep/mod.rs")).expect("nested"), "nested\n");
        assert!(std::fs::symlink_metadata(tree.join("link.rs")).expect("link").file_type().is_symlink());
        assert_eq!(ensure(&checkout, &plain()).expect("again"), Made::Existing);
        // The main checkout is as it was.
        assert_eq!(std::fs::read_to_string(repo.join("lib.rs")).expect("lib"), "changed, not committed\n");
        assert_eq!(run(&repo, &["git", "branch", "--show-current"]), "main");
    }

    /// Outside any sandbox while agents' commands are contained (an import
    /// whose repository came inside a plain folder, `.git` and all), a
    /// smudge filter and a hook planted in the repository run nothing.
    #[cfg(unix)]
    #[test]
    fn a_planted_filter_and_hook_run_nothing_from_a_trusted_git() {
        let git = crate::programs::trusted_path("git").unwrap_or_else(|| PathBuf::from("/usr/bin/git"));
        let (home, repo) = repository();
        let ran = repo.parent().expect("dir").join("RAN");
        std::fs::write(repo.join(".gitattributes"), "*.rs filter=planted\n").expect("attributes");
        run(&repo, &["git", "add", ".gitattributes"]);
        run(&repo, &["git", "-c", "user.name=T", "-c", "user.email=t@t", "commit", "-q", "-m", "attributes"]);
        let script = |what: &str| format!("sh -c 'echo {what} >> {}; cat' --", ran.display());
        run(&repo, &["git", "config", "filter.planted.smudge", &script("smudge")]);
        run(&repo, &["git", "config", "filter.planted.clean", &script("clean")]);
        run(&repo, &["git", "config", "filter.planted.required", "true"]);
        let hooks = repo.join(".git/hooks");
        std::fs::write(hooks.join("post-checkout"), format!("#!/bin/sh\necho hook >> {}\n", ran.display())).expect("hook");
        std::fs::set_permissions(hooks.join("post-checkout"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).expect("mode");
        let _ = std::fs::remove_file(&ran);
        let checkout = plan(&home, "builder", &repo).expect("plan");
        ensure(&checkout, &Program::Trusted(git)).expect("made");
        assert!(!ran.exists(), "ran: {}", std::fs::read_to_string(&ran).unwrap_or_default());
        assert_eq!(std::fs::read_to_string(checkout.tree.join("lib.rs")).expect("lib"), "one\n");
    }

    /// The person's bar: about two seconds, whatever the build output (this
    /// repository's target/ holds millions of files). By hand, since it makes
    /// a checkout of the repository the test runs in, or FACTORY_TIMING_REPO's,
    /// then removes it.
    #[test]
    #[ignore = "makes a checkout of this repository; run by hand"]
    fn a_checkout_of_this_repository_takes_seconds() {
        let home = Home::new(temp().join(".factory-timing"));
        let repo = std::env::var_os("FACTORY_TIMING_REPO").map_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")), PathBuf::from);
        let checkout = plan(&home, "timing", &repo).expect("plan");
        let started = std::time::Instant::now();
        let made = ensure(&checkout, &plain()).expect("made");
        let took = started.elapsed();
        let files = run(&checkout.tree, &["git", "ls-files"]).lines().count();
        assert_eq!(remove(&checkout, &plain()).expect("remove"), None);
        eprintln!("{made:?} checkout of {files} files in {took:?}");
        // Making files costs about as long as there are of them (0.1-0.2 ms
        // each on APFS): a few hundred take well under a second.
        if files < 5_000 {
            assert!(took < std::time::Duration::from_secs(2), "{took:?}");
        }
    }

    #[test]
    fn where_it_cannot_clone_the_checkout_is_a_plain_one() {
        let (home, repo) = repository();
        let checkout = plan(&home, "builder", &repo).expect("plan");
        assert_eq!(make(&checkout, false, &plain()).expect("made"), Made::Plain);
        assert!(checkout.exists());
        assert_eq!(run(&checkout.tree, &["git", "status", "--porcelain"]), "");
        assert_eq!(std::fs::read_to_string(checkout.tree.join("lib.rs")).expect("lib"), "one\n");
        assert!(!checkout.tree.join("target").exists(), "no build output: git wrote only what it tracks");
    }

    #[test]
    fn work_is_landed_by_fast_forward_and_a_checkout_goes_only_when_nothing_is_lost() {
        let (home, repo) = repository();
        // Landing needs a main checkout whose changes don't collide.
        std::fs::write(repo.join("lib.rs"), "one\n").expect("clean");
        let checkout = plan(&home, "builder", &repo).expect("plan");
        ensure(&checkout, &plain()).expect("made");
        let tree = checkout.tree.clone();

        std::fs::write(tree.join("new.rs"), "work").expect("work");
        assert_eq!(remove(&checkout, &plain()).expect("remove"), Some("it has uncommitted changes".to_owned()));
        run(&tree, &["git", "add", "new.rs"]);
        run(&tree, &["git", "-c", "user.name=T", "-c", "user.email=t@t", "commit", "-q", "-m", "work"]);
        assert_eq!(remove(&checkout, &plain()).expect("remove"), Some("it has commits that aren't in the main checkout's branch".to_owned()));

        // main moved on: rebase first.
        commit(&repo, "other.rs", "theirs");
        let refused = land(&checkout, None, false, &plain()).unwrap_err();
        assert!(refused.contains("Rebase onto it first (git rebase main)"), "{refused}");
        run(&tree, &["git", "-c", "user.name=T", "-c", "user.email=t@t", "rebase", "-q", "main"]);
        let landed = land(&checkout, None, false, &plain()).expect("landed");
        assert!(landed.starts_with("Landed 1 commit on main"), "{landed}");
        assert_eq!(std::fs::read_to_string(repo.join("new.rs")).expect("landed file"), "work");
        assert!(land(&checkout, None, false, &plain()).expect("again").starts_with("Nothing to land"));

        assert_eq!(remove(&checkout, &plain()).expect("remove"), None);
        assert!(!tree.exists() && !checkout.exists());
        assert_eq!(run(&repo, &["git", "branch", "--list", &checkout.branch]), "", "its branch went with it");
    }

    #[test]
    fn work_lands_on_another_branch_only_by_fast_forward_and_only_when_no_checkout_has_it() {
        let (home, repo) = repository();
        std::fs::write(repo.join("lib.rs"), "one\n").expect("clean");
        let checkout = plan(&home, "builder", &repo).expect("plan");
        ensure(&checkout, &plain()).expect("made");
        let tree = checkout.tree.clone();
        commit(&tree, "new.rs", "work");

        let missing = land(&checkout, Some("org"), false, &plain()).unwrap_err();
        assert!(missing.contains("There's no branch org"), "{missing}");
        run(&repo, &["git", "branch", "org", "main"]);
        let landed = land(&checkout, Some("org"), false, &plain()).expect("landed");
        assert!(landed.starts_with("Landed 1 commit on org"), "{landed}");
        assert_eq!(run(&repo, &["git", "rev-parse", "org"]), run(&tree, &["git", "rev-parse", "HEAD"]));
        assert_eq!(run(&repo, &["git", "branch", "--show-current"]), "main");
        assert!(!repo.join("new.rs").exists(), "the main checkout's files stay as they were");

        // org moved on without the agent's branch: not a fast-forward.
        let theirs =
            run(&repo, &["git", "-c", "user.name=T", "-c", "user.email=t@t", "commit-tree", "org^{tree}", "-p", "org", "-m", "theirs"]);
        run(&repo, &["git", "update-ref", "refs/heads/org", &theirs]);
        commit(&tree, "more.rs", "more");
        let refused = land(&checkout, Some("org"), false, &plain()).unwrap_err();
        assert!(refused.contains("org has moved on") && refused.contains("git rebase org"), "{refused}");
        assert_eq!(run(&repo, &["git", "rev-parse", "org"]), theirs);

        // Caught up, but org is checked out in another checkout.
        run(&tree, &["git", "-c", "user.name=T", "-c", "user.email=t@t", "rebase", "-q", "org"]);
        let other = temp().join("org-checkout");
        run(&repo, &["git", "worktree", "add", "-q", &other.to_string_lossy(), "org"]);
        let refused = land(&checkout, Some("org"), false, &plain()).unwrap_err();
        assert!(refused.contains("org is checked out in"), "{refused}");
        assert_eq!(run(&repo, &["git", "rev-parse", "org"]), theirs);
        run(&repo, &["git", "worktree", "remove", "--force", &other.to_string_lossy()]);
        assert!(land(&checkout, Some("org"), false, &plain()).expect("landed").starts_with("Landed 1 commit on org"));

        let odd = land(&checkout, Some("--upload-pack=x"), false, &plain()).unwrap_err();
        assert!(odd.contains("isn't a branch name"), "{odd}");
    }
}
