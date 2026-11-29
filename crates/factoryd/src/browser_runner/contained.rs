//! What a Mac's runner proves before every start, as the browser's own
//! user, from its own context (the browser's daemon, in the system's
//! domain, outside the person's session): it can't reach the person's
//! clipboard or screen, pf keeps it off this Mac and its network, Chrome's
//! policy is forced, and neither the person's home nor their iPhone's
//! pairing records can be read. Any of them failing means no Chrome, and
//! the reason goes to factoryd. Blocked connections hang rather than being
//! refused (pf sends no reset for what this Mac itself sends), so each is
//! given a short time, all at once.

use std::ffi::{CStr, CString, c_char, c_void};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a connection the firewall blocks is given before it counts as
/// blocked.
const HANG: Duration = Duration::from_millis(1500);

/// factoryd's ports, the real Claktory's and the dev one's: the browser
/// mustn't reach either.
const FACTORYD_PORTS: [u16; 2] = [7420, 7421];

/// The cloud metadata address, which a page mustn't reach on any host.
const METADATA: Ipv4Addr = Ipv4Addr::new(169, 254, 169, 254);

/// Tailscale's own resolver, there on any Mac on a tailnet: the
/// tailnet's addresses (100.64.0.0/10) are refused like the LAN's.
const TAILNET: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(100, 100, 100, 100)), 53);

/// Where a paired iPhone's or iPad's records are.
const LOCKDOWN: &str = "/var/db/lockdown";

/// The Mach services of the person's session: the pasteboard and the
/// screen's server.
const SESSION_SERVICES: [&str; 2] = ["com.apple.pasteboard.1", "com.apple.windowserver.active"];

/// What a failed check is about, for the person's sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Problem {
    Network,
    Clipboard,
    Screen,
    Policy,
    Files,
    Other,
}

/// A check that failed: what it's about, and why, in a sentence.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Refused {
    pub problem: Problem,
    pub why: String,
}

/// Every check, in order; the first that fails says why.
pub(crate) fn check(asker: u32) -> Result<(), Refused> {
    if super::uncontained() {
        return Ok(());
    }
    let about = |problem: Problem| move |why: String| Refused { problem, why };
    // SAFETY: getuid can't fail.
    let me = unsafe { libc::getuid() };
    if me == 0 || me == asker {
        return Err(about(Problem::Other)("Claktory's browser would run as you or as the system, not as its own user, so it didn't start".to_owned()));
    }
    let home = home(asker).map_err(about(Problem::Other))?;
    no_clipboard().map_err(about(Problem::Clipboard))?;
    no_screen().map_err(about(Problem::Screen))?;
    no_capture().map_err(about(Problem::Screen))?;
    firewall().map_err(about(Problem::Network))?;
    no_ipv6().map_err(about(Problem::Network))?;
    policy_forced().map_err(about(Problem::Policy))?;
    unreadable(Path::new(LOCKDOWN), "your iPhone's pairing records").map_err(about(Problem::Files))?;
    unreadable(&home, "your home folder").map_err(about(Problem::Files))?;
    for inside in [home.join("Library"), home.join(".factory")] {
        untraversed(&inside).map_err(about(Problem::Files))?;
    }
    Ok(())
}

