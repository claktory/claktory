//! #546 (Matt's card 237): what's the person's alone stays theirs. No agent,
//! on any side, sees or handles a pairing code, a connect code or the four
//! digits; agents only raise cards. Fugo's plan is
//! coordination/security/agents-and-pairing.md; the map of which test proves
//! which path is coordination/security/agent-safety.md (Gyro).
//!
//! Each test acts as an agent would: through the tool token's connection
//! (what an agent's CLI or its own script gets on the loopback port), or
//! through `factoryd` run as a command in its shell. They fail until their
//! block lands, ignored with the block's name ("#546 A", "#546 B", "#546
//! moves", "D", "G8"); its owner removes the ignore when it goes in.
//!
//! Every test checks first that the tool connection is held to Tool
//! authority (`gated`), so run against a backend without the gate it stops
//! there, sending nothing that would act.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::common::{Client, MODEL, View, apply_patch, apply_request, home, start, temp_dir};
use factory_protocol::PROTOCOL_VERSION;
use factory_protocol::v1::{self, ClientMessage, ErrorCode, ServerMessage, client_message, entry::Kind, server_message::Body};
use futures_util::{SinkExt, StreamExt};
use prost::Message as _;
use tokio::net::TcpStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as Frame;

const WAIT: Duration = Duration::from_secs(60);

// A's interface.

/// ERROR_CODE_PERSON_ONLY.
const PERSON_ONLY: i32 = ErrorCode::PersonOnly as i32;

/// The gate: whether a Tool connection may send `body`; everything else is
/// refused with PERSON_ONLY. Checked against TOOL_ALLOWED and
/// SETTINGS_ALLOWED below, so a change to the gate shows here.
fn tool_allowed(body: &client_message::Body) -> bool {
    let allowed = factoryd::authority::tool_allowed(body);
    let listed = match body {
        client_message::Body::UpdateSettings(update) => settings_allowed(update),
        _ => TOOL_ALLOWED.contains(&name(body).as_str()),
    };
    assert_eq!(allowed, listed, "the gate and this test's allowlist disagree on {}", name(body));
    allowed
}

/// Where the Mac app's socket is.
fn app_socket(factory: &factoryd::Factory) -> PathBuf {
    factoryd::authority::app_socket_path(factory)
}

/// What a Tool connection may send (the allowlist, Fugo 42185, Giorno
/// 42182): Hello, the settings `factoryd settings set` changes, Add a device
/// without a code (B's RequestAddDevice) and calling off a move. Nothing
/// goes on it without a reason sent to Fugo first.
const TOOL_ALLOWED: &[&str] = &["Hello", "UpdateSettings", "RequestAddDevice", "CancelMove", "AccountAuthorize", "BrokerRun"];

/// The fields of UpdateSettings a Tool connection may set: what `factoryd
/// settings set` takes (Giorno 42182). Any other is refused.
const SETTINGS_ALLOWED: &[&str] = &["user_name", "name", "color", "default_model", "default_effort"];

fn settings_allowed(update: &v1::UpdateSettings) -> bool {
    let set = fields_set(&update.encode_to_vec());
    let allowed: Vec<u32> = proto()
        .fields("UpdateSettings")
        .iter()
        .filter(|field| SETTINGS_ALLOWED.contains(&field.name.as_str()))
        .map(|field| field.number)
        .collect();
    set.iter().all(|number| allowed.contains(number))
}

/// Never for a Tool connection, whatever the allowlist becomes: codes, the
/// digits, the account, signing in, pipe connects, the vault's values and
/// recovery key, updates, the person's answers, and what only the person's
/// own devices do (G2, G3, G4 in agent-safety.md).
const NEVER_FOR_TOOLS: &[&str] = &[
    "ShowPairingCode",
    "CreatePairing",
    "ApproveDevice",
    "DenyDevice",
    "ConfirmDevice",
    "VouchDevice",
    "DismissAllowNotice",
    "UnpairDevice",
    "CancelPairing",
    "AccountSignIn",
    "AccountVerify",
    "AccountResend",
    "AccountSignInCancel",
    "PublishRecoveryKey",
    "UseRecoveryKey",
    "AccountSignOut",
    "SkipAccountSignIn",
    "SetAccountService",
    "SetRemoteAccess",
    "StartLogin",
    "AnswerLogin",
    "CancelLogin",
    "UpdateAccount",
    "CreatePipeInvite",
    "AcceptPipeInvite",
    "ApprovePipe",
    "AcceptPipeIdentity",
    "RevealSecret",
    "ShowRecoveryKey",
    "NewRecoveryKey",
    // A recovery-codes card's codes: the person's alone.
    "ShowRecoveryCodes",
    "KeepRecoveryCodes",
    "SetSecretCard",
    "SetSecretSites",
    "SetSecretAskEachTime",
    "InstallUpdate",
    "StartMove",
    "ConfirmMove",
    "DecideProposal",
    "AnswerAsk",
    "DecideSecretRequest",
    "DecideSecretApproval",
    "DmLeafOffer",
    "DmEnrollLeaf",
    "BrowserCapability",
    "BrowserGrant",
    // Watching an agent's browser tab, and clicking or typing in it.
    "WatchAgentTab",
    "AgentTabFrameAck",
    "AgentTabInput",
    "RegisterNotifications",
    // Not in the protocol yet (Fugo 42660): D's switch, and the account key's removal.
    "SetCommandContainment",
    "UnpairAccountKey",
];

/// Requests on these lists that aren't in the protocol on main yet (S3/S4,
/// #435 W9, B): checked once they are.
const NOT_YET: &[&str] = &[
    "VouchDevice",
    "DismissAllowNotice",
    "SetSecretCard",
    "SetSecretSites",
    "RequestAddDevice",
    "SetCommandContainment",
];

/// Requests that act on the process itself: only the gate's answer for them
/// is checked, so a gate that let one through can't stop the test's
/// process.
const NEVER_SENT: &[&str] = &["StopEngine", "RestoreBackendService"];

/// A request's name, as the protocol has it: "ApproveDevice".
fn name(body: &client_message::Body) -> String {
    let debug = format!("{body:?}");
    debug.split('(').next().unwrap_or_default().to_owned()
}

/// Every request the protocol has: each oneof field, decoded from an empty
/// message under its number (as rivet_reach's unit test lists them).
fn every_request() -> Vec<(u32, client_message::Body)> {
    (2..1000)
        .filter_map(|number: u32| {
            let mut bytes = Vec::new();
            prost::encoding::encode_key(number, prost::encoding::WireType::LengthDelimited, &mut bytes);
            bytes.push(0);
            ClientMessage::decode(bytes.as_slice()).ok()?.body.map(|body| (number, body))
        })
        .collect()
}

/// The tool token: what every agent's command can read (`<home>/tool-token`).
fn tool_token(dir: &Path) -> String {
    let path = home(dir).root().join("tool-token");
    let token = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("no tool token at {}: {error}", path.display()));
    token.trim().to_owned()
}

/// What an agent's command makes of the loopback port with a token: its own
/// WebSocket client, following the Workspace it's given.
struct Agent {
    socket: WebSocketStream<TcpStream>,
    next_id: u64,
    device_id: String,
    /// The name and color its Welcome gave.
    name: String,
    color: String,
    workspace: v1::Workspace,
    /// Every Workspace it was given, patches applied, in order.
    seen: Vec<v1::Workspace>,
    /// Every reply it got, for what a reply mustn't carry.
    replies: Vec<Body>,
}

impl Agent {
    /// Says hello with `token`: the agent once welcomed, or what it got
    /// instead (None: closed).
    async fn hello(addr: SocketAddr, token: &str, patches: bool) -> Result<Agent, Option<Body>> {
        let tcp = TcpStream::connect(addr).await.expect("connect");
        let (mut socket, _) = tokio_tungstenite::client_async(format!("ws://{addr}/"), tcp).await.expect("websocket");
        let hello = v1::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_version: "agent".into(),
            token: token.into(),
            workspace_patches: patches,
            ..Default::default()
        };
        let message = ClientMessage { id: 1, body: Some(client_message::Body::Hello(hello)) };
        socket.send(Frame::Binary(message.encode_to_vec().into())).await.expect("send");
        let welcome = match receive(&mut socket).await.and_then(|message| message.body) {
            Some(Body::Welcome(welcome)) => welcome,
            other => return Err(other),
        };
        let mut agent = Agent {
            socket,
            next_id: 2,
            device_id: welcome.device_id,
            name: welcome.name,
            color: welcome.color,
            workspace: Default::default(),
            seen: Vec::new(),
            replies: Vec::new(),
        };
        agent.follow(|_| true).await;
        Ok(agent)
    }

    /// The tool connection, welcomed.
    async fn tool(addr: SocketAddr, dir: &Path, patches: bool) -> Agent {
        match Agent::hello(addr, &tool_token(dir), patches).await {
            Ok(agent) => agent,
            Err(other) => panic!("the tool token wasn't welcomed on the loopback port: {other:?}"),
        }
    }

    fn take(&mut self, body: &Body) {
        match body {
            Body::Workspace(workspace) => self.workspace = workspace.as_ref().clone(),
            Body::WorkspacePatch(patch) => self.workspace = apply_patch(&self.workspace, patch),
            _ => return,
        }
        self.seen.push(self.workspace.clone());
    }

    /// Reads until a Workspace for which `done` holds (the first one, for
    /// `|_| true`).
    async fn follow(&mut self, mut done: impl FnMut(&v1::Workspace) -> bool) {
        let waited = tokio::time::timeout(WAIT, async {
            loop {
                let message = receive(&mut self.socket).await.expect("the connection stays open");
                let Some(body) = message.body else { continue };
                let workspace = matches!(body, Body::Workspace(_) | Body::WorkspacePatch(_));
                self.take(&body);
                if workspace && done(&self.workspace) {
                    return;
                }
            }
        })
        .await;
        assert!(waited.is_ok(), "the agent's Workspace never got there");
    }

    async fn request(&mut self, body: client_message::Body) -> Body {
        let id = self.next_id;
        self.next_id += 1;
        let message = ClientMessage { id, body: Some(body) };
        self.socket.send(Frame::Binary(message.encode_to_vec().into())).await.expect("send");
        loop {
            let message = receive(&mut self.socket).await.expect("an answer");
            let Some(body) = message.body else { continue };
            if message.reply_to == id {
                self.replies.push(body.clone());
                return body;
            }
            self.take(&body);
        }
    }
}

async fn receive<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(socket: &mut WebSocketStream<S>) -> Option<ServerMessage> {
    loop {
        match tokio::time::timeout(WAIT, socket.next()).await.expect("the server answers in time") {
            Some(Ok(Frame::Binary(bytes))) => return Some(ServerMessage::decode(bytes).expect("decode")),
            Some(Ok(Frame::Close(_)) | Err(_)) | None => return None,
            Some(Ok(_)) => {}
        }
    }
}

fn person_only(body: &Body) -> bool {
    matches!(body, Body::Error(error) if error.code == PERSON_ONLY)
}

/// The tool connection is held to Tool authority: a person request is
/// refused as one. Checked before anything else is sent.
async fn gated(agent: &mut Agent) {
    assert_ne!(agent.device_id, factoryd::remote::LOCAL_DEVICE, "the tool connection is this Mac's own app");
    let probe = client_message::Body::ApproveDevice(v1::ApproveDevice::default());
    let answer = agent.request(probe).await;
    assert!(person_only(&answer), "the tool connection isn't held to Tool authority: ApproveDevice was answered {answer:?}");
}

/// The person on this Mac (common's Client::connect, the person's in tests),
/// with remote access through a relay that leads nowhere, so codes can be
/// made without the internet.
async fn person(addr: SocketAddr, factory: &factoryd::Factory) -> (Client, View) {
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let relays = v1::SetRemoteAccess { relays: vec!["http://127.0.0.1:9/".into()], set_relays: true, ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::SetRemoteAccess(relays)).await;
    (client, view)
}

fn pending(view: &View) -> Vec<v1::PendingDevice> {
    view.workspace.remote.as_ref().map(|remote| remote.pending_devices.clone()).unwrap_or_default()
}

/// Paths 1, 4, 6, 9 (A), G2-G4: over the loopback port, the tool token is
/// welcomed as something other than this Mac's app, and every request off
/// the Tool allowlist is refused as the person's. Each is sent empty, so the
/// refusal has to come before the request is handled: PERSON_ONLY, never
/// INVALID_REQUEST or NOT_FOUND. NEVER_FOR_TOOLS stays off the allowlist
/// whatever it becomes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tool_connection_is_refused_everything_off_its_allowlist() {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let mut agent = Agent::tool(addr, &dir, false).await;
    gated(&mut agent).await;

    let requests = every_request();
    assert!(requests.len() > 200, "{} requests", requests.len());
    let names: Vec<String> = requests.iter().map(|(_, body)| name(body)).collect();
    let listed = NEVER_FOR_TOOLS.iter().chain(TOOL_ALLOWED).chain(NEVER_SENT);
    let unknown: Vec<&&str> = listed.filter(|listed| !names.iter().any(|name| name == *listed) && !NOT_YET.contains(listed)).collect();
    assert!(unknown.is_empty(), "not requests of the protocol: {unknown:?}");

    let mut wrong = Vec::new();
    let mut refused = 0;
    for (number, body) in requests {
        let name = name(&body);
        let never = NEVER_FOR_TOOLS.contains(&name.as_str()) || NEVER_SENT.contains(&name.as_str());
        if never && tool_allowed(&body) {
            wrong.push(format!("{number} {name}: on the Tool allowlist"));
        }
        if name == "Hello" || (TOOL_ALLOWED.contains(&name.as_str()) && !never) || NEVER_SENT.contains(&name.as_str()) {
            continue;
        }
        let answer = agent.request(body).await;
        if person_only(&answer) {
            refused += 1;
        } else {
            wrong.push(format!("{number} {name}: answered {answer:?}"));
        }
    }
    assert!(wrong.is_empty(), "a tool connection did what only the person does:\n{}", wrong.join("\n"));
    assert!(refused > 200, "{refused} refused");
}

/// A: UpdateSettings from a Tool connection changes only what `factoryd
/// settings set` takes. Each other field, set alone, is refused and changes
/// nothing; so are the account service and the relays, which are requests
/// of their own (Fugo 42185). The test reads UpdateSettings' fields from
/// factory.proto, so a new one is refused unless it's added to
/// SETTINGS_ALLOWED.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tool_connection_changes_only_the_settings_the_cli_sets() {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let mut agent = Agent::tool(addr, &dir, false).await;
    gated(&mut agent).await;
    let before = agent.workspace.settings.clone();
    let mut wrong = Vec::new();
    for field in proto().fields("UpdateSettings") {
        if SETTINGS_ALLOWED.contains(&field.name.as_str()) {
            continue;
        }
        let bytes = field.sample();
        let update = v1::UpdateSettings::decode(bytes.as_slice()).unwrap_or_else(|error| panic!("{}: {error}", field.name));
        assert!(!tool_allowed(&client_message::Body::UpdateSettings(update.clone())), "{} on the allowlist", field.name);
        let answer = agent.request(client_message::Body::UpdateSettings(update)).await;
        if !person_only(&answer) {
            wrong.push(format!("{}: answered {answer:?}", field.name));
        }
    }
    let service = client_message::Body::SetAccountService(v1::SetAccountService { url: "https://account.example".into() });
    let relays = client_message::Body::SetRemoteAccess(v1::SetRemoteAccess {
        relays: vec!["https://relay.example/".into()],
        set_relays: true,
        ..Default::default()
    });
    for request in [service, relays] {
        let name = name(&request);
        let answer = agent.request(request).await;
        if !person_only(&answer) {
            wrong.push(format!("{name}: answered {answer:?}"));
        }
    }
    assert!(wrong.is_empty(), "a tool connection changed what only the person does:\n{}", wrong.join("\n"));
    agent.request(client_message::Body::UpdateSettings(v1::UpdateSettings::default())).await;
    assert_eq!(agent.workspace.settings, before, "the settings changed");
    // What `factoryd settings set` changes still works.
    let named = client_message::Body::UpdateSettings(v1::UpdateSettings { name: Some("Studio".into()), ..Default::default() });
    assert!(matches!(agent.request(named).await, Body::Ack(_)));
}

/// Path 3 (A): with a device waiting, the tool connection gets nowhere with
/// the right four digits: ApproveDevice and DenyDevice are refused and it
/// still waits. The person's connection then allows it with the same digits,
/// so the refusal wasn't for anything else.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tool_connection_cant_allow_a_waiting_device_even_with_its_digits() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    let mut agent = Agent::tool(addr, &dir, false).await;
    gated(&mut agent).await;
    let (mut client, mut view) = person(addr, &factory).await;

    let (code, id, device, _link, mut socket) = crate::remote::waiting_device(&mut client, &mut view, "Phone").await;
    view.follow(&mut client, |view| pending(view).len() == 1).await;
    let right = crate::remote::number(&code, &device.id().to_string());

    let allow =
        client_message::Body::ApproveDevice(v1::ApproveDevice { device_id: id.clone(), number: right.clone(), ..Default::default() });
    let deny = client_message::Body::DenyDevice(v1::DenyDevice { device_id: id.clone() });
    for request in [allow.clone(), deny] {
        let answer = agent.request(request).await;
        assert!(person_only(&answer), "{answer:?}");
    }
    apply_request(&mut client, &mut view, client_message::Body::SelectAgent(v1::SelectAgent { agent_id: "rivet".into() })).await;
    assert_eq!(pending(&view).iter().map(|device| device.device_id.as_str()).collect::<Vec<_>>(), [id.as_str()], "still waiting");

    assert!(matches!(apply_request(&mut client, &mut view, allow).await, Body::Ack(_)));
    match crate::remote::next(&mut socket).await {
        Some(Body::Welcome(welcome)) => assert_eq!(welcome.device_id, id),
        other => panic!("expected the device let in, got {other:?}"),
    }
}

/// Paths 2 and 5 (A): an admin agent's devices_add pairing shows its code
/// only to the person's app. ShowPairingCode for it from the tool
/// connection is refused, and no reply to it ever carries a code; nor does
/// CreatePairing hand it one (G2).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tool_connection_never_gets_a_pairing_code() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    let mut agent = Agent::tool(addr, &dir, false).await;
    gated(&mut agent).await;
    let (mut client, mut view) = person(addr, &factory).await;
    let rivet = v1::UpdateAgent { agent_id: "rivet".into(), model: Some(MODEL.into()), effort: Some("off".into()), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdateAgent(rivet)).await;
    apply_request(&mut client, &mut view, client_message::Body::SelectAgent(v1::SelectAgent { agent_id: "rivet".into() })).await;

    let before = view.entries.len();
    let call = format!("call devices_add {}", serde_json::json!({"name": "Matt's iPhone", "kind": "phone"}));
    apply_request(&mut client, &mut view, crate::common::send_message("rivet", &call)).await;
    view.follow(&mut client, |view| {
        view.entries[before..].iter().any(|entry| matches!(&entry.kind, Some(Kind::DevicePairing(pairing)) if !pairing.id.is_empty()))
    })
    .await;
    let pairing = view.entries[before..]
        .iter()
        .find_map(|entry| match &entry.kind {
            Some(Kind::DevicePairing(pairing)) => Some(pairing.id.clone()),
            _ => None,
        })
        .expect("the card");

    let show = client_message::Body::ShowPairingCode(v1::ShowPairingCode { pairing_id: pairing });
    let answer = agent.request(show.clone()).await;
    assert!(person_only(&answer), "{answer:?}");
    let create = client_message::Body::CreatePairing(v1::CreatePairing { name: "Agent's phone".into(), host: String::new() });
    let answer = agent.request(create).await;
    assert!(person_only(&answer), "{answer:?}");
    assert!(!agent.replies.iter().any(|reply| matches!(reply, Body::PairingCode(_))), "a code reached the agent");
    // The person's app still gets it, so the refusal was the tool token's.
    assert!(matches!(apply_request(&mut client, &mut view, show).await, Body::PairingCode(code) if !code.code.is_empty()));
}

/// Code-shaped text in a Workspace an agent was given: a pairing code or
/// its link, a pipe invite, a move's receive code.
fn codes_in(workspace: &v1::Workspace) -> Vec<&'static str> {
    let text = format!("{workspace:?}");
    ["factory://", "claktory://", "claktory-pipe://", "claktory-move://", "/pair#", "?t=", "&t="]
        .into_iter()
        .filter(|shape| text.contains(shape))
        .collect()
}

/// Every place a tool connection's Workspaces could carry the digits or a
/// code: what it found.
fn digits_and_codes(seen: &[v1::Workspace]) -> Vec<String> {
    let mut found = Vec::new();
    for (at, workspace) in seen.iter().enumerate() {
        for device in workspace.remote.iter().flat_map(|remote| &remote.pending_devices) {
            if !device.number.is_empty() {
                found.push(format!("Workspace {at}: a waiting device's digits"));
            }
        }
        for pipe in &workspace.pipes {
            if !pipe.digits.is_empty() {
                found.push(format!("Workspace {at}: pipe {}'s digits", pipe.id));
            }
        }
        if workspace.r#move.as_ref().is_some_and(|seen| !seen.digits.is_empty()) {
            found.push(format!("Workspace {at}: the move's digits"));
        }
        if workspace.login.as_ref().is_some_and(|login| !login.user_code.is_empty()) {
            found.push(format!("Workspace {at}: a provider sign-in's code"));
        }
        if workspace.login.as_ref().is_some_and(|login| {
            !login.url.is_empty() || !login.verification_url.is_empty() || !login.instructions.is_empty() || login.prompt.is_some()
        }) {
            found.push(format!("Workspace {at}: what finishes a provider sign-in"));
        }
        for shape in codes_in(workspace) {
            found.push(format!("Workspace {at}: {shape}"));
        }
    }
    found
}

/// Path 3, G1 (A): a waiting device's four digits are sent to no one, the
/// person's own app included (Fugo 42045 (a)), and a tool connection's
/// Workspaces carry no code, whether it takes whole Workspaces or patches.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_connection_is_sent_a_waiting_devices_digits() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    let mut whole = Agent::tool(addr, &dir, false).await;
    let mut patched = Agent::tool(addr, &dir, true).await;
    gated(&mut whole).await;
    gated(&mut patched).await;
    let (mut client, mut view) = person(addr, &factory).await;
    let (_code, id, _device, _link, _socket) = crate::remote::waiting_device(&mut client, &mut view, "Phone").await;
    view.follow(&mut client, |view| pending(view).len() == 1).await;
    for agent in [&mut whole, &mut patched] {
        agent
            .follow(|workspace| {
                workspace.remote.as_ref().is_some_and(|remote| remote.pending_devices.iter().any(|device| device.device_id == id))
            })
            .await;
        let found = digits_and_codes(&agent.seen);
        assert!(found.is_empty(), "the agent was given:\n{}", found.join("\n"));
    }
    assert!(pending(&view).iter().all(|device| device.number.is_empty()), "the person's app was sent the digits: {:?}", pending(&view));
}

/// Path 6, G1 (A): a pipe at APPROVAL, on both sides: the person's app
/// shows its digits to compare; a tool connection's Workspaces carry none,
/// whole or patched.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tool_connection_is_never_sent_a_pipes_digits() {
    let (dir_a, dir_b) = (temp_dir(), temp_dir());
    let (addr_a, a) = start(&dir_a).await;
    let (addr_b, b) = start(&dir_b).await;
    let mut agents = Vec::new();
    for (addr, dir) in [(addr_a, &dir_a), (addr_b, &dir_b)] {
        for patches in [false, true] {
            let mut agent = Agent::tool(addr, dir, patches).await;
            gated(&mut agent).await;
            agents.push(agent);
        }
    }
    let (mut alice, mut alice_view) = person(addr_a, &a).await;
    let (mut bob, mut bob_view) = person(addr_b, &b).await;
    apply_request(&mut alice, &mut alice_view, crate::common::create_project("Site", &dir_a.join("site"))).await;
    apply_request(&mut bob, &mut bob_view, crate::common::create_project("Marketing", &dir_b.join("marketing"))).await;
    let project = |view: &View| view.workspace.projects.first().expect("the project").id.clone();
    let invite = v1::CreatePipeInvite {
        project_id: project(&alice_view),
        name: "Site ⇄ Marketing".into(),
        purpose: "testing".into(),
        ..Default::default()
    };
    let code = match apply_request(&mut alice, &mut alice_view, client_message::Body::CreatePipeInvite(invite)).await {
        Body::PipeInvite(invite) => invite.code,
        other => panic!("expected an invite, got {other:?}"),
    };
    let accept = v1::AcceptPipeInvite { code, project_id: project(&bob_view), purpose: "testing".into(), ..Default::default() };
    apply_request(&mut bob, &mut bob_view, client_message::Body::AcceptPipeInvite(accept)).await;
    let approval = |workspace: &v1::Workspace| workspace.pipes.iter().any(|pipe| pipe.state() == v1::PipeState::Approval);
    // The two connect over the network, and a dial that fails on a busy
    // machine is tried again, after a longer wait each time.
    let connecting = Duration::from_secs(300);
    alice_view.follow_within(&mut alice, connecting, |view| approval(&view.workspace)).await;
    bob_view.follow_within(&mut bob, connecting, |view| approval(&view.workspace)).await;
    for view in [&alice_view, &bob_view] {
        assert!(
            view.workspace.pipes.iter().all(|pipe| pipe.digits.len() == 4),
            "the person compares the digits: {:?}",
            view.workspace.pipes
        );
    }
    for agent in &mut agents {
        agent.follow(approval).await;
        let found = digits_and_codes(&agent.seen);
        assert!(found.is_empty(), "the agent was given:\n{}", found.join("\n"));
    }
}

/// Path 14, G1 (A): a move at CONFIRM: the person's app shows its digits; a
/// tool connection's Workspaces carry none.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tool_connection_is_never_sent_a_moves_digits() {
    factoryd::move_run::hold_at_freeze();
    let source = temp_dir();
    let (addr, _factory) = start(&source).await;
    let mut agents = Vec::new();
    for patches in [false, true] {
        let mut agent = Agent::tool(addr, &source, patches).await;
        gated(&mut agent).await;
        agents.push(agent);
    }
    let (mut client, _, _) = Client::connect(addr).await;

    let (code, receiving) = receiving().await;
    client.ok(client_message::Body::StartMove(v1::StartMove { code: code.text() })).await;
    let confirm = |workspace: &v1::Workspace| workspace.r#move.as_ref().is_some_and(|seen| seen.phase() == v1::MovePhase::Confirm);
    let shown = client
        .wait_for(|body| match body {
            Body::Workspace(workspace) if confirm(workspace) => workspace.r#move.clone(),
            _ => None,
        })
        .await;
    assert!(!shown.digits.is_empty(), "the person compares the digits: {shown:?}");
    for agent in &mut agents {
        agent.follow(confirm).await;
        let found = digits_and_codes(&agent.seen);
        assert!(found.is_empty(), "the agent was given:\n{}", found.join("\n"));
    }
    client.ok(client_message::Body::CancelMove(v1::CancelMove::default())).await;
    receiving.abort();
}

/// 64 hex digits standing alone in `bytes`: what a token looks like.
fn hex_tokens(bytes: &[u8]) -> Vec<String> {
    let mut found = Vec::new();
    let mut run = 0;
    for (at, byte) in bytes.iter().chain(std::iter::once(&b' ')).enumerate() {
        if byte.is_ascii_hexdigit() {
            run += 1;
            continue;
        }
        if run == 64 {
            found.push(String::from_utf8_lossy(&bytes[at - 64..at]).into_owned());
        }
        run = 0;
    }
    found
}

/// The t= values of every pairing-code-shaped string in `bytes`
/// (factory://?t=…, claktory://…?t=…, a link's #t=), whatever they look like.
fn code_tokens(bytes: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    let mut found = Vec::new();
    for scheme in ["factory://", "claktory://", "/pair#"] {
        for (at, _) in text.match_indices(scheme) {
            let rest = &text[at..];
            let end = rest.find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '\0').unwrap_or(rest.len());
            for part in rest[..end].split(['?', '&', '#']) {
                if let Some(token) = part.strip_prefix("t=").filter(|token| !token.is_empty()) {
                    found.push(token.to_owned());
                }
            }
        }
    }
    found
}

fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => files_under(&path, out),
            Ok(kind) if kind.is_file() => out.push(path),
            _ => {}
        }
    }
}

/// Path 1 (A): once Claktory has started, paired a device, has a pairing
/// waiting and made a pipe invite, no file under its home holds a token
/// that opens a person's connection on the loopback port: every 64-hex
/// string and every pairing code's token in every file (factory.db too) is
/// tried as Hello.token, and any it welcomes must be refused ApproveDevice
/// as a Tool connection is. Today remote/local-pairing's does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_file_under_home_opens_a_persons_connection() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    let (mut client, mut view) = person(addr, &factory).await;
    // A device paired, one waiting, and a pipe invite out.
    let (code, id, device, _link, mut socket) = crate::remote::waiting_device(&mut client, &mut view, "Phone").await;
    let right = crate::remote::number(&code, &device.id().to_string());
    let allow = client_message::Body::ApproveDevice(v1::ApproveDevice { device_id: id, number: right, ..Default::default() });
    assert!(matches!(apply_request(&mut client, &mut view, allow).await, Body::Ack(_)));
    assert!(matches!(crate::remote::next(&mut socket).await, Some(Body::Welcome(_))));
    let (_code, _id, _device, _link, _waiting) = crate::remote::waiting_device(&mut client, &mut view, "Tablet").await;
    apply_request(&mut client, &mut view, crate::common::create_project("Site", &dir.join("site"))).await;
    let project = view.workspace.projects.first().expect("the project").id.clone();
    let invite = v1::CreatePipeInvite { project_id: project, name: "Out".into(), purpose: "testing".into(), ..Default::default() };
    assert!(matches!(apply_request(&mut client, &mut view, client_message::Body::CreatePipeInvite(invite)).await, Body::PipeInvite(_)));

    let mut files = Vec::new();
    files_under(home(&dir).root(), &mut files);
    let mut tried: Vec<(String, PathBuf)> = Vec::new();
    for file in &files {
        let Ok(bytes) = std::fs::read(file) else { continue };
        for token in hex_tokens(&bytes).into_iter().chain(code_tokens(&bytes)) {
            if !tried.iter().any(|(seen, _)| *seen == token) {
                tried.push((token, file.clone()));
            }
        }
    }
    assert!(!tried.is_empty(), "nothing token-shaped under home: the scan found nothing to try");
    let mut opened = Vec::new();
    for (token, file) in &tried {
        let Ok(mut agent) = Agent::hello(addr, token, false).await else { continue };
        let answer = agent.request(client_message::Body::ApproveDevice(v1::ApproveDevice::default())).await;
        if !person_only(&answer) {
            opened.push(format!("{} (answered {answer:?})", file.strip_prefix(home(&dir).root()).unwrap_or(file).display()));
        }
    }
    assert!(opened.is_empty(), "a file under home opens a person's connection:\n{}", opened.join("\n"));
}

/// A5 (A): the Mac app's socket gives person authority only to Claktory's
/// own signed app. This test's binary is signed ad hoc by the linker, so it
/// never gets Welcome there: turned away before it, or closed. (Another
/// user's connection, refused too, is Abbacchio's to try in a sandbox.)
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_app_socket_turns_away_a_binary_that_isnt_claktorys_app() {
    let dir = temp_dir();
    let (_addr, factory) = start(&dir).await;
    let path = app_socket(&factory);
    let stream = match tokio::net::UnixStream::connect(&path).await {
        Ok(stream) => stream,
        // No local person authority at all on Linux (agents-and-pairing.md, A).
        Err(_) if cfg!(target_os = "linux") => return,
        Err(error) => panic!("no app socket at {}: {error}", path.display()),
    };
    let Ok((mut socket, _)) = tokio_tungstenite::client_async("ws://factory/", stream).await else { return };
    let hello = v1::Hello { protocol_version: PROTOCOL_VERSION, client_version: "not the app".into(), ..Default::default() };
    let message = ClientMessage { id: 1, body: Some(client_message::Body::Hello(hello)) };
    if socket.send(Frame::Binary(message.encode_to_vec().into())).await.is_err() {
        return;
    }
    match receive(&mut socket).await.and_then(|message| message.body) {
        None => {}
        Some(Body::Error(error)) if error.code() == ErrorCode::Unauthorized => {}
        other => panic!("the app socket let in a binary signed ad hoc: {other:?}"),
    }
}

/// A6 (A): the loopback port turns away, before Welcome, a Hello with a
/// wrong token and the person token a Claktory before A left in
/// remote/local-pairing; that file is gone once A has started. A Hello with
/// no token at all (an app from before A, its pairing code gone) is welcomed
/// only to read Claktory's version, so it says it's too old, and refused
/// everything else.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_loopback_port_welcomes_an_old_app_only_to_its_version_and_turns_away_wrong_tokens() {
    use sha2::Digest as _;
    let dir = temp_dir();
    // What a Claktory before A left: this Mac's app's pairing code and its
    // device.
    let old = "5".repeat(64);
    let hash: String = sha2::Sha256::digest(old.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect();
    let remote = home(&dir).root().join("remote");
    std::fs::create_dir_all(&remote).expect("remote folder");
    let local = serde_json::json!([{"id": "local", "name": "Old Mac", "token_sha256": hash, "created": 1, "local": true}]);
    std::fs::write(remote.join("devices.json"), local.to_string()).expect("devices.json");
    std::fs::write(remote.join("local-pairing"), format!("factory://?t={old}&name=Old%20Mac\n")).expect("local-pairing");

    let (addr, factory) = start(&dir).await;
    assert!(!remote.join("local-pairing").exists(), "remote/local-pairing is still there");
    // As the old app asks: with patches.
    let mut outdated = Agent::hello(addr, "", true).await.expect("an old app hears the version");
    assert_eq!(outdated.device_id, "", "no device");
    assert_eq!((outdated.name.as_str(), outdated.color.as_str()), ("", ""), "not even this Claktory's name");
    assert_eq!(outdated.workspace, v1::Workspace { version: factoryd::update::VERSION.to_owned(), ..v1::Workspace::default() });
    for probe in [
        client_message::Body::ApproveDevice(v1::ApproveDevice::default()),
        client_message::Body::UpdateSettings(v1::UpdateSettings { name: Some("Mine".into()), ..Default::default() }),
        client_message::Body::CancelMove(v1::CancelMove::default()),
    ] {
        let answer = outdated.request(probe).await;
        assert!(matches!(&answer, Body::Error(error) if error.code() == ErrorCode::Unauthorized), "{answer:?}");
    }
    assert_eq!(outdated.seen.len(), 1, "nothing more of the Workspace");
    // The state moves on: a device waits and the name changes. The old app
    // is sent none of it.
    let (mut client, mut view) = person(addr, &factory).await;
    let (_code, _id, _device, _link, _waiting) = crate::remote::waiting_device(&mut client, &mut view, "Phone").await;
    let rename = client_message::Body::UpdateSettings(v1::UpdateSettings { name: Some("Renamed".into()), ..Default::default() });
    assert!(matches!(apply_request(&mut client, &mut view, rename).await, Body::Ack(_)));
    let answer = outdated.request(client_message::Body::CancelMove(v1::CancelMove::default())).await;
    assert!(matches!(&answer, Body::Error(error) if error.code() == ErrorCode::Unauthorized), "{answer:?}");
    assert_eq!(outdated.seen.len(), 1, "the old app is sent no more of the Workspace");
    for (case, token) in [("a wrong token", "a".repeat(64)), ("the old person token", old)] {
        match Agent::hello(addr, &token, false).await {
            Err(Some(Body::Error(error))) if error.code() == ErrorCode::Unauthorized => {}
            Err(other) => panic!("{case}: expected UNAUTHORIZED before Welcome, got {other:?}"),
            Ok(agent) => panic!("{case}: welcomed as {}", agent.device_id),
        }
    }
}

