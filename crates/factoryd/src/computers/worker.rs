//! `factoryd worker`: the program on a computer this Claktory's agents are
//! placed on. It dials its home Claktory on
//! `claktory-worker/1` and stays connected, dialling again when the link
//! drops; home sends it its agents' work.
//!
//! - **Joining** (`factoryd worker --join`): the join code comes on stdin,
//!   never in the arguments, which other users see. The worker makes a new
//!   key here, forgetting any home it had, and presents the code with it;
//!   home pins the key. It ends once joined: `factoryd worker` then stays
//!   connected.
//! - **Its folder** (`~/.claktory-worker`, or `CLAKTORY_WORKER_HOME`): 0700,
//!   holding its key (0600), where its home is (never the code), and its
//!   agents' folders.
//! - **Never as root**: it runs as the person's own user there.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use iroh::address_lookup::{DnsAddressLookup, DnsAddressLookupBuilder, PkarrResolver, PkarrResolverBuilder};
use iroh::endpoint::{Builder, Connection, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, SecretKey};
use serde::{Deserialize, Serialize};

use super::Code;
use super::wire;
use crate::encoding::{hex, unhex};

/// Where home is, as the join code said: never the code itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct HomeAt {
    endpoint: String,
    computer: String,
    #[serde(default)]
    relays: Vec<String>,
    #[serde(default)]
    addresses: Vec<String>,
    /// What it joined as, from its join code: empty for a worker.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    role: String,
}

impl HomeAt {
    fn role(&self) -> &str {
        if self.role.is_empty() { wire::ROLE_WORKER } else { &self.role }
    }

    fn host(&self) -> bool {
        self.role() == wire::ROLE_HOST
    }
}

/// How tests put the worker on their own relay and address lookup.
type Network = (Vec<String>, Arc<dyn Fn(Builder) -> Builder + Send + Sync>);
static NETWORK: OnceLock<Mutex<Option<Network>>> = OnceLock::new();

