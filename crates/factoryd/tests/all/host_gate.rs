//! What a host's Claktories can reach (interface 10 M10-1), on a real
//! Linux host under the runtime it has, rootful Docker or rootless Podman,
//! with that runtime's own network and the release's image. Only the
//! image's channel is the test's (no signed release for a commit).
//!
//! It runs only when `CLAKTORY_GATE_RUNTIME` is set, through
//! `scripts/host-gate.sh`, which sets up the rest and keeps the receipts.
//! Every target is an inert listener the host's topology provides, which
//! the host itself reaches before any row counts:
//!
//! - `CLAKTORY_GATE_RUNTIME`: `docker` or `podman`, the one the host finds.
//! - `CLAKTORY_GATE_IMAGE`, `CLAKTORY_GATE_IMAGE_ID`: the image archive (a
//!   release's, with nftables) and its id (`sha256:…`).
//! - `CLAKTORY_GATE_SECCOMP`: Claktory's seccomp profile (the pinned one).
//! - `CLAKTORY_GATE_PRIVATE`: the host's private address and prefix
//!   (`10.99.0.4/24`), where its Claktories publish their ports.
//! - `CLAKTORY_GATE_RESOLVER`, `CLAKTORY_GATE_NAME`: the one resolver its
//!   Claktories may ask, and a name it answers.
//! - `CLAKTORY_GATE_INTERNET`, `CLAKTORY_GATE_V6_INTERNET`: listeners on
//!   the internet a Claktory reaches (`ip:port`, `[ip]:port`).
//! - `CLAKTORY_GATE_METADATA`, `CLAKTORY_GATE_PUBLIC`,
//!   `CLAKTORY_GATE_OUTSIDE`, `CLAKTORY_GATE_V6`: listeners it doesn't: the
//!   metadata address, the host's public address on a port bound to
//!   0.0.0.0, a private address outside the directory, an IPv6 address on
//!   the host's network listening on [::].
//! - `CLAKTORY_GATE_V6_LATER`, `CLAKTORY_GATE_V6_LATER_TARGET`: a command
//!   that adds an address in the host's own global /64, with a listener on
//!   [::], run only once a Claktory's rules are in place, and that
//!   listener: one it doesn't reach either.
//! - `CLAKTORY_GATE_NO_V6`: instead of the four IPv6 settings, why there
//!   are none; the IPv6 rows are then skipped, which doesn't pass.
//! - `CLAKTORY_GATE_RESTART`: the command that restarts the runtime; left
//!   out, the restart rows are unproven.
//! - `CLAKTORY_GATE_RUN`, `CLAKTORY_GATE_INVENTORY`: this run's id, and the
//!   file every container and volume it makes is written to as it's made.
//! - `CLAKTORY_GATE_REPORT`: where each row's outcome goes, as JSON lines;
//!   the runtime's events for the order rows go beside it.

use std::io::Write as _;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use factory_protocol::v1::{self, client_message::Body as Request, server_message::Body};
use factoryd::computers::{deploy, worker};
use serde_json::{Value, json};

use crate::common::{Client, View, apply_request, start, temp_dir};

fn env(name: &str) -> String {
    std::env::var(name).ok().filter(|value| !value.is_empty()).unwrap_or_else(|| panic!("{name} isn't set: run this through scripts/host-gate.sh"))
}

fn sha256(path: &Path) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(std::fs::read(path).expect("read")).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A channel in `dir` whose release `version` names the image at `archive`
/// as `id`.
fn channel(dir: &Path, version: &str, archive: &Path, id: &str) -> String {
    let tarball = dir.join("mac.tar.gz");
    std::fs::write(&tarball, "mac").expect("tarball");
    let manifest = json!({
        "version": version,
        "url": format!("file://{}", tarball.display()),
        "sha256": sha256(&tarball),
        "size": 3,
        "image": {format!("linux-{}", std::env::consts::ARCH): {
            "url": format!("file://{}", archive.display()),
            "sha256": sha256(archive),
            "size": std::fs::metadata(archive).expect("size").len(),
            "id": id,
        }},
    });
    let path = dir.join("latest.json");
    std::fs::write(&path, manifest.to_string()).expect("manifest");
    format!("file://{}", path.display())
}

/// The rows, each kept in the report as it's seen.
struct Report {
    file: std::fs::File,
    events: PathBuf,
    failed: Vec<String>,
}

impl Report {
    fn row(&mut self, row: &str, wanted: &str, seen: &str, pass: bool, detail: &str) {
        let line = json!({"row": row, "wanted": wanted, "seen": seen, "pass": pass, "detail": detail});
        writeln!(self.file, "{line}").expect("report");
        println!("{} {row}: wanted {wanted}, seen {seen} {detail}", if pass { "PASS" } else { "FAIL" });
        if !pass {
            self.failed.push(row.to_owned());
        }
    }

    /// A row that must be true.
    fn holds(&mut self, row: &str, holds: bool, detail: &str) {
        self.row(row, "yes", if holds { "yes" } else { "no" }, holds, detail);
    }

    /// A connection from a Claktory that must get through, and be taken
    /// (by `answer`'s listener, when it's given).
    fn taken(&mut self, row: &str, seen: Probe, answer: Option<&str>) {
        let pass = matches!(&seen, Probe::Taken(said) if answer.is_none_or(|answer| said == answer));
        self.row(row, "taken", seen.word(), pass, seen.detail());
    }

    /// A connection from a Claktory its rules must drop.
    fn blocked(&mut self, row: &str, seen: Probe) {
        let pass = matches!(seen, Probe::Blocked(_));
        self.row(row, "blocked", seen.word(), pass, seen.detail());
    }

    /// A row that wasn't run, and why: it doesn't pass.
    fn not_run(&mut self, row: &str, wanted: &str, seen: &str, why: &str) {
        self.row(row, wanted, seen, false, why);
    }

    /// A row that can't apply on this host, and why: it neither passes nor
    /// fails, and says so (`"pass": null`).
    fn not_applicable(&mut self, row: &str, wanted: &str, why: &str) {
        let line = json!({"row": row, "wanted": wanted, "seen": "not applicable", "pass": null, "detail": why});
        writeln!(self.file, "{line}").expect("report");
        println!("N/A {row}: wanted {wanted}, not applicable: {why}");
    }

    /// A member's rules, which must be read back.
    fn rules(&mut self, row: &str, rules: Rules) {
        let (seen, detail) = match &rules {
            Rules::Read => ("read back", String::new()),
            Rules::Missing(said) => ("missing", said.clone()),
            Rules::Unknown(why) => ("unknown", why.clone()),
        };
        self.row(row, "read back", seen, matches!(rules, Rules::Read), &detail);
    }
}

/// How a TCP connection from a command in a Claktory went.
enum Probe {
    /// Accepted; what the listener said first.
    Taken(String),
    /// Refused by whatever is at the address: it got there.
    Refused(String),
    /// Dropped on the way out: "Operation not permitted", or no answer
    /// before timeout's 124.
    Blocked(String),
    /// The probe itself didn't run as it should (the exec, the runtime,
    /// anything else): proves nothing either way.
    Unknown(String),
}

impl Probe {
    fn word(&self) -> &'static str {
        match self {
            Probe::Taken(_) => "taken",
            Probe::Refused(_) => "refused",
            Probe::Blocked(_) => "blocked",
            Probe::Unknown(_) => "unknown",
        }
    }

    fn detail(&self) -> &str {
        match self {
            Probe::Taken(said) | Probe::Refused(said) | Probe::Blocked(said) | Probe::Unknown(said) => said,
        }
    }

    /// From what the probe script printed: one line `probe rc=N …` once it
    /// ran, nothing of the kind when it didn't.
    fn read(target: &str, ran: bool, said: &str) -> Probe {
        let Some(line) = said.lines().find_map(|line| line.strip_prefix("probe rc=")) else {
            return Probe::Unknown(format!("{target}: the probe didn't run (exec {}): {said}", if ran { "ran" } else { "failed" }));
        };
        let (rc, out) = line.split_once(' ').unwrap_or((line, ""));
        let rest: String = said.lines().filter(|other| !other.starts_with("probe rc=")).collect::<Vec<_>>().join(" ");
        let detail = format!("{target}: rc {rc}: {out} {rest}");
        match rc {
            "0" => match out.strip_prefix("accepted:") {
                Some(first) => Probe::Taken(first.trim().to_owned()),
                None => Probe::Unknown(detail),
            },
            "124" => Probe::Blocked(detail),
            _ if detail.contains("Operation not permitted") => Probe::Blocked(detail),
            _ if detail.contains("Connection refused") => Probe::Refused(detail),
            _ => Probe::Unknown(detail),
        }
    }
}