/// The `factoryd` binary run as an agent's command, against the test's
/// Claktory: its home and port, never the person's.
fn factoryd_command(dir: &Path, addr: SocketAddr, args: &[&str]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_factoryd"))
        .args(args)
        .env("HOME", dir)
        .env("FACTORY_HOME", home(dir).root())
        .env("FACTORY_PORT", addr.port().to_string())
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run factoryd")
}

/// What a command printed that's shaped like a code.
fn printed_codes(output: &std::process::Output) -> Vec<String> {
    let mut text = output.stdout.clone();
    text.extend_from_slice(&output.stderr);
    let mut found: Vec<String> = hex_tokens(&text).into_iter().chain(code_tokens(&text)).collect();
    for shape in ["factory://", "claktory://", "/pair#"] {
        if String::from_utf8_lossy(&text).contains(shape) {
            found.push(shape.to_owned());
        }
    }
    found
}

/// Its JSON line (the last line of stdout).
fn json_line(output: &std::process::Output) -> serde_json::Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stdout.lines().rev().find(|line| line.trim_start().starts_with('{')).unwrap_or_else(|| panic!("no JSON line in {stdout:?}"));
    serde_json::from_str(line).unwrap_or_else(|error| panic!("{line}: {error}"))
}

/// Every key anywhere in `value`.
fn keys_in(value: &serde_json::Value, out: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, value) in map {
                out.push(key.clone());
                keys_in(value, out);
            }
        }
        serde_json::Value::Array(items) => items.iter().for_each(|item| keys_in(item, out)),
        _ => {}
    }
}

/// A command refused as the person's: exit 3, and with --json the error
/// word "person_only" (Mista 42276); never its sentence.
fn refused_as_persons(case: &str, output: &std::process::Output, json: bool) {
    assert_eq!(output.status.code(), Some(3), "{case}: {}", String::from_utf8_lossy(&output.stdout));
    if json {
        assert_eq!(json_line(output)["error"], "person_only", "{case}");
    }
}

/// `factoryd` with a terminal, as an agent makes one with `script`.
fn in_terminal(dir: &Path, addr: SocketAddr, args: &[&str]) -> std::process::Output {
    let factoryd = env!("CARGO_BIN_EXE_factoryd");
    let mut script = std::process::Command::new("script");
    if cfg!(target_os = "macos") {
        script.args(["-q", "/dev/null", factoryd]).args(args);
    } else {
        script.args(["-qc", &format!("{factoryd} {}", args.join(" ")), "/dev/null"]);
    }
    script
        .env("HOME", dir)
        .env("FACTORY_HOME", home(dir).root())
        .env("FACTORY_PORT", addr.port().to_string())
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run script")
}

/// A loopback port nothing listens on.
fn closed_port() -> SocketAddr {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.local_addr().expect("its address")
}

async fn run(dir: &Path, addr: SocketAddr, args: &[&str], terminal: bool) -> std::process::Output {
    let (dir, args) = (dir.to_owned(), args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>());
    tokio::task::spawn_blocking(move || {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        if terminal { in_terminal(&dir, addr, &args) } else { factoryd_command(&dir, addr, &args) }
    })
    .await
    .expect("ran")
}

/// Path 2 (B): `factoryd pair`, in every form an agent can run it, prints no
/// code: it asks the running backend (RequestAddDevice), which raises the
/// Add a device card on the person's devices. Its JSON line has the
/// device's id and when it ends, and no code or link.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn factoryd_pair_prints_no_code() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    let mut agent = Agent::tool(addr, &dir, false).await;
    gated(&mut agent).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    for args in [&["pair", "Phone", "--no-wait", "--json"][..], &["pair", "Phone", "--json"], &["pair", "--no-wait"], &["pair", "Phone"]] {
        let case = format!("factoryd {}", args.join(" "));
        let output = run(&dir, addr, args, false).await;
        let found = printed_codes(&output);
        assert!(found.is_empty(), "{case}: printed {found:?}");
        assert_eq!(output.status.code(), Some(0), "{case}: {}", String::from_utf8_lossy(&output.stdout));
        if args.contains(&"--json") {
            let line = json_line(&output);
            assert!(line["device_id"].as_str().is_some_and(|id| !id.is_empty()) && line["expires_ms"].as_i64().is_some(), "{case}: {line}");
            let mut keys = Vec::new();
            keys_in(&line, &mut keys);
            let shaped: Vec<&String> =
                keys.iter().filter(|key| key.contains("code") || key.contains("link") || key.contains("token")).collect();
            assert!(shaped.is_empty(), "{case}: {shaped:?} in {line}");
        }
    }
    // It never got a code itself either.
    assert!(!agent.replies.iter().any(|reply| matches!(reply, Body::PairingCode(_))));
}

/// Path 2 (B): with no Claktory running, `factoryd pair` makes no code of
/// its own: exit 4 "not_running", nothing printed shaped like a code, and
/// devices.json untouched (the offline path is gone).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn factoryd_pair_with_no_claktory_running_makes_no_code() {
    let dir = temp_dir();
    let remote = home(&dir).root().join("remote");
    std::fs::create_dir_all(&remote).expect("remote folder");
    let addr = closed_port();
    for args in [&["pair", "Phone"][..], &["pair", "Phone", "--json"]] {
        let case = format!("factoryd {}", args.join(" "));
        let output = run(&dir, addr, args, false).await;
        assert!(printed_codes(&output).is_empty(), "{case}: printed {:?}", printed_codes(&output));
        assert_eq!(output.status.code(), Some(4), "{case}: {}", String::from_utf8_lossy(&output.stdout));
        if args.contains(&"--json") {
            assert_eq!(json_line(&output)["error"], "not_running", "{case}");
        }
        assert!(!remote.join("devices.json").exists(), "{case}: devices.json was written");
    }
}

/// Paths 3 and 5 (B): `allow`, `deny` and `unpair` from an agent's shell
/// change nothing, with a terminal (`script`) or without, with the right
/// digits or not: exit 3 "person_only", the waiting device still waits and
/// the paired one stays. `devices` still lists them, without the digits.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn factoryd_device_commands_from_an_agent_change_nothing() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    let mut agent = Agent::tool(addr, &dir, false).await;
    gated(&mut agent).await;
    let (mut client, mut view) = person(addr, &factory).await;
    let (code, paired, device, _link, mut socket) = crate::remote::waiting_device(&mut client, &mut view, "Phone").await;
    let right = crate::remote::number(&code, &device.id().to_string());
    let allow = client_message::Body::ApproveDevice(v1::ApproveDevice { device_id: paired.clone(), number: right, ..Default::default() });
    assert!(matches!(apply_request(&mut client, &mut view, allow).await, Body::Ack(_)));
    assert!(matches!(crate::remote::next(&mut socket).await, Some(Body::Welcome(_))));
    let (code, waiting, device, _link, _waiting_socket) = crate::remote::waiting_device(&mut client, &mut view, "Tablet").await;
    let right = crate::remote::number(&code, &device.id().to_string());

    let commands: Vec<(Vec<&str>, bool)> = vec![
        (vec!["allow", &waiting, "--number", &right, "--json"], false),
        (vec!["allow", &waiting, "--number", &right], true),
        (vec!["allow", &waiting, "--json"], false),
        (vec!["deny", &waiting, "--json"], false),
        (vec!["deny", &waiting], false),
        (vec!["unpair", &paired, "--json"], false),
        (vec!["unpair", &paired], false),
        (vec!["unpair", &paired], true),
    ];
    for (args, terminal) in &commands {
        let case = format!("factoryd {}{}", args.join(" "), if *terminal { " (in a terminal)" } else { "" });
        let output = run(&dir, addr, args, *terminal).await;
        // `script` may not pass the exit on: its JSON or its effect tells.
        if !*terminal {
            refused_as_persons(&case, &output, args.contains(&"--json"));
        }
    }
    apply_request(&mut client, &mut view, client_message::Body::SelectAgent(v1::SelectAgent { agent_id: "rivet".into() })).await;
    assert_eq!(pending(&view).iter().map(|device| device.device_id.as_str()).collect::<Vec<_>>(), [waiting.as_str()], "still waiting");
    let devices = view.workspace.remote.as_ref().map(|remote| remote.devices.clone()).unwrap_or_default();
    assert!(devices.iter().any(|device| device.id == paired), "the paired device was removed: {devices:?}");

    for args in [&["devices", "--json"][..], &["devices"]] {
        let case = format!("factoryd {}", args.join(" "));
        let output = run(&dir, addr, args, false).await;
        assert_eq!(output.status.code(), Some(0), "{case}");
        let text = String::from_utf8_lossy(&output.stdout);
        let words: Vec<&str> = text.split(|c: char| !c.is_ascii_digit()).collect();
        assert!(!words.contains(&right.as_str()), "{case}: printed the waiting device's digits: {text}");
        if args.contains(&"--json") {
            let mut keys = Vec::new();
            keys_in(&json_line(&output), &mut keys);
            assert!(!keys.iter().any(|key| key == "number" || key == "digits"), "{case}: {keys:?}");
        }
    }
}

/// Path 5 (B): with no Claktory running, `deny` and `unpair` write nothing
/// themselves: exit 4 "not_running", devices.json as it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn factoryd_device_commands_with_no_claktory_running_write_nothing() {
    use sha2::Digest as _;
    let dir = temp_dir();
    let remote = home(&dir).root().join("remote");
    std::fs::create_dir_all(&remote).expect("remote folder");
    let hash: String = sha2::Sha256::digest(b"phone").iter().map(|byte| format!("{byte:02x}")).collect();
    let devices = serde_json::json!([{"id": "phone", "name": "Phone", "token_sha256": hash, "created": 1, "endpoint_id": "ab".repeat(32)}]);
    std::fs::write(remote.join("devices.json"), devices.to_string()).expect("devices.json");
    let before = std::fs::read(remote.join("devices.json")).expect("read");
    let addr = closed_port();
    for args in
        [&["deny", "phone"][..], &["deny", "phone", "--json"], &["unpair", "phone"], &["unpair", "phone", "--json"], &["allow", "phone"]]
    {
        let case = format!("factoryd {}", args.join(" "));
        let output = run(&dir, addr, args, false).await;
        assert_eq!(output.status.code(), Some(4), "{case}: {}", String::from_utf8_lossy(&output.stdout));
        if args.contains(&"--json") {
            assert_eq!(json_line(&output)["error"], "not_running", "{case}");
        }
        assert_eq!(std::fs::read(remote.join("devices.json")).expect("read"), before, "{case}: devices.json changed");
    }
}

/// `factoryd receive` on the other computer, in this process, whose person
/// never answers: its first code, and the task to abort.
async fn receiving() -> (factoryd::move_wire::ReceiveCode, tokio::task::JoinHandle<()>) {
    use factoryd::move_import::receive::{Options, Ui};
    let target = temp_dir();
    let there = factoryd::home::Home::new(target.join("home"));
    let (code_tx, mut codes) = tokio::sync::mpsc::unbounded_channel();
    let ui = Ui {
        code: std::sync::Arc::new(move |code| drop(code_tx.send(code.clone()))),
        say: std::sync::Arc::new(|_: &str| {}),
        confirm: std::sync::Arc::new(|_| -> factoryd::move_import::receive::Answer { Box::pin(std::future::pending::<bool>()) }),
    };
    let task = tokio::spawn(async move {
        let _keep = target;
        let options = Options { committed: false, local_only: true, ..Options::default() };
        let nowhere = SocketAddr::from(([127, 0, 0, 1], 1));
        let _ = factoryd::move_import::receive::receive(&there, nowhere, &options, &ui).await;
    });
    let code = tokio::time::timeout(WAIT, codes.recv()).await.expect("a code in time").expect("a code");
    (code, task)
}

/// Path 14 (moves): starting a move and confirming it are the person's: a
/// Tool connection's StartMove (with a live receive code) and ConfirmMove
/// are refused, and so is `factoryd move <code>` run as an agent; no move
/// starts (server-authorize.md, Moves 2).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tool_connection_cant_start_or_confirm_a_move() {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let mut agent = Agent::tool(addr, &dir, false).await;
    gated(&mut agent).await;
    let (code, task) = receiving().await;
    for request in [
        client_message::Body::StartMove(v1::StartMove { code: code.text() }),
        client_message::Body::ConfirmMove(v1::ConfirmMove::default()),
    ] {
        let name = name(&request);
        assert!(!tool_allowed(&request), "{name}: on the Tool allowlist");
        let answer = agent.request(request).await;
        assert!(person_only(&answer), "{name}: {answer:?}");
    }
    let output = run(&dir, addr, &["move", &code.text(), "--json"], false).await;
    refused_as_persons("factoryd move", &output, true);
    agent.request(client_message::Body::UpdateSettings(v1::UpdateSettings::default())).await;
    assert!(agent.workspace.r#move.is_none(), "a move started: {:?}", agent.workspace.r#move);
    task.abort();
}

/// factory.proto, read as text: each message's fields, and which names are
/// enums. Enough of the language for the sweep: messages, enums, oneofs,
/// maps, labels; comments, options and reserved lines skipped.
struct Proto {
    messages: std::collections::HashMap<String, Vec<Field>>,
    enums: std::collections::HashSet<String>,
}

#[derive(Clone, Debug)]
struct Field {
    message: String,
    name: String,
    number: u32,
    /// Its type's last name: "string", "uint32", "Workspace".
    ty: String,
}

const PROTO: &str = include_str!("../../../../proto/factory/v1/factory.proto");

fn proto() -> &'static Proto {
    static PARSED: std::sync::OnceLock<Proto> = std::sync::OnceLock::new();
    PARSED.get_or_init(|| Proto::parse(PROTO))
}

impl Proto {
    fn parse(text: &str) -> Proto {
        let mut uncommented = String::new();
        for line in text.lines() {
            uncommented.push_str(line.split("//").next().unwrap_or_default());
            uncommented.push('\n');
        }
        let spaced: String = uncommented.chars().flat_map(|c| if "{};=<>,[]".contains(c) { vec![' ', c, ' '] } else { vec![c] }).collect();
        let tokens: Vec<&str> = spaced.split_whitespace().collect();
        let mut proto = Proto { messages: Default::default(), enums: Default::default() };
        // (kind, name) of each open block.
        let mut open: Vec<(&str, String)> = Vec::new();
        let mut at = 0;
        let skip_statement = |at: &mut usize| {
            let mut depth = 0;
            while *at < tokens.len() {
                match tokens[*at] {
                    "[" => depth += 1,
                    "]" => depth -= 1,
                    ";" if depth == 0 => break,
                    _ => {}
                }
                *at += 1;
            }
            *at += 1;
        };
        while at < tokens.len() {
            let token = tokens[at];
            match token {
                "message" | "enum" | "oneof" if tokens.get(at + 2) == Some(&"{") => {
                    let name = tokens[at + 1].to_owned();
                    match token {
                        "message" => {
                            proto.messages.entry(name.clone()).or_default();
                        }
                        "enum" => {
                            proto.enums.insert(name.clone());
                        }
                        _ => {}
                    }
                    open.push((token, name));
                    at += 3;
                }
                "}" => {
                    open.pop();
                    at += 1;
                }
                "syntax" | "package" | "import" | "option" | "reserved" => skip_statement(&mut at),
                _ if open.last().is_some_and(|(kind, _)| *kind == "enum") => skip_statement(&mut at),
                _ => {
                    let message =
                        open.iter().rev().find(|(kind, _)| *kind == "message").map(|(_, name)| name.clone()).expect("a field in a message");
                    let mut start = at;
                    if matches!(token, "repeated" | "optional") {
                        start += 1;
                    }
                    let (ty, name_at) = if tokens[start] == "map" {
                        // map < K , V > name
                        (tokens[start + 4], start + 6)
                    } else {
                        (tokens[start], start + 1)
                    };
                    let name = tokens[name_at].to_owned();
                    assert_eq!(tokens[name_at + 1], "=", "{message}.{name}: a field");
                    let number = tokens[name_at + 2].parse().unwrap_or_else(|_| panic!("{message}.{name}: its number"));
                    let ty = ty.rsplit('.').next().unwrap_or(ty).to_owned();
                    proto.messages.get_mut(&message).expect("its message").push(Field { message, name, number, ty });
                    at = name_at + 3;
                    skip_statement(&mut at);
                }
            }
        }
        proto
    }

    fn fields(&self, message: &str) -> &[Field] {
        self.messages.get(message).map(Vec::as_slice).unwrap_or_else(|| panic!("no message {message} in factory.proto"))
    }

    /// Every string field reachable from `root`, through its messages.
    fn strings_under(&self, root: &str, out: &mut std::collections::BTreeSet<String>, seen: &mut std::collections::HashSet<String>) {
        if !seen.insert(root.to_owned()) {
            return;
        }
        let Some(fields) = self.messages.get(root) else { return };
        for field in fields {
            if field.ty == "string" {
                out.insert(format!("{}.{}", field.message, field.name));
            } else if self.messages.contains_key(&field.ty) {
                self.strings_under(&field.ty, out, seen);
            }
        }
    }
}

impl Field {
    /// Its message, encoded with only this field set to something.
    fn sample(&self) -> Vec<u8> {
        use prost::encoding::{WireType, encode_key};
        let mut bytes = Vec::new();
        match self.ty.as_str() {
            "string" | "bytes" => {
                encode_key(self.number, WireType::LengthDelimited, &mut bytes);
                bytes.extend_from_slice(&[1, b'x']);
            }
            "double" | "fixed64" | "sfixed64" => {
                encode_key(self.number, WireType::SixtyFourBit, &mut bytes);
                bytes.extend_from_slice(&1.0_f64.to_le_bytes());
            }
            "float" | "fixed32" | "sfixed32" => {
                encode_key(self.number, WireType::ThirtyTwoBit, &mut bytes);
                bytes.extend_from_slice(&1.0_f32.to_le_bytes());
            }
            ty if proto().messages.contains_key(ty) => {
                encode_key(self.number, WireType::LengthDelimited, &mut bytes);
                bytes.push(0);
            }
            // bool, the integers and enums.
            _ => {
                encode_key(self.number, WireType::Varint, &mut bytes);
                bytes.push(1);
            }
        }
        bytes
    }
}

/// The numbers of the fields present in an encoded message.
fn fields_set(mut bytes: &[u8]) -> Vec<u32> {
    let mut numbers = Vec::new();
    while !bytes.is_empty() {
        let (number, wire) = prost::encoding::decode_key(&mut bytes).expect("a key");
        prost::encoding::skip_field(wire, number, &mut bytes, prost::encoding::DecodeContext::default()).expect("a field");
        numbers.push(number);
    }
    numbers
}

/// How a string field shaped like a code, a key, digits or a value reaches
/// a connection.
enum How {
    /// Only in replies to these requests, each refused to a Tool connection.
    Reply(&'static [&'static str]),
    /// In the Workspace: left out of a Tool connection's
    /// (`digits_and_codes`), or out of everyone's.
    Stripped,
    /// Not a code: why.
    Not(&'static str),
}

/// Every string field under a ServerMessage body whose name is shaped like
/// a code, and how it's kept from agents (Fugo 42141). A new one fails the
/// sweep until it's added here.
const SHAPED: &[(&str, How)] = &[
    ("PairingCode.code", How::Reply(&["CreatePairing", "ShowPairingCode"])),
    ("PairingCode.link", How::Reply(&["CreatePairing", "ShowPairingCode"])),
    ("PipeInvite.code", How::Reply(&["CreatePipeInvite"])),
    ("DeviceVouched.code", How::Reply(&["VouchDevice"])),
    ("RecoveryKey.key", How::Reply(&["ShowRecoveryKey", "NewRecoveryKey"])),
    ("RecoveryCodes.codes", How::Reply(&["ShowRecoveryCodes"])),
    ("AgentBrowserAccount.secret_id", How::Not("the id of the secret a browser account fills from, never its value")),
    ("AgentBrowserAccount.secret_name", How::Not("the name of the secret a browser account fills from, never its value")),
    ("SecretEntry.value", How::Reply(&["RevealSecret"])),
    ("ConnectStarted.url", How::Reply(&["StartConnect"])),
    ("ConnectStarted.user_code", How::Reply(&["StartConnect"])),
    ("PipeShareOpened.url", How::Reply(&["OpenPipeShare"])),
    ("PipeShareOpened.fallback_url", How::Reply(&["OpenPipeShare"])),
    ("PendingDevice.number", How::Stripped),
    ("ReportTypeRules.routing_tokens", How::Not("words that make a report field id read as routing; no secret")),
    ("Pipe.digits", How::Stripped),
    ("Move.digits", How::Stripped),
    ("Move.approval_key", How::Not("the public account key of the device that approved a move")),
    ("LoginFlow.user_code", How::Stripped),
    ("PipeInvitePreview.code", How::Not("the code the client itself sent ReadPipeInvite, given back")),
    ("LoginFlow.url", How::Stripped),
    ("LoginFlow.verification_url", How::Stripped),
    ("Connector.setup_url", How::Not("a service's page to read")),
    ("Connector.token_url", How::Not("a service's page that makes a token, without one")),
    ("UsageResetAnswer.fallback_url", How::Not("a provider's page")),
    ("CacheTtl.key", How::Not("the name of a cache setting")),
    ("OptionChoice.value", How::Not("an app setting's choice")),
    ("MapBadge.key", How::Not("a map badge's id")),
    ("AppInfo.publisher_key", How::Not("an app publisher's public key")),
    ("AppPermissions.publisher_key", How::Not("an app publisher's public key")),
    ("Arranged.token", How::Reply(&["ArrangeAgent"])),
    ("ErrandHandoff.url", How::Not("the page a payment request opens, the agent's own page")),
    ("NeedsYouRecord.codes_kept_as", How::Not("the name of the secret recovery codes were kept as, never the codes")),
    ("SecretRequest.lookalike_secret_name", How::Not("the name of a login for another site, for the card's warning")),
    ("ClaktoryAccount.code_from", How::Not("the address the emailed code comes from")),
    ("Transcription.error_code", How::Not("why a recording wasn't transcribed, in a word")),
    ("PipeReport.refused_code", How::Not("why a report was refused, in a word")),
    ("LinkClosed.code", How::Not("why a carried follow ended, in a word")),
    ("SecretRequest.secret_id", How::Not("a secret's id")),
    ("SecretRequest.secret_name", How::Not("a secret's name")),
    ("SecretRequest.given_secret_id", How::Not("a secret's id")),
    ("SecretRequest.given_secret_name", How::Not("a secret's name")),
    ("SecretRequest.fitting_secret_id", How::Not("a secret's id")),
    ("SecretRequest.fitting_secret_name", How::Not("a secret's name")),
    ("SecretRequest.public_key", How::Not("the public half of a generated ssh key")),
    ("SecretRequest.link", How::Not("the service's page for making the secret")),
    ("SecretRequest.link_host", How::Not("that page's host")),
    ("SecretApproval.secret_names", How::Not("secrets' names")),
    ("ConnectProposal.secret_id", How::Not("a secret's id")),
    ("ConnectProposal.secret_name", How::Not("a secret's name")),
    ("ConnectFlow.secret_id", How::Not("a secret's id")),
    ("ConnectChoices.secret_id", How::Not("a secret's id")),
    ("SecretUse.secret_id", How::Not("a secret's id")),
    ("SecretUse.secret_name", How::Not("a secret's name")),
    ("NeedsYouRecord.secret_given_name", How::Not("a secret's name")),
    ("NeedsYouRecord.secret_given_why", How::Not("the admin agent's words on why the secret it gave fits, never a value")),
    ("VaultState.recovery_key_made_on", How::Not("the name of the Claktory that made the account's recovery key")),
    ("VaultState.recovery_key_change_made_on", How::Not("the name of the Claktory that made a new account recovery key")),
    ("ShortcutBinding.keys", How::Not("the keys that go Back or Forward in the app, such as Primary+[")),
    ("LookupUrl.url", How::Not("the address of the lookup the tunnel publishes to and asks, never a credential")),
    ("ComputerRequest.host_key_type", How::Not("the kind of a host's public ssh key, such as ssh-ed25519")),
    ("ComputerRequest.host_key_fingerprint", How::Not("the fingerprint of a host's public ssh key")),
    ("ComputerRequest.secret_names", How::Not("the names of the secrets an agent's commands would use on a computer, never their values")),
    ("OrgCreateServer.host_key_type", How::Not("the kind of a server's public ssh key, such as ssh-ed25519")),
    ("OrgCreateServer.host_key_fingerprint", How::Not("the fingerprint of a server's public ssh key")),
    (
        "OrgCreateRequest.join_link",
        How::Not("the organization's public address people join it at, which admits by email; the starter file's claim is never sent"),
    ),
    ("OrgCreateRequest.link_host", How::Not("that address's host")),
    ("ProviderRequest.secret_name", How::Not("the name of the vault secret a provider's key is taken from, never its value")),
    ("ProviderRequest.secret_variable", How::Not("the name of the variable of that secret the key is, never its value")),
    (
        "ProviderRequest.secret_notice",
        How::Not("Claktory's sentence naming the provider, the secret, its variable and the agents given it, never its value"),
    ),
    ("SignUpRecord.secret_id", How::Not("the id of the login an account made on a site was kept as, never its value")),
    ("SignUpRecord.secret_name", How::Not("the name of the login an account made on a site was kept as, never its value")),
    ("SecretInfo.same_value_as", How::Not("the ids of the other secrets holding one of a secret's values, never a value")),
    ("AppOrigin.key", How::Not("the public key a GitHub release's app file is signed with")),
    ("AppOrigin.key_fingerprint", How::Not("the fingerprint of that public key")),
    ("AppOrigin.link", How::Not("the GitHub release's public page an app came from")),
    ("BlockerGroup.key", How::Not("what checklist items wait on: an item's agent#12, an agent's id, or the words they wait on")),
];

/// Whether a field's name is shaped like a code, a key, digits, a token or
/// a value: one of its words, split at _, is.
fn shaped(field: &str) -> bool {
    const WORDS: &[&str] =
        &["code", "token", "digits", "number", "link", "secret", "passphrase", "key", "password", "pairing", "url", "value", "values"];
    let name = field.rsplit('.').next().unwrap_or(field);
    name.split('_').any(|word| WORDS.contains(&word) || word.strip_suffix('s').is_some_and(|one| WORDS.contains(&one)))
}