/// Tests: the worker's relays and address lookup, in place of what its code
/// names and n0's.
#[doc(hidden)]
pub fn set_network_for_test(relays: Vec<String>, lookup: impl Fn(Builder) -> Builder + Send + Sync + 'static) {
    *NETWORK.get_or_init(Default::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((relays, Arc::new(lookup)));
}

/// Tests: the version a worker says it runs, and whether it says it updates
/// itself, by its folder.
static SAID: OnceLock<Mutex<Vec<(PathBuf, String, bool)>>> = OnceLock::new();

/// Tests: `dir`'s worker says it runs `version`, and whether it updates
/// itself, in its hello.
#[doc(hidden)]
pub fn say_version_for_test(dir: &Path, version: &str, updates: bool) {
    let mut said = SAID.get_or_init(Default::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    said.push((dir.to_path_buf(), version.to_owned(), updates));
}

/// What `dir`'s worker says in its hello: its version, and whether it
/// updates itself.
fn says(dir: &Path) -> (String, bool) {
    let said = SAID.get().map(|said| said.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()).unwrap_or_default();
    said.into_iter()
        .rev()
        .find(|(at, ..)| std::fs::canonicalize(at).is_ok_and(|at| at == dir))
        .map_or_else(|| (crate::update::VERSION.to_owned(), true), |(_, version, updates)| (version, updates))
}

fn network() -> Option<Network> {
    NETWORK.get()?.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

/// `factoryd worker [--join]`.
pub fn main(args: &[String]) -> ExitCode {
    let (join, trying) = match args {
        [] => (false, false),
        [flag] if flag == "--join" => (true, false),
        [flag] if flag == "--trial" => (false, true),
        _ => {
            eprintln!("Usage: factoryd worker [--join]   (with --join, the join code comes on stdin)");
            return ExitCode::from(2);
        }
    };
    let _ = rustls::crypto::ring::default_provider().install_default();
    // Logs of commands with secrets go through this program's `redact`.
    if let Ok(factoryd) = std::env::current_exe() {
        crate::runner::set_filter_executable(factoryd);
    }
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_writer(std::io::stderr).init();
    let code = if join {
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line).is_err() || line.trim().is_empty() {
            eprintln!("No join code on stdin: run the line Claktory showed you, as it is.");
            return ExitCode::from(2);
        }
        Some(line.trim().to_owned())
    } else {
        None
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("The worker can't start: {error}");
            return ExitCode::FAILURE;
        }
    };
    let ended = match code {
        None if trying => runtime.block_on(self::trial(&folder())),
        Some(code) => {
            runtime.block_on(self::join(&folder(), &code)).map(|name| println!("Joined. This computer is {name} in Claktory now."))
        }
        None => runtime.block_on(run_until(&folder(), stopped())),
    };
    match ended {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

/// The worker's folder: `CLAKTORY_WORKER_HOME`, or `~/.claktory-worker`.
fn folder() -> PathBuf {
    if let Some(chosen) = std::env::var_os("CLAKTORY_WORKER_HOME") {
        return PathBuf::from(chosen);
    }
    std::env::home_dir().unwrap_or_else(|| PathBuf::from(".")).join(".claktory-worker")
}

/// Refused as root: agents' commands would run as root there.
fn as_root() -> bool {
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no preconditions and can't fail.
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(not(unix))]
    false
}

/// The worker's folder, made private: its real path, since home names
/// paths here from it.
fn ready(dir: &Path) -> Result<PathBuf, String> {
    if as_root() {
        return Err("The worker doesn't run as root: run it as the user whose agents work on this computer.".to_owned());
    }
    crate::remote::private_dir(dir).map_err(|error| format!("Can't make the worker's folder {}: {error}", dir.display()))?;
    std::fs::canonicalize(dir).map_err(|error| format!("Can't find the worker's folder {}: {error}", dir.display()))
}

/// Joins the Claktory `code` names, from `dir`, with a key made for this
/// join: an earlier key and home are forgotten first, so a computer added
/// again never comes back with a key that was ever pinned. The computer's
/// name once it's in.
pub async fn join(dir: &Path, code: &str) -> Result<String, String> {
    let dir = &ready(dir)?;
    let code = Code::decode(code).ok_or("That isn't a join code from Claktory: copy the whole line again.")?;
    for old in ["key", "home.json"] {
        match std::fs::remove_file(dir.join(old)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("Can't forget this computer's earlier Claktory ({old}): {error}"));
            }
            _ => {}
        }
    }
    let key = key(dir)?;
    let home = HomeAt {
        endpoint: code.e.clone(),
        computer: code.c.clone(),
        relays: code.r.clone(),
        addresses: code.a.clone(),
        role: if code.o == wire::ROLE_HOST { code.o.clone() } else { String::new() },
    };
    let endpoint = bind(key, &home).await?;
    let join = wire::Join { computer: code.c, token: code.t };
    let joined = connect(&endpoint, &home, dir, Some(&join), false, "").await;
    if let Ok((connection, ..)) = &joined {
        connection.close(0u32.into(), b"joined");
    }
    endpoint.close().await;
    let name = match joined {
        Ok((_, name, _)) => name,
        Err(Ended::Refused(why)) => return Err(why),
        Err(Ended::Failed(why)) => return Err(format!("Couldn't reach Claktory to join: {why}")),
    };
    let text = serde_json::to_vec_pretty(&home).map_err(|error| error.to_string())?;
    crate::remote::write_private(&dir.join("home.json"), &text).map_err(|error| format!("Can't keep where home is: {error}"))?;
    Ok(name)
}

/// Runs the worker in `dir`, joined already: stays connected to its home
/// until it's removed there: why it stopped.
pub async fn run(dir: &Path) -> Result<std::convert::Infallible, String> {
    run_until(dir, std::future::pending()).await?;
    Err("The worker stopped.".to_owned())
}

/// `run`, until `stop` ends first: then its link closes, so home shows this
/// computer offline at once rather than once the link times out. Ok when
/// it was stopped so, or once it updated itself, for its service to start
/// it again on the new release.
#[doc(hidden)]
pub async fn run_until(dir: &Path, stop: impl Future<Output = ()>) -> Result<(), String> {
    let dir = &ready(dir)?;
    let key = key(dir)?;
    let home = home_at(dir)?;
    let here = super::runs::Here::new(dir, home.host());
    if !home.host() {
        here.resume();
    }
    let mut stop = std::pin::pin!(stop);
    loop {
        let endpoint = bind(key.clone(), &home).await?;
        let stayed = tokio::select! {
            stayed = stay(&endpoint, &home, dir, &here) => Some(stayed),
            () = &mut stop => None,
        };
        let _ = tokio::time::timeout(CLOSE_WITHIN, endpoint.close()).await;
        let (version, release) = match stayed {
            None => return Ok(()),
            Some(Stayed::Ended(why)) => return Err(why),
            Some(Stayed::Update(version, release)) => (version, release),
        };
        tracing::info!(%version, "trying the new worker");
        let tried = super::update::trial(dir, &release, super::update::TRIAL).await;
        #[cfg(unix)]
        let tried = tried
            .and_then(|()| super::update::swap(dir, &version).map_err(|error| format!("The new worker couldn't be put in place: {error}")));
        match tried {
            Ok(()) => {
                tracing::info!(%version, "updated: starting again on the new worker");
                return Ok(());
            }
            Err(why) => {
                tracing::warn!(%version, %why, "the new worker didn't work: this one carries on");
                super::update::refuse(dir, &version, &why);
                here.report(wire::Report::UpdateFailed { version, why });
            }
        }
    }
}

