//! The supervisor on Linux: the systemd user service runs
//! `bin/factoryd-supervisor supervise`, a copy of factoryd the installer
//! puts there and an update leaves alone, as the Mac's LaunchAgent runs
//! `Claktory Agents.app`. A backend update replaces only `bin/factoryd`, so
//! the program the supervisor runs from, which is what undoes a bad update,
//! never changes under it.
//!
//! Only when `update::SUPERVISOR_VERSION` goes up does the backend, once
//! it's past its update's trial, put the release's factoryd in as the
//! supervisor, once per version: only one byte for byte the backend that
//! passed the trial, staged beside the copy and renamed over it, so the copy
//! is whole whatever happens (the running supervisor keeps the file it
//! started from). Then the service is restarted, as the Mac's second
//! restart does, so the new supervisor takes over now; agents resume.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::home::Home;
use crate::launch_agent::{same_file, supervisor_version};

/// The service the installer writes (scripts/install-linux.sh).
const SERVICE: &str = "factoryd.service";

/// The supervisor's copy, in `bin/`.
fn installed(home: &Home) -> PathBuf {
    home.root().join("bin/factoryd-supervisor")
}

/// The new copy, before it's put in.
fn staged(home: &Home) -> PathBuf {
    home.root().join("bin/factoryd-supervisor.new")
}

/// Records which version's supervisor was tried, so each is tried once.
fn marker(home: &Home) -> PathBuf {
    home.root().join("bin/supervisor.json")
}

/// What `refresh` did.
#[derive(Debug, PartialEq)]
pub enum Refreshed {
    /// Nothing to do: no copy installed (a dev home), no release file, the
    /// release isn't the backend that passed its trial, tried already, or
    /// the copy is as new.
    Nothing,
    /// The copy is the release's factoryd now.
    Replaced,
}

/// Puts `release`'s factoryd in as the supervisor when the installed one is
/// older (by `version_of`), once per `version`, and only when it's byte for
/// byte `backend`, the backend running now.
pub fn refresh(home: &Home, version: &str, release: &Path, backend: &Path, version_of: impl Fn(&Path) -> u32) -> Result<Refreshed, String> {
    let installed = installed(home);
    let new = release.join("factoryd");
    if !installed.is_file() || !new.is_file() || !same_file(&new, backend) {
        return Ok(Refreshed::Nothing);
    }
    let tried = std::fs::read_to_string(marker(home)).ok().and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
    if tried.is_some_and(|tried| tried["version"] == version) {
        return Ok(Refreshed::Nothing);
    }
    if same_file(&installed, &new) || version_of(&installed) >= crate::update::SUPERVISOR_VERSION {
        return Ok(Refreshed::Nothing);
    }
    let record = serde_json::json!({"version": version, "time": crate::transcript::now_ms()});
    std::fs::write(marker(home), record.to_string()).map_err(|error| format!("Can't write {}: {error}", marker(home).display()))?;
    let staged = staged(home);
    let put_in = stage(&new, &staged).and_then(|()| {
        if !same_file(&staged, &new) {
            return Err(format!("the copy of {} isn't the same", new.display()));
        }
        // One rename: the copy is the old one or the new one, never half.
        std::fs::rename(&staged, &installed).map_err(|error| format!("Can't put the new supervisor in: {error}"))
    });
    if let Err(error) = put_in {
        let _ = std::fs::remove_file(&staged);
        return Err(error);
    }
    Ok(Refreshed::Replaced)
}

fn stage(new: &Path, staged: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::remove_file(staged);
    std::fs::copy(new, staged).map_err(|error| format!("Can't copy {}: {error}", new.display()))?;
    std::fs::set_permissions(staged, std::fs::Permissions::from_mode(0o755)).map_err(|error| format!("Can't make {} a program: {error}", staged.display()))
}

/// Whether this backend's supervisor is the systemd service's: systemd
/// names the service's run (INVOCATION_ID) for everything it starts.
fn under_systemd() -> bool {
    std::env::var_os("INVOCATION_ID").is_some()
}

/// Has systemd restart the service, without waiting for it: stopping the
/// service stops the supervisor, which stops this backend.
fn restart_service() -> Result<(), String> {
    let status = std::process::Command::new("systemctl")
        .args(["--user", "--no-block", "restart", SERVICE])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|error| format!("Can't run systemctl: {error}"))?;
    if status.success() { Ok(()) } else { Err(format!("systemctl --user restart {SERVICE} failed ({status})")) }
}