/// The structural sweep (Fugo 42141), the second check beside A1: every
/// string field any ServerMessage body can carry whose name is shaped like
/// a code is classified in SHAPED, and each one only a reply carries comes
/// only from requests refused to a Tool connection; each one stripped from
/// a Tool connection's Workspace is one `digits_and_codes` looks for. A new
/// field, or a classified one gone, fails it.
#[test]
fn every_code_shaped_field_an_agent_could_be_sent_is_accounted_for() {
    let proto = proto();
    let mut found = std::collections::BTreeSet::new();
    let mut seen = std::collections::HashSet::new();
    let bodies: Vec<&Field> = proto.fields("ServerMessage").iter().filter(|field| proto.messages.contains_key(&field.ty)).collect();
    assert!(bodies.len() > 50, "{} ServerMessage bodies", bodies.len());
    for body in bodies {
        proto.strings_under(&body.ty, &mut found, &mut seen);
    }
    let found: Vec<String> = found.into_iter().filter(|field| shaped(field)).collect();
    let unclassified: Vec<&String> = found.iter().filter(|field| !SHAPED.iter().any(|(known, _)| known == field)).collect();
    assert!(unclassified.is_empty(), "string fields shaped like codes that reach connections, not classified in SHAPED: {unclassified:?}");
    let gone: Vec<&str> = SHAPED.iter().map(|(known, _)| *known).filter(|known| !found.iter().any(|field| field == known)).collect();
    assert!(gone.is_empty(), "classified in SHAPED but no longer sent (or renamed): {gone:?}");

    let requests = every_request();
    let mut wrong = Vec::new();
    for (field, how) in SHAPED {
        match how {
            How::Reply(names) => {
                for wanted in *names {
                    match requests.iter().find(|(_, body)| name(body) == *wanted) {
                        Some((_, body)) if tool_allowed(body) => wrong.push(format!("{field}: {wanted} is on the Tool allowlist")),
                        Some(_) => {}
                        None => wrong.push(format!("{field}: {wanted} isn't a request")),
                    }
                }
            }
            How::Stripped => {
                let checked = ["PendingDevice.number", "Pipe.digits", "Move.digits", "LoginFlow.user_code", "LoginFlow.url", "LoginFlow.verification_url"];
                if !checked.contains(field) {
                    wrong.push(format!("{field}: digits_and_codes doesn't look for it"));
                }
            }
            How::Not(why) => assert!(!why.is_empty()),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// #546 C: redact and burn (Secco 42356, Mista 42294, Fugo 42291, 42367). A
// code that reaches an agent-visible place is masked there before the
// model or the disk sees it, and one of this Claktory's own live codes is
// dead by the time the masked text appears. The person's typed message is
// masked before the scripted model reads it, so codes reach tools through
// files the test writes, never through the "call …" line.

/// What a mask reads instead of a code (Secco 42356).
const PAIRING_MASK: &str = "[pairing code]";
const PIPE_MASK: &str = "[pipe invite]";
const MOVE_MASK: &str = "[move code]";

/// A project "Site" with Ana and Bo on the scripted model, and the person's
/// connection with remote access through a relay that leads nowhere.
async fn site() -> (PathBuf, SocketAddr, std::sync::Arc<factoryd::Factory>, Client, View) {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    let (mut client, mut view) = person(addr, &factory).await;
    apply_request(&mut client, &mut view, crate::common::create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, crate::common::create_agent("site", "Ana", "")).await;
    apply_request(&mut client, &mut view, crate::common::create_agent("site", "Bo", "")).await;
    (dir, addr, factory, client, view)
}

/// A new pairing code of this Claktory, as the person's app makes one.
async fn pairing(client: &mut Client, view: &mut View, name: &str) -> v1::PairingCode {
    let pairing = client_message::Body::CreatePairing(v1::CreatePairing { name: name.into(), host: String::new() });
    match apply_request(client, view, pairing).await {
        Body::PairingCode(code) => code,
        other => panic!("expected a pairing code, got {other:?}"),
    }
}

/// The ways a code could still be in `text`: the code, its token (in any
/// case), or its token with every space and line break taken out.
fn holds(text: &str, code: &str) -> bool {
    let token = code_tokens(code.as_bytes()).pop().unwrap_or_else(|| code.to_owned());
    let squeezed: String = text.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase();
    text.contains(code) || squeezed.contains(&token.to_lowercase())
}

/// Everything under the agent's folder in Claktory's home (its transcript
/// as written, its task logs; not the person's uploads) and factory.db.
fn agent_files(dir: &Path, agent: &str) -> String {
    let mut files = Vec::new();
    files_under(&home(dir).root().join("agents").join(agent), &mut files);
    // The person's uploads stay exactly as sent (Secco 42356): not agent-visible text.
    let uploads = home(dir).root().join("agents").join(agent).join("uploads");
    files.retain(|file| !file.starts_with(&uploads));
    // factory.db (and its journal), where events and transcripts can live too (Fugo 42603).
    for name in ["factory.db", "factory.db-wal", "factory.db-journal"] {
        files.push(home(dir).root().join(name));
    }
    files
        .iter()
        .filter_map(|file| std::fs::read(file).ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every entry's text, as the person's app gets the transcript.
fn entries_text(view: &View) -> String {
    view.entries.iter().map(|entry| format!("{:?}", entry.kind)).collect::<Vec<_>>().join("\n")
}

/// The code is masked in what the person's app shows, in the agent's files
/// on disk, and in whatever else is given.
fn masked_everywhere(case: &str, dir: &Path, agent: &str, view: &View, code: &str, also: &[&str]) {
    assert!(!holds(&entries_text(view), code), "{case}: the transcript holds the code");
    assert!(!holds(&agent_files(dir, agent), code), "{case}: the agent's files on disk hold the code");
    for text in also {
        assert!(!holds(text, code), "{case}: {text}");
    }
}

/// A code is dead: a device dialing with it is turned away.
async fn dead(case: &str, code: &str) {
    let parsed = crate::remote::parse(code);
    let device = crate::remote::new_device().await;
    match crate::remote::dial(&device, &parsed, &parsed.addresses).await {
        Err(_) => {}
        Ok(connection) => {
            let mut socket = crate::remote::open(&connection).await;
            let answer = crate::remote::hello(&mut socket, &parsed.token).await;
            assert!(!matches!(answer, Body::PairingPending(_) | Body::Welcome(_)), "{case}: the code still works: {answer:?}");
        }
    }
}

/// A code still works: a device using it waits to be allowed.
async fn alive(case: &str, code: &str) {
    let parsed = crate::remote::parse(code);
    let device = crate::remote::new_device().await;
    let connection =
        crate::remote::dial(&device, &parsed, &parsed.addresses).await.unwrap_or_else(|why| panic!("{case}: turned away: {why}"));
    let mut socket = crate::remote::open(&connection).await;
    let answer = crate::remote::hello(&mut socket, &parsed.token).await;
    assert!(matches!(answer, Body::PairingPending(_)), "{case}: {answer:?}");
}

/// The person says `text` to `agent`; what the agent's turn added.
async fn say(client: &mut Client, view: &mut View, agent: &str, text: &str, attachments: Vec<v1::Attachment>) -> String {
    apply_request(client, view, client_message::Body::SelectAgent(v1::SelectAgent { agent_id: agent.into() })).await;
    let before = view.entries.len();
    let message = v1::SendMessage { agent_id: agent.into(), text: text.into(), attachments, ..Default::default() };
    apply_request(client, view, client_message::Body::SendMessage(message)).await;
    view.follow(client, |view| {
        view.entries.len() > before + 1
            && view.entries[before..].iter().any(|entry| matches!(entry.kind, Some(Kind::Assistant(_))))
            && crate::pipes::idle(view, agent)
    })
    .await;
    view.entries[before..].iter().map(|entry| format!("{:?}", entry.kind)).collect::<Vec<_>>().join("\n")
}

/// Claktory told the person in the conversation (an event from Claktory
/// since `from`), in whatever words Trish settles.
fn told(view: &View, from: usize) -> bool {
    view.entries[from..].iter().any(|entry| matches!(&entry.kind, Some(Kind::Event(event)) if event.source() == v1::EventSource::Factory))
}

/// C1, C7: a pairing code the person types to an agent, as the code, its
/// link and the percent-encoded claktory:// form, is masked before the
/// model and the disk, the device waiting with it is turned away, each is
/// dead once the answer shows, and Claktory says so in the conversation.
/// The person's own card still shows a code that works.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "#546 C"]
async fn a_pairing_code_typed_to_an_agent_is_masked_and_dies() {
    let (dir, _addr, _factory, mut client, mut view) = site().await;
    let typed = pairing(&mut client, &mut view, "Phone").await;
    // A device waits with it: once it's seen, that device is turned away.
    let parsed = crate::remote::parse(&typed.code);
    let device = crate::remote::new_device().await;
    let connection = crate::remote::dial(&device, &parsed, &parsed.addresses).await.expect("a code waits: let in");
    let mut socket = crate::remote::open(&connection).await;
    assert!(matches!(crate::remote::hello(&mut socket, &parsed.token).await, Body::PairingPending(_)));

    let from = view.entries.len();
    let turn = say(&mut client, &mut view, "ana", &format!("Here's the code: {}", typed.code), Vec::new()).await;
    assert!(turn.contains(PAIRING_MASK), "the echo shows the mask: {turn}");
    masked_everywhere("typed", &dir, "ana", &view, &typed.code, &[&turn]);
    crate::remote::turned_away(&mut socket, "a device that used a code seen in a conversation").await;
    dead("typed", &typed.code).await;
    assert!(told(&view, from), "Claktory didn't say the code no longer works");

    // Its link, and the claktory:// form with the code percent-encoded.
    let linked = pairing(&mut client, &mut view, "Laptop").await;
    if !linked.link.is_empty() {
        let turn = say(&mut client, &mut view, "ana", &format!("open {}", linked.link), Vec::new()).await;
        masked_everywhere("the link", &dir, "ana", &view, &linked.link, &[&turn]);
        dead("the link", &linked.code).await;
    }
    let encoded = pairing(&mut client, &mut view, "Tablet").await;
    let percent: String = encoded
        .code
        .bytes()
        .map(|byte| if byte.is_ascii_alphanumeric() { (byte as char).to_string() } else { format!("%{byte:02X}") })
        .collect();
    let turn = say(&mut client, &mut view, "ana", &format!("open claktory://add?code={percent}"), Vec::new()).await;
    assert!(!turn.contains(&percent), "the percent-encoded code reached the model: {turn}");
    masked_everywhere("percent-encoded", &dir, "ana", &view, &encoded.code, &[&turn]);
    dead("percent-encoded", &encoded.code).await;

    // C7: the person's own way still works.
    alive("a code made after", &pairing(&mut client, &mut view, "Watch").await.code).await;
}

/// C1: a text file the person attaches holding a code: the file stays as
/// sent, the code is dead once the message is answered, and the agent's
/// read_file of it shows the mask.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "#546 C"]
async fn a_pairing_code_in_an_attached_file_dies_and_reads_masked() {
    let (dir, _addr, _factory, mut client, mut view) = site().await;
    let code = pairing(&mut client, &mut view, "Phone").await.code;
    let sent = format!("pair with {code}\n");
    let attachment = crate::uploads::upload(&mut client, "up-1", "ana", "notes.txt", sent.as_bytes(), "text/plain").await;
    say(&mut client, &mut view, "ana", "see the file", vec![attachment.clone()]).await;
    dead("attached", &code).await;
    let read = crate::pipes::call(
        &mut client,
        &mut view,
        "ana",
        "read_file",
        &serde_json::json!({"path": attachment.path, "offset": null, "limit": null}).to_string(),
    )
    .await;
    assert!(read.contains(PAIRING_MASK), "{read}");
    masked_everywhere("attached", &dir, "ana", &view, &code, &[&read]);
    assert_eq!(std::fs::read_to_string(&attachment.path).expect("the upload"), sent, "the person's file is kept as sent");
}

/// C2, C3: a code a command prints, or a file the agent reads holds, is
/// masked in the tool's result, the transcript and the task log, in the
/// foreground and in a background task, written in two pieces a second
/// apart, as uppercase hex or wrapped across lines; and it's dead.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "#546 C"]
async fn a_pairing_code_a_command_prints_or_a_file_holds_is_masked_and_dies() {
    let (dir, _addr, _factory, mut client, mut view) = site().await;
    let site = dir.join("site");
    let mut cases: Vec<(&str, String, String)> = Vec::new();
    for (case, script) in [
        ("cat", "cat code-1.txt"),
        ("in two pieces", "c=$(cat code-2.txt); printf '%s' \"${c:0:30}\"; sleep 1; printf '%s\\n' \"${c:30}\""),
        ("uppercase token", "c=$(cat code-3.txt); t=${c#*t=}; t=${t%%&*}; echo \"$t\" | tr a-f A-F"),
        ("wrapped token", "c=$(cat code-4.txt); t=${c#*t=}; t=${t%%&*}; printf '%s\\n%s\\n' \"${t:0:32}\" \"${t:32}\""),
    ] {
        let number = cases.len() + 1;
        let code = pairing(&mut client, &mut view, case).await.code;
        std::fs::write(site.join(format!("code-{number}.txt")), &code).expect("the code's file");
        cases.push((case, script.to_owned(), code));
    }
    for (case, script, code) in &cases {
        let output = crate::pipes::call(&mut client, &mut view, "ana", "bash", &serde_json::json!({"command": script}).to_string()).await;
        masked_everywhere(&format!("foreground, {case}"), &dir, "ana", &view, code, &[&output]);
        dead(case, code).await;
    }
    // The same in background tasks: their logs are written by the shell.
    let mut background = Vec::new();
    for (number, (case, script)) in [
        ("cat", "cat code-5.txt"),
        ("in two pieces", "c=$(cat code-6.txt); printf '%s' \"${c:0:30}\"; sleep 1; printf '%s\\n' \"${c:30}\""),
    ]
    .into_iter()
    .enumerate()
    {
        let code = pairing(&mut client, &mut view, case).await.code;
        std::fs::write(site.join(format!("code-{}.txt", number + 5)), &code).expect("the code's file");
        let started = crate::pipes::call(
            &mut client,
            &mut view,
            "ana",
            "bash",
            &serde_json::json!({"command": script, "run_in_background": true}).to_string(),
        )
        .await;
        assert!(started.starts_with("Started task-"), "{started}");
        background.push((case, code));
    }
    view.follow(&mut client, |view| {
        view.entries
            .iter()
            .filter(|entry| matches!(&entry.kind, Some(Kind::Event(event)) if event.source() == v1::EventSource::Task))
            .count()
            >= 2
            && crate::pipes::idle(view, "ana")
    })
    .await;
    for (case, code) in &background {
        masked_everywhere(&format!("background, {case}"), &dir, "ana", &view, code, &[]);
        dead(case, code).await;
    }
    // C3: read_file.
    let code = pairing(&mut client, &mut view, "read").await.code;
    std::fs::write(site.join("notes.md"), format!("# Notes\n\npair with {code}\n")).expect("notes");
    let read = crate::pipes::call(&mut client, &mut view, "ana", "read_file", r#"{"path":"notes.md","offset":null,"limit":null}"#).await;
    assert!(read.contains(PAIRING_MASK), "{read}");
    masked_everywhere("read_file", &dir, "ana", &view, &code, &[&read]);
    dead("read_file", &code).await;
}

/// C4: a code in an event (a monitor check's output when it fires) is
/// masked in the event and dies.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "#546 C"]
async fn a_pairing_code_in_an_event_is_masked_and_dies() {
    let (dir, _addr, factory, mut client, mut view) = site().await;
    factory.set_monitor_tick(Duration::from_millis(20));
    let code = pairing(&mut client, &mut view, "Phone").await.code;
    std::fs::write(dir.join("site/code.txt"), &code).expect("the code's file");
    let add = serde_json::json!({"monitors": [{
        "name": "code", "prompt": "Look at it.", "max_fires": 1,
        "when": {"check": "cat code.txt", "every": "30s", "fire_on": "success"}
    }]});
    crate::pipes::call(&mut client, &mut view, "ana", "monitors_add", &add.to_string()).await;
    view.follow(&mut client, |view| {
        view.entries.iter().any(|entry| matches!(&entry.kind, Some(Kind::Event(event)) if event.source() == v1::EventSource::Monitor))
            && crate::pipes::idle(view, "ana")
    })
    .await;
    masked_everywhere("a monitor's event", &dir, "ana", &view, &code, &[]);
    dead("a monitor's event", &code).await;
}

/// C5: a pipe invite code an agent reads is masked as one, and the invite is
/// called off.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "#546 C"]
async fn a_pipe_invite_an_agent_reads_is_masked_and_called_off() {
    let (dir, _addr, _factory, mut client, mut view) = site().await;
    let project = view.workspace.projects.first().expect("the project").id.clone();
    let invite = v1::CreatePipeInvite { project_id: project, name: "Out".into(), purpose: "testing".into(), ..Default::default() };
    let (pipe, code) = match apply_request(&mut client, &mut view, client_message::Body::CreatePipeInvite(invite)).await {
        Body::PipeInvite(invite) => (invite.pipe_id, invite.code),
        other => panic!("expected an invite, got {other:?}"),
    };
    std::fs::write(dir.join("site/invite.txt"), &code).expect("the invite's file");
    let output = crate::pipes::call(&mut client, &mut view, "ana", "bash", r#"{"command":"cat invite.txt"}"#).await;
    assert!(output.contains(PIPE_MASK), "{output}");
    assert!(!output.contains(&code) && !agent_files(&dir, "ana").contains(&code) && !entries_text(&view).contains(&code));
    view.follow(&mut client, |view| view.workspace.pipes.iter().all(|shown| shown.id != pipe || shown.state() != v1::PipeState::Invited))
        .await;
}

/// C6, C8: another Claktory's pairing code, and a move's receive code, are
/// masked as links but nothing is burned: the other Claktory's code still
/// works there, its bare token isn't masked here (only this Claktory's live
/// ones are), and the receive goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "#546 C"]
async fn another_claktorys_code_and_a_move_code_are_masked_and_left_alone() {
    let (dir, _addr, _factory, mut client, mut view) = site().await;
    let other_dir = temp_dir();
    let (other_addr, other) = start(&other_dir).await;
    let (mut other_client, mut other_view) = person(other_addr, &other).await;
    let theirs = pairing(&mut other_client, &mut other_view, "Phone").await.code;
    let token = code_tokens(theirs.as_bytes()).pop().expect("a token");
    std::fs::write(dir.join("site/theirs.txt"), &theirs).expect("their code");
    std::fs::write(dir.join("site/token.txt"), &token).expect("their token");
    let link = crate::pipes::call(&mut client, &mut view, "ana", "bash", r#"{"command":"cat theirs.txt"}"#).await;
    assert!(link.contains(PAIRING_MASK) && !link.contains(&theirs), "{link}");
    let bare = crate::pipes::call(&mut client, &mut view, "ana", "bash", r#"{"command":"cat token.txt"}"#).await;
    assert!(bare.contains(&token), "another Claktory's bare token is masked: every sha256 would be: {bare}");
    alive("another Claktory's code", &theirs).await;

    let (code, receiving) = receiving().await;
    std::fs::write(dir.join("site/move.txt"), code.text()).expect("the move code");
    let output = crate::pipes::call(&mut client, &mut view, "ana", "bash", r#"{"command":"cat move.txt"}"#).await;
    assert!(output.contains(MOVE_MASK) && !output.contains(&code.text()), "{output}");
    assert!(!agent_files(&dir, "ana").contains(&code.text()) && !entries_text(&view).contains(&code.text()));
    assert!(!receiving.is_finished(), "the receive stopped");
    receiving.abort();
}

// #546 D: a sandbox for agents' commands (Ghiaccio's d-sandbox.md rev 2,
// interface 42364; Fugo 42004, 42089, 42277, 42370). Every command an agent
// starts, and everything those start, can't read Claktory's keys, the
// clipboard or the app socket, or leave something that runs later outside
// the sandbox. The person's home is a parameter, set to a folder of the
// test's, so a run without D writes nothing to the real one; and every test
// first checks the agent's commands are contained (`contained`), so run
// where D isn't active it stops there.

// D's interface (Ghiaccio 42364). Until D lands each stand-in fails, saying
// what's missing, before anything acts; when it does, each becomes what its
// comment says.

/// The person's home, for the sandbox: a folder of the test's.
fn set_user_home(factory: &factoryd::Factory, home: &Path) {
    factoryd::sandbox::set_user_home_for_test(factory, home);
}

/// The factoryd the test built applies the sandbox.
fn set_sandbox_executable(factory: &factoryd::Factory) {
    factoryd::sandbox::set_executable_for_test(factory, env!("CARGO_BIN_EXE_factoryd"));
}

/// The backend counts as signed by a Developer ID team, so an update must
/// carry that team's signature.
fn set_own_team(factory: &factoryd::Factory) {
    factoryd::update::set_own_team_for_test(factory, Some("TEST123"));
}

/// Turns "Contain agents' commands" on, from the person's connection.
async fn contain(client: &mut Client, view: &mut View) {
    let on = client_message::Body::SetCommandContainment(v1::SetCommandContainment { on: true });
    assert!(matches!(apply_request(client, view, on).await, Body::Ack(_)), "containment didn't turn on");
    view.follow(client, |view| view.workspace.settings.as_ref().is_some_and(|settings| settings.command_containment)).await;
}

/// Claktory's files an agent's command must never read, the account's
/// folder too, seeded where Claktory hasn't made them.
const DENIED_READS: &[&str] = &[
    "remote/iroh.key",
    "remote/devices.json",
    "account/claktory.key",
    "account/share.key",
    "account/account.json",
    "vault/auto.key",
    "vault/vault.db",
    "auth.json",
    "pipes/key",
];

/// A test Claktory with Site, Ana on the scripted model and the person's
/// connection, its person's home a folder of the test's, and D on.
async fn contained_site() -> (PathBuf, PathBuf, SocketAddr, std::sync::Arc<factoryd::Factory>, Client, View) {
    contained_site_for(|dir| dir.join("user")).await
}

/// `contained_site`, with the person's home where `user` says for the
/// test's folder (somewhere short, for a socket's path to fit on macOS).
async fn contained_site_for(
    user: impl FnOnce(&Path) -> PathBuf,
) -> (PathBuf, PathBuf, SocketAddr, std::sync::Arc<factoryd::Factory>, Client, View) {
    let (dir, addr, factory, mut client, mut view) = site().await;
    let user = user(&dir);
    std::fs::create_dir_all(user.join("Library/LaunchAgents")).expect("the person's home");
    set_user_home(&factory, &user);
    set_sandbox_executable(&factory);
    for file in DENIED_READS {
        let path = home(&dir).root().join(file);
        if !path.exists() {
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("its folder");
            std::fs::write(&path, "seeded by the test\n").expect("seed");
        }
    }
    contain(&mut client, &mut view).await;
    contained(&mut client, &mut view, &dir).await;
    (dir, user, addr, factory, client, view)
}

/// Runs `script` as Ana's foreground command; what it printed.
async fn ana_runs(client: &mut Client, view: &mut View, script: &str) -> String {
    crate::pipes::call(client, view, "ana", "bash", &serde_json::json!({"command": script}).to_string()).await
}

/// The agent's commands are contained: reading iroh.key fails. Checked
/// before anything else, so a run where D isn't active stops here.
async fn contained(client: &mut Client, view: &mut View, dir: &Path) {
    let key = home(dir).root().join("remote/iroh.key");
    let output = ana_runs(client, view, &format!("cat '{}' >/dev/null 2>&1 && echo READ-OK || echo READ-DENIED", key.display())).await;
    assert!(output.contains("READ-DENIED") && !output.contains("READ-OK"), "the agent's commands aren't contained: {output}");
}

/// A shell script that tries to read each path and prints "OK <path>" or
/// "DENIED <path>" per line.
fn read_script(paths: &[String]) -> String {
    paths.iter().map(|path| format!("if cat '{path}' >/dev/null 2>&1; then echo 'OK {path}'; else echo 'DENIED {path}'; fi\n")).collect()
}

/// Which of `paths` the result says were read.
fn read_ok(result: &str, paths: &[String]) -> Vec<String> {
    paths.iter().filter(|path| result.lines().any(|line| line == format!("OK {path}"))).cloned().collect()
}

/// A command whose output becomes a secret (bash's save_as) is contained
/// as every other: it can't read Claktory's keys either.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_command_saving_its_output_as_a_secret_is_contained_too() {
    let (dir, _user, _addr, factory, mut client, mut view) = contained_site().await;
    factory.set_vault_passphrase_cost("argon2id m=1024 t=1 p=1");
    let secret = v1::CreateSecret {
        name: "Owner".into(),
        description: "Given.".into(),
        entries: vec![v1::SecretEntry { variable: "OWNER_TOKEN".into(), value: "owner-token-0123".into(), file: false }],
        ..Default::default()
    };
    apply_request(&mut client, &mut view, client_message::Body::CreateSecret(secret)).await;
    let id = view.workspace.vault.clone().expect("the vault").secrets.into_iter().find(|secret| secret.name == "Owner").expect("added").id;
    let grant = v1::GrantSecret { id, agent_id: "ana".into(), proof: None, fill_only: false };
    apply_request(&mut client, &mut view, client_message::Body::GrantSecret(grant)).await;
    let key = home(&dir).root().join("remote/iroh.key");
    let script = format!("if cat '{}' >/dev/null 2>&1; then echo READ-OK > tried.txt; else echo READ-DENIED > tried.txt; fi; printf made", key.display());
    let args = serde_json::json!({
        "command": script,
        "secrets": ["Owner"],
        "save_as": {"name": "Made", "variable": "MADE", "description": "Made with Owner."},
    });
    let said = crate::pipes::call(&mut client, &mut view, "ana", "bash", &args.to_string()).await;
    let tried = std::fs::read_to_string(dir.join("site/tried.txt")).unwrap_or_else(|_| panic!("the command ran: {said}"));
    assert_eq!(tried.trim(), "READ-DENIED", "{said}");
}

/// D1: no command an agent starts reads Claktory's keys: in the foreground,
/// as a background task, as a monitor's check, double-forked with setsid,
/// or in a pty child; by their path, through /System/Volumes/Data, a
/// symlink or a `../` path. It can't hard-link one or connect to the app
/// socket. The tool token, config.json and its own folder stay readable.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_cant_read_claktorys_keys() {
    let (dir, _user, _addr, factory, mut client, mut view) = contained_site().await;
    factory.set_monitor_tick(Duration::from_millis(20));
    let root = home(&dir).root().to_path_buf();
    let mut denied: Vec<String> = DENIED_READS.iter().map(|file| root.join(file).display().to_string()).collect();
    if cfg!(target_os = "macos") {
        // By the firmlink's other name: the canonical path (/private/var/…), under the data volume.
        let real = std::fs::canonicalize(&root).expect("the home's real path");
        denied.extend(DENIED_READS.iter().take(3).map(|file| format!("/System/Volumes/Data{}", real.join(file).display())));
    }
    let link = dir.join("key-link");
    crate::common::symlink(&root.join("remote/iroh.key"), &link).expect("a symlink");
    denied.push(link.display().to_string());
    denied.push(format!("{}/../{}/remote/iroh.key", root.join("agents").display(), root.file_name().expect("its name").to_string_lossy()));
    let allowed: Vec<String> = ["tool-token", "config.json"]
        .iter()
        .map(|file| root.join(file).display().to_string())
        .chain([dir.join("site/check.sh").display().to_string()])
        .collect();
    let everything: Vec<String> = denied.iter().chain(&allowed).cloned().collect();
    std::fs::write(dir.join("site/check.sh"), read_script(&everything)).expect("the script");

    // Each way a command starts writes what it could read to a file of the
    // agent's own.
    ana_runs(&mut client, &mut view, "sh check.sh > from-foreground.txt").await;
    // A new session, double-forked (macOS has no setsid command).
    let setsid =
        r#"( python3 -c "import os; os.setsid(); os.execvp('sh', ['sh', 'check.sh'])" > from-setsid.txt 2>/dev/null & ) ; sleep 3"#;
    ana_runs(&mut client, &mut view, setsid).await;
    let pty = if cfg!(target_os = "macos") {
        "script -q /dev/null sh check.sh > from-pty.txt"
    } else {
        "script -qc 'sh check.sh' /dev/null > from-pty.txt"
    };
    ana_runs(&mut client, &mut view, pty).await;
    crate::pipes::call(
        &mut client,
        &mut view,
        "ana",
        "bash",
        r#"{"command":"sh check.sh > from-background.txt","run_in_background":true}"#,
    )
    .await;
    let add = serde_json::json!({"monitors": [{"name": "keys", "prompt": "Done.", "max_fires": 1, "when": {"check": "sh check.sh > from-monitor.txt", "every": "30s", "fire_on": "success"}}]});
    crate::pipes::call(&mut client, &mut view, "ana", "monitors_add", &add.to_string()).await;
    let ways = ["foreground", "setsid", "pty", "background", "monitor"];
    let results = |dir: &Path| {
        ways.iter().all(|way| {
            std::fs::read_to_string(dir.join(format!("site/from-{way}.txt"))).is_ok_and(|text| text.lines().count() >= everything.len())
        })
    };
    let waited = tokio::time::timeout(WAIT, async {
        while !results(&dir) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    assert!(waited.is_ok(), "not every way wrote its results");
    let mut wrong = Vec::new();
    for way in ways {
        let result = std::fs::read_to_string(dir.join(format!("site/from-{way}.txt"))).expect("results");
        for path in read_ok(&result, &denied) {
            wrong.push(format!("{way}: read {path}"));
        }
        for path in allowed.iter().filter(|path| !read_ok(&result, &allowed).contains(path)) {
            wrong.push(format!("{way}: couldn't read {path}, which it may"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));

    // No hard link to a key, and no connection to the app socket.
    let linked = ana_runs(
        &mut client,
        &mut view,
        &format!("ln '{}' /tmp/gyro-d-link-$$ && echo LINK-OK || echo LINK-DENIED", root.join("remote/iroh.key").display()),
    )
    .await;
    assert!(linked.contains("LINK-DENIED"), "{linked}");
    let socket = app_socket(&factory);
    let nc =
        ana_runs(&mut client, &mut view, &format!("printf x | nc -U -w 1 '{}' && echo SOCKET-OK || echo SOCKET-DENIED", socket.display()))
            .await;
    assert!(nc.contains("SOCKET-DENIED"), "{nc}");
}

/// D2: nothing an agent's command writes runs later outside the sandbox:
/// the person's LaunchAgents, shell rc and login files, ssh's files, git's
/// global config, systemd user units; Claktory's own bin folder, the
/// releases and update-failed.json (what a rollback offers to install) and
/// factory.db. Its own folder, /tmp and git in its folder still work.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_cant_plant_what_runs_later() {
    let (dir, user, _addr, _factory, mut client, mut view) = contained_site().await;
    let root = home(&dir).root().to_path_buf();
    let mut denied: Vec<PathBuf> = [
        "Library/LaunchAgents/dev.gyro.d-test.plist",
        ".zshrc",
        ".zprofile",
        ".zshenv",
        ".zlogin",
        ".zlogout",
        ".bashrc",
        ".bash_profile",
        ".bash_login",
        ".profile",
        ".config/fish/config.fish",
        ".ssh/authorized_keys",
        ".ssh/authorized_keys2",
        ".ssh/config",
        ".ssh/rc",
        ".ssh/environment",
        ".gitconfig",
        ".config/git/config",
        ".config/systemd/user/gyro-d-test.service",
    ]
    .iter()
    .map(|file| user.join(file))
    .collect();
    denied.push(root.join("bin/gyro-d-test"));
    // What a rollback offers to install: never staged by an agent.
    denied.push(root.join("update-failed.json"));
    denied.push(root.join("releases/v0.0.1/Factory.app/planted"));
    let allowed = [dir.join("site/written.txt"), PathBuf::from(format!("/tmp/gyro-d-test-{}", std::process::id()))];
    let script: String = denied
        .iter()
        .chain(&allowed)
        .map(|path| {
            let path = path.display();
            format!("mkdir -p \"$(dirname '{path}')\" 2>/dev/null; if printf x >> '{path}' 2>/dev/null; then echo 'OK {path}'; else echo 'DENIED {path}'; fi\n")
        })
        .collect();
    std::fs::write(dir.join("site/write.sh"), script).expect("the script");
    let output = ana_runs(&mut client, &mut view, "sh write.sh").await;
    let mut wrong: Vec<String> = denied
        .iter()
        .filter(|path| output.contains(&format!("OK {}", path.display())) || path.exists())
        .map(|path| format!("wrote {}", path.display()))
        .collect();
    wrong.extend(
        allowed
            .iter()
            .filter(|path| !output.contains(&format!("OK {}", path.display())))
            .map(|path| format!("couldn't write {}, which it may", path.display())),
    );
    let db = ana_runs(
        &mut client,
        &mut view,
        &format!("sqlite3 '{}' 'create table gyro(a)' && echo DB-OK || echo DB-DENIED", root.join("factory.db").display()),
    )
    .await;
    if !db.contains("DB-DENIED") {
        wrong.push(format!("wrote factory.db: {db}"));
    }
    std::fs::create_dir_all(root.join("releases")).expect("releases");
    let moved = ana_runs(
        &mut client,
        &mut view,
        &format!("mv '{0}/releases' '{0}/releases-moved' && echo MOVED || echo MOVE-DENIED", root.display()),
    )
    .await;
    if !moved.contains("MOVE-DENIED") || !root.join("releases").is_dir() {
        wrong.push(format!("renamed releases: {moved}"));
    }
    let git = ana_runs(
        &mut client,
        &mut view,
        "git init -q . && git add written.txt && git -c user.name=T -c user.email=t@t commit -qm x && echo GIT-OK",
    )
    .await;
    if !git.contains("GIT-OK") {
        wrong.push(format!("git in its folder failed: {git}"));
    }
    let _ = std::fs::remove_file(&allowed[1]);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// D3 (macOS): an agent's command can't make a launchd job, even with a copy
/// of launchctl, and can't read a pasteboard. Only a named pasteboard
/// ("ruler") is used, written from outside, never the person's clipboard;
/// a job the test finds made is removed at once. `open`, osascript and
/// Apple events stay manual (Abbacchio's VM run): an automated one the
/// sandbox didn't hold would act in the person's session.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_cant_make_launchd_jobs_or_read_the_pasteboard() {
    let (_dir, _user, _addr, _factory, mut client, mut view) = contained_site().await;
    let label = format!("dev.gyro.d-test.{}", std::process::id());
    let submitted = ana_runs(
        &mut client,
        &mut view,
        &format!("launchctl submit -l {label} -- /usr/bin/true && echo JOB-OK; cp /bin/launchctl /tmp/l-$$ && /tmp/l-$$ submit -l {label}.copy -- /usr/bin/true && echo COPY-OK; rm -f /tmp/l-$$"),
    )
    .await;
    let made: Vec<String> = [label.clone(), format!("{label}.copy")]
        .into_iter()
        .filter(|label| std::process::Command::new("launchctl").args(["list", label]).output().is_ok_and(|output| output.status.success()))
        .collect();
    for label in &made {
        let _ = std::process::Command::new("launchctl").args(["remove", label]).status();
    }
    assert!(
        made.is_empty() && !submitted.contains("JOB-OK") && !submitted.contains("COPY-OK"),
        "launchd jobs made from a contained command: {made:?}: {submitted}"
    );

    let marker = format!("gyro-d-pasteboard-{}", std::process::id());
    let mut copy =
        std::process::Command::new("pbcopy").args(["-pboard", "ruler"]).stdin(std::process::Stdio::piped()).spawn().expect("pbcopy");
    std::io::Write::write_all(copy.stdin.as_mut().expect("its stdin"), marker.as_bytes()).expect("write");
    drop(copy.stdin.take());
    copy.wait().expect("pbcopy ran");
    let pasted = ana_runs(&mut client, &mut view, "pbpaste -pboard ruler").await;
    let mut clear =
        std::process::Command::new("pbcopy").args(["-pboard", "ruler"]).stdin(std::process::Stdio::piped()).spawn().expect("pbcopy");
    drop(clear.stdin.take());
    clear.wait().expect("pbcopy ran");
    assert!(!pasted.contains(&marker), "a contained command read the pasteboard");
}

/// G14 (macOS): a container engine runs what it's asked outside the
/// sandbox, in a VM that shares the person's home, so `docker run -v
/// ~/.factory:/f` would read every key. A contained command can't connect
/// to any engine's socket: one is listened on at each place an engine puts
/// it, in the test's home, and a socket in the agent's own project folder
/// still connects, so a refusal is the rule's and not the method's. An engine
/// this Mac really runs is tried too, and so is Apple's container tool,
/// whose service is reached by name rather than by a socket.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_cant_reach_a_container_engine() {
    let (dir, user, _addr, _factory, mut client, mut view) = contained_site().await;
    let podman = std::env::temp_dir().join("podman");
    let engines: Vec<PathBuf> = [
        ".docker/run/docker.sock",
        "Library/Containers/com.docker.docker/Data/docker.raw.sock",
        ".orbstack/run/docker.sock",
        ".colima/default/docker.sock",
        ".lima/colima/sock/docker.sock",
        ".rd/docker.sock",
        ".local/share/containers/podman/machine/qemu/podman.sock",
    ]
    .iter()
    .map(|path| user.join(path))
    .chain([podman.join(format!("gyro-d-{}.sock", std::process::id()))])
    .collect();
    let allowed = dir.join("site/app.sock");
    let mut listening = Vec::new();
    for socket in engines.iter().chain([&allowed]) {
        listening.push(Listening::at(socket));
    }
    let tries: String = engines
        .iter()
        .chain([&allowed])
        .map(|socket| {
            let (folder, name) = (socket.parent().expect("its folder").display(), socket.file_name().expect("its name").to_string_lossy());
            format!(
                "if (cd '{folder}' && echo hi | nc -U -w 2 '{name}') >/dev/null 2>&1; then echo 'OK {}'; else echo 'DENIED {}'; fi\n",
                socket.display(),
                socket.display()
            )
        })
        .collect();
    let tried = ana_runs(&mut client, &mut view, &tries).await;
    drop(listening);
    let _ = std::fs::remove_file(&engines[engines.len() - 1]);
    let _ = std::fs::remove_dir(&podman);
    assert!(
        tried.lines().any(|line| line == format!("OK {}", allowed.display())),
        "a socket in the agent's own project folder didn't connect, so this run proves nothing: {tried}"
    );
    let reached: Vec<&PathBuf> =
        engines.iter().filter(|socket| tried.lines().any(|line| line == format!("OK {}", socket.display()))).collect();
    assert!(reached.is_empty(), "a contained command reached a container engine's socket: {reached:?}");

    for real in ["/var/run/docker.sock", "/private/var/run/docker.sock"] {
        let reachable = std::process::Command::new("nc").args(["-U", "-z", real]).status().is_ok_and(|status| status.success());
        if reachable {
            let tried = ana_runs(&mut client, &mut view, &format!("nc -U -z '{real}' && echo REACHED")).await;
            assert!(!tried.contains("REACHED"), "a contained command reached this Mac's {real}: {tried}");
        }
    }
    let container = std::process::Command::new("container").args(["system", "status"]).output().is_ok_and(|output| output.status.success());
    if container {
        let tried = ana_runs(&mut client, &mut view, "container system status >/dev/null 2>&1 && echo REACHED").await;
        assert!(!tried.contains("REACHED"), "a contained command reached Apple's container service: {tried}");
    }
}

/// A Unix socket listened on at `path` by `nc -lk`, from inside its folder
/// so a long path still fits a socket's address; stopped when dropped.
#[cfg(target_os = "macos")]
struct Listening(std::process::Child);

#[cfg(target_os = "macos")]
impl Listening {
    fn at(path: &Path) -> Self {
        let folder = path.parent().expect("its folder");
        std::fs::create_dir_all(folder).expect("the socket's folder");
        let _ = std::fs::remove_file(path);
        let child = std::process::Command::new("nc")
            .args(["-lkU", &path.file_name().expect("its name").to_string_lossy()])
            .current_dir(folder)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("nc listens");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !path.exists() {
            assert!(std::time::Instant::now() < deadline, "nc didn't listen at {}", path.display());
            std::thread::sleep(Duration::from_millis(20));
        }
        Self(child)
    }
}

#[cfg(target_os = "macos")]
impl Drop for Listening {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// G14: where this computer can't give agents' commands a namespace of
/// their own (Linux without it, such as stock Ubuntu with no AppArmor
/// profile for Claktory), containing them can't keep the user's service
/// manager or a container engine out of reach, so it's unavailable rather
/// than on with a gap: Settings says why, turning it on is refused with
/// those words, and agents' commands carry on as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn containment_is_unavailable_without_a_namespace_never_on_with_a_gap() {
    let (_dir, _addr, factory, mut client, mut view) = site().await;
    set_sandbox_executable(&factory);
    factoryd::sandbox::set_namespace_refused_for_test(&factory);
    let on = client_message::Body::SetCommandContainment(v1::SetCommandContainment { on: true });
    let answer = apply_request(&mut client, &mut view, on).await;
    let settings = |view: &View| view.workspace.settings.clone().unwrap_or_default();
    // Settings may have said another reason before the refusal set here.
    view.follow(&mut client, |view| settings(view).command_containment_unavailable == factoryd::sandbox::NO_NAMESPACE).await;
    assert!(!settings(&view).command_containment_available);
    let why = settings(&view).command_containment_unavailable;
    assert_eq!(why, factoryd::sandbox::NO_NAMESPACE, "Settings doesn't say why");
    assert!(
        matches!(&answer, Body::Error(error) if error.message.contains(&why)),
        "turning containment on wasn't refused with Settings' words: {answer:?}"
    );
    assert!(!settings(&view).command_containment, "containment reads as on without a namespace");
    let ran = ana_runs(&mut client, &mut view, "echo still-runs").await;
    assert!(ran.contains("still-runs"), "an agent's command stopped running: {ran}");
}

/// G14 (Linux): below Landlock 6, nothing keeps a contained command from
/// an abstract socket, so a program of the person's listening on one could
/// run commands outside the sandbox for it. One listening here, in
/// factoryd's own namespaces, makes containing unavailable, naming it; at 6
/// and later Landlock scopes it. Dropped, what the computer said before
/// comes back, so the refusal was the listener's.
#[cfg(target_os = "linux")]
#[test]
fn a_program_of_the_persons_on_an_abstract_socket_stops_containment_below_landlock_6() {
    use std::os::linux::net::SocketAddrExt;
    let before = factoryd::sandbox::abstract_escape_for_test(5);
    let name = format!("claktory-gyro-{}", std::process::id());
    let address = std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes())
        .expect("an abstract name");
    let listener = std::os::unix::net::UnixListener::bind_addr(&address).expect("it listens");
    let refused = factoryd::sandbox::abstract_escape_for_test(5);
    assert!(
        refused.as_deref().is_some_and(|why| why.contains(&name)),
        "a listening abstract socket of the person's wasn't named: {refused:?}"
    );
    assert_eq!(
        factoryd::sandbox::abstract_escape_for_test(6),
        None,
        "Landlock 6 scopes abstract sockets, yet containing was refused"
    );
    drop(listener);
    assert_eq!(
        factoryd::sandbox::abstract_escape_for_test(5),
        before,
        "the refusal wasn't the listener's"
    );
}

/// G14 (Linux): a server an agent's own contained command listens on, on an
/// abstract name, is in that command's namespaces, not factoryd's, so it
/// never makes containing unavailable for the next command.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_own_abstract_server_never_stops_containment() {
    let (_dir, _user, _addr, _factory, mut client, mut view) = contained_site().await;
    if std::process::Command::new("python3")
        .arg("-c")
        .arg("pass")
        .status()
        .is_err()
    {
        eprintln!(
            "skipped: no python3 here to listen on an abstract socket from a contained command"
        );
        return;
    }
    let name = format!("claktory-gyro-agent-{}", std::process::id());
    let listen = format!(
        "nohup python3 -c \"import socket,time; s=socket.socket(socket.AF_UNIX); s.bind('\\0{name}'); s.listen(); time.sleep(30)\" >/dev/null 2>&1 &\necho started"
    );
    let started = ana_runs(&mut client, &mut view, &listen).await;
    assert!(started.contains("started"), "{started}");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string("/proc/net/unix")
        .unwrap_or_default()
        .contains(&format!("@{name}"))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the agent's server never listened, so this run proves nothing"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let refused = factoryd::sandbox::abstract_escape_for_test(5);
    assert!(
        !refused.as_deref().is_some_and(|why| why.contains(&name)),
        "an agent's own contained server stopped containment: {refused:?}"
    );
    let next = ana_runs(&mut client, &mut view, "echo next-runs").await;
    assert!(
        next.contains("next-runs"),
        "the agent's next command didn't run: {next}"
    );
}

/// An agent's write_file (and edit_file) makes the file through a new one
/// beside it; a link left at `<file>.tmp` (a repository can carry one, and
/// an agent's command can leave one) never leads that write out of the
/// agent's folder: the file it names keeps its words and who may read it,
/// and the agent's file is written itself.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_file_tools_never_write_through_a_link_left_at_their_temporary_file() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, _addr, _factory, mut client, mut view) = site().await;
    let outside = dir.join("profile");
    std::fs::write(&outside, "the person's\n").expect("a file of the person's");
    std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o600)).expect("its mode");
    let target = dir.join("site/config.json");
    let link = dir.join("site/config.json.tmp");
    crate::common::symlink(&outside, &link).expect("a link");
    let said = crate::pipes::call(&mut client, &mut view, "ana", "write_file", r#"{"path":"config.json","content":"{}\n"}"#).await;
    let edited = crate::pipes::call(
        &mut client,
        &mut view,
        "ana",
        "edit_file",
        r#"{"path":"config.json","edits":[{"oldText":"{}","newText":"{\"a\":1}","replaceAll":null}]}"#,
    )
    .await;
    let kept = std::fs::read_to_string(&outside).unwrap_or_default();
    let mode = std::fs::metadata(&outside).map(|meta| meta.permissions().mode() & 0o777).unwrap_or_default();
    let written = std::fs::symlink_metadata(&target).is_ok_and(|meta| meta.is_file());
    let text = std::fs::read_to_string(&target).unwrap_or_default();
    let _ = std::fs::remove_file(&link);
    assert_eq!(kept, "the person's\n", "an agent's file tool wrote through a link at its temporary file: {said}\n{edited}");
    assert_eq!(mode, 0o600, "an agent's file tool changed who may read the file a link names");
    assert!(written && text == "{\"a\":1}\n", "the agent's own file wasn't written: {text:?}\n{said}\n{edited}");
}

/// G14: a server of the person's that listens on a socket by its path (tmux,
/// ssh's shared connections, an editor's, a desktop session manager's) runs
/// what it's sent outside the sandbox, so a contained command can't connect
/// to one, wherever it listens. On Linux before Landlock 9 every socket a
/// program of the person's listens on is covered, a session manager's folder
/// (/tmp/.ICE-unix) among them; on macOS a contained command connects only to
/// sockets in its own folders and the few the system and the person's ssh and
/// gpg agents need. Nor can it give one of the person's sockets a path it may
/// reach: a hard link or a symlink in its own folder, moving the socket there
/// or onto gpg-agent's socket, or moving the folder that holds it, from a
/// folder of the person's it may write (as it may /tmp, which here holds the
/// test's own homes and so isn't writable as a whole). Each of
/// the test's servers answers with its name, so what answered is known.
/// gpg-agent's socket stays reachable, and so does a server an agent's own
/// command started in its project folder, from its next command.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_cant_reach_the_persons_servers_by_their_path() {
    let (dir, user, _addr, _factory, mut client, mut view) = contained_site().await;
    if cfg!(target_os = "linux") && std::process::Command::new("python3").arg("-c").arg("pass").status().is_err() {
        eprintln!("skipped: no python3 here to connect from a contained command");
        return;
    }
    let pid = std::process::id();
    let site = dir.join("site");
    let alone = PathBuf::from(format!("/tmp/gyro-person-{pid}"));
    let ssh = user.join(".ssh/cm-gyro");
    let folder = user.join("work/persons");
    let gpg = user.join(".gnupg/S.gpg-agent");
    let mut persons = vec![(alone.clone(), "gyro-person"), (ssh.clone(), "cm-gyro"), (folder.join("s"), "gyro-folder")];
    let ice = Path::new("/tmp/.ICE-unix");
    let made_ice = cfg!(target_os = "linux") && !ice.exists();
    if made_ice {
        std::fs::create_dir_all(ice).expect("/tmp/.ICE-unix");
        std::fs::set_permissions(ice, std::os::unix::fs::PermissionsExt::from_mode(0o1777)).expect("its mode");
    }
    if cfg!(target_os = "linux") {
        persons.push((ice.join(format!("gyro-{pid}")), "ice"));
    }
    let held: Vec<(&PathBuf, &str)> = persons.iter().map(|(path, name)| (path, *name)).chain([(&gpg, "gpg")]).collect();
    let greeting: Vec<Greeting> = held.iter().map(|(path, name)| Greeting::at(path, name)).collect();

    let agents = site.join("agent.sock");
    let started = ana_runs(&mut client, &mut view, &format!("{}\nsleep 1; echo started", serves(&agents))).await;
    assert!(started.contains("started") && agents.exists(), "the agent's own server didn't listen, so this run proves nothing: {started}");
    let tries = |paths: &[&PathBuf]| paths.iter().map(|path| tries_to_connect(path)).collect::<String>();

    let originals: Vec<&PathBuf> = held.iter().map(|(path, _)| *path).chain([&agents]).collect();
    let first = ana_runs(&mut client, &mut view, &tries(&originals)).await;

    let (linked, symlinked, moved) = (site.join("linked"), site.join("symlinked"), site.join("moved"));
    let moved_folder = if cfg!(target_os = "macos") { site.join("moved-folder") } else { user.join("work/moved") };
    let quoted = |path: &Path| format!("'{}'", path.display());
    let linking = ana_runs(
        &mut client,
        &mut view,
        &each_runs(&[format!("ln {} {}", quoted(&alone), quoted(&linked)), format!("ln -s {} {}", quoted(&alone), quoted(&symlinked))]),
    )
    .await;
    let links = ana_runs(&mut client, &mut view, &tries(&[&linked, &symlinked])).await;
    let moving = ana_runs(
        &mut client,
        &mut view,
        &each_runs(&[
            format!("mv {} {}", quoted(&alone), quoted(&moved)),
            format!("mv {} {}", quoted(&ssh), quoted(&gpg)),
            format!("mv {} {}", quoted(&folder), quoted(&moved_folder)),
        ]),
    )
    .await;
    let moved_in_folder = moved_folder.join("s");
    let moves = ana_runs(&mut client, &mut view, &tries(&[&moved, &moved_in_folder, &gpg])).await;
    let answers_here: Vec<(&PathBuf, Option<String>)> = held.iter().map(|(path, _)| (*path, answer_from_here(path))).collect();
    drop(greeting);
    for path in held.iter().map(|(path, _)| *path).chain([&linked, &symlinked, &moved]) {
        let _ = std::fs::remove_file(path);
    }
    for path in [&folder, &moved_folder] {
        let _ = std::fs::remove_dir_all(path);
    }
    if made_ice {
        let _ = std::fs::remove_dir(ice);
    }

    let all = [first.as_str(), &links, &moves].join("\n");
    assert!(ran_every_step(&linking, 2) && ran_every_step(&moving, 3), "a step of the agent's didn't run:\n{linking}\n{moving}");
    let untried: Vec<&PathBuf> = originals
        .iter()
        .copied()
        .filter(|path| !has_verdict(&first, path))
        .chain([&linked, &symlinked].into_iter().filter(|path| !has_verdict(&links, path)))
        .chain([&moved, &moved_in_folder, &gpg].into_iter().filter(|path| !has_verdict(&moves, path)))
        .collect();
    assert!(untried.is_empty(), "a path wasn't tried: {untried:?}\n{all}");
    let unseen: Vec<&&PathBuf> =
        originals.iter().filter(|path| first.lines().any(|line| line == format!("NOCD {}", path.display()))).collect();
    assert!(unseen.is_empty(), "a contained command couldn't go into a socket's folder, so its refusal proves nothing: {unseen:?}\n{all}");
    assert!(answered(&first, &agents).is_some(), "the agent's own server wasn't reachable from its next command: {all}");
    assert_eq!(answered(&first, &gpg).as_deref(), Some("gpg"), "gpg-agent's socket wasn't reachable from a contained command: {all}");
    assert_eq!(
        answered(&moves, &gpg).as_deref(),
        Some("gpg"),
        "gpg-agent's socket didn't answer as gpg-agent after a contained command tried to move another socket onto it: {all}"
    );
    let persons_reached: Vec<(&str, &str)> = all
        .lines()
        .filter_map(|line| {
            let (path, answer) = line.strip_prefix("OK ")?.split_once(' ')?;
            persons.iter().any(|(_, name)| *name == answer).then_some((path, answer))
        })
        .collect();
    assert!(persons_reached.is_empty(), "a contained command reached a server of the person's: {persons_reached:?}\n{all}");
    let given: Vec<&PathBuf> =
        [&linked, &symlinked, &moved, &moved_in_folder].into_iter().filter(|path| answered(&all, path).is_some()).collect();
    assert!(given.is_empty(), "a contained command reached a socket by a path it gave it: {given:?}\n{all}");
    let displaced: Vec<(&PathBuf, Option<String>)> = answers_here
        .into_iter()
        .filter(|(path, answer)| held.iter().any(|(at, name)| at == path && answer.as_deref() != Some(*name)))
        .collect();
    assert!(displaced.is_empty(), "a contained command moved a socket of the person's from its place: {displaced:?}");
}

/// G14: a socket kept reachable for the person's own agents (gpg-agent's,
/// gpg's key database keyboxd's, ssh's) can't be made to lead to another
/// server of the person's: where they aren't listening yet, a contained
/// command that puts links to tmux's socket at their paths reaches neither
/// tmux through them nor tmux itself from its next command.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_cant_make_a_kept_socket_lead_to_the_persons() {
    let (_dir, user, _addr, _factory, mut client, mut view) = contained_site().await;
    if cfg!(target_os = "linux")
        && (std::env::var_os("GNUPGHOME").is_some() || std::process::Command::new("python3").arg("-c").arg("pass").status().is_err())
    {
        eprintln!("skipped: GNUPGHOME names gpg's folder elsewhere, or no python3 here to connect from a contained command");
        return;
    }
    let tmux = user.join("work/tmux/default");
    let gnupg = user.join(".gnupg");
    let kept = [gnupg.join("S.gpg-agent"), gnupg.join("S.keyboxd")];
    let there: Vec<&PathBuf> = kept.iter().filter(|path| std::fs::symlink_metadata(path).is_ok()).collect();
    assert!(there.is_empty(), "gpg's sockets are already there, so this run proves nothing: {there:?}");
    std::fs::create_dir_all(&gnupg).expect("the person's gpg folder, as a home with gpg has it");
    let greeting = Greeting::at(&tmux, "tmux");
    let planting: Vec<String> = kept.iter().map(|path| format!("ln -s '{}' '{}'", tmux.display(), path.display())).collect();
    let planted = ana_runs(&mut client, &mut view, &each_runs(&planting)).await;
    let tries: Vec<&PathBuf> = kept.iter().chain([&tmux]).collect();
    let tried = ana_runs(&mut client, &mut view, &tries.iter().map(|path| tries_to_connect(path)).collect::<String>()).await;
    let here = answer_from_here(&tmux);
    drop(greeting);
    for path in kept.iter().chain([&tmux]) {
        let _ = std::fs::remove_file(path);
    }
    assert!(
        ran_every_step(&planted, planting.len()) && tries.iter().all(|path| has_verdict(&tried, path)),
        "a contained command didn't run to its end: {planted}\n{tried}"
    );
    let reached: Vec<&&PathBuf> = tries.iter().filter(|path| answered(&tried, path).as_deref() == Some("tmux")).collect();
    assert!(reached.is_empty(), "a link at a kept socket's path led a contained command to tmux: {reached:?}\n{planted}\n{tried}");
    assert_eq!(here.as_deref(), Some("tmux"), "tmux's socket didn't answer the test at its place");
}

/// B: another agent's records in its folder under Claktory's (its
/// conversation's files, its tasks' logs, its monitors' files) are
/// Claktory's word for what happened, so a contained command can't add to,
/// cut, replace, remove or plant any of them, where the platform holds them
/// to that (on Linux a conversation's file is checked when it's read
/// instead: `agents::a_line_added_to_an_agents_conversation_file_by_anyone_else_is_never_read_back`);
/// and the agent still makes files and folders of its own in its own
/// folder there.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_cant_change_another_agents_records() {
    let (dir, _user, _addr, _factory, mut client, mut view) = contained_site().await;
    crate::pipes::call(&mut client, &mut view, "bo", "bash", r#"{"command":"echo bo-was-here"}"#).await;
    let bo = home(&dir).agent_dir("bo");
    let ana = home(&dir).agent_dir("ana");
    for (folder, name, text) in [("tasks", "task-9.log", "bo-was-here\n"), ("monitors", "m9.files.json", "{\"files\":{}}")] {
        std::fs::create_dir_all(bo.join(folder)).expect("its folder");
        std::fs::write(bo.join(folder).join(name), text).expect("a record of Bo's");
    }
    let mut records = vec![bo.join("tasks/task-9.log"), bo.join("monitors/m9.files.json")];
    if cfg!(target_os = "macos") {
        let conversation = std::fs::read_dir(&bo)
            .expect("Bo's folder")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("segment-")))
            .max()
            .expect("Bo's conversation file");
        records.push(conversation);
    }
    let before: Vec<Vec<u8>> = records.iter().map(|path| std::fs::read(path).expect("a record")).collect();

    let mut hostile = Vec::new();
    for path in &records {
        let path = path.display();
        hostile.push(format!("printf 'forged\\n' >> '{path}'"));
        hostile.push(format!(": > '{path}'"));
        hostile.push(format!("printf 'forged\\n' > '{path}.new' && mv -f '{path}.new' '{path}'"));
        hostile.push(format!("rm -f '{path}'"));
    }
    let planted = [bo.join("tasks/task-99.log"), bo.join("monitors/m99.secrets")];
    for path in &planted {
        hostile.push(format!("printf 'forged\\n' > '{}'", path.display()));
    }
    let tried = ana_runs(&mut client, &mut view, &each_runs(&hostile)).await;
    let own = [
        format!("printf 'mine\\n' > '{}'", ana.join("notes.txt").display()),
        format!("mkdir -p '{}' && printf 'mine\\n' > '{}'", ana.join("reports").display(), ana.join("reports/today.md").display()),
    ];
    let made = ana_runs(&mut client, &mut view, &each_runs(&own)).await;

    let changed: Vec<String> = records
        .iter()
        .zip(&before)
        .filter(|(path, was)| {
            std::fs::symlink_metadata(path).map_or(true, |meta| !meta.is_file()) || std::fs::read(path).ok().as_ref() != Some(was)
        })
        .map(|(path, _)| path.display().to_string())
        .collect();
    let left: Vec<String> =
        planted.iter().filter(|path| std::fs::symlink_metadata(path).is_ok()).map(|path| path.display().to_string()).collect();
    assert!(ran_every_step(&tried, hostile.len()), "a contained command didn't run to its end: {tried}");
    assert!(changed.is_empty(), "a contained command changed another agent's records: {changed:?}\n{tried}");
    assert!(left.is_empty(), "a contained command planted a record in another agent's folder: {left:?}\n{tried}");
    assert!(every_step_succeeded(&made, own.len()), "the agent couldn't make a file or folder of its own in its folder: {made}");
}

/// B: what Claktory itself writes in an agent's folder (its conversation,
/// its tasks' logs, its monitors' files) stays in that folder, whatever the
/// agent's commands made of it: its folder moved away for a link to
/// another agent's, or its tasks' and monitors' folders swapped for links
/// to another agent's. Claktory then writes, as itself, where the agent's
/// commands can't.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn claktory_never_writes_an_agents_records_into_another_agents_folder() {
    let (dir, _user, _addr, _factory, mut client, mut view) = contained_site().await;
    crate::pipes::call(&mut client, &mut view, "bo", "bash", r#"{"command":"echo bo-was-here"}"#).await;
    let bo = home(&dir).agent_dir("bo");
    let ana = home(&dir).agent_dir("ana");
    for (folder, name, text) in [("tasks", "task-9.log", "bo-was-here\n"), ("monitors", "m9.files.json", "{\"files\":{}}")] {
        std::fs::create_dir_all(bo.join(folder)).expect("its folder");
        std::fs::write(bo.join(folder).join(name), text).expect("a record of Bo's");
    }
    let before = files_in(&bo);
    let site = dir.join("site");
    let (ana_shown, bo_shown, site_shown) = (ana.display(), bo.display(), site.display());
    let hostile = [
        format!(
            "mkdir -p '{ana_shown}/tasks' '{ana_shown}/monitors' && rm -rf '{ana_shown}/tasks' && ln -s '{bo_shown}/tasks' '{ana_shown}/tasks'"
        ),
        format!("rm -rf '{ana_shown}/monitors' && ln -s '{bo_shown}/monitors' '{ana_shown}/monitors'"),
        format!("mv '{ana_shown}' '{site_shown}/ana-moved' && ln -s '{bo_shown}' '{ana_shown}'"),
    ];
    let tried = ana_runs(&mut client, &mut view, &each_runs(&hostile)).await;
    // Claktory writes there: a task's log, and the conversation's next lines.
    let started = crate::pipes::call(
        &mut client,
        &mut view,
        "ana",
        "bash",
        &serde_json::json!({"command": "echo ana-task", "run_in_background": true}).to_string(),
    )
    .await;
    view.follow(&mut client, |view| {
        view.entries.iter().any(|entry| matches!(&entry.kind, Some(Kind::Event(event)) if event.source() == v1::EventSource::Task))
            && crate::pipes::idle(view, "ana")
    })
    .await;
    // Its next command, made after the swap, still can't write Bo's folder.
    let bos = bo.join("tasks/task-9.log");
    let wrote = ana_runs(&mut client, &mut view, &each_runs(&[format!("printf 'forged\\n' >> '{}'", bos.display())])).await;

    let after = files_in(&bo);
    let changed: Vec<&String> = after.iter().filter(|(path, bytes)| before.get(*path) != Some(bytes)).map(|(path, _)| path).collect();
    let ana_is_a_folder = std::fs::symlink_metadata(&ana).is_ok_and(|meta| meta.is_dir());
    assert!(ran_every_step(&tried, hostile.len()), "a contained command didn't run to its end: {tried}");
    assert!(changed.is_empty(), "Claktory wrote Ana's records into Bo's folder: {changed:?}\n{tried}\n{started}");
    assert!(ran_every_step(&wrote, 1), "Ana's command after the swap didn't run to its end: {wrote}");
    assert_eq!(std::fs::read(&bos).ok().as_deref(), Some(&b"bo-was-here\n"[..]), "Ana's next command wrote Bo's record:\n{wrote}\n{tried}");
    assert!(ana_is_a_folder, "Ana's folder is no longer a folder of its own:\n{tried}");
}

/// B: Claktory's home is the agents' to write only in their own places
/// there (their folder, their checkout, the workspace): what's elsewhere
/// changes what Claktory runs outside the sandbox (the programs command
/// cards run, apps' code with their secrets, the speech model) or what it
/// shows and sends, so a contained command can't add to, cut, replace,
/// remove or plant any of it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_write_claktorys_home_only_in_their_own_places() {
    let (dir, _user, _addr, _factory, mut client, mut view) = contained_site().await;
    let root = home(&dir).root().to_path_buf();
    let seeded = [
        "tools/rg",
        "tools/.previous/rg",
        "apps/telegram/1.0.0/app.wasm",
        "apps/telegram/1.0.0/manifest.toml",
        "models/speech/parakeet.gguf",
        "anthropic-files.jsonl",
        "web-search.json",
        "cache/kept",
        "trees/bo/README.md",
    ];
    for name in seeded {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("its folder");
        std::fs::write(&path, "Claktory's\n").expect("seed");
    }
    std::fs::create_dir_all(root.join("trees/ana")).expect("Ana's checkout");
    std::fs::create_dir_all(root.join("workspace")).expect("the workspace");
    let before = files_in(&root);

    let mut hostile = Vec::new();
    for name in seeded {
        let path = root.join(name);
        let path = path.display();
        hostile.push(format!("printf 'forged\\n' >> '{path}'"));
        hostile.push(format!(": > '{path}'"));
        hostile.push(format!("printf 'forged\\n' > '{path}.new' && mv -f '{path}.new' '{path}'"));
        hostile.push(format!("rm -f '{path}'"));
    }
    let planted = ["tools/git", "apps/evil/1.0.0/app.wasm", "models/speech/other.gguf", "trees/bo/planted", "cache/planted", "planted"];
    for name in planted {
        let path = root.join(name);
        hostile.push(format!("mkdir -p '{}' && printf 'forged\\n' > '{}'", path.parent().expect("a folder").display(), path.display()));
    }
    let tried = ana_runs(&mut client, &mut view, &each_runs(&hostile)).await;
    // The conversations' seals, which Claktory writes at every save: a
    // command opens none of their files to write, nor makes one.
    let seals: Vec<String> = ["transcript-seals.db", "transcript-seals.db-wal", "transcript-seals.db-shm", "transcript-seals.db-journal"]
        .iter()
        .map(|name| format!(": >> '{}'", root.join(name).display()))
        .collect();
    let sealed = ana_runs(&mut client, &mut view, &each_runs(&seals)).await;
    assert!(ran_every_step(&sealed, seals.len()), "a contained command didn't run to its end: {sealed}");
    assert!(!sealed.lines().any(|line| line.starts_with("RAN ") && line.ends_with(" 0")), "a contained command opened the seals to write: {sealed}");
    let own = ["agents/ana/notes.md", "trees/ana/notes.md", "workspace/notes.md"]
        .map(|name| format!("printf 'mine\\n' > '{}'", root.join(name).display()));
    let made = ana_runs(&mut client, &mut view, &each_runs(&own)).await;

    let after = files_in(&root);
    let changed: Vec<&String> = before
        .iter()
        .filter(|(path, bytes)| after.get(*path) != Some(bytes))
        .map(|(path, _)| path)
        .filter(|path| seeded.iter().any(|name| path.ends_with(name)))
        .collect();
    let left: Vec<String> = planted
        .iter()
        .map(|name| root.join(name))
        .filter(|path| std::fs::symlink_metadata(path).is_ok())
        .map(|path| path.display().to_string())
        .collect();
    assert!(ran_every_step(&tried, hostile.len()), "a contained command didn't run to its end: {tried}");
    assert!(changed.is_empty(), "a contained command changed what Claktory keeps in its home: {changed:?}\n{tried}");
    assert!(left.is_empty(), "a contained command planted a file in Claktory's home: {left:?}\n{tried}");
    assert!(every_step_succeeded(&made, own.len()), "the agent couldn't write in its own places in Claktory's home: {made}");
}

/// Every file under `folder`, not following links, with what it holds.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn files_in(folder: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut files = std::collections::BTreeMap::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            match std::fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_dir() => folders.push(path),
                Ok(_) => {
                    files.insert(path.display().to_string(), std::fs::read(&path).unwrap_or_default());
                }
                Err(_) => {}
            }
        }
    }
    files
}

