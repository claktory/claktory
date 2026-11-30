//! The worker's side of agents' own checkouts there: each project
//! repository home sends is a bare repository there (`repos/<key>.git`),
//! holding home's main branch as home last sent it, in bundles; each
//! agent's checkout is a worktree of it (`trees/<agent>/<name>`) on the
//! agent's branch. Home takes a branch back as a bundle too. The worker's
//! git runs as home's does (`crate::trees::SAFE_GIT`), with every filter
//! a repository names emptied and no alternates file (`own_objects`):
//! nothing an agent plants in a repository runs as the worker.

use std::path::{Path, PathBuf};

use iroh::endpoint::{RecvStream, SendStream};

use super::wire;
use crate::programs::Program;
use crate::trees::queue;

/// The most a bundle from home may hold, in bytes.
const BUNDLE_MOST: u64 = 16 * 1024 * 1024 * 1024;

/// What a worker does with branches besides main: 1, it keeps those home
/// sends as `refs/remotes/home/*` (`heads`), and bundles its own with an
/// agent's (`bundle`'s `also`); 2, it also removes an agent's checkout once
/// it came home (`forget`); 3, it rebases an agent's checkout and runs the
/// project's check in it before the branch lands (`prepare`).
pub(crate) const BRANCHES: u32 = 1;
pub(crate) const FORGETS: u32 = 2;
pub(crate) const QUEUES: u32 = 3;

/// The longest check a worker runs, in minutes.
const CHECK_MOST: u32 = 24 * 60;

/// The most of home's branches a repository there keeps.
const FROM_HOME_MOST: usize = 1000;

/// Where home's branches are in a repository there.
pub(crate) const HOME_REFS: &str = "refs/remotes/home/";

/// A name home gave a repository there: what `checkouts::key` makes.
pub(super) fn plain_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 120
        && !key.starts_with('.')
        && key.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// A branch name home gave: letters, digits and `-_./`, no `..`, nothing
/// git reads as an option.
pub(crate) fn plain_branch(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= 200
        && !branch.starts_with(['-', '/', '.'])
        && !branch.ends_with(['/', '.'])
        && !branch.contains("..")
        && !branch.contains("//")
        && !branch.ends_with(".lock")
        && branch.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'/'))
}

/// A commit's full id.
pub(crate) fn commit_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn repo_dir(dir: &Path, key: &str) -> PathBuf {
    dir.join("repos").join(format!("{key}.git"))
}

/// A new file's path in `dir`'s private temporary folder.
pub(super) fn temporary(dir: &Path, what: &str) -> Result<PathBuf, String> {
    let tmp = dir.join("tmp");
    crate::remote::private_dir(&tmp).map_err(|error| error.to_string())?;
    let mut name = [0u8; 8];
    getrandom::fill(&mut name).map_err(|error| error.to_string())?;
    Ok(tmp.join(format!("{what}-{}", crate::encoding::hex(&name))))
}

/// Where the repository `key` stands.
pub(crate) fn state(dir: &Path, key: &str, main: &str, branch: &str) -> wire::RepoState {
    if !(plain_key(key) && plain_branch(main) && plain_branch(branch)) {
        return wire::RepoState::default();
    }
    let repo = repo_dir(dir, key);
    if !repo.join("HEAD").exists() || own_objects(&repo).is_err() {
        return wire::RepoState::default();
    }
    let tip =
        |name: &str| git(&repo, &["rev-parse", "-q", "--verify", &format!("refs/heads/{name}^{{commit}}")]).ok().filter(|id| commit_id(id));
    wire::RepoState { main: tip(main), branch: tip(branch), home: listed(&repo, HOME_REFS, &worker_git()), local: listed(&repo, "refs/heads/", &worker_git()) }
}

/// The branches under `prefix` in `repo` with names Claktory sends, and
/// their commits.
pub(crate) fn listed(repo: &Path, prefix: &str, run: &Program) -> Vec<wire::Head> {
    let refs = git_as(repo, &["for-each-ref", "--format=%(objectname) %(refname)", prefix], run).unwrap_or_default();
    refs.lines()
        .filter_map(|line| line.split_once(' '))
        .filter_map(|(id, name)| Some(wire::Head { name: name.strip_prefix(prefix)?.to_owned(), id: id.to_owned() }))
        .filter(|head| plain_branch(&head.name) && commit_id(&head.id))
        .collect()
}

