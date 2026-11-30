//! The programs factoryd runs by name. factoryd
//! isn't contained, and its PATH starts with folders a contained agent can
//! write (~/.local/bin, /opt/homebrew/bin…): a `git` planted there would run
//! as the person the next time factoryd ran git. So while agents' commands
//! are contained (`crate::sandbox::containing`), a program factoryd runs
//! outside the sandbox is one only an administrator could have put there:
//! its file and every folder above it owned by root and writable by no one
//! else, checked each time it runs, run by its full path, with nothing but
//! the system's folders on its PATH, so what it runs in turn is found only
//! there too. One that isn't so runs contained, as an agent's command would
//! with no folder of its own (`crate::sandbox::nobody`). With containment
//! off, programs are found on the PATH as before: agents' commands can
//! already do anything then.

use std::path::{Path, PathBuf};

use factory_agent::sandbox::Contained;

use crate::home::Home;

/// The PATH of a program factoryd runs outside the sandbox while agents'
/// commands are contained.
pub(crate) const SYSTEM_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// Whether `path` is a program only an administrator could have put there:
/// it, once its links are followed, and every folder above it, owned by
/// root and writable by neither group nor others.
#[cfg(unix)]
pub(crate) fn trusted(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(real) = std::fs::canonicalize(path) else { return false };
    real.ancestors().all(|step| std::fs::metadata(step).is_ok_and(|meta| meta.uid() == 0 && meta.mode() & 0o022 == 0))
}

/// Windows has no folders only an administrator could have filled that
/// this checks yet: nothing passes.
#[cfg(windows)]
pub(crate) fn trusted(_path: &Path) -> bool {
    false
}

/// How factoryd runs one program.
#[derive(Clone, Debug)]
pub(crate) enum Program {
    /// Found on the PATH, as before containment (it's off).
    Plain(String),
    /// At this path, trusted (`trusted`), with only the system's folders on
    /// its PATH.
    Trusted(PathBuf),
    /// By its name, inside the sandbox.
    Contained(String, Contained),
}

impl Program {
    /// Runs it to its end, with its output (stdin empty, stdout and stderr
    /// read, unless `build` says otherwise).
    pub(crate) fn output(&self, build: impl FnOnce(&mut std::process::Command)) -> std::io::Result<std::process::Output> {
        let (name, contained) = self.parts();
        factory_agent::sandbox::output(&name, contained, |command| self.ready(command, build))
    }

    /// How it's contained, when it is.
    pub(crate) fn contained(&self) -> Option<&Contained> {
        self.parts().1
    }

    fn parts(&self) -> (String, Option<&Contained>) {
        match self {
            Program::Plain(name) => (name.clone(), None),
            Program::Trusted(path) => (path.to_string_lossy().into_owned(), None),
            Program::Contained(name, contained) => (name.clone(), Some(contained)),
        }
    }

    fn ready(&self, command: &mut std::process::Command, build: impl FnOnce(&mut std::process::Command)) {
        build(command);
        if matches!(self, Program::Trusted(_)) {
            command.env("PATH", SYSTEM_PATH);
        }
    }
}

/// How factoryd runs `name` now: on the PATH while nothing's contained;
/// else trusted where it can be (`trusted_path`), contained where it
/// can't, refused (Err) when it can't be contained either.
pub(crate) fn find(home: &Home, name: &str) -> Result<Program, String> {
    find_as(home, name, crate::sandbox::containing_at(home))
}

/// `find`, for a process with no Claktory running (an import, an export
/// from the command line), told whether `home` contains agents' commands
/// (`crate::sandbox::contains_at`).
pub(crate) fn find_as(home: &Home, name: &str, containing: bool) -> Result<Program, String> {
    if !containing {
        return Ok(Program::Plain(name.to_owned()));
    }
    if let Some(path) = trusted_path(name) {
        return Ok(Program::Trusted(path));
    }
    if !crate::sandbox::supported(home) {
        return Err(format!("Claktory can't run {name} safely on this computer"));
    }
    Ok(Program::Contained(name.to_owned(), crate::sandbox::nobody(home)?))
}

/// `name` in the system's folders where it's trusted. git on a Mac is the
/// one Xcode's command-line tools (or Xcode) provide, wherever xcode-select
/// says they are: /usr/bin/git only hands over to it, so that one's checked.
/// The path is the program's own, links followed, so what's run is what
/// was checked.
pub(crate) fn trusted_path(name: &str) -> Option<PathBuf> {
    let found = if cfg!(target_os = "macos") && name == "git" {
        developer_git().filter(|path| trusted(path))
    } else {
        std::env::split_paths(SYSTEM_PATH).map(|folder| folder.join(name)).find(|path| path.is_file() && trusted(path))
    };
    found.and_then(|path| std::fs::canonicalize(path).ok())
}

/// Where `xcrun` finds git, asked once (it takes a moment); checked by
/// `trusted` at each use, so a change since is seen.
fn developer_git() -> Option<PathBuf> {
    static FOUND: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            if !trusted(Path::new("/usr/bin/xcrun")) {
                return None;
            }
            let output = std::process::Command::new("/usr/bin/xcrun")
                .args(["--find", "git"])
                .env_clear()
                .env("PATH", SYSTEM_PATH)
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .ok()?;
            let path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
            (output.status.success() && path.is_absolute()).then_some(path)
        })
        .clone()
}

/// git as factoryd runs it outside an agent's sandbox (`find`).
pub(crate) fn git(home: &Home) -> Result<Program, String> {
    find(home, "git")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn only_what_an_administrator_put_there_is_trusted() {
        assert!(trusted(Path::new("/bin/sh")));
        assert!(trusted(Path::new("/usr/bin/env")));
        let dir = std::env::temp_dir().join(format!("claktory-programs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let planted = dir.join("git");
        std::fs::write(&planted, "#!/bin/sh\n").expect("planted");
        assert!(!trusted(&planted), "a program the user could write");
        // A link from a user's folder to a system program is the program.
        let link = dir.join("sh");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink("/bin/sh", &link).expect("link");
        assert!(trusted(&link));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a trusted program runs in turn is found only in the system's
    /// folders, whatever factoryd's own PATH holds.
    #[test]
    fn a_trusted_program_sees_only_the_systems_folders() {
        let env = trusted_path("env").expect("env");
        let output = Program::Trusted(env).output(|command| {
            command.env("PATH", "/Users/someone/.local/bin:/opt/homebrew/bin");
        });
        let said = String::from_utf8_lossy(&output.expect("env").stdout).into_owned();
        assert!(said.lines().any(|line| line == format!("PATH={SYSTEM_PATH}")), "{said}");
    }

    /// git found for factoryd outside the sandbox is never one a user's
    /// folder holds, wherever PATH would find one first.
    #[test]
    fn git_is_never_found_in_a_folder_the_user_can_write() {
        if let Some(git) = trusted_path("git") {
            assert!(trusted(&git), "{}", git.display());
            let home = std::env::var("HOME").unwrap_or_default();
            assert!(!git.starts_with("/opt/homebrew") && (home.is_empty() || !git.starts_with(&home)), "{}", git.display());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn git_on_a_mac_is_the_developer_tools_own() {
        if let Some(git) = trusted_path("git") {
            assert_ne!(git, Path::new("/usr/bin/git"), "the shim, not what it runs");
            assert!(trusted(&git));
        }
    }
}
