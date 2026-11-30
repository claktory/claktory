use std::io::Write as _;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::get;
use claktory_link::document::Scope;
use claktory_link::{Key, Place, Principal};
use claktory_lookup::Lookup;
use claktory_lookup::stand_in::StandIn;
use factory_agent::credentials::FileCredentialStore;
use factory_agent::providers::{models::Registry, openrouter};
use factoryd::Factory;
use factoryd::config::{Config, RemoteConfig};
use factoryd::feed;
use factoryd::home::Home;
use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl};
use iroh_relay::server::{RelayConfig, Server, ServerConfig};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::process::Command;

use crate::{Failure, model, oidc, sandbox};

mod reach;

pub(crate) const WORKER: &str = "__org-up-worker";
const STARTUP: Duration = Duration::from_secs(30);
const NAME: &str = "QA Organization";
const DOMAIN: &str = "org.example.test";
const AGENT: &str = "Rivet";
const MEMBER_NAME: &str = "QA Member";
const ORG_REPLY: &str = "OK: Org QA fixture";
const MEMBER_REPLY: &str = "OK: Member QA fixture";
const CTO: &str = "cto@org.example.test";
const MEMBER: &str = "member@org.example.test";
const MEDIA: &str = "application/vnd.claktory.door+json";
const LINK_PATH: &str = "/join";

pub(crate) struct Options<'a> {
    pub redirect: &'a str,
    pub approval: &'a str,
    pub secs: u64,
    pub reach: bool,
    pub member: bool,
}

pub(crate) async fn supervise(options: Options<'_>) -> Result<(), Failure> {
    let root = sandbox::root()?;
    let run = tempfile::Builder::new().prefix("org-up-").tempdir_in(root).map_err(failed)?;
    let exe = std::env::current_exe().map_err(failed)?;
    sandbox::check_binaries(exe.parent().ok_or_else(|| Failure::refused("QA binary has no parent directory"))?)?;
    let profile = run.path().join("user");
    std::fs::create_dir(&profile).map_err(failed)?;
    for name in ["tmp", "local", "roaming"] {
        std::fs::create_dir(profile.join(name)).map_err(failed)?;
    }
    let mut command = Command::new(exe);
    command
        .args([WORKER, "--redirect-uri", options.redirect, "--approval", options.approval, "--secs", &options.secs.to_string()])
        .env_clear()
        .current_dir(run.path())
        .env("HOME", &profile)
        .env("USERPROFILE", &profile)
        .env("LOCALAPPDATA", profile.join("local"))
        .env("APPDATA", profile.join("roaming"))
        .env("TMPDIR", profile.join("tmp"))
        .env("TMP", profile.join("tmp"))
        .env("TEMP", profile.join("tmp"))
        .env("FACTORY_HOME", run.path().join("factory"))
        .env("FACTORY_MACHINE_NAME", "qa-org")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if options.reach {
        command.arg("--reach");
    }
    if options.member {
        command.arg("--member");
    }
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", root);
    }
    #[cfg(unix)]
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).map_err(failed)?;
    #[cfg(unix)]
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()).map_err(failed)?;
    #[cfg(unix)]
    let stop = async {
        tokio::select! { _ = term.recv() => (), _ = interrupt.recv() => () }
    };
    #[cfg(not(unix))]
    let stop = tokio::signal::ctrl_c();
    let mut child = command.spawn().map_err(failed)?;
    let outcome = tokio::select! {
        status = child.wait() => match status {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(Failure::failed(format!("org-up worker stopped ({status})"))),
            Err(error) => Err(failed(error)),
        },
        _ = stop => child.kill().await.map_err(failed),
        _ = tokio::time::sleep(STARTUP + Duration::from_secs(options.secs + 5)) => {
            child.kill().await.map_err(failed)?;
            Err(Failure::failed("org-up worker exceeded its deadline"))
        }
    };
    run.close().map_err(failed)?;
    outcome
}

pub(crate) async fn worker(options: Options<'_>) -> Result<(), Failure> {
    let cwd = std::env::current_dir().map_err(failed)?;
    sandbox::check_root(&cwd)?;
    let home = cwd.join("factory");
    if std::env::var_os("FACTORY_HOME").as_deref() != Some(home.as_os_str())
        || !cwd.file_name().is_some_and(|name| name.to_string_lossy().starts_with("org-up-"))
    {
        return Err(Failure::refused("org-up worker needs a fresh run directory; use org-up"));
    }
    std::fs::create_dir(&home).map_err(failed)?;
    let running = tokio::time::timeout(STARTUP, start(Home::new(home), cwd, &options))
        .await
        .map_err(|_| Failure::failed("org-up did not become ready"))??;
    println!("{}", running.ready);
    std::io::stdout().flush().map_err(failed)?;
    tokio::time::sleep(Duration::from_secs(options.secs)).await;
    running.relay.shutdown().await.map_err(failed)?;
    Ok(())
}

