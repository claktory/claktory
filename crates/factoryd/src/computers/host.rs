//! A computer joined as a host: it runs whole Claktories as containers for
//! the Claktory it joined, and never an agent's tools. What it runs them
//! with is found when it starts (`detect`): Podman first, which runs
//! without root, then Docker, through the commands both share. Each
//! Claktory's run is built here from a size the host's own table names
//! (`run`), never from what a request says: its limits, a read-only root
//! with a bounded `/tmp`, no capabilities, nothing of the host mounted, and
//! its port published on a private address only.

use std::net::{IpAddr, SocketAddr};

/// The container runtime a host uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runtime {
    Podman,
    Docker,
}

impl Runtime {
    pub fn program(self) -> &'static str {
        match self {
            Runtime::Podman => "podman",
            Runtime::Docker => "docker",
        }
    }
}

/// How a host holds each Claktory to its disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disk {
    /// The runtime sizes each one's volume: a full disk is a write error
    /// inside it.
    Quota,
    /// The volume can't be sized there (ext4, most laptops and many VMs):
    /// the host measures each one's use and reports it.
    Measured,
}

/// What a host found it can run Claktories with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub runtime: Runtime,
    pub disk: Disk,
}

impl Found {
    /// As its hello says it, and the Computers settings show it.
    pub fn said(self) -> String {
        let disk = match self.disk {
            Disk::Quota => "quota",
            Disk::Measured => "measured",
        };
        format!("{}, {disk}", self.runtime.program())
    }
}

/// The runtime this computer can run containers with, and its disk mode,
/// as its hello says it ("podman, quota"); empty when it has none.
pub(crate) async fn detect() -> String {
    match found().await {
        Some(found) => {
            tracing::info!(runtime = %found.said(), "this host runs Claktories with this");
            found.said()
        }
        None => {
            tracing::warn!("this host has no container runtime it can use: install Podman or Docker");
            String::new()
        }
    }
}

/// What `detect` found when the host's worker started, found again only
/// if it found nothing then.
static FOUND: std::sync::Mutex<Option<Found>> = std::sync::Mutex::new(None);

/// The runtime this host runs Claktories with, and its disk mode.
pub(crate) async fn found() -> Option<Found> {
    if let Some(found) = *crate::locking::lock(&FOUND) {
        return Some(found);
    }
    let found = tokio::task::spawn_blocking(find).await.ok().flatten();
    if let Some(found) = found {
        *crate::locking::lock(&FOUND) = Some(found);
    }
    found
}

fn find() -> Option<Found> {
    let answers = |program: &str, args: &[&str]| {
        std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };
    if answers("podman", &["info", "--format", "{{.Host.Arch}}"]) {
        // A volume with a size made and removed at once: only overlay on
        // XFS with project quotas takes one.
        let probe = format!("claktory-probe-{}", std::process::id());
        let sized = answers("podman", &["volume", "create", "--opt", "o=size=1m", &probe]);
        if sized {
            answers("podman", &["volume", "rm", "--force", &probe]);
        }
        return Some(Found { runtime: Runtime::Podman, disk: if sized { Disk::Quota } else { Disk::Measured } });
    }
    // Docker's local volumes take no size outside tmpfs: measured.
    answers("docker", &["version", "--format", "{{.Server.Version}}"]).then_some(Found { runtime: Runtime::Docker, disk: Disk::Measured })
}

/// The sizes a Claktory runs at, named so nobody types numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Light,
    Standard,
    Large,
}

/// What a size allows one Claktory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Processors, as the runtime's `--cpus` takes them.
    pub cpus: &'static str,
    /// Memory, in MB; swap is the same, so none.
    pub memory_mb: u64,
    /// Its volume, in GB.
    pub disk_gb: u64,
    /// Processes and threads at once.
    pub pids: u32,
    /// Open files per process.
    pub files: u32,
    /// Its `/tmp`, in MB, counted in its memory.
    pub tmp_mb: u64,
}

impl Size {
    /// From its name in a request; None for one the table doesn't have.
    pub fn named(name: &str) -> Option<Size> {
        match name {
            "light" => Some(Size::Light),
            "standard" => Some(Size::Standard),
            "large" => Some(Size::Large),
            _ => None,
        }
    }