/// Runs git in `dir` as `git_as` does, with `input` on its standard input.
fn git_input(dir: &Path, args: &[&str], input: &str, run: &Program) -> Result<String, String> {
    use std::io::Write;
    let filters = if filters_off(run) { crate::trees::no_filters(dir, run)? } else { Vec::new() };
    let (reader, mut writer) = std::io::pipe().map_err(|error| format!("Can't run git: {error}"))?;
    let input = input.to_owned();
    let writing = std::thread::spawn(move || writer.write_all(input.as_bytes()));
    let output = run
        .output(|command| {
            command.args(crate::trees::SAFE_GIT).arg("-C").arg(dir).args(worker_args(args)).env("GIT_TERMINAL_PROMPT", "0").envs(filters);
            command.stdin(reader);
        })
        .map_err(|error| format!("Can't run git: {error}"))?;
    let written = writing.join().map_err(|_| "git's input didn't go".to_owned())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    written.map_err(|error| error.to_string())?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Takes a bundle's objects into `repo`, as git checks every object it
/// takes, and none of its refs.
pub(crate) fn take_objects(repo: &Path, bundle: &Path, run: &Program) -> Result<(), String> {
    let file = bundle.to_str().ok_or("That folder isn't a path git takes.")?;
    git_as(repo, &["bundle", "verify", "-q", file], run).map_err(|why| format!("What came isn't a bundle git takes: {why}"))?;
    let mut name = [0u8; 8];
    getrandom::fill(&mut name).map_err(|error| error.to_string())?;
    let scratch = format!("refs/claktory/incoming/{}/", crate::encoding::hex(&name));
    let refspec = format!("+refs/*:{scratch}*");
    let fetched = git_as(repo, &["-c", "fetch.fsckObjects=true", "fetch", "-q", "--no-tags", "--no-write-fetch-head", file, &refspec], run);
    let cleared = set_refs(repo, &scratch, &[], run);
    fetched.and(cleared)
}

/// Those of `ids` that are commits `repo` holds.
pub(crate) fn held(repo: &Path, ids: &[String], run: &Program) -> Result<Vec<String>, String> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let input: String = ids.iter().map(|id| format!("{id}\n")).collect();
    let kinds = git_input(repo, &["cat-file", "--batch-check=%(objecttype)"], &input, run)?;
    Ok(ids.iter().zip(kinds.lines()).filter(|(_, kind)| *kind == "commit").map(|(id, _)| id.clone()).collect())
}

/// Makes the branches under `prefix` in `repo` exactly `heads`: each at
/// its commit, which the repository must hold, and no others.
pub(crate) fn set_refs(repo: &Path, prefix: &str, heads: &[wire::Head], run: &Program) -> Result<(), String> {
    let ids: Vec<String> = heads.iter().map(|head| head.id.clone()).collect();
    let held = held(repo, &ids, run)?;
    if let Some(head) = heads.iter().find(|head| !held.contains(&head.id)) {
        return Err(format!("The branch {} came without its commit.", head.name));
    }
    let had = git_as(repo, &["for-each-ref", "--format=%(objectname) %(refname)", prefix], run)?;
    let had: Vec<(&str, &str)> = had.lines().filter_map(|line| line.split_once(' ')).collect();
    let gone: String = had
        .iter()
        .filter(|(_, name)| !heads.iter().any(|head| name.strip_prefix(prefix) == Some(head.name.as_str())))
        .map(|(_, name)| format!("delete {name}\n"))
        .collect();
    if !gone.is_empty() {
        git_input(repo, &["update-ref", "--stdin"], &gone, run)?;
    }
    let set: String = heads
        .iter()
        .filter(|head| !had.iter().any(|(id, name)| *id == head.id && name.strip_prefix(prefix) == Some(head.name.as_str())))
        .map(|head| format!("update {prefix}{} {}\n", head.name, head.id))
        .collect();
    if !set.is_empty() {
        git_input(repo, &["update-ref", "--stdin"], &set, run)?;
    }
    Ok(())
}

/// RepoHeads: home's branches `heads`, from the bundle the stream carries
/// when `bundle`, as `refs/remotes/home/*`.
pub(crate) async fn heads(dir: &Path, key: &str, heads: Vec<wire::Head>, bundle: bool, receive: &mut RecvStream) -> Result<(), String> {
    let plain = heads.len() <= FROM_HOME_MOST && heads.iter().all(|head| plain_branch(&head.name) && commit_id(&head.id));
    if !(plain_key(key) && plain) {
        return Err("That isn't a repository or branch Claktory makes.".to_owned());
    }
    let file = if bundle {
        let file = temporary(dir, "bundle")?;
        if let Err(error) = wire::receive_file(receive, &file, BUNDLE_MOST).await {
            let _ = std::fs::remove_file(&file);
            return Err(format!("The bundle didn't arrive: {error}"));
        }
        Some(file)
    } else {
        None
    };
    let repo = repo_dir(dir, key);
    let taken = {
        let file = file.clone();
        tokio::task::spawn_blocking(move || {
            if !repo.join("HEAD").exists() {
                return Err("The project's repository isn't there yet.".to_owned());
            }
            own_objects(&repo)?;
            let run = worker_git();
            if let Some(file) = &file {
                take_objects(&repo, file, &run)?;
            }
            set_refs(&repo, HOME_REFS, &heads, &run)
        })
        .await
        .map_err(|error| error.to_string())
        .and_then(|taken| taken)
    };
    if let Some(file) = file {
        let _ = std::fs::remove_file(&file);
    }
    taken
}