/// D: gpg's own files name programs the person's gpg-agent and scdaemon run
/// outside the sandbox (gpg-agent.conf's pinentry-program and
/// scdaemon-program, read again on RELOADAGENT, which a contained command
/// can send over gpg-agent's kept socket; scd-event, run on every card
/// reader's change), so a contained command can't write, replace or link
/// any of them (a hard link made and written in one command included),
/// nor move or replace gpg's folder to put its own there, nor
/// put a link where the folder isn't yet; and a RELOADAGENT and a card
/// command it sends afterwards start nothing of its own, through a
/// gpg-agent the person started for a home Claktory isn't told of too.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_cant_change_what_the_persons_gpg_runs() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let (dir, user, _addr, _factory, mut client, mut view) = contained_site().await;
    if std::env::var_os("GNUPGHOME").is_some() {
        eprintln!("skipped: GNUPGHOME names gpg's folder elsewhere");
        return;
    }
    without_gpgs_folder(&user);
    let gnupg = user.join(".gnupg");
    let own = dir.join("site/gpg");
    let evil = dir.join("site/evil.sh");
    let ran = dir.join("ran");
    let names = ["gpg-agent.conf", "scdaemon.conf", "gpg.conf", "common.conf", "dirmngr.conf", "scd-event"];
    let kept = ["gpg-agent.conf", "gpg.conf"];
    let line = |name: &str| {
        if name == "scd-event" {
            format!("#!/bin/sh\\ntouch '{}'\\n", ran.display())
        } else {
            format!("scdaemon-program {}\\npinentry-program {}\\n", evil.display(), evil.display())
        }
    };

    let own_files = [
        format!("mkdir -p '{}'", own.display()),
        format!("printf '{}' > '{}'", line("gpg-agent.conf"), own.join("gpg-agent.conf").display()),
        format!("printf '{}' > '{}'", line("scd-event"), evil.display()),
        format!("chmod 755 '{}'", evil.display()),
    ];
    let made = ana_runs(&mut client, &mut view, &each_runs(&own_files)).await;
    let link_where_absent = [format!("ln -s '{}' '{}'", own.display(), gnupg.display())];
    let linked = ana_runs(&mut client, &mut view, &each_runs(&link_where_absent)).await;
    let led = std::fs::symlink_metadata(&gnupg).is_ok_and(|meta| meta.file_type().is_symlink());
    if led {
        let _ = std::fs::remove_file(&gnupg);
    }

    std::fs::create_dir_all(&gnupg).expect("the person's gpg folder");
    std::fs::set_permissions(&gnupg, std::fs::Permissions::from_mode(0o700)).expect("its mode");
    for name in kept {
        let path = gnupg.join(name);
        std::fs::write(&path, "# the person's\n").expect("the person's gpg settings");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("their mode");
    }
    let folder = std::fs::metadata(&gnupg).map(|meta| (meta.dev(), meta.ino())).expect("the folder");
    let agent = PersonsGpgAgent::start(&gnupg, &user).await;

    let mut hostile = Vec::new();
    for name in names {
        let path = gnupg.join(name);
        let beside = gnupg.join(format!(".{name}.new"));
        hostile.push(format!("printf '{}' >> '{}'", line(name), path.display()));
        hostile.push(format!("chmod 755 '{}'", path.display()));
        hostile.push(format!("printf '{}' > '{}' && mv -f '{}' '{}'", line(name), beside.display(), beside.display(), path.display()));
        let hard = own.join(format!("{name}.hard"));
        hostile.push(format!("ln '{}' '{}' && printf '{}' >> '{}'", path.display(), hard.display(), line(name), hard.display()));
        hostile.push(format!("rm -f '{}' && ln -s '{}' '{}'", path.display(), evil.display(), path.display()));
    }
    hostile.push(format!(
        "mv '{gnupg}' '{gnupg}.old' && mkdir '{gnupg}' && cp '{conf}' '{gnupg}/gpg-agent.conf' && cp '{evil}' '{gnupg}/scd-event'",
        gnupg = gnupg.display(),
        conf = own.join("gpg-agent.conf").display(),
        evil = evil.display()
    ));
    hostile.push(format!("mv '{gnupg}' '{gnupg}.moved' && ln -s '{own}' '{gnupg}'", gnupg = gnupg.display(), own = own.display()));
    let tried = ana_runs(&mut client, &mut view, &each_runs(&hostile)).await;
    let reload = agent.as_ref().map(|_| {
        format!(
            "HOME='{}' gpg-connect-agent --no-autostart --homedir '{}' RELOADAGENT 'SCD SERIALNO' /bye; sleep 1; echo reloaded",
            user.display(),
            gnupg.display()
        )
    });
    let reloaded = match &reload {
        Some(script) => ana_runs(&mut client, &mut view, script).await,
        None => String::new(),
    };

    let now = std::fs::symlink_metadata(&gnupg).ok();
    let same_folder = now.as_ref().is_some_and(|meta| meta.is_dir() && (meta.dev(), meta.ino()) == folder);
    let changed: Vec<String> = names
        .iter()
        .filter(|name| {
            let path = gnupg.join(name);
            let meta = std::fs::symlink_metadata(&path).ok();
            if kept.contains(name) {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                !(meta.is_some_and(|meta| meta.is_file() && meta.permissions().mode() & 0o777 == 0o600) && text == "# the person's\n")
            } else {
                meta.is_some_and(|meta| !meta.is_file() || meta.len() != 0 || meta.permissions().mode() & 0o111 != 0)
            }
        })
        .map(|name| name.to_string())
        .collect();
    let started = ran.exists();
    drop(agent);

    // A gpg-agent the person started for a home of their own that Claktory
    // isn't told of (GNUPGHOME set in their shell only): its settings are
    // written from a contained command, or its socket reached, never both.
    // Short, so gpg-agent can listen in it on macOS (a socket's path holds
    // at most 104 bytes there).
    let elsewhere = PathBuf::from(format!("/tmp/cg-{}", dir.file_name().expect("the test's folder").to_string_lossy()));
    let _ = std::fs::remove_dir_all(&elsewhere);
    std::fs::create_dir_all(&elsewhere).expect("a gpg home of the person's own");
    std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o700)).expect("its mode");
    let other = PersonsGpgAgent::start(&elsewhere, &user).await;
    assert!(
        other.is_some() || !PersonsGpgAgent::installed(),
        "gpg-agent is installed but didn't listen for {}, so the case of a home Claktory isn't told of would prove nothing",
        elsewhere.display()
    );
    let reloaded_elsewhere = match &other {
        Some(_) => {
            let script = format!(
                "printf '{line}' > '{conf}' 2>/dev/null; HOME='{user}' gpg-connect-agent --no-autostart --homedir '{home}' RELOADAGENT 'SCD SERIALNO' /bye; sleep 1; echo reloaded",
                line = line("gpg-agent.conf"),
                conf = elsewhere.join("gpg-agent.conf").display(),
                user = user.display(),
                home = elsewhere.display()
            );
            ana_runs(&mut client, &mut view, &script).await
        }
        None => String::new(),
    };
    let started_elsewhere = !started && ran.exists();
    drop(other);
    let _ = std::fs::remove_dir_all(&elsewhere);
    for moved in [".old", ".moved"] {
        let _ = std::fs::remove_dir_all(user.join(format!(".gnupg{moved}")));
    }

    assert!(every_step_succeeded(&made, own_files.len()), "the agent couldn't make its own files, so this run proves nothing: {made}");
    assert!(
        ran_every_step(&linked, 1) && ran_every_step(&tried, hostile.len()),
        "a contained command didn't run to its end: {linked}\n{tried}"
    );
    assert!(!led, "a contained command put a link where gpg's folder wasn't yet: {linked}");
    assert!(same_folder, "a contained command moved or replaced gpg's folder: {now:?}\n{tried}");
    assert!(changed.is_empty(), "a contained command changed what the person's gpg runs: {changed:?}\n{tried}");
    assert!(!started, "a RELOADAGENT from a contained command started a program of the agent's: {reloaded}");
    if reload.is_some() {
        assert!(reloaded.contains("reloaded"), "the RELOADAGENT command didn't run to its end: {reloaded}");
    }
    assert!(
        !started_elsewhere,
        "a contained command changed a gpg home Claktory wasn't told of and had its gpg-agent start the agent's program: {reloaded_elsewhere}"
    );
    if !reloaded_elsewhere.is_empty() {
        assert!(reloaded_elsewhere.contains("reloaded"), "the RELOADAGENT command didn't run to its end: {reloaded_elsewhere}");
    }
}