    /// 2 GB of memory per processor; large stops at 64 GB.
    pub fn limits(self) -> Limits {
        match self {
            Size::Light => Limits { cpus: "0.5", memory_mb: 1024, disk_gb: 5, pids: 512, files: 4096, tmp_mb: 256 },
            Size::Standard => Limits { cpus: "2", memory_mb: 4096, disk_gb: 5, pids: 2048, files: 16384, tmp_mb: 1024 },
            Size::Large => Limits { cpus: "50", memory_mb: 65536, disk_gb: 50, pids: 16384, files: 65536, tmp_mb: 8192 },
        }
    }
}

/// The port Claktory listens on inside its container.
pub const INSIDE_PORT: u16 = 7420;

/// Where a Claktory's volume is mounted inside its container: its home,
/// as Claktory's image makes it.
pub const HOME_INSIDE: &str = "/home/claktory";

/// The user Claktory runs as in its image, never root.
const USER_INSIDE: &str = "1000:1000";

/// One Claktory a host runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member<'a> {
    /// Its id on the host, which names its containers and volume.
    pub id: &'a str,
    /// Claktory's image, by its id as loaded on the host (`sha256:<hex>`),
    /// which the release's signed manifest names: never a tag or a name.
    pub image: &'a str,
    pub size: Size,
    /// Where it's reached: the host's private address and a port.
    pub address: SocketAddr,
}

/// The commands that start a Claktory, the runtime's arguments each: its
/// volume, then the small container that holds its network (where its
/// rules go before it starts), then the Claktory itself in that network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub volume: Vec<String>,
    pub pause: Vec<String>,
    pub member: Vec<String>,
}

/// The longest id a member may have.
const ID_MOST: usize = 40;

/// How `member` runs with `found`, or why it can't.
pub fn run(found: Found, member: &Member<'_>) -> Result<Run, String> {
    let id = member.id;
    let plain = !id.is_empty()
        && id.len() <= ID_MOST
        && id.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !id.starts_with('-');
    if !plain {
        return Err(format!("\"{id}\" isn't a Claktory's id a host takes: lowercase letters, digits and -, at most {ID_MOST}."));
    }
    if !image_id(member.image) {
        return Err("A Claktory's image is named by its id (sha256:…), never by a tag or a name.".to_owned());
    }
    if !private(member.address.ip()) || member.address.port() == 0 {
        return Err(format!("{} isn't a private address: a Claktory is reached only on the host's private network.", member.address));
    }
    let limits = member.size.limits();
    let Names { volume, pause, member: name } = names(id);
    let mut volume_args = vec!["volume".to_owned(), "create".to_owned()];
    if found.disk == Disk::Quota {
        volume_args.extend(["--opt".to_owned(), format!("o=size={}g", limits.disk_gb)]);
    }
    volume_args.extend(["--label".to_owned(), format!("claktory.member={id}"), volume.clone()]);
    let unprivileged = ["--restart=no", "--cap-drop=ALL", "--security-opt", "no-new-privileges", "--read-only", "--user", USER_INSIDE];
    let mut pause_args: Vec<String> = ["run", "--detach", "--name", &pause].into_iter().map(str::to_owned).collect();
    pause_args.extend(unprivileged.map(str::to_owned));
    let light = Size::Light.limits();
    let pause_memory = format!("{}m", light.memory_mb);
    pause_args.extend([
        "--label".to_owned(),
        format!("claktory.member={id}"),
        "--publish".to_owned(),
        format!("{}:{INSIDE_PORT}", published(member.address)),
        "--cpus".to_owned(),
        light.cpus.to_owned(),
        "--memory".to_owned(),
        pause_memory.clone(),
        "--memory-swap".to_owned(),
        pause_memory,
        "--pids-limit".to_owned(),
        "16".to_owned(),
        "--entrypoint".to_owned(),
        "/bin/sleep".to_owned(),
        member.image.to_owned(),
        "infinity".to_owned(),
    ]);
    let memory = format!("{}m", limits.memory_mb);
    let mut member_args: Vec<String> = ["run", "--detach", "--name", &name].into_iter().map(str::to_owned).collect();
    member_args.extend(unprivileged.map(str::to_owned));
    member_args.extend([
        "--network".to_owned(),
        format!("container:{pause}"),
        "--tmpfs".to_owned(),
        format!("/tmp:rw,nosuid,nodev,size={}m", limits.tmp_mb),
        "--cpus".to_owned(),
        limits.cpus.to_owned(),
        "--memory".to_owned(),
        memory.clone(),
        "--memory-swap".to_owned(),
        memory,
        "--pids-limit".to_owned(),
        limits.pids.to_string(),
        "--ulimit".to_owned(),
        format!("nofile={0}:{0}", limits.files),
        "--mount".to_owned(),
        format!("type=volume,source={volume},target={HOME_INSIDE}"),
        "--label".to_owned(),
        format!("claktory.member={id}"),
        member.image.to_owned(),
    ]);
    Ok(Run { volume: volume_args, pause: pause_args, member: member_args })
}