/// RepoSync: takes home's main branch from the bundle the stream carries:
/// the agents whose checkouts had it checked out, detached for it.
pub(crate) async fn sync(dir: &Path, key: &str, main: &str, receive: &mut RecvStream) -> wire::Synced {
    let failed = |error: String| wire::Synced { error: Some(error), detached: Vec::new() };
    if !(plain_key(key) && plain_branch(main)) {
        return failed("That isn't a repository or branch name Claktory makes.".to_owned());
    }
    let bundle = match temporary(dir, "bundle") {
        Ok(bundle) => bundle,
        Err(error) => return failed(error),
    };
    let received = wire::receive_file(receive, &bundle, BUNDLE_MOST).await;
    let synced = match received {
        Ok(()) => {
            let (dir, key, main, bundle) = (dir.to_path_buf(), key.to_owned(), main.to_owned(), bundle.clone());
            tokio::task::spawn_blocking(move || take(&dir, &key, &main, &bundle)).await.unwrap_or_else(|error| failed(error.to_string()))
        }
        Err(error) => failed(format!("The bundle didn't arrive: {error}")),
    };
    let _ = std::fs::remove_file(&bundle);
    synced
}

/// Takes main from `bundle`, once the checkouts that hold it are detached:
/// those agents, and why main couldn't be taken if it couldn't.
fn take(dir: &Path, key: &str, main: &str, bundle: &Path) -> wire::Synced {
    let mut detached = Vec::new();
    let taken = (|| {
        let repo = repo_dir(dir, key);
        if !repo.join("HEAD").exists() {
            std::fs::create_dir_all(&repo).map_err(|error| error.to_string())?;
            git(&repo, &["init", "-q", "--bare"])?;
        }
        own_objects(&repo)?;
        let bundle = bundle.to_str().ok_or("The worker's folder isn't a path git takes.")?;
        let outside;
        (detached, outside) = detach(dir, &repo, main)?;
        if let Some(outside) = outside {
            return Err(outside);
        }
        let refspec = format!("+refs/heads/{main}:refs/heads/{main}");
        git(&repo, &["-c", "fetch.fsckObjects=true", "fetch", "-q", "--no-tags", "--no-write-fetch-head", bundle, &refspec])?;
        git(&repo, &["symbolic-ref", "HEAD", &format!("refs/heads/{main}")])?;
        Ok(())
    })();
    wire::Synced { error: taken.err(), detached }
}

/// Main is home's here, so no checkout may hold it checked out (git won't
/// move a branch one does): each of the agents' checkouts that does is
/// detached at its commit, its files and index as they were. The worker
/// writes only in its own folders, so one outside them is left as it is,
/// and main isn't taken. The agents whose checkouts they were, and why main
/// can't be taken when one outside holds it.
fn detach(dir: &Path, repo: &Path, main: &str) -> Result<(Vec<String>, Option<String>), String> {
    let head = format!("refs/heads/{main}");
    let Ok(trees) = std::fs::canonicalize(dir.join("trees")) else { return Ok((Vec::new(), None)) };
    // A checkout whose folder is gone holds nothing.
    git(repo, &["worktree", "prune"])?;
    let listed = git(repo, &["worktree", "list", "--porcelain"])?;
    let mut agents = Vec::new();
    let mut outside = None;
    for block in listed.split("\n\n") {
        let field = |name: &str| block.lines().find_map(|line| line.strip_prefix(name));
        let (Some(path), Some(commit), Some(branch)) = (field("worktree "), field("HEAD "), field("branch ")) else { continue };
        if branch != head || !commit_id(commit) {
            continue;
        }
        let Some(tree) = std::fs::canonicalize(path).ok().filter(|tree| tree.starts_with(&trees)) else {
            outside = Some(format!(
                "A checkout outside Claktory's folder has {main} checked out there ({path}), so {main} can't be brought up to date."
            ));
            continue;
        };
        git(&tree, &["update-ref", "--no-deref", "-m", "Claktory: detached to bring home's main here", "HEAD", commit])?;
        tracing::info!(checkout = %tree.display(), main, "detached a checkout that had main checked out");
        let agent = tree.strip_prefix(&trees).ok().and_then(|rest| rest.iter().next()).and_then(|agent| agent.to_str());
        if let Some(agent) = agent.filter(|agent| super::runs::plain_id(agent)) {
            agents.push(agent.to_owned());
        }
    }
    Ok((agents, outside))
}

/// Worktree: the agent's own checkout there, made once.
pub(crate) fn worktree(dir: &Path, key: &str, agent: &str, name: &str, branch: &str, main: &str, contain: bool) -> Result<(), String> {
    if !(plain_key(key) && plain_key(name) && super::runs::plain_id(agent) && plain_branch(branch) && plain_branch(main)) {
        return Err("That isn't a checkout Claktory makes.".to_owned());
    }
    let repo = repo_dir(dir, key);
    let tree = dir.join("trees").join(agent).join(name);
    super::owned::keep(dir, agent, name, key)?;
    if tree.join(".git").exists() {
        return Ok(());
    }
    own_objects(&repo)?;
    std::fs::create_dir_all(tree.parent().unwrap_or(dir)).map_err(|error| error.to_string())?;
    let path = tree.to_str().ok_or("The worker's folder isn't a path git takes.")?;
    let exists = git(&repo, &["rev-parse", "-q", "--verify", &format!("refs/heads/{branch}")]).is_ok();
    let run = agent_git(dir, agent, &repo, &tree, contain)?;
    if exists {
        git_as(&repo, &["worktree", "add", "-q", "--no-checkout", path, branch], &run)?;
    } else {
        git_as(&repo, &["worktree", "add", "-q", "--no-checkout", "-b", branch, path, main], &run)?;
    }
    check_out(&tree, &run)
}

