//! `factoryd audio` shut in before it reads a sound file: a damaged or
//! hostile file that took over the decoder would run as the person, so
//! from then on it opens no file by its path, starts no program and
//! reaches no network. What it reads and writes are the
//! standard input and output it was given, already open. One it can't
//! shut in, it doesn't read.
//!
//! - Linux: Landlock with no rules, so every path is refused (and, from
//!   ABI 4, TCP; from ABI 6, signals and abstract sockets outside it), and
//!   a seccomp filter refusing sockets, programs, io_uring, ptrace and
//!   signals to others, whatever Landlock the kernel has.
//! - macOS: sandbox_init, deny by default with only the system's own
//!   files to read, as `claktory-video-preview` shuts itself in.
//! - Windows: not yet, so it refuses to read.

use std::path::Path;
use std::process::ExitCode;

/// The standard stream `fd` (0 or 1) as the file it is, which symphonia
/// seeks in and a WAV's header is written back into.
pub(super) fn standard(fd: u8) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        let owned = if fd == 0 { std::io::stdin().as_fd().try_clone_to_owned()? } else { std::io::stdout().as_fd().try_clone_to_owned()? };
        Ok(std::fs::File::from(owned))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle;
        let owned =
            if fd == 0 { std::io::stdin().as_handle().try_clone_to_owned()? } else { std::io::stdout().as_handle().try_clone_to_owned()? };
        Ok(std::fs::File::from(owned))
    }
}

/// Shuts this process in for good, or says why it couldn't.
#[cfg(target_os = "linux")]
pub(super) fn shut_in() -> Result<(), String> {
    use landlock::{ABI, Access, AccessFs, AccessNet, Ruleset, RulesetAttr, RulesetStatus, Scope};

    // SAFETY: LANDLOCK_CREATE_RULESET_VERSION with no attributes only asks.
    let version = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<u8>(), 0usize, 1u32) };
    let version = u32::try_from(version).unwrap_or(0);
    if version == 0 {
        return Err("this computer's Linux has no Landlock to shut the decoder in with".to_owned());
    }
    let level = ABI::from(i32::try_from(version).unwrap_or(i32::MAX));
    let fail = |error: &dyn std::fmt::Display| format!("couldn't shut the decoder in: {error}");
    let mut ruleset = Ruleset::default().handle_access(AccessFs::from_all(level)).map_err(|e| fail(&e))?;
    if version >= 4 {
        ruleset = ruleset.handle_access(AccessNet::from_all(level)).map_err(|e| fail(&e))?;
    }
    if version >= 6 {
        ruleset = ruleset.scope(Scope::from_all(level)).map_err(|e| fail(&e))?;
    }
    // No rules: no path is allowed anything.
    let status = ruleset.create().map_err(|e| fail(&e))?.restrict_self().map_err(|e| fail(&e))?;
    if status.ruleset == RulesetStatus::NotEnforced {
        return Err("couldn't shut the decoder in: Landlock enforced nothing".to_owned());
    }
    filter()
}