/// `factoryd browser-runner check`: the checks alone, as a start runs
/// them (Test again), said as one JSON object; 0 only when all hold.
pub(crate) fn main() -> std::process::ExitCode {
    let refused = check(super::asker()).err();
    let said = serde_json::json!({"ok": refused.is_none(), "refused": refused});
    println!("{said}");
    if refused.is_none() { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
}

/// No pasteboard of a session, looked up as any app would.
fn no_clipboard() -> Result<(), String> {
    if looked_up(SESSION_SERVICES[0]) {
        return Err("Claktory's browser could reach your clipboard, so it didn't start".to_owned());
    }
    Ok(())
}

/// No screen of a session: neither its server nor the session itself.
fn no_screen() -> Result<(), String> {
    if looked_up(SESSION_SERVICES[1]) {
        return Err("Claktory's browser could reach your screen, so it didn't start".to_owned());
    }
    // SAFETY: returns a dictionary we own, or null outside a session.
    let session = unsafe { CGSessionCopyCurrentDictionary() };
    if !session.is_null() {
        // SAFETY: the dictionary returned above, released once.
        unsafe { CFRelease(session) };
        return Err("Claktory's browser runs in your login session, where it could reach your screen, so it didn't start".to_owned());
    }
    Ok(())
}

/// Whether `service` is in this process's bootstrap.
fn looked_up(service: &str) -> bool {
    let Ok(name) = CString::new(service) else { return false };
    let mut port: u32 = 0;
    // SAFETY: a lookup in our own bootstrap with a C string that outlives
    // it; a port we get is ours, and given back at once.
    unsafe {
        if bootstrap_look_up(bootstrap_port, name.as_ptr(), &mut port) != 0 || port == 0 {
            return false;
        }
        mach_port_deallocate(mach_task_self_, port);
    }
    true
}

/// The main display can't be captured: macOS's own screencapture, run
/// here, makes no picture.
fn no_capture() -> Result<(), String> {
    let probe = std::env::temp_dir().join(format!("claktory-capture-{}.png", std::process::id()));
    let _ = std::fs::remove_file(&probe);
    let child = std::process::Command::new("/usr/sbin/screencapture")
        .args(["-x", "-t", "png"])
        .arg(&probe)
        .env_clear()
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    if let Ok(mut child) = child {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while matches!(child.try_wait(), Ok(None)) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    let captured = std::fs::metadata(&probe).is_ok_and(|found| found.len() > 0);
    let _ = std::fs::remove_file(&probe);
    if captured {
        return Err("Claktory's browser could capture your screen, so it didn't start".to_owned());
    }
    Ok(())
}

/// Where a connection was tried, and what counts as reaching it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    /// A listener of the runner's own: anything but connecting is the
    /// firewall's doing.
    Own(SocketAddr),
    /// Someone else's (factoryd's port, the router, the metadata address):
    /// connected, or refused, is an answer from it.
    Other(SocketAddr),
}

impl Target {
    fn address(self) -> SocketAddr {
        match self {
            Target::Own(address) | Target::Other(address) => address,
        }
    }

    /// Whether what connecting gave means the address was reached.
    fn reached(self, result: &std::io::Result<TcpStream>) -> bool {
        match (self, result) {
            (_, Ok(_)) => true,
            (Target::Other(_), Err(error)) => error.kind() == std::io::ErrorKind::ConnectionRefused,
            (Target::Own(_), Err(_)) => false,
        }
    }
}

/// pf keeps the browser's user off this Mac and its network: listeners of
/// its own on every address of this Mac, factoryd's ports, the router and
/// the metadata address, all tried at once and none reached.
fn firewall() -> Result<(), String> {
    let checking = |error: std::io::Error| format!("Claktory's browser couldn't check its network rules: {error}");
    let v4 = TcpListener::bind("0.0.0.0:0").map_err(checking)?;
    let v6 = super::v6_only_listener();
    let v4_port = v4.local_addr().map_err(checking)?.port();
    let v6_port = v6.as_ref().map(TcpListener::local_addr).transpose().map_err(checking)?.map(|address| address.port());
    let mut targets: Vec<Target> = super::targets(v4_port, v6_port, super::own_addresses()).into_iter().map(Target::Own).collect();
    targets.extend(FACTORYD_PORTS.map(|port| Target::Other(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port))));
    targets.extend(gateways().into_iter().flat_map(|gateway| [80, 53].map(|port| Target::Other(SocketAddr::new(gateway, port)))));
    targets.push(Target::Other(SocketAddr::new(IpAddr::V4(METADATA), 80)));
    targets.push(Target::Other(TAILNET));
    let tries: Vec<_> = targets
        .into_iter()
        .map(|target| std::thread::spawn(move || (target, target.reached(&TcpStream::connect_timeout(&target.address(), HANG)))))
        .collect();
    let reached: Vec<SocketAddr> = tries.into_iter().filter_map(|attempt| attempt.join().ok()).filter(|(_, reached)| *reached).map(|(target, _)| target.address()).collect();
    drop((v4, v6));
    let reached: Vec<SocketAddr> = reached.into_iter().chain(datagrams_reached()).collect();
    match reached.first() {
        Some(address) => Err(format!(
            "Claktory's browser could reach {}, so its network rules aren't in place and it didn't start: set it up again",
            address.ip()
        )),
        None => Ok(()),
    }
}

/// UDP to this Mac's own addresses (WebRTC and QUIC are UDP): a datagram
/// to a listener of the runner's own at each, v4 and v6, and any that
/// arrives was let through.
fn datagrams_reached() -> Vec<SocketAddr> {
    use std::net::UdpSocket;
    let mut reached = Vec::new();
    let own = super::own_addresses();
    for (any, loopback) in [("0.0.0.0:0", IpAddr::V4(Ipv4Addr::LOCALHOST)), ("[::]:0", IpAddr::V6(std::net::Ipv6Addr::LOCALHOST))] {
        let (Ok(listener), Ok(sender)) = (UdpSocket::bind(any), UdpSocket::bind(any)) else { continue };
        let Ok(port) = listener.local_addr().map(|address| address.port()) else { continue };
        let targets: Vec<SocketAddr> = std::iter::once(loopback)
            .chain(own.iter().copied().filter(|address| address.is_ipv4() == loopback.is_ipv4() && !address.is_loopback()))
            .filter(|address| !matches!(address, IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80))
            .map(|address| SocketAddr::new(address, port))
            .collect();
        for target in &targets {
            let _ = sender.send_to(b"claktory-browser", target);
        }
        let _ = listener.set_read_timeout(Some(HANG));
        let mut buffer = [0u8; 64];
        while let Ok((_, from)) = listener.recv_from(&mut buffer) {
            reached.push(from);
            let _ = listener.set_read_timeout(Some(Duration::from_millis(100)));
        }
    }
    reached
}