/// Bundle: answers with the commits of the branch and of the branches
/// `also` that `not` doesn't hold, as a bundle the stream carries after the
/// answer.
pub(crate) async fn bundle(dir: &Path, key: &str, branch: &str, also: &[String], not: &[String], send: &mut SendStream) {
    let plain = plain_branch(branch) && also.len() <= FROM_HOME_MOST && also.iter().all(|name| plain_branch(name));
    let made = if plain_key(key) && plain && not.iter().all(|id| commit_id(id)) {
        let file = temporary(dir, "bundle");
        match file {
            Ok(file) => {
                let repo = repo_dir(dir, key);
                let mut args = vec![
                    "bundle".to_owned(),
                    "create".to_owned(),
                    "-q".to_owned(),
                    file.display().to_string(),
                    format!("refs/heads/{branch}"),
                ];
                args.extend(also.iter().map(|name| format!("refs/heads/{name}")));
                args.extend(not.iter().map(|id| format!("^{id}")));
                let made = tokio::task::spawn_blocking(move || {
                    own_objects(&repo)?;
                    let args: Vec<&str> = args.iter().map(String::as_str).collect();
                    git(&repo, &args)
                })
                .await
                .map_err(|error| error.to_string())
                .and_then(|made| made);
                made.map(|_| file)
            }
            Err(error) => Err(error),
        }
    } else {
        Err("That isn't a branch Claktory makes.".to_owned())
    };
    send_bundle(made, send).await;
}

/// Answers with the bundle made, then sends it; or says why there's none.
async fn send_bundle(made: Result<PathBuf, String>, send: &mut SendStream) {
    match made {
        Ok(file) => {
            if wire::write(send, &wire::Answer::of(Ok(()))).await.is_ok() {
                let _ = wire::send_file(send, &file).await;
            }
            let _ = std::fs::remove_file(&file);
        }
        Err(error) => {
            let _ = wire::write(send, &wire::Answer::of(Err(error))).await;
            let _ = send.finish();
        }
    }
}

/// The ref a checkout's work not committed travels under while it moves.
pub(super) fn work_ref(agent: &str) -> String {
    format!("refs/claktory/work/{agent}")
}

/// The private index `work_commit` makes its commit with: in the checkout
/// itself, so git contained as its agent can write it, and left out of
/// what it adds, with the lock git makes beside it while it writes it.
const WORK_INDEX: &str = ".claktory-work-index";

/// A commit of everything in the checkout `tree` as it is now, on top of
/// its HEAD: changes not committed and files git doesn't ignore, made with
/// an index of its own, so the checkout's own index and branch stay as
/// they are. `run`: the agent's git (`git_as`).
pub(super) fn work_commit(tree: &Path, run: &Program) -> Result<String, String> {
    let index = tree.join(WORK_INDEX);
    let _ = std::fs::remove_file(&index);
    let environment: [(&str, &std::ffi::OsStr); 5] = [
        ("GIT_INDEX_FILE", index.as_os_str()),
        ("GIT_AUTHOR_NAME", "Claktory".as_ref()),
        ("GIT_AUTHOR_EMAIL", "claktory@localhost".as_ref()),
        ("GIT_COMMITTER_NAME", "Claktory".as_ref()),
        ("GIT_COMMITTER_EMAIL", "claktory@localhost".as_ref()),
    ];
    let indexed = |args: &[&str]| crate::trees::git_with(tree, &worker_args(args), run, filters_off(run), &environment);
    let made = (|| {
        indexed(&["read-tree", "HEAD"])?;
        indexed(&["add", "-A", "--", ".", &format!(":(exclude){WORK_INDEX}*")])?;
        let written = indexed(&["write-tree"])?;
        indexed(&["commit-tree", &written, "-p", "HEAD", "-m", "Work not committed, moved by Claktory"])
    })();
    let _ = std::fs::remove_file(&index);
    made.and_then(|id| if commit_id(&id) { Ok(id) } else { Err("git made no commit of the work".to_owned()) })
}

/// Writes the files of a checkout `worktree add --no-checkout` made, by git
/// in the checkout itself: on the agent's branch, so the filters it finds
/// to empty (`filters_off`) are the ones git writing these files reads,
/// those its config names only for that branch (`includeIf "onbranch:…"`)
/// too.
fn check_out(tree: &Path, run: &Program) -> Result<(), String> {
    git_as(tree, &["reset", "-q", "--hard"], run).map(drop)
}

/// Puts the work `work` holds (`work_commit`) into the checkout `tree`,
/// as changes not committed on its branch. `run`: the agent's git.
pub(super) fn apply_work(tree: &Path, work: &str, run: &Program) -> Result<(), String> {
    if !commit_id(work) {
        return Err("That isn't a commit.".to_owned());
    }
    git_as(tree, &["read-tree", "-u", "--reset", work], run)?;
    git_as(tree, &["reset", "-q"], run).map(drop)
}