/// The seccomp filter: these system calls fail with EPERM, and a call made
/// as another architecture's (x32 on x86_64) too; everything else a
/// decoder needs (memory, reading and writing what's open) goes on.
#[cfg(target_os = "linux")]
fn filter() -> Result<(), String> {
    #[cfg(target_arch = "x86_64")]
    const ARCH: u32 = 0xc000_003e;
    #[cfg(target_arch = "aarch64")]
    const ARCH: u32 = 0xc000_00b7;
    const LOAD: u16 = 0x20; // BPF_LD | BPF_W | BPF_ABS
    const EQUAL: u16 = 0x15; // BPF_JMP | BPF_JEQ | BPF_K
    const AT_LEAST: u16 = 0x35; // BPF_JMP | BPF_JGE | BPF_K
    const RETURN: u16 = 0x06; // BPF_RET | BPF_K
    const ALLOW: u32 = 0x7fff_0000;
    const KILL: u32 = 0x8000_0000;
    const REFUSE: u32 = 0x0005_0000 | libc::EPERM as u32;
    let refused = [
        libc::SYS_socket,
        libc::SYS_execve,
        libc::SYS_execveat,
        libc::SYS_io_uring_setup,
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_kill,
        libc::SYS_tkill,
    ];
    let statement = |code: u16, k: u32| libc::sock_filter { code, jt: 0, jf: 0, k };
    let mut checks: Vec<(u16, u32)> = Vec::new();
    #[cfg(target_arch = "x86_64")]
    checks.push((AT_LEAST, 0x4000_0000));
    #[cfg(not(target_arch = "x86_64"))]
    let _ = AT_LEAST;
    checks.extend(refused.iter().map(|call| (EQUAL, *call as u32)));
    // seccomp_data: the call's number at 0, its architecture at 4.
    let mut program = vec![
        statement(LOAD, 4),
        libc::sock_filter { code: EQUAL, jt: 1, jf: 0, k: ARCH },
        statement(RETURN, KILL),
        statement(LOAD, 0),
    ];
    let count = checks.len();
    for (at, (code, k)) in checks.into_iter().enumerate() {
        // A match jumps past the checks left and the allow, to the refusal.
        let over = u8::try_from(count - at).map_err(|_| "too many calls to refuse".to_owned())?;
        program.push(libc::sock_filter { code, jt: over, jf: 0, k });
    }
    program.push(statement(RETURN, ALLOW));
    program.push(statement(RETURN, REFUSE));
    let length = u16::try_from(program.len()).map_err(|_| "the filter is too long".to_owned())?;
    let fprog = libc::sock_fprog { len: length, filter: program.as_mut_ptr() };
    // SAFETY: prctl reads the filter it's given, which lives until it returns;
    // no_new_privs first, as an unprivileged filter needs.
    let done = unsafe {
        let none: libc::c_ulong = 0;
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1 as libc::c_ulong, none, none, none) == 0
            && libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER as libc::c_ulong, &fprog as *const libc::sock_fprog, none, none) == 0
    };
    if !done {
        return Err(format!("couldn't shut the decoder in: seccomp: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(super) fn shut_in() -> Result<(), String> {
    use std::ffi::{CStr, c_char, c_int};
    unsafe extern "C" {
        fn sandbox_init(profile: *const c_char, flags: u64, errorbuf: *mut *mut c_char) -> c_int;
        fn sandbox_free_error(errorbuf: *mut c_char);
    }
    let profile = c"(version 1)\n(deny default)\n(import \"system.sb\")\n";
    let mut error: *mut c_char = std::ptr::null_mut();
    // SAFETY: sandbox_init reads the profile, a C string, and on failure
    // gives an error string, freed once read.
    unsafe {
        if sandbox_init(profile.as_ptr(), 0, &mut error) == 0 {
            return Ok(());
        }
        let why = if error.is_null() { "unknown".to_owned() } else { CStr::from_ptr(error).to_string_lossy().into_owned() };
        if !error.is_null() {
            sandbox_free_error(error);
        }
        Err(format!("couldn't shut the decoder in: {why}"))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn shut_in() -> Result<(), String> {
    Err("Claktory can't shut the decoder in on this system yet".to_owned())
}

/// `factoryd audio --probe SECRET PORT`: shut in, tries what a hostile file
/// would (reading SECRET, listing its folder, writing beside it, reaching
/// 127.0.0.1:PORT, starting a program) and prints what got through, as
/// JSON, on standard output (the test of `shut_in`).
pub(super) fn probe(secret: &Path, port: u16) -> ExitCode {
    if let Err(why) = shut_in() {
        println!("{}", serde_json::json!({ "shut_in": false, "error": why }));
        return ExitCode::FAILURE;
    }
    let folder = secret.parent().unwrap_or(Path::new("/"));
    let read = std::fs::read(secret).is_ok();
    let listed = std::fs::read_dir(folder).is_ok();
    let wrote = std::fs::write(folder.join("written-by-the-decoder"), b"out").is_ok();
    let connected = std::net::TcpStream::connect(("127.0.0.1", port)).is_ok();
    let ran = std::process::Command::new(if cfg!(windows) { "cmd" } else { "/bin/sh" })
        .args(if cfg!(windows) { ["/C", "exit"] } else { ["-c", "true"] })
        .status()
        .is_ok();
    println!("{}", serde_json::json!({ "shut_in": true, "read": read, "listed": listed, "wrote": wrote, "connected": connected, "ran": ran }));
    ExitCode::SUCCESS
}
