//! The runner on a Mac (#435 P6, SPLIT.md): macOS has no Landlock and no
//! Xvfb, so Claktory's browser runs in a small Linux VM through Apple's
//! `container` (Apple silicon, macOS 26 or later), from Claktory's browser
//! image: an asset of each release, checked against the digest this build
//! carries before each run (`image`). The image's entrypoint loads
//! the browser's firewall as root (hence CAP_NET_ADMIN, for that step
//! only), then becomes the browser's own user and runs the runner:
//! `factoryd browser-runner run` built for Linux from the same release, so
//! its wire is this factoryd's. C1 runs over the container's stdin and
//! stdout as over sudo's on Linux (`linux::pipes`); the kept profile lives
//! in a named volume of each Claktory home's own, one for each
//! agent's browser, deleted with its profile (`forget`). Each
//! agent's browser is a VM of its own, so several run at once.
//!
//! The VM ends with its runner (stdin closing ends the runner; SIGTERM to
//! `container run` stops the VM), and is killed once `container run` has
//! gone whatever ended it, since killing that client leaves its VM
//! running. A VM left over by a factoryd that didn't get to stop it
//! (killed, say) is stopped before the next starts: each carries this
//! Claktory's label.
//!
//! The dev Claktory alone can run the same image through podman instead
//! (`Engine::Podman`, FACTORY_BROWSER_PODMAN, `scripts/dev-browser-image.sh`),
//! for a dev Claktory started from an agent's shell, which can't reach
//! Apple's tool.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use factory_protocol::v1;
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::Io;
use crate::browser_runner::wire::Channel;
use crate::factory::Factory;

/// The oldest `container` its flags were tried with: --masked-path and
/// --read-only-path NONE are experimental there (Fugo 38436).
const CONTAINER_MIN: (u32, u32, u32) = (1, 7, 1);
/// Where `container` is installed: Homebrew's, or Apple's installer's.
const CONTAINER: [&str; 2] = ["/opt/homebrew/bin/container", "/usr/local/bin/container"];
/// The VM's memory: Chrome with a few tabs took ~900 MiB of the default
/// 1 GiB in the spike. `memory::PER_BROWSER` counts each VM as this much.
const MEMORY: &str = "2048M";
/// The VM's DNS server: `container`'s own forwarder doesn't resolve on a
/// Mac running Tailscale (spike); the firewall lets the browser reach only
/// this one on port 53.
const DNS: &str = "1.1.1.1";
/// The browser's folder in the VM: the volume's mount point (C4's HOME).
const MOUNT: &str = "/var/lib/claktory-browser";
/// The label each VM carries, its value the Claktory's kind.
const LABEL: &str = "claktory.browser";
/// Whether `home` is this user's own dev Claktory, which alone takes the
/// dev image's overrides (`super::dev_home`).
fn dev(home: &Path) -> bool {
    super::dev_home(home)
}

/// The VMs' name and their volume's, by Claktory home:
/// `claktory-browser-<home id>`, so no two Claktories under one user share
/// a profile or stop each other's VM; this user's own dev Claktory and
/// tests keep theirs. An agent's browser adds `-` and its key
/// (`super::agent_key`); the person's own (`agent` empty) is the home's.
fn name(home: &Path, agent: &str) -> String {
    let base = if TEST_IMAGE.get().is_some() {
        "claktory-browser-test".to_owned()
    } else if dev(home) {
        "claktory-browser-dev".to_owned()
    } else {
        format!("claktory-browser-{}", super::home_id(home))
    };
    if agent.is_empty() { base } else { format!("{base}-{}", super::agent_key(agent)) }
}

/// The image to run, by the reference it's loaded under (`image`), once
/// it's loaded as this build says it must be; a test's, loaded on this
/// Mac, by its name; podman's, by the id of the one it holds under the
/// name given. Runs the engine: never under the Factory's lock.
fn image(home: &Path, engine: &Engine) -> Result<String, String> {
    if let Some(image) = TEST_IMAGE.get() {
        return Ok(image.clone());
    }
    match engine {
        Engine::Container(container) => {
            let built = super::image::Built::this(dev(home))?;
            super::image::ensure(home, container, &built)?;
            Ok(built.reference)
        }
        Engine::Podman(podman) => podman_image_id(podman, &podman_image(home).unwrap_or_default()),
    }
}

