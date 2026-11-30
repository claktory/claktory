//! The worker's own record of its agents' checkouts there: which
//! repository (`repos/<key>.git`) each is a worktree of, kept as the
//! worker makes or takes one (`repos`), in its own folder, which no agent's
//! commands reach. A placed agent's contained commands may read and write
//! those repositories and no other (`sandbox::worker_profile`), whatever a
//! file in a repository says.

use std::path::{Path, PathBuf};

use factory_agent::own_files::OwnFolder;

/// The records, `checkouts/<agent>/<name>`, each holding its repository's key.
const FOLDER: &str = "checkouts";

/// Keeps that `agent`'s checkout `name` in the worker's `dir` is a
/// worktree of the repository `key`.
pub(crate) fn keep(dir: &Path, agent: &str, name: &str, key: &str) -> Result<(), String> {
    let own = OwnFolder::new(dir);
    let folder = dir.join(FOLDER).join(agent);
    own.create_dir_all(&folder)
        .and_then(|()| own.replace(&folder.join(name), key.as_bytes(), Some(0o600)))
        .map_err(|error| format!("The worker couldn't keep a record of the checkout: {error}"))
}

/// The repositories of `agent`'s checkouts in the worker's `dir`, as its
/// records name them.
pub(crate) fn repos(dir: &Path, agent: &str) -> Vec<PathBuf> {
    let own = OwnFolder::new(dir);
    let folder = dir.join(FOLDER).join(agent);
    let mut repos: Vec<PathBuf> = std::fs::read_dir(&folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|record| own.read_to_string(&record.path()).ok())
        .filter(|key| super::repos::plain_key(key))
        .map(|key| super::repos::repo_dir(dir, &key))
        .collect();
    repos.sort();
    repos.dedup();
    repos
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A record names a repository only by a key Claktory makes, and only
    /// for its own agent.
    #[test]
    fn an_agents_repositories_are_only_those_its_records_name() {
        let dir = std::env::temp_dir().join(format!("worker-owned-{}-{}", std::process::id(), crate::transcript::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        keep(&dir, "mei", "factory", "factory-1a2b").unwrap();
        keep(&dir, "mei", "site", "site-3c4d").unwrap();
        keep(&dir, "ana", "factory", "factory-9f9f").unwrap();
        std::fs::write(dir.join(FOLDER).join("mei").join("odd"), "../../key").unwrap();

        assert_eq!(repos(&dir, "mei"), [dir.join("repos/factory-1a2b.git"), dir.join("repos/site-3c4d.git")]);
        assert!(repos(&dir, "kai").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
