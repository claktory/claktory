use std::io;
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::{Failure, Sandbox, check_binaries, check_port, program};

const GRACE: Duration = Duration::from_secs(10);
const KILL_WAIT: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_millis(100);

#[derive(PartialEq, Eq)]
enum State {
    Exited,
    Registered,
    Unverified,
}

struct Service<'a> {
    name: &'static str,
    pid: i32,
    port: Option<u16>,
    executable: PathBuf,
    started: Option<&'a str>,
    #[cfg(target_os = "macos")]
    sandbox_dir: &'a std::path::Path,
}

impl Service<'_> {
    fn matches(&self, started: Option<&str>, image: impl FnOnce() -> Option<PathBuf>) -> bool {
        if let Some(expected) = self.started {
            return started == Some(expected);
        }
        image().is_some_and(|image| {
            let expected = super::canonical(&self.executable).unwrap_or_else(|_| self.executable.clone());
            #[cfg(windows)]
            let same = image.to_string_lossy().eq_ignore_ascii_case(&expected.to_string_lossy());
            #[cfg(unix)]
            let same = image == expected;
            same
        })
    }

    fn port_closed(&self) -> bool {
        self.port.is_none_or(|port| {
            let addr = SocketAddr::from(([127, 0, 0, 1], port));
            TcpStream::connect_timeout(&addr, POLL).is_err_and(|error| error.kind() == io::ErrorKind::ConnectionRefused)
        })
    }

    fn remaining(&self) -> Option<String> {
        let state = self.inspect(false, false);
        let closed = self.port_closed();
        if state == State::Exited && closed {
            return None;
        }
        let why = match state {
            State::Exited => "process exited or unregistered",
            State::Registered => "process still running",
            State::Unverified => "could not verify process identity",
        };
        let port = self.port.filter(|_| !closed).map_or(String::new(), |port| format!(", loopback port {port} not closed"));
        Some(format!("{} (PID {}: {why}{port})", self.name, self.pid))
    }
}

pub(super) fn stop(sandbox: &Sandbox) -> Result<(), Failure> {
    check_binaries(&sandbox.bin)?;
    let services = [
        ("factoryd", sandbox.pid, Some(sandbox.port), sandbox.started.as_deref()),
        ("claktory-account", sandbox.account_pid.unwrap_or(0), sandbox.account_port, sandbox.account_started.as_deref()),
        ("claktory-qa", sandbox.model_pid.unwrap_or(0), sandbox.model_port, sandbox.model_started.as_deref()),
    ]
    .map(|(name, pid, port, started)| Service {
        name,
        pid,
        port,
        executable: sandbox.bin.join(program(name)),
        started,
        #[cfg(target_os = "macos")]
        sandbox_dir: &sandbox.dir,
    });
    // Check every registration before sending any signal or probing a port.
    for service in &services {
        if let Some(port) = service.port {
            check_port(port)?;
        }
        check_binaries(&service.executable)?;
    }
    for service in &services {
        service.inspect(true, false);
    }
    let deadline = Instant::now() + GRACE;
    while Instant::now() < deadline && services.iter().any(|service| service.inspect(false, false) == State::Registered) {
        std::thread::sleep(POLL);
    }
    for service in &services {
        service.inspect(true, true);
    }
    let deadline = Instant::now() + KILL_WAIT;
    loop {
        let remaining: Vec<_> = services.iter().filter_map(Service::remaining).collect();
        if remaining.is_empty() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(Failure::failed(format!(
                "Sandbox {} did not stop; kept its registration: {}.",
                sandbox.name,
                remaining.join("; ")
            )));
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(target_os = "macos")]
fn unix_state(pid: i32) -> Option<(bool, String)> {
    if let Some(info) = bsd_info(pid) {
        return Some((info.pbi_status == libc::SZOMB, format!("{}.{:06}", info.pbi_start_tvsec, info.pbi_start_tvusec)));
    }
    // proc_pidinfo can't see a child that has exited but hasn't been reaped.
    // KERN_PROC_PID still reports its status in kinfo_proc.kp_proc (sys/proc.h).
    #[repr(C)]
    struct ExternProcPrefix {
        start_time: libc::timeval,
        vmspace: *mut libc::c_void,
        sigacts: *mut libc::c_void,
        flags: libc::c_int,
        state: libc::c_char,
    }
    let state = std::mem::offset_of!(ExternProcPrefix, state);
    let mut info = [0_u64; 128];
    let mut size = std::mem::size_of_val(&info);
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid];
    // SAFETY: the name has four entries and `size` is the size of the writable buffer.
    let result = unsafe { libc::sysctl(mib.as_mut_ptr(), 4, info.as_mut_ptr().cast(), &raw mut size, std::ptr::null_mut(), 0) };
    (result == 0 && size > state && info[state / 8].to_ne_bytes()[state % 8] == libc::SZOMB as u8).then(|| (true, String::new()))
}

