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

pub(crate) struct Claktory {
    pub(crate) addr: std::net::SocketAddr,
    pub(crate) factory: Arc<Factory>,
    pub(crate) here: Key,
    pub(crate) local: Code,
    pub(crate) client: Client,
}

pub(crate) async fn claktory() -> Claktory {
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
    Claktory { addr, factory, here: Key(*key.public().as_bytes()), local, client }
}

pub(crate) fn key_of(device: &Endpoint) -> Key {
    Key(*device.id().as_bytes())
}

pub(crate) fn person(email: &str, org: Key) -> String {
    Principal::org_person(email, org).expect("a person").to_string()
}

/// Says hello as an app of the organization's, with `pass`: the answer.
pub(crate) async fn hello(socket: &mut Socket, pass: &str) -> Option<Body> {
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

pub(crate) fn people(entries: serde_json::Value, revoked: &[&Endpoint]) -> serde_json::Value {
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

/// Sends `body` on `socket` as request `id`: the answer to it.
pub(crate) async fn ask(socket: &mut Socket, id: u64, body: client_message::Body) -> Option<Body> {
    use futures_util::SinkExt;
    use prost::Message as _;
    let message = ClientMessage { id, body: Some(body) };
    socket.send(tokio_tungstenite::tungstenite::Message::Binary(message.encode_to_vec().into())).await.expect("send");
    loop {
        let bytes = match tokio::time::timeout(Duration::from_secs(10), futures_util::StreamExt::next(socket)).await {
            Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Binary(bytes)))) => bytes,
            Ok(Some(Ok(_))) => continue,
            _ => return None,
        };
        let reply = v1::ServerMessage::decode(bytes.as_ref()).expect("a message");
        if reply.reply_to == id {
            return reply.body;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_members_owner_device_sends_nothing_of_the_boundary_set_without_a_named_grant() {
    let claktory = claktory().await;
    let org = feed::found_for_tests(&claktory.factory).expect("founded");
    let ana = new_device().await;
    let listed = people(json!([{"email": "ana@urcompany.com", "sub": "g-ana", "devices": [{"key": key_of(&ana).hex()}]}]), &[]);
    feed::publish(&claktory.factory, "people", Scope::Everyone, listed).expect("people");
    let here = Scope::Place(Place::Claktory(claktory.here));
    let place = format!("claktory:{}", claktory.here.hex());
    let admin = json!({"who": person("cto@urcompany.com", org), "bundle": "admin", "place": place});
    let owner = json!({"who": person("ana@urcompany.com", org), "bundle": "owner", "place": place});
    feed::publish(&claktory.factory, "grants", here, json!({"grants": [admin, owner]})).expect("grants");
    let pass = factoryd::org::pass_for_tests(&claktory.factory, key_of(&ana), "ana@urcompany.com", "g-ana", None);
    let connection = dial(&ana, &claktory.local, &claktory.local.addresses).await.expect("listed");
    let mut socket = open(&connection).await;
    assert!(matches!(hello(&mut socket, &pass).await, Some(Body::Welcome(_))));

    let no_grant = |answer: Option<Body>, case: &str| match answer {
        Some(Body::Error(error)) => assert_eq!(error.code(), ErrorCode::NoGrant, "{case}: {}", error.message),
        other => panic!("{case}: expected NoGrant, got {other:?}"),
    };
    no_grant(ask(&mut socket, 10, client_message::Body::CreatePairing(v1::CreatePairing::default())).await, "a pairing code");
    no_grant(
        ask(&mut socket, 11, client_message::Body::SetPipeForward(v1::SetPipeForward { project_id: "x".into(), ..Default::default() }))
            .await,
        "pipes, the boundary set, with owner's Pipes but no named grant",
    );
    no_grant(
        ask(&mut socket, 12, client_message::Body::SetAgentContained(v1::SetAgentContained { agent_id: "x".into(), contained: false }))
            .await,
        "turning containment off",
    );
    no_grant(ask(&mut socket, 13, client_message::Body::InstallUpdate(v1::InstallUpdate::default())).await, "updates");
    no_grant(ask(&mut socket, 14, client_message::Body::AccountSignIn(v1::AccountSignIn::default())).await, "an account sign-in");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revoked_device_that_tries_again_is_a_row_of_its_own_on_its_device_activity() {
    let claktory = claktory().await;
    let org = feed::found_for_tests(&claktory.factory).expect("founded");
    let (phone, laptop) = (new_device().await, new_device().await);
    let devices = |revoked: &[&Endpoint]| {
        people(
            json!([{"email": "ana@urcompany.com", "sub": "g-ana", "name": "Ana", "devices": [
                {"key": key_of(&phone).hex(), "name": "Phone"}, {"key": key_of(&laptop).hex(), "name": "Laptop"}]}]),
            revoked,
        )
    };
    feed::publish(&claktory.factory, "people", Scope::Everyone, devices(&[])).expect("people");
    let place = format!("claktory:{}", claktory.here.hex());
    let grants = json!({"grants": [
        {"who": person("cto@urcompany.com", org), "bundle": "admin", "place": place},
        {"who": person("ana@urcompany.com", org), "bundle": "owner", "place": place},
        {"who": person("ana@urcompany.com", org), "permission": "use", "place": place},
    ]});
    feed::publish(&claktory.factory, "grants", Scope::Place(Place::Claktory(claktory.here)), grants).expect("grants");
    let pass = |device: &Endpoint| factoryd::org::pass_for_tests(&claktory.factory, key_of(device), "ana@urcompany.com", "g-ana", None);

    let connection = dial(&phone, &claktory.local, &claktory.local.addresses).await.expect("listed");
    let mut socket = open(&connection).await;
    assert!(matches!(hello(&mut socket, &pass(&phone)).await, Some(Body::Welcome(_))));
    feed::publish(&claktory.factory, "people", Scope::Everyone, devices(&[&phone])).expect("people");
    assert_eq!(told(&mut socket).await, Some(ErrorCode::Unauthorized));
    assert!(dial(&phone, &claktory.local, &claktory.local.addresses).await.is_err(), "turned away at the gate");

    let connection = dial(&laptop, &claktory.local, &claktory.local.addresses).await.expect("listed");
    let mut socket = open(&connection).await;
    assert!(matches!(hello(&mut socket, &pass(&laptop)).await, Some(Body::Welcome(_))));
    let list = |device_id: String| client_message::Body::ListDeviceActivity(v1::ListDeviceActivity { device_id, ..Default::default() });
    let activity = |answer: Option<Body>| match answer {
        Some(Body::DeviceActivity(activity)) => activity,
        other => panic!("expected Device activity, got {other:?}"),
    };
    let devices = activity(ask(&mut socket, 10, list(String::new())).await).devices;
    let shown = devices.iter().find(|device| device.name == "Ana on Phone").expect("the phone, named with its person");
    for id in 11.. {
        let rows = activity(ask(&mut socket, id, list(shown.id.clone())).await).rows;
        if let Some(row) = rows.iter().find(|row| row.text == "Tried to connect after its organization revoked it") {
            assert_eq!(row.outcome(), v1::ActivityOutcome::NotAllowed);
            break;
        }
        assert!(id < 100, "no row for the revoked phone: {rows:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Held for Undo, a member's answer is checked again when it goes: its
/// device still listed under the same person, and the person still holding
/// the grant, so nothing taken away meanwhile acts after.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_members_held_answer_goes_only_while_its_device_and_grant_still_do() {
    let claktory = claktory().await;
    let org = feed::found_for_tests(&claktory.factory).expect("founded");
    let (phone, laptop) = (new_device().await, new_device().await);
    let listed = people(
        json!([{"email": "ana@urcompany.com", "sub": "g-ana", "name": "Ana", "devices": [
            {"key": key_of(&phone).hex(), "name": "Phone"}, {"key": key_of(&laptop).hex(), "name": "Laptop"}]}]),
        &[],
    );
    feed::publish(&claktory.factory, "people", Scope::Everyone, listed.clone()).expect("people");
    let here = Scope::Place(Place::Claktory(claktory.here));
    let place = format!("claktory:{}", claktory.here.hex());
    let admin = json!({"who": person("cto@urcompany.com", org), "bundle": "admin", "place": place});
    let owner = json!({"who": person("ana@urcompany.com", org), "bundle": "owner", "place": place});
    let pipes = json!({"who": person("ana@urcompany.com", org), "permission": "pipes", "place": place});
    let using = json!({"who": person("ana@urcompany.com", org), "permission": "use", "place": place});
    let granted = json!({"grants": [admin.clone(), owner.clone(), using.clone(), pipes]});
    feed::publish(&claktory.factory, "grants", here.clone(), granted.clone()).expect("grants");
    let pass = |device: &Endpoint| factoryd::org::pass_for_tests(&claktory.factory, key_of(device), "ana@urcompany.com", "g-ana", None);
    let reports = |pipe: &str| client_message::Body::DecidePipeReports(v1::DecidePipeReports { pipe_id: pipe.into(), send: false });
    let hold = client_message::Body::SetAnswerHold(v1::SetAnswerHold { hold_ms: 30_000 });
    let held = |answer: Option<Body>| match answer {
        Some(Body::AnswerHeld(held)) => held.id,
        other => panic!("not held: {other:?}"),
    };
    let failed = |id: &str| {
        factoryd::held::view_for_tests(&claktory.factory)
            .into_iter()
            .find(|shown| shown.id == id)
            .map(|shown| shown.error)
            .unwrap_or_default()
    };

    let connection = dial(&phone, &claktory.local, &claktory.local.addresses).await.expect("listed");
    let mut on_phone = open(&connection).await;
    assert!(matches!(hello(&mut on_phone, &pass(&phone)).await, Some(Body::Welcome(_))));
    assert!(matches!(ask(&mut on_phone, 10, hold.clone()).await, Some(Body::Ack(_))));

    // Still granted: it goes, as far as the pipe it names (there's none).
    let kept = held(ask(&mut on_phone, 11, reports("first")).await);
    factoryd::held::deliver_all_for_test(&claktory.factory).await;
    assert_eq!(failed(&kept), "That pipe is gone.", "delivered");

    // The grant taken away while it was held: it doesn't go.
    let ungranted = held(ask(&mut on_phone, 12, reports("second")).await);
    feed::publish(&claktory.factory, "grants", here.clone(), json!({"grants": [admin, owner, using]})).expect("grants");
    factoryd::held::deliver_all_for_test(&claktory.factory).await;
    assert_eq!(failed(&ungranted), "You don't have access to do this on this Claktory.");

    // The device revoked while it was held: it doesn't go either.
    feed::publish(&claktory.factory, "grants", here, granted).expect("grants");
    let connection = dial(&laptop, &claktory.local, &claktory.local.addresses).await.expect("listed");
    let mut on_laptop = open(&connection).await;
    assert!(matches!(hello(&mut on_laptop, &pass(&laptop)).await, Some(Body::Welcome(_))));
    assert!(matches!(ask(&mut on_laptop, 10, hold).await, Some(Body::Ack(_))));
    let revoked = held(ask(&mut on_laptop, 11, reports("third")).await);
    feed::publish(&claktory.factory, "people", Scope::Everyone, people(listed["people"].clone(), &[&laptop])).expect("people");
    factoryd::held::deliver_all_for_test(&claktory.factory).await;
    let error = failed(&revoked);
    assert!(error.contains("Sign in to your organization again"), "{error}");

    // Device activity says each wasn't allowed, and the first went.
    let list = |device_id: String| client_message::Body::ListDeviceActivity(v1::ListDeviceActivity { device_id, ..Default::default() });
    let activity = |answer: Option<Body>| match answer {
        Some(Body::DeviceActivity(activity)) => activity,
        other => panic!("expected Device activity, got {other:?}"),
    };
    let devices = activity(ask(&mut on_phone, 20, list(String::new())).await).devices;
    let outcomes = |name: &str, devices: &[v1::ActivityDevice]| {
        devices.iter().find(|device| device.name == name).unwrap_or_else(|| panic!("{name}: {devices:?}")).id.clone()
    };
    for (id, (name, expected)) in (21..).zip([
        ("Ana on Phone", vec![v1::ActivityOutcome::NotAllowed, v1::ActivityOutcome::Failed]),
        ("Ana on Laptop", vec![v1::ActivityOutcome::NotAllowed]),
    ]) {
        let device = outcomes(name, &devices);
        let rows = activity(ask(&mut on_phone, id, list(device)).await).rows;
        let mut seen: Vec<_> = rows.iter().filter(|row| row.text.starts_with("Held back reports")).map(|row| row.outcome()).collect();
        seen.sort_by_key(|outcome| *outcome as i32);
        let mut expected = expected;
        expected.sort_by_key(|outcome| *outcome as i32);
        assert_eq!(seen, expected, "{name}: {rows:?}");
    }
}

/// While its agents' commands aren't contained, a Claktory is out of its
/// organization: a device let in by another person's grant is closed and
/// turned away, told why, until they're contained again; its own person's
/// device stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_visitor_is_held_out_while_the_claktorys_commands_arent_contained_and_its_owner_stays() {
    let claktory = claktory().await;
    let org = feed::found_for_tests(&claktory.factory).expect("founded");
    let (ana, bo) = (new_device().await, new_device().await);
    let listed = people(
        json!([
            {"email": "ana@urcompany.com", "sub": "g-ana", "devices": [{"key": key_of(&ana).hex()}]},
            {"email": "bo@urcompany.com", "sub": "g-bo", "devices": [{"key": key_of(&bo).hex()}]}
        ]),
        &[],
    );
    feed::publish(&claktory.factory, "people", Scope::Everyone, listed).expect("people");
    let place = format!("claktory:{}", claktory.here.hex());
    let grants = json!({"grants": [
        {"who": person("cto@urcompany.com", org), "bundle": "admin", "place": place},
        {"who": person("ana@urcompany.com", org), "bundle": "owner", "place": place},
        {"who": person("bo@urcompany.com", org), "bundle": "visitor", "place": place},
    ]});
    feed::publish(&claktory.factory, "grants", Scope::Place(Place::Claktory(claktory.here)), grants).expect("grants");
    let pass = |device: &Endpoint, email: &str, sub: &str| factoryd::org::pass_for_tests(&claktory.factory, key_of(device), email, sub, None);
    let (ana_pass, bo_pass) = (pass(&ana, "ana@urcompany.com", "g-ana"), pass(&bo, "bo@urcompany.com", "g-bo"));
    let owners = dial(&ana, &claktory.local, &claktory.local.addresses).await.expect("listed");
    let mut owner = open(&owners).await;
    assert!(matches!(hello(&mut owner, &ana_pass).await, Some(Body::Welcome(_))));
    let visitors = dial(&bo, &claktory.local, &claktory.local.addresses).await.expect("listed");
    let mut visitor = open(&visitors).await;
    assert!(matches!(hello(&mut visitor, &bo_pass).await, Some(Body::Welcome(_))));

    factoryd::sandbox::contain_for_test(&claktory.factory, false);
    assert_eq!(told(&mut visitor).await, Some(ErrorCode::Unreachable), "the visitor is closed, told why");
    refused(knock(&claktory, &bo, &bo_pass).await, ErrorCode::Unreachable, "a visitor while it's out");
    let answered = ask(&mut owner, 20, client_message::Body::CreatePairing(v1::CreatePairing::default())).await;
    assert!(matches!(answered, Some(Body::Error(ref error)) if error.code() == ErrorCode::NoGrant), "the owner's device is still answered: {answered:?}");

    factoryd::sandbox::contain_for_test(&claktory.factory, true);
    assert!(matches!(knock(&claktory, &bo, &bo_pass).await, Some(Body::Welcome(_))), "the visitor isn't let in again");
}