struct Running {
    ready: Value,
    relay: Server,
    _factory: Arc<Factory>,
    _member: Option<Arc<Factory>>,
}

async fn start(home: Home, cwd: PathBuf, options: &Options<'_>) -> Result<Running, Failure> {
    let (issuer, jwks, oidc) = oidc::fixture(options.redirect).await?;
    tokio::spawn(oidc);
    let lookup = StandIn::run(None).await;
    sandbox::check_port(lookup.url.port().ok_or_else(|| Failure::failed("lookup has no bound port"))?)?;
    let mut relay_config = ServerConfig::default();
    relay_config.relay = Some(RelayConfig::new(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))));
    let relay = Server::spawn(relay_config).await.map_err(failed)?;
    let relay_addr = relay.http_addr().ok_or_else(|| Failure::failed("relay has no bound address"))?;
    sandbox::check_port(relay_addr.port())?;
    let relay_url = format!("http://{relay_addr}/");
    let model_addr = listener().await?;
    let registry = model_registry(&home, &cwd, model_addr, ORG_REPLY)?;
    let link = listener().await?;
    let link_addr = link.local_addr().map_err(failed)?;
    let link_url = format!("http://{link_addr}{LINK_PATH}");
    settings(&home, NAME)?;
    let factory = Factory::open_with_loopback_tunnel_for_tests(home.clone(), Arc::new(registry)).await.map_err(failed)?;
    let endpoint = factoryd::remote::secret_key(&home).map_err(failed)?.public();
    let endpoint_key = Key(*endpoint.as_bytes());
    let endpoint_hex = endpoint_key.hex();
    let org = feed::found_for_tests(&factory).map_err(failed)?;
    factoryd::org::trust_issuer_for_tests(&factory, &issuer, &jwks);
    let place = Scope::Place(Place::Claktory(endpoint_key));
    let approval = match options.approval {
        "on" => "always",
        "after_first" => "after_first",
        _ => "never",
    };
    feed::publish(
        &factory,
        "admission",
        place.clone(),
        json!({
            "emails": [CTO, MEMBER], "google": {"client_ids": [oidc::CLIENT]},
            "devices": {"per_person": 2, "approval": approval},
        }),
    )
    .map_err(failed)?;
    let cto = Principal::org_person(CTO, org).map_err(failed)?.to_string();
    let member = Principal::org_person(MEMBER, org).map_err(failed)?.to_string();
    let here = format!("claktory:{endpoint_hex}");
    feed::publish(
        &factory,
        "grants",
        place,
        json!({"grants": [
            {"who": cto, "bundle": "admin", "place": here},
            {"who": cto, "permission": "use", "place": here},
            {"who": member, "permission": "enter", "place": here},
            {"who": member, "permission": "use", "place": here},
        ]}),
    )
    .map_err(failed)?;
    feed::publish(
        &factory,
        "directory",
        Scope::Everyone,
        json!({
            "name": NAME, "places": [{"id": endpoint_hex, "name": NAME, "role": "org"}],
            "link": link_url, "lookup": lookup.url, "relays": [relay_url],
        }),
    )
    .map_err(failed)?;
    wait_for_route(endpoint, &lookup.url, relay_url.parse().map_err(failed)?).await?;
    let answer = json!({
        "v": 1, "name": NAME, "domain": DOMAIN, "org": org.b64(), "enroll": endpoint_hex,
        "lookup": lookup.url, "relays": [relay_url],
        "google": {"apple": oidc::CLIENT, "android_web": oidc::CLIENT, "desktop": oidc::CLIENT},
    });
    let door_and_url = options.reach.then(|| (reach::ReachDoor::new(org), format!("http://{link_addr}{}", reach::PATH)));
    let advertised_door = door_and_url.clone();
    let mut router = Router::new().route(
        LINK_PATH,
        get(move |headers: HeaderMap| async move {
            if headers.get(header::ACCEPT).and_then(|accept| accept.to_str().ok()) != Some(MEDIA) {
                return StatusCode::NOT_ACCEPTABLE.into_response();
            }
            let mut answer = answer;
            if let Some((door, url)) = advertised_door {
                if door.advertised() {
                    answer["door"] = json!(url);
                    eprintln!("org-up: join door advertised");
                } else {
                    eprintln!("org-up: join door absent");
                }
            }
            ([(header::CONTENT_TYPE, MEDIA), (header::CACHE_CONTROL, "no-store")], answer.to_string()).into_response()
        }),
    );
    if let Some((door, _)) = &door_and_url {
        router = router.merge(door.clone().routes());
    }
    tokio::spawn(async move {
        let _ = axum::serve(link, router).await;
    });
    if let Some((_, url)) = door_and_url {
        factoryd::org::door::set_grant_for_tests(
            &factory,
            json!({
                "v": 1, "link": link_url, "relays": [relay_url], "lookup": lookup.url,
                "door": url, "claim": "qa-loopback-fixture-only",
            }),
        )
        .map_err(failed)?;
    }
    let mut ready = json!({"ok": true, "link": link_url, "issuer": issuer, "relay": relay_url, "lookup": lookup.url, "agent": AGENT});
    let member = if options.member {
        let SocketAddr::V4(relay_addr) = relay_addr else { return Err(Failure::failed("the fixture relay is not IPv4")) };
        let (member, key) = start_member(&cwd, org, endpoint_key, relay_addr).await?;
        ready["member"] = json!({"endpoint": key.hex(), "name": MEMBER_NAME, "agent": AGENT});
        Some(member)
    } else {
        None
    };
    Ok(Running { ready, relay, _factory: factory, _member: member })
}