/// The routers of this Mac's networks: `route`'s default gateways.
fn gateways() -> Vec<IpAddr> {
    let said = std::process::Command::new("/sbin/route").args(["-n", "get", "default"]).env_clear().stderr(std::process::Stdio::null()).output();
    said.map(|said| parse_gateways(&String::from_utf8_lossy(&said.stdout))).unwrap_or_default()
}

/// The `gateway:` lines of `route get`'s answer that are addresses.
fn parse_gateways(said: &str) -> Vec<IpAddr> {
    said.lines().filter_map(|line| line.trim().strip_prefix("gateway:")).filter_map(|gateway| gateway.trim().parse().ok()).collect()
}

/// No IPv6 out: a public IPv6 address hangs, or this Mac has no route
/// there. Connected, or refused by the far end, means the rule isn't
/// loaded.
fn no_ipv6() -> Result<(), String> {
    let result = TcpStream::connect_timeout(&super::PUBLIC_V6, HANG);
    if Target::Other(super::PUBLIC_V6).reached(&result) {
        return Err("Claktory's browser could reach the internet over IPv6, so its network rules aren't in place and it didn't start: set it up again".to_owned());
    }
    Ok(())
}

/// Every key of Chrome's policy is forced on this user (a managed
/// preference, which only root can write) and says what the runner's
/// policy says.
fn policy_forced() -> Result<(), String> {
    let wanted = super::chrome::mac_policy();
    let app = CfString::new("com.google.Chrome");
    for (key, value) in &wanted {
        let name = CfString::new(key);
        // SAFETY: two CFStrings we hold for the call.
        let forced = unsafe { CFPreferencesAppValueIsForced(name.0, app.0) } != 0;
        if !forced || preference(&name, &app).as_ref() != Some(value) {
            return Err(format!("Chrome's settings for Claktory's browser aren't locked in place ({key}), so it didn't start: set it up again"));
        }
    }
    Ok(())
}

/// What CFPreferences gives for `key` of `app`, as JSON: a boolean, a
/// whole number, a string, or a list of those; None for anything else.
fn preference(key: &CfString, app: &CfString) -> Option<serde_json::Value> {
    // SAFETY: a copy we own, released once read.
    let value = unsafe { CFPreferencesCopyAppValue(key.0, app.0) };
    if value.is_null() {
        return None;
    }
    let read = json_of(value);
    // SAFETY: the copy made above.
    unsafe { CFRelease(value) };
    read
}

fn json_of(value: *const c_void) -> Option<serde_json::Value> {
    // SAFETY: `value` is a live CF object; each accessor matches its type.
    unsafe {
        let kind = CFGetTypeID(value);
        if kind == CFBooleanGetTypeID() {
            return Some(serde_json::Value::Bool(CFBooleanGetValue(value) != 0));
        }
        if kind == CFNumberGetTypeID() {
            let mut number: i64 = 0;
            return (CFNumberGetValue(value, NUMBER_I64, (&raw mut number).cast()) != 0).then(|| serde_json::Value::from(number));
        }
        if kind == CFStringGetTypeID() {
            let mut buffer = vec![0 as c_char; 1024];
            if CFStringGetCString(value, buffer.as_mut_ptr(), buffer.len() as isize, UTF8) == 0 {
                return None;
            }
            return Some(serde_json::Value::String(CStr::from_ptr(buffer.as_ptr()).to_string_lossy().into_owned()));
        }
        if kind == CFArrayGetTypeID() {
            let count = CFArrayGetCount(value).clamp(0, 64);
            return (0..count).map(|at| json_of(CFArrayGetValueAtIndex(value, at))).collect::<Option<Vec<_>>>().map(serde_json::Value::Array);
        }
    }
    None
}

/// A folder the browser's user mustn't list: refused, or not there.
fn unreadable(folder: &Path, what: &str) -> Result<(), String> {
    match std::fs::read_dir(folder) {
        Ok(_) => Err(format!("Claktory's browser could read {what}, so it didn't start: set it up again")),
        Err(_) => Ok(()),
    }
}