#[cfg(target_os = "macos")]
fn bsd_info(pid: i32) -> Option<libc::proc_bsdinfo> {
    // SAFETY: proc_pidinfo writes at most `size` bytes to the matching struct.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = i32::try_from(std::mem::size_of_val(&info)).ok()?;
    let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (got == size).then_some(info)
}

#[cfg(target_os = "macos")]
impl Service<'_> {
    fn legacy_pruned_image(&self) -> Option<PathBuf> {
        use std::os::unix::ffi::OsStrExt as _;
        // Darwin can no longer return an executable path after the QA build
        // is removed. An older record has no start stamp: require the exact
        // process name, our uid and this sandbox's working directory instead.
        if !self.executable.symlink_metadata().is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
            return None;
        }
        let info = bsd_info(self.pid)?;
        // SAFETY: getuid only reads our uid.
        if info.pbi_uid != unsafe { libc::getuid() }
            || !info.pbi_name.iter().map(|&c| c as u8).take_while(|&c| c != 0).eq(self.name.bytes())
        {
            return None;
        }
        // SAFETY: proc_pidinfo writes at most `size` bytes to the matching struct.
        let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
        let size = i32::try_from(std::mem::size_of_val(&info)).ok()?;
        let got = unsafe { libc::proc_pidinfo(self.pid, libc::PROC_PIDVNODEPATHINFO, 0, (&raw mut info).cast(), size) };
        let cwd = self.sandbox_dir.as_os_str().as_bytes();
        (got == size && info.pvi_cdir.vip_path.iter().flatten().map(|&c| c as u8).take_while(|&c| c != 0).eq(cwd.iter().copied()))
            .then(|| self.executable.clone())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn unix_state(pid: i32) -> Option<(bool, String)> {
    use std::sync::OnceLock;
    static BOOT: OnceLock<Option<String>> = OnceLock::new();
    let boot = BOOT.get_or_init(|| std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()).as_deref()?.trim();
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
    let exited = matches!(fields.next()?, "Z" | "X" | "x");
    Some((exited, format!("{boot}:{}", fields.nth(18)?)))
}

#[cfg(unix)]
pub(super) fn started_at(pid: i32) -> Option<String> {
    unix_state(pid).filter(|(exited, _)| !exited).map(|(_, started)| started)
}

#[cfg(unix)]
impl Service<'_> {
    fn inspect(&self, signal: bool, force: bool) -> State {
        let pid = self.pid;
        // SAFETY: signal 0 only tests that a positive process ID exists.
        if pid <= 0 || (unsafe { libc::kill(pid, 0) } != 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)) {
            return State::Exited;
        }
        let snapshot = unix_state(pid);
        if snapshot.as_ref().is_some_and(|(exited, _)| *exited) {
            return State::Exited;
        }
        if !self.matches(snapshot.as_ref().map(|(_, started)| started.as_str()), || {
            let image = super::running_program(pid);
            #[cfg(target_os = "macos")]
            let image = image.or_else(|| self.legacy_pruned_image());
            image
        }) {
            return State::Unverified;
        }
        if signal {
            // SAFETY: only signal the verified PID, or its own group when it still leads it.
            // The direct signal also handles a group the caller is not allowed to signal.
            unsafe {
                let signum = if force { libc::SIGKILL } else { libc::SIGTERM };
                if libc::getpgid(pid) != pid || libc::kill(-pid, signum) != 0 {
                    libc::kill(pid, signum);
                }
            }
        }
        State::Registered
    }
}