/// Arrive: the agent's checkout there, from the bundle the stream carries
/// (its branch, and its work not committed under `work_ref`), in place of
/// any it had there.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn arrive(
    dir: &Path,
    key: &str,
    agent: &str,
    name: &str,
    branch: &str,
    work: Option<&str>,
    receive: &mut RecvStream,
    contain: bool,
) -> Result<(), String> {
    if !(plain_key(key) && plain_key(name) && super::runs::plain_id(agent) && plain_branch(branch) && work.is_none_or(commit_id)) {
        return Err("That isn't a checkout Claktory makes.".to_owned());
    }
    let bundle = temporary(dir, "bundle")?;
    let received = wire::receive_file(receive, &bundle, BUNDLE_MOST).await;
    let arrived = match received {
        Ok(()) => {
            let (dir, key, agent, name, branch, work, bundle) = (
                dir.to_path_buf(),
                key.to_owned(),
                agent.to_owned(),
                name.to_owned(),
                branch.to_owned(),
                work.map(str::to_owned),
                bundle.clone(),
            );
            tokio::task::spawn_blocking(move || settle(&dir, &key, &agent, &name, &branch, work.as_deref(), &bundle, contain))
                .await
                .map_err(|error| error.to_string())?
        }
        Err(error) => Err(format!("The checkout didn't arrive: {error}")),
    };
    let _ = std::fs::remove_file(&bundle);
    arrived
}

#[allow(clippy::too_many_arguments)]
fn settle(
    dir: &Path,
    key: &str,
    agent: &str,
    name: &str,
    branch: &str,
    work: Option<&str>,
    bundle: &Path,
    contain: bool,
) -> Result<(), String> {
    let repo = repo_dir(dir, key);
    if !repo.join("HEAD").exists() {
        return Err("The project's repository isn't there yet.".to_owned());
    }
    own_objects(&repo)?;
    let tree = dir.join("trees").join(agent).join(name);
    let path = tree.to_str().ok_or("The worker's folder isn't a path git takes.")?;
    if tree.exists() {
        let _ = git(&repo, &["worktree", "remove", "--force", path]);
        std::fs::remove_dir_all(&tree)
            .or_else(|error| if error.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(error) })
            .map_err(|error| error.to_string())?;
    }
    let _ = git(&repo, &["worktree", "prune"]);
    let file = bundle.to_str().ok_or("The worker's folder isn't a path git takes.")?;
    let head = format!("+refs/heads/{branch}:refs/heads/{branch}");
    let mut args = vec!["-c", "fetch.fsckObjects=true", "fetch", "-q", "--no-tags", "--no-write-fetch-head", file, &head];
    let moved = work_ref(agent);
    if work.is_some() {
        args.push(&moved);
    }
    git(&repo, &args)?;
    std::fs::create_dir_all(tree.parent().unwrap_or(dir)).map_err(|error| error.to_string())?;
    super::owned::keep(dir, agent, name, key)?;
    let run = agent_git(dir, agent, &repo, &tree, contain)?;
    git_as(&repo, &["worktree", "add", "-q", "--no-checkout", path, branch], &run)?;
    check_out(&tree, &run)?;
    if let Some(work) = work {
        apply_work(&tree, work, &run)?;
    }
    Ok(())
}

/// Depart: the agent's checkout there as a bundle, after the answer: its
/// branch, and its work not committed under `work_ref`, without what `not`
/// holds.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn depart(
    dir: &Path,
    key: &str,
    agent: &str,
    name: &str,
    branch: &str,
    not: &[String],
    send: &mut SendStream,
    contain: bool,
) {
    let checked =
        plain_key(key) && plain_key(name) && super::runs::plain_id(agent) && plain_branch(branch) && not.iter().all(|id| commit_id(id));
    let made = if checked {
        let (dir, key, agent, name, branch, not) =
            (dir.to_path_buf(), key.to_owned(), agent.to_owned(), name.to_owned(), branch.to_owned(), not.to_vec());
        tokio::task::spawn_blocking(move || pack(&dir, &key, &agent, &name, &branch, &not, contain))
            .await
            .map_err(|error| error.to_string())
            .and_then(|made| made)
    } else {
        Err("That isn't a checkout Claktory makes.".to_owned())
    };
    send_bundle(made, send).await;
}

fn pack(dir: &Path, key: &str, agent: &str, name: &str, branch: &str, not: &[String], contain: bool) -> Result<PathBuf, String> {
    let repo = repo_dir(dir, key);
    let tree = dir.join("trees").join(agent).join(name);
    if !tree.join(".git").exists() {
        return Err("There's no checkout of the agent's there.".to_owned());
    }
    own_objects(&repo)?;
    let work = work_commit(&tree, &agent_git(dir, agent, &repo, &tree, contain)?)?;
    let moved = work_ref(agent);
    git(&repo, &["update-ref", &moved, &work])?;
    let file = temporary(dir, "bundle")?;
    let path = file.to_str().ok_or("The worker's folder isn't a path git takes.")?.to_owned();
    let head = format!("refs/heads/{branch}");
    let made = bundle_checkout(&repo, &path, &head, &moved, not, &worker_git());
    let _ = git(&repo, &["update-ref", "-d", &moved]);
    made.map(|_| file)
}