/// What runs the browser's VMs.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Engine {
    /// Apple's container tool.
    Container(PathBuf),
    /// Podman, only for the dev Claktory, when FACTORY_BROWSER_PODMAN names
    /// an image podman holds: a dev Claktory started from an agent's shell
    /// runs inside the confine, which keeps it from Apple's tool.
    Podman(PathBuf),
}

impl Engine {
    fn program(&self) -> &Path {
        match self {
            Engine::Container(program) | Engine::Podman(program) => program,
        }
    }
}

/// Where podman is installed: Homebrew's, or podman's own installer's.
const PODMAN: [&str; 3] = ["/opt/homebrew/bin/podman", "/opt/podman/bin/podman", "/usr/local/bin/podman"];

/// The image podman runs, when this is the dev Claktory and
/// FACTORY_BROWSER_PODMAN names one; None for every other Claktory.
fn podman_image(home: &Path) -> Option<String> {
    podman_image_asked(home, std::env::var("FACTORY_BROWSER_PODMAN").ok())
}

fn podman_image_asked(home: &Path, asked: Option<String>) -> Option<String> {
    if TEST_IMAGE.get().is_some() || !dev(home) {
        return None;
    }
    asked.filter(|image| !image.is_empty())
}

/// The engine this Claktory runs its browser's VMs with, where it's
/// installed.
fn engine(home: &Path) -> Result<Engine, String> {
    if podman_image(home).is_some() {
        return PODMAN
            .iter()
            .map(PathBuf::from)
            .find(|path| path.is_file())
            .map(Engine::Podman)
            .ok_or_else(|| "FACTORY_BROWSER_PODMAN is set, but podman isn't on this Mac.".to_owned());
    }
    container().map(Engine::Container).ok_or_else(|| "Apple's container tool isn't on this Mac.".to_owned())
}

/// The image podman runs: the one `asked` names by its id (the SHA-256
/// of its configuration, which podman checks its layers against), once
/// podman says it holds that one.
fn podman_image_id(podman: &Path, asked: &str) -> Result<String, String> {
    let id = image_id(asked).ok_or_else(|| {
        format!("FACTORY_BROWSER_PODMAN must be an image's id, 64 hex characters (scripts/dev-browser-image.sh prints it), not {asked}")
    })?;
    let said = std::process::Command::new(podman)
        .args(["image", "inspect", "--format", "{{.Id}}", &id])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("podman didn't run: {error}"))?;
    if said.status.success() && String::from_utf8_lossy(&said.stdout).trim() == id {
        return Ok(id);
    }
    let why = String::from_utf8_lossy(&said.stderr);
    Err(format!("podman has no image {id} (build one with scripts/dev-browser-image.sh): {}", super::view::cleaned(why.trim(), 200)))
}

/// An image's id as podman takes it: 64 lowercase hex characters, with or
/// without `sha256:`; None for anything else, a name included.
fn image_id(asked: &str) -> Option<String> {
    let id = asked.strip_prefix("sha256:").unwrap_or(asked);
    (id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))).then(|| id.to_owned())
}

/// A test's options before the image and arguments after it (a stand-in
/// for the runner).
static TEST_RUN: std::sync::OnceLock<(Vec<String>, Vec<String>)> = std::sync::OnceLock::new();

/// Runs the test's VMs with `options` and `arguments`.
pub(crate) fn run_for_test(options: Vec<String>, arguments: Vec<String>) {
    let _ = TEST_RUN.set((options, arguments));
}

/// A test's image (its VMs and volume named apart from any Claktory's).
static TEST_IMAGE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Runs `image` for tests, whatever this build has, in VMs and a volume
/// named `claktory-browser-test`.
pub(crate) fn image_for_test(image: String) {
    let _ = TEST_IMAGE.set(image);
}