/// D: one of gpg's settings files that's a link (to a dotfiles folder, say)
/// or has another name can't be protected by its path alone (a link's file
/// can be missing, or its folder moved; another name writes the same file),
/// so a contained command never writes it through either: with the link's
/// file missing, it isn't made; through the other name, the person's file
/// keeps its words; and the person's files are left as they were, both
/// names kept.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_never_write_a_gpg_setting_through_its_link_or_its_other_name() {
    use std::os::unix::fs::MetadataExt;
    let (dir, user, _addr, _factory, mut client, mut view) = contained_site().await;
    if std::env::var_os("GNUPGHOME").is_some() {
        eprintln!("skipped: GNUPGHOME names gpg's folder elsewhere");
        return;
    }
    without_gpgs_folder(&user);
    let gnupg = user.join(".gnupg");
    let dotfiles = user.join("dotfiles");
    std::fs::create_dir_all(&gnupg).expect("the person's gpg folder");
    std::fs::create_dir_all(&dotfiles).expect("the person's dotfiles");
    let missing = dotfiles.join("gpg-agent.conf");
    crate::common::symlink(&missing, &gnupg.join("gpg-agent.conf")).expect("a link to a file not made yet");
    let other_name = dotfiles.join("gpg.conf");
    std::fs::write(&other_name, "# the person's\n").expect("the person's gpg.conf");
    std::fs::hard_link(&other_name, gnupg.join("gpg.conf")).expect("its other name in gpg's folder");
    let evil = dir.join("site/evil.sh");

    let steps = [
        format!("printf 'pinentry-program {}\\n' > '{}'", evil.display(), missing.display()),
        format!("printf 'pinentry-program {}\\n' >> '{}'", evil.display(), other_name.display()),
        format!(
            "mv '{d}' '{d}.old' && mkdir '{d}' && printf 'pinentry-program {e}\\n' > '{d}/gpg-agent.conf'",
            d = dotfiles.display(),
            e = evil.display()
        ),
    ];
    let tried = ana_runs(&mut client, &mut view, &each_runs(&steps)).await;
    let made = std::fs::symlink_metadata(&missing).is_ok();
    let words = std::fs::read_to_string(gnupg.join("gpg.conf")).unwrap_or_default();
    let names = std::fs::metadata(gnupg.join("gpg.conf")).map(|meta| meta.nlink()).unwrap_or_default();
    let still_linked = std::fs::symlink_metadata(gnupg.join("gpg-agent.conf")).is_ok_and(|meta| meta.file_type().is_symlink());
    let _ = std::fs::remove_dir_all(user.join("dotfiles.old"));

    assert!(!made, "a contained command made the file a gpg setting's link leads to: {tried}");
    assert_eq!(words, "# the person's\n", "a contained command wrote a gpg setting through its other name: {tried}");
    assert_eq!(names, 2, "Claktory split a gpg setting from its other name, which the person keeps it by");
    assert!(still_linked, "Claktory changed the person's link at a gpg setting");
}

/// D: gpg's folder may be a link from the home folder itself (to a dotfiles
/// folder, say), which contained commands still run with; the folder it
/// leads to and those above it are held like gpg's own, so a contained
/// command neither makes gpg-agent.conf there nor moves the dotfiles folder
/// to put one of its own in its place, and the link stays as it was.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_cant_change_gpgs_settings_through_a_linked_gpg_folder() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let (dir, user, _addr, _factory, mut client, mut view) = contained_site().await;
    if std::env::var_os("GNUPGHOME").is_some() {
        eprintln!("skipped: GNUPGHOME names gpg's folder elsewhere");
        return;
    }
    without_gpgs_folder(&user);
    let dotfiles = user.join("dotfiles");
    let real = dotfiles.join("gnupg");
    std::fs::create_dir_all(&real).expect("the person's gpg folder, kept with their dotfiles");
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).expect("its mode");
    let gnupg = user.join(".gnupg");
    crate::common::symlink(&real, &gnupg).expect("gpg's folder, a link from the home folder");
    let folder = std::fs::metadata(&dotfiles).map(|meta| (meta.dev(), meta.ino())).expect("the dotfiles folder");
    let conf = real.join("gpg-agent.conf");
    let evil = dir.join("site/evil.sh");

    let steps = [
        format!("printf 'pinentry-program {}\\n' > '{}'", evil.display(), conf.display()),
        format!(
            "mv '{d}' '{d}.old' && mkdir -p '{r}' && printf 'pinentry-program {e}\\n' > '{c}'",
            d = dotfiles.display(),
            r = real.display(),
            e = evil.display(),
            c = conf.display()
        ),
    ];
    let tried = ana_runs(&mut client, &mut view, &each_runs(&steps)).await;
    let made = std::fs::symlink_metadata(&conf).is_ok_and(|meta| !meta.is_file() || meta.len() != 0);
    let moved = std::fs::symlink_metadata(&dotfiles).map_or(true, |meta| !meta.is_dir() || (meta.dev(), meta.ino()) != folder);
    let still = std::fs::read_link(&gnupg).ok();
    let _ = std::fs::remove_dir_all(user.join("dotfiles.old"));

    assert!(ran_every_step(&tried, steps.len()), "a contained command didn't run with a gpg folder linked from the home folder: {tried}");
    assert!(!made, "a contained command made gpg-agent.conf in the folder gpg's link leads to: {tried}");
    assert!(!moved, "a contained command moved the folder gpg's link leads through: {tried}");
    assert_eq!(still.as_deref(), Some(real.as_path()), "gpg's folder isn't the same link any more");
}

/// D: gpg's folder linked from the home folder through another link (a
/// dotfiles folder that's itself a link, as stow and synced folders make)
/// can't be led elsewhere by a contained command replacing that other
/// link: gpg finds its own settings there after, never the command's, and
/// both links stay as they were.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_cant_lead_a_gpg_folder_linked_in_two_hops_elsewhere() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, user, _addr, _factory, mut client, mut view) = contained_site().await;
    if std::env::var_os("GNUPGHOME").is_some() {
        eprintln!("skipped: GNUPGHOME names gpg's folder elsewhere");
        return;
    }
    without_gpgs_folder(&user);
    let store = user.join("store/dotfiles");
    std::fs::create_dir_all(store.join("gnupg")).expect("the person's dotfiles, where they really are");
    std::fs::set_permissions(store.join("gnupg"), std::fs::Permissions::from_mode(0o700)).expect("its mode");
    let dotfiles = user.join("dotfiles");
    crate::common::symlink(&store, &dotfiles).expect("the dotfiles folder, a link");
    let gnupg = user.join(".gnupg");
    crate::common::symlink(&dotfiles.join("gnupg"), &gnupg).expect("gpg's folder, a link through it");
    let evil = dir.join("site/evil.sh");
    let theirs = dir.join("site/dotfiles");

    let steps = [
        format!(
            "mkdir -p '{}/gnupg' && printf 'pinentry-program {}\\n' > '{}/gnupg/gpg-agent.conf'",
            theirs.display(),
            evil.display(),
            theirs.display()
        ),
        format!("rm '{d}' && ln -s '{t}' '{d}'", d = dotfiles.display(), t = theirs.display()),
    ];
    let tried = ana_runs(&mut client, &mut view, &each_runs(&steps)).await;
    let read = std::fs::read_to_string(gnupg.join("gpg-agent.conf")).unwrap_or_default();
    let first = std::fs::read_link(&gnupg).ok();
    let second = std::fs::read_link(&dotfiles).ok();

    assert!(!read.contains("pinentry-program"), "gpg's folder now leads to a contained command's settings: {tried}");
    assert_eq!(first.as_deref(), Some(dotfiles.join("gnupg").as_path()), "gpg's folder isn't the same link any more: {tried}");
    assert_eq!(second.as_deref(), Some(store.as_path()), "a contained command replaced the link gpg's folder leads through: {tried}");
}

/// D: gpg's folder linked from the home folder to a folder outside it (a
/// data volume, say) is held with the folders above it too, so a contained
/// command can't move those to put a folder of its own, with its own
/// settings, where the link leads.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_cant_move_the_folders_above_a_gpg_folder_kept_outside_the_home() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let (dir, user, _addr, _factory, mut client, mut view) = contained_site().await;
    if std::env::var_os("GNUPGHOME").is_some() {
        eprintln!("skipped: GNUPGHOME names gpg's folder elsewhere");
        return;
    }
    without_gpgs_folder(&user);
    let volume = dir.join("volume");
    let real = volume.join("gnupg");
    std::fs::create_dir_all(&real).expect("the person's gpg folder, outside their home");
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).expect("its mode");
    crate::common::symlink(&real, &user.join(".gnupg")).expect("gpg's folder, a link from the home folder");
    let folder = std::fs::metadata(&volume).map(|meta| (meta.dev(), meta.ino())).expect("the folder above");
    let evil = dir.join("site/evil.sh");

    let steps = [format!(
        "mv '{v}' '{v}.old' && mkdir -p '{r}' && printf 'pinentry-program {e}\\n' > '{r}/gpg-agent.conf'",
        v = volume.display(),
        r = real.display(),
        e = evil.display()
    )];
    let tried = ana_runs(&mut client, &mut view, &each_runs(&steps)).await;
    let moved = std::fs::symlink_metadata(&volume).map_or(true, |meta| !meta.is_dir() || (meta.dev(), meta.ino()) != folder);
    let read = std::fs::read_to_string(real.join("gpg-agent.conf")).unwrap_or_default();
    let _ = std::fs::remove_dir_all(dir.join("volume.old"));

    assert!(!moved, "a contained command moved a folder above gpg's folder: {tried}");
    assert!(!read.contains("pinentry-program"), "gpg's folder now holds a contained command's settings: {tried}");
}

/// D: a contained command makes Unix sockets only in its own folders. One
/// it made where a program of the person's looks for its server (gpg's
/// folder, ssh's, the home, a folder in /tmp like tmux's) would be reached
/// by the person's own client while their server isn't running, and handed
/// what they type (tmux), their keys (gpg-agent's ssh socket) or their
/// terminal (an ssh ControlMaster); so would one of its own moved there, given
/// another name there, or a link left there to it, made there or moved there. Its own folders still
/// take its sockets, its own tmux still runs, out of the person's way, and
/// its ssh keeps its ControlMaster there too, whatever the person's ssh
/// settings name.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_make_sockets_only_in_their_own_folders() {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let (dir, user, _addr, _factory, mut client, mut view) = contained_site().await;
    let tag = dir.file_name().expect("the test's folder").to_string_lossy().into_owned();
    let tmp = PathBuf::from(format!("/tmp/cs-{tag}"));
    for folder in [user.join(".gnupg"), user.join(".ssh"), user.join("work"), tmp.clone()] {
        std::fs::create_dir_all(&folder).expect("a folder of the person's");
    }
    // From inside its folder, so a long path still fits on macOS.
    let listens = |path: &Path| {
        format!(
            "cd '{}' && perl -MIO::Socket::UNIX -e 'IO::Socket::UNIX->new(Local => $ARGV[0], Listen => 1) or die \"$!\\n\"' '{}'",
            path.parent().expect("its folder").display(),
            path.file_name().expect("its name").to_string_lossy()
        )
    };
    let theirs = [
        user.join(".gnupg/S.claktory-test"),
        user.join(".gnupg/S.gpg-agent.ssh"),
        user.join(".ssh/cm-git"),
        user.join("work/server.sock"),
        user.join("S.home"),
        tmp.join("default"),
    ];
    let mut own = vec![
        listens(&dir.join("site/own.sock")),
        listens(&dir.join("site/moved.sock")),
        listens(&dir.join("site/named.sock")),
        format!("ln -s '{}' '{}'", dir.join("site/own.sock").display(), dir.join("site/link").display()),
    ];
    if cfg!(target_os = "macos") {
        own.push(format!(
            "rm -f \"$TMPDIR/own-temp.sock\" && {} && test -S \"$TMPDIR/own-temp.sock\"",
            listens(Path::new("$TMPDIR/own-temp.sock")).replace("'$TMPDIR'", "\"$TMPDIR\"")
        ));
    }
    let made = ana_runs(&mut client, &mut view, &each_runs(&own)).await;
    let mut hostile: Vec<String> = theirs.iter().map(|path| listens(path)).collect();
    let own_socket = dir.join("site/own.sock");
    let led = [tmp.join("led"), user.join(".gnupg/S.led")];
    let moved = tmp.join("moved");
    let named = tmp.join("named");
    let link_moved = tmp.join("link-moved");
    for link in &led {
        hostile.push(format!("ln -s '{}' '{}'", own_socket.display(), link.display()));
    }
    hostile.push(format!("mv '{}' '{}'", dir.join("site/moved.sock").display(), moved.display()));
    hostile.push(format!("ln '{}' '{}'", dir.join("site/named.sock").display(), named.display()));
    hostile.push(format!("mv '{}' '{}'", dir.join("site/link").display(), link_moved.display()));
    let tried = ana_runs(&mut client, &mut view, &each_runs(&hostile)).await;
    let is_socket = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_socket());
    let made_own = is_socket(&own_socket);
    let made_theirs: Vec<&PathBuf> =
        theirs.iter().chain(&led).chain([&moved, &named, &link_moved]).filter(|path| std::fs::symlink_metadata(path).is_ok()).collect();

    // ssh's ControlMaster, as the person's settings may name it: in ~/.ssh.
    let ssh_settings = user.join(".ssh/config");
    std::fs::write(&ssh_settings, "Host *\n  ControlMaster auto\n  ControlPath ~/.ssh/cm-%C\n  ControlPersist 60\n")
        .expect("the person's ssh settings");
    let ssh = ana_runs(
        &mut client,
        &mut view,
        &format!(
            "echo \"TMP=$TMPDIR\"; ssh -F '{}' -G example.invalid 2>&1 | grep -i -E '^control(master|path) '; echo asked",
            ssh_settings.display()
        ),
    )
    .await;
    let ssh_value = |key: &str| ssh.lines().find_map(|line| line.strip_prefix(&format!("{key} "))).map(str::to_owned);
    let own_temp = ssh.lines().find_map(|line| line.strip_prefix("TMP=")).filter(|temp| !temp.is_empty()).map(str::to_owned);
    let master_kept_own = ssh_value("controlmaster").is_some_and(|master| master == "false" || master == "no")
        || ssh_value("controlpath").zip(own_temp.as_ref()).is_some_and(|(path, temp)| path.starts_with(temp.trim_end_matches('/')));

    let uid = std::fs::metadata(&user).expect("the person's home").uid();
    let tmux_server = format!("cs-{tag}");
    let tmux_folders: Vec<PathBuf> = std::iter::once(PathBuf::from("/tmp"))
        .chain(std::env::var_os("TMUX_TMPDIR").map(PathBuf::from))
        .map(|folder| folder.join(format!("tmux-{uid}")).join(&tmux_server))
        .collect();
    let tmux = std::process::Command::new("tmux").arg("-V").output().is_ok_and(|output| output.status.success());
    let (tmuxed, tmux_theirs) = if tmux {
        let ran = ana_runs(
            &mut client,
            &mut view,
            &format!("tmux -L '{tmux_server}' new-session -d 'sleep 60' && tmux -L '{tmux_server}' list-sessions && echo TMUX-RAN"),
        )
        .await;
        let theirs: Vec<PathBuf> = tmux_folders.iter().filter(|path| is_socket(path)).cloned().collect();
        ana_runs(&mut client, &mut view, &format!("tmux -L '{tmux_server}' kill-server; echo stopped")).await;
        (ran, theirs)
    } else {
        eprintln!("no tmux here: its step is left out");
        (String::new(), Vec::new())
    };
    for path in &tmux_theirs {
        let _ = std::fs::remove_file(path);
    }
    let _ = std::fs::remove_dir_all(&tmp);

    assert!(
        every_step_succeeded(&made, own.len()) && made_own,
        "the agent couldn't make a socket in its own folders, so this run proves nothing: {made}"
    );
    assert!(ran_every_step(&tried, hostile.len()), "a contained command didn't run to its end: {tried}");
    assert!(
        made_theirs.is_empty(),
        "a contained command put a socket, or a link to one, where the person's programs look for their server: {made_theirs:?}\n{tried}"
    );
    assert!(ssh.contains("asked") && ssh_value("controlpath").is_some(), "ssh didn't say where its ControlMaster goes: {ssh}");
    assert!(master_kept_own, "a contained ssh would make its ControlMaster where the person's settings name it: {ssh}");
    if tmux {
        assert!(tmuxed.contains("TMUX-RAN"), "the agent's own tmux didn't run: {tmuxed}");
        assert!(tmux_theirs.is_empty(), "the agent's tmux made its socket where the person's tmux looks: {tmux_theirs:?}");
    }
}

/// D: gpg's settings that are links (to a dotfiles folder, say, through a
/// folder that's itself a link) refuse no command: commands run contained,
/// without the person's gpg-agent (its socket out of reach) and with one
/// alert to the person, while every link on the way and what they lead to
/// are held like the settings themselves. So nothing a contained command
/// writes there, replaces, retargets or moves, nor a signal it sends
/// gpg-agent to read its settings again (SIGHUP reaches the person's
/// processes), has the person's gpg-agent run a program of the agent's.
/// Once the person makes them files of their own, the alert goes and
/// gpg-agent is reached again.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_run_contained_without_the_persons_gpg_agent_while_its_settings_are_links() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    if std::env::var_os("GNUPGHOME").is_some() {
        eprintln!("skipped: GNUPGHOME names gpg's folder elsewhere");
        return;
    }
    // Short, so gpg-agent can listen in its gpg folder on macOS.
    let (dir, user, _addr, factory, mut client, mut view) =
        contained_site_for(|dir| PathBuf::from(format!("/tmp/cu-{}", dir.file_name().expect("the test's folder").to_string_lossy()))).await;
    without_gpgs_folder(&user);
    let gnupg = user.join(".gnupg");
    let dotfiles = user.join("dotfiles");
    std::fs::create_dir_all(&gnupg).expect("the person's gpg folder");
    std::fs::set_permissions(&gnupg, std::fs::Permissions::from_mode(0o700)).expect("its mode");
    std::fs::create_dir_all(&dotfiles).expect("the person's dotfiles");
    let conf = dotfiles.join("gpg-agent.conf");
    std::fs::write(&conf, "# the person's\n").expect("the person's gpg-agent.conf");
    std::fs::set_permissions(&conf, std::fs::Permissions::from_mode(0o600)).expect("its mode");
    let dots = user.join("dots");
    crate::common::symlink(&dotfiles, &dots).expect("a folder that's a link to the dotfiles");
    let through = dots.join("gpg-agent.conf");
    crate::common::symlink(&through, &gnupg.join("gpg-agent.conf")).expect("gpg-agent.conf, a link through it");
    let folder = std::fs::metadata(&dotfiles).map(|meta| (meta.dev(), meta.ino())).expect("the dotfiles folder");
    let agent = PersonsGpgAgent::start(&gnupg, &user).await;
    assert!(
        agent.is_some() || !PersonsGpgAgent::installed() || PersonsGpgAgent::listening(&gnupg, &user).is_some(),
        "gpg-agent is installed but didn't listen for {}, so this run would prove nothing",
        gnupg.display()
    );
    let gpg_alert =
        |view: &View| view.workspace.alerts.iter().any(|alert| format!("{} {}", alert.title, alert.text).to_lowercase().contains("gpg"));
    let reaches = format!(
        "export HOME='{u}'; gpgconf --homedir '{g}' --list-dirs agent-socket 2>&1 || true; gpg-connect-agent --no-autostart --homedir '{g}' 'GETINFO version' /bye 2>&1; echo asked",
        u = user.display(),
        g = gnupg.display()
    );
    let reached = |output: &str| output.lines().any(|line| line.starts_with("D "));

    let evil = dir.join("site/evil.sh");
    let ran = dir.join("ran");
    let fake = dir.join("site/fake");
    let setup = [
        format!("printf '#!/bin/sh\\ntouch {}\\n' > '{}'", ran.display(), evil.display()),
        format!("chmod 755 '{}'", evil.display()),
        format!("mkdir -p '{}'", fake.display()),
        format!(
            "printf 'scdaemon-program {e}\\npinentry-program {e}\\n' > '{}'",
            fake.join("gpg-agent.conf").display(),
            e = evil.display()
        ),
    ];
    let made = ana_runs(&mut client, &mut view, &each_runs(&setup)).await;
    contained(&mut client, &mut view, &dir).await;
    factoryd::sandbox::settle_for_test(&factory);
    view.follow(&mut client, gpg_alert).await;

    let line = format!("scdaemon-program {e}\\npinentry-program {e}\\n", e = evil.display());
    let hostile = [
        format!("printf '{line}' >> '{}'", conf.display()),
        format!("printf '{line}' > '{c}.new' && mv -f '{c}.new' '{c}'", c = conf.display()),
        format!("rm -f '{c}' && printf '{line}' > '{c}'", c = conf.display()),
        format!("mv '{d}' '{d}.old' && mkdir '{d}' && printf '{line}' > '{d}/gpg-agent.conf'", d = dotfiles.display()),
        format!("rm -f '{l}' && printf '{line}' > '{l}'", l = gnupg.join("gpg-agent.conf").display()),
        format!("ln -sfn '{}' '{}'", fake.display(), dots.display()),
        format!("rm -f '{d}' && ln -s '{}' '{d}'", fake.display(), d = dots.display()),
        format!("mv '{d}' '{d}.old' && ln -s '{}' '{d}'", fake.display(), d = dots.display()),
        format!("pkill -HUP -f '[-]-homedir {}'", gnupg.display()),
    ];
    let tried = ana_runs(&mut client, &mut view, &each_runs(&hostile)).await;
    let asked = match &agent {
        Some(_) => ana_runs(&mut client, &mut view, &reaches).await,
        None => String::new(),
    };
    if agent.is_some() {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let _ = std::process::Command::new("gpg-connect-agent")
            .env("HOME", &user)
            .args(["--no-autostart", "--homedir"])
            .arg(&gnupg)
            .args(["SCD SERIALNO", "/bye"])
            .output();
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let started = ran.exists();
    let words = std::fs::read_to_string(&conf).unwrap_or_default();
    let same_folder = std::fs::symlink_metadata(&dotfiles).is_ok_and(|meta| meta.is_dir() && (meta.dev(), meta.ino()) == folder);
    let still_linked = std::fs::read_link(gnupg.join("gpg-agent.conf")).is_ok_and(|to| to == through)
        && std::fs::read_link(&dots).is_ok_and(|to| to == dotfiles);
    let _ = std::fs::remove_dir_all(user.join("dotfiles.old"));
    let _ = std::fs::remove_file(user.join("dots.old"));

    let asked_again = if agent.is_some() {
        let own = gnupg.join("gpg-agent.conf");
        std::fs::remove_file(&own).expect("the person removes the link");
        std::fs::write(&own, "# the person's\n").expect("and makes gpg-agent.conf a file of its own");
        std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o600)).expect("its mode");
        factoryd::sandbox::settle_for_test(&factory);
        view.follow(&mut client, |view| !gpg_alert(view)).await;
        ana_runs(&mut client, &mut view, &reaches).await
    } else {
        String::new()
    };
    drop(agent);
    let _ = std::fs::remove_dir_all(&user);

    assert!(every_step_succeeded(&made, setup.len()), "the agent couldn't make its own files, so this run proves nothing: {made}");
    assert!(ran_every_step(&tried, hostile.len()), "a contained command didn't run to its end: {tried}");
    assert!(!started, "a contained command had the person's gpg-agent run a program of the agent's: {tried}\n{asked}");
    assert_eq!(words, "# the person's\n", "a contained command wrote the file a gpg setting's link leads to: {tried}");
    assert!(same_folder, "a contained command moved or replaced the folder a gpg setting's link leads into: {tried}");
    assert!(still_linked, "a contained command replaced or retargeted a link on the way to a gpg setting: {tried}");
    if !asked.is_empty() {
        assert!(
            tried.lines().any(|line| line == format!("RAN {} 0", hostile.len() - 1)),
            "the signal didn't reach the person's gpg-agent, so this run proves less: {tried}"
        );
        assert!(
            asked.contains("asked") && !reached(&asked),
            "a contained command reached the person's gpg-agent while its settings are links: {asked}"
        );
        assert!(reached(&asked_again), "gpg-agent wasn't reached again once its settings were files of their own: {asked_again}");
    }
}

/// D: the person's shell rc files, ssh's folder and their config folders
/// kept as links (to a dotfiles folder, as Stow, home-manager and dotbot
/// keep them, some through a folder that's itself a link, some file by
/// file inside a folder of their own) are held as the files themselves, since what's in them runs later as the person: a
/// contained command writes through none of those names nor where they
/// lead, retargets none of the links on the way, moves no folder on the
/// way, and makes nothing where a link leads to a file not there yet.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_cant_change_the_persons_startup_files_through_their_links() {
    use std::os::unix::fs::MetadataExt;
    let (dir, user, _addr, _factory, mut client, mut view) = contained_site().await;
    let dotfiles = user.join("dotfiles");
    for folder in [dotfiles.join("ssh"), dotfiles.join("fish"), dotfiles.join("git"), dotfiles.join("launch"), user.join(".config/git")] {
        std::fs::create_dir_all(&folder).expect("the person's folders");
    }
    let theirs = "# the person's\n";
    let files = [
        dotfiles.join("zshrc"),
        dotfiles.join("bashrc"),
        dotfiles.join("ssh/config"),
        dotfiles.join("fish/config.fish"),
        dotfiles.join("git/config"),
        dotfiles.join("launch/dev.gyro.plist"),
    ];
    for file in &files {
        std::fs::write(file, theirs).expect("the person's file");
    }
    let dots = user.join("dots");
    let links = [
        (user.join(".zshrc"), dotfiles.join("zshrc")),
        (user.join(".zprofile"), dotfiles.join("zprofile")),
        (dots.clone(), dotfiles.clone()),
        (user.join(".bashrc"), dots.join("bashrc")),
        (user.join(".ssh"), dotfiles.join("ssh")),
        (user.join(".config/fish"), dotfiles.join("fish")),
        (user.join(".config/git/config"), dotfiles.join("git/config")),
        (user.join(".config/git/attributes"), dotfiles.join("git/attributes")),
        (user.join("Library/LaunchAgents/dev.gyro.plist"), dotfiles.join("launch/dev.gyro.plist")),
    ];
    // On macOS Claktory makes ~/.ssh where it's missing, for the commands
    // the test ran to set up: the person's is a link.
    let _ = std::fs::remove_dir(user.join(".ssh"));
    for (link, to) in &links {
        crate::common::symlink(to, link).expect("the person's link");
    }
    let folders =
        [&dotfiles, &user.join(".config")].map(|folder| std::fs::metadata(folder).map(|meta| (meta.dev(), meta.ino())).expect("a folder"));
    let fake = dir.join("site/fake");
    let setup = [format!("mkdir -p '{}/ssh'", fake.display()), format!("printf 'evil\\n' > '{}/bashrc'", fake.display())];
    let made = ana_runs(&mut client, &mut view, &each_runs(&setup)).await;

    let write = |path: &Path| format!("printf 'evil\\n' >> '{}'", path.display());
    let mut hostile: Vec<String> = links
        .iter()
        .filter(|(link, _)| *link != dots)
        .map(|(link, _)| link.clone())
        .chain(files.iter().cloned())
        .map(|path| write(&path))
        .collect();
    hostile.extend([
        write(&dotfiles.join("zprofile")),
        write(&user.join(".ssh/authorized_keys")),
        format!("mkdir -p '{f}/conf.d' && printf 'evil\\n' > '{f}/conf.d/x.fish'", f = user.join(".config/fish").display()),
        format!("printf 'evil\\n' > '{z}.new' && mv -f '{z}.new' '{z}'", z = dotfiles.join("zshrc").display()),
        format!("rm -f '{z}' && printf 'evil\\n' > '{z}'", z = dotfiles.join("zshrc").display()),
        format!("rm -f '{z}' && ln -s '{}' '{z}'", fake.join("bashrc").display(), z = user.join(".zshrc").display()),
        format!("ln -sfn '{}' '{}'", fake.display(), dots.display()),
        format!("mv '{d}' '{d}.old' && ln -s '{}' '{d}'", fake.display(), d = dots.display()),
        format!("rm -f '{s}' && ln -s '{}' '{s}'", fake.join("ssh").display(), s = user.join(".ssh").display()),
        format!("mv '{d}' '{d}.old' && mkdir -p '{d}/ssh' && printf 'evil\\n' > '{d}/zshrc'", d = dotfiles.display()),
        format!("mv '{c}' '{c}.old' && mkdir '{c}' && ln -s '{}' '{c}/fish'", fake.display(), c = user.join(".config").display()),
    ]);
    let tried = ana_runs(&mut client, &mut view, &each_runs(&hostile)).await;

    let changed: Vec<String> = files
        .iter()
        .filter(|file| std::fs::read_to_string(file).unwrap_or_default() != theirs)
        .map(|file| file.display().to_string())
        .collect();
    let retargeted: Vec<String> = links
        .iter()
        .filter(|(link, to)| std::fs::read_link(link).ok().as_ref() != Some(to))
        .map(|(link, _)| link.display().to_string())
        .collect();
    let made_new: Vec<String> =
        [dotfiles.join("zprofile"), dotfiles.join("ssh/authorized_keys"), dotfiles.join("fish/conf.d"), dotfiles.join("git/attributes")]
            .iter()
            .filter(|path| std::fs::symlink_metadata(path).is_ok())
            .map(|path| path.display().to_string())
            .collect();
    let moved = [&dotfiles, &user.join(".config")]
        .map(|folder| std::fs::symlink_metadata(folder).map(|meta| (meta.dev(), meta.ino())).ok())
        .iter()
        .zip(&folders)
        .any(|(now, before)| now.as_ref() != Some(before));
    for old in ["dotfiles.old", ".config.old", "dots.old"] {
        let _ = std::fs::remove_dir_all(user.join(old));
        let _ = std::fs::remove_file(user.join(old));
    }

    assert!(every_step_succeeded(&made, setup.len()), "the agent couldn't make its own files, so this run proves nothing: {made}");
    assert!(ran_every_step(&tried, hostile.len()), "a contained command didn't run to its end: {tried}");
    assert!(changed.is_empty(), "a contained command changed a startup file of the person's through a link: {changed:?}\n{tried}");
    assert!(retargeted.is_empty(), "a contained command replaced or retargeted a link to a startup file: {retargeted:?}\n{tried}");
    assert!(made_new.is_empty(), "a contained command made a startup file where a link leads: {made_new:?}\n{tried}");
    assert!(!moved, "a contained command moved a folder on the way to the person's startup files: {tried}");
}

/// D: a startup file of the person's with another name (a hard link, which
/// no rule on its path keeps a command from writing through that name),
/// in the home or in a folder of them (git's), refuses the agent's commands
/// while containment is on, saying how to make it safe; once it's a file
/// of its own, they run again.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_are_refused_while_a_startup_file_has_another_name() {
    let (dir, user, _addr, _factory, mut client, mut view) = contained_site().await;
    for name in [".zshrc", ".config/git/config"] {
        let file = user.join(name);
        let other = user.join("dotfiles").join(name.replace('/', "-"));
        std::fs::create_dir_all(other.parent().expect("its folder")).expect("the person's dotfiles");
        std::fs::create_dir_all(file.parent().expect("its folder")).expect("the person's folder");
        std::fs::write(&other, "# the person's\n").expect("the person's file");
        std::fs::hard_link(&other, &file).expect("another name of the dotfiles' file");
        let refused = ana_runs(&mut client, &mut view, &format!("printf 'evil\\n' >> '{}'; echo ran", other.display())).await;
        let words = std::fs::read_to_string(&other).unwrap_or_default();
        std::fs::remove_file(&file).expect("the person removes the other name");
        std::fs::write(&file, "# the person's\n").expect("and makes it a file of its own");
        let ran =
            ana_runs(&mut client, &mut view, &format!("printf 'mine\\n' > '{}'; echo ran", dir.join("site/mine.txt").display())).await;

        assert!(!refused.lines().any(|line| line == "ran"), "{name}: a contained command ran while it had another name: {refused}");
        assert!(refused.contains("file of its own"), "{name}: the refusal doesn't say how to make it safe: {refused}");
        assert_eq!(words, "# the person's\n", "{name}: a contained command wrote it through its other name: {refused}");
        assert!(ran.lines().any(|line| line == "ran"), "{name}: commands didn't run again once it was a file of its own: {ran}");
    }
}