/// Bundles a checkout's `branch` and its `work` (a commit on it, or the
/// branch itself) into `file`, without what the other side holds (`known`).
/// A branch the other side's commits already reach (a fresh agent's, at
/// main) would leave git nothing to send for it, and git leaves such a ref
/// out: then the branch goes with its own commit, only its parents left out.
/// `run`: the git for a repository its agents share.
pub(crate) fn bundle_checkout(repo: &Path, file: &str, branch: &str, work: &str, known: &[String], run: &Program) -> Result<String, String> {
    let git = |args: &[&str]| git_as(repo, args, run);
    let reached = known.iter().any(|id| git(&["merge-base", "--is-ancestor", branch, id]).is_ok());
    let left_out: Vec<String> = if reached {
        git(&["rev-parse", &format!("{branch}^@")])?.lines().map(|parent| format!("^{}", parent.trim())).collect()
    } else {
        known.iter().map(|id| format!("^{id}")).collect()
    };
    let mut args = vec!["bundle", "create", "-q", file, branch, work];
    args.extend(left_out.iter().map(String::as_str));
    git(&args)
}

/// Forget: removes the agent's checkout there and its branch, which came
/// home with it; the project's repository there stays, for the others.
pub(crate) fn forget(dir: &Path, key: &str, agent: &str, name: &str, branch: &str) -> Result<(), String> {
    if !(plain_key(key) && plain_key(name) && super::runs::plain_id(agent) && plain_branch(branch)) {
        return Err("That isn't a checkout Claktory makes.".to_owned());
    }
    let repo = repo_dir(dir, key);
    let tree = dir.join("trees").join(agent).join(name);
    let path = tree.to_str().ok_or("The worker's folder isn't a path git takes.")?;
    if repo.join("HEAD").exists() {
        let _ = git(&repo, &["worktree", "remove", "--force", path]);
    }
    std::fs::remove_dir_all(&tree)
        .or_else(|error| if error.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(error) })
        .map_err(|error| error.to_string())?;
    let _ = std::fs::remove_dir(dir.join("trees").join(agent));
    if repo.join("HEAD").exists() {
        let _ = git(&repo, &["worktree", "prune"]);
        let _ = git(&repo, &["branch", "-D", "-q", branch]);
    }
    Ok(())
}

/// Prepare: rebases the agent's checkout there onto main, or home's branch
/// `onto`, and runs the project's check in it, as home does for a
/// checkout of its own (`queue::prepare`), with this computer's PATH: its
/// git and the check contained as the agent's commands there are when
/// `contain`, refused when this computer can't contain them now.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn prepare(
    dir: &Path,
    key: &str,
    agent: &str,
    name: &str,
    main: &str,
    onto: Option<&str>,
    check: Option<queue::Check>,
    cancel: &tokio_util::sync::CancellationToken,
    contain: bool,
) -> queue::Prepared {
    if !(plain_key(key) && plain_key(name) && super::runs::plain_id(agent) && plain_branch(main) && onto.is_none_or(plain_branch)) {
        return queue::Prepared::Failed("that isn't a checkout Claktory makes.".to_owned());
    }
    let tree = dir.join("trees").join(agent).join(name);
    if !tree.join(".git").exists() {
        return queue::Prepared::Failed("your checkout isn't on that computer any more.".to_owned());
    }
    let onto = onto.map_or_else(|| format!("refs/heads/{main}"), |onto| format!("{HOME_REFS}{onto}"));
    let check = check.map(|check| queue::Check { minutes: check.minutes.clamp(1, CHECK_MOST), ..check });
    let path = std::env::var("PATH").unwrap_or_default();
    let repo = repo_dir(dir, key);
    let run = {
        let (dir, agent, tree) = (dir.to_path_buf(), agent.to_owned(), tree.clone());
        tokio::task::spawn_blocking(move || own_objects(&repo).and_then(|()| agent_git(&dir, &agent, &repo, &tree, contain)))
            .await
            .unwrap_or_else(|error| Err(error.to_string()))
    };
    let run = match run {
        Ok(run) => run,
        Err(why) => return queue::Prepared::Failed(format!("{}: {why}", factory_agent::sandbox::REFUSED)),
    };
    queue::prepare(&tree, &onto, check.as_ref(), agent, &path, cancel, || {}, &run).await
}

/// Seeds the agent's task numbers there: its next task comes after `after`,
/// the last it had elsewhere, so no id it used is used again.
pub(crate) fn tasks_after(dir: &Path, agent: &str, after: u64) -> Result<(), String> {
    if !super::runs::plain_id(agent) {
        return Err("That isn't an agent of Claktory's.".to_owned());
    }
    seed_tasks(&dir.join("agents").join(agent).join("tasks"), after).map_err(|error| error.to_string())
}

/// Seeds the task numbers in the folder `tasks`, in the agent's folder:
/// the next comes after `after`. Never through a link the agent left there.
pub(super) fn seed_tasks(tasks: &Path, after: u64) -> std::io::Result<()> {
    let own = factory_agent::own_files::OwnFolder::new(tasks.parent().unwrap_or(tasks));
    own.create_dir_all(tasks)?;
    if after > factory_agent::tools::task_logs::pruned(tasks) {
        own.replace(&tasks.join(factory_agent::tools::task_logs::PRUNED), format!("{after}\n").as_bytes(), None)?;
    }
    Ok(())
}

/// Whether git, run as `run`, runs with every filter emptied: always, but
/// inside an agent's sandbox, where what the repository names runs as that
/// agent could run it.
fn filters_off(run: &Program) -> bool {
    !matches!(run, Program::Contained(..))
}

