//! Containing agents' commands: the program that embeds the agent
//! (factoryd) decides, per command, whether it's contained and how
//! (`Contain`); a contained command runs as
//! `<exe> sandboxed --profile-fd 3 -- <program> <args>…`, where factoryd's
//! `sandboxed` subcommand, a fresh single-threaded process, applies the
//! profile and then execs the program. The profile goes in through a pipe on
//! fd 3, never the command line, so `ps` shows nothing of it. The sandbox is
//! inherited across exec and fork and can't be dropped.
//!
//! Containment fails closed: when the embedder says a command must be
//! contained but can't say how (`Contain` returns Err), the command doesn't
//! run at all.

#[cfg(unix)]
use std::io::Write;
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::Arc;

use tokio::process::{Child, Command};

/// How one command is contained: Claktory's program, which applies the
/// profile (`sandboxed`), and the profile, as that program reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contained {
    pub exe: PathBuf,
    pub profile: Vec<u8>,
}

/// Decides, at each command's start, whether it's contained: Ok(None) when
/// it isn't, Ok(Some) with how, Err when it must be but can't be (what's
/// wrong, for the agent): the command is then refused.
pub type Contain = Arc<dyn Fn() -> Result<Option<Contained>, String> + Send + Sync>;

/// The descriptor the profile arrives on in `sandboxed`.
pub const PROFILE_FD: i32 = 3;

/// What a refused command's error says, before why.
pub const REFUSED: &str = "Claktory can't contain this command, so it didn't run";

/// Spawns `program`, set up by `build` (its arguments, environment, folder,
/// streams), contained as `contained` says: run through `contained.exe
/// sandboxed`, with the profile on fd 3. The pipe's ends are closed in this
/// process once the profile is written, so no other child inherits it.
pub fn spawn(program: &str, contained: Option<&Contained>, build: impl FnOnce(&mut Command)) -> std::io::Result<Child> {
    let Some(contained) = contained else {
        let mut command = uncontained(program);
        build(&mut command);
        return command.spawn();
    };
    spawn_contained(program, contained, build)
}

/// Not contained, it runs under what every agent command does
/// (`tools::confine`).
#[cfg(unix)]
fn uncontained(program: &str) -> Command {
    crate::tools::confine::command(program)
}

#[cfg(windows)]
fn uncontained(program: &str) -> Command {
    Command::new(program)
}

/// Windows has no sandbox Claktory applies yet: a command that must be
/// contained doesn't run.
#[cfg(windows)]
fn unsupported() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Unsupported, "Claktory can't contain commands on Windows yet")
}

#[cfg(windows)]
fn spawn_contained(_program: &str, _contained: &Contained, _build: impl FnOnce(&mut Command)) -> std::io::Result<Child> {
    Err(unsupported())
}

#[cfg(unix)]
fn spawn_contained(program: &str, contained: &Contained, build: impl FnOnce(&mut Command)) -> std::io::Result<Child> {
    let (read, write) = pipe()?;
    let mut command = Command::new(&contained.exe);
    command.args(sandboxed_args(program));
    build(&mut command);
    let fd = read.as_raw_fd();
    // SAFETY: `give_profile_fd` only calls dup2 and fcntl, which are
    // async-signal-safe.
    unsafe {
        command.pre_exec(move || give_profile_fd(fd));
    }
    let child = command.spawn();
    drop(read);
    let child = child?;
    send_profile(write, &contained.profile);
    Ok(child)
}

/// `spawn` for a blocking caller: runs `program` to its end, contained as
/// `contained` says, and gives its output.
pub fn output(program: &str, contained: Option<&Contained>, build: impl FnOnce(&mut std::process::Command)) -> std::io::Result<std::process::Output> {
    let piped = |command: &mut std::process::Command| {
        // As `Command::output` would, unless `build` says otherwise.
        command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        build(command);
    };
    spawn_std(program, contained, piped)?.wait_with_output()
}

/// `spawn`, for a blocking caller (std's `Command`).
pub fn spawn_std(program: &str, contained: Option<&Contained>, build: impl FnOnce(&mut std::process::Command)) -> std::io::Result<std::process::Child> {
    let Some(contained) = contained else {
        let mut command = std::process::Command::new(program);
        build(&mut command);
        return command.spawn();
    };
    spawn_std_contained(program, contained, build)
}

