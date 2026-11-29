//! A person's devices on their organization's Claktories: let in because
//! the organization lists them, with the pass it gave them, never because
//! someone paired them there; turned away as soon as that stops being so.

use std::sync::Arc;
use std::time::Duration;

use claktory_link::credentials::DevicePass;
use claktory_link::document::Scope;
use claktory_link::{Key, Place, Principal};
use ed25519_dalek::SigningKey;
use factory_protocol::PROTOCOL_VERSION;
use factory_protocol::v1::{self, ClientMessage, ErrorCode, client_message, server_message::Body};
use factoryd::Factory;
use factoryd::config::Config;
use factoryd::feed;
use iroh::Endpoint;
use serde_json::json;

use crate::common::{Client, View, apply_request, start, temp_dir};

use crate::remote::{Code, Socket, dial, local_pairing, new_device, next, open, parse};

struct Claktory {
    factory: Arc<Factory>,
    here: Key,
    local: Code,
    client: Client,
}

async fn claktory() -> Claktory {
    let dir = temp_dir();
    let mut config = Config::default();
    config.org.enabled = true;
    std::fs::create_dir_all(dir.join("home")).expect("home");
    std::fs::write(dir.join("home/config.json"), config.to_json(&dir.join("home")).expect("json")).expect("config");
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let relays = v1::SetRemoteAccess { relays: vec!["http://127.0.0.1:9/".into()], set_relays: true, ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::SetRemoteAccess(relays)).await;
    let key = factoryd::remote::secret_key(factory.home()).expect("key");
    let local = parse(&local_pairing(&dir).await);
    Claktory { factory, here: Key(*key.public().as_bytes()), local, client }
}

fn key_of(device: &Endpoint) -> Key {
    Key(*device.id().as_bytes())
}

fn person(email: &str, org: Key) -> String {
    Principal::org_person(email, org).expect("a person").to_string()
}

/// Says hello as an app of the organization's, with `pass`: the answer.
async fn hello(socket: &mut Socket, pass: &str) -> Option<Body> {
    use futures_util::SinkExt;
    use prost::Message as _;
    let hello = v1::Hello {
        protocol_version: PROTOCOL_VERSION,
        client_version: "test".into(),
        device_kind: v1::DeviceKind::Phone.into(),
        platform: "ios".into(),
        org_pass: pass.into(),
        ..Default::default()
    };
    let message = ClientMessage { id: 1, body: Some(client_message::Body::Hello(hello)) };
    socket.send(tokio_tungstenite::tungstenite::Message::Binary(message.encode_to_vec().into())).await.expect("send");
    next(socket).await
}

/// Dials `claktory` as `device` and says hello with `pass`: the answer.
async fn knock(claktory: &Claktory, device: &Endpoint, pass: &str) -> Option<Body> {
    let connection = dial(device, &claktory.local, &claktory.local.addresses).await.expect("the gate lets it in");
    let mut socket = open(&connection).await;
    hello(&mut socket, pass).await
}

fn refused(answer: Option<Body>, code: ErrorCode, case: &str) {
    match answer {
        Some(Body::Error(error)) => assert_eq!(error.code(), code, "{case}: {}", error.message),
        other => panic!("{case}: expected a refusal, got {other:?}"),
    }
}

/// Reads until the connection closes: the refusal it was told, if any.
async fn told(socket: &mut Socket) -> Option<ErrorCode> {
    let mut told = None;
    while let Some(body) = next(socket).await {
        if let Body::Error(error) = body {
            told = Some(error.code());
        }
    }
    told
}