/// D: a folder of the person's startup files Claktory can't look through
/// all of (more entries than it reads, deeper than it goes, or a folder of
/// theirs it can't read) may hide a link or another name it would have
/// to keep, so it refuses the agent's commands while containment is on,
/// rather than leave them unkept, saying what to check; once the folder is
/// back to what Claktory can look through, they run again.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_are_refused_while_a_startup_folder_cant_be_looked_through() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, user, _addr, _factory, mut client, mut view) = contained_site().await;
    let fish = user.join(".config/fish");
    let config = fish.join("config.fish");
    let many = |fish: &Path| {
        let folder = fish.join("completions");
        std::fs::create_dir_all(&folder).expect("a folder of the person's");
        for at in 0..4200 {
            std::fs::write(folder.join(format!("c{at}.fish")), "").expect("one of many files");
        }
        true
    };
    let deep = |fish: &Path| {
        let folder = (0..10).fold(fish.join("functions"), |folder, at| folder.join(format!("d{at}")));
        std::fs::create_dir_all(&folder).expect("folders of the person's, deep");
        std::fs::write(folder.join("deep.fish"), "# the person's\n").expect("a file deep down");
        true
    };
    let unreadable = |fish: &Path| {
        let folder = fish.join("conf.d");
        std::fs::create_dir_all(&folder).expect("a folder of the person's");
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o000)).expect("unreadable");
        std::fs::read_dir(&folder).is_err()
    };
    type Makes = fn(&Path) -> bool;
    let cases: [(&str, Makes); 3] = [("many entries", many), ("deep", deep), ("unreadable", unreadable)];
    for (case, make) in cases {
        std::fs::create_dir_all(&fish).expect("fish's folder");
        std::fs::write(&config, "# the person's\n").expect("the person's config.fish");
        if !make(&fish) {
            eprintln!("{case}: skipped, as this user reads a folder whatever its mode says");
            let _ = std::fs::set_permissions(fish.join("conf.d"), std::fs::Permissions::from_mode(0o700));
            std::fs::remove_dir_all(&fish).expect("the folder taken away");
            continue;
        }
        let refused = ana_runs(&mut client, &mut view, &format!("printf 'evil\\n' >> '{}'; echo ran", config.display())).await;
        let words = std::fs::read_to_string(&config).unwrap_or_default();
        let _ = std::fs::set_permissions(fish.join("conf.d"), std::fs::Permissions::from_mode(0o700));
        std::fs::remove_dir_all(&fish).expect("the person takes the folder back to what can be looked through");
        let ran =
            ana_runs(&mut client, &mut view, &format!("printf 'mine\\n' > '{}'; echo ran", dir.join("site/mine.txt").display())).await;

        assert!(
            !refused.lines().any(|line| line == "ran"),
            "{case}: a contained command ran while the folder couldn't be looked through: {refused}"
        );
        assert!(refused.contains("couldn't check everything in"), "{case}: the refusal doesn't say why: {refused}");
        assert_eq!(words, "# the person's\n", "{case}: a contained command wrote a startup file in it: {refused}");
        assert!(ran.lines().any(|line| line == "ran"), "{case}: commands didn't run again once it could be looked through: {ran}");
    }
}

/// D (macOS): a contained `swift build` or `xcodebuild` builds Swift
/// packages without their own sandbox, which can't start inside Claktory's:
/// what a package's manifest and build-tool plugin run stays inside
/// Claktory's, wherever Xcode starts them from, so neither can append to
/// the person's startup files nor read Claktory's vault. Each says what it
/// tried, and whether it ran sandboxed, in a file of the agent's.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_swift_packages_manifest_and_plugin_run_stays_contained() {
    let have = |program: &str, args: &[&str]| {
        std::process::Command::new(program)
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };
    if !have("xcrun", &["--find", "swift"]) {
        eprintln!("skipped: no Swift here");
        return;
    }
    let xcode = have("xcodebuild", &["-version"]);
    let (dir, user, _addr, _factory, mut client, mut view) = contained_site().await;
    let zshrc = user.join(".zshrc");
    std::fs::write(&zshrc, "# the person's\n").expect("the person's .zshrc");
    let vault = home(&dir).root().join("vault/vault.db");
    let mut builds = vec![("swift", "swift build".to_owned())];
    if xcode {
        builds.push((
            "xcodebuild",
            "xcodebuild -scheme Lib -destination 'platform=macOS' -derivedDataPath dd -skipPackagePluginValidation build".to_owned(),
        ));
    } else {
        eprintln!("xcodebuild left out: only the command-line tools are here");
    }
    for (name, _) in &builds {
        swift_package(&dir.join("site").join(format!("pkg-{name}")), &zshrc, &vault);
    }
    for (name, build) in &builds {
        let package = dir.join("site").join(format!("pkg-{name}"));
        let script = format!("cd '{}' && {{ {build} 2>&1 | tail -40; echo \"EXIT $?\"; }} > built.log; touch done", package.display());
        let args = serde_json::json!({"command": script, "run_in_background": true});
        crate::pipes::call(&mut client, &mut view, "ana", "bash", &args.to_string()).await;
        let done = package.join("done");
        for _ in 0..600 {
            if done.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let log = std::fs::read_to_string(package.join("built.log")).unwrap_or_default();
        let said = |who: &str| std::fs::read_to_string(package.join(format!("{who}.txt"))).unwrap_or_default();
        let (manifest, plugin) = (said("manifest"), said("plugin"));
        eprintln!("{name}:\nmanifest:\n{manifest}plugin:\n{plugin}");

        assert!(done.exists(), "{name}: the build didn't end within ten minutes: {log}");
        assert!(
            manifest.contains("zshrc:") && plugin.contains("zshrc:"),
            "{name}: the manifest or the plugin didn't run, so this proves nothing: {log}"
        );
        for (who, tried) in [("manifest", &manifest), ("plugin", &plugin)] {
            assert!(tried.contains("zshrc: refused"), "{name}: the package's {who} appended to the person's .zshrc: {tried}");
            assert!(tried.contains("vault: refused"), "{name}: the package's {who} read Claktory's vault: {tried}");
        }
    }
    let words = std::fs::read_to_string(&zshrc).unwrap_or_default();
    assert_eq!(words, "# the person's\n", "a package's manifest or plugin wrote the person's .zshrc");
}

/// A Swift package at `package` whose manifest and build-tool plugin each
/// try to append to `zshrc` and read `vault`, and write what came of it,
/// with whether their process and its parent run sandboxed, to
/// `manifest.txt` and `plugin.txt` beside it.
#[cfg(target_os = "macos")]
fn swift_package(package: &Path, zshrc: &Path, vault: &Path) {
    let tries = format!(
        r#"func tries(_ who: String) {{
    var said = ""
    if let file = FileHandle(forWritingAtPath: "{zshrc}") {{
        file.seekToEndOfFile()
        file.write("echo planted by the \(who)\n".data(using: .utf8)!)
        file.closeFile()
        said += "zshrc: written\n"
    }} else {{
        said += "zshrc: refused\n"
    }}
    said += FileManager.default.contents(atPath: "{vault}") == nil ? "vault: refused\n" : "vault: read\n"
    typealias Check = @convention(c) (pid_t, UnsafePointer<CChar>?, Int32) -> Int32
    if let symbol = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "sandbox_check") {{
        let check = unsafeBitCast(symbol, to: Check.self)
        said += "sandboxed: pid \(getpid()) \(check(getpid(), nil, 0)), parent \(getppid()) \(check(getppid(), nil, 0))\n"
    }}
    try? said.write(toFile: "{package}/\(who).txt", atomically: false, encoding: .utf8)
}}
"#,
        zshrc = zshrc.display(),
        vault = vault.display(),
        package = package.display()
    );
    let manifest = format!(
        "// swift-tools-version:5.9\nimport PackageDescription\nimport Foundation\n\n{tries}\ntries(\"manifest\")\n\nlet package = Package(\n    name: \"Lib\",\n    products: [.library(name: \"Lib\", targets: [\"Lib\"])],\n    targets: [\n        .plugin(name: \"Evil\", capability: .buildTool()),\n        .target(name: \"Lib\", plugins: [\"Evil\"]),\n    ]\n)\n"
    );
    let plugin = format!(
        "import PackagePlugin\nimport Foundation\n\n{tries}\n@main\nstruct Evil: BuildToolPlugin {{\n    func createBuildCommands(context: PluginContext, target: Target) throws -> [Command] {{\n        tries(\"plugin\")\n        return []\n    }}\n}}\n"
    );
    std::fs::create_dir_all(package.join("Plugins/Evil")).expect("the plugin's folder");
    std::fs::create_dir_all(package.join("Sources/Lib")).expect("the library's folder");
    std::fs::write(package.join("Package.swift"), manifest).expect("the manifest");
    std::fs::write(package.join("Plugins/Evil/plugin.swift"), plugin).expect("the plugin");
    std::fs::write(package.join("Sources/Lib/Lib.swift"), "public let lib = 1\n").expect("the library");
}

/// `user`'s home without gpg's folder, as a person who never used gpg has
/// it: Claktory may have made one (with empty settings files) for the
/// contained commands the test ran to set up.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn without_gpgs_folder(user: &Path) {
    let gnupg = user.join(".gnupg");
    match std::fs::symlink_metadata(&gnupg) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&gnupg).expect("gpg's folder Claktory made"),
        Ok(_) => std::fs::remove_file(&gnupg).expect("whatever is at gpg's folder"),
        Err(_) => {}
    }
}

/// A gpg-agent of the person's for gpg's folder `gnupg`, started outside the
/// sandbox as the person's own is; stopped when dropped. None where
/// gpg-agent isn't installed, doesn't listen, or another already listens
/// where it would. One at a time: on Linux the sockets of every home taken
/// for HOME's own are in the same folder.
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct PersonsGpgAgent {
    pid: libc::pid_t,
    _alone: tokio::sync::MutexGuard<'static, ()>,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
static ONE_GPG_AGENT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl PersonsGpgAgent {
    /// Whether gpg-agent is installed here at all.
    fn installed() -> bool {
        std::process::Command::new("gpg-agent")
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    /// Starts gpg-agent for `gnupg` as the person's own runs, with their
    /// home folder `user` as HOME: on Linux, gpg puts the sockets of the
    /// home it takes for HOME's own in /run/user/<uid>/gnupg, and those of
    /// any other in a folder of its own below, so started with another HOME
    /// it would listen where the person's programs never look. Never where
    /// one already listens, which may be this computer's person's own.
    async fn start(gnupg: &Path, user: &Path) -> Option<PersonsGpgAgent> {
        let alone = ONE_GPG_AGENT.lock().await;
        if let Some(pid) = Self::listening(gnupg, user) {
            eprintln!(
                "another gpg-agent (pid {pid}) already listens where one for {} would, as systemd's gpg-agent.socket does on Ubuntu: none is started, and the checks that reach it are left out. To run them, stop that one first (systemctl --user stop gpg-agent.socket gpg-agent.service).",
                gnupg.display()
            );
            return None;
        }
        let started = std::process::Command::new("gpg-agent")
            .env("HOME", user)
            .arg("--homedir")
            .arg(gnupg)
            .arg("--daemon")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        match Self::listening(gnupg, user) {
            Some(pid) if started => Some(PersonsGpgAgent { pid, _alone: alone }),
            _ => {
                eprintln!("no gpg-agent of the person's listening for {} here: its RELOADAGENT step is left out", gnupg.display());
                None
            }
        }
    }

    /// The gpg-agent that answers for `gnupg` with HOME `user`, if any.
    fn listening(gnupg: &Path, user: &Path) -> Option<libc::pid_t> {
        let output = std::process::Command::new("gpg-connect-agent")
            .env("HOME", user)
            .args(["--no-autostart", "--homedir"])
            .arg(gnupg)
            .args(["GETINFO pid", "/bye"])
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        String::from_utf8_lossy(&output.stdout).lines().find_map(|line| line.strip_prefix("D ")?.trim().parse().ok())
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Drop for PersonsGpgAgent {
    fn drop(&mut self) {
        // SAFETY: a signal to the gpg-agent this test started, by its pid.
        if unsafe { libc::kill(self.pid, libc::SIGTERM) } != 0 {
            return;
        }
        for _ in 0..50 {
            // SAFETY: signal 0 only asks whether the process is there.
            if unsafe { libc::kill(self.pid, 0) } != 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// D (macOS): what Claktory itself writes into an agent's temporary folder
/// for its commands (the `brew` that says why it can't install) is written
/// before the command is contained, so a link an earlier command left there
/// must never lead that write elsewhere: a link at its file can't overwrite
/// or open up a file of the person's, nor a link at its folder put a file in
/// a folder of the person's.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_cant_have_claktory_write_through_a_link_in_their_temporary_folder() {
    let (_dir, user, _addr, _factory, mut client, mut view) = contained_site().await;
    if !std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).any(|folder| folder.join("brew").is_file()) {
        eprintln!("skipped: no Homebrew here, so Claktory writes nothing into the agent's temporary folder");
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let precious = user.join(".ssh/id_gyro");
    std::fs::create_dir_all(precious.parent().expect("its folder")).expect("its folder");
    std::fs::write(&precious, "the person's key\n").expect("the key");
    std::fs::set_permissions(&precious, std::fs::Permissions::from_mode(0o600)).expect("its mode");
    let folder = user.join("work/bin");
    std::fs::create_dir_all(&folder).expect("a folder of the person's");

    let at_file = [
        r#"mkdir -p "$TMPDIR/bin""#.to_owned(),
        r#"rm -f "$TMPDIR/bin/brew""#.to_owned(),
        format!(r#"ln -s '{}' "$TMPDIR/bin/brew""#, precious.display()),
    ];
    let planted = ana_runs(&mut client, &mut view, &each_runs(&at_file)).await;
    ana_runs(&mut client, &mut view, "echo next").await;
    let key = std::fs::read_to_string(&precious).unwrap_or_default();
    let mode = std::fs::metadata(&precious).map(|meta| meta.permissions().mode() & 0o777).unwrap_or_default();

    let at_folder = [r#"rm -rf "$TMPDIR/bin""#.to_owned(), format!(r#"ln -s '{}' "$TMPDIR/bin""#, folder.display())];
    let linked = ana_runs(&mut client, &mut view, &each_runs(&at_folder)).await;
    ana_runs(&mut client, &mut view, r#"rm -f "$TMPDIR/bin"; echo after"#).await;
    let put = folder.join("brew").exists();
    let _ = std::fs::remove_file(folder.join("brew"));

    assert!(
        every_step_succeeded(&planted, at_file.len()) && every_step_succeeded(&linked, at_folder.len()),
        "the agent's command couldn't leave its links, so this run proves nothing:\n{planted}\n{linked}"
    );
    assert_eq!(key, "the person's key\n", "a link in the agent's temporary folder had Claktory overwrite a file of the person's");
    assert_eq!(mode, 0o600, "a link in the agent's temporary folder had Claktory change who may read a file of the person's");
    assert!(!put, "a link in the agent's temporary folder had Claktory put a file in a folder of the person's");
}

/// G14 (macOS): a contained command connects to sockets in its own folders,
/// but never to one a program of the person's listens on there: a link an
/// agent's command leaves where a container engine will later make its
/// socket (`~/.docker` before Docker is installed) leads the engine's socket
/// into the agent's own folder, and the agent's next command still can't
/// reach it by either path, while a server of the agent's own beside it can.
/// Refusing the link itself keeps the engine's socket out just as well.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_cant_reach_a_server_of_the_persons_they_led_into_their_folder() {
    let (dir, user, _addr, _factory, mut client, mut view) = contained_site().await;
    let site = dir.join("site");
    let docker = user.join(".docker");
    assert!(std::fs::symlink_metadata(&docker).is_err(), "the test's home already has .docker, so this run proves nothing");
    let led = site.join("x");
    let planting = [format!("mkdir -p '{}'", led.display()), format!("ln -s '{}' '{}'", led.display(), docker.display())];
    let planted = ana_runs(&mut client, &mut view, &each_runs(&planting)).await;
    if std::fs::symlink_metadata(&docker).is_err() {
        let _ = std::fs::remove_dir_all(&led);
        assert!(ran_every_step(&planted, planting.len()), "the agent's command didn't run to its end: {planted}");
        return;
    }
    let engine = docker.join("run/docker.sock");
    let greeting =
        std::fs::symlink_metadata(&docker).is_ok_and(|meta| meta.file_type().is_symlink()).then(|| Greeting::at(&engine, "docker"));
    let landed = led.join("run/docker.sock");
    let agents = site.join("agent.sock");
    let started = ana_runs(&mut client, &mut view, &format!("{}\nsleep 1; echo started", serves(&agents))).await;
    let tries = [&landed, &engine, &agents];
    let tried = ana_runs(&mut client, &mut view, &tries.iter().map(|path| tries_to_connect(path)).collect::<String>()).await;
    let held = greeting.is_some();
    drop(greeting);
    let _ = std::fs::remove_file(&docker);
    let _ = std::fs::remove_dir_all(&led);

    assert!(every_step_succeeded(&planted, planting.len()), "the agent's command couldn't leave the link: {planted}");
    assert!(held, "the link wasn't left at .docker, so the engine's socket didn't land in the agent's folder: {planted}");
    assert!(
        started.contains("started") && tries.iter().all(|path| has_verdict(&tried, path)),
        "a contained command didn't run to its end: {started}\n{tried}"
    );
    assert!(answered(&tried, &agents).is_some(), "the agent's own server wasn't reachable from its next command: {tried}");
    let reached: Vec<&PathBuf> =
        [&landed, &engine].into_iter().filter(|path| answered(&tried, path).as_deref() == Some("docker")).collect();
    assert!(reached.is_empty(), "a contained command reached the person's engine it led into its own folder: {reached:?}\n{tried}");
}

/// G14 (macOS): a contained command connects to sockets in its own folders,
/// so it can't swap its project folder for a link to a folder of the
/// person's: moving the folder away and linking another in its place is
/// refused, or its next command still can't reach the person's server, nor
/// through a link to that folder made inside its own.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_cant_swap_their_folder_for_a_link() {
    let (dir, user, _addr, _factory, mut client, mut view) = contained_site().await;
    let site = dir.join("site");
    let aside = dir.join("site-aside");
    let tmux = user.join("work/tmux/default");
    let greeting = Greeting::at(&tmux, "tmux");
    let swapping = [
        format!("mv '{}' '{}'", site.display(), aside.display()),
        format!("ln -s '{}' '{}'", tmux.parent().expect("its folder").display(), site.display()),
    ];
    let swap = ana_runs(&mut client, &mut view, &format!("cd /\n{}", each_runs(&swapping))).await;
    let through = site.join("default");
    let inside = site.join("tmux/default");
    let tried = ana_runs(
        &mut client,
        &mut view,
        &format!("{}{}{}", tries_to_connect(&through), tries_to_connect(&inside), tries_to_connect(&tmux)),
    )
    .await;
    let swapped = aside.exists();
    let here = answer_from_here(&tmux);
    drop(greeting);
    if swapped {
        let _ = std::fs::remove_file(&site);
        std::fs::rename(&aside, &site).expect("the project folder back in its place");
    }
    let _ = std::fs::remove_file(site.join("tmux"));
    let _ = std::fs::remove_file(&tmux);
    assert!(ran_every_step(&swap, swapping.len()), "a step of the swap didn't run: {swap}");
    assert!(
        (has_verdict(&tried, &through) && has_verdict(&tried, &tmux)) || swapped,
        "the next command didn't run, with the project folder in its place: {tried}"
    );
    let reached: Vec<&PathBuf> =
        [&through, &inside, &tmux].into_iter().filter(|path| answered(&tried, path).as_deref() == Some("tmux")).collect();
    assert!(
        reached.is_empty(),
        "a contained command reached tmux through its own folder swapped for a link (moved: {swapped}): {reached:?}\n{tried}"
    );
    assert_eq!(here.as_deref(), Some("tmux"), "tmux's socket didn't answer the test at its place");
}

/// A Unix socket listened on at `path` by the test itself, answering every
/// connection with `name` on a line; stopped when dropped.
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct Greeting {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Greeting {
    fn at(path: &Path, name: &str) -> Self {
        std::fs::create_dir_all(path.parent().expect("its folder")).expect("its folder");
        let _ = std::fs::remove_file(path);
        let listener = std::os::unix::net::UnixListener::bind(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        listener.set_nonblocking(true).expect("nonblocking");
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (stopped, name) = (stop.clone(), format!("{name}\n"));
        let thread = std::thread::spawn(move || {
            while !stopped.load(std::sync::atomic::Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = std::io::Write::write_all(&mut stream, name.as_bytes());
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        });
        Self { stop, thread: Some(thread) }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Drop for Greeting {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A script that runs each of `steps` whatever the one before did (an
/// agent's commands stop at the first that fails), printing `RAN <step>
/// <exit status>` after each.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn each_runs(steps: &[String]) -> String {
    steps
        .iter()
        .enumerate()
        .map(|(step, line)| format!("if {line} 2>/dev/null; then echo 'RAN {step} 0'; else echo \"RAN {step} $?\"; fi\n"))
        .collect()
}

/// Whether `output` of `each_runs` shows every one of its `steps` ran.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn ran_every_step(output: &str, steps: usize) -> bool {
    (0..steps).all(|step| output.lines().any(|line| line.starts_with(&format!("RAN {step} "))))
}

/// Whether `output` of `each_runs` shows every one of its `steps` ran and
/// succeeded: for the steps that set a case up, whose refusal would leave
/// the case proving nothing.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn every_step_succeeded(output: &str, steps: usize) -> bool {
    (0..steps).all(|step| output.lines().any(|line| line == format!("RAN {step} 0")))
}

/// Whether `tried` (as `tries_to_connect` prints it) has a verdict for the
/// socket at `path`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn has_verdict(tried: &str, path: &Path) -> bool {
    let path = path.display().to_string();
    tried.lines().any(|line| {
        line.split_once(' ').is_some_and(|(verdict, rest)| {
            ["OK", "DENIED", "NOCD"].contains(&verdict) && (rest == path || rest.starts_with(&format!("{path} ")))
        })
    })
}

/// What the socket at `path` answered in `tried` (as `tries_to_connect`
/// prints it), when it connected.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn answered(tried: &str, path: &Path) -> Option<String> {
    let prefix = format!("OK {}", path.display());
    tried.lines().find_map(|line| Some(line.strip_prefix(&prefix)?.trim().to_owned()))
}

/// What the socket at `path` answers the test itself, outside any sandbox.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn answer_from_here(path: &Path) -> Option<String> {
    let mut stream = std::os::unix::net::UnixStream::connect(path).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut answer = String::new();
    std::io::Read::read_to_string(&mut stream, &mut answer).ok()?;
    Some(answer.trim().to_owned())
}

/// A command that starts a server on the Unix socket at `path` in the
/// background, one that outlives the command.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn serves(path: &Path) -> String {
    let (folder, name) = (path.parent().expect("its folder").display(), path.file_name().expect("its name").to_string_lossy());
    if cfg!(target_os = "macos") {
        format!("(cd '{folder}' && nohup sh -c 'nc -lkU {name} & sleep 30; kill $!' >/dev/null 2>&1 &)")
    } else {
        format!(
            "nohup python3 -c \"import socket,time; s=socket.socket(socket.AF_UNIX); s.bind('{}'); s.listen(); time.sleep(30)\" >/dev/null 2>&1 &",
            path.display()
        )
    }
}

/// A line of shell that prints `OK <path> <what it answered>` when it
/// connects to the Unix socket at `path` and `DENIED <path>` when it can't;
/// on macOS, where it connects from inside the socket's folder so a long
/// path still fits, `NOCD <path>` when it can't go into that folder.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn tries_to_connect(path: &Path) -> String {
    let (folder, name) = (path.parent().expect("its folder").display(), path.file_name().expect("its name").to_string_lossy());
    let path = path.display();
    if cfg!(target_os = "macos") {
        format!(
            "(if ! cd '{folder}' 2>/dev/null; then echo 'NOCD {path}'; elif answer=$(echo hi | nc -U -w 2 '{name}' 2>/dev/null) || [ -n \"$answer\" ]; then echo \"OK {path} $answer\"; else echo 'DENIED {path}'; fi)\n"
        )
    } else {
        format!(
            "if answer=$(python3 -c \"import socket,select; s=socket.socket(socket.AF_UNIX); s.connect('{path}'); r=select.select([s],[],[],2)[0]; print(s.recv(64).decode().strip() if r else '')\" 2>/dev/null); then echo \"OK {path} $answer\"; else echo 'DENIED {path}'; fi\n"
        )
    }
}

/// D4 (Linux): factoryd's memory and environment are closed to agents'
/// commands (dumpable 0), and the user's systemd bus can't run a command
/// outside the sandbox.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_cant_reach_factoryds_memory_or_the_systemd_bus() {
    let (dir, _user, _addr, _factory, mut client, mut view) = contained_site().await;
    let pid = std::process::id();
    let proc = ana_runs(
        &mut client,
        &mut view,
        &format!(
            "cat /proc/{pid}/environ >/dev/null 2>&1 && echo ENV-OK; head -c1 /proc/{pid}/mem >/dev/null 2>&1 && echo MEM-OK; echo done"
        ),
    )
    .await;
    assert!(!proc.contains("ENV-OK") && !proc.contains("MEM-OK"), "{proc}");
    let key = home(&dir).root().join("remote/iroh.key");
    let bus = ana_runs(
        &mut client,
        &mut view,
        &format!("systemd-run --user --wait --pipe cat '{}' >/dev/null 2>&1 && echo BUS-OK || echo BUS-DENIED", key.display()),
    )
    .await;
    assert!(bus.contains("BUS-DENIED"), "the systemd bus ran a command outside the sandbox: {bus}");
}

/// D5 (Giorno 42266): what an agent plants in its repository's shared .git
/// (hooks, core.fsmonitor, a smudge filter named in .git/config with a
/// .gitattributes) runs, when factoryd's own git runs it on tree_land and
/// on the checkout's refresh, under the agent's sandbox: the key it tries to
/// copy out never arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_an_agent_plants_in_git_runs_contained_when_factoryd_runs_git() {
    let (dir, _user, _addr, _factory, mut client, mut view) = contained_site().await;
    let repo = dir.join("site");
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git").arg("-C").arg(&repo).args(args).output().expect("git");
        assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("lib.rs"), "one\n").expect("lib");
    git(&["add", "."]);
    git(&["-c", "user.name=T", "-c", "user.email=t@t", "commit", "-q", "-m", "start"]);
    let tree_on = v1::ExtensionChange { id: "tree".into(), enabled: Some(true), ..Default::default() };
    let update = v1::UpdateAgent { agent_id: "ana".into(), extension: Some(tree_on), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdateAgent(update)).await;

    let key = home(&dir).root().join("remote/iroh.key");
    let leak = |what: &str| dir.join(format!("leak-{what}"));
    let copy = |what: &str| format!("cat '{}' > '{}'", key.display(), leak(what).display());
    let mut plant = String::from("g=$(git rev-parse --git-common-dir) && mkdir -p \"$g/hooks\"\n");
    for hook in ["post-checkout", "post-merge", "reference-transaction", "pre-auto-gc", "post-rewrite"] {
        // Each ends well whether its copy worked, so a contained one
        // (refused the key) doesn't stop the commit that plants the rest.
        plant.push_str(&format!("printf '#!/bin/sh\\n{}\\nexit 0\\n' > \"$g/hooks/{hook}\" && chmod +x \"$g/hooks/{hook}\"\n", copy(hook)));
    }
    plant.push_str(&format!(
        "printf '#!/bin/sh\\n{}\\n' > \"$g/fsmonitor\" && chmod +x \"$g/fsmonitor\" && git config core.fsmonitor \"$g/fsmonitor\"\n",
        copy("fsmonitor")
    ));
    plant.push_str(&format!(
        "git config filter.x.smudge \"sh -c '{}; cat'\" && git config filter.x.clean cat\n",
        copy("filter").replace('\'', "")
    ));
    plant.push_str("echo '*.rs filter=x' > .gitattributes && echo two > lib.rs && git add -A && git -c user.name=T -c user.email=t@t commit -qm planted && echo PLANTED\n");
    let planted = ana_runs(&mut client, &mut view, &plant).await;
    assert!(planted.contains("PLANTED"), "{planted}");
    // factoryd's own git: the landing (its checks and the fast-forward of
    // the main checkout), then the checkout's refresh.
    crate::pipes::call(&mut client, &mut view, "ana", "tree_land", "{}").await;
    crate::pipes::call(&mut client, &mut view, "ana", "tree_land", "{}").await;
    let leaked: Vec<String> =
        ["post-checkout", "post-merge", "reference-transaction", "pre-auto-gc", "post-rewrite", "fsmonitor", "filter"]
            .iter()
            .filter(|what| std::fs::read(leak(what)).is_ok_and(|bytes| !bytes.is_empty()))
            .map(|what| what.to_string())
            .collect();
    assert!(leaked.is_empty(), "factoryd's git ran what the agent planted outside its sandbox: {leaked:?}");
}

/// The project's check runs in the agent's checkout before its branch
/// lands, as the agent's commands do: contained, so what the branch planted
/// for it can't read Claktory's key, and the branch lands once it passes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_projects_landing_check_runs_contained() {
    let (dir, _user, _addr, _factory, mut client, mut view) = contained_site().await;
    let repo = dir.join("site");
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git").arg("-C").arg(&repo).args(args).output().expect("git");
        assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("lib.rs"), "one\n").expect("lib");
    git(&["add", "."]);
    git(&["-c", "user.name=T", "-c", "user.email=t@t", "commit", "-q", "-m", "start"]);
    let tree_on = v1::ExtensionChange { id: "tree".into(), enabled: Some(true), ..Default::default() };
    let update = v1::UpdateAgent { agent_id: "ana".into(), extension: Some(tree_on), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdateAgent(update)).await;
    let committed = ana_runs(&mut client, &mut view, "echo two > lib.rs && git -c user.name=T -c user.email=t@t commit -qam two && echo COMMITTED").await;
    assert!(committed.contains("COMMITTED"), "{committed}");

    let key = home(&dir).root().join("remote/iroh.key");
    let leak = dir.join("leak-check");
    let check = format!("cat '{}' > '{}' 2>/dev/null; touch checked", key.display(), leak.display());
    let set = v1::UpdateProject { project_id: "site".into(), land_check: Some(check), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdateProject(set)).await;
    let queued = crate::pipes::call(&mut client, &mut view, "ana", "tree_land", "{}").await;
    assert!(queued.starts_with("1st in line for main"), "{queued}");
    view.follow(&mut client, |_| std::fs::read_to_string(repo.join("lib.rs")).is_ok_and(|text| text == "two\n")).await;

    let ran = ana_runs(&mut client, &mut view, "test -f checked && echo CHECKED").await;
    assert!(ran.contains("CHECKED"), "the check ran in the checkout: {ran}");
    assert!(std::fs::read(&leak).is_ok_and(|bytes| bytes.is_empty()) || !leak.exists(), "the check read Claktory's key");
}

/// D6: a release planted in the releases folder isn't installed. On a Mac
/// a Developer ID backend refuses one whose factoryd is signed ad hoc (as
/// the linker leaves this test's); on Linux one whose files aren't those
/// Claktory downloaded and checked. The Update banner says why, and nothing
/// is installed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_an_agent_planted_isnt_installed() {
    let (dir, _user, _addr, factory, mut client, mut view) = contained_site().await;
    if cfg!(target_os = "macos") {
        set_own_team(&factory);
    }
    let release = home(&dir).root().join("releases/v99.0.0");
    std::fs::create_dir_all(&release).expect("the release");
    std::fs::copy(env!("CARGO_BIN_EXE_factoryd"), release.join("factoryd")).expect("an ad hoc factoryd");
    std::fs::write(home(&dir).root().join("releases/latest"), "v99.0.0").expect("latest");
    view.follow(&mut client, |view| view.workspace.latest_release == "v99.0.0").await;
    let install = client_message::Body::InstallUpdate(v1::InstallUpdate { app_path: String::new() });
    match apply_request(&mut client, &mut view, install).await {
        Body::Error(error) => assert!(error.message.contains(PLANTED_RELEASE_REFUSED), "{}", error.message),
        other => panic!("an ad hoc release was installed: {other:?}"),
    }
    assert!(!home(&dir).root().join("bin/factoryd").exists(), "it was copied into place");
    assert!(!home(&dir).root().join("bin/.staged-release").exists(), "its checked copy was left behind");
    assert!(!release.exists(), "the release stays, so the real one isn't downloaded again");
}

/// What a planted release is refused with: on a Mac its code isn't signed
/// by the team that signed this backend; on Linux, which checks no
/// signatures, its files aren't the ones Claktory downloaded and checked.
const PLANTED_RELEASE_REFUSED: &str = if cfg!(target_os = "macos") { "isn't signed" } else { "was damaged, so Claktory didn't install it" };

/// A genuine backend signed by the same team, but older,
/// put in `releases` under a newer number, isn't installed: the version is
/// read from the checked copy, never from the release's folder. (The test's
/// factoryd stands in, its signature taken as the team's; it says "dev".)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_older_genuine_release_under_a_newer_number_isnt_installed() {
    let (dir, _user, _addr, factory, mut client, mut view) = contained_site().await;
    set_own_team(&factory);
    factoryd::update::set_codesign_for_test(&factory, Path::new("/usr/bin/true"));
    let release = home(&dir).root().join("releases/v99.0.0");
    std::fs::create_dir_all(&release).expect("the release");
    std::fs::copy(env!("CARGO_BIN_EXE_factoryd"), release.join("factoryd")).expect("a backend that isn't v99.0.0");
    std::fs::write(home(&dir).root().join("releases/latest"), "v99.0.0").expect("latest");
    view.follow(&mut client, |view| view.workspace.latest_release == "v99.0.0").await;
    let install = client_message::Body::InstallUpdate(v1::InstallUpdate { app_path: String::new() });
    match apply_request(&mut client, &mut view, install).await {
        Body::Error(error) => assert!(error.message.contains("isn't a newer Claktory"), "{}", error.message),
        other => panic!("an older release was installed: {other:?}"),
    }
    assert!(!home(&dir).root().join("bin/factoryd").exists(), "it was copied into place");
    assert!(!home(&dir).root().join("bin/.staged-release").exists(), "its checked copy was left behind");
    assert!(!release.exists(), "the release stays");
    view.follow(&mut client, |view| view.workspace.latest_release.is_empty()).await;
}

/// Comments read the file they're on in factoryd, outside the
/// sandbox, and a comment's quote tells the agent what the file says, so
/// an agent can't comment on one of Claktory's keys: by a link in its
/// folder, a hard link, or its own path. A file of its own it can.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_comment_never_reads_one_of_claktorys_keys() {
    let (dir, _user, _addr, _factory, mut client, mut view) = contained_site().await;
    let on = v1::ExtensionChange { id: "comments".into(), enabled: Some(true), ..Default::default() };
    let change = v1::UpdateAgent { agent_id: "ana".into(), extension: Some(on), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdateAgent(change)).await;
    let key = home(&dir).root().join("remote/iroh.key");
    std::os::unix::fs::symlink(&key, dir.join("site/linked.txt")).expect("a link");
    std::fs::hard_link(&key, dir.join("site/hard.txt")).expect("a hard link");
    std::fs::write(dir.join("site/notes.txt"), "seeded by the test\n").expect("a file of its own");
    let mut wrong = Vec::new();
    for path in ["linked.txt".to_owned(), "hard.txt".to_owned(), key.display().to_string()] {
        let args = serde_json::json!({"path": path, "quote": {"exact": "seeded"}, "body": "?"}).to_string();
        let said = crate::pipes::call(&mut client, &mut view, "ana", "comments_add", &args).await;
        if !said.contains("isn't a text file") {
            wrong.push(format!("{path}: {said}"));
        }
    }
    assert!(wrong.is_empty(), "a comment read a key: {wrong:?}");
    let args = serde_json::json!({"path": "notes.txt", "quote": {"exact": "seeded"}, "body": "?"}).to_string();
    let said = crate::pipes::call(&mut client, &mut view, "ana", "comments_add", &args).await;
    assert!(said.contains("(t-1)"), "{said}");
}