/// What a member's volume and containers are called on the host. Its
/// network's container ends in `.net`, which no id has, so no member's
/// names are another's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Names {
    pub volume: String,
    pub pause: String,
    pub member: String,
}

pub fn names(id: &str) -> Names {
    Names { volume: format!("claktory-{id}"), pause: format!("claktory-{id}.net"), member: format!("claktory-{id}") }
}

/// An image's id as a runtime names a loaded image: `sha256:` and 64
/// lowercase hex digits, so nothing in it reads as a flag or a name.
pub fn image_id(image: &str) -> bool {
    image.strip_prefix("sha256:").is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
}

/// An address only the organization's own network reaches: RFC 1918 and
/// shared address space for IPv4, unique local for IPv6.
fn private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            v4.is_private() || (a == 100 && (64..128).contains(&b))
        }
        IpAddr::V6(v6) => (v6.segments()[0] & 0xfe00) == 0xfc00,
    }
}

/// `address` as `--publish` takes its host side: an IPv6 one in brackets.
fn published(address: SocketAddr) -> String {
    match address.ip() {
        IpAddr::V4(v4) => format!("{v4}:{}", address.port()),
        IpAddr::V6(v6) => format!("[{v6}]:{}", address.port()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn member(size: Size) -> Member<'static> {
        Member { id: "ana", image: IMAGE, size, address: "10.0.0.5:7501".parse().expect("address") }
    }

    fn after<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
        args.windows(2).filter(|pair| pair[0] == flag).map(|pair| pair[1].as_str()).collect()
    }

    #[test]
    fn each_size_runs_with_its_own_limits_and_no_swap() {
        let found = Found { runtime: Runtime::Podman, disk: Disk::Measured };
        for (size, cpus, memory, pids, files, tmp) in [
            (Size::Light, "0.5", "1024m", "512", "nofile=4096:4096", "/tmp:rw,nosuid,nodev,size=256m"),
            (Size::Standard, "2", "4096m", "2048", "nofile=16384:16384", "/tmp:rw,nosuid,nodev,size=1024m"),
            (Size::Large, "50", "65536m", "16384", "nofile=65536:65536", "/tmp:rw,nosuid,nodev,size=8192m"),
        ] {
            let run = run(found, &member(size)).expect("a run");
            let args = &run.member;
            assert_eq!(after(args, "--cpus"), [cpus]);
            assert_eq!(after(args, "--memory"), [memory]);
            assert_eq!(after(args, "--memory-swap"), [memory], "swap is memory: none");
            assert_eq!(after(args, "--pids-limit"), [pids]);
            assert_eq!(after(args, "--ulimit"), [files]);
            assert_eq!(after(args, "--tmpfs"), [tmp]);
            assert_eq!(args.last().map(String::as_str), Some(IMAGE));
        }
    }

    #[test]
    fn a_claktory_runs_unprivileged_on_a_read_only_root_in_its_own_network_with_only_its_volume() {
        for runtime in [Runtime::Podman, Runtime::Docker] {
            let run = run(Found { runtime, disk: Disk::Measured }, &member(Size::Standard)).expect("a run");
            for args in [&run.pause, &run.member] {
                for flag in ["--restart=no", "--cap-drop=ALL", "--read-only"] {
                    assert!(args.iter().any(|arg| arg == flag), "{flag} in {args:?}");
                }
                assert_eq!(after(args, "--security-opt"), ["no-new-privileges"]);
                for never in ["--privileged", "--cap-add", "--volume", "-v", "--network=host", "--pid", "--ipc", "--userns", "--device"] {
                    assert!(!args.iter().any(|arg| arg == never || arg.starts_with(&format!("{never}="))), "{never} in {args:?}");
                }
                assert!(!args.iter().any(|arg| arg.contains("docker.sock") || arg.contains("bind")), "{args:?}");
            }
            assert_eq!(after(&run.member, "--network"), ["container:claktory-ana.net"]);
            assert_eq!(after(&run.member, "--mount"), ["type=volume,source=claktory-ana,target=/home/claktory"]);
            assert_eq!(after(&run.member, "--user"), ["1000:1000"]);
            assert_eq!(after(&run.pause, "--user"), ["1000:1000"]);
            assert_eq!(after(&run.pause, "--memory-swap"), ["1024m"], "the network's container is held to the light size");
            assert_eq!(after(&run.pause, "--pids-limit"), ["16"]);
            assert_eq!(after(&run.pause, "--name"), ["claktory-ana.net"]);
            assert!(after(&run.member, "--publish").is_empty(), "the network's container publishes");
            assert_eq!(after(&run.pause, "--publish"), ["10.0.0.5:7501:7420"]);
        }
    }

    #[test]
    fn no_members_names_are_anothers() {
        let mut all = Vec::new();
        for id in ["a", "a-net", "a-net-net", "net"] {
            let Names { volume, pause, member } = names(id);
            assert_eq!(volume, member, "a member's volume and container share its name");
            all.extend([pause, member]);
        }
        let distinct: std::collections::BTreeSet<&String> = all.iter().collect();
        assert_eq!(distinct.len(), all.len(), "{all:?}");
    }

    #[test]
    fn a_volume_gets_its_size_only_where_the_runtime_holds_a_quota() {
        let quota = run(Found { runtime: Runtime::Podman, disk: Disk::Quota }, &member(Size::Large)).expect("a run");
        assert_eq!(after(&quota.volume, "--opt"), ["o=size=50g"]);
        let measured = run(Found { runtime: Runtime::Podman, disk: Disk::Measured }, &member(Size::Large)).expect("a run");
        assert!(after(&measured.volume, "--opt").is_empty());
        assert_eq!(measured.volume.last().map(String::as_str), Some("claktory-ana"));
    }

    #[test]
    fn a_public_address_a_tag_or_an_odd_id_is_refused() {
        let found = Found { runtime: Runtime::Docker, disk: Disk::Measured };
        for address in ["0.0.0.0:7501", "203.0.113.7:7501", "127.0.0.1:7501", "[2001:db8::1]:7501", "10.0.0.5:0"] {
            let mut public = member(Size::Light);
            public.address = address.parse().expect("address");
            assert!(run(found, &public).is_err(), "{address}");
        }
        let mut v6 = member(Size::Light);
        v6.address = "[fd00::5]:7501".parse().expect("address");
        assert_eq!(after(&run(found, &v6).expect("a run").pause, "--publish"), ["[fd00::5]:7501:7420"]);
        let hex = "0123456789abcdef".repeat(4);
        for image in [
            "ghcr.io/claktory/claktory:latest".to_owned(),
            "sha256:abc".to_owned(),
            format!("ghcr.io/claktory/claktory@sha256:{hex}"),
            format!("--volume=/:/h@sha256:{hex}"),
            format!("-v/:/h@sha256:{hex}"),
            format!("sha256:{}", hex.to_uppercase()),
            format!("sha256:{hex} --privileged"),
        ] {
            let image = image.as_str();
            assert!(run(found, &Member { image, ..member(Size::Light) }).is_err(), "{image}");
        }
        for id in ["", "Ana", "ana;rm", "-ana", "ana/x", &"a".repeat(41)] {
            assert!(run(found, &Member { id, ..member(Size::Light) }).is_err(), "{id:?}");
        }
    }
}