/// Where home is, as joining kept it.
fn home_at(dir: &Path) -> Result<HomeAt, String> {
    std::fs::read(dir.join("home.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .ok_or_else(|| "This computer hasn't joined a Claktory yet: run the line Claktory showed you when you added it.".to_owned())
}

/// Tests: `factoryd worker --trial` in `dir`.
#[doc(hidden)]
pub async fn trial_for_test(dir: &Path) -> Result<(), String> {
    trial(dir).await
}

/// `factoryd worker --trial`: a new worker tried before it's used, by the
/// worker updating to it. Ok once it connected to home.
async fn trial(dir: &Path) -> Result<(), String> {
    let dir = &ready(dir)?;
    let home = home_at(dir)?;
    let endpoint = bind(key(dir)?, &home).await?;
    let connected = match tokio::time::timeout(TRIAL_CONNECT, connect(&endpoint, &home, dir, None, true, "")).await {
        Ok(Ok((connection, ..))) => {
            connection.close(0u32.into(), b"tried");
            Ok(())
        }
        Ok(Err(Ended::Refused(why) | Ended::Failed(why))) => Err(why),
        Err(_) => Err("Claktory didn't answer in time.".to_owned()),
    };
    let _ = tokio::time::timeout(CLOSE_WITHIN, endpoint.close()).await;
    connected
}

/// How long a new worker on trial tries to connect.
const TRIAL_CONNECT: Duration = Duration::from_secs(60);

/// How long an updating worker waits for its tool calls under way to end.
const CALLS_END_WITHIN: Duration = Duration::from_secs(5 * 60);

/// Why `stay` ended.
enum Stayed {
    /// Home won't have this computer: why.
    Ended(String),
    /// Home is on a newer version, fetched and checked in this folder.
    Update(String, PathBuf),
}

/// How long a stopping worker waits for home to hear its link close.
const CLOSE_WITHIN: Duration = Duration::from_secs(3);

/// Ends when the worker is asked to stop: SIGTERM (its service stopping) or
/// SIGINT; Ctrl-C where there are no such signals.
async fn stopped() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let (Ok(mut terminate), Ok(mut interrupt)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt())) {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = interrupt.recv() => {}
            }
            return;
        }
    }
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Stays connected to home until it won't have this computer, or this
/// worker has the newer release home is on.
async fn stay(endpoint: &Endpoint, home: &HomeAt, dir: &Path, here: &Arc<super::runs::Here>) -> Stayed {
    let runtime = if home.host() { super::host::detect().await } else { String::new() };
    let mut backoff = Duration::from_secs(1);
    loop {
        match connect(endpoint, home, dir, None, false, &runtime).await {
            Ok((connection, _, update_to)) => {
                backoff = Duration::from_secs(1);
                if let Some(version) = super::update::to_take(dir, update_to.as_deref()) {
                    here.report(wire::Report::Updating { version: version.clone() });
                    let fetched = tokio::select! {
                        () = super::runs::keep(&connection, here) => None,
                        fetched = fetch(dir, &version) => Some(fetched),
                    };
                    match fetched {
                        Some(Ok(release)) => {
                            tokio::select! {
                                () = super::runs::keep(&connection, here) => {}
                                () = here.calls_ended(CALLS_END_WITHIN) => {}
                            }
                            connection.close(0u32.into(), b"updating");
                            return Stayed::Update(version, release);
                        }
                        Some(Err(why)) => {
                            tracing::warn!(%version, %why, "couldn't update");
                            super::update::refuse(dir, &version, &why);
                            here.report(wire::Report::UpdateFailed { version, why });
                            super::runs::keep(&connection, here).await;
                        }
                        None => {}
                    }
                } else {
                    super::runs::keep(&connection, here).await;
                }
                if let Some(iroh::endpoint::ConnectionError::ApplicationClosed(close)) = connection.close_reason()
                    && close.error_code == wire::REMOVED.into()
                {
                    here.stop_all();
                    let _ = std::fs::remove_file(dir.join("home.json"));
                    return Stayed::Ended(REMOVED.to_owned());
                }
                tracing::info!("the link to home ended: connecting again");
            }
            Err(Ended::Refused(why)) => return Stayed::Ended(why),
            Err(Ended::Failed(why)) => tracing::info!(why, "couldn't reach home: trying again"),
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}

/// Fetches and checks home's `version` from this worker's own channel,
/// looking again while the channel doesn't have it yet.
async fn fetch(dir: &Path, version: &str) -> Result<PathBuf, String> {
    let source = || super::update::Source::pinned(version);
    super::update::fetch_when_there(dir, version, crate::update::VERSION, source, super::update::RETRY).await
}

const REMOVED: &str = "This computer was removed from its Claktory: add it there again to use it.";

/// The worker's key, made the first time.
fn key(dir: &Path) -> Result<SecretKey, String> {
    let path = dir.join("key");
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let bytes: [u8; 32] = unhex(text.trim()).and_then(|bytes| bytes.try_into().ok()).ok_or("The worker's key there is damaged.")?;
            Ok(SecretKey::from_bytes(&bytes))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let key = SecretKey::generate();
            crate::remote::write_private(&path, format!("{}\n", hex(&key.to_bytes())).as_bytes()).map_err(|error| error.to_string())?;
            Ok(key)
        }
        Err(error) => Err(format!("Can't read the worker's key: {error}")),
    }
}

