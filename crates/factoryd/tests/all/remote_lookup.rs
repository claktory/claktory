//! Where the tunnel publishes and looks up where it can be reached
//! (config.json `remote.lookup`): n0's, none, or a lookup of one's own that
//! each request is signed for. A Claktory in an organization is reached
//! only as its directory says: its relays and lookup, never n0's, nor
//! config.json's, nor claktory.com's relay token.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use claktory_lookup::stand_in::{Seen, StandIn};
use factory_protocol::v1::{self, client_message, lookup::Kind, server_message::Body};
use iroh::EndpointId;
use iroh::test_utils::{DnsPkarrServer, run_relay_server_with_access};

use crate::common::{Client, View, apply_request, start, temp_dir};

const WAIT: Duration = Duration::from_secs(10);
/// How long nothing has to arrive for it to count as never sent.
const QUIET: Duration = Duration::from_secs(3);

/// Each endpoint that connected to a relay, with the token it showed.
#[derive(Debug, Default)]
struct Heard(Mutex<Vec<(EndpointId, Option<String>)>>);

impl iroh_relay::server::AccessControl for Heard {
    async fn on_connect(&self, request: &iroh_relay::server::ClientRequest) -> iroh_relay::server::Access {
        self.0.lock().unwrap().push((request.endpoint_id(), request.auth_token()));
        iroh_relay::server::Access::Allow
    }
}

impl Heard {
    fn from(&self, endpoint: EndpointId) -> Vec<Option<String>> {
        self.0.lock().unwrap().iter().filter(|(who, _)| *who == endpoint).map(|(_, token)| token.clone()).collect()
    }
}

/// A relay on this machine, and who reached it.
async fn relay() -> (iroh::RelayUrl, Arc<Heard>, impl Sized) {
    let heard = Arc::new(Heard::default());
    let (_, url, server) = run_relay_server_with_access(false, heard.clone()).await.expect("a relay");
    (url, heard, server)
}

/// Claktory's tunnel with `relays` as its default ones and `n0` in place of
/// n0's lookup, as on the internet.
fn on_local_network(factory: &factoryd::Factory, relays: &[&iroh::RelayUrl], n0: &Arc<DnsPkarrServer>) {
    let n0 = n0.clone();
    factory.set_tunnel_network(relays.iter().map(ToString::to_string).collect(), move |builder| {
        builder.preset(n0.preset()).ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify())
    });
}

fn shown(view: &View) -> v1::RemoteAccess {
    view.workspace.remote.clone().expect("remote access")
}

fn kind(remote: &v1::RemoteAccess) -> Option<Kind> {
    remote.lookup.clone().and_then(|lookup| lookup.kind)
}