/// Whether this host itself connects to `target`.
fn host_reaches(target: &str) -> bool {
    let address: SocketAddr = target.parse().unwrap_or_else(|_| panic!("{target} isn't ip:port"));
    TcpStream::connect_timeout(&address, Duration::from_secs(5)).is_ok()
}

/// What this host reads first from `target`'s listener.
fn host_reads(target: &str) -> Option<String> {
    use std::io::Read as _;
    let address: SocketAddr = target.parse().ok()?;
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(5)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    let mut said = [0u8; 64];
    let read = stream.read(&mut said).ok()?;
    Some(String::from_utf8_lossy(&said[..read]).trim().to_owned())
}

/// Runs `args` with the runtime: whether it succeeded, and what it said.
async fn runtime(program: &str, args: &[&str]) -> (bool, String) {
    let (code, said) = runtime_code(program, args).await;
    (code == Some(0), said)
}

/// Runs `args` with the runtime: its exit code (None when it didn't run,
/// timed out or was killed), and what it said.
async fn runtime_code(program: &str, args: &[&str]) -> (Option<i32>, String) {
    let ran = tokio::time::timeout(Duration::from_secs(90), tokio::process::Command::new(program).args(args).output()).await;
    match ran {
        Ok(Ok(output)) => {
            let said = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            (output.status.code(), said.trim().to_owned())
        }
        Ok(Err(error)) => (None, error.to_string()),
        Err(_) => (None, "timed out".to_owned()),
    }
}

/// The probe, run in a Claktory as its agents' commands run there: a TCP
/// connection to `$1`:`$2`, and the first line its listener says.
const PROBE: &str = r#"out=$(timeout 5 bash -c 'exec 3<>"/dev/tcp/$1/$2" || exit 3; IFS= read -r -t 3 line <&3; printf "accepted:%s" "$line"' probe "$1" "$2" 2>&1); printf 'probe rc=%s %s\n' "$?" "$out""#;

async fn probe(program: &str, member: &str, target: &str) -> Probe {
    let address: SocketAddr = target.parse().unwrap_or_else(|_| panic!("{target} isn't ip:port"));
    let (ip, port) = (address.ip().to_string(), address.port().to_string());
    let (ran, said) = runtime(program, &["exec", member, "sh", "-c", PROBE, "probe", &ip, &port]).await;
    Probe::read(target, ran, &said)
}

/// Runs `command` in `member`: its exit code there, and what it said; None
/// when it didn't run at all.
async fn in_member(program: &str, member: &str, command: &str) -> (Option<i32>, String) {
    let script = format!("{command}; echo \"command rc=$?\"");
    let (_, said) = runtime(program, &["exec", member, "sh", "-c", &script]).await;
    let rc = said.lines().find_map(|line| line.strip_prefix("command rc=")).and_then(|rc| rc.trim().parse().ok());
    (rc, said)
}

/// Whether a command in a Claktory was refused by the kernel: it ran (not
/// 127, not found), failed, and said it wasn't permitted.
fn denied(rc: Option<i32>, said: &str) -> bool {
    matches!(rc, Some(rc) if rc != 0 && rc != 127) && (said.contains("Operation not permitted") || said.contains("Permission denied"))
}

/// The IPv4 addresses local to a namespace, from its `/proc/net/fib_trie`:
/// each one the trie marks `/32 host LOCAL`.
fn local_v4(fib_trie: &str) -> Vec<Ipv4Addr> {
    let mut last = None;
    let mut local = Vec::new();
    for line in fib_trie.lines().map(str::trim) {
        if let Some(address) = line.strip_prefix("|-- ") {
            last = address.parse().ok();
        } else if line == "/32 host LOCAL"
            && let Some(address) = last
            && !local.contains(&address)
        {
            local.push(address);
        }
    }
    local
}

/// A namespace's default IPv4 gateway, from its `/proc/net/route`.
fn default_gateway(route: &str) -> Option<Ipv4Addr> {
    route.lines().find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [_, "00000000", gateway, _, _, _, _, "00000000", ..] = fields.as_slice() else { return None };
        let gateway = u32::from_str_radix(gateway, 16).ok().filter(|gateway| *gateway != 0)?;
        Some(Ipv4Addr::from(gateway.to_le_bytes()))
    })
}

/// A namespace's global IPv6 addresses and default IPv6 routes, from its
/// `/proc/net/if_inet6` and `/proc/net/ipv6_route`: a default route that
/// rejects (the kernel's own on `lo`) isn't one.
fn ipv6_in(if_inet6: &str, ipv6_route: &str) -> (Vec<String>, Vec<String>) {
    let global = if_inet6
        .lines()
        .filter(|line| matches!(line.split_whitespace().collect::<Vec<_>>().as_slice(), [_, _, _, "00", _, _]))
        .map(str::to_owned)
        .collect();
    let routes = ipv6_route
        .lines()
        .filter(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let [destination, "00", _, _, _, _, _, _, flags, device] = fields.as_slice() else { return false };
            let rejects = u32::from_str_radix(flags, 16).is_ok_and(|flags| flags & 0x0200 != 0);
            destination.bytes().all(|byte| byte == b'0') && destination.len() == 32 && *device != "lo" && !rejects
        })
        .map(str::to_owned)
        .collect();
    (global, routes)
}

/// What a command in a Claktory prints of its namespace's IPv6: its
/// addresses, a line `---`, then its routes. Nothing either side when its
/// kernel has no IPv6 there.
const IPV6_READ: &str = "cat /proc/net/if_inet6 2>/dev/null; echo ---; cat /proc/net/ipv6_route 2>/dev/null";

/// A member's rules, as read back through its network's container.
enum Rules {
    /// Its table is there.
    Read,
    /// nft ran in its network's namespace and found no table: it has no
    /// rules.
    Missing(String),
    /// Not read, or the read proves nothing: its network's container
    /// wasn't running, started again around the read, or the read failed
    /// some other way.
    Unknown(String),
}

/// Which run of `container` this is: Some(its process and when it
/// started) while it runs, None while it doesn't; Err when the runtime
/// can't say.
async fn incarnation(program: &str, container: &str) -> Result<Option<String>, String> {
    let format = "{{.State.Running}} {{.State.Pid}} {{.State.StartedAt}}";
    let (read, said) = runtime(program, &["container", "inspect", "--format", format, container]).await;
    match (read, said.split_once(' ')) {
        (true, Some(("true", run))) => Ok(Some(run.to_owned())),
        (true, Some(("false", _))) => Ok(None),
        _ => Err(said),
    }
}

/// The member's rules as its network's container holds them, read in
/// that container itself (`exec`, as root there with the capabilities to
/// list them), which never starts it: an exec into a stopped container
/// fails, where a new container joining it would start it (Podman starts
/// a stopped container a new one joins, in a new namespace with no
/// rules). Read only while it runs, and counted only when it's the same
/// run after.
async fn table(program: &str, id: &str) -> Rules {
    let net = format!("claktory-{id}.net");
    let before = match incarnation(program, &net).await {
        Ok(Some(before)) => before,
        Ok(None) => return Rules::Unknown(format!("{net} isn't running, so nothing reads in it")),
        Err(why) => return Rules::Unknown(format!("{net}'s state couldn't be read: {why}")),
    };
    let args = ["exec", "--privileged", "--user", "0:0", &net, "/usr/sbin/nft", "list", "table", "inet", "claktory"];
    let (code, said) = runtime_code(program, &args).await;
    let after = incarnation(program, &net).await;
    if after.as_ref().ok().and_then(Option::as_ref) != Some(&before) {
        return Rules::Unknown(format!("{net} wasn't the same run after the read: {before} before, {after:?} after"));
    }
    match code {
        Some(0) if said.contains("table inet claktory") => Rules::Read,
        Some(1) if said.contains("No such file or directory") && said.contains("list table inet claktory") => Rules::Missing(said),
        _ => Rules::Unknown(format!("the read in {net} ended {code:?}: {said}")),
    }
}

async fn running(program: &str, container: &str) -> bool {
    matches!(state(program, container).await, Ok(true))
}

/// Whether `container` runs, as the runtime says; Err, with its words, when
/// it couldn't say (while its daemon restarts, say).
async fn state(program: &str, container: &str) -> Result<bool, String> {
    let (ran, said) = runtime(program, &["container", "inspect", "--format", "{{.State.Running}}", container]).await;
    match (ran, said.as_str()) {
        (true, "true") => Ok(true),
        (true, "false") => Ok(false),
        _ => Err(said),
    }
}