async fn bind(key: SecretKey, home: &HomeAt) -> Result<Endpoint, String> {
    let builder = match network() {
        Some((relays, lookup)) => {
            let relays: Vec<RelayUrl> = relays.iter().filter_map(|relay| relay.parse().ok()).collect();
            lookup(Endpoint::builder(presets::Minimal)).relay_mode(RelayMode::Custom(relays.into_iter().collect()))
        }
        None => {
            let named: Vec<RelayUrl> = home.relays.iter().filter_map(|relay| relay.parse().ok()).collect();
            let relays = if named.is_empty() { crate::remote::public_relay_map() } else { named.into_iter().collect() };
            finding(Endpoint::builder(presets::Minimal), PkarrResolver::n0_dns(), DnsAddressLookup::n0_dns())
                .relay_mode(RelayMode::Custom(relays))
        }
    };
    builder.secret_key(key).bind().await.map_err(|error| format!("Can't start the worker's connection: {error}"))
}

/// The worker's endpoint finds home through n0's address lookup (after
/// home's relay changes, say), and publishes nothing there: nothing ever
/// dials a worker.
fn finding(builder: Builder, pkarr: PkarrResolverBuilder, dns: DnsAddressLookupBuilder) -> Builder {
    builder.address_lookup(pkarr).address_lookup(dns)
}

enum Ended {
    /// Home won't have it: stop.
    Refused(String),
    /// Not reached now: try again.
    Failed(String),
}