/// Whether `image` is `name@sha256:` and 64 lowercase hex characters, its
/// name a registry path with nothing a command line could take otherwise.
pub(crate) fn pinned(image: &str) -> bool {
    let Some((name, digest)) = image.split_once("@sha256:") else { return false };
    let name_ok = !name.is_empty()
        && !name.starts_with('-')
        && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"./_-:".contains(&byte));
    name_ok && digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// `container`, where it's installed.
/// While agents' commands are contained, only one only an administrator
/// could have put there (`crate::programs`): Apple's installer's,
/// never Homebrew's, which an agent could replace.
fn container() -> Option<PathBuf> {
    CONTAINER.iter().map(PathBuf::from).find(|path| path.is_file() && (!crate::sandbox::containing() || crate::programs::trusted(path)))
}

/// Why the browser can't run on this Mac, with what fixes it; None when it
/// can. Runs `container system status`: never under the Factory's lock.
pub(crate) fn problem(home: &Path) -> Option<v1::AgentBrowserSetup> {
    let unsupported = |problem: &str| v1::AgentBrowserSetup { problem: problem.to_owned(), unsupported: true, ..Default::default() };
    if std::env::consts::ARCH != "aarch64" {
        return Some(unsupported("Claktory's browser needs a Mac with Apple silicon."));
    }
    if macos_major().is_some_and(|major| major < 26) {
        return Some(unsupported("Claktory's browser needs macOS 26 or later. Update macOS in System Settings, then try again."));
    }
    if let Some(reference) = podman_image(home) {
        let problem = |problem: String| v1::AgentBrowserSetup { problem, ..Default::default() };
        let podman = match engine(home) {
            Ok(engine) => engine,
            Err(why) => return Some(problem(why)),
        };
        return podman_image_id(podman.program(), &reference).err().map(problem);
    }
    if TEST_IMAGE.get().is_none()
        && let Err(why) = super::image::Built::this(dev(home))
    {
        return Some(unsupported(&why));
    }
    let Some(container) = container() else {
        if CONTAINER.iter().any(|path| Path::new(path).is_file()) {
            return Some(v1::AgentBrowserSetup {
                problem: "Claktory's browser needs Apple's container tool from Apple's own installer, since agents can change Homebrew's copy. Install it from https://github.com/apple/container/releases, then try again.".to_owned(),
                ..Default::default()
            });
        }
        let brew = Path::new(BREW).is_file();
        return Some(v1::AgentBrowserSetup {
            problem: if brew {
                "Claktory's browser runs in Apple's container tool, which isn't on this Mac. Install it, then try again.".to_owned()
            } else {
                "Claktory's browser runs in Apple's container tool, which isn't on this Mac. Install it from github.com/apple/container/releases, then try again."
                    .to_owned()
            },
            command: if brew { "brew install container".to_owned() } else { String::new() },
            ..Default::default()
        });
    };
    let said = std::process::Command::new(&container).arg("--version").stdin(Stdio::null()).stderr(Stdio::null()).output();
    let version = said.ok().and_then(|said| container_version(&String::from_utf8_lossy(&said.stdout)));
    if version.is_none_or(|version| version < CONTAINER_MIN) {
        let brew = Path::new(BREW).is_file();
        return Some(v1::AgentBrowserSetup {
            problem: "Claktory's browser needs Apple's container tool 1.7.1 or later. Update it, then try again.".to_owned(),
            command: if brew { "brew upgrade container".to_owned() } else { String::new() },
            ..Default::default()
        });
    }
    let running = std::process::Command::new(&container)
        .args(["system", "status"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if !running {
        return Some(v1::AgentBrowserSetup {
            problem: "Apple's container tool isn't running on this Mac. Start it, then try again.".to_owned(),
            command: format!("{} system start --enable-kernel-install", container.display()),
            ..Default::default()
        });
    }
    // Its image, got and loaded the first time (W11): what the card says
    // meanwhile.
    image(home, &Engine::Container(container)).err().map(|problem| v1::AgentBrowserSetup { problem, ..Default::default() })
}

/// The one command that sets this Mac up for the browser without a
/// password, for a card's Execute (`crate::errands::turn_on`): `problem`'s
/// own fix, and after installing the container tool, starting it. Only
/// these fixed commands; None when none fixes `problem` (no Homebrew, the
/// image still to come).
pub(crate) fn setup_command(problem: &v1::AgentBrowserSetup) -> Option<String> {
    let start = |container: &str| format!("{container} system start --enable-kernel-install");
    match problem.command.as_str() {
        "brew install container" => Some(format!("{BREW} install container && {}", start(CONTAINER[0]))),
        "brew upgrade container" => Some(format!("{BREW} upgrade container")),
        command => container().filter(|container| command == start(&container.display().to_string())).map(|_| command.to_owned()),
    }
}

/// Homebrew, where Apple silicon has it.
const BREW: &str = "/opt/homebrew/bin/brew";

/// `container --version`'s version ("container CLI version 1.7.1 (build: …)").
fn container_version(said: &str) -> Option<(u32, u32, u32)> {
    let version = said.split("version ").nth(1)?.split_whitespace().next()?;
    let mut parts = version.split('.').map(|part| part.parse::<u32>().ok());
    Some((parts.next()??, parts.next()??, parts.next().flatten().unwrap_or(0)))
}

/// macOS's major version ("27.2.1" is 27).
fn macos_major() -> Option<u32> {
    let version = os_version()?;
    version.split('.').next()?.parse().ok()
}

#[cfg(target_os = "macos")]
fn os_version() -> Option<String> {
    let mut buffer = [0u8; 64];
    let mut length = buffer.len();
    // SAFETY: a sysctl read into a buffer of `length` bytes, which it updates.
    let read =
        unsafe { libc::sysctlbyname(c"kern.osproductversion".as_ptr(), buffer.as_mut_ptr().cast(), &mut length, std::ptr::null_mut(), 0) };
    if read != 0 {
        return None;
    }
    let text = buffer.get(..length)?;
    Some(String::from_utf8_lossy(text).trim_end_matches('\0').to_owned())
}

#[cfg(not(target_os = "macos"))]
fn os_version() -> Option<String> {
    None
}

/// Starts the runner in a new VM; or why it can't. The VM starts once
/// the one before has gone and none of this Claktory's is left (`clear`),
/// and the runner's end is told only once its VM is gone too (Fugo
/// 38515): killing `container run`, as a runner that won't stop is, leaves
/// its VM running otherwise, Chrome and all, and the next would share its
/// profile.
pub(crate) fn spawn(factory: &Arc<Factory>, agent: &str) -> Result<Io, String> {
    let home = factory.home().root();
    let engine = engine(home)?;
    let image = image(home, &engine)?;
    let base = name(home, agent);
    let kind = base.strip_prefix("claktory-browser-").unwrap_or_default().to_owned();
    // Its own name each time, so a VM still stopping never blocks the next.
    let own = format!("{base}-{:x}", crate::transcript::now_ms());
    let mut command = Command::new(engine.program());
    command
        .args(["run", "-i", "--rm", "--name", &own, "--label", &format!("{LABEL}={kind}")])
        .args(["-m", MEMORY, "--dns", DNS, "--cap-add", "CAP_NET_ADMIN"]);
    // The runner mounts a /proc of its own (hidepid) in its own
    // namespaces; the paths the engine masks or makes read-only under
    // /proc lock that mount (EPERM). Only the VM's root sees them
    // unmasked, until the entrypoint drops to the browser's user with no
    // capabilities; the VM is the boundary. Podman's VM labels the
    // container for SELinux too, which refuses that mount (EACCES).
    match engine {
        Engine::Container(_) => command.args(["--masked-path", "NONE", "--read-only-path", "NONE"]),
        Engine::Podman(_) => command.args(["--security-opt", "unmask=ALL", "--security-opt", "label=disable"]),
    };
    command.args(["-v", &format!("{base}:{MOUNT}")]);
    let (options, arguments) = TEST_RUN.get().cloned().unwrap_or_default();
    command.args(options).arg(&image).args(arguments);
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);

    let (to, mut to_vm) = mpsc::channel::<(Channel, Vec<u8>)>(64);
    let (from_vm, from) = mpsc::channel::<(Channel, Vec<u8>)>(64);
    let quit = CancellationToken::new();
    let quitting = quit.clone();
    tokio::spawn(async move {
        // One VM at a time on a volume: the one before goes first, its
        // runner told to end and given its time (a profile written whole),
        // then killed.
        let turn = turn(&base);
        let _turn = turn.lock().await;
        clear(&engine, &base, &kind).await;
        // Let go of while it waited: none starts.
        if quitting.is_cancelled() {
            return;
        }
        let io = match command.spawn() {
            Ok(child) => super::linux::pipes(child, None),
            Err(error) => Err(error.to_string()),
        };
        let Io { to: runner, from: mut said, quit: runner_quit } = match io {
            Ok(io) => io,
            Err(why) => {
                tracing::warn!(%why, "Claktory couldn't start its browser's VM");
                return;
            }
        };
        // The host letting go (quit, or every sender gone) ends the
        // runner's stdin (pipes: then SIGTERM, then SIGKILL).
        let _ends = runner_quit.clone().drop_guard();
        tokio::spawn(async move {
            tokio::select! {
                () = quitting.cancelled() => runner_quit.cancel(),
                () = runner_quit.cancelled() => {}
            }
        });
        // Both ways until the runner's output ends.
        let mut runner = Some(runner);
        loop {
            tokio::select! {
                message = to_vm.recv(), if runner.is_some() => match message {
                    Some(message) => {
                        if let Some(runner) = &runner {
                            let _ = runner.send(message).await;
                        }
                    }
                    None => runner = None,
                },
                message = said.recv() => match message {
                    Some(message) => {
                        let _ = from_vm.send(message).await;
                    }
                    None => break,
                },
            }
        }
        drop(runner);
        // Ended: its VM too, whatever ended it; only then is the host told.
        stop(&engine, &own).await;
        drop(from_vm);
    });
    Ok(Io { to, from, quit })
}

/// Held by a VM's run from before it starts until it's gone, and by its
/// volume's deletion: one for each name (`name`).
fn turn(name: &str) -> Arc<tokio::sync::Mutex<()>> {
    static TURNS: std::sync::Mutex<std::collections::BTreeMap<String, Arc<tokio::sync::Mutex<()>>>> =
        std::sync::Mutex::new(std::collections::BTreeMap::new());
    let mut turns = TURNS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    turns.entry(name.to_owned()).or_default().clone()
}

/// Deletes the volume of `agent`'s browser (the person's own when empty),
/// once no VM uses it: what's left of a profile deleted while its VM ran,
/// or the whole profile when none did. Ok when it's gone (or never was).
pub(crate) async fn forget(home: &Path, agent: &str) -> Result<(), String> {
    let Ok(engine) = engine(home) else { return Ok(()) };
    let volume = name(home, agent);
    let turn = turn(&volume);
    let _turn = turn.lock().await;
    let kind = volume.strip_prefix("claktory-browser-").unwrap_or_default().to_owned();
    clear(&engine, &volume, &kind).await;
    let (delete, list) = match engine {
        Engine::Container(_) => (["volume", "delete"], ["volume", "list", "--quiet"]),
        Engine::Podman(_) => (["volume", "rm"], ["volume", "ls", "--quiet"]),
    };
    let said = Command::new(engine.program()).args(delete).arg(&volume).stdin(Stdio::null()).output().await;
    let listed = Command::new(engine.program())
        .args(list)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|error| format!("{} didn't run: {error}", engine.program().display()))?;
    if String::from_utf8_lossy(&listed.stdout).lines().any(|line| line.trim() == volume) {
        let why = said.map(|said| String::from_utf8_lossy(&said.stderr).trim().to_owned()).unwrap_or_else(|error| error.to_string());
        return Err(format!("its volume {volume} stayed: {}", super::view::cleaned(&why, 200)));
    }
    Ok(())
}

