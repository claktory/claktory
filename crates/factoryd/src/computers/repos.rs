//! The worker's side of agents' own checkouts there: each project
//! repository home sends is a bare repository there (`repos/<key>.git`),
//! holding home's main branch as home last sent it, in bundles; each
//! agent's checkout is a worktree of it (`trees/<agent>/<name>`) on the
//! agent's branch. Home takes a branch back as a bundle too. The worker's
//! git runs as home's does (`crate::trees::SAFE_GIT`): nothing an agent
//! plants in a repository runs as the worker.

use std::path::{Path, PathBuf};

use iroh::endpoint::{RecvStream, SendStream};

use super::wire;
use crate::trees::{git, queue};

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
fn plain_key(key: &str) -> bool {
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

fn repo_dir(dir: &Path, key: &str) -> PathBuf {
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
    if !repo.join("HEAD").exists() {
        return wire::RepoState::default();
    }
    let tip =
        |name: &str| git(&repo, &["rev-parse", "-q", "--verify", &format!("refs/heads/{name}^{{commit}}")]).ok().filter(|id| commit_id(id));
    wire::RepoState { main: tip(main), branch: tip(branch), home: listed(&repo, HOME_REFS), local: listed(&repo, "refs/heads/") }
}

/// The branches under `prefix` in `repo` with names Claktory sends, and
/// their commits.
pub(crate) fn listed(repo: &Path, prefix: &str) -> Vec<wire::Head> {
    let refs = git(repo, &["for-each-ref", "--format=%(objectname) %(refname)", prefix]).unwrap_or_default();
    refs.lines()
        .filter_map(|line| line.split_once(' '))
        .filter_map(|(id, name)| Some(wire::Head { name: name.strip_prefix(prefix)?.to_owned(), id: id.to_owned() }))
        .filter(|head| plain_branch(&head.name) && commit_id(&head.id))
        .collect()
}

/// Runs git in `dir` as `git` does, with `input` on its standard input.
pub(crate) fn git_input(dir: &Path, args: &[&str], input: &str) -> Result<String, String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = crate::trees::git_command(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Can't run git: {error}"))?;
    let mut stdin = child.stdin.take().ok_or("git took no input")?;
    let input = input.to_owned();
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let output = child.wait_with_output().map_err(|error| format!("Can't run git: {error}"))?;
    let written = writer.join().map_err(|_| "git's input didn't go".to_owned())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    written.map_err(|error| error.to_string())?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Takes a bundle's objects into `repo`, as git checks every object it
/// takes, and none of its refs.
pub(crate) fn take_objects(repo: &Path, bundle: &Path) -> Result<(), String> {
    let file = bundle.to_str().ok_or("That folder isn't a path git takes.")?;
    git(repo, &["bundle", "verify", "-q", file]).map_err(|why| format!("What came isn't a bundle git takes: {why}"))?;
    let mut name = [0u8; 8];
    getrandom::fill(&mut name).map_err(|error| error.to_string())?;
    let scratch = format!("refs/claktory/incoming/{}/", crate::encoding::hex(&name));
    let refspec = format!("+refs/*:{scratch}*");
    let fetched = git(repo, &["-c", "fetch.fsckObjects=true", "fetch", "-q", "--no-tags", "--no-write-fetch-head", file, &refspec]);
    let cleared = set_refs(repo, &scratch, &[]);
    fetched.and(cleared)
}

/// Those of `ids` that are commits `repo` holds.
pub(crate) fn held(repo: &Path, ids: &[String]) -> Result<Vec<String>, String> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let input: String = ids.iter().map(|id| format!("{id}\n")).collect();
    let kinds = git_input(repo, &["cat-file", "--batch-check=%(objecttype)"], &input)?;
    Ok(ids.iter().zip(kinds.lines()).filter(|(_, kind)| *kind == "commit").map(|(id, _)| id.clone()).collect())
}

/// Makes the branches under `prefix` in `repo` exactly `heads`: each at
/// its commit, which the repository must hold, and no others.
pub(crate) fn set_refs(repo: &Path, prefix: &str, heads: &[wire::Head]) -> Result<(), String> {
    let ids: Vec<String> = heads.iter().map(|head| head.id.clone()).collect();
    let held = held(repo, &ids)?;
    if let Some(head) = heads.iter().find(|head| !held.contains(&head.id)) {
        return Err(format!("The branch {} came without its commit.", head.name));
    }
    let had = git(repo, &["for-each-ref", "--format=%(objectname) %(refname)", prefix])?;
    let had: Vec<(&str, &str)> = had.lines().filter_map(|line| line.split_once(' ')).collect();
    let gone: String = had
        .iter()
        .filter(|(_, name)| !heads.iter().any(|head| name.strip_prefix(prefix) == Some(head.name.as_str())))
        .map(|(_, name)| format!("delete {name}\n"))
        .collect();
    if !gone.is_empty() {
        git_input(repo, &["update-ref", "--stdin"], &gone)?;
    }
    let set: String = heads
        .iter()
        .filter(|head| !had.iter().any(|(id, name)| *id == head.id && name.strip_prefix(prefix) == Some(head.name.as_str())))
        .map(|head| format!("update {prefix}{} {}\n", head.name, head.id))
        .collect();
    if !set.is_empty() {
        git_input(repo, &["update-ref", "--stdin"], &set)?;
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
            if let Some(file) = &file {
                take_objects(&repo, file)?;
            }
            set_refs(&repo, HOME_REFS, &heads)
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
pub(crate) fn worktree(dir: &Path, key: &str, agent: &str, name: &str, branch: &str, main: &str) -> Result<(), String> {
    if !(plain_key(key) && plain_key(name) && super::runs::plain_id(agent) && plain_branch(branch) && plain_branch(main)) {
        return Err("That isn't a checkout Claktory makes.".to_owned());
    }
    let repo = repo_dir(dir, key);
    let tree = dir.join("trees").join(agent).join(name);
    if tree.join(".git").exists() {
        return Ok(());
    }
    std::fs::create_dir_all(tree.parent().unwrap_or(dir)).map_err(|error| error.to_string())?;
    let path = tree.to_str().ok_or("The worker's folder isn't a path git takes.")?;
    let exists = git(&repo, &["rev-parse", "-q", "--verify", &format!("refs/heads/{branch}")]).is_ok();
    if exists {
        git(&repo, &["worktree", "add", "-q", path, branch])?;
    } else {
        git(&repo, &["worktree", "add", "-q", "-b", branch, path, main])?;
    }
    Ok(())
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

/// Runs git in `dir` as home runs it, with a private index of its own.
fn git_indexed(dir: &Path, index: &Path, args: &[&str]) -> Result<String, String> {
    let output = crate::trees::git_command(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_INDEX_FILE", index)
        .env("GIT_AUTHOR_NAME", "Claktory")
        .env("GIT_AUTHOR_EMAIL", "claktory@localhost")
        .env("GIT_COMMITTER_NAME", "Claktory")
        .env("GIT_COMMITTER_EMAIL", "claktory@localhost")
        .output()
        .map_err(|error| format!("Can't run git: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

/// A commit of everything in the checkout `tree` as it is now, on top of
/// its HEAD: changes not committed and files git doesn't ignore, made with
/// an index of its own in `scratch`, so the checkout's own index and
/// branch stay as they are.
pub(super) fn work_commit(tree: &Path, scratch: &Path) -> Result<String, String> {
    let index = temporary(scratch, "index")?;
    let made = (|| {
        git_indexed(tree, &index, &["read-tree", "HEAD"])?;
        git_indexed(tree, &index, &["add", "-A"])?;
        let written = git_indexed(tree, &index, &["write-tree"])?;
        git_indexed(tree, &index, &["commit-tree", &written, "-p", "HEAD", "-m", "Work not committed, moved by Claktory"])
    })();
    let _ = std::fs::remove_file(&index);
    made.and_then(|id| if commit_id(&id) { Ok(id) } else { Err("git made no commit of the work".to_owned()) })
}

/// Puts the work `work` holds (`work_commit`) into the checkout `tree`,
/// as changes not committed on its branch.
pub(super) fn apply_work(tree: &Path, work: &str) -> Result<(), String> {
    if !commit_id(work) {
        return Err("That isn't a commit.".to_owned());
    }
    git(tree, &["read-tree", "-u", "--reset", work])?;
    git(tree, &["reset", "-q"]).map(drop)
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
            tokio::task::spawn_blocking(move || settle(&dir, &key, &agent, &name, &branch, work.as_deref(), &bundle))
                .await
                .map_err(|error| error.to_string())?
        }
        Err(error) => Err(format!("The checkout didn't arrive: {error}")),
    };
    let _ = std::fs::remove_file(&bundle);
    arrived
}

fn settle(dir: &Path, key: &str, agent: &str, name: &str, branch: &str, work: Option<&str>, bundle: &Path) -> Result<(), String> {
    let repo = repo_dir(dir, key);
    if !repo.join("HEAD").exists() {
        return Err("The project's repository isn't there yet.".to_owned());
    }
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
    git(&repo, &["worktree", "add", "-q", path, branch])?;
    if let Some(work) = work {
        apply_work(&tree, work)?;
    }
    Ok(())
}

/// Depart: the agent's checkout there as a bundle, after the answer: its
/// branch, and its work not committed under `work_ref`, without what `not`
/// holds.
pub(crate) async fn depart(dir: &Path, key: &str, agent: &str, name: &str, branch: &str, not: &[String], send: &mut SendStream) {
    let checked =
        plain_key(key) && plain_key(name) && super::runs::plain_id(agent) && plain_branch(branch) && not.iter().all(|id| commit_id(id));
    let made = if checked {
        let (dir, key, agent, name, branch, not) =
            (dir.to_path_buf(), key.to_owned(), agent.to_owned(), name.to_owned(), branch.to_owned(), not.to_vec());
        tokio::task::spawn_blocking(move || pack(&dir, &key, &agent, &name, &branch, &not))
            .await
            .map_err(|error| error.to_string())
            .and_then(|made| made)
    } else {
        Err("That isn't a checkout Claktory makes.".to_owned())
    };
    send_bundle(made, send).await;
}

fn pack(dir: &Path, key: &str, agent: &str, name: &str, branch: &str, not: &[String]) -> Result<PathBuf, String> {
    let repo = repo_dir(dir, key);
    let tree = dir.join("trees").join(agent).join(name);
    if !tree.join(".git").exists() {
        return Err("There's no checkout of the agent's there.".to_owned());
    }
    let work = work_commit(&tree, dir)?;
    let moved = work_ref(agent);
    git(&repo, &["update-ref", &moved, &work])?;
    let file = temporary(dir, "bundle")?;
    let path = file.to_str().ok_or("The worker's folder isn't a path git takes.")?.to_owned();
    let head = format!("refs/heads/{branch}");
    let made = bundle_checkout(&repo, &path, &head, &moved, not);
    let _ = git(&repo, &["update-ref", "-d", &moved]);
    made.map(|_| file)
}

/// Bundles a checkout's `branch` and its `work` (a commit on it, or the
/// branch itself) into `file`, without what the other side holds (`known`).
/// A branch the other side's commits already reach (a fresh agent's, at
/// main) would leave git nothing to send for it, and git leaves such a ref
/// out: then the branch goes with its own commit, only its parents left out.
pub(crate) fn bundle_checkout(repo: &Path, file: &str, branch: &str, work: &str, known: &[String]) -> Result<String, String> {
    let reached = known.iter().any(|id| git(repo, &["merge-base", "--is-ancestor", branch, id]).is_ok());
    let left_out: Vec<String> = if reached {
        git(repo, &["rev-parse", &format!("{branch}^@")])?.lines().map(|parent| format!("^{}", parent.trim())).collect()
    } else {
        known.iter().map(|id| format!("^{id}")).collect()
    };
    let mut args = vec!["bundle", "create", "-q", file, branch, work];
    args.extend(left_out.iter().map(String::as_str));
    git(repo, &args)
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
/// checkout of its own (`queue::prepare`), with this computer's PATH.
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
    queue::prepare(&tree, &onto, check.as_ref(), agent, &path, cancel, || {}).await
}

/// Seeds the agent's task numbers there: its next task comes after `after`,
/// the last it had elsewhere, so no id it used is used again.
pub(crate) fn tasks_after(dir: &Path, agent: &str, after: u64) -> Result<(), String> {
    if !super::runs::plain_id(agent) {
        return Err("That isn't an agent of Claktory's.".to_owned());
    }
    seed_tasks(&dir.join("agents").join(agent).join("tasks"), after).map_err(|error| error.to_string())
}

/// Seeds the task numbers in the folder `tasks`: the next comes after `after`.
pub(super) fn seed_tasks(tasks: &Path, after: u64) -> std::io::Result<()> {
    std::fs::create_dir_all(tasks)?;
    if after > factory_agent::tools::task_logs::pruned(tasks) {
        std::fs::write(tasks.join(factory_agent::tools::task_logs::PRUNED), format!("{after}\n"))?;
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
        bundle_checkout(&repo, &file("fresh"), "refs/heads/home/mei", "refs/heads/home/mei", std::slice::from_ref(&main)).expect("bundled");
        assert!(heads(&file("fresh")).contains(&format!("{main} refs/heads/home/mei")), "{}", heads(&file("fresh")));
        let one = run(&["rev-parse", "HEAD~1"]).trim().to_owned();
        assert_eq!(needs(&file("fresh")), [one], "only its parent left out");
        // Behind main, with work not committed (a commit on it): both go.
        let behind = run(&["rev-parse", "HEAD~1"]).trim().to_owned();
        run(&["branch", "-f", "home/mei", &behind]);
        run(&["update-ref", "refs/claktory/work", &main]);
        bundle_checkout(&repo, &file("behind"), "refs/heads/home/mei", "refs/claktory/work", std::slice::from_ref(&main)).expect("bundled");
        let listed = heads(&file("behind"));
        assert!(listed.contains(&format!("{behind} refs/heads/home/mei")) && listed.contains("refs/claktory/work"), "{listed}");
        // Ahead of main: only what main doesn't hold.
        run(&["checkout", "-q", "-b", "ahead"]);
        let ahead = commit("three");
        bundle_checkout(&repo, &file("ahead"), "refs/heads/ahead", "refs/heads/ahead", std::slice::from_ref(&main)).expect("bundled");
        assert!(heads(&file("ahead")).contains(&ahead));
        assert_eq!(needs(&file("ahead")), std::slice::from_ref(&main), "only what main doesn't hold");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
