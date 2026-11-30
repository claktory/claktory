//! What a connection is sent follows its person's grants on a Claktory in
//! an organization: its Workspace, what comes unasked and the pushes its
//! device gets, cut again the moment the grants change. A personal
//! Claktory's owner is sent exactly what they were before grants.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use claktory_link::document::Scope;
use claktory_link::{Place, Principal};
use factory_protocol::v1::{self, ClientMessage, ServerMessage, client_message, server_message::Body};
use factoryd::feed;
use futures_util::{SinkExt, StreamExt};
use iroh::Endpoint;
use iroh::endpoint::Connection;
use prost::Message as _;
use serde_json::json;
use tokio_tungstenite::tungstenite::Message;

use crate::common::{Client, create_agent, create_project, send_message, start, temp_dir};
use crate::members::{Claktory, claktory, hello, key_of, people, person};
use crate::remote::{Socket, dial, dial_offering, forward_to, new_device, open};

/// A Claktory in an organization (its own org Claktory), its owner the
/// organization's `owner`, with Ana and Bea listed, each with a device,
/// and a project "Site" with an agent, Mike.
pub(crate) struct Org {
    pub(crate) claktory: Claktory,
    org: claktory_link::Key,
    pub(crate) ana: Endpoint,
    pub(crate) bea: Endpoint,
}

pub(crate) async fn org() -> Org {
    let claktory = claktory().await;
    let org = feed::found_for_tests(&claktory.factory).expect("founded");
    let (ana, bea) = (new_device().await, new_device().await);
    let listed = people(
        json!([
            {"email": "ana@urcompany.com", "sub": "g-ana", "devices": [{"key": key_of(&ana).hex(), "name": "iPhone"}]},
            {"email": "bea@urcompany.com", "sub": "g-bea", "devices": [{"key": key_of(&bea).hex(), "name": "iPad"}]}
        ]),
        &[],
    );
    feed::publish(&claktory.factory, "people", Scope::Everyone, listed).expect("people");
    let mut org = Org { claktory, org, ana, bea };
    org.grant(&[("ana", json!({"bundle": "visitor"})), ("bea", json!({"bundle": "visitor"}))]);
    let dir = temp_dir();
    org.claktory.client.ok(create_project("Site", &dir.join("site"))).await;
    org.claktory.client.ok(create_agent("site", "Mike", "")).await;
    org
}

impl Org {
    /// The grants on this Claktory: its admin's and its owner's (with the
    /// custody pointing pushes at a test relay needs), and for each of
    /// `people` (by first name) what it gives.
    pub(crate) fn grant(&self, people: &[(&str, serde_json::Value)]) {
        let place = format!("claktory:{}", self.claktory.here.hex());
        let mut grants = vec![
            json!({"who": person("cto@urcompany.com", self.org), "bundle": "admin", "place": place}),
            json!({"who": Principal::owner_of(self.claktory.here).to_string(), "bundle": "owner", "place": place}),
            json!({"who": Principal::owner_of(self.claktory.here).to_string(), "permission": "custody", "place": place}),
        ];
        for (name, what) in people {
            let mut grant = what.clone();
            grant["who"] = json!(person(&format!("{name}@urcompany.com"), self.org));
            grant["place"] = json!(place);
            grants.push(grant);
        }
        let scope = Scope::Place(Place::Claktory(self.claktory.here));
        feed::publish(&self.claktory.factory, "grants", scope, json!({"grants": grants})).expect("grants");
    }

    /// `device`, `name`'s, connected with its pass: its connection, which
    /// lives as long as it's held, its socket and the Workspace it's sent
    /// first.
    pub(crate) async fn connect(&self, device: &Endpoint, name: &str) -> (Connection, Socket, v1::Workspace) {
        let email = format!("{name}@urcompany.com");
        let pass = factoryd::org::pass_for_tests(&self.claktory.factory, key_of(device), &email, &format!("g-{name}"), None);
        let connection = dial(device, &self.claktory.local, &self.claktory.local.addresses).await.expect("listed");
        let mut socket = open(&connection).await;
        assert!(matches!(hello(&mut socket, &pass).await, Some(Body::Welcome(_))));
        let workspace = loop {
            match heard(&mut socket, Duration::from_secs(10)).await.expect("a Workspace") {
                Body::Workspace(workspace) => break *workspace,
                _ => continue,
            }
        };
        (connection, socket, workspace)
    }
}