/// Dials home and says hello: the link, the computer's name, and the
/// version home asks it to update to.
async fn connect(
    endpoint: &Endpoint,
    home: &HomeAt,
    dir: &Path,
    join: Option<&wire::Join>,
    trial: bool,
    runtime: &str,
) -> Result<(Connection, String, Option<String>), Ended> {
    let failed = |error: &dyn std::fmt::Display| Ended::Failed(error.to_string());
    let id: EndpointId = home.endpoint.parse().map_err(|_| Ended::Refused("Where home is was kept damaged: join again.".to_owned()))?;
    let mut addr = EndpointAddr::new(id);
    for relay in &home.relays {
        if let Ok(url) = relay.parse::<RelayUrl>() {
            addr = addr.with_relay_url(url);
        }
    }
    for address in &home.addresses {
        if let Ok(address) = address.parse() {
            addr = addr.with_ip_addr(address);
        }
    }
    // Home turns a key away before its hello when it has no join code
    // waiting: for a join, its code doesn't work.
    let turned_away = |closed: Option<&iroh::endpoint::ConnectionError>| {
        join.is_some()
            && matches!(closed, Some(iroh::endpoint::ConnectionError::ApplicationClosed(close))
                if close.error_code == crate::remote::REFUSED.into())
    };
    let connection = match tokio::time::timeout(Duration::from_secs(30), endpoint.connect(addr, wire::ALPN)).await {
        Err(_) => return Err(Ended::Failed("no answer in time".to_owned())),
        Ok(Ok(connection)) => connection,
        Ok(Err(error)) => {
            let closed = match &error {
                iroh::endpoint::ConnectError::Connection { source, .. } => Some(source),
                iroh::endpoint::ConnectError::Connecting {
                    source: iroh::endpoint::ConnectingError::ConnectionError { source, .. },
                    ..
                } => Some(source),
                _ => None,
            };
            if turned_away(closed) {
                return Err(Ended::Refused(super::CODE_DOESNT_WORK.to_owned()));
            }
            return Err(failed(&error));
        }
    };
    let failed = |error: &dyn std::fmt::Display| {
        if turned_away(connection.close_reason().as_ref()) {
            Ended::Refused(super::CODE_DOESNT_WORK.to_owned())
        } else {
            Ended::Failed(error.to_string())
        }
    };
    let (mut send, mut receive) = connection.open_bi().await.map_err(|error| failed(&error))?;
    let (version, updates) = says(dir);
    let hello = wire::Hello {
        version,
        role: home.role().to_owned(),
        os: os(),
        host_name: host_name(),
        root: dir.display().to_string(),
        disk_free: crate::uploads::available(dir).unwrap_or(0),
        runtime: runtime.to_owned(),
        join: join.cloned(),
        updates,
        trial,
        // One from before workers updated themselves is from before these
        // too (only tests make one).
        files: if updates { super::ops::FILES } else { 0 },
        git: if updates { super::repos::QUEUES } else { 0 },
    };
    wire::write(&mut send, &hello).await.map_err(|error| failed(&error))?;
    let _ = send.finish();
    let welcome: wire::Welcome = wire::read(&mut receive, 16 * 1024).await.map_err(|error| failed(&error))?;
    match welcome {
        wire::Welcome::Joined { name, update_to, .. } => Ok((connection, super::reported(&name), update_to)),
        wire::Welcome::Refused { why, removed } => {
            if removed {
                let _ = std::fs::remove_file(dir.join("home.json"));
                return Err(Ended::Refused(REMOVED.to_owned()));
            }
            Err(Ended::Refused(why))
        }
    }
}

fn os() -> String {
    let system = sysinfo::System::long_os_version().unwrap_or_else(|_| std::env::consts::OS.to_owned());
    format!("{system} ({})", std::env::consts::ARCH)
}

fn host_name() -> String {
    sysinfo::System::host_name().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use iroh::test_utils::{DnsPkarrServer, run_relay_server};

    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_worker_finds_home_through_the_address_lookup_and_publishes_nothing_there() {
        const ALPN: &[u8] = b"test";
        let (relays, _, _relay) = run_relay_server().await.expect("a relay");
        let lookup = DnsPkarrServer::run().await.expect("an address lookup");
        let home = Endpoint::builder(presets::Minimal)
            .preset(lookup.preset())
            .ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify())
            .relay_mode(RelayMode::Custom(relays.clone()))
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .expect("home");
        lookup.on_endpoint(&home.id(), Duration::from_secs(10)).await.expect("home is published");
        let accepting = home.clone();
        let accepted = tokio::spawn(async move { accepting.accept().await.expect("an incoming").await.expect("accepted") });

        let pkarr = PkarrResolver::builder(lookup.pkarr_url().clone());
        let dns = DnsAddressLookup::builder("dns.iroh.test".to_owned());
        let worker = finding(Endpoint::builder(presets::Minimal), pkarr, dns)
            .dns_resolver(lookup.dns_resolver())
            .ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify())
            .relay_mode(RelayMode::Custom(relays))
            .bind()
            .await
            .expect("the worker");
        let dialed = tokio::time::timeout(Duration::from_secs(15), worker.connect(EndpointAddr::new(home.id()), ALPN)).await;
        assert!(matches!(dialed, Ok(Ok(_))), "found by its id alone: {dialed:?}");
        accepted.await.expect("home took it");
        assert!(lookup.on_endpoint(&worker.id(), Duration::from_secs(3)).await.is_err(), "the worker published nothing");
    }
}
