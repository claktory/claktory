use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const TEST_DIRS: &str = "factoryd-test-";

pub(crate) fn create(base: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = loop {
        let dir = base.join(format!("{TEST_DIRS}{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        match std::fs::create_dir(&dir) {
            Ok(()) => break dir,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => panic!("create test directory {}: {error}", dir.display()),
        }
    };
    if std::env::var_os("FACTORYD_TEST_KEEP").is_none() {
        cleanup::track(&dir);
    }
    dir
}

pub(super) mod cleanup {
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, Once};

    /// Every folder this process made and hasn't removed yet: removed at
    /// exit, whatever thread made it.
    static LEFT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

    /// The folders a thread made, removed when it ends.
    struct Made(Vec<PathBuf>);

    impl Drop for Made {
        fn drop(&mut self) {
            for dir in self.0.drain(..) {
                remove(&dir);
            }
        }
    }

    thread_local! {
        static MADE: std::cell::RefCell<Made> = const { std::cell::RefCell::new(Made(Vec::new())) };
    }

    fn remove(dir: &Path) {
        if has_tasks(dir, 0) {
            end_tasks(&[dir.to_owned()]);
        }
        match std::fs::remove_dir_all(dir) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return,
        }
        LEFT.lock().unwrap_or_else(std::sync::PoisonError::into_inner).retain(|left| left != dir);
    }

    extern "C" fn at_exit() {
        let left = std::mem::take(&mut *LEFT.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        end_tasks(&left);
        for dir in left {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// `dir` goes when this thread ends (the main thread's only at exit,
    /// since it outlives every test), and at exit in any case.
    pub(super) fn track(dir: &Path) {
        static FIRST: Once = Once::new();
        FIRST.call_once(|| {
            // SAFETY: at_exit is a plain function that only removes folders.
            unsafe { libc::atexit(at_exit) };
            std::thread::spawn(sweep);
        });
        LEFT.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(dir.to_owned());
        if std::thread::current().name() != Some("main") {
            // A thread already ending has no MADE: exit removes it then.
            let _ = MADE.try_with(|made| made.borrow_mut().0.push(dir.to_owned()));
        }
    }

    /// Removes the folders of test processes no longer running; never
    /// those of one that is (other suites run beside this one).
    fn sweep() {
        let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else { return };
        let me = std::process::id();
        let mut found: Vec<(u32, PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let pid = name
                .to_str()
                .and_then(|name| name.strip_prefix(super::TEST_DIRS))
                .and_then(|rest| rest.split_once('-'))
                .filter(|(_, index)| index.parse::<u64>().is_ok())
                .and_then(|(pid, _)| pid.parse::<u32>().ok());
            if let Some(pid) = pid.filter(|pid| *pid != me) {
                found.push((pid, entry.path()));
            }
        }
        let mut pids: Vec<u32> = found.iter().map(|(pid, _)| *pid).collect();
        pids.sort_unstable();
        pids.dedup();
        let Some(tests) = test_processes(&pids) else { return };
        let gone: Vec<PathBuf> = found.into_iter().filter(|(pid, _)| !tests.contains(pid)).map(|(_, dir)| dir).collect();
        end_tasks(&gone);
        for dir in gone {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// Whether an agent under `dir` started background tasks (an
    /// `agents/<id>/tasks` folder, a few levels down at most).
    fn has_tasks(dir: &Path, depth: usize) -> bool {
        if dir.file_name().is_some_and(|name| name == "tasks")
            && dir.parent().and_then(Path::parent).is_some_and(|up| up.ends_with("agents"))
        {
            return true;
        }
        depth < 5
            && std::fs::read_dir(dir).is_ok_and(|entries| {
                entries.flatten().any(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()) && has_tasks(&entry.path(), depth + 1))
            })
    }

    /// Ends the process groups of background tasks started under `dirs`
    /// A task's shell
    /// leads its group and names its status file, under the test's home
    /// (factory-agent's bash `factory-task`); never this process's group.
    #[cfg(unix)]
    pub(crate) fn end_tasks(dirs: &[PathBuf]) {
        if dirs.is_empty() {
            return;
        }
        let Ok(output) = std::process::Command::new("ps").args(["-axo", "pgid=,command="]).output() else { return };
        // The folders as given and as the system names them (/private/var…).
        let mut under: Vec<String> = Vec::new();
        for dir in dirs {
            under.push(format!("{}/", dir.display()));
            if let Ok(real) = dir.canonicalize() {
                under.push(format!("{}/", real.display()));
            }
        }
        // SAFETY: getpgrp only reads this process's group.
        let own = unsafe { libc::getpgrp() };
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let Some((group, command)) = line.trim_start().split_once(char::is_whitespace) else { continue };
            if !command.contains("factory-task") || !under.iter().any(|dir| command.contains(dir.as_str())) {
                continue;
            }
            let Ok(group) = group.parse::<libc::pid_t>() else { continue };
            if group > 1 && group != own {
                // SAFETY: signals only that task's own process group.
                unsafe { libc::kill(-group, libc::SIGKILL) };
            }
        }
    }

    /// On Windows: the jobs of the background tasks started under `dirs`,
    /// as each home under them recorded them (`windows/jobs.json`), stopped
    /// as the person's Stop would (only a job that's this user's own with
    /// Claktory's DACL).
    #[cfg(windows)]
    pub(crate) fn end_tasks(dirs: &[PathBuf]) {
        fn recorded(dir: &Path, depth: usize, pids: &mut Vec<u32>) {
            if let Some(saved) = std::fs::read(dir.join("windows").join("jobs.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            {
                pids.extend(
                    saved["jobs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|job| job["pid"].as_u64())
                        .filter_map(|pid| u32::try_from(pid).ok()),
                );
            }
            if depth < 4
                && let Ok(entries) = std::fs::read_dir(dir)
            {
                for entry in entries.flatten().filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())) {
                    recorded(&entry.path(), depth + 1, pids);
                }
            }
        }
        let mut pids = Vec::new();
        for dir in dirs {
            recorded(dir, 0, &mut pids);
        }
        for pid in pids {
            factory_agent::windows::job::stop(pid);
        }
    }

    /// Which of `pids` still exist, even if their binary is outside Cargo’s target directory.
    fn test_processes(pids: &[u32]) -> Option<Vec<u32>> {
        if pids.is_empty() {
            return Some(Vec::new());
        }
        let list: Vec<String> = pids.iter().map(u32::to_string).collect();
        let output = std::process::Command::new("ps").args(["-o", "pid=", "-p", &list.join(",")]).output().ok()?;
        if !output.status.success() && !(output.status.code() == Some(1) && output.stdout.is_empty() && output.stderr.is_empty()) {
            return None;
        }
        Some(String::from_utf8_lossy(&output.stdout).lines().filter_map(|line| line.trim().parse().ok()).collect())
    }
}