#[cfg(windows)]
pub(super) fn started_at(pid: i32) -> Option<String> {
    use factory_agent::windows::system::{creation_time, open_process};
    creation_time(&open_process(u32::try_from(pid).ok()?).ok()?).ok().map(|started| started.to_string())
}

#[cfg(windows)]
impl Service<'_> {
    fn inspect(&self, signal: bool, force: bool) -> State {
        use factory_agent::windows::system::{creation_time, image_path, open_process, terminate_process};
        use std::os::windows::io::AsRawHandle as _;
        use windows_sys::Win32::Foundation::{ERROR_INVALID_PARAMETER, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::GetExitCodeProcess;

        let Ok(pid) = u32::try_from(self.pid) else { return State::Exited };
        if pid == 0 {
            return State::Exited;
        }
        // Keep this handle open through any signal so the PID cannot be reused.
        let process = match open_process(pid) {
            Ok(process) => process,
            Err(error) if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) => return State::Exited,
            Err(_) => return State::Unverified,
        };
        let mut code = 0;
        // SAFETY: a query handle to the process and a writable exit-code cell.
        if unsafe { GetExitCodeProcess(process.as_raw_handle(), &raw mut code) } == 0 {
            return State::Unverified;
        }
        if code != STILL_ACTIVE as u32 {
            return State::Exited;
        }
        let started = creation_time(&process).ok().map(|started| started.to_string());
        if !self.matches(started.as_deref(), || Some(PathBuf::from(image_path(&process)))) {
            return State::Unverified;
        }
        if signal {
            if force || self.name != "factoryd" {
                terminate_process(pid);
            } else {
                let _ = factoryd::windows::stop::ask_to_stop(pid);
            }
        }
        State::Registered
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::io::{BufRead as _, BufReader};
    use std::net::TcpListener;
    use std::os::unix::{fs::symlink, process::ExitStatusExt as _};
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::sandbox::{down, spawn_detached};

    struct Root(PathBuf);
    impl Root {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            loop {
                let id = NEXT.fetch_add(1, Ordering::Relaxed);
                let root = std::env::temp_dir().join(format!("claktory-qa-down-{}-{id}", std::process::id()));
                match fs::create_dir(&root) {
                    Ok(()) => return Self(root.canonicalize().unwrap()),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("can't create test root: {error}"),
                }
            }
        }
    }
    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct Listener {
        child: Child,
        port: u16,
    }
    impl Listener {
        fn start(detached: bool, stubborn: bool) -> Self {
            Self::spawn(Command::new(std::env::current_exe().unwrap()), detached, stubborn)
        }

        fn spawn(mut command: Command, detached: bool, stubborn: bool) -> Self {
            command
                .args(["--exact", "sandbox::shutdown::tests::loopback_child", "--nocapture"])
                .env("CLAKTORY_QA_SHUTDOWN_TEST_CHILD", if stubborn { "ignore" } else { "exit" })
                .stdin(Stdio::null())
                .stdout(Stdio::piped());
            let child = if detached { spawn_detached(&mut command) } else { command.spawn() }.unwrap();
            let mut child = Self { child, port: 0 };
            let mut line = String::new();
            let mut out = BufReader::new(child.child.stdout.take().unwrap());
            while out.read_line(&mut line).unwrap() != 0 {
                if let Some(port) = line.trim().strip_prefix("test-listener:") {
                    child.port = port.parse().unwrap();
                    return child;
                }
                line.clear();
            }
            panic!("child did not report its loopback port");
        }
        fn pid(&self) -> i32 {
            self.child.id().try_into().unwrap()
        }
        fn port_open(&self) -> bool {
            TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], self.port)), POLL).is_ok()
        }
        fn signal(&mut self) -> i32 {
            self.child.try_wait().unwrap().expect("down waited for exit").signal().expect("terminated by signal")
        }
    }
    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    #[test]
    fn loopback_child() {
        let Ok(mode) = std::env::var("CLAKTORY_QA_SHUTDOWN_TEST_CHILD") else { return };
        // SAFETY: this dedicated child changes only its own SIGTERM disposition.
        unsafe {
            libc::signal(libc::SIGTERM, if mode == "ignore" { libc::SIG_IGN } else { libc::SIG_DFL });
        }
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).unwrap();
        println!("test-listener:{}", listener.local_addr().unwrap().port());
        for connection in listener.incoming() {
            drop(connection.unwrap());
        }
    }

    fn setup(root: &Path, backend: &Listener, account: Option<&Listener>, model: Option<&Listener>, stamped: bool) -> Sandbox {
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        for name in ["factoryd", "claktory-account", "claktory-qa"] {
            symlink(std::env::current_exe().unwrap(), bin.join(program(name))).unwrap();
        }
        let dir = root.join("fixture");
        fs::create_dir(&dir).unwrap();
        let stamp = |listener: &Listener| stamped.then(|| started_at(listener.pid()).expect("live child's start"));
        fs::write(
            dir.join("sandbox.json"),
            serde_json::json!({
                "name": "fixture", "bin": bin, "pid": backend.pid(), "port": backend.port,
                "account_pid": account.map(Listener::pid), "account_port": account.map(|s| s.port),
                "model_pid": model.map(Listener::pid), "model_port": model.map(|s| s.port),
                "started": stamp(backend), "account_started": account.and_then(stamp), "model_started": model.and_then(stamp),
            })
            .to_string(),
        )
        .unwrap();
        Sandbox::load(&dir).unwrap()
    }

    #[test]
    fn down_escalates_for_backend_and_waits_for_all_three_ports() {
        let root = Root::new();
        let mut backend = Listener::start(true, true);
        let mut account = Listener::start(true, false);
        let mut model = Listener::start(true, false);
        let sandbox = setup(&root.0, &backend, Some(&account), Some(&model), true);
        // A pruned build must not prevent stopping the same registered processes.
        fs::remove_dir_all(&sandbox.bin).unwrap();
        assert!(backend.port_open() && account.port_open() && model.port_open());
        down(&sandbox, false).unwrap();
        assert_eq!(backend.signal(), libc::SIGKILL);
        assert_eq!(account.signal(), libc::SIGTERM);
        assert_eq!(model.signal(), libc::SIGTERM);
        assert!(!backend.port_open() && !account.port_open() && !model.port_open());
        assert!(!sandbox.dir.exists());
    }

    #[test]
    fn down_stops_legacy_backend_even_without_its_own_group() {
        let root = Root::new();
        let mut backend = Listener::start(false, false);
        let sandbox = setup(&root.0, &backend, None, None, false);
        assert!(backend.port_open());
        down(&sandbox, true).unwrap();
        assert_eq!(backend.signal(), libc::SIGTERM);
        assert!(!backend.port_open());
        assert!(sandbox.dir.join("sandbox.json").is_file());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn down_stops_legacy_backend_in_its_sandbox_after_build_was_pruned() {
        let root = Root::new();
        let bin = root.0.join("pruned-bin");
        let dir = root.0.join("fixture");
        fs::create_dir(&bin).unwrap();
        fs::create_dir(&dir).unwrap();
        let exe = bin.join("factoryd");
        fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let mut command = Command::new(&exe);
        command.current_dir(&dir);
        let mut backend = Listener::spawn(command, true, false);
        let record = dir.join("sandbox.json");
        fs::write(&record, serde_json::json!({ "name": "fixture", "bin": bin, "pid": backend.pid(), "port": backend.port }).to_string())
            .unwrap();
        let sandbox = Sandbox::load(&dir).unwrap();
        assert_eq!(super::super::running_program(backend.pid()).as_deref(), Some(exe.as_path()));
        fs::remove_dir_all(&bin).unwrap();
        assert!(super::super::running_program(backend.pid()).is_none());
        assert!(backend.port_open());
        down(&sandbox, false).unwrap();
        assert_eq!(backend.signal(), libc::SIGTERM);
        assert!(!backend.port_open() && !record.exists());
    }

    #[test]
    fn down_keeps_registry_and_names_pid_when_identity_is_unverified() {
        let root = Root::new();
        let mut backend = Listener::start(true, false);
        let mut sandbox = setup(&root.0, &backend, None, None, true);
        sandbox.started = Some("another process".to_owned());
        let error = down(&sandbox, false).unwrap_err().message;
        assert!(error.contains(&format!("PID {}", backend.pid())) && error.contains(&format!("port {}", backend.port)), "{error}");
        assert!(sandbox.dir.join("sandbox.json").is_file());
        assert!(backend.port_open() && backend.child.try_wait().unwrap().is_none());
    }
}