async fn start_member(cwd: &Path, org: Key, publisher: Key, relay: std::net::SocketAddrV4) -> Result<(Arc<Factory>, Key), Failure> {
    let dir = cwd.join("member");
    std::fs::create_dir(&dir).map_err(failed)?;
    let home = Home::new(dir);
    settings(&home, MEMBER_NAME)?;
    let registry = model_registry(&home, home.root(), listener().await?, MEMBER_REPLY)?;
    let factory = Factory::open_with_loopback_tunnel_for_tests(home, Arc::new(registry)).await.map_err(failed)?;
    let endpoint = factoryd::remote::secret_key(factory.home()).map_err(failed)?.public();
    feed::join_via_loopback_relay_for_tests(&factory, org, publisher, relay).map_err(failed)?;
    loop {
        match factory.remote_bound_loopback_for_tests() {
            Some(true) => break,
            Some(false) => return Err(Failure::refused("the fixture member tunnel did not bind only loopback")),
            None => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    }
    Ok((factory, Key(*endpoint.as_bytes())))
}

async fn wait_for_route(target: EndpointId, lookup: &url::Url, relay: RelayUrl) -> Result<(), Failure> {
    let probe = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .relay_mode(RelayMode::Custom(relay.into()))
        .bind()
        .await
        .map_err(failed)?;
    let lookup = Lookup::Url { url: lookup.clone(), sign: true };
    claktory_lookup::apply(&probe, &lookup, claktory_lookup::Role::Resolve).map_err(failed)?;
    loop {
        let attempt = probe.connect(EndpointAddr::new(target), claktory_link::envelope::ALPN);
        if let Ok(Ok(connection)) = tokio::time::timeout(Duration::from_secs(2), attempt).await {
            connection.close(0u32.into(), b"ready");
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    probe.close().await;
    Ok(())
}

async fn listener() -> Result<TcpListener, Failure> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.map_err(failed)?;
    sandbox::check_port(listener.local_addr().map_err(failed)?.port())?;
    Ok(listener)
}

fn settings(home: &Home, name: &str) -> Result<(), Failure> {
    let mut config = Config { name: name.into(), default_model: model::MODEL.into(), default_effort: "off".into(), ..Config::default() };
    for agent in &mut config.agents {
        agent.model = model::MODEL.into();
        agent.effort = "off".into();
    }
    config.account.enabled = false;
    config.account.service = sandbox::NOWHERE.into();
    config.remote = Some(RemoteConfig { relays: vec![format!("{}/", sandbox::NOWHERE)], lookup: Lookup::None, ..Default::default() });
    config.org.enabled = true;
    let text = config.to_json(home.root()).map_err(failed)?;
    std::fs::write(home.config_path(), text).map_err(failed)
}

fn model_registry(home: &Home, cwd: &Path, listener: TcpListener, reply: &str) -> Result<Registry, Failure> {
    let base = format!("http://{}/api/v1", listener.local_addr().map_err(failed)?);
    let script = cwd.join("model.json");
    std::fs::write(&script, json!({"rules": [{"reply": reply}]}).to_string()).map_err(failed)?;
    tokio::spawn(model::serve_on(listener, script, cwd.join("model.jsonl"), None));
    let mut provider = openrouter::provider();
    provider.oauth = None;
    provider.check_key = None;
    provider.credit = None;
    let env = Arc::new(move |name: &str| match name {
        "OPENROUTER_API_KEY" => Some("qa-org-model".into()),
        "OPENROUTER_BASE_URL" => Some(base.clone()),
        _ => None,
    });
    Ok(Registry::with_providers(FileCredentialStore::new(home.auth_path()), env, vec![provider]))
}

fn failed(error: impl std::fmt::Display) -> Failure {
    Failure::failed(format!("org-up: {error}"))
}