/// The next message on `socket`, if one comes within `wait`; None once it
/// closed too.
async fn heard(socket: &mut Socket, wait: Duration) -> Option<Body> {
    loop {
        match tokio::time::timeout(wait, socket.next()).await {
            Ok(Some(Ok(Message::Binary(bytes)))) => return ServerMessage::decode(bytes).expect("decode").body,
            Ok(Some(Ok(Message::Close(_)) | Err(_)) | None) | Err(_) => return None,
            Ok(Some(Ok(_))) => {}
        }
    }
}

/// Everything `socket` is sent until it's quiet for `quiet`.
async fn until_quiet(socket: &mut Socket, quiet: Duration) -> Vec<Body> {
    let mut bodies = Vec::new();
    while let Some(body) = heard(socket, quiet).await {
        bodies.push(body);
    }
    bodies
}

async fn ask(socket: &mut Socket, id: u64, body: client_message::Body) {
    let message = ClientMessage { id, body: Some(body) };
    socket.send(Message::Binary(message.encode_to_vec().into())).await.expect("send");
}

/// What only someone who may use the Claktory is sent: its agents'
/// conversations.
fn of_agents(body: &Body) -> bool {
    matches!(body, Body::Entry(_) | Body::Delta(_) | Body::Transcript(_) | Body::QueuedMessages(_))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_enter_only_member_gets_in_and_sees_where_it_is_but_nothing_of_anyones_agents() {
    let mut org = org().await;
    org.grant(&[("ana", json!({"permission": "enter"})), ("bea", json!({"bundle": "visitor"}))]);

    let (_held, mut ana, seen) = org.connect(&org.ana, "ana").await;
    assert!(seen.agents.is_empty() && seen.projects.is_empty() && seen.chats.is_empty(), "{seen:?}");
    assert!(!seen.version.is_empty(), "what it's connected to");
    assert!(seen.settings.as_ref().is_some_and(|settings| !settings.name.is_empty() && settings.user_name.is_empty()));
    assert!(seen.remote.is_none() && seen.vault.is_none() && seen.account.is_none() && !seen.apps_available);

    let (_bea_held, mut bea, seen) = org.connect(&org.bea, "bea").await;
    assert!(seen.agents.iter().any(|agent| agent.id == "mike"), "a visitor sees the agents");
    assert!(seen.remote.is_none(), "the devices are the organization's");

    org.claktory.client.ok(send_message("mike", "Hello")).await;
    let to_bea = until_quiet(&mut bea, Duration::from_secs(2)).await;
    assert!(to_bea.iter().any(of_agents), "the visitor follows the conversation");
    let to_ana = until_quiet(&mut ana, Duration::from_secs(1)).await;
    assert!(!to_ana.iter().any(of_agents), "{to_ana:?}");
    assert!(to_ana.iter().all(|body| !matches!(body, Body::Workspace(workspace) if !workspace.agents.is_empty())));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn narrowing_a_member_cuts_what_it_sees_at_once_and_widening_it_shows_it_again() {
    let mut org = org().await;
    let (_held, mut ana, seen) = org.connect(&org.ana, "ana").await;
    assert!(seen.agents.iter().any(|agent| agent.id == "mike"));

    // Mike is working when Ana's grant narrows to the message app.
    org.claktory.client.ok(send_message("mike", "Write a long answer")).await;
    org.grant(&[("ana", json!({"bundle": "message_app_only"})), ("bea", json!({"bundle": "visitor"}))]);
    let mut after = None;
    while let Some(body) = heard(&mut ana, Duration::from_secs(10)).await {
        if let Body::Workspace(workspace) = &body
            && workspace.agents.is_empty()
        {
            after = Some(until_quiet(&mut ana, Duration::from_secs(2)).await);
            break;
        }
    }
    let after = after.expect("the Workspace cut again, the connection kept");
    assert!(!after.iter().any(of_agents), "nothing of Mike's after the cut: {after:?}");
    org.claktory.client.ok(send_message("mike", "Again")).await;
    assert!(!until_quiet(&mut ana, Duration::from_secs(1)).await.iter().any(of_agents));

    // Connecting again, it's sent no agents either.
    let (_again, _again_socket, seen) = org.connect(&org.ana, "ana").await;
    assert!(seen.agents.is_empty());

    // Widened back, the same connection sees them again.
    org.grant(&[("ana", json!({"bundle": "visitor"})), ("bea", json!({"bundle": "visitor"}))]);
    loop {
        match heard(&mut ana, Duration::from_secs(10)).await.expect("a Workspace with the agents") {
            Body::Workspace(workspace) if !workspace.agents.is_empty() => break,
            _ => continue,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn on_a_claktory_in_an_organization_every_permission_named_still_shows_no_devices() {
    let org = org().await;
    let every = ["enter", "use", "providers", "pipes", "updates", "custody", "member_app.read", "member_app.write", "message_app", "app.call"];
    let named: Vec<(&str, serde_json::Value)> = every.iter().map(|permission| ("ana", json!({"permission": permission}))).collect();
    org.grant(&named);
    let (_held, _ana, seen) = org.connect(&org.ana, "ana").await;
    assert!(seen.agents.iter().any(|agent| agent.id == "mike"), "use");
    assert!(seen.account.is_some() && seen.keep_awake.is_some(), "custody");
    assert!(seen.remote.is_none(), "the organization's devices, whatever is granted");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_members_device_is_pushed_only_what_its_grants_would_send_it() {
    let relay = crate::notify::relay().await;
    let mut org = org().await;
    org.claktory.client.ok(crate::notify::settings(|settings| settings.relay = relay.url.clone())).await;
    let (_held, mut ana, _) = org.connect(&org.ana, "ana").await;
    let key = [42u8; 32];
    let handle = URL_SAFE_NO_PAD.encode([9u8; 32]);
    let register = v1::RegisterNotifications {
        handle: handle.clone(),
        key: key.to_vec(),
        platform: v1::PushPlatform::Apns.into(),
        ..Default::default()
    };
    ask(&mut ana, 2, client_message::Body::RegisterNotifications(register)).await;
    let device = format!("org-{}", key_of(&org.ana).hex());
    for _ in 0..200 {
        if factoryd::notify::registered_for_test(&org.claktory.factory, &device) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(factoryd::notify::registered_for_test(&org.claktory.factory, &device), "a visitor's device registers");

    // A visitor gets both: a notification, and an alert when the disk fails.
    org.claktory.client.ok(client_message::Body::SendTestNotification(v1::SendTestNotification {})).await;
    assert_eq!(relay.next(1).await["handle"], handle.as_str());
    assert_eq!(factoryd::disk::tell(&org.claktory.factory, factoryd::disk::Fault::ReadOnly), 1);
    relay.next(2).await;

    // Narrowed to getting in, neither.
    org.grant(&[("ana", json!({"permission": "enter"})), ("bea", json!({"bundle": "visitor"}))]);
    org.claktory.client.ok(client_message::Body::SendTestNotification(v1::SendTestNotification {})).await;
    assert_eq!(factoryd::disk::tell(&org.claktory.factory, factoryd::disk::Fault::ReadOnly), 0);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(relay.pushes.lock().expect("lock").len(), 2, "nothing more to Ana's device");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn someone_who_isnt_sent_notifications_doesnt_hold_back_the_owners() {
    let relay = crate::notify::relay().await;
    let mut org = org().await;
    org.grant(&[("ana", json!({"permission": "enter"})), ("bea", json!({"bundle": "visitor"}))]);
    let client = &mut org.claktory.client;
    client.ok(crate::notify::settings(|settings| settings.relay = relay.url.clone())).await;
    let key = [7u8; 32];
    let handle = URL_SAFE_NO_PAD.encode([3u8; 32]);
    let register = v1::RegisterNotifications {
        handle: handle.clone(),
        key: key.to_vec(),
        platform: v1::PushPlatform::Apns.into(),
        ..Default::default()
    };
    client.ok(client_message::Body::RegisterNotifications(register)).await;

    // Ana, who may only get in, has her app in front.
    let (_held, mut ana, _) = org.connect(&org.ana, "ana").await;
    ask(&mut ana, 2, crate::notify::set_active(true)).await;
    until_quiet(&mut ana, Duration::from_millis(500)).await;

    let alert = json!({"title": "Down", "text": "500s since 10:02."});
    org.claktory.factory.send_message("mike", &format!("call notify_person {alert}"), None, "", &[]).expect("sent");
    let push = relay.next(1).await;
    assert_eq!(push["handle"], handle.as_str(), "the owner's device is pushed to");
}

#[tokio::test]
async fn a_personal_claktorys_owner_is_sent_the_same_with_organizations_on_and_off() {
    let dir = temp_dir();
    std::fs::create_dir_all(dir.join("home")).expect("home");
    let (addr, factory) = start(&dir).await;
    let (mut client, _, _) = Client::connect(addr).await;
    client.ok(create_project("Site", &dir.join("site"))).await;
    client.ok(create_agent("site", "Mike", "")).await;
    let (_, off, _) = Client::connect(addr).await;

    let path = dir.join("home/config.json");
    let mut config: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).expect("config")).expect("JSON");
    config["org"] = json!({"enabled": true});
    std::fs::write(&path, serde_json::to_vec_pretty(&config).expect("JSON")).expect("organizations on");
    for _ in 0..200 {
        if feed::enabled_for_tests(&factory) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(feed::enabled_for_tests(&factory), "the setting was read again");
    let (mut on_client, on, _) = Client::connect(addr).await;
    assert_eq!(off.encode_to_vec(), on.encode_to_vec());

    // What moved to custody and updates is still the owner's.
    let requests = [
        client_message::Body::UpdateSettings(v1::UpdateSettings { name: Some("Studio".into()), ram_percent: Some(80), ..Default::default() }),
        client_message::Body::SetKeepAwake(v1::SetKeepAwake::default()),
        client_message::Body::SetDiagnostics(v1::SetDiagnostics::default()),
        client_message::Body::CheckProtectedPlaces(v1::CheckProtectedPlaces::default()),
        client_message::Body::CheckForUpdates(v1::CheckForUpdates::default()),
        client_message::Body::ScreenOpened(v1::ScreenOpened::default()),
        client_message::Body::RegisterNotifications(v1::RegisterNotifications::default()),
    ];
    for request in requests {
        let reply = on_client.request(request.clone()).await;
        assert!(
            !matches!(&reply.body, Body::Error(error) if error.code == v1::ErrorCode::NoGrant as i32),
            "{request:?} was refused: {:?}",
            reply.body
        );
    }
}

#[cfg_attr(windows, ignore = "its device reaches this machine directly, and on Windows remote access goes through the relays only")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_forwards_to_this_machines_localhost_only_while_it_may_use_the_claktory() {
    let mut org = org().await;
    let waiting = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = waiting.local_addr().expect("addr").port();
    tokio::spawn(async move { while waiting.accept().await.is_ok() {} });
    let (_held, _ana, _) = org.connect(&org.ana, "ana").await;
    let local = &org.claktory.local;
    let forwards = dial_offering(&org.ana, local, &local.addresses, &[factoryd::remote::ALPN_FORWARD]).await.expect("let in");
    let (answer, ..) = forward_to(&forwards, port).await;
    assert_eq!(answer, "ok", "a visitor may");

    org.grant(&[("ana", json!({"bundle": "message_app_only"})), ("bea", json!({"bundle": "visitor"}))]);
    let (answer, ..) = forward_to(&forwards, port).await;
    assert!(answer.starts_with("no ") && answer.contains("access to this Claktory"), "{answer}");

    // Both are in Ana's phone's Device activity, with the port.
    let device = format!("org-{}", key_of(&org.ana).hex());
    let listed = org
        .claktory
        .client
        .request(client_message::Body::ListDeviceActivity(v1::ListDeviceActivity { device_id: device.clone(), ..Default::default() }))
        .await;
    let Body::DeviceActivity(activity) = listed.body else { panic!("{:?}", listed.body) };
    let rows: Vec<(String, v1::ActivityOutcome)> = activity
        .rows
        .iter()
        .filter(|row| row.text.contains(&format!("port {port}")))
        .map(|row| (row.device_name.clone(), row.outcome()))
        .collect();
    let ana = "ana@urcompany.com on iPhone".to_owned();
    assert!(rows.contains(&(ana.clone(), v1::ActivityOutcome::Done)), "{rows:?}");
    assert!(rows.contains(&(ana, v1::ActivityOutcome::NotAllowed)), "{rows:?}");
}

/// Every frame `socket` is sent until it's quiet for `quiet`, as bytes.
async fn raw_until_quiet(socket: &mut Socket, quiet: Duration) -> Vec<bytes::Bytes> {
    let mut frames = Vec::new();
    while let Ok(Some(Ok(message))) = tokio::time::timeout(quiet, socket.next()).await {
        if let Message::Binary(bytes) = message {
            frames.push(bytes);
        }
    }
    frames
}

fn holds(frame: &[u8], needle: &[u8]) -> bool {
    frame.windows(needle.len()).any(|window| window == needle)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_enter_only_member_naming_a_conversation_is_sent_none_of_it_and_is_refused_what_needs_use() {
    let mut org = org().await;
    org.grant(&[("ana", json!({"permission": "enter"})), ("bea", json!({"bundle": "visitor"}))]);
    org.claktory.client.ok(send_message("mike", "The vault phrase is zebra-quartz-17")).await;

    // Ana's app says it holds Mike's conversation and takes patches.
    let pass = factoryd::org::pass_for_tests(&org.claktory.factory, key_of(&org.ana), "ana@urcompany.com", "g-ana", None);
    let connection = dial(&org.ana, &org.claktory.local, &org.claktory.local.addresses).await.expect("listed");
    let mut socket = open(&connection).await;
    let hello = v1::Hello {
        protocol_version: factory_protocol::PROTOCOL_VERSION,
        client_version: "test".into(),
        device_kind: v1::DeviceKind::Phone.into(),
        platform: "ios".into(),
        org_pass: pass,
        workspace_patches: true,
        transcript_agent_id: "mike".into(),
        transcript_revision: "1".into(),
        ..Default::default()
    };
    ask(&mut socket, 1, client_message::Body::Hello(hello)).await;
    let mut frames = raw_until_quiet(&mut socket, Duration::from_secs(2)).await;

    // What needs `use`, asked anyway: each refused.
    let asks = [
        client_message::Body::SelectAgent(v1::SelectAgent { agent_id: "mike".into() }),
        client_message::Body::WatchTranscript(v1::WatchTranscript { target: Some(v1::watch_transcript::Target::AgentId("mike".into())) }),
        client_message::Body::ReadFile(v1::ReadFile { path: "/etc/hosts".into(), ..Default::default() }),
        client_message::Body::RegisterNotifications(v1::RegisterNotifications {
            handle: URL_SAFE_NO_PAD.encode([5u8; 32]),
            key: vec![6u8; 32],
            platform: v1::PushPlatform::Apns.into(),
            ..Default::default()
        }),
    ];
    for (n, body) in asks.into_iter().enumerate() {
        ask(&mut socket, 10 + n as u64, body).await;
    }
    org.claktory.client.ok(send_message("mike", "And zebra-quartz-17 again")).await;
    frames.extend(raw_until_quiet(&mut socket, Duration::from_secs(2)).await);

    let mut refused = 0;
    for frame in &frames {
        assert!(!holds(frame, b"zebra-quartz") && !holds(frame, b"Mike"), "{:?}", ServerMessage::decode(frame.clone()));
        let message = ServerMessage::decode(frame.clone()).expect("decode");
        if (10..14).contains(&message.reply_to) {
            match message.body {
                Some(Body::Error(error)) if error.code() == v1::ErrorCode::NoGrant => refused += 1,
                other => panic!("{} wasn't refused: {other:?}", message.reply_to),
            }
        }
    }
    assert_eq!(refused, 4, "every request that needs use");
    let device = format!("org-{}", key_of(&org.ana).hex());
    assert!(!factoryd::notify::registered_for_test(&org.claktory.factory, &device));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_visiting_member_is_refused_the_machine_and_the_claktorys_name_but_keeps_its_own_settings() {
    let org = org().await;
    let (_held, mut ana, seen) = org.connect(&org.ana, "ana").await;
    assert!(seen.keep_awake.is_none() && seen.diagnostics.is_none() && seen.backend_service.is_none() && seen.account.is_none());
    assert!(seen.latest_release.is_empty() && seen.update_check.is_none());
    let machine = [
        client_message::Body::SetKeepAwake(v1::SetKeepAwake { on: true }),
        client_message::Body::SetLidClosed(v1::SetLidClosed { on: true, ..Default::default() }),
        client_message::Body::StopEngine(v1::StopEngine::default()),
        client_message::Body::SetDiagnostics(v1::SetDiagnostics { share: Some(true), ..Default::default() }),
        client_message::Body::CheckForUpdates(v1::CheckForUpdates::default()),
        client_message::Body::UpdateSettings(v1::UpdateSettings { name: Some("Payroll".into()), ..Default::default() }),
        client_message::Body::UpdateSettings(v1::UpdateSettings {
            color: Some("red".into()),
            disk_free_gb: Some(1),
            ..Default::default()
        }),
    ];
    let count = machine.len() as u64;
    for (n, body) in machine.into_iter().enumerate() {
        ask(&mut ana, 10 + n as u64, body).await;
    }
    ask(&mut ana, 99, client_message::Body::UpdateSettings(v1::UpdateSettings { user_name: Some("Ana".into()), ..Default::default() })).await;
    let mut answered = std::collections::BTreeMap::new();
    while let Some(Ok(Message::Binary(bytes))) = tokio::time::timeout(Duration::from_secs(5), ana.next()).await.ok().flatten() {
        let message = ServerMessage::decode(bytes).expect("decode");
        if message.reply_to >= 10 {
            answered.insert(message.reply_to, message.body);
        }
        if answered.len() as u64 == count + 1 {
            break;
        }
    }
    for n in 0..count {
        match answered.get(&(10 + n)) {
            Some(Some(Body::Error(error))) if error.code() == v1::ErrorCode::NoGrant => {}
            other => panic!("machine request {n} wasn't refused: {other:?}"),
        }
    }
    assert!(matches!(answered.get(&99), Some(Some(Body::Ack(_)))), "its own name to be called by: {:?}", answered.get(&99));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revoked_device_is_pushed_nothing_even_while_its_person_may_use_the_claktory() {
    let relay = crate::notify::relay().await;
    let mut org = org().await;
    org.claktory.client.ok(crate::notify::settings(|settings| settings.relay = relay.url.clone())).await;
    let (_held, mut ana, _) = org.connect(&org.ana, "ana").await;
    let handle = URL_SAFE_NO_PAD.encode([8u8; 32]);
    let register = v1::RegisterNotifications {
        handle: handle.clone(),
        key: vec![4u8; 32],
        platform: v1::PushPlatform::Apns.into(),
        ..Default::default()
    };
    ask(&mut ana, 2, client_message::Body::RegisterNotifications(register)).await;
    let device = format!("org-{}", key_of(&org.ana).hex());
    for _ in 0..200 {
        if factoryd::notify::registered_for_test(&org.claktory.factory, &device) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(factoryd::notify::registered_for_test(&org.claktory.factory, &device));

    // The phone is lost: revoked, Ana's grant unchanged.
    let listed = people(
        json!([
            {"email": "ana@urcompany.com", "sub": "g-ana", "devices": [{"key": key_of(&org.ana).hex(), "name": "iPhone"}]},
            {"email": "bea@urcompany.com", "sub": "g-bea", "devices": [{"key": key_of(&org.bea).hex(), "name": "iPad"}]}
        ]),
        &[&org.ana],
    );
    feed::publish(&org.claktory.factory, "people", Scope::Everyone, listed).expect("people");
    org.claktory.client.ok(client_message::Body::SendTestNotification(v1::SendTestNotification {})).await;
    assert_eq!(factoryd::disk::tell(&org.claktory.factory, factoryd::disk::Fault::ReadOnly), 0, "no emergency push");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        relay.pushes.lock().expect("lock").iter().all(|push| push["handle"] != handle.as_str()),
        "nothing to the revoked phone"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connection_made_while_the_organization_couldnt_be_read_sees_what_it_may_once_it_can() {
    let org = org().await;
    // Spoiled, then forgotten: forgotten first, it could be read again,
    // whole, before it's spoiled.
    let db = rusqlite::Connection::open(org.claktory.factory.home().root().join("factory.db")).expect("db");
    db.execute("UPDATE org_membership SET role = 'unknown'", []).expect("spoiled");
    feed::forget_pinned_for_tests(&org.claktory.factory);
    let mut client = Client::open(org.claktory.addr).await;
    let hello = v1::Hello {
        protocol_version: factory_protocol::PROTOCOL_VERSION,
        client_version: "test".into(),
        token: crate::common::local_token(org.claktory.addr),
        ..Default::default()
    };
    client.send(ClientMessage { id: 1, body: Some(client_message::Body::Hello(hello)) }).await;
    let shows_mike = |message: &ServerMessage| {
        matches!(&message.body, Some(Body::Workspace(workspace)) if workspace.agents.iter().any(|agent| agent.id == "mike"))
    };
    while let Some(message) = client.receive_within(Duration::from_millis(500)).await {
        assert!(!shows_mike(&message), "nothing while it can't be read");
    }

    db.execute("UPDATE org_membership SET role = 'org'", []).expect("mended");
    let (_, again, _) = Client::connect(org.claktory.addr).await;
    assert!(again.agents.iter().any(|agent| agent.id == "mike"), "read again");
    while !shows_mike(&client.receive().await) {}
}