/// Once the backend is past its update's trial, under the supervisor:
/// brings the supervisor's copy up to date (`refresh`) and restarts the
/// service to run it.
pub async fn update(home: Home, restarting: impl FnOnce() + Send) {
    if std::env::var_os(crate::update::SUPERVISED).is_none() {
        return;
    }
    loop {
        tokio::time::sleep(Duration::from_secs(30)).await;
        if !home.trial_path().exists() {
            break;
        }
    }
    let done = tokio::task::spawn_blocking(move || {
        let release = home.releases().join(crate::update::VERSION);
        refresh(&home, crate::update::VERSION, &release, &home.backend(), supervisor_version)
    })
    .await;
    match done {
        Ok(Ok(Refreshed::Replaced)) if under_systemd() => {
            tracing::warn!("the supervisor is this release's now; restarting the service to run it");
            restarting();
            if let Err(error) = restart_service() {
                tracing::error!(%error, "could not restart the service; the new supervisor runs from its next start");
            }
        }
        Ok(Ok(Refreshed::Replaced)) => tracing::info!("the supervisor is this release's now; it runs from its next start"),
        Ok(Ok(Refreshed::Nothing)) => {}
        Ok(Err(error)) => tracing::error!(%error, "could not update the supervisor"),
        Err(error) => tracing::error!(%error, "could not update the supervisor"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(name: &str) -> (PathBuf, Home, PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("claktory-linux-supervisor-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = Home::new(dir.join("home"));
        std::fs::create_dir_all(home.root().join("bin")).expect("bin");
        let release = home.releases().join("v0.2.0");
        std::fs::create_dir_all(&release).expect("release");
        std::fs::write(release.join("factoryd"), b"the release's factoryd").expect("release factoryd");
        let backend = home.root().join("bin/factoryd");
        std::fs::write(&backend, b"the release's factoryd").expect("backend");
        (dir, home, release, backend)
    }

    #[test]
    fn an_older_supervisor_becomes_the_running_backend_byte_for_byte_once() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, home, release, backend) = setup("older");
        std::fs::write(installed(&home), b"the old supervisor").expect("installed");
        let older = |_: &Path| crate::update::SUPERVISOR_VERSION - 1;
        assert_eq!(refresh(&home, "v0.2.0", &release, &backend, older), Ok(Refreshed::Replaced));
        assert_eq!(std::fs::read(installed(&home)).expect("copy"), b"the release's factoryd");
        assert_eq!(std::fs::metadata(installed(&home)).expect("copy").permissions().mode() & 0o777, 0o755);
        assert!(!staged(&home).exists());
        // Tried once per version, whatever the copy says.
        std::fs::write(installed(&home), b"put back by hand").expect("installed");
        assert_eq!(refresh(&home, "v0.2.0", &release, &backend, older), Ok(Refreshed::Nothing));
        assert_eq!(std::fs::read(installed(&home)).expect("copy"), b"put back by hand");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_supervisor_as_new_none_at_all_or_a_release_that_isnt_the_backend_is_left_alone() {
        let (dir, home, release, backend) = setup("alone");
        assert_eq!(refresh(&home, "v0.2.0", &release, &backend, |_| 0), Ok(Refreshed::Nothing));
        assert!(!installed(&home).exists(), "no copy installed (a dev home): none made");
        std::fs::write(installed(&home), b"the current supervisor").expect("installed");
        let current = |_: &Path| crate::update::SUPERVISOR_VERSION;
        assert_eq!(refresh(&home, "v0.2.0", &release, &backend, current), Ok(Refreshed::Nothing));
        std::fs::write(&backend, b"another backend").expect("backend");
        assert_eq!(refresh(&home, "v0.2.0", &release, &backend, |_| 0), Ok(Refreshed::Nothing), "only the backend that passed its trial");
        assert_eq!(std::fs::read(installed(&home)).expect("copy"), b"the current supervisor");
        assert!(!marker(&home).exists(), "not tried");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_swap_that_fails_leaves_the_old_supervisor_whole() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, home, release, backend) = setup("fails");
        std::fs::write(installed(&home), b"the old supervisor").expect("installed");
        // bin/ can't be written: nothing can be staged or renamed there.
        let bin = home.root().join("bin");
        std::fs::write(marker(&home), "{}").expect("marker");
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o555)).expect("read-only");
        let failed = refresh(&home, "v0.2.0", &release, &backend, |_| 0);
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("writable");
        assert!(failed.is_err(), "{failed:?}");
        assert_eq!(std::fs::read(installed(&home)).expect("copy"), b"the old supervisor");
        assert!(!staged(&home).exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