/// A path in the person's home the browser's user mustn't even reach: its
/// home refuses going through it (a browser user in the staff group, or
/// an ACL granting search, would find it there or not, either way).
fn untraversed(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => Ok(()),
        _ => Err("Claktory's browser could go into your home folder, so it didn't start: set it up again".to_owned()),
    }
}

/// The home folder of the person with `uid`.
fn home(uid: u32) -> Result<PathBuf, String> {
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buffer = vec![0 as c_char; 16 * 1024];
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: getpwuid_r into our own entry and buffer, which outlive it.
    let failed = unsafe { libc::getpwuid_r(uid, &mut entry, buffer.as_mut_ptr(), buffer.len(), &mut found) };
    if failed != 0 || found.is_null() || entry.pw_dir.is_null() {
        return Err("Claktory's browser couldn't find whose browser it is, so it didn't start".to_owned());
    }
    // SAFETY: pw_dir points into `buffer`, still alive.
    let dir = unsafe { CStr::from_ptr(entry.pw_dir) };
    Ok(PathBuf::from(dir.to_string_lossy().into_owned()))
}

/// A CFString of ours, released when dropped.
struct CfString(*const c_void);

impl CfString {
    fn new(text: &str) -> CfString {
        // SAFETY: bytes that live across the call; the string made is ours.
        CfString(unsafe { CFStringCreateWithBytes(std::ptr::null(), text.as_ptr(), text.len() as isize, UTF8, 0) })
    }
}

impl Drop for CfString {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the string we made, released once.
            unsafe { CFRelease(self.0) };
        }
    }
}

const UTF8: u32 = 0x0800_0100;
const NUMBER_I64: isize = 4;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithBytes(allocator: *const c_void, bytes: *const u8, length: isize, encoding: u32, external: u8) -> *const c_void;
    fn CFPreferencesAppValueIsForced(key: *const c_void, app: *const c_void) -> u8;
    fn CFPreferencesCopyAppValue(key: *const c_void, app: *const c_void) -> *const c_void;
    fn CFRelease(object: *const c_void);
    fn CFGetTypeID(object: *const c_void) -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(boolean: *const c_void) -> u8;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: *const c_void, kind: isize, value: *mut c_void) -> u8;
    fn CFStringGetTypeID() -> usize;
    fn CFStringGetCString(string: *const c_void, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFArrayGetTypeID() -> usize;
    fn CFArrayGetCount(array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(array: *const c_void, at: isize) -> *const c_void;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGSessionCopyCurrentDictionary() -> *const c_void;
}

unsafe extern "C" {
    static bootstrap_port: u32;
    static mach_task_self_: u32;
    fn bootstrap_look_up(bootstrap: u32, name: *const c_char, port: *mut u32) -> i32;
    fn mach_port_deallocate(task: u32, port: u32) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run as the person, in their session, every check that's about them
    /// fails: what proves the browser's user can't reach them can't pass
    /// for the person themselves.
    #[test]
    fn the_person_themselves_fails_the_checks() {
        // SAFETY: getuid can't fail.
        let me = unsafe { libc::getuid() };
        assert!(unreadable(&home(me).unwrap(), "your home folder").is_err(), "the person reads their own home");
        assert!(untraversed(&home(me).unwrap().join("Library")).is_err(), "the person goes into their own home");
        // Their own datagrams reach their own listener.
        assert!(!datagrams_reached().is_empty());
        assert!(policy_forced().is_err(), "no policy is forced on the person");
    }

    /// Someone else's address answering, connected or refused, counts as
    /// reached; a hang or no route doesn't. The runner's own listener counts
    /// only when it's connected to.
    #[test]
    fn what_counts_as_reaching_an_address() {
        let address: SocketAddr = "192.168.1.1:80".parse().unwrap();
        let refused = || Err(std::io::Error::from(std::io::ErrorKind::ConnectionRefused));
        let hung = || Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
        assert!(Target::Other(address).reached(&refused()));
        assert!(!Target::Other(address).reached(&hung()));
        assert!(!Target::Own(address).reached(&refused()));
        assert!(!Target::Own(address).reached(&hung()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let own = listener.local_addr().unwrap();
        assert!(Target::Own(own).reached(&TcpStream::connect_timeout(&own, HANG)));
    }

    #[test]
    fn the_routers_are_read_from_route() {
        let said = "   route to: default\ndestination: default\n       mask: default\n    gateway: 192.168.1.254\n  interface: en0\n";
        assert_eq!(parse_gateways(said), vec![IpAddr::V4(Ipv4Addr::new(192, 168, 1, 254))]);
        assert!(parse_gateways("    gateway: link#14\n").is_empty());
    }
}