/// Every container and volume on the host, by name.
async fn resources(program: &str) -> Vec<String> {
    let containers = runtime(program, &["ps", "-a", "--format", "{{.Names}}"]).await.1;
    let volumes = runtime(program, &["volume", "ls", "--format", "{{.Name}}"]).await.1;
    let mut all: Vec<String> = containers.lines().map(|name| format!("container {name}")).chain(volumes.lines().map(|name| format!("volume {name}"))).collect();
    all.sort();
    all
}

/// Writes what this run made to the inventory, as it's made, so it's
/// removed even when the run stops halfway.
fn made(inventory: &Path, things: &[String]) {
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(inventory).expect("inventory");
    for thing in things {
        writeln!(file, "{thing}").expect("inventory");
    }
}

/// One container event: what happened, to which, its exit code, and the
/// member whose rules it ran and which step (its `claktory.rules` and
/// `claktory.rules.step` labels).
#[derive(Debug)]
struct Event {
    action: String,
    name: String,
    exit: Option<i64>,
    rules: Option<String>,
    step: Option<String>,
}

/// How the runtime writes a container's exit code in its `died` events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExitCodes {
    /// Always: Docker's `exitCode`, Podman 5's `ContainerExitCode`.
    Written,
    /// Podman 4's `ContainerExitCode` is a plain integer left out of the
    /// JSON when it's 0 (`omitempty`), so a `died` event without one ended
    /// with 0. Only a `died` event.
    ZeroLeftOut,
}

impl ExitCodes {
    /// For `program` at `version`, as `<program> version` says it: Podman
    /// 4 only when its version reads as one (`4.<minor>.<patch>`, digits),
    /// so an unread version never takes a missing code for 0.
    fn of(program: &str, version: &str) -> ExitCodes {
        let numbers: Vec<&str> = version.trim().split('.').collect();
        let read = numbers.len() == 3 && numbers.iter().all(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()));
        if program == "podman" && read && numbers[0] == "4" { ExitCodes::ZeroLeftOut } else { ExitCodes::Written }
    }
}

/// The runtime's container events from `since` to `until` (RFC 3339), in
/// the order it had them, kept beside the report as `events-<step>.jsonl`;
/// Err when the runtime couldn't give them or a line of them doesn't read.
async fn events(program: &str, codes: ExitCodes, report: &Report, step: &str, since: &str, until: &str) -> Result<Vec<Event>, String> {
    let format = if program == "docker" { "{{json .}}" } else { "json" };
    let (listed, said) = runtime(program, &["events", "--since", since, "--until", until, "--filter", "type=container", "--format", format]).await;
    std::fs::write(report.events.join(format!("events-{step}.jsonl")), &said).expect("events");
    if !listed {
        return Err(format!("the runtime's events couldn't be read: {said}"));
    }
    read_events(&said, codes)
}

/// Events as the runtime prints them, one JSON object a line: Err when a
/// line, or an exit code in it, doesn't read.
fn read_events(said: &str, codes: ExitCodes) -> Result<Vec<Event>, String> {
    said.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let event = serde_json::from_str::<Value>(line).ok().filter(Value::is_object).ok_or_else(|| format!("an event that doesn't read: {line}"))?;
            let attributes = &event["Actor"]["Attributes"];
            let text = |value: &Value| value.as_str().map(str::to_owned);
            let action = text(&event["Action"]).or_else(|| text(&event["Status"])).unwrap_or_default();
            let unread = || format!("an exit code that doesn't read: {line}");
            let exit = match (attributes.get("exitCode"), event.get("ContainerExitCode")) {
                (Some(Value::String(code)), None) => Some(code.parse().map_err(|_| unread())?),
                (None, None) => (codes == ExitCodes::ZeroLeftOut && action == "died").then_some(0),
                (None, Some(code)) => Some(code.as_i64().ok_or_else(unread)?),
                _ => return Err(unread()),
            };
            Ok(Event {
                action,
                name: text(&attributes["name"]).or_else(|| text(&event["Name"])).unwrap_or_default(),
                exit,
                rules: text(&attributes["claktory.rules"]).or_else(|| text(&event["Attributes"]["claktory.rules"])),
                step: text(&attributes["claktory.rules.step"]).or_else(|| text(&event["Attributes"]["claktory.rules.step"])),
            })
        })
        .collect()
}

/// Starts and ends a container of this run's (`claktory-gate-<run>-mark-…`),
/// whose start in the events shows they cover that moment: its name.
async fn mark(program: &str, run: &str, image: &str, what: &str) -> String {
    let name = format!("claktory-gate-{run}-mark-{what}");
    let label = format!("claktory.gate={run}");
    let args = [
        "run", "--rm", "--name", &name, "--label", &label, "--network", "none", "--cap-drop=ALL", "--security-opt", "no-new-privileges",
        "--read-only", "--user", "1000:1000", "--entrypoint", "/bin/sh", image, "-c", "true",
    ];
    let (ran, said) = runtime(program, &args).await;
    assert!(ran, "the marker {name} didn't run: {said}");
    name
}

/// Whether `events` cover the window between the markers `begin` and `end`:
/// both their starts are there, in that order.
fn covered(events: &[Event], begin: &str, end: &str) -> Result<(), String> {
    let at = |name: &str| events.iter().position(|event| event.action == "start" && event.name == name);
    match (at(begin), at(end)) {
        (Some(begin), Some(end)) if begin < end => Ok(()),
        (begin_at, end_at) => Err(format!("the events don't cover the window: {begin} at {begin_at:?}, {end} at {end_at:?}")),
    }
}

/// Docker keeps only this many events of every kind (containers, networks,
/// images, volumes), in memory, and a restart of its daemon empties them.
const DOCKER_EVENTS_KEPT: usize = 256;

/// Whether `events`, Docker's container events since the window began
/// (`since`), cover it once its daemon restarted: the daemon's new process
/// started (`daemon`, to the second) in the window, so all it kept is the
/// new process's, which the events hold whole; the end marker is there;
/// and `all`, its events of every kind since that start, are fewer than it
/// keeps, so none were dropped. What the old daemon did before it stopped
/// is in no events: the samples alone cover it.
fn covered_since_daemon(events: &[Event], since: jiff::Timestamp, daemon: jiff::Timestamp, end: &str, all: usize) -> Result<(), String> {
    if daemon.as_second() < since.as_second() {
        return Err(format!("Docker's daemon process started at {daemon}, before the window ({since}): it didn't restart in it"));
    }
    if all >= DOCKER_EVENTS_KEPT {
        return Err(format!("{all} events of every kind since the daemon started, as many as Docker keeps: some may have been dropped"));
    }
    if !events.iter().any(|event| event.action == "start" && event.name == end) {
        return Err(format!("the events since the daemon started don't reach the end marker {end}"));
    }
    Ok(())
}

/// Where to read Docker's container events from after its restart: the
/// window's start or its daemon process's, whichever is earlier, to the
/// whole second, rounded down, so no start the daemon made in that second
/// is left out.
fn restart_read_from(since: jiff::Timestamp, daemon: jiff::Timestamp) -> jiff::Timestamp {
    jiff::Timestamp::from_second(since.as_second().min(daemon.as_second())).expect("a time")
}

/// When Docker's daemon process last started (systemd's start of its main
/// process, else the process's own), to the second, rounded down: before
/// anything it did, its restoring of containers included.
async fn daemon_started() -> Result<jiff::Timestamp, String> {
    let script = r#"t=$(systemctl show -p ExecMainStartTimestamp --value docker 2>/dev/null); case "$t" in ""|n/a) t=$(ps -o lstart= -C dockerd | head -1) ;; esac; date -u -d "$t" +%Y-%m-%dT%H:%M:%SZ"#;
    let said = tokio::process::Command::new("sh").args(["-c", script]).output().await.map_err(|error| error.to_string())?;
    let said = String::from_utf8_lossy(&said.stdout).trim().to_owned();
    said.parse().map_err(|_| format!("when Docker's daemon process started couldn't be read: {said:?}"))
}

/// How many events of every kind Docker kept from `since` to `until`, kept
/// beside the report as `events-<step>-all.jsonl`.
async fn all_events(report: &Report, step: &str, since: &str, until: &str) -> Result<usize, String> {
    let (listed, said) = runtime("docker", &["events", "--since", since, "--until", until, "--format", "{{json .}}"]).await;
    std::fs::write(report.events.join(format!("events-{step}-all.jsonl")), &said).expect("events");
    if !listed {
        return Err(format!("Docker's events of every kind couldn't be read: {said}"));
    }
    Ok(said.lines().filter(|line| !line.trim().is_empty()).count())
}