#[cfg(windows)]
fn spawn_std_contained(
    _program: &str,
    _contained: &Contained,
    _build: impl FnOnce(&mut std::process::Command),
) -> std::io::Result<std::process::Child> {
    Err(unsupported())
}

#[cfg(unix)]
fn spawn_std_contained(
    program: &str,
    contained: &Contained,
    build: impl FnOnce(&mut std::process::Command),
) -> std::io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    let (read, write) = pipe()?;
    let mut command = std::process::Command::new(&contained.exe);
    command.args(sandboxed_args(program));
    build(&mut command);
    let fd = read.as_raw_fd();
    // SAFETY: as in `spawn`.
    unsafe {
        command.pre_exec(move || give_profile_fd(fd));
    }
    let child = command.spawn();
    drop(read);
    let child = child?;
    send_profile(write, &contained.profile);
    Ok(child)
}

#[cfg(unix)]
fn sandboxed_args(program: &str) -> [String; 5] {
    ["sandboxed".into(), "--profile-fd".into(), PROFILE_FD.to_string(), "--".into(), program.into()]
}

/// In the child, between fork and exec: gives it the pipe's read end as fd 3
/// without close-on-exec; the originals keep theirs, so they close at the
/// exec. When the read end already is fd 3, dup2 would do nothing, so its
/// close-on-exec is cleared instead.
#[cfg(unix)]
fn give_profile_fd(fd: i32) -> std::io::Result<()> {
    // SAFETY: plain dup2 / fcntl on descriptors this child holds.
    let given = unsafe { if fd == PROFILE_FD { libc::fcntl(fd, libc::F_SETFD, 0) } else { libc::dup2(fd, PROFILE_FD) } };
    if given < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Writes the profile, its length first (so the reader stops at its end
/// whoever else holds the pipe open), from a thread of its own, so a profile
/// bigger than the pipe holds can't block the caller; the write end closes
/// in this process once it's written.
#[cfg(unix)]
fn send_profile(write: OwnedFd, profile: &[u8]) {
    let mut framed = (profile.len() as u64).to_be_bytes().to_vec();
    framed.extend_from_slice(profile);
    std::thread::spawn(move || {
        let mut file = std::fs::File::from(write);
        let _ = file.write_all(&framed);
    });
}

/// A pipe whose two ends close on exec (on macOS, which has no pipe2, from
/// just after they're made).
#[cfg(unix)]
fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    #[cfg(target_os = "linux")]
    // SAFETY: fds has room for the two descriptors pipe2 writes.
    let made = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    #[cfg(not(target_os = "linux"))]
    // SAFETY: fds has room for the two descriptors pipe writes.
    let made = unsafe { libc::pipe(fds.as_mut_ptr()) };
    if made < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: both were just made, and are owned here alone.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    #[cfg(not(target_os = "linux"))]
    for fd in [&read, &write] {
        // SAFETY: a plain fcntl on a descriptor this function owns.
        if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok((read, write))
}

/// Reads a profile `spawn` sent on `fd`: its length, then that many bytes.
#[cfg(unix)]
pub fn read_profile(fd: i32) -> std::io::Result<Vec<u8>> {
    // SAFETY: `sandboxed` was given this descriptor (`PROFILE_FD`); it's
    // read here and closed by hand, never dropped, so a descriptor that
    // isn't open is an error, not an abort.
    let mut file = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(fd) });
    let read = read_framed(&mut file);
    // SAFETY: closing the descriptor read from, once.
    unsafe { libc::close(fd) };
    read
}

#[cfg(unix)]
fn read_framed(file: &mut std::fs::File) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut length = [0_u8; 8];
    file.read_exact(&mut length)?;
    let length = usize::try_from(u64::from_be_bytes(length)).map_err(std::io::Error::other)?;
    if length > MAX_PROFILE {
        return Err(std::io::Error::other("the profile is too big"));
    }
    let mut profile = vec![0_u8; length];
    file.read_exact(&mut profile)?;
    Ok(profile)
}

/// The most bytes a profile takes.
#[cfg(unix)]
const MAX_PROFILE: usize = 4 * 1024 * 1024;

/// What `contain` says for this command, as a tool error when it must be
/// contained and can't.
pub fn decide(contain: Option<&Contain>) -> Result<Option<Contained>, String> {
    match contain {
        None => Ok(None),
        Some(contain) => contain().map_err(|why| format!("{REFUSED}: {why}")),
    }
}
