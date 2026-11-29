//! Who the daemon answers: only the factoryd the person's supervisor runs
//! right now. Each connection's peer, from the socket's audit token, must
//! be signed as Claktory's factoryd (its team and identifier), be the
//! supervisor's own child (its parent is the supervisor's launchd job's
//! current process, so an agent's command, whose parent is factoryd, never
//! is), run from that person's own Claktory, and still be the same process
//! once all that was checked (its pid's version unchanged), so a pid reused
//! midway fails.

use std::ffi::CStr;
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use claktory_browser_host::peer;

/// The supervisor's launchd job, in each person's GUI domain.
const SUPERVISOR: &str = "dev.factory.factoryd";

/// factoryd's signing identifier.
const FACTORYD: &str = "dev.factory.factoryd";

/// What Claktory's factoryd is signed as.
fn factoryd_requirement(team: &str) -> Result<String, String> {
    super::developer_id(team, FACTORYD)
}

/// The pinned peer: the person it runs for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pinned {
    pub person: u32,
}

/// Checks the peer of `socket`; the person it's for when it's the
/// supervisor's current factoryd, signed by `team`.
pub(crate) fn check(socket: &impl AsRawFd, team: &str) -> Result<Pinned, String> {
    let audit = peer::audit(socket)?;
    if !peer::check(socket, &factoryd_requirement(team)?)?.runtime {
        return Err("the caller isn't signed with the hardened runtime".to_owned());
    }
    let supervisor = supervisor_pid(audit.euid)?;
    let parent = parent_of(audit.pid).ok_or("the caller has gone")?;
    if parent != supervisor {
        return Err(format!("the caller (pid {}) isn't the supervisor's factoryd", audit.pid));
    }
    let home = home_of(audit.euid)?;
    let expected = home.join(".factory/bin/factoryd");
    let path = path_of(audit.pid).ok_or("the caller has gone")?;
    if path != expected {
        return Err(format!("the caller runs {}, not {}", path.display(), expected.display()));
    }
    if peer::audit(socket)? != audit {
        return Err("the caller changed while it was checked".to_owned());
    }
    Ok(Pinned { person: audit.euid })
}

/// The supervisor's process now: its launchd job's pid in `uid`'s GUI
/// domain.
fn supervisor_pid(uid: u32) -> Result<i32, String> {
    let said = Command::new("/bin/launchctl")
        .arg("print")
        .arg(format!("gui/{uid}/{SUPERVISOR}"))
        .env_clear()
        .stderr(Stdio::null())
        .output()
        .map_err(|error| format!("couldn't ask launchd for the supervisor: {error}"))?;
    parse_pid(&String::from_utf8_lossy(&said.stdout)).ok_or_else(|| "Claktory's supervisor isn't running".to_owned())
}

/// The job's `pid = N` line, at its own level (not a sub-process's).
fn parse_pid(said: &str) -> Option<i32> {
    said.lines().filter(|line| line.starts_with('\t') && !line.starts_with("\t\t")).find_map(|line| line.trim().strip_prefix("pid = ")?.trim().parse().ok())
}

fn parent_of(pid: i32) -> Option<i32> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: proc_pidinfo into our own struct of the size given.
    let read = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (read == size).then_some(info.pbi_ppid as i32)
}

fn path_of(pid: i32) -> Option<PathBuf> {
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: proc_pidpath into our own buffer of the size given.
    let length = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    if length <= 0 {
        return None;
    }
    buffer.truncate(length as usize);
    Some(PathBuf::from(String::from_utf8(buffer).ok()?))
}

/// The home folder of the user with `uid`, from the system's records.
pub(crate) fn home_of(uid: u32) -> Result<PathBuf, String> {
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buffer = vec![0 as libc::c_char; 16 * 1024];
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: getpwuid_r into our own entry and buffer, which outlive it.
    let failed = unsafe { libc::getpwuid_r(uid, &mut entry, buffer.as_mut_ptr(), buffer.len(), &mut found) };
    if failed != 0 || found.is_null() || entry.pw_dir.is_null() {
        return Err(format!("no user {uid}"));
    }
    // SAFETY: pw_dir points into `buffer`, still alive.
    Ok(PathBuf::from(unsafe { CStr::from_ptr(entry.pw_dir) }.to_string_lossy().into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_supervisors_own_pid_is_read_not_a_sub_process() {
        let said = "gui/501/dev.factory.factoryd = {\n\tactive count = 1\n\tpath = /Users/matt/Library/LaunchAgents/dev.factory.factoryd.plist\n\tstate = running\n\n\tprogram = /Users/matt/.factory/bin/Claktory Agents.app/Contents/MacOS/factoryd-supervisor\n\tpid = 812\n\tsubsystem = {\n\t\tpid = 999\n\t}\n}\n";
        assert_eq!(parse_pid(said), Some(812));
        assert_eq!(parse_pid("Could not find service"), None);
    }

    /// This test's own process is no supervisor's child, whatever it's
    /// signed as.
    #[test]
    fn a_process_that_isnt_the_supervisors_child_is_refused() {
        let (one, _other) = std::os::unix::net::UnixStream::pair().unwrap();
        assert!(check(&one, "ABCDE12345").is_err());
        // SAFETY: getpid and getppid can't fail.
        let (me, parent) = unsafe { (libc::getpid(), libc::getppid()) };
        assert_eq!(parent_of(me), Some(parent));
        assert_eq!(path_of(me), std::env::current_exe().ok().and_then(|path| path.canonicalize().ok()));
    }
}