/// What `found` finds, once it does, within `WAIT`.
async fn until<T>(mut found: impl FnMut() -> Option<T>) -> T {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        if let Some(found) = found() {
            return found;
        }
        assert!(tokio::time::Instant::now() < deadline, "not in time");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn set_lookup(kind: Kind) -> client_message::Body {
    client_message::Body::SetRemoteAccess(v1::SetRemoteAccess { lookup: Some(v1::Lookup { kind: Some(kind) }), ..Default::default() })
}

/// A pairing code's `l=`.
fn lookup_of(code: &str) -> Option<String> {
    let url = url::Url::parse(&code.replace("factory://?", "factory://code/?")).expect("a code");
    url.query_pairs().find(|(name, _)| name == "l").map(|(_, value)| value.into_owned())
}

/// The tunnel's signed publish of its own record.
fn published_by(key: EndpointId) -> Seen {
    Seen { method: "PUT".into(), path: format!("/pkarr/{}", key.to_z32()), signer: Some(key) }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_claktory_set_to_no_lookup_publishes_nothing_and_moves_to_another_while_it_runs() {
    let (ours, _, _ours) = relay().await;
    let n0 = Arc::new(DnsPkarrServer::run().await.expect("n0's stand-in"));
    let own = StandIn::run(None).await;
    let dir = temp_dir();
    std::fs::create_dir_all(dir.join("home")).expect("home");
    std::fs::write(dir.join("home/config.json"), r#"{"remote": {"lookup": "none"}}"#).expect("config");
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(WAIT);
    on_local_network(&factory, &[&ours], &n0);
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };

    let pairing = client_message::Body::CreatePairing(v1::CreatePairing { name: "Phone".into(), host: String::new() });
    let Body::PairingCode(made) = apply_request(&mut client, &mut view, pairing).await else { panic!("a pairing code") };
    assert_eq!(lookup_of(&made.code).as_deref(), Some("none"), "a device looks nothing up either: {}", made.code);
    let backend = crate::remote::parse(&made.code).endpoint;
    view.follow(&mut client, |view| shown(view).relay_connected).await;
    assert_eq!(kind(&shown(&view)), Some(Kind::None(true)));
    assert!(n0.on_endpoint(&backend, QUIET).await.is_err(), "nothing published to n0's");

    // A lookup of one's own, signed: the tunnel publishes there, without
    // starting again, and still nothing to n0's.
    let url = v1::LookupUrl { url: own.url.to_string(), sign: true };
    apply_request(&mut client, &mut view, set_lookup(Kind::Url(url.clone()))).await;
    assert!(own.heard(&published_by(backend), WAIT).await, "signed by the tunnel's key: {:?}", own.seen());
    view.follow(&mut client, |view| kind(&shown(view)) == Some(Kind::Url(url.clone()))).await;
    let pairing = client_message::Body::CreatePairing(v1::CreatePairing { name: "Tablet".into(), host: String::new() });
    let Body::PairingCode(made) = apply_request(&mut client, &mut view, pairing).await else { panic!("a pairing code") };
    assert_eq!(lookup_of(&made.code), Some(url.url.clone()), "{}", made.code);
    assert!(n0.on_endpoint(&backend, QUIET).await.is_err(), "still nothing to n0's");

    // Back to n0's: published there, and codes read as before.
    apply_request(&mut client, &mut view, set_lookup(Kind::N0(true))).await;
    n0.on_endpoint(&backend, WAIT).await.expect("published to n0's");
    let config = std::fs::read_to_string(dir.join("home/config.json")).expect("config");
    assert!(!config.contains("lookup"), "n0's goes unsaid: {config}");

    // A lookup over plain http anywhere but this computer would name, in
    // clear, each endpoint it's asked about: refused, and nothing changes.
    for url in ["http://lookup.example/pkarr", "ftp://lookup.example/"] {
        let answer = client.request(set_lookup(Kind::Url(v1::LookupUrl { url: url.into(), sign: true }))).await;
        assert!(matches!(&answer.body, Body::Error(error) if error.message.contains("isn't an https URL")), "{url}: {:?}", answer.body);
    }
    let config = std::fs::read_to_string(dir.join("home/config.json")).expect("config");
    assert!(!config.contains("lookup.example"), "{config}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_claktory_in_an_organization_is_reached_only_as_its_directory_says() {
    use claktory_link::document::Scope;

    let (ours, claktorys_heard, _ours) = relay().await;
    let (n0s, n0s_heard, _n0s) = relay().await;
    let (configured, configured_heard, _configured) = relay().await;
    let (orgs, orgs_heard, _orgs) = relay().await;
    let n0 = Arc::new(DnsPkarrServer::run().await.expect("n0's stand-in"));
    let dir = temp_dir();
    std::fs::create_dir_all(dir.join("home")).expect("home");
    // config.json's relays and lookup, which an agent could have written,
    // count for nothing here.
    let config = serde_json::json!({"org": {"enabled": true}, "remote": {"relays": [configured.to_string()], "lookup": "n0"}});
    std::fs::write(dir.join("home/config.json"), config.to_string()).expect("config");
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(WAIT);
    factory.set_tunnel_relay_grace(Duration::from_millis(200));
    on_local_network(&factory, &[&ours], &n0);
    factory.set_tunnel_public_relays(vec![n0s.to_string()]);
    let backend: EndpointId = factoryd::remote::secret_key(factory.home()).expect("key").public();
    let own = StandIn::run(Some(vec![backend])).await;

    // An app connected, so the tunnel is looked at every second; before
    // it joins, since with no grant a Hello afterwards gets no Workspace.
    let (mut client, _, _) = Client::connect(addr).await;
    factoryd::feed::found_for_tests(&factory).expect("founded");
    let directory = serde_json::json!({"places": [], "relays": [orgs.to_string()], "lookup": own.url.to_string()});
    factoryd::feed::publish(&factory, "directory", Scope::Everyone, directory).expect("published");
    // The tunnel homes on the organization's relay and publishes there.
    until(|| (!orgs_heard.from(backend).is_empty()).then_some(())).await;
    assert!(own.heard(&published_by(backend), WAIT).await, "the organization's lookup, signed: {:?}", own.seen());
    // No one is shown an organization's Claktory's remote access: what it
    // would show.
    let remote = factory.remote_access_for_test();
    assert_eq!(kind(&remote), Some(Kind::Url(v1::LookupUrl { url: own.url.to_string(), sign: true })));

    assert!(n0.on_endpoint(&backend, QUIET).await.is_err(), "never published to n0's");
    assert!(orgs_heard.from(backend).iter().all(Option::is_none), "no relay token to the organization's relays");
    for (relay, heard) in [("Claktory's", &claktorys_heard), ("n0's", &n0s_heard), ("config.json's", &configured_heard)] {
        assert!(heard.from(backend).is_empty(), "never dialed {relay} relay");
    }

    // Its lookup is the organization's to set.
    let answer = client.request(set_lookup(Kind::N0(true))).await;
    assert!(matches!(&answer.body, Body::Error(_)), "{:?}", answer.body);

    // A directory without a lookup: none at all, never n0's.
    let directory = serde_json::json!({"places": [], "relays": [orgs.to_string()]});
    factoryd::feed::publish(&factory, "directory", Scope::Everyone, directory).expect("published");
    until(|| (kind(&factory.remote_access_for_test()) == Some(Kind::None(true))).then_some(())).await;
    assert!(n0.on_endpoint(&backend, QUIET).await.is_err(), "still never published to n0's");
}