/// How long a VM has to go once it's told to.
const GONE: Duration = Duration::from_secs(15);

/// Ends the VM `id` at once (its runner is gone, or never answered) and
/// waits until it's gone.
async fn stop(engine: &Engine, id: &str) {
    let delete = match engine {
        Engine::Container(_) => "delete",
        Engine::Podman(_) => "rm",
    };
    let _ = Command::new(engine.program()).args(["kill", id]).stdin(Stdio::null()).output().await;
    let _ = Command::new(engine.program()).args([delete, "--force", id]).stdin(Stdio::null()).output().await;
    let until = tokio::time::Instant::now() + GONE;
    while listed(engine).await.iter().any(|vm| vm.id == id) {
        if tokio::time::Instant::now() >= until {
            tracing::warn!(%id, "a VM of Claktory's browser didn't go when told");
            return;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Ends every VM of this Claktory's browser left from before (a factoryd
/// that ended without ending them), before a new one starts.
async fn clear(engine: &Engine, base: &str, kind: &str) {
    for id in leftovers(&listed(engine).await, base, kind) {
        tracing::info!(%id, "stopping a VM Claktory's browser left running");
        stop(engine, &id).await;
    }
}

/// A VM the engine lists: its name, and its label's value.
#[derive(Debug)]
struct Vm {
    id: String,
    label: Option<String>,
}

/// Every VM the engine has, running or not.
async fn listed(engine: &Engine) -> Vec<Vm> {
    let list = match engine {
        Engine::Container(_) => "list",
        Engine::Podman(_) => "ps",
    };
    let Ok(said) = Command::new(engine.program()).args([list, "--all", "--format", "json"]).stdin(Stdio::null()).output().await else {
        return Vec::new();
    };
    vms(engine, &serde_json::from_slice::<Vec<serde_json::Value>>(&said.stdout).unwrap_or_default())
}

/// The VMs in what the engine's list says: `container list` names each by
/// its id; podman by the first of its names.
fn vms(engine: &Engine, listed: &[serde_json::Value]) -> Vec<Vm> {
    let (id, labels) = match engine {
        Engine::Container(_) => ("/id", "/configuration/labels"),
        Engine::Podman(_) => ("/Names/0", "/Labels"),
    };
    listed
        .iter()
        .filter_map(|entry| {
            let label = entry.pointer(labels).and_then(|labels| labels.get(LABEL)).and_then(|value| value.as_str()).map(str::to_owned);
            Some(Vm { id: entry.pointer(id)?.as_str()?.to_owned(), label })
        })
        .collect()
}

/// The VMs that are this Claktory home's own: its label's value exactly
/// `kind`, and named `<base>-<hex>` as `spawn` names them, never another
/// home's.
fn leftovers(listed: &[Vm], base: &str, kind: &str) -> Vec<String> {
    listed.iter().filter(|vm| vm.label.as_deref() == Some(kind) && own_id(&vm.id, base)).map(|vm| vm.id.clone()).collect()
}

/// Whether `id` is a name `spawn` gives this home's VMs: `<base>-<hex>`.
fn own_id(id: &str, base: &str) -> bool {
    id.strip_prefix(base)
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_image_pinned_by_digest_runs() {
        let digest = "a".repeat(64);
        assert!(pinned(&format!("ghcr.io/claktor/claktory-browser@sha256:{digest}")));
        assert!(pinned(&format!("localhost:5000/claktory-browser@sha256:{digest}")));
        assert!(!pinned("ghcr.io/claktor/claktory-browser:latest"));
        assert!(!pinned(&format!("ghcr.io/claktor/claktory-browser@sha256:{}", "A".repeat(64))));
        assert!(!pinned(&format!("ghcr.io/claktor/claktory-browser@sha256:{}", "a".repeat(63))));
        assert!(!pinned(&format!("--entrypoint=sh@sha256:{digest}")));
        assert!(!pinned(&format!("ghcr.io/x y@sha256:{digest}")));
        assert!(!pinned(&format!("@sha256:{digest}")));
    }

    /// Two Claktory homes get their own volumes; this user's
    /// own ~/.factory-dev keeps the dev one.
    #[test]
    fn each_claktory_home_keeps_its_own_volume() {
        let real = name(Path::new("/Users/someone/.factory"), "");
        let sandbox = name(Path::new("/Users/someone/qa/sandboxes/w12/user/.factory"), "");
        assert_ne!(real, sandbox);
        assert!(real.starts_with("claktory-browser-") && real != "claktory-browser-dev", "{real}");
        assert_ne!(name(Path::new("/Users/someone/qa/.factory-dev"), ""), "claktory-browser-dev");
        if let Some(account) = super::super::account_home() {
            assert_eq!(name(&account.join(".factory-dev"), ""), "claktory-browser-dev");
        }
    }

    /// Each agent's browser has a volume (and VMs) of its own in
    /// its home's, which the home's own cleanup leaves alone.
    #[test]
    fn each_agents_browser_keeps_its_own_volume() {
        let home = Path::new("/Users/someone/.factory");
        let (person, yukako, koichi) = (name(home, ""), name(home, "yukako"), name(home, "koichi"));
        assert!(yukako.starts_with(&format!("{person}-a")) && yukako != koichi, "{yukako} {koichi}");
        assert_eq!(yukako, name(home, "yukako"));
        // A VM's name, with the start time it adds, is a host name.
        assert!(format!("{yukako}-{:x}", crate::transcript::now_ms()).len() <= 63, "{yukako}");
        let kind = person.strip_prefix("claktory-browser-").unwrap();
        let agent_kind = yukako.strip_prefix("claktory-browser-").unwrap();
        let listed: Vec<serde_json::Value> = serde_json::from_str(&format!(
            r#"[
            {{"id": "{person}-18f2a", "configuration": {{"labels": {{"claktory.browser": "{kind}"}}}}}},
            {{"id": "{yukako}-18f2b", "configuration": {{"labels": {{"claktory.browser": "{agent_kind}"}}}}}}
        ]"#
        ))
        .unwrap();
        let listed = vms(&Engine::Container(PathBuf::new()), &listed);
        assert_eq!(leftovers(&listed, &person, kind), [format!("{person}-18f2a")]);
        assert_eq!(leftovers(&listed, &yukako, agent_kind), [format!("{yukako}-18f2b")]);
    }

    /// Cleanup for home A leaves home B's VMs (and the dev one's) alone.
    #[test]
    fn leftovers_are_this_claktory_homes_own_vms_only() {
        let a = name(Path::new("/Users/someone/.factory"), "");
        let b = name(Path::new("/Users/someone/qa/sandboxes/w12/user/.factory"), "");
        let (kind_a, kind_b) = (a.strip_prefix("claktory-browser-").unwrap(), b.strip_prefix("claktory-browser-").unwrap());
        let listed: Vec<serde_json::Value> = serde_json::from_str(&format!(
            r#"[
            {{"id": "{a}-18f2a", "configuration": {{"labels": {{"claktory.browser": "{kind_a}"}}}}}},
            {{"id": "{b}-18f2b", "configuration": {{"labels": {{"claktory.browser": "{kind_b}"}}}}}},
            {{"id": "{b}-18f2e", "configuration": {{"labels": {{"claktory.browser": "{kind_a}"}}}}}},
            {{"id": "claktory-browser-dev-18f2c", "configuration": {{"labels": {{"claktory.browser": "dev"}}}}}},
            {{"id": "claktory-browser-18f2f", "configuration": {{"labels": {{"claktory.browser": "claktory"}}}}}},
            {{"id": "someone-elses", "configuration": {{"labels": {{"claktory.browser": "{kind_a}"}}}}}},
            {{"id": "{a}-18f2d", "configuration": {{"labels": {{}}}}}}
        ]"#
        ))
        .unwrap();
        let listed = vms(&Engine::Container(PathBuf::new()), &listed);
        assert_eq!(leftovers(&listed, &a, kind_a), [format!("{a}-18f2a")]);
        assert_eq!(leftovers(&listed, &b, kind_b), [format!("{b}-18f2b")]);
        assert_eq!(leftovers(&listed, "claktory-browser-dev", "dev"), ["claktory-browser-dev-18f2c"]);
        assert!(leftovers(&[], &a, kind_a).is_empty());
    }

    /// Podman lists its VMs by name, labels at the top: the same home's
    /// own are found, another home's left alone.
    #[test]
    fn podman_lists_this_homes_own_vms() {
        let a = name(Path::new("/Users/someone/.factory"), "yukako");
        let kind_a = a.strip_prefix("claktory-browser-").unwrap();
        let listed: Vec<serde_json::Value> = serde_json::from_str(&format!(
            r#"[
            {{"Id": "15f9be8f", "Names": ["{a}-18f2a"], "Labels": {{"claktory.browser": "{kind_a}", "io.buildah.version": "1.42.2"}}}},
            {{"Id": "25f9be8f", "Names": ["claktory-browser-dev-18f2c"], "Labels": {{"claktory.browser": "dev"}}}},
            {{"Id": "35f9be8f", "Names": ["{a}-18f2d"], "Labels": null}},
            {{"Id": "45f9be8f", "Names": [], "Labels": {{"claktory.browser": "{kind_a}"}}}}
        ]"#
        ))
        .unwrap();
        let listed = vms(&Engine::Podman(PathBuf::new()), &listed);
        assert_eq!(leftovers(&listed, &a, kind_a), [format!("{a}-18f2a")]);
        assert_eq!(leftovers(&listed, "claktory-browser-dev", "dev"), ["claktory-browser-dev-18f2c"]);
    }

    /// Podman runs an image only by its id, never by a name that could
    /// move to another image.
    #[test]
    fn podman_runs_an_image_only_by_its_id() {
        let id = "34a90f858160".repeat(6)[..64].to_owned();
        assert_eq!(image_id(&id), Some(id.clone()));
        assert_eq!(image_id(&format!("sha256:{id}")), Some(id.clone()));
        assert_eq!(image_id("localhost/claktory-browser-dev:v0.1.28"), None);
        assert_eq!(image_id(&id.to_uppercase()), None);
        assert_eq!(image_id(&id[..63]), None);
        assert_eq!(image_id(&format!("--privileged {}", &id[..51])), None);
    }

    /// Only the dev Claktory runs its browser through podman, however it's
    /// asked.
    #[test]
    fn only_the_dev_claktory_takes_podman() {
        let asked = || Some("localhost/claktory-browser-dev:v1".to_owned());
        assert_eq!(podman_image_asked(Path::new("/Users/someone/.factory"), asked()), None);
        assert_eq!(podman_image_asked(Path::new("/Users/someone/qa/.factory-dev"), asked()), None);
        if let Some(account) = super::super::account_home() {
            let dev = account.join(".factory-dev");
            assert_eq!(podman_image_asked(&dev, asked()), asked());
            assert_eq!(podman_image_asked(&dev, Some(String::new())), None);
            assert_eq!(podman_image_asked(&dev, None), None);
            assert_eq!(podman_image_asked(&account.join(".factory"), asked()), None);
        }
    }

    #[test]
    fn containers_version_is_read_from_what_it_says() {
        assert_eq!(container_version("container CLI version 1.7.1 (build: release, commit: unspeci)\n"), Some((1, 7, 1)));
        assert_eq!(container_version("container CLI version 2.0 (build: release)"), Some((2, 0, 0)));
        assert!(container_version("container CLI version 1.6.9").is_some_and(|version| version < CONTAINER_MIN));
        assert_eq!(container_version("something else"), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_says_its_version() {
        assert!(macos_major().is_some_and(|major| major >= 11));
    }
}