fn people(entries: serde_json::Value, revoked: &[&Endpoint]) -> serde_json::Value {
    json!({"people": entries, "revoked_devices": revoked.iter().map(|device| key_of(device).hex()).collect::<Vec<_>>()})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_devices_the_organization_lists_come_in_each_with_its_own_pass_and_its_persons_grants() {
    let mut claktory = claktory().await;
    // A device paired while this Claktory was personal, connected.
    let home = claktory.factory.home().clone();
    let (token, _) = factoryd::remote::pair(&home, "Old phone").expect("paired");
    let paired = new_device().await;
    let old = dial(&paired, &claktory.local, &claktory.local.addresses).await.expect("let in");
    let mut old_socket = open(&old).await;
    assert!(matches!(crate::remote::hello(&mut old_socket, &token).await, Body::PairingPending(_)));
    factoryd::remote::approve(&home, "Old phone").expect("allowed");
    assert!(matches!(next(&mut old_socket).await, Some(Body::Welcome(_))));

    let org = feed::found_for_tests(&claktory.factory).expect("founded");
    let (ana, bea, stranger) = (new_device().await, new_device().await, new_device().await);
    let listed = people(
        json!([
            {"email": "ana@urcompany.com", "sub": "g-ana", "name": "Ana", "devices": [{"key": key_of(&ana).hex(), "name": "iPhone"}]},
            {"email": "bea@urcompany.com", "sub": "g-bea", "devices": [{"key": key_of(&bea).hex()}]}
        ]),
        &[],
    );
    feed::publish(&claktory.factory, "people", Scope::Everyone, listed).expect("people");
    let place = format!("claktory:{}", claktory.here.hex());
    let grants = json!({"grants": [
        {"who": person("cto@urcompany.com", org), "bundle": "admin", "place": place},
        {"who": person("ana@urcompany.com", org), "bundle": "owner", "place": place},
    ]});
    feed::publish(&claktory.factory, "grants", Scope::Place(Place::Claktory(claktory.here)), grants).expect("grants");

    // Pinned, the device paired before is closed, and turned away at the gate.
    assert_eq!(told(&mut old_socket).await, Some(ErrorCode::Unauthorized), "the paired device is closed, told why");
    assert!(dial(&paired, &claktory.local, &claktory.local.addresses).await.is_err(), "a paired device isn't let past the gate");
    assert!(dial(&stranger, &claktory.local, &claktory.local.addresses).await.is_err(), "nor a key no one lists");

    // No code can be made, nor a device added, from this computer's own app.
    let made = claktory.client.request(client_message::Body::CreatePairing(v1::CreatePairing::default())).await;
    assert!(matches!(&made.body, Body::Error(error) if error.code() == ErrorCode::NoGrant), "{:?}", made.body);

    let pass =
        |device: &Endpoint, email: &str, sub: &str| factoryd::org::pass_for_tests(&claktory.factory, key_of(device), email, sub, None);
    refused(knock(&claktory, &ana, "").await, ErrorCode::Unauthorized, "no pass");
    refused(knock(&claktory, &ana, &pass(&bea, "bea@urcompany.com", "g-bea")).await, ErrorCode::Unauthorized, "another device's pass");
    refused(knock(&claktory, &ana, &pass(&ana, "ana@urcompany.com", "g-other")).await, ErrorCode::Unauthorized, "another Google account");
    refused(knock(&claktory, &ana, &pass(&ana, "bea@urcompany.com", "g-bea")).await, ErrorCode::Unauthorized, "listed under someone else");
    let elsewhere = SigningKey::from_bytes(&[7; 32]);
    let foreign = DevicePass {
        v: 1,
        org: claktory_link::signed::public(&elsewhere).b64(),
        device: key_of(&ana).hex(),
        person: "ana@urcompany.com".into(),
        sub: "g-ana".into(),
        iat: 0,
        exp: None,
        serial: 1,
    }
    .issue(&elsewhere);
    refused(knock(&claktory, &ana, &foreign).await, ErrorCode::Unauthorized, "another organization's pass");
    refused(knock(&claktory, &bea, &pass(&bea, "bea@urcompany.com", "g-bea")).await, ErrorCode::NoGrant, "a person with no grant here");

    // Ana's phone, with its own pass: in, as Ana.
    let connection = dial(&ana, &claktory.local, &claktory.local.addresses).await.expect("listed");
    let mut socket = open(&connection).await;
    assert!(matches!(hello(&mut socket, &pass(&ana, "ana@urcompany.com", "g-ana")).await, Some(Body::Welcome(_))));
    assert!(matches!(next(&mut socket).await, Some(Body::Workspace(_))));

    // Revoked: its connection closes at once, telling it why.
    let revoked = people(json!([{"email": "ana@urcompany.com", "sub": "g-ana", "devices": [{"key": key_of(&ana).hex()}]}]), &[&ana]);
    feed::publish(&claktory.factory, "people", Scope::Everyone, revoked).expect("people");
    assert_eq!(told(&mut socket).await, Some(ErrorCode::Unauthorized), "closed, told why");
    assert!(dial(&ana, &claktory.local, &claktory.local.addresses).await.is_err(), "a revoked device isn't let past the gate");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_person_who_loses_their_grant_is_closed_and_a_pass_that_runs_out_ends_its_connection() {
    let claktory = claktory().await;
    let org = feed::found_for_tests(&claktory.factory).expect("founded");
    let ana = new_device().await;
    let listed = people(json!([{"email": "ana@urcompany.com", "sub": "g-ana", "devices": [{"key": key_of(&ana).hex()}]}]), &[]);
    feed::publish(&claktory.factory, "people", Scope::Everyone, listed).expect("people");
    let here = Scope::Place(Place::Claktory(claktory.here));
    let place = format!("claktory:{}", claktory.here.hex());
    let admin = json!({"who": person("cto@urcompany.com", org), "bundle": "admin", "place": place});
    let owner = json!({"who": person("ana@urcompany.com", org), "bundle": "owner", "place": place});
    feed::publish(&claktory.factory, "grants", here.clone(), json!({"grants": [admin, owner]})).expect("grants");

    let pass = factoryd::org::pass_for_tests(&claktory.factory, key_of(&ana), "ana@urcompany.com", "g-ana", None);
    let connection = dial(&ana, &claktory.local, &claktory.local.addresses).await.expect("listed");
    let mut socket = open(&connection).await;
    assert!(matches!(hello(&mut socket, &pass).await, Some(Body::Welcome(_))));
    feed::publish(&claktory.factory, "grants", here.clone(), json!({"grants": [admin.clone()]})).expect("grants");
    assert_eq!(told(&mut socket).await, Some(ErrorCode::NoGrant), "told why, then closed");

    // A pass that stops working in two seconds (its end, and the clocks'
    // skew allowed): in, then out when it does.
    feed::publish(&claktory.factory, "grants", here, json!({"grants": [admin, owner]})).expect("grants");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let ends = now - claktory_link::credentials::SKEW + 2;
    let short = factoryd::org::pass_for_tests(&claktory.factory, key_of(&ana), "ana@urcompany.com", "g-ana", Some(ends));
    let connection = dial(&ana, &claktory.local, &claktory.local.addresses).await.expect("listed");
    let mut socket = open(&connection).await;
    let started = std::time::Instant::now();
    assert!(matches!(hello(&mut socket, &short).await, Some(Body::Welcome(_))));
    assert_eq!(told(&mut socket).await, Some(ErrorCode::Unauthorized), "told why, then closed");
    assert!(started.elapsed() >= Duration::from_secs(1), "not before it ran out");
}