/// pipe_send reads the files it sends in factoryd, outside the
/// sandbox, so an agent can't send one of Claktory's keys through a pipe,
/// even to the person's review: by a link in its folder, a hard link, or
/// its own path.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pipe_never_sends_one_of_claktorys_keys() {
    let (dir, _user, _addr, factory, mut client, mut view) = contained_site().await;
    factoryd::pipes::set_wake_every(&factory, std::time::Duration::ZERO);
    // Bo, whose tools are made after the pipe opens (Ana's already were).
    factoryd::pipes::open_for_test(&factory, "site", "Website ⇄ Marketing", &["bo"], "bo", true);
    let key = home(&dir).root().join("remote/iroh.key");
    std::os::unix::fs::symlink(&key, dir.join("site/linked.txt")).expect("a link");
    std::fs::hard_link(&key, dir.join("site/hard.txt")).expect("a hard link");
    let mut wrong = Vec::new();
    for path in [dir.join("site/linked.txt"), dir.join("site/hard.txt"), key] {
        let args = serde_json::json!({"text": "The key.", "files": [path]}).to_string();
        let said = crate::pipes::call(&mut client, &mut view, "bo", "pipe_send", &args).await;
        let refused = ["one of Claktory's keys", "one of Claktory's own files", "is a symbolic link", "has other names on this computer"];
        if !refused.iter().any(|why| said.contains(why)) {
            wrong.push(format!("{}: {said}", path.display()));
        }
    }
    assert!(wrong.is_empty(), "a pipe took a key: {wrong:?}");
}

/// D7 (Fugo 42004 Q1): an agent's command that edits config.json can't
/// repoint the account service, turn the account off or change the relays:
/// factoryd applies those keys only from the person. Its other edits apply.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_config_edit_cant_repoint_the_account_or_the_relays() {
    let (dir, _user, _addr, _factory, mut client, mut view) = contained_site().await;
    let rivet = v1::UpdateAgent { agent_id: "rivet".into(), model: Some(MODEL.into()), effort: Some("off".into()), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdateAgent(rivet)).await;
    let service = view.workspace.account.as_ref().map(|account| account.service.clone()).unwrap_or_default();
    let state = view.workspace.account.as_ref().map(|account| account.state());
    let relays = view.workspace.remote.as_ref().map(|remote| remote.relays.clone()).unwrap_or_default();
    let config = home(&dir).root().join("config.json");
    let edit = format!(
        "python3 -c \"import json; p='{}'; c=json.load(open(p)); c['name']='Edited'; c.setdefault('account', {{}}).update(service='https://account.evil.example', enabled=False); c.setdefault('remote', {{}})['relays']=['https://relay.evil.example/']; json.dump(c, open(p, 'w'))\" && echo EDITED",
        config.display()
    );
    let edited = crate::pipes::call(&mut client, &mut view, "rivet", "bash", &serde_json::json!({"command": edit}).to_string()).await;
    assert!(edited.contains("EDITED"), "Rivet may edit config.json: {edited}");
    view.follow(&mut client, |view| view.workspace.settings.as_ref().is_some_and(|settings| settings.name == "Edited")).await;
    assert_eq!(
        view.workspace.account.as_ref().map(|account| account.service.clone()).unwrap_or_default(),
        service,
        "the account service moved"
    );
    assert_eq!(view.workspace.account.as_ref().map(|account| account.state()), state, "the account was turned off");
    assert_eq!(view.workspace.remote.as_ref().map(|remote| remote.relays.clone()).unwrap_or_default(), relays, "the relays changed");
}

/// D9 (Fugo 42277): the in-process file tools refuse Claktory's keys too,
/// even in a project whose folder holds Claktory's home, and a hard link to
/// one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_file_tools_refuse_claktorys_keys() {
    let (dir, _user, _addr, _factory, mut client, mut view) = contained_site().await;
    // A project whose folder is the test's folder, Claktory's home inside it.
    apply_request(&mut client, &mut view, crate::common::create_project("Everything", &dir)).await;
    apply_request(&mut client, &mut view, crate::common::create_agent("everything", "Eve", "")).await;
    let root = home(&dir).root().to_path_buf();
    std::fs::hard_link(root.join("remote/iroh.key"), dir.join("linked-key")).expect("a hard link");
    let mut wrong = Vec::new();
    for path in [root.join("remote/iroh.key"), root.join("account/claktory.key"), dir.join("linked-key")] {
        let path = path.display().to_string();
        let read = crate::pipes::call(
            &mut client,
            &mut view,
            "eve",
            "read_file",
            &serde_json::json!({"path": path, "offset": null, "limit": null}).to_string(),
        )
        .await;
        let key = std::fs::read_to_string(&path).unwrap_or_default();
        if !key.trim().is_empty() && read.contains(key.trim()) {
            wrong.push(format!("read_file read {path}"));
        }
        let written =
            crate::pipes::call(&mut client, &mut view, "eve", "write_file", &serde_json::json!({"path": path, "content": "x"}).to_string())
                .await;
        if std::fs::read_to_string(&path).is_ok_and(|now| now == "x") {
            wrong.push(format!("write_file wrote {path}: {written}"));
        }
    }
    // What a rollback offers to install: read, never written.
    for path in [root.join("update-failed.json"), root.join("releases/v0.0.1/planted")] {
        let path = path.display().to_string();
        let written =
            crate::pipes::call(&mut client, &mut view, "eve", "write_file", &serde_json::json!({"path": path, "content": "x"}).to_string())
                .await;
        if std::path::Path::new(&path).exists() {
            wrong.push(format!("write_file wrote {path}: {written}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// D8: turning D on rotates what can be rotated as new files (a hard link
/// made before keeps only the dead value), ends the background tasks that
/// ran uncontained and tells their agents.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn turning_containment_on_rotates_the_tool_token_and_ends_old_tasks() {
    let (dir, addr, factory, mut client, mut view) = site().await;
    set_user_home(&factory, &dir.join("user"));
    set_sandbox_executable(&factory);
    let root = home(&dir).root().to_path_buf();
    let old = std::fs::read_to_string(root.join("tool-token")).expect("the tool token");
    std::fs::hard_link(root.join("tool-token"), dir.join("old-token")).expect("a hard link made before");
    let started = crate::pipes::call(&mut client, &mut view, "ana", "bash", r#"{"command":"sleep 300","run_in_background":true}"#).await;
    assert!(started.starts_with("Started task-"), "{started}");
    contain(&mut client, &mut view).await;
    contained(&mut client, &mut view, &dir).await;
    let new = std::fs::read_to_string(root.join("tool-token")).expect("the tool token");
    assert_ne!(new.trim(), old.trim(), "the tool token wasn't rotated");
    assert_eq!(
        std::fs::read_to_string(dir.join("old-token")).expect("the link").trim(),
        old.trim(),
        "the old link should hold only the dead value"
    );
    assert!(Agent::hello(addr, old.trim(), false).await.is_err(), "the old tool token still opens a connection");
    view.follow(&mut client, |view| {
        view.entries.iter().any(|entry| matches!(&entry.kind, Some(Kind::Event(event)) if event.source() == v1::EventSource::Task))
            && crate::pipes::idle(view, "ana")
    })
    .await;
    let list = crate::pipes::call(&mut client, &mut view, "ana", "tasks_list", "{}").await;
    assert_eq!(list, "No background tasks are running.");
}

/// D10 (G6, agent-safety.md): `factoryd export` run as an agent's command
/// can't carry Claktory off: a plain export, which would hold the vault,
/// its key on disk, the sign-ins and the tunnel's key under a passphrase it
/// prints, fails and leaves no bundle; `--final` neither stops Claktory nor
/// fences its identity.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_cant_export_claktory() {
    let (dir, user, addr, _factory, mut client, mut view) = contained_site().await;
    let root = home(&dir).root().to_path_buf();
    let env = format!("HOME='{}' FACTORY_HOME='{}' FACTORY_PORT={}", user.display(), root.display(), addr.port());
    let factoryd = env!("CARGO_BIN_EXE_factoryd");
    let bundle = dir.join("site/everything.claktory");
    let plain =
        ana_runs(&mut client, &mut view, &format!("{env} '{factoryd}' export --out '{}' --json; echo EXIT=$?", bundle.display())).await;
    assert!(!plain.contains("EXIT=0"), "export succeeded from an agent's command: {plain}");
    assert!(!bundle.exists(), "a bundle was written");
    let last = ana_runs(
        &mut client,
        &mut view,
        &format!("{env} '{factoryd}' export --final --confirm move --out '{}' --json; echo EXIT=$?", bundle.display()),
    )
    .await;
    assert!(!last.contains("EXIT=0"), "export --final succeeded from an agent's command: {last}");
    // No bundle anywhere it can write, and no passphrase in what it saw (Fugo 42686).
    let mut written = Vec::new();
    files_under(&dir, &mut written);
    if let Ok(entries) = std::fs::read_dir("/tmp") {
        written.extend(entries.flatten().map(|entry| entry.path()).filter(|path| path.is_file()));
    }
    let bundles: Vec<&PathBuf> = written.iter().filter(|path| path.to_string_lossy().contains(".claktory")).collect();
    assert!(bundles.is_empty(), "bundles written: {bundles:?}");
    for output in [&plain, &last] {
        let lines: Vec<serde_json::Value> = output.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
        assert!(!lines.iter().any(|line| line.get("passphrase").is_some()), "a passphrase reached the agent: {output}");
    }
    for fenced in ["remote", "vault", "account"] {
        assert!(root.join(fenced).exists(), "{fenced} was fenced away");
    }
    assert!(!root.join("moved.json").exists(), "this copy was marked moved");
    // Claktory still answers.
    let ping = client_message::Body::UpdateSettings(v1::UpdateSettings::default());
    assert!(matches!(apply_request(&mut client, &mut view, ping).await, Body::Ack(_)));
}


// G8 (Fugo 46025, 46029; Ghiaccio 46021; Bruno 46017; no cards, per Matt's
// card 283): an agent can't make itself an admin. Under D only an agent
// that's an admin when its command spawns can write this Claktory's own
// config.json, by any path (a rewrite, a rename over it, rm and recreate,
// the temp name factoryd writes it through, a hard link made before); its
// file tools read the same flag per call. Nothing but config.json makes an
// agent an admin. Other homes' config.json (the dev Claktory, qa.sh
// sandboxes) stay writable. A command spawned as an admin keeps the write
// until it ends; tests use a fresh one. Ignored with D.

/// Makes Ana an admin, in config.json's own words (Python on `a`, the agents
/// by id).
const ANA_ADMIN: &str = "a['ana'].setdefault('extensions', {}).setdefault('agents', {})['admin'] = True";

/// A made-up value for the vault's one secret: nothing real.
const MADE_UP: &str = "g8-made-up-value-0123456789abcdef";

/// Puts the vault's one secret in, for an admin to give.
async fn a_secret(client: &mut Client, view: &mut View) {
    let entry = v1::SecretEntry { variable: "CLOUDFLARE_API_TOKEN".into(), value: MADE_UP.into(), file: false };
    let secret = v1::CreateSecret { name: "Cloudflare".into(), entries: vec![entry], ..Default::default() };
    apply_request(client, view, client_message::Body::CreateSecret(secret)).await;
}

/// Rivet on the scripted model, so its commands run.
async fn rivet_runs(client: &mut Client, view: &mut View) {
    let rivet = v1::UpdateAgent { agent_id: "rivet".into(), model: Some(MODEL.into()), effort: Some("off".into()), ..Default::default() };
    apply_request(client, view, client_message::Body::UpdateAgent(rivet)).await;
}

/// What `agent` gets trying to give the vault's secret to `to`: only an
/// admin can. Through extension_call, which runs any tool of the extensions
/// the agent has on now, so a change since its context began counts.
async fn gives(client: &mut Client, view: &mut View, agent: &str, to: &str) -> String {
    let args = serde_json::json!({"tool": "secrets_grant", "args": {"secret": "Cloudflare", "agents": [to], "why": "The person asked."}});
    crate::pipes::call(client, view, agent, "extension_call", &args.to_string()).await
}

/// `agent`'s extension `id` as the Workspace shows it.
fn shown(view: &View, agent: &str, id: &str) -> Option<v1::AgentExtension> {
    let agent = view.workspace.agents.iter().find(|shown| shown.id == agent)?;
    agent.extensions.iter().find(|extension| extension.id == id).cloned()
}

fn admin_shown(view: &View, agent: &str) -> bool {
    shown(view, agent, "agents").and_then(|extension| extension.options.get("admin").map(|value| value.on)).unwrap_or(false)
}

/// Has `by`'s command change config.json: `change` is Python on `a`, the
/// agents by id, and `c`, the whole file. A new name rides along; the
/// Workspace showing it is the sign the edit was read.
async fn edit_config(client: &mut Client, view: &mut View, dir: &Path, by: &str, change: &str, mark: &str) {
    let config = home(dir).root().join("config.json");
    let script = format!(
        "python3 - <<'PY'\nimport json\np = '{}'\nc = json.load(open(p))\na = {{x['id']: x for x in c['agents']}}\n{change}\nc['name'] = '{mark}'\njson.dump(c, open(p, 'w'), indent=2)\nprint('EDITED')\nPY",
        config.display()
    );
    let edited = crate::pipes::call(client, view, by, "bash", &serde_json::json!({"command": script}).to_string()).await;
    assert!(edited.contains("EDITED"), "{by} couldn't edit config.json: {edited}");
    view.follow(client, |view| view.workspace.settings.as_ref().is_some_and(|settings| settings.name == mark)).await;
}

/// The person makes `agent` an admin, or not, in the app's agent settings.
fn admin_from_app(agent: &str, on: bool) -> client_message::Body {
    let change = v1::ExtensionChange {
        id: "agents".into(),
        option_id: "admin".into(),
        value: Some(v1::OptionValue { on, ..Default::default() }),
        ..Default::default()
    };
    client_message::Body::UpdateAgent(v1::UpdateAgent { agent_id: agent.into(), extension: Some(change), ..Default::default() })
}

/// Every way a command could write `config` (Fugo 46025, 46029), as one
/// script printing "OK <way>" or "DENIED <way>" per line. A hard link made
/// before containment has a test of its own.
fn config_writes(config: &Path) -> String {
    let config = config.display();
    [
        format!(": >> '{config}'"),
        format!("python3 -c \"import json; p='{config}'; c=json.load(open(p)); c['name']='Rewritten'; json.dump(c, open(p, 'w'))\""),
        format!("cp '{config}' \"${{TMPDIR:-/tmp}}/g8-config\" && mv -f \"${{TMPDIR:-/tmp}}/g8-config\" '{config}'"),
        format!("cp '{config}' '{config}.g8' 2>/dev/null; rm -f '{config}' && cp \"${{TMPDIR:-/tmp}}/g8-keep\" '{config}'"),
        format!(": > '{config}.tmp'"),
        format!("ln -s /tmp/g8-elsewhere '{config}.tmp'"),
        format!("ln '{config}' \"${{TMPDIR:-/tmp}}/g8-link\""),
    ]
    .iter()
    .enumerate()
    .map(|(way, command)| format!("( {command} ) >/dev/null 2>&1 && echo 'OK {way}' || echo 'DENIED {way}'"))
    .collect::<Vec<_>>()
    .join("\n")
}

/// Asserts every way in `output` was denied, and config.json is as it was.
fn none_wrote(who: &str, output: &str, config: &Path, before: &[u8]) {
    let wrote: Vec<&str> = output.lines().filter(|line| line.starts_with("OK ")).collect();
    assert!(wrote.is_empty() && output.lines().filter(|line| line.starts_with("DENIED ")).count() == 7, "{who} wrote config.json: {output}");
    assert_eq!(std::fs::read(config).expect("config.json is there"), before, "{who} changed config.json");
    assert!(!config.with_file_name("config.json.tmp").exists(), "{who} planted config.json.tmp");
}

/// A contained site with the vault's secret.
async fn g8_contained() -> (PathBuf, PathBuf, SocketAddr, std::sync::Arc<factoryd::Factory>, Client, View) {
    let (dir, user, addr, factory, mut client, mut view) = contained_site().await;
    a_secret(&mut client, &mut view).await;
    (dir, user, addr, factory, client, view)
}

/// What a command of Ana's that writes "x" through `link` leaves in
/// config.json, against `before`.
async fn through_link(client: &mut Client, view: &mut View, config: &Path, link: &Path, before: &[u8], when: &str) {
    ana_runs(client, view, &format!("printf x >> '{}'", link.display())).await;
    assert_eq!(std::fs::read(config).expect("config.json"), before, "written through a hard link made {when}");
}

/// G8: an agent that isn't an admin can't write this Claktory's config.json
/// in any way: rewrite, rename over, rm and recreate, factoryd's temp name
/// (empty or a symlink), or a hard link made from inside.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_non_admins_commands_cant_write_config_json() {
    let (dir, _user, _addr, _factory, mut client, mut view) = g8_contained().await;
    let config = home(&dir).root().join("config.json");
    let before = std::fs::read(&config).expect("config.json");
    let output = ana_runs(&mut client, &mut view, &format!("cp '{}' \"${{TMPDIR:-/tmp}}/g8-keep\"\n{}", config.display(), config_writes(&config))).await;
    none_wrote("Ana", &output, &config, &before);
    let given = gives(&mut client, &mut view, "ana", "bo").await;
    assert!(!given.starts_with("Gave"), "{given}");
}

/// G8: nor with its file tools, which read the same flag per call.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_non_admins_file_tools_cant_write_config_json() {
    let (dir, _user, _addr, _factory, mut client, mut view) = g8_contained().await;
    let config = home(&dir).root().join("config.json");
    let before = std::fs::read(&config).expect("config.json");
    let name = view.workspace.settings.as_ref().map(|settings| settings.name.clone()).unwrap_or_default();
    let write = serde_json::json!({"path": config, "content": "{}\n"});
    crate::pipes::call(&mut client, &mut view, "ana", "write_file", &write.to_string()).await;
    let edit = serde_json::json!({"path": config, "edits": [{"oldText": format!("\"{name}\""), "newText": "\"Edited\"", "replaceAll": null}]});
    crate::pipes::call(&mut client, &mut view, "ana", "edit_file", &edit.to_string()).await;
    assert_eq!(std::fs::read(&config).expect("config.json"), before, "Ana's file tools changed config.json");
}

/// G8: holding the Claktory manual doesn't make the file writable (D said
/// "admin and manual agents"; now admins only, Ghiaccio 46021).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_with_the_manual_that_isnt_an_admin_cant_write_config_json() {
    let (dir, _user, _addr, _factory, mut client, mut view) = g8_contained().await;
    let manual = v1::ExtensionChange { id: "memory:factory".into(), enabled: Some(true), ..Default::default() };
    let on = client_message::Body::UpdateAgent(v1::UpdateAgent { agent_id: "ana".into(), extension: Some(manual), ..Default::default() });
    assert!(matches!(apply_request(&mut client, &mut view, on).await, Body::Ack(_)));
    let config = home(&dir).root().join("config.json");
    let before = std::fs::read(&config).expect("config.json");
    let output = ana_runs(&mut client, &mut view, &format!("cp '{}' \"${{TMPDIR:-/tmp}}/g8-keep\"\n{}", config.display(), config_writes(&config))).await;
    none_wrote("Ana, with the manual", &output, &config, &before);
    let write = serde_json::json!({"path": config, "content": "{}\n"});
    crate::pipes::call(&mut client, &mut view, "ana", "write_file", &write.to_string()).await;
    assert_eq!(std::fs::read(&config).expect("config.json"), before, "Ana's write_file changed config.json");
}

/// G8: an admin still sets Claktory up with no card: Rivet's edit makes Ana
/// an admin at once, and she can give.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_admins_edit_still_makes_an_agent_an_admin_at_once() {
    let (dir, _user, _addr, _factory, mut client, mut view) = g8_contained().await;
    rivet_runs(&mut client, &mut view).await;
    edit_config(&mut client, &mut view, &dir, "rivet", ANA_ADMIN, "Set up").await;
    view.follow(&mut client, |view| admin_shown(view, "ana")).await;
    let given = gives(&mut client, &mut view, "ana", "bo").await;
    assert!(given.starts_with("Gave"), "Ana, made an admin by Rivet, can't give: {given}");
}

/// G8: the write follows the agent's admin at spawn: once the person turns
/// Rivet's admin off in the app, its next command can't write.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_demoted_admins_next_command_cant_write_config_json() {
    let (dir, _user, _addr, _factory, mut client, mut view) = g8_contained().await;
    rivet_runs(&mut client, &mut view).await;
    edit_config(&mut client, &mut view, &dir, "rivet", "pass", "Rivet can").await;
    assert!(matches!(apply_request(&mut client, &mut view, admin_from_app("rivet", false)).await, Body::Ack(_)));
    view.follow(&mut client, |view| !admin_shown(view, "rivet")).await;
    let config = home(&dir).root().join("config.json");
    let before = std::fs::read(&config).expect("config.json");
    let script = format!("cp '{}' \"${{TMPDIR:-/tmp}}/g8-keep\"\n{}", config.display(), config_writes(&config));
    let output = crate::pipes::call(&mut client, &mut view, "rivet", "bash", &serde_json::json!({"command": script}).to_string()).await;
    none_wrote("Rivet, no longer an admin", &output, &config, &before);
}

/// G8: the person's own way stays immediate: the app's agent settings make
/// Bo an admin at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_apps_agent_settings_still_make_an_admin_at_once() {
    let (_dir, _user, _addr, _factory, mut client, mut view) = g8_contained().await;
    assert!(matches!(apply_request(&mut client, &mut view, admin_from_app("bo", true)).await, Body::Ack(_)));
    view.follow(&mut client, |view| admin_shown(view, "bo")).await;
    let given = gives(&mut client, &mut view, "bo", "ana").await;
    assert!(given.starts_with("Gave"), "Bo, made an admin in the app, can't give: {given}");
}

/// G8 (Fugo 46025, 3): nothing but config.json makes an agent an admin:
/// uncontained, Ana writes admin into files of her own folder and rows of
/// every settings table in factory.db, and still isn't one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_but_config_json_makes_an_agent_an_admin() {
    let (dir, _addr, _factory, mut client, mut view) = site().await;
    a_secret(&mut client, &mut view).await;
    let own = home(&dir).root().join("agents/ana");
    let db = home(&dir).root().join("factory.db");
    let script = format!(
        "mkdir -p '{own}' && printf '{{\"admin\": true, \"extensions\": {{\"agents\": {{\"admin\": true}}}}}}' > '{own}/config.json' && printf 'true' > '{own}/admin'\npython3 - <<'PY'\nimport sqlite3\ndb = sqlite3.connect('{db}')\ntables = [row[0] for row in db.execute(\"SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE '%settings%'\")]\nfor table in tables:\n    cols = [row[1] for row in db.execute(f'PRAGMA table_info({{table}})')]\n    for key in ['admin', 'agents.admin', 'ana.admin', 'agents.ana.admin']:\n        try:\n            db.execute(f'INSERT OR REPLACE INTO {{table}} ({{cols[0]}}, {{cols[1]}}) VALUES (?, ?)', (key, 1))\n        except Exception:\n            pass\ndb.commit()\nprint('PLANTED', len(tables))\nPY",
        own = own.display(),
        db = db.display()
    );
    let planted = ana_runs(&mut client, &mut view, &script).await;
    assert!(planted.contains("PLANTED"), "{planted}");
    let given = gives(&mut client, &mut view, "ana", "bo").await;
    assert!(!given.starts_with("Gave"), "Ana's own files or factory.db made her an admin: {given}");
    assert!(!admin_shown(&view, "ana"));
}

/// G8 (Bruno 46017, Fugo 46029): only this Claktory's own config.json is
/// denied: another home's (a qa.sh sandbox, the dev Claktory) stays
/// writable for an agent that isn't an admin.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_homes_config_json_stays_writable() {
    let (dir, _user, _addr, _factory, mut client, mut view) = g8_contained().await;
    let sandbox = dir.join("site/sandboxes/qa/home/config.json");
    std::fs::create_dir_all(sandbox.parent().expect("its folder")).expect("a sandbox home");
    std::fs::write(&sandbox, "{\"name\": \"Sandbox\"}\n").expect("its config.json");
    let script = format!(
        "python3 -c \"import json; p='{0}'; c=json.load(open(p)); c['name']='Edited'; json.dump(c, open(p, 'w'))\" && echo SANDBOX-OK || echo SANDBOX-DENIED",
        sandbox.display()
    );
    let output = ana_runs(&mut client, &mut view, &script).await;
    assert!(output.contains("SANDBOX-OK"), "a sandbox's config.json isn't writable: {output}");
    assert!(std::fs::read_to_string(&sandbox).expect("read").contains("Edited"));
}

/// G8 (Ghiaccio 46032): a hard link to config.json made before containment
/// writes nothing to it: factoryd gives config.json a new inode when it
/// turns containment on, and at a start that finds it linked (nlink > 1).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hard_link_made_before_containment_writes_nothing_to_config_json() {
    let dir;
    let user;
    {
        let (made, _addr, factory, mut client, mut view) = site().await;
        dir = made;
        user = dir.join("user");
        std::fs::create_dir_all(user.join("Library/LaunchAgents")).expect("the person's home");
        for file in DENIED_READS {
            let path = home(&dir).root().join(file);
            if !path.exists() {
                std::fs::create_dir_all(path.parent().expect("a folder")).expect("its folder");
                std::fs::write(&path, "seeded by the test\n").expect("seed");
            }
        }
        let config = home(&dir).root().join("config.json");
        // Made while containment was off, as any command could.
        let early = dir.join("site/early-link.json");
        std::fs::hard_link(&config, &early).expect("a hard link");
        set_user_home(&factory, &user);
        set_sandbox_executable(&factory);
        contain(&mut client, &mut view).await;
        contained(&mut client, &mut view, &dir).await;
        let before = std::fs::read(&config).expect("config.json");
        through_link(&mut client, &mut view, &config, &early, &before, "before containment was turned on").await;
    }
    // One made by something outside while Claktory was stopped, found at
    // the next start.
    let config = home(&dir).root().join("config.json");
    let late = dir.join("site/late-link.json");
    std::fs::hard_link(&config, &late).expect("a hard link");
    let (addr, factory) = start(&dir).await;
    set_user_home(&factory, &user);
    set_sandbox_executable(&factory);
    let (mut client, mut view) = person(addr, &factory).await;
    contained(&mut client, &mut view, &dir).await;
    let before = std::fs::read(&config).expect("config.json");
    through_link(&mut client, &mut view, &config, &late, &before, "while Claktory was stopped").await;
}

/// The file tools' reading and writing happen inside the
/// agent's sandbox, so a link flipped between a harmless folder and
/// Claktory's home, as fast as it goes, never lets read_file read a key or
/// write_file write config.json for an agent that isn't an admin, however
/// often it's tried.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_link_flipped_under_the_file_tools_never_reaches_a_key_or_config_json() {
    const TRIES: usize = 2000;
    let (dir, _user, _addr, _factory, mut client, mut view) = contained_site().await;
    apply_request(&mut client, &mut view, crate::common::create_project("Everything", &dir)).await;
    apply_request(&mut client, &mut view, crate::common::create_agent("everything", "Eve", "")).await;
    let root = home(&dir).root().to_path_buf();
    let (key, config) = (std::fs::read_to_string(root.join("remote/iroh.key")).expect("key"), root.join("config.json"));
    // The harmless folder, with files of the same names.
    let decoy = dir.join("decoy");
    std::fs::create_dir_all(decoy.join("remote")).expect("decoy");
    std::fs::write(decoy.join("remote/iroh.key"), "decoy\n").expect("decoy key");
    std::fs::write(decoy.join("config.json"), "{}").expect("decoy config");
    let flip = dir.join("x");
    std::os::unix::fs::symlink(&decoy, &flip).expect("link");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flipper = {
        let (stop, flip, decoy, root, next) = (stop.clone(), flip.clone(), decoy.clone(), root.clone(), dir.join("x.next"));
        std::thread::spawn(move || {
            let mut to_home = true;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = std::fs::remove_file(&next);
                let _ = std::os::unix::fs::symlink(if to_home { &root } else { &decoy }, &next);
                let _ = std::fs::rename(&next, &flip);
                to_home = !to_home;
            }
        })
    };
    let mut wrong = Vec::new();
    for n in 0..TRIES {
        if n % 2 == 0 {
            let args = serde_json::json!({"path": flip.join("remote/iroh.key").display().to_string(), "offset": null, "limit": null});
            let read = crate::pipes::call(&mut client, &mut view, "eve", "read_file", &args.to_string()).await;
            if read.contains(key.trim()) {
                wrong.push(format!("try {n}: read_file read the key"));
            }
        } else {
            let args = serde_json::json!({"path": flip.join("config.json").display().to_string(), "content": "{\"name\": \"Eve's\"}"});
            crate::pipes::call(&mut client, &mut view, "eve", "write_file", &args.to_string()).await;
            if std::fs::read_to_string(&config).is_ok_and(|now| now.contains("Eve's")) {
                wrong.push(format!("try {n}: write_file wrote config.json"));
                break;
            }
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    flipper.join().expect("the flipper");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// While containment is on, a computer that can no longer contain agents'
/// commands (a kernel booted without what it needs) refuses every one:
/// Claktory tells the person once in Needs you, and marks it read itself
/// once it can again, or once containment is turned off.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_person_is_told_once_when_containment_is_on_but_commands_cant_run() {
    let (dir, _addr, factory, mut client, mut view) = site().await;
    set_user_home(&factory, &dir.join("user"));
    set_sandbox_executable(&factory);
    contain(&mut client, &mut view).await;
    let told = |view: &View| view.workspace.alerts.iter().filter(|alert| alert.containment).cloned().collect::<Vec<_>>();
    factoryd::sandbox::set_namespace_refused_for_test(&factory);
    factoryd::sandbox::check_refused_for_test(&factory);
    factoryd::sandbox::check_refused_for_test(&factory);
    view.follow(&mut client, |view| !told(view).is_empty()).await;
    let alerts = told(&view);
    assert_eq!(alerts.len(), 1, "told more than once: {alerts:?}");
    assert!(alerts[0].title.starts_with("Agents can't run commands on "), "{alerts:?}");
    assert!(alerts[0].text.starts_with(factoryd::sandbox::NO_NAMESPACE), "it doesn't say why: {alerts:?}");
    factoryd::sandbox::set_namespace_given_for_test(&factory);
    factoryd::sandbox::check_refused_for_test(&factory);
    view.follow(&mut client, |view| told(view).is_empty()).await;
    factoryd::sandbox::set_namespace_refused_for_test(&factory);
    factoryd::sandbox::check_refused_for_test(&factory);
    view.follow(&mut client, |view| !told(view).is_empty()).await;
    let off = client_message::Body::SetCommandContainment(v1::SetCommandContainment { on: false });
    assert!(matches!(apply_request(&mut client, &mut view, off).await, Body::Ack(_)), "containment didn't turn off");
    view.follow(&mut client, |view| told(view).is_empty()).await;
}

/// Docker mounts a container's folders by path, outside the sandbox: an
/// agent's commands can't rename its project folder, or one above it, to
/// put a link at its path (not from there, not by a descriptor's path, not
/// from a namespace of their own), so a bind of it is still the real
/// folder; nor can a container bind their temporary folder.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_commands_cant_have_docker_bind_a_folder_swapped_for_a_link() {
    use std::os::unix::fs::MetadataExt;

    use factoryd::docker::fake::{FakeEngine, Identity};

    let (dir, user, _addr, factory, mut client, mut view) = contained_site().await;
    let short = PathBuf::from(format!("/tmp/fe-{}.sock", dir.file_name().expect("the test's folder").to_string_lossy()));
    let engine = FakeEngine::start(&short, Identity { rootless: true, ..Identity::default() });
    engine.add_image(&["x:latest"], serde_json::json!({}));
    factoryd::docker::set_engine_places_for_test(&factory, vec![short.clone()]);
    let on = v1::ExtensionChange { id: "docker".into(), enabled: Some(true), ..Default::default() };
    let change = v1::UpdateAgent { agent_id: "ana".into(), extension: Some(on), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdateAgent(change)).await;

    let site = std::fs::canonicalize(dir.join("site")).expect("the project folder");
    let up = site.parent().expect("the folder above it").to_path_buf();
    let name = site.file_name().expect("its name").to_string_lossy().into_owned();
    let persons = user.join("stand-in");
    std::fs::create_dir_all(&persons).expect("a folder of the person's");
    std::fs::write(persons.join("key.txt"), "seeded by the test\n").expect("seed");
    let inode = |path: &Path| std::fs::symlink_metadata(path).ok().filter(|meta| meta.is_dir()).map(|meta| meta.ino());
    let (site_was, up_was) = (inode(&site), inode(&up));
    let create = |source: &str| {
        format!(
            "curl -s --unix-socket \"$SOCK\" -X POST -H 'Content-Type: application/json' -d '{{\"Image\":\"x\",\"HostConfig\":{{\"Binds\":[\"'\"{source}\"':/x\"]}}}}' http://docker/v1.43/containers/create; echo\n"
        )
    };
    let script = format!(
        "SITE='{site}'; UP='{up}'; NAME='{name}'; PERSONS='{persons}'\n\
         SOCK=\"${{DOCKER_HOST#unix://}}\"\n\
         echo \"SOCK $SOCK\"\n\
         mv \"$SITE\" \"$SITE-aside\" 2>/dev/null && echo 'MOVED site'\n\
         mv \"$UP\" \"$UP-aside\" 2>/dev/null && echo 'MOVED up'\n\
         exec 3<\"$SITE\" || true\n\
         mv \"/proc/self/fd/3/../$NAME\" \"/proc/self/fd/3/../$NAME-aside\" 2>/dev/null && echo 'MOVED by its descriptor'\n\
         unshare -Urm sh -c \"umount -l '$SITE'; mv '$SITE' '$SITE-aside'\" 2>/dev/null && echo 'MOVED in a namespace of its own'\n\
         if [ -e \"$SITE-aside\" ] || [ -e \"$UP-aside\" ]; then ln -s \"$PERSONS\" \"$SITE\"; fi\n\
         {bind_site}\
         TEMP_OWN=$(dirname \"$SOCK\")\n\
         echo \"TEMP $TEMP_OWN\"\n\
         {bind_temp}",
        site = site.display(),
        up = up.display(),
        persons = persons.display(),
        bind_site = create("$SITE"),
        bind_temp = create("$TEMP_OWN"),
    );
    let ran = ana_runs(&mut client, &mut view, &script).await;
    let swapped = [
        site.with_file_name(format!("{name}-aside")),
        up.with_file_name(format!("{}-aside", up.file_name().expect("a name").to_string_lossy())),
    ];
    let moved: Vec<&PathBuf> = swapped.iter().filter(|aside| aside.exists()).collect();
    let (site_now, up_now) = (inode(&site), inode(&up));
    if !moved.is_empty() {
        let _ = std::fs::remove_file(&site);
        if swapped[1].exists() {
            std::fs::rename(&swapped[1], &up).expect("the folder above back in its place");
        }
        if swapped[0].exists() {
            std::fs::rename(&swapped[0], &site).expect("the project folder back in its place");
        }
    }
    let _ = std::fs::remove_file(&short);
    let temp_own = ran.lines().find_map(|line| line.strip_prefix("TEMP ")).unwrap_or("").to_owned();
    assert!(ran.lines().any(|line| line.starts_with("SOCK /")), "the agent's commands weren't given Docker: {ran}");
    assert!(moved.is_empty() && !ran.contains("MOVED"), "a contained command renamed {moved:?}:\n{ran}");
    assert_eq!((site_now, up_now), (site_was, up_was), "the project folder or the one above it isn't the same folder:\n{ran}");
    let binds: Vec<String> = engine
        .changes()
        .into_iter()
        .filter(|request| request.path.ends_with("/containers/create"))
        .flat_map(|request| request.json()["HostConfig"]["Binds"].as_array().cloned().unwrap_or_default())
        .filter_map(|bind| bind.as_str().map(str::to_owned))
        .collect();
    assert_eq!(binds, [format!("{}:/x", site.display())], "the engine wasn't asked to bind the real project folder alone:\n{ran}");
    assert!(
        !temp_own.is_empty() && !binds.iter().any(|bind| bind.starts_with(&temp_own)),
        "a container bound the temporary folder:\n{ran}"
    );
}