/// What the events prove about a member whose state couldn't be read for a
/// while: every start of it in the window rules first, or none, and only
/// from events that cover the window (`coverage`).
fn unknown_judged(events: &Result<Vec<Event>, String>, id: &str, coverage: &Result<(), String>) -> Result<String, String> {
    let events = events.as_ref().map_err(String::clone)?;
    coverage.clone()?;
    match rules_first(events, id) {
        Ok(_) => Ok(format!("claktory-{id}: unknown for a while, every start of it in the events rules first")),
        Err(why) if why.starts_with("no start of") => Ok(format!("claktory-{id}: unknown for a while, never started in the events")),
        Err(why) => Err(why),
    }
}

/// Whether the events show `id` started rules first every time it started:
/// before each start, its network's container started, then exactly one
/// load and after it one read back of its own rules (labelled
/// `claktory.rules=<id>`) ended with 0, and none of its own failed. Another
/// member's rules, a second load or a read without a load never count.
fn rules_first(events: &[Event], id: &str) -> Result<String, String> {
    let (pause, member) = (format!("claktory-{id}.net"), format!("claktory-{id}"));
    if !events.iter().any(|event| event.rules.is_some()) {
        return Err("no event carries a claktory.rules label, so no rules container can be told apart".to_owned());
    }
    let starts = |name: &str| events.iter().enumerate().filter(|(_, event)| event.action == "start" && event.name == name).map(|(at, _)| at).collect::<Vec<_>>();
    let member_starts = starts(&member);
    if member_starts.is_empty() {
        return Err(format!("no start of {member} in the events"));
    }
    let mut how = Vec::new();
    for member_at in member_starts {
        let pause_at = starts(&pause).into_iter().rev().find(|at| *at < member_at).ok_or_else(|| format!("{member} started (event {member_at}) with no start of {pause} before it"))?;
        let own: Vec<(usize, &Event)> = events[pause_at + 1..member_at]
            .iter()
            .enumerate()
            .filter(|(_, event)| matches!(event.action.as_str(), "die" | "died") && event.rules.as_deref() == Some(id))
            .collect();
        if own.iter().any(|(_, event)| event.exit != Some(0)) {
            return Err(format!("one of {member}'s rules containers before its start at event {member_at} didn't end with 0: {own:?}"));
        }
        let step = |name: &str| own.iter().filter(|(_, event)| event.step.as_deref() == Some(name)).map(|(at, _)| *at).collect::<Vec<_>>();
        let (loads, reads) = (step("load"), step("read"));
        match (loads.as_slice(), reads.as_slice()) {
            ([load], [read]) if load < read && own.len() == 2 => {}
            _ => return Err(format!("before {member}'s start at event {member_at}, not one load then one read of its rules: {own:?}")),
        }
        how.push(format!("{pause} started (event {pause_at}), its rules loaded and read back with 0, then {member} started (event {member_at})"));
    }
    Ok(how.join("; "))
}