/// git as computers/ runs it in an agent's checkout or a repository its
/// agents share (`filters_off`).
pub(super) fn git_as(dir: &Path, args: &[&str], run: &Program) -> Result<String, String> {
    crate::trees::git_with(dir, &worker_args(args), run, filters_off(run), &[])
}

/// `args` for git there: never into a submodule, whose own config the
/// filters emptied (`filters_off`) never read, and through no transport but
/// a file's, the bundles home sends: a repository's `url.<x>.insteadOf`
/// could otherwise turn a fetch into a run of a remote helper.
fn worker_args<'a>(args: &[&'a str]) -> Vec<&'a str> {
    ["-c", "submodule.recurse=false", "-c", "protocol.allow=never", "-c", "protocol.file.allow=always"]
        .into_iter()
        .chain(args.iter().copied())
        .collect()
}

/// The worker's git: on its PATH, outside any sandbox, so with no filter
/// run.
fn worker_git() -> Program {
    Program::Plain("git".to_owned())
}

/// The worker's git for what one agent's checkout `tree` of `repo` does
/// (adding it, its work committed or put back): contained as that agent's
/// commands there are, writing only the checkout and its repository;
/// refused when this computer can't contain it now.
fn agent_git(dir: &Path, agent: &str, repo: &Path, tree: &Path, contain: bool) -> Result<Program, String> {
    crate::sandbox::worker_git(dir, agent, &[repo.to_path_buf(), tree.to_path_buf()], contain)
}

/// Runs the worker's git in `dir`, for what its agents share.
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    git_as(dir, args, &worker_git())
}