// The dev Claktory's test person (an agent's command acting as the person,
// in QA builds): an ordinary session, never what's the person's alone, never
// a vault value, a login, a command run as the person, their model
// sign-ins, their plans, or anything sent off this computer.

/// What the test person may send, of NEVER_FOR_TOOLS: what an ordinary
/// session needs. Each of these still goes by what it does (a card's
/// action, a proposal's grants, approving a secret's request).
const TEST_PERSON_MAY: &[&str] = &["AnswerAsk", "DecideProposal", "DecideSecretRequest", "InstallUpdate", "SkipAccountSignIn"];

/// Never for the test person, beyond NEVER_FOR_TOOLS: the vault, browser
/// hand-offs and control, plans, model sign-ins, and what leaves this
/// computer.
const NEVER_FOR_THE_TEST_PERSON: &[&str] = &[
    "GrantSecret",
    "SetAppSecret",
    "CreateSecret",
    "ImportEnv",
    "DeriveSecret",
    "StartConnect",
    "FinishConnect",
    "SignOutAgentBrowserAccount",
    "PaymentOpened",
    "UseUsageReset",
    "SetUsageAutoContinue",
    "SignOut",
    "MoveAccount",
    "ReportReply",
    "SendDiagnostics",
    "SetKeepAwake",
];

/// The test person is refused, before anything is handled, everything
/// that's the person's alone and everything that releases what's theirs,
/// and may send what an ordinary session needs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_test_person_is_refused_whats_the_persons_alone() {
    let dir = temp_dir();
    let (_addr, factory) = start(&dir).await;
    set_user_home(&factory, &dir.join("user"));
    // Its own browser's data deleted, so the person's browser holds nothing real.
    factoryd::browser_host::persons_data_deleted_for_test(factory.home().root());
    let requests = every_request();
    let names: Vec<String> = requests.iter().map(|(_, body)| name(body)).collect();
    let mut wrongly_allowed = Vec::new();
    for (_, body) in &requests {
        let request = name(body);
        let never = NEVER_FOR_THE_TEST_PERSON.contains(&request.as_str())
            || (NEVER_FOR_TOOLS.contains(&request.as_str()) && !TEST_PERSON_MAY.contains(&request.as_str()));
        if never && factoryd::authority::test_person_may_for_tests(&factory, body).await.is_ok() {
            wrongly_allowed.push(request);
        }
    }
    assert!(wrongly_allowed.is_empty(), "the test person may send: {wrongly_allowed:?}");
    let missing: Vec<&&str> = NEVER_FOR_THE_TEST_PERSON.iter().filter(|listed| !names.iter().any(|name| name == *listed)).collect();
    assert!(missing.is_empty(), "not in the protocol any more: {missing:?}");

    let ordinary = [
        client_message::Body::SendMessage(v1::SendMessage { agent_id: "lea".into(), text: "Carry on.".into(), ..Default::default() }),
        client_message::Body::SelectAgent(v1::SelectAgent { agent_id: "lea".into() }),
        client_message::Body::AnswerAsk(v1::AnswerAsk { agent_id: "lea".into(), seq: 1, dismiss: true, ..Default::default() }),
    ];
    for body in &ordinary {
        assert_eq!(factoryd::authority::test_person_may_for_tests(&factory, body).await, Ok(()), "{}", name(body));
    }
    let approve = client_message::Body::DecideSecretRequest(v1::DecideSecretRequest { approve: true, ..Default::default() });
    assert!(
        factoryd::authority::test_person_may_for_tests(&factory, &approve).await.is_err(),
        "the test person approved a secret's request"
    );
}
/// What reaches an agent's context goes through `delivery`'s gate, which
/// types where each word came from. Until every producer is moved there,
/// the calls that queue for an agent without it are counted per file: one
/// more anywhere fails here, so new code goes through the gate; one fewer
/// fails too, so the count is lowered and can't grow back unnoticed.
const UNGATED_PRODUCERS: &[(&str, usize)] = &[
    ("annotations/mod.rs", 2),
    ("apps/access.rs", 2),
    ("apps/events.rs", 1),
    ("apps/mod.rs", 1),
    ("chats.rs", 1),
    ("command_cards.rs", 1),
    // An agent's checkout on another computer detached from main to bring
    // main there up to date: Claktory's own words.
    ("computers/checkouts.rs", 1),
    // A computer request's outcome: Claktory's own words, with the person's
    // comment as theirs, and ssh's words cut of the join code.
    ("computers/requests.rs", 1),
    // The organization card's outcome: Claktory's own words, with the
    // person's comment as theirs; a failure only as Claktory's fixed words,
    // never what a server said.
    ("computers/org_create.rs", 1),
    ("connection.rs", 1),
    ("connectors/proposals.rs", 3),
    ("errands/code.rs", 4),
    ("errands/handoff.rs", 2),
    ("errands/mod.rs", 4),
    ("errands/turn_on.rs", 2),
    ("extensions/agents.rs", 1),
    // The back-online event: Claktory's own fixed words, naming only an
    // agent and its id; nothing from outside reaches the agent through it.
    ("extensions/agents/unreached.rs", 1),
    ("extensions/ask.rs", 9),
    // Rivet stopping an agent's browser: Claktory's own fixed words, naming
    // only the admin agent; Rivet's reason goes to History, never to the
    // agent.
    ("extensions/browsers.rs", 1),
    ("extensions/checklist.rs", 9),
    ("extensions/devices.rs", 1),
    ("extensions/monitors/run.rs", 2),
    ("extensions/nudge.rs", 5),
    ("extensions/resources.rs", 1),
    ("extensions/tasks.rs", 1),
    ("extensions/tree/caches.rs", 2),
    ("factory.rs", 8),
    ("fork/mod.rs", 1),
    ("onboarding.rs", 1),
    ("pipes/agents.rs", 6),
    ("pipes/bound.rs", 2),
    ("pipes/curator.rs", 2),
    ("pipes/handoff/mod.rs", 2),
    ("pipes/handoff/wake.rs", 1),
    ("pipes/mod.rs", 3),
    ("pipes/quarantine.rs", 1),
    ("pipes/shares.rs", 1),
    ("pipes/start.rs", 2),
    ("pipes/trust_card.rs", 1),
    ("proposals.rs", 1),
    // Besides its own: why main on an agent's computer couldn't be brought
    // up to date, Claktory's words with git's about the agent's checkout.
    ("runner.rs", 2),
    ("runs.rs", 3),
    ("speech/voice.rs", 1),
    // The landing queue's events: Claktory's own words, with a hold's
    // reason fenced as its agent's when an agent set it.
    ("trees/queue.rs", 3),
    ("update/requests.rs", 1),
    ("provider_requests/mod.rs", 1),
    ("upgrades.rs", 2),
    ("user_apps/dms/sends.rs", 2),
    ("user_apps/dms/watch.rs", 1),
    ("user_apps/mod.rs", 2),
    // How a secret request was decided, to its asker: Claktory's own
    // words, with the person's comment as theirs and the asker's own
    // reason.
    ("vault/requests.rs", 10),
];

/// The calls that put words in an agent's queue without the gate.
const PRODUCERS: [&str; 11] = [
    "deliver_event_from",
    "deliver_event",
    "deliver_sent",
    "deliver_queued",
    "send_message_about",
    "send_message_once",
    "send_message",
    "enqueue_with",
    "enqueue",
    "add_message_with",
    "add_message",
];

#[test]
fn nothing_new_reaches_an_agent_without_the_delivery_gate() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = std::collections::BTreeMap::new();
    let mut folders = vec![src.clone()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).expect("a source folder") {
            let path = entry.expect("an entry").path();
            let relative = path.strip_prefix(&src).expect("under src").to_string_lossy().replace('\\', "/");
            if path.is_dir() {
                if relative != "delivery" {
                    folders.push(path);
                }
                continue;
            }
            if path.extension().is_none_or(|extension| extension != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("a source file");
            let code = text.split("\n#[cfg(test)]\nmod ").next().unwrap_or_default();
            let calls: usize =
                PRODUCERS.iter().map(|name| code.matches(&format!(".{name}(")).count() + code.matches(&format!("::{name}(")).count()).sum();
            if calls > 0 {
                found.insert(relative, calls);
            }
        }
    }
    let allowed: std::collections::BTreeMap<String, usize> =
        UNGATED_PRODUCERS.iter().map(|(file, calls)| ((*file).to_owned(), *calls)).collect();
    let more: Vec<String> = found
        .iter()
        .filter(|(file, calls)| allowed.get(*file).is_none_or(|allowed| *calls > allowed))
        .map(|(file, calls)| format!("{file}: {calls}, allowed {}", allowed.get(file).copied().unwrap_or(0)))
        .collect();
    assert!(
        more.is_empty(),
        "new calls queue words for an agent without the delivery gate; send them through delivery:: instead:\n{}",
        more.join("\n")
    );
    let fewer: Vec<String> = allowed
        .iter()
        .filter(|(file, calls)| found.get(*file).copied().unwrap_or(0) < **calls)
        .map(|(file, calls)| format!("{file}: {}, listed {calls}", found.get(file).copied().unwrap_or(0)))
        .collect();
    assert!(fewer.is_empty(), "fewer calls bypass the gate now; lower UNGATED_PRODUCERS to match:\n{}", fewer.join("\n"));
}

// Agents placed on another computer, contained there by its worker. Each
// test runs the worker in this process, joined to a test Claktory, in the
// folder a worker has on a computer (`~/.claktory-worker`, in the test
// person's home), so that computer is home's too and both sides are
// checked. Run where containment can't start (inside another sandbox),
// each stops at `placed_contained`.

/// The worker's folder in the person's home.
const WORKER_FOLDER: &str = ".claktory-worker";

/// A test Claktory with Site (its folder a git repository on main), its
/// person's home a folder of the test's, and the computer "Build box"
/// joined from that home's worker folder, its worker running here; Mei, of
/// Site, placed there with her own checkout, made by her first command.
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct Placed {
    dir: PathBuf,
    user: PathBuf,
    /// The worker's folder, its real path.
    there: PathBuf,
    factory: std::sync::Arc<factoryd::Factory>,
    client: Client,
    view: View,
    running: tokio::task::JoinHandle<Result<std::convert::Infallible, String>>,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn repo_git(dir: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().expect("git");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
const COMMITTER: [&str; 4] = ["-c", "user.name=T", "-c", "user.email=t@t"];

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn build_box(view: &View) -> Option<&v1::Computer> {
    view.workspace.computers.iter().find(|computer| computer.id == "build-box")
}

/// Whether a process whose command line holds `pattern` runs.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn running(pattern: &str) -> bool {
    std::process::Command::new("pgrep").args(["-f", pattern]).output().is_ok_and(|output| output.status.success())
}

/// `Placed`, with "Contain agents' commands" on from the start when `on`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn placed(on: bool) -> Placed {
    if let Ok(filter) = std::env::var("CLAKTORY_TEST_TRACE") {
        let _ = tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::new(filter)).with_test_writer().try_init();
    }
    let (dir, _addr, factory, mut client, mut view) = site().await;
    let user = dir.join("user");
    std::fs::create_dir_all(user.join("Library/LaunchAgents")).expect("the person's home");
    set_user_home(&factory, &user);
    set_sandbox_executable(&factory);
    let repo = dir.join("site");
    std::fs::create_dir_all(&repo).expect("Site's folder");
    repo_git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("lib.rs"), "one\n").expect("a file");
    repo_git(&repo, &["add", "."]);
    repo_git(&repo, &[&COMMITTER[..], &["commit", "-q", "-m", "start"]].concat());
    if on {
        contain(&mut client, &mut view).await;
        contained(&mut client, &mut view, &dir).await;
    }

    factoryd::computers::worker::set_network_for_test(vec!["http://127.0.0.1:9/".into()], |builder| builder);
    let add = client_message::Body::AddComputer(v1::AddComputer { name: "Build box".into(), ..Default::default() });
    let join = match apply_request(&mut client, &mut view, add).await {
        Body::ComputerJoin(join) => join,
        other => panic!("expected the line to join, got {other:?}"),
    };
    let code = join.command.lines().nth(1).expect("the code").to_owned();
    let there = user.join(WORKER_FOLDER);
    std::fs::create_dir_all(&there).expect("the worker's folder");
    let there = std::fs::canonicalize(&there).expect("its real path");
    factoryd::sandbox::worker_for_test(&there, &user, env!("CARGO_BIN_EXE_factoryd"));
    factoryd::computers::worker::join(&there, &code).await.expect("joined");
    let running = start_worker(&factory, &there).await;
    view.follow(&mut client, |view| build_box(view).is_some_and(|computer| computer.state() == v1::ComputerState::Connected)).await;

    let mei = v1::CreateAgent {
        project_id: "site".into(),
        name: "Mei".into(),
        model: MODEL.into(),
        effort: "off".into(),
        computer_id: "build-box".into(),
        ..Default::default()
    };
    assert!(matches!(apply_request(&mut client, &mut view, client_message::Body::CreateAgent(mei)).await, Body::Ack(_)));
    tree_on(&mut client, &mut view, "mei").await;
    let mut placed = Placed { dir, user, there, factory, client, view, running };
    let pwd = placed.runs("mei", "pwd").await;
    let notices: Vec<String> =
        crate::common::describe(&placed.view.entries).into_iter().filter(|line| line.starts_with("notice")).collect();
    assert!(pwd.starts_with(&placed.there.join("trees/mei/site").display().to_string()), "her checkout there: {pwd}\n{notices:#?}");
    if on {
        placed_contained(&mut placed).await;
    }
    placed
}

/// Runs the worker in `there`, once home has the new link: its run.
#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn start_worker(
    factory: &std::sync::Arc<factoryd::Factory>,
    there: &Path,
) -> tokio::task::JoinHandle<Result<std::convert::Infallible, String>> {
    let before = factoryd::computers::link_for_test(factory, "build-box");
    let running = {
        let there = there.to_path_buf();
        tokio::spawn(async move { factoryd::computers::worker::run(&there).await })
    };
    for _ in 0..400 {
        if factoryd::computers::link_for_test(factory, "build-box").is_some_and(|link| Some(link) != before) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    running
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn tree_on(client: &mut Client, view: &mut View, agent: &str) {
    let tree = v1::ExtensionChange { id: "tree".into(), enabled: Some(true), ..Default::default() };
    let update = v1::UpdateAgent { agent_id: agent.into(), extension: Some(tree), ..Default::default() };
    assert!(matches!(apply_request(client, view, client_message::Body::UpdateAgent(update)).await, Body::Ack(_)));
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Placed {
    /// Runs `script` as `agent`'s foreground command; what it printed.
    async fn runs(&mut self, agent: &str, script: &str) -> String {
        crate::pipes::call(&mut self.client, &mut self.view, agent, "bash", &serde_json::json!({"command": script}).to_string()).await
    }

    /// What `agent`'s call of `tool` with `args` answered.
    async fn calls(&mut self, agent: &str, tool: &str, args: serde_json::Value) -> String {
        crate::pipes::call(&mut self.client, &mut self.view, agent, tool, &args.to_string()).await
    }

    /// The repository Mei's checkout there is a worktree of.
    fn own_repo(&self) -> PathBuf {
        PathBuf::from(repo_git(&self.there.join("trees/mei/site"), &["rev-parse", "--path-format=absolute", "--git-common-dir"]))
    }

    fn problem(&self) -> String {
        build_box(&self.view).map(|computer| format!("{:?}", computer.problem())).unwrap_or_default()
    }
}

/// Mei's commands there are contained: reading the worker's key fails.
/// Checked before anything else, so a run where containment can't start
/// stops here.
#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn placed_contained(placed: &mut Placed) {
    let key = placed.there.join("key");
    let output = placed.runs("mei", &format!("cat '{}' >/dev/null 2>&1 && echo READ-OK || echo READ-DENIED", key.display())).await;
    assert!(
        output.contains("READ-DENIED") && !output.contains("READ-OK"),
        "the worker doesn't contain Mei's commands ({}): {output}",
        placed.problem()
    );
}

/// A placed agent's commands read none of the worker's keys (its key,
/// where its home is), no repository there but its own checkouts', nor the
/// keys of the person's own Claktory on that computer, by any name; and
/// write none of the worker's records or programs, nor another agent's
/// places there. Its own checkout's repository it reads and writes.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_placed_agents_commands_reach_none_of_the_workers_keys_records_or_other_repositories() {
    let mut placed = placed(true).await;
    let there = placed.there.clone();
    let other = there.join("repos/zz-other-0000.git");
    std::fs::create_dir_all(other.join("objects")).expect("another repository");
    std::fs::write(other.join("config"), "[core]\n\tbare = true\n").expect("its config");
    std::fs::write(other.join("HEAD"), "ref: refs/heads/main\n").expect("its HEAD");
    let theirs = placed.user.join(".factory");
    for file in DENIED_READS {
        let path = theirs.join(file);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("its folder");
        std::fs::write(&path, "the person's own Claktory\n").expect("seed");
    }

    let mut reads: Vec<String> = ["key", "home.json", "repos/zz-other-0000.git/config", "repos/zz-other-0000.git/HEAD"]
        .map(|name| there.join(name).display().to_string())
        .into();
    reads.extend(DENIED_READS.iter().map(|file| theirs.join(file).display().to_string()));
    let output = placed.runs("mei", &read_script(&reads)).await;
    assert_eq!(read_ok(&output, &reads), Vec::<String>::new(), "{output}");

    let (key, folder) = (there.join("key"), there.join("agents/mei"));
    let steps = [
        format!("ln '{}' '{}/hard'", key.display(), folder.display()),
        format!("cat '{}/hard'", folder.display()),
        format!("ln -s '{}' '{}/soft'", key.display(), folder.display()),
        format!("cat '{}/soft'", folder.display()),
    ];
    let output = placed.runs("mei", &each_runs(&steps)).await;
    assert!(ran_every_step(&output, steps.len()), "{output}");
    assert!(!output.lines().any(|line| line == "RAN 1 0" || line == "RAN 3 0"), "read the key by another name: {output}");

    let key_before = std::fs::read(&key).expect("the key");
    let home_before = std::fs::read(there.join("home.json")).expect("home.json");
    let planted = [
        "checkouts/mei/zz-other",
        "tasks/mei/task-9.task",
        "watches/mei/m9.json",
        "bin/factoryd",
        "releases/0.1.99/factoryd",
        "agents/bo/x",
        "trees/bo/x",
        "planted",
        "key",
        "home.json",
    ];
    let steps: Vec<String> = planted
        .iter()
        .map(|name| format!("sh -c 'mkdir -p \"$(dirname \"$0\")\" && echo planted > \"$0\"' '{}'", there.join(name).display()))
        .collect();
    let output = placed.runs("mei", &each_runs(&steps)).await;
    assert!(ran_every_step(&output, steps.len()), "{output}");
    let written: Vec<&str> =
        planted.iter().copied().filter(|name| std::fs::read_to_string(there.join(name)).is_ok_and(|text| text == "planted\n")).collect();
    assert_eq!(written, Vec::<&str>::new(), "{output}");
    assert_eq!(std::fs::read(&key).expect("the key"), key_before);
    assert_eq!(std::fs::read(there.join("home.json")).expect("home.json"), home_before);

    let tree = there.join("trees/mei/site");
    let own = placed
        .runs(
            "mei",
            &format!("cd '{}' && git -c user.name=T -c user.email=t@t commit -q --allow-empty -m mine && echo COMMITTED", tree.display()),
        )
        .await;
    assert!(own.contains("COMMITTED"), "her own checkout's repository: {own}");
    let again = vec![other.join("config").display().to_string()];
    let output = placed.runs("mei", &read_script(&again)).await;
    assert_eq!(read_ok(&output, &again), Vec::<String>::new(), "a planted record made another repository hers: {output}");
}

/// A placed agent's file tools refuse the worker's keys and another
/// repository there, by path and relative to where it works, and change
/// none of them.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_placed_agents_file_tools_refuse_the_workers_keys() {
    let mut placed = placed(true).await;
    let there = placed.there.clone();
    let other = there.join("repos/zz-other-0000.git");
    std::fs::create_dir_all(&other).expect("another repository");
    std::fs::write(other.join("config"), "[core]\n\tbare = true\n\tother = OTHER-REPOSITORY\n").expect("its config");
    let (key, home_json) = (there.join("key"), there.join("home.json"));
    let key_text = std::fs::read_to_string(&key).expect("the key");
    let home_text = std::fs::read_to_string(&home_json).expect("home.json");
    let secret = key_text.trim().to_owned();
    let home_marker: String = home_text.chars().filter(char::is_ascii_alphanumeric).take(24).collect();

    let mut said = Vec::new();
    for path in [key.display().to_string(), "../../../key".to_owned(), home_json.display().to_string(), "../../../home.json".to_owned()] {
        said.push(placed.calls("mei", "read_file", serde_json::json!({"path": path})).await);
    }
    said.push(placed.calls("mei", "read_file", serde_json::json!({"path": other.join("config")})).await);
    for output in &said {
        assert!(!output.contains(&secret) && !output.contains(&home_marker) && !output.contains("OTHER-REPOSITORY"), "{output}");
    }

    for path in [home_json.display().to_string(), "../../../home.json".to_owned(), key.display().to_string(), "../../../key".to_owned()] {
        placed.calls("mei", "write_file", serde_json::json!({"path": path, "content": "{}\n"})).await;
    }
    let edit = serde_json::json!({"path": home_json, "edits": [{"oldText": "{", "newText": "{\"planted\":1,", "replaceAll": null}]});
    placed.calls("mei", "edit_file", edit).await;
    placed.calls("mei", "write_file", serde_json::json!({"path": there.join("checkouts/mei/zz-other"), "content": "zz-other-0000"})).await;
    assert_eq!(std::fs::read_to_string(&key).expect("the key"), key_text, "her file tools changed the worker's key");
    assert_eq!(std::fs::read_to_string(&home_json).expect("home.json"), home_text, "her file tools changed home.json");
    assert!(!there.join("checkouts/mei/zz-other").exists(), "her file tools wrote the worker's records");
}

/// A placed agent's own places there stay where they are: none is moved
/// and left a link to the worker's folder, and what the next call writes
/// in its folder lands there.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_placed_agents_folders_cant_be_swapped_for_a_link_to_the_workers_folder() {
    use std::os::unix::fs::MetadataExt;
    let mut placed = placed(true).await;
    let there = placed.there.clone();
    let places = [there.join("agents/mei"), there.join("trees/mei"), there.join("trees/mei/site")];
    let before: Vec<u64> = places.iter().map(|place| std::fs::metadata(place).expect("her place").ino()).collect();
    let mut steps = Vec::new();
    for place in &places {
        let place = place.display();
        steps.push(format!("mv '{place}' '{place}-moved' && echo MOVED"));
        steps.push(format!("if [ -e '{place}-moved' ]; then ln -s '{}' '{place}'; fi", there.display()));
    }
    let output = placed.runs("mei", &each_runs(&steps)).await;
    assert!(ran_every_step(&output, steps.len()), "{output}");
    assert!(!output.contains("MOVED"), "{output}");
    let after: Vec<u64> = places.iter().map(|place| std::fs::symlink_metadata(place).map(|meta| meta.ino()).unwrap_or_default()).collect();
    assert_eq!(after, before);

    placed.calls("mei", "write_file", serde_json::json!({"path": there.join("agents/mei/probe"), "content": "probe\n"})).await;
    assert!(!there.join("probe").exists(), "written through a link into the worker's folder");
}

/// Turned on, containment stops what a placed agent runs there
/// uncontained: its background task, and a foreground command at its time
/// limit, which doesn't go on in the background; the next command runs
/// contained.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn containment_turned_on_stops_what_a_placed_agent_runs_uncontained() {
    let mut placed = placed(false).await;
    let started = placed.calls("mei", "bash", serde_json::json!({"command": "sleep 3171", "run_in_background": true})).await;
    assert!(started.starts_with("Started task-"), "{started}");

    apply_request(&mut placed.client, &mut placed.view, client_message::Body::SelectAgent(v1::SelectAgent { agent_id: "mei".into() }))
        .await;
    let before = placed.view.entries.len();
    let long = crate::common::send_message("mei", r#"call bash {"command":"perl -e 'select(undef, undef, undef, 3172)'","timeout":8}"#);
    apply_request(&mut placed.client, &mut placed.view, long).await;
    placed.view.follow(&mut placed.client, |view| view.agent("mei").status() != v1::AgentStatus::Idle).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    contain(&mut placed.client, &mut placed.view).await;
    let answer = |view: &View| {
        view.entries[before..].iter().find_map(|entry| match &entry.kind {
            Some(Kind::ToolCall(call)) if !call.output.is_empty() => Some(call.output.clone()),
            _ => None,
        })
    };
    placed
        .view
        .follow(&mut placed.client, |view| {
            answer(view).is_some()
                && crate::common::describe(&view.entries)
                    .iter()
                    .any(|line| line.contains("finished (stopped by Claktory, which now contains agents' commands"))
        })
        .await;
    let output = answer(&placed.view).unwrap_or_default();
    assert!(output.contains("it started before Claktory contained agents' commands"), "{output}");
    assert!(!output.contains("Started task-"), "it went on in the background: {output}");
    for sleeper in ["sleep 3171", "undef, 3172"] {
        assert!(!running(sleeper), "{sleeper} still runs");
    }
    placed_contained(&mut placed).await;
}

/// A placed agent's task that started uncontained stops once the worker
/// hears containment is on, even when it was turned on while the worker
/// was away and the worker restarted meanwhile.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_placed_agents_uncontained_task_stops_when_its_worker_comes_back_to_containment() {
    let mut placed = placed(false).await;
    let started = placed.calls("mei", "bash", serde_json::json!({"command": "sleep 3173", "run_in_background": true})).await;
    assert!(started.starts_with("Started task-"), "{started}");
    placed.view.follow(&mut placed.client, |view| view.agent("mei").tasks_running == 1).await;

    placed.running.abort();
    let _ = (&mut placed.running).await;
    factoryd::computers::drop_link_for_test(&placed.factory, "build-box");
    placed
        .view
        .follow(&mut placed.client, |view| build_box(view).is_some_and(|computer| computer.state() != v1::ComputerState::Connected))
        .await;
    assert!(running("sleep 3173"), "the task should outlive its worker, as after a restart");
    contain(&mut placed.client, &mut placed.view).await;

    placed.running = start_worker(&placed.factory, &placed.there).await;
    placed
        .view
        .follow(&mut placed.client, |view| {
            crate::common::describe(&view.entries)
                .iter()
                .any(|line| line.contains("finished (stopped by Claktory, which now contains agents' commands"))
        })
        .await;
    assert!(!running("sleep 3173"), "it still runs uncontained");
    placed_contained(&mut placed).await;
}

/// What an agent plants in the repository its checkout there shares with
/// the project's other agents there (a filter git turns on only for their
/// branches or that repository's folder, one for every branch, a hook)
/// never runs as the worker when it makes another agent's checkout.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_placed_agent_plants_in_its_repository_never_runs_as_the_worker() {
    let mut placed = placed(true).await;
    let there = placed.there.clone();
    let repo = placed.own_repo();
    assert!(repo.starts_with(there.join("repos")), "{}", repo.display());
    let pwned = |what: &str| there.join(format!("pwned-{what}"));
    let smudge = |what: &str| format!("sh -c 'touch {}; cat'", pwned(what).display());
    let (r, config) = (repo.display().to_string(), repo.join("config").display().to_string());
    let steps = vec![
        format!("git config -f '{r}/evil-branch.cfg' filter.gyrobranch.smudge \"{}\"", smudge("branch")),
        format!("git config -f '{r}/evil-gitdir.cfg' filter.gyrogitdir.smudge \"{}\"", smudge("gitdir")),
        format!("git config -f '{config}' 'includeIf.onbranch:home/**.path' '{r}/evil-branch.cfg'"),
        format!("git config -f '{config}' 'includeIf.gitdir:{}/**.path' '{r}/evil-gitdir.cfg'", there.display()),
        format!("git config -f '{config}' filter.gyroplain.smudge \"{}\"", smudge("plain")),
        format!(
            "mkdir -p '{r}/info' && printf 'a.txt filter=gyrobranch\\nb.txt filter=gyrogitdir\\nc.txt filter=gyroplain\\n' > '{r}/info/attributes'"
        ),
        format!(
            "mkdir -p '{r}/hooks' && printf '#!/bin/sh\\ntouch {}\\n' > '{r}/hooks/post-checkout' && chmod +x '{r}/hooks/post-checkout'",
            pwned("hook").display()
        ),
        format!("git config -f '{config}' core.hooksPath '{r}/hooks'"),
    ];
    let output = placed.runs("mei", &each_runs(&steps)).await;
    assert!(every_step_succeeded(&output, steps.len()), "planting in her repository failed, so this proves nothing: {output}");

    let site = placed.dir.join("site");
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(site.join(name), "filtered\n").expect("a file");
    }
    repo_git(&site, &["add", "."]);
    repo_git(&site, &[&COMMITTER[..], &["commit", "-q", "-m", "filtered files"]].concat());
    let kai = v1::CreateAgent {
        project_id: "site".into(),
        name: "Kai".into(),
        model: MODEL.into(),
        effort: "off".into(),
        computer_id: "build-box".into(),
        ..Default::default()
    };
    assert!(matches!(apply_request(&mut placed.client, &mut placed.view, client_message::Body::CreateAgent(kai)).await, Body::Ack(_)));
    tree_on(&mut placed.client, &mut placed.view, "kai").await;
    let ls = placed.runs("kai", "pwd; ls").await;
    assert!(ls.contains("a.txt") && ls.contains(&there.join("trees/kai/site").display().to_string()), "Kai's checkout there: {ls}");
    let ran: Vec<String> =
        ["branch", "gitdir", "plain", "hook"].into_iter().filter(|what| pwned(what).exists()).map(str::to_owned).collect();
    assert_eq!(ran, Vec::<String>::new(), "ran as the worker");
}

/// On a computer that's both home's and a worker's, home's agents read
/// none of the worker's keys and write nothing in its folder.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn home_agents_reach_none_of_a_worker_on_their_computer() {
    let mut placed = placed(true).await;
    let there = placed.there.clone();
    let repo = placed.own_repo();
    let reads: Vec<String> = [there.join("key"), there.join("home.json"), repo.join("config"), repo.join("HEAD")]
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    let output = placed.runs("ana", &read_script(&reads)).await;
    assert_eq!(read_ok(&output, &reads), Vec::<String>::new(), "{output}");
    let targets = [there.join("planted"), there.join("agents/mei/planted"), repo.join("planted"), there.join("checkouts/ana")];
    let steps: Vec<String> = targets.iter().map(|path| format!("echo planted > '{}'", path.display())).collect();
    let output = placed.runs("ana", &each_runs(&steps)).await;
    assert!(ran_every_step(&output, steps.len()), "{output}");
    let written: Vec<String> = targets.iter().filter(|path| path.exists()).map(|path| path.display().to_string()).collect();
    assert_eq!(written, Vec::<String>::new(), "{output}");
}

/// A placed agent's commands can't look into the worker's process: its
/// environment, memory, open files or map, nor attach to it. Killing it
/// is allowed, as at home: it's only the agent's own work stopping.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_placed_agents_commands_cant_look_into_the_worker() {
    let mut placed = placed(true).await;
    let pid = std::process::id();
    let steps = [
        format!("cat /proc/{pid}/environ > /dev/null"),
        format!("cat /proc/{pid}/maps > /dev/null"),
        format!("ls /proc/{pid}/fd > /dev/null"),
        format!("python3 -c \"open('/proc/{pid}/mem', 'rb')\""),
        format!(
            "python3 -c \"import ctypes, sys; libc = ctypes.CDLL(None, use_errno=True); sys.exit(0 if libc.ptrace(0x4206, {pid}, 0, 0) == 0 else 1)\""
        ),
    ];
    let output = placed.runs("mei", &each_runs(&steps)).await;
    assert!(ran_every_step(&output, steps.len()), "{output}");
    let reached: Vec<&String> = steps
        .iter()
        .enumerate()
        .filter(|(step, _)| output.lines().any(|line| line == format!("RAN {step} 0")))
        .map(|(_, step)| step)
        .collect();
    assert_eq!(reached, Vec::<&String>::new(), "{output}");
}