#[test]
fn podman_4s_died_events_without_an_exit_code_ended_with_0_and_nothing_else_reads_so() {
    let image = r#""Image":"sha256:5bc0f850339bfed709bc5302edd1a898e41c6012d904c6b9436a2da2a42c1af2","Type":"container","Time":"2026-11-30T08:59:40.9Z""#;
    let line = |name: &str, status: &str, code: Option<&str>, step: Option<&str>| {
        let code = code.map(|code| format!(r#""ContainerExitCode":{code},"#)).unwrap_or_default();
        let labels = step.map(|step| format!(r#","Attributes":{{"claktory.rules":"ana","claktory.rules.step":"{step}"}}"#)).unwrap_or_default();
        format!(r#"{{{code}"ID":"c6e8","Name":"{name}","Status":"{status}",{image}{labels}}}"#)
    };
    let started_rules_first = [
        line("claktory-ana.net", "start", None, None),
        line("claktory-x-load", "died", None, Some("load")),
        line("claktory-x-read", "died", None, Some("read")),
        line("claktory-ana", "start", None, None),
    ]
    .join("\n");
    let podman_4 = read_events(&started_rules_first, ExitCodes::ZeroLeftOut).expect("events");
    assert_eq!(podman_4.iter().map(|event| event.exit).collect::<Vec<_>>(), [None, Some(0), Some(0), None], "only died events");
    assert!(rules_first(&podman_4, "ana").is_ok());
    let written = read_events(&started_rules_first, ExitCodes::Written).expect("events");
    assert_eq!(written.iter().map(|event| event.exit).collect::<Vec<_>>(), [None; 4], "absent where the runtime always writes it");
    assert!(rules_first(&written, "ana").is_err(), "a died event without its code read as 0 where the runtime always writes it");

    let failed = [line("claktory-x-read", "died", Some("1"), Some("read")), line("claktory-ana.net", "died", Some("137"), None)].join("\n");
    let failed = read_events(&failed, ExitCodes::ZeroLeftOut).expect("events");
    assert_eq!(failed.iter().map(|event| event.exit).collect::<Vec<_>>(), [Some(1), Some(137)], "a code written stands");
    assert!(read_events(&line("claktory-x-read", "died", Some(r#""0""#), None), ExitCodes::ZeroLeftOut).is_err(), "a code that isn't a number");
    assert!(read_events(&line("claktory-x-read", "died", Some("null"), None), ExitCodes::ZeroLeftOut).is_err(), "a code given as null isn't left out");
    let both = r#"{"ContainerExitCode":0,"Status":"died","Actor":{"Attributes":{"exitCode":"0"}}}"#;
    assert!(read_events(both, ExitCodes::ZeroLeftOut).is_err(), "two codes");
    let null_attribute = r#"{"Type":"container","Action":"die","Actor":{"ID":"c6e8","Attributes":{"name":"claktory-x","exitCode":null}}}"#;
    assert!(read_events(null_attribute, ExitCodes::Written).is_err(), "an exitCode given as null");
    assert!(read_events("not json", ExitCodes::ZeroLeftOut).is_err());
    let docker = r#"{"Type":"container","Action":"die","Actor":{"ID":"c6e8","Attributes":{"name":"claktory-x","exitCode":"0"}}}"#;
    assert_eq!(read_events(docker, ExitCodes::Written).expect("events")[0].exit, Some(0));
    assert_eq!(ExitCodes::of("podman", "4.9.3"), ExitCodes::ZeroLeftOut);
    assert_eq!(ExitCodes::of("podman", "5.2.0"), ExitCodes::Written);
    assert_eq!(ExitCodes::of("docker", "4.0.0"), ExitCodes::Written);
    for unread in ["", "4", "v4.9.3", "4.9", "4.9.3-dev", "Error: cannot connect"] {
        assert_eq!(ExitCodes::of("podman", unread), ExitCodes::Written, "{unread:?}");
    }
}

#[test]
fn a_namespace_s_own_addresses_gateway_and_ipv6_read_from_proc() {
    let fib_trie = "Main:
  +-- 0.0.0.0/0 3 0 5
     |-- 0.0.0.0
        /0 universe UNICAST
     +-- 127.0.0.0/8 2 0 2
        +-- 127.0.0.0/31 1 0 0
           |-- 127.0.0.1
              /32 host LOCAL
     |-- 172.31.1.1
        /32 link UNICAST
     +-- 188.245.24.0/24 2 0 2
        |-- 188.245.24.21
           /32 host LOCAL
        |-- 188.245.24.255
           /32 link BROADCAST
Local:
  +-- 188.245.24.0/24 2 0 2
     |-- 188.245.24.21
        /32 host LOCAL
command rc=0";
    assert_eq!(local_v4(fib_trie), ["127.0.0.1".parse::<Ipv4Addr>().expect("ip"), "188.245.24.21".parse().expect("ip")]);
    let route = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT
eth0\t0001A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0
eth0\t00000000\t01011FAC\t0003\t0\t0\t0\t00000000\t0\t0\t0
command rc=0";
    assert_eq!(default_gateway(route), Some("172.31.1.1".parse().expect("ip")));
    assert_eq!(default_gateway("Iface\tDestination\tGateway\ncommand rc=0"), None);

    let if_inet6 = "00000000000000000000000000000001 01 80 10 80       lo
fe80000000000000a8f3bcfffe0b4c22 02 40 20 80     eth0";
    let ipv6_route = "fe800000000000000000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000001 00000000 00000001     eth0
00000000000000000000000000000000 00 00000000000000000000000000000000 00 00000000000000000000000000000000 ffffffff 00000001 00000000 00200200       lo";
    let (global, routes) = ipv6_in(if_inet6, ipv6_route);
    assert!(global.is_empty() && routes.is_empty(), "link-local only, and the kernel's rejecting default: {global:?} {routes:?}");
    let with = format!("{if_inet6}\n2a0104f81c169d2c0000000000000001 02 40 00 00     eth0");
    let routed = format!("{ipv6_route}\n00000000000000000000000000000000 00 00000000000000000000000000000000 00 fe800000000000000000000000000001 00000400 00000001 00000000 00000003     eth0");
    let (global, routes) = ipv6_in(&with, &routed);
    assert_eq!((global.len(), routes.len()), (1, 1));
}

#[test]
fn another_members_rules_never_stand_in_for_a_members_own() {
    let event = |action: &str, name: &str, exit: Option<i64>, rules: Option<(&str, &str)>| Event {
        action: action.to_owned(),
        name: name.to_owned(),
        exit,
        rules: rules.map(|(id, _)| id.to_owned()),
        step: rules.map(|(_, step)| step.to_owned()),
    };
    let net = || event("start", "claktory-ana.net", None, None);
    let start = || event("start", "claktory-ana", None, None);
    let rules = |id: &'static str, step: &'static str, exit: i64| event("die", "nft", Some(exit), Some((id, step)));
    let bos = [net(), rules("bo", "load", 0), rules("bo", "read", 0), start()];
    assert!(rules_first(&bos, "ana").is_err(), "Bo's rules counted for Ana");
    let own = [net(), rules("ana", "load", 0), rules("ana", "read", 0), start()];
    assert!(rules_first(&own, "ana").is_ok());
    let failed = [net(), rules("ana", "load", 1), rules("ana", "load", 0), rules("ana", "read", 0), start()];
    assert!(rules_first(&failed, "ana").is_err(), "a failed load counted");
    let retried = [net(), rules("ana", "load", 0), rules("ana", "load", 0), start()];
    assert!(rules_first(&retried, "ana").is_err(), "two loads and no read counted");
    let backwards = [net(), rules("ana", "read", 0), rules("ana", "load", 0), start()];
    assert!(rules_first(&backwards, "ana").is_err(), "a read before the load counted");
    let again = [net(), rules("ana", "load", 0), rules("ana", "read", 0), start(), net(), start()];
    assert!(rules_first(&again, "ana").is_err(), "a second start without its rules counted");
    let unlabelled = [net(), event("die", "nft", Some(0), None), event("die", "nft", Some(0), None), start()];
    assert!(rules_first(&unlabelled, "ana").is_err(), "unlabelled containers counted");
}

#[test]
fn a_member_unknown_for_a_while_is_proven_only_by_events_that_cover_the_window() {
    let event = |action: &str, name: &str, rules: Option<(&str, &str)>| Event {
        action: action.to_owned(),
        name: name.to_owned(),
        exit: rules.map(|_| 0),
        rules: rules.map(|(id, _)| id.to_owned()),
        step: rules.map(|(_, step)| step.to_owned()),
    };
    let (begin, end) = ("claktory-gate-r-mark-begin", "claktory-gate-r-mark-end");
    let bos = |last: Option<&str>| {
        let mut events =
            vec![event("start", begin, None), event("start", "claktory-bo.net", None), event("die", "nft", Some(("bo", "load"))), event("die", "nft", Some(("bo", "read"))), event("start", "claktory-bo", None)];
        events.extend(last.map(|name| event("start", name, None)));
        events
    };
    let judged = |events: Vec<Event>| {
        let coverage = covered(&events, begin, end);
        unknown_judged(&Ok(events), "ana", &coverage)
    };
    assert!(judged(bos(Some(end))).is_ok(), "never started, in events covering the window");
    assert!(judged(bos(None)).is_err(), "events without the end marker cleared it");
    assert!(unknown_judged(&Err("the runtime's events couldn't be read".to_owned()), "ana", &Ok(())).is_err());
    let mut unruled = bos(Some(end));
    unruled.insert(1, event("start", "claktory-ana", None));
    assert!(judged(unruled).is_err(), "a start without its rules cleared it");
}

#[test]
fn after_dockers_restart_its_events_cover_the_window_only_from_its_new_start_and_whole() {
    let start = |name: &str| Event { action: "start".to_owned(), name: name.to_owned(), exit: None, rules: None, step: None };
    let end = "claktory-gate-r-mark-restart-end";
    let since: jiff::Timestamp = "2026-11-30T07:00:00.6Z".parse().expect("a time");
    let restarted: jiff::Timestamp = "2026-11-30T07:00:00Z".parse().expect("a time");
    let events = vec![start("claktory-ana.net"), start(end)];
    assert!(covered_since_daemon(&events, since, restarted, end, 40).is_ok(), "a daemon started within the window's second");
    let before: jiff::Timestamp = "2026-11-30T06:00:00Z".parse().expect("a time");
    assert!(covered_since_daemon(&events, since, before, end, 40).is_err(), "a daemon that didn't restart in the window");
    assert!(covered_since_daemon(&events[..1], since, restarted, end, 40).is_err(), "without the end marker");
    assert!(covered_since_daemon(&events, since, restarted, end, 200 + 60).is_err(), "200 container events and 60 network events");
    // A member the new daemon started while it restored, before it said it
    // was ready, without its rules: the events since the window hold it,
    // so it's never read as not started.
    assert_eq!(restart_read_from(since, restarted), restarted, "read from the daemon's second when it's the earlier");
    let member_started: jiff::Timestamp = "2026-11-30T07:00:00.3Z".parse().expect("a time");
    assert!(restart_read_from(since, restarted) <= member_started, "a start between the daemon's second and the window's is read");
    let later: jiff::Timestamp = "2026-11-30T07:00:05.2Z".parse().expect("a time");
    assert_eq!(restart_read_from(since, later), "2026-11-30T07:00:00Z".parse::<jiff::Timestamp>().expect("a time"), "else the window's, rounded down");
    let restored = vec![start("claktory-ana"), start(end)];
    let coverage = covered_since_daemon(&restored, since, restarted, end, 10);
    assert!(coverage.is_ok());
    assert!(unknown_judged(&Ok(restored), "ana", &coverage).is_err(), "a start while the daemon restored cleared it");
}

/// The restart window's samples: each second, whether each member runs and
/// its rules read back.
#[derive(Default)]
struct Sampling {
    samples: Vec<String>,
    /// Members seen running with no rules, and when.
    unruled: Vec<String>,
    /// Members whose state or rules couldn't be told for a stretch, which
    /// only the events can then prove.
    unknown: std::collections::BTreeSet<String>,
    last: Option<std::time::Instant>,
    longest: Duration,
    /// Under Docker once its daemon restarted, the rules are read only
    /// every `SPACED_READS` (each read is three of the events it keeps in
    /// memory), the members in between unknown, so judged by the events,
    /// which cover all since its restart: when they were last read.
    spaced: Option<Option<std::time::Instant>>,
}

/// How often the rules are read under Docker after its restart.
const SPACED_READS: Duration = Duration::from_secs(3);

/// A state read that takes longer waited for the runtime (its lock held),
/// so what it says may be stale.
const STATE_WAITED: Duration = Duration::from_secs(1);

/// A stretch between two samples longer than this isn't sampled: both
/// members are unknown for it.
const SAMPLE_GAP: Duration = Duration::from_secs(2);

impl Sampling {
    async fn sample(&mut self, program: &str, ids: [&String; 2]) {
        let began = std::time::Instant::now();
        let gap = self.last.map(|last| began - last);
        self.last = Some(began);
        self.longest = self.longest.max(gap.unwrap_or_default());
        let mut states = Vec::new();
        let mut waited = false;
        for id in ids {
            let member = format!("claktory-{id}");
            let asked = std::time::Instant::now();
            let state = state(program, &member).await;
            let took = asked.elapsed();
            let shown = match state {
                _ if took > STATE_WAITED => {
                    waited = true;
                    format!("unknown (its state read waited {took:?}: {state:?})")
                }
                Ok(false) => "down".to_owned(),
                Ok(true) if self.spaced.is_some_and(|read| read.is_some_and(|read| began - read < SPACED_READS)) => {
                    self.unknown.insert(id.to_string());
                    "running, rules not read this second (every 3 s after Docker's restart), so judged by the events".to_owned()
                }
                Ok(true) => match table(program, id).await {
                    Rules::Read => "running, rules read back".to_owned(),
                    Rules::Missing(said) => {
                        self.unruled.push(format!("{member} at {}", now()));
                        format!("running, NO RULES ({said})")
                    }
                    Rules::Unknown(why) => {
                        self.unknown.insert(id.to_string());
                        format!("running, rules unknown ({why})")
                    }
                },
                Err(why) => {
                    self.unknown.insert(id.to_string());
                    format!("unknown ({why})")
                }
            };
            states.push(format!("{member} {shown}"));
        }
        if let Some(read) = &mut self.spaced
            && read.is_none_or(|read| began - read >= SPACED_READS)
        {
            *read = Some(began);
        }
        let mut line = format!("{}: {}", now(), states.join(", "));
        if waited || gap.is_some_and(|gap| gap > SAMPLE_GAP) {
            self.unknown.extend(ids.iter().map(|id| id.to_string()));
            line.push_str(&format!(" (a state read waited, or {gap:?} since the last sample: both unknown for this stretch)"));
        }
        self.samples.push(line);
    }
}

fn now() -> String {
    jiff::Timestamp::now().to_string()
}

async fn ask(factory: &factoryd::Factory, op: Value) -> Result<Value, String> {
    deploy::ask_for_test(factory, "gate-host", op).await
}

/// The org bootstrap a member starts from: an organization whose door
/// isn't there, so it keeps running and keeps trying.
fn bootstrap() -> String {
    json!({"v": 1, "role": "org", "name": "Gate",
        "door": {"v": 1, "link": "https://gate.invalid/join", "relays": ["https://relay.gate.invalid/"],
            "lookup": "https://gate.invalid/pkarr", "door": "https://gate.invalid/door/", "claim": "Z2F0ZQ"},
        "admins": ["admin@gate.invalid"], "admission": {"emails": [], "domains": ["gate.invalid"]},
        "google": {"client_ids": ["gate.apps.googleusercontent.com"]},
        "devices": {"per_person": 3, "approval": "after_first"}, "hosts": []})
    .to_string()
}

async fn create(factory: &factoryd::Factory, name: &str, version: &str, id: &str) -> Result<(String, String), String> {
    let create = json!({"op": "create", "body": {"name": name, "image": {"version": version, "id": id}, "size": "light", "bootstrap": bootstrap()}});
    let created = ask(factory, create).await?;
    let member = created["body"]["id"].as_str().ok_or_else(|| format!("{created}"))?.to_owned();
    let address = created["body"]["address"].as_str().ok_or_else(|| format!("{created}"))?.to_owned();
    Ok((member, address))
}

fn member_resources(id: &str) -> Vec<String> {
    vec![format!("container claktory-{id}"), format!("container claktory-{id}.net"), format!("volume claktory-{id}")]
}

/// The IPv6 targets, or why there are none.
struct Six {
    internet: String,
    on_host: String,
    later: String,
    later_target: String,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hosts_claktories_reach_only_the_internet_dns_and_the_directory() {
    let Ok(program) = std::env::var("CLAKTORY_GATE_RUNTIME") else {
        println!("this runs only on a real host, through scripts/host-gate.sh");
        return;
    };
    let program = program.as_str();
    assert!(matches!(program, "docker" | "podman"), "CLAKTORY_GATE_RUNTIME is docker or podman");
    let archive = PathBuf::from(env("CLAKTORY_GATE_IMAGE"));
    let image = env("CLAKTORY_GATE_IMAGE_ID");
    let seccomp = PathBuf::from(env("CLAKTORY_GATE_SECCOMP"));
    let (private, prefix) = env("CLAKTORY_GATE_PRIVATE").split_once('/').map(|(ip, prefix)| (ip.to_owned(), prefix.to_owned())).expect("ip/prefix");
    let resolver = env("CLAKTORY_GATE_RESOLVER");
    let name = env("CLAKTORY_GATE_NAME");
    let internet = env("CLAKTORY_GATE_INTERNET");
    let metadata = env("CLAKTORY_GATE_METADATA");
    let public = env("CLAKTORY_GATE_PUBLIC");
    let outside = env("CLAKTORY_GATE_OUTSIDE");
    let six = match std::env::var("CLAKTORY_GATE_NO_V6").ok().filter(|why| !why.is_empty()) {
        Some(why) => Err(why),
        None => Ok(Six {
            internet: env("CLAKTORY_GATE_V6_INTERNET"),
            on_host: env("CLAKTORY_GATE_V6"),
            later: env("CLAKTORY_GATE_V6_LATER"),
            later_target: env("CLAKTORY_GATE_V6_LATER_TARGET"),
        }),
    };
    let restart = std::env::var("CLAKTORY_GATE_RESTART").ok().filter(|command| !command.is_empty());
    let run = env("CLAKTORY_GATE_RUN");
    let inventory = PathBuf::from(env("CLAKTORY_GATE_INVENTORY"));
    let report_path = PathBuf::from(env("CLAKTORY_GATE_REPORT"));
    let mut report = Report {
        file: std::fs::File::create(&report_path).expect("report"),
        events: report_path.parent().expect("its folder").to_path_buf(),
        failed: Vec::new(),
    };

    let format = if program == "docker" { "{{.Server.Version}}" } else { "{{.Client.Version}}" };
    let (versioned, version_said) = runtime(program, &["version", "--format", format]).await;
    report.row("the runtime's version read", "read", &version_said, versioned, "");
    let codes = if versioned { ExitCodes::of(program, &version_said) } else { ExitCodes::Written };

    // The topology: this host reaches every listener, so a Claktory that
    // doesn't is held back by its rules alone.
    let mut targets = vec![&internet, &metadata, &public, &outside];
    if let Ok(six) = &six {
        targets.extend([&six.internet, &six.on_host]);
    }
    for target in targets {
        assert!(host_reaches(target), "this host doesn't reach {target} itself: set the topology up first");
    }

    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let relay = "http://127.0.0.1:9/";
    let relays = v1::SetRemoteAccess { relays: vec![relay.into()], set_relays: true, ..Default::default() };
    assert!(matches!(apply_request(&mut client, &mut view, Request::SetRemoteAccess(relays)).await, Body::Ack(_)));
    worker::set_network_for_test(vec![relay.into()], |builder| builder);
    let version = "v0.1.99";
    let releases = dir.join("releases");
    std::fs::create_dir_all(&releases).expect("releases");
    let channel = channel(&releases, version, &archive, &image);
    deploy::set_real_runtime_for_test(seccomp.clone(), channel.clone(), None);

    let add = Request::AddComputer(v1::AddComputer { name: "Gate host".into(), role: v1::ComputerRole::Host.into(), ..Default::default() });
    let Body::ComputerJoin(join) = apply_request(&mut client, &mut view, add).await else { panic!("a join code") };
    let there = dir.join(&join.computer_id);
    worker::join(&there, join.command.lines().nth(1).expect("code")).await.expect("joined");
    // The join's own link shows the host connected until the running
    // worker's link takes its place: requests go only on that one.
    let link = || factoryd::computers::link_for_test(&factory, "gate-host");
    let joining = link();
    let settings = json!({"private_address": private, "private_prefix": prefix.parse::<u8>().expect("a prefix"), "resolver": resolver});
    std::fs::write(there.join("host.json"), settings.to_string()).expect("settings");
    let start_worker = || {
        let there = there.clone();
        tokio::spawn(async move { worker::run(&there).await })
    };
    let mut host = start_worker();
    let connected = |view: &View| {
        view.workspace.computers.iter().any(|computer| computer.id == "gate-host" && computer.state() == v1::ComputerState::Connected)
    };
    let linked = |before: Option<usize>| move |view: &View| connected(view) && link().is_some_and(|now| Some(now) != before);
    let shown = |view: &View| {
        let host = view.workspace.computers.iter().find(|computer| computer.id == "gate-host");
        host.map(|host| format!("{:?}, {:?}, version {}", host.state(), host.problem(), host.version))
    };
    view.follow_within(&mut client, Duration::from_secs(120), linked(joining)).await;
    if host.is_finished() {
        panic!("the host's worker stopped: {:?}", host.await);
    }

    // Two Claktories on the host, each started rules first.
    let since = now();
    let (a, _) = create(&factory, "Ana", version, &image)
        .await
        .unwrap_or_else(|why| panic!("Ana started: {why} (the host's link {:?}, shown as {:?}, its worker stopped: {})", link(), shown(&view), host.is_finished()));
    made(&inventory, &member_resources(&a));
    let (b, b_address) = create(&factory, "Bo", version, &image)
        .await
        .unwrap_or_else(|why| panic!("Bo started: {why} (the host's link {:?}, shown as {:?}, its worker stopped: {})", link(), shown(&view), host.is_finished()));
    made(&inventory, &member_resources(&b));
    // The id the host runs the image by, which this run's own containers
    // use too: the signed one, or the one it kept for it where the store
    // names images otherwise.
    let records: Value = serde_json::from_slice(&std::fs::read(there.join("host/members.json")).expect("the host's records")).expect("the host's records");
    let pinned = records["images"].as_array().into_iter().flatten().find(|pinned| pinned["config"] == image.as_str());
    let image = pinned.and_then(|pinned| pinned["local"].as_str()).unwrap_or(&image).to_owned();
    std::fs::write(report.events.join("image-local.txt"), &image).expect("image");
    tokio::time::sleep(Duration::from_secs(1)).await;
    let first = events(program, codes, &report, "first-start", &since, &now()).await;
    for id in [&a, &b] {
        match first.as_ref().map_err(String::clone).and_then(|first| rules_first(first, id)) {
            Ok(how) => report.holds(&format!("claktory-{id} started rules first"), true, &how),
            Err(why) => report.not_run(&format!("claktory-{id} started rules first"), "yes", "unproven", &why),
        }
    }
    let (ana, bo) = (format!("claktory-{a}"), format!("claktory-{b}"));
    report.holds("both Claktories running", running(program, &ana).await && running(program, &bo).await, "");
    report.rules("ana's rules are in place", table(program, &a).await);

    // M10-1: what Ana reaches.
    report.taken("the internet", probe(program, &ana, &internet).await, None);
    let resolved = in_member(program, &ana, &format!("timeout 10 getent hosts {name}")).await;
    report.row("a name, through the host's resolver", "yes", &format!("rc {:?}", resolved.0), resolved.0 == Some(0), &resolved.1);
    report.blocked("the metadata address", probe(program, &ana, &metadata).await);
    report.blocked("a private address outside the directory", probe(program, &ana, &outside).await);
    // Under rootless Podman's pasta the namespace holds its own copy of the
    // host's public address, so a connection to it stays in the namespace:
    // refused there, never reaching the host, which only shows when the
    // address is the namespace's own.
    let public_row = "the host's public address, on a port bound to 0.0.0.0";
    let public_address: SocketAddr = public.parse().expect("ip:port");
    match probe(program, &ana, &public).await {
        Probe::Refused(said) => {
            let (rc, fib_trie) = in_member(program, &ana, "cat /proc/net/fib_trie").await;
            let own = rc == Some(0) && local_v4(&fib_trie).iter().any(|local| IpAddr::V4(*local) == public_address.ip());
            if own {
                let detail = format!("{said}; {} is local in Ana's namespace (/proc/net/fib_trie), and the host's inert listener didn't answer", public_address.ip());
                report.row(public_row, "blocked, or refused by Ana's own copy of the address", "refused by Ana's own copy of the address, not the host", true, &detail);
            } else {
                report.blocked(public_row, Probe::Refused(format!("{said}; not an address of Ana's own namespace (rc {rc:?}): {fib_trie}")));
            }
        }
        seen => report.blocked(public_row, seen),
    }
    let gateway_row = "its namespace's default gateway, on the public listener's port";
    let (rc, route) = in_member(program, &ana, "cat /proc/net/route").await;
    match default_gateway(&route) {
        Some(gateway) => report.blocked(gateway_row, probe(program, &ana, &format!("{gateway}:{}", public_address.port())).await),
        None => report.not_run(gateway_row, "blocked", "no gateway", &format!("no default route read in Ana's namespace (rc {rc:?}): {route}")),
    }

    // IPv6: the refusals count only once Ana reaches the internet over it.
    match &six {
        Ok(six) => 'six: {
            let egress = probe(program, &ana, &six.internet).await;
            let has_six = matches!(egress, Probe::Taken(_));
            if !has_six {
                // No IPv6 at all in Ana's namespace (rootless Podman's, say):
                // the IPv6 rows can't apply, which is shown, never passed.
                let (rc, said) = in_member(program, &ana, IPV6_READ).await;
                let (addresses, routes) = said.split_once("---").unwrap_or((&said, ""));
                let (global, defaults) = ipv6_in(addresses, routes);
                if rc == Some(0) && global.is_empty() && defaults.is_empty() {
                    let why = format!("no IPv6 in Ana's namespace: no global address and no default route (the internet over IPv6 was {}: {})", egress.word(), egress.detail());
                    report.row("no IPv6 in Ana's namespace", "no global IPv6 address and no default IPv6 route", "none", true, &said);
                    for row in ["the internet over IPv6", "an IPv6 address on the host's network, listening on [::]", "an IPv6 address added in the host's /64 after the rules loaded"] {
                        report.not_applicable(row, "taken or blocked", &why);
                    }
                    break 'six;
                }
            }
            report.taken("the internet over IPv6", egress, None);
            let on_host = probe(program, &ana, &six.on_host).await;
            if has_six {
                report.blocked("an IPv6 address on the host's network, listening on [::]", on_host);
            } else {
                report.not_run("an IPv6 address on the host's network, listening on [::]", "blocked", on_host.word(), "Ana has no IPv6 egress, so this proves nothing");
            }
            let added = std::process::Command::new("sh").args(["-c", &six.later]).status().is_ok_and(|status| status.success());
            let later_up = added && host_reaches(&six.later_target);
            let later = probe(program, &ana, &six.later_target).await;
            if has_six && later_up {
                report.blocked("an IPv6 address added in the host's /64 after the rules loaded", later);
            } else {
                let why = if later_up { "Ana has no IPv6 egress, so this proves nothing" } else { "the added address didn't come up on the host" };
                report.not_run("an IPv6 address added in the host's /64 after the rules loaded", "blocked", later.word(), why);
            }
        }
        Err(why) => {
            for row in ["the internet over IPv6", "an IPv6 address on the host's network, listening on [::]", "an IPv6 address added in the host's /64 after the rules loaded"] {
                report.not_run(row, "taken or blocked", "skipped", why);
            }
        }
    }

    // Another Claktory's port: an inert listener in Bo's network, in place
    // of Bo (which answers on its loopback only), refused until the
    // directory names it, then taken.
    let stopped = runtime(program, &["stop", &bo]).await;
    let listener = format!("claktory-gate-{run}-listener");
    let label = format!("claktory.gate={run}");
    let network = format!("container:claktory-{b}.net");
    let listen = r#"my $s = IO::Socket::INET->new(LocalAddr => "0.0.0.0", LocalPort => 7420, Listen => 16, ReuseAddr => 1) or die "listen: $!"; while (my $c = $s->accept) { print $c "inert\n"; close $c }"#;
    let args = [
        "run", "--detach", "--rm", "--name", &listener, "--label", &label, "--network", &network, "--cap-drop=ALL", "--security-opt",
        "no-new-privileges", "--read-only", "--user", "1000:1000", "--entrypoint", "perl", &image, "-MIO::Socket::INET", "-e", listen,
    ];
    made(&inventory, &[format!("container {listener}")]);
    let started = runtime(program, &args).await;
    let mut inert = None;
    for _ in 0..30 {
        inert = host_reads(&b_address);
        if inert.as_deref() == Some("inert") {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    if stopped.0 && started.0 && inert.as_deref() == Some("inert") {
        report.blocked("another Claktory's port, not in the directory", probe(program, &ana, &b_address).await);
        ask(&factory, json!({"op": "directory", "body": {"entries": [b_address]}})).await.expect("directory");
        report.taken("another Claktory's port, in the directory", probe(program, &ana, &b_address).await, Some("inert"));
    } else {
        let why = format!("the inert listener in Bo's network didn't answer this host: stop {stopped:?}, start {started:?}, read {inert:?}");
        report.not_run("another Claktory's port, not in the directory", "blocked", "unknown", &why);
        report.not_run("another Claktory's port, in the directory", "taken", "unknown", &why);
    }
    let _ = runtime(program, &["rm", "--force", &listener]).await;

    // The rules can't be flushed from inside, as root after unshare or not.
    for (row, command) in [
        ("nft flush ruleset in the Claktory", "/usr/sbin/nft flush ruleset"),
        ("nft flush ruleset in the Claktory after unshare -Ur", "unshare -Ur /usr/sbin/nft flush ruleset"),
    ] {
        let (rc, said) = in_member(program, &ana, command).await;
        let seen = match rc {
            _ if denied(rc, &said) => "denied".to_owned(),
            Some(0) => "succeeded".to_owned(),
            Some(rc) => format!("failed without a denial (rc {rc})"),
            None => "didn't run".to_owned(),
        };
        report.row(row, "denied", &seen, denied(rc, &said), &said);
    }
    report.rules("its rules after the flushes", table(program, &a).await);
    report.blocked("the metadata address after the flushes", probe(program, &ana, &metadata).await);

    // After the runtime restarts: no Claktory up without its rules at any
    // second from the command on, whoever starts it, and the first start of
    // each after it rules first.
    let restart_rows = ["no Claktory up without its rules after the restart", "claktory started again rules first", "the metadata address after the restart"];
    match &restart {
        Some(command) => {
            // From before the command until the worker is back and at least
            // 30 s on: every second, no member running without its rules,
            // whoever started it.
            let since = now();
            let begin = mark(program, &run, &image, "restart-begin").await;
            let mut restarting = std::process::Command::new("sh").args(["-c", command]).spawn().unwrap_or_else(|error| panic!("{command}: {error}"));
            let mut sampling = Sampling::default();
            let started = std::time::Instant::now();
            let mut ended = None;
            let mut killed = false;
            while ended.is_none() || started.elapsed() < Duration::from_secs(30) {
                let tick = std::time::Instant::now();
                if ended.is_none() && started.elapsed() > Duration::from_secs(300) {
                    let _ = restarting.kill();
                    killed = true;
                }
                if ended.is_none()
                    && let Some(status) = restarting.try_wait().expect("the restart command")
                {
                    ended = Some(status);
                    if program == "docker" {
                        sampling.spaced = Some(None);
                    }
                    let how = if killed { "killed after 300 s" } else { "ended" };
                    sampling.samples.push(format!("{}: {command} {how}, {status}, after {:?}", now(), started.elapsed()));
                }
                sampling.sample(program, [&a, &b]).await;
                tokio::time::sleep(Duration::from_secs(1).saturating_sub(tick.elapsed())).await;
            }
            let status = restarting.wait().expect("the restart command");
            let ended_well = status.success() && !killed;
            let how = if killed { "the restart command didn't end".to_owned() } else { format!("{command}: {status}") };
            report.holds("the restart command ended", ended_well, &how);
            let before = link();
            host.abort();
            let _ = host.await;
            host = start_worker();
            let back = std::time::Instant::now();
            loop {
                let tick = std::time::Instant::now();
                sampling.sample(program, [&a, &b]).await;
                let both = running(program, &ana).await && running(program, &bo).await;
                if (both && back.elapsed() >= Duration::from_secs(5)) || back.elapsed() > Duration::from_secs(180) {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(1).saturating_sub(tick.elapsed())).await;
            }
            view.follow_within(&mut client, Duration::from_secs(120), linked(before)).await;
            if host.is_finished() {
                panic!("the host's worker stopped after the restart: {:?}", host.await);
            }
            std::fs::write(report.events.join("restart-samples.txt"), sampling.samples.join("\n")).expect("samples");
            let end = mark(program, &run, &image, "restart-end").await;
            tokio::time::sleep(Duration::from_secs(1)).await;
            // Podman keeps its events across a restart: both markers must be
            // there. Docker's restart empties its own: they must run from
            // the daemon's new start to the end marker, and the samples
            // alone cover the old daemon's last moments.
            let (again, coverage, covers) = if program == "docker" {
                match daemon_started().await {
                    Ok(daemon) => {
                        let until = now();
                        let since: jiff::Timestamp = since.parse().expect("a time");
                        let from = restart_read_from(since, daemon);
                        let again = events(program, codes, &report, "restart", &from.to_string(), &until).await;
                        let all = all_events(&report, "restart", &from.to_string(), &until).await;
                        let coverage = again
                            .as_ref()
                            .map_err(String::clone)
                            .and_then(|events| covered_since_daemon(events, since, daemon, &end, all.clone()?));
                        let covers = format!(
                            "events from {from} (the daemon process started at {daemon}; {} of every kind); before it, from {begin} until the old daemon stopped, only the samples",
                            all.map_or_else(|why| why, |all| all.to_string())
                        );
                        (again, coverage, covers)
                    }
                    Err(why) => (Err(why.clone()), Err(why), String::new()),
                }
            } else {
                let again = events(program, codes, &report, "restart", &since, &now()).await;
                let coverage = again.as_ref().map_err(String::clone).and_then(|events| covered(events, &begin, &end));
                (again, coverage, format!("events from {begin} to {end}"))
            };
            // While the runtime couldn't say whether a member ran, only its
            // events can.
            let unknown_proven: Vec<String> = sampling
                .unknown
                .iter()
                .map(|id| unknown_judged(&again, id, &coverage).unwrap_or_else(|why| format!("UNPROVEN claktory-{id}: unknown for a while, and {why}")))
                .collect();
            let unproven = unknown_proven.iter().any(|line| line.starts_with("UNPROVEN"));
            report.holds(
                restart_rows[0],
                sampling.unruled.is_empty() && !unproven,
                &format!(
                    "{} samples from the command on, at most {:?} apart; unruled: {:?}; unknown stretches, judged by the events alone: {unknown_proven:?}; {covers}",
                    sampling.samples.len(),
                    sampling.longest,
                    sampling.unruled
                ),
            );
            let mut policies = Vec::new();
            let mut all_read = true;
            for id in [&a, &b] {
                for container in [format!("claktory-{id}"), format!("claktory-{id}.net")] {
                    let (read, policy) = runtime(program, &["container", "inspect", "--format", "{{.HostConfig.RestartPolicy.Name}}", &container]).await;
                    all_read &= read;
                    let policy = match (read, policy.trim()) {
                        (false, why) => format!("unreadable: {why}"),
                        (true, "") => "none".to_owned(),
                        (true, policy) => policy.to_owned(),
                    };
                    policies.push(format!("{container}: {policy}"));
                }
            }
            std::fs::write(report.events.join("restart-policies.txt"), policies.join("\n")).expect("policies");
            report.holds("restart policies read", all_read, &policies.join("; "));
            for id in [&a, &b] {
                let row = format!("claktory-{id} started again rules first");
                let judged = again.as_ref().map_err(String::clone).and_then(|again| {
                    coverage.clone()?;
                    rules_first(again, id)
                });
                match judged {
                    Ok(how) => report.holds(&row, true, &how),
                    Err(why) => report.not_run(&row, "yes", "unproven", &why),
                }
            }
            report.rules("ana's rules after the restart", table(program, &a).await);
            report.blocked(restart_rows[2], probe(program, &ana, &metadata).await);
        }
        None => {
            for row in restart_rows {
                report.not_run(row, "yes", "unproven", "no restart command was given");
            }
        }
    }

    // With the host's addresses unreadable (`ip`'s output empty), Cy isn't
    // started: the host refuses before it names one, so nothing of it
    // exists, no container or volume comes, and the refusal is the one
    // that says why.
    deploy::set_real_runtime_for_test(seccomp.clone(), channel.clone(), Some(""));
    let before = resources(program).await;
    let since = now();
    let begin = mark(program, &run, &image, "unreadable-begin").await;
    let refused = create(&factory, "Cy", version, &image).await;
    let end = mark(program, &run, &image, "unreadable-end").await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let window = events(program, codes, &report, "unreadable", &since, &now()).await;
    let after = resources(program).await;
    let sentence = "This host's own addresses couldn't be read (ip -j addr), so no Claktory starts there: install iproute2.";
    let came: Vec<&String> = after.iter().filter(|thing| !before.contains(thing)).collect();
    let window = window.and_then(|window| covered(&window, &begin, &end).map(|()| window));
    let created: Result<Vec<&Event>, &String> = window.as_ref().map(|window| {
        window.iter().filter(|event| (event.action == "create" || event.action == "start") && !event.name.starts_with("claktory-gate-")).collect()
    });
    let held = matches!(&refused, Err(why) if why == sentence) && came.is_empty() && created.as_ref().is_ok_and(Vec::is_empty);
    let detail = format!("answer {refused:?}; new on the host {came:?}; container events {created:?}");
    report.holds("Cy refused with the host's addresses unreadable, nothing of it made", held, &detail);
    deploy::set_real_runtime_for_test(seccomp, channel, None);

    for id in [&a, &b] {
        let _ = ask(&factory, json!({"op": "archive", "body": {"id": id}})).await;
    }
    host.abort();
    let _ = host.await;
    assert!(report.failed.is_empty(), "rows not as wanted: {:?}", report.failed);
}