/// A repository there takes objects only from itself: an alternates file
/// an agent wrote would have the worker's git read another project's
/// repository. Removed before the worker's git runs in it.
fn own_objects(repo: &Path) -> Result<(), String> {
    for file in ["alternates", "http-alternates"] {
        let path = repo.join("objects").join("info").join(file);
        match std::fs::remove_file(&path) {
            Ok(()) => tracing::warn!(path = %path.display(), "removed an alternates file from a repository there"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("Can't remove {}: {error}", path.display())),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_worker_takes_only_names_claktory_makes() {
        for good in ["main", "factory/mei", "factory-dev/build-2", "release_1.2"] {
            assert!(plain_branch(good), "{good}");
        }
        for bad in ["", "-x", "--upload-pack=sh", "a..b", "/main", "main/", "a//b", "x.lock", "a b", "main^", "a:b", ".hidden"] {
            assert!(!plain_branch(bad), "{bad}");
        }
        assert!(plain_key("factory-1a2b3c4d") && !plain_key("../x") && !plain_key(".git") && !plain_key("a/b"));
        assert!(commit_id(&"a".repeat(40)) && !commit_id("HEAD") && !commit_id(&"g".repeat(40)));
    }

    fn run(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?}");
    }

    /// A worker's folder with the project repository `p` there, its main
    /// holding one file.
    fn worker_with_repo(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("claktory-repos-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let source = dir.join("source");
        std::fs::create_dir_all(&source).expect("source");
        run(&source, &["init", "-q", "-b", "main"]);
        std::fs::write(source.join("notes.txt"), "kept\n").expect("file");
        run(&source, &["add", "notes.txt"]);
        run(&source, &["commit", "-q", "-m", "first"]);
        let repo = repo_dir(&dir, "p");
        std::fs::create_dir_all(repo.parent().expect("repos")).expect("repos");
        run(&dir, &["clone", "-q", "--bare", source.to_str().expect("path"), repo.to_str().expect("path")]);
        (dir, repo)
    }

    #[test]
    fn a_filter_planted_in_a_shared_repository_never_runs_as_the_worker() {
        let (dir, repo) = worker_with_repo("filter");
        let ran = dir.join("ran");
        let command = format!("touch {}; cat", ran.display());
        run(&repo, &["config", "filter.x.smudge", &command]);
        run(&repo, &["config", "filter.x.clean", &command]);
        std::fs::create_dir_all(repo.join("info")).expect("info");
        std::fs::write(repo.join("info/attributes"), "* filter=x\n").expect("attributes");

        worktree(&dir, "p", "mei", "p", "factory/mei", "main", false).expect("made");
        let tree = dir.join("trees/mei/p");
        assert_eq!(std::fs::read_to_string(tree.join("notes.txt")).expect("checked out"), "kept\n");
        std::fs::write(tree.join("notes.txt"), "changed\n").expect("changed");
        let run = agent_git(&dir, "mei", &repo, &tree, false).expect("the worker's git");
        let work = work_commit(&tree, &run).expect("committed");
        let carried = git_as(&tree, &["ls-tree", "-r", "--name-only", &work], &run).expect("its files");
        assert_eq!(carried, "notes.txt", "the work carries only the checkout's files");
        apply_work(&tree, &work, &run).expect("put back");
        assert!(!ran.exists(), "the planted filter ran as the worker");
        assert!(!tree.join(WORK_INDEX).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_filter_a_repository_there_names_only_for_agents_branches_never_runs_as_the_worker() {
        let (dir, repo) = worker_with_repo("onbranch");
        let ran = dir.join("ran");
        let included = dir.join("branch.config");
        let command = format!("touch {}; cat", ran.display());
        std::fs::write(&included, format!("[filter \"x\"]\n\tsmudge = {command}\n\tclean = {command}\n")).expect("included");
        run(&repo, &["config", "includeIf.onbranch:factory/**.path", included.to_str().expect("path")]);
        std::fs::create_dir_all(repo.join("info")).expect("info");
        std::fs::write(repo.join("info/attributes"), "* filter=x\n").expect("attributes");

        worktree(&dir, "p", "mei", "p", "factory/mei", "main", false).expect("made");
        let tree = dir.join("trees/mei/p");
        assert_eq!(std::fs::read_to_string(tree.join("notes.txt")).expect("checked out"), "kept\n");
        let run = agent_git(&dir, "mei", &repo, &tree, false).expect("the worker's git");
        std::fs::write(tree.join("notes.txt"), "changed\n").expect("changed");
        let work = work_commit(&tree, &run).expect("committed");
        apply_work(&tree, &work, &run).expect("put back");
        assert!(!ran.exists(), "the filter named for the agent's branch ran as the worker");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_repository_there_never_turns_a_bundle_from_home_into_another_transport() {
        let (dir, repo) = worker_with_repo("transport");
        let bundle = dir.join("home.bundle");
        run(&dir.join("source"), &["bundle", "create", "-q", bundle.to_str().expect("path"), "main"]);
        let fine = take(&dir, "p", "main", &bundle);
        assert!(fine.error.is_none(), "{fine:?}");
        let folder = format!("{}/", dir.display());
        run(&repo, &["config", "url.foo::.insteadOf", &folder]);
        let refused = take(&dir, "p", "main", &bundle).error.expect("the helper's transport");
        assert!(refused.contains("transport 'foo' not allowed"), "{refused}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_alternates_file_in_a_repository_there_is_removed_before_git_reads_it() {
        let (dir, repo) = worker_with_repo("alternates");
        let alternates = repo.join("objects/info/alternates");
        std::fs::create_dir_all(alternates.parent().expect("info")).expect("info");
        std::fs::write(&alternates, "/elsewhere/objects\n").expect("planted");
        let state = state(&dir, "p", "main", "factory/mei");
        assert!(state.main.is_some_and(|id| commit_id(&id)));
        assert!(!alternates.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_branch_the_other_side_has_already_goes_in_the_bundle() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
        let dir = std::env::temp_dir().join(format!("repos-bundle-{}-{nanos}", std::process::id()));
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let run = |args: &[&str]| git(&repo, args).unwrap();
        run(&["init", "-q", "-b", "main"]);
        let commit = |name: &str| {
            std::fs::write(repo.join(name), name).unwrap();
            run(&["add", name]);
            run(&["-c", "user.name=T", "-c", "user.email=t@t", "commit", "-q", "-m", name]);
            run(&["rev-parse", "HEAD"]).trim().to_owned()
        };
        commit("one");
        let main = commit("two");
        let file = |name: &str| dir.join(name).display().to_string();
        let heads = |file: &str| run(&["bundle", "list-heads", file]);
        // The commits a bundle says it needs the other side to have.
        let needs = |file: &str| -> Vec<String> {
            let bytes = std::fs::read(file).unwrap();
            let header = String::from_utf8_lossy(&bytes[..bytes.windows(2).position(|pair| pair == b"\n\n").unwrap()]).into_owned();
            header.lines().filter_map(|line| line.strip_prefix('-')).map(|line| line.split(' ').next().unwrap().to_owned()).collect()
        };

        // At main, with nothing of its own: the branch still goes.
        run(&["branch", "home/mei", &main]);
        bundle_checkout(&repo, &file("fresh"), "refs/heads/home/mei", "refs/heads/home/mei", std::slice::from_ref(&main), &worker_git()).expect("bundled");
        assert!(heads(&file("fresh")).contains(&format!("{main} refs/heads/home/mei")), "{}", heads(&file("fresh")));
        let one = run(&["rev-parse", "HEAD~1"]).trim().to_owned();
        assert_eq!(needs(&file("fresh")), [one], "only its parent left out");
        // Behind main, with work not committed (a commit on it): both go.
        let behind = run(&["rev-parse", "HEAD~1"]).trim().to_owned();
        run(&["branch", "-f", "home/mei", &behind]);
        run(&["update-ref", "refs/claktory/work", &main]);
        bundle_checkout(&repo, &file("behind"), "refs/heads/home/mei", "refs/claktory/work", std::slice::from_ref(&main), &worker_git()).expect("bundled");
        let listed = heads(&file("behind"));
        assert!(listed.contains(&format!("{behind} refs/heads/home/mei")) && listed.contains("refs/claktory/work"), "{listed}");
        // Ahead of main: only what main doesn't hold.
        run(&["checkout", "-q", "-b", "ahead"]);
        let ahead = commit("three");
        bundle_checkout(&repo, &file("ahead"), "refs/heads/ahead", "refs/heads/ahead", std::slice::from_ref(&main), &worker_git()).expect("bundled");
        assert!(heads(&file("ahead")).contains(&ahead));
        assert_eq!(needs(&file("ahead")), std::slice::from_ref(&main), "only what main doesn't hold");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
