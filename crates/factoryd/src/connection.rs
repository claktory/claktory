//! One task per client: handshake, then requests in and events out.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use factory_protocol::PROTOCOL_VERSION;
use factory_protocol::v1::{self, ClientMessage, ErrorCode, ServerMessage, Welcome, client_message, server_message::Body};
use futures_util::{SinkExt, StreamExt};
use prost::Message as _;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::error::ProtocolError;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http;
use tokio_tungstenite::tungstenite::{self, Message};

use crate::factory::{AgentChange, Event, Factory, RequestError};
use crate::patch::Workspaces;
use crate::remote::{Authorized, Pairing};

const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Pause after a failed accept (e.g. out of file descriptors) so the loop doesn't spin.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// A connection's bytes: plain TCP from this machine, TLS from a remote device.
pub(crate) trait Stream: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> Stream for T {}

type Socket<S> = WebSocketStream<S>;

#[derive(Debug, thiserror::Error)]
pub enum ConnectionError {
    #[error("WebSocket error: {0}")]
    WebSocket(#[from] tungstenite::Error),
    #[error("socket error: {0}")]
    Io(#[from] std::io::Error),
}

/// Accepts clients forever, serving each connection on its own task: on
/// the loopback port, and this computer's app on its socket.
pub async fn serve(listener: TcpListener, factory: Arc<Factory>) {
    if let Ok(addr) = listener.local_addr() {
        factory.remote.set_listener_port(addr.port());
    }
    if let Some(socket) = crate::authority::AppSocket::take(&factory.home) {
        tokio::spawn(serve_app(socket, factory.clone()));
    }
    loop {
        match listener.accept().await {
            Ok((stream, peer)) => {
                let factory = factory.clone();
                tokio::spawn(async move {
                    if let Err(error) = serve_connection(stream, factory).await {
                        tracing::warn!(%peer, %error, "connection failed");
                    }
                });
            }
            Err(error) => {
                tracing::warn!(%error, "accept failed");
                tokio::time::sleep(ACCEPT_BACKOFF).await;
            }
        }
    }
}

/// Refuses a handshake from a web page, with 403: otherwise any page open in
/// the person's browser could drive the agents. Browsers always send `Origin`;
/// the app (dart:io) and Factory's own clients never do.
#[allow(clippy::result_large_err)] // The shape tungstenite's callback takes.
fn refuse_web_pages(request: &Request, response: Response) -> Result<Response, ErrorResponse> {
    let Some(origin) = request.headers().get(http::header::ORIGIN) else { return Ok(response) };
    tracing::warn!(?origin, "refused a WebSocket connection from a web page");
    let mut refusal = ErrorResponse::new(Some("Claktory doesn't accept connections from web pages.".into()));
    *refusal.status_mut() = http::StatusCode::FORBIDDEN;
    Err(refusal)
}

/// Whether a handshake's Host names this computer's loopback port: 127.0.0.1,
/// localhost or [::1], with the port the backend listens on. Anything else
/// (no Host, another name, another port) is a page that rebound its own name.
fn loopback_host(host: Option<&str>, port: Option<u16>) -> bool {
    let (Some(host), Some(port)) = (host, port) else { return false };
    let Some((name, given)) = host.trim().rsplit_once(':') else { return false };
    given == port.to_string() && (name == "127.0.0.1" || name == "[::1]" || name.eq_ignore_ascii_case("localhost"))
}

/// Whether `given` (a Hello's token) is the app's token held for this start
/// of the backend, compared in constant time. None held, or an empty one on
/// either side, never matches.
#[cfg(any(windows, feature = "test-hooks", test))]
fn app_token_matches(held: Option<&str>, given: &str) -> bool {
    held.is_some_and(|held| !held.is_empty() && !given.is_empty() && crate::encoding::same(held, given))
}

/// The app's token on Windows (windows.md Part I B; Jotaro 49761): written
/// once the port is bound and before it's served (`windows::app_token::rotate`),
/// held here in memory only. A Hello with it is the Windows app,
/// `Authority::LocalUncontained` (windows-constraints.md §14).
#[cfg(any(windows, feature = "test-hooks"))]
impl Factory {
    /// Holds this start's token; None when it couldn't be written.
    pub fn set_app_token(&self, token: Option<zeroize::Zeroizing<String>>) {
        *self.app_token.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = token;
    }

    /// Whether `given` is this start's token.
    pub(crate) fn is_app_token(&self, given: &str) -> bool {
        let held = self.app_token.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        app_token_matches(held.as_ref().map(|token| token.as_str()), given)
    }

    /// Tests: holds `token` as this start's app token, as on Windows.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn set_app_token_for_test(&self, token: &str) {
        self.set_app_token(Some(zeroize::Zeroizing::new(token.to_owned())));
    }
}

/// No app token on a Mac or Linux release: nothing is the Windows app.
#[cfg(not(any(windows, feature = "test-hooks")))]
impl Factory {
    pub(crate) fn is_app_token(&self, _given: &str) -> bool {
        false
    }
}

enum Frame {
    Message(Box<ClientMessage>),
    Closed,
    /// Nothing for the protocol (control frame, or garbage already answered).
    Skip,
}

/// How often the app's socket is checked for a file that took its place.
const APP_SOCKET_CHECK: Duration = Duration::from_secs(5);
/// The person is told of it at most this often.
const APP_SOCKET_TOLD_GAP: Duration = Duration::from_secs(3600);

/// This computer's app's clients, each on its own task: the app itself
/// gets person authority; anything else is turned away at its Hello.
/// Meanwhile its socket is watched: one removed or replaced (by any
/// program running as this user) is logged, recorded and told, and taken
/// back, so the app's next connection reaches this Claktory again (Fugo
/// 44342).
async fn serve_app(mut socket: crate::authority::AppSocket, factory: Arc<Factory>) {
    let mut watch = tokio::time::interval(APP_SOCKET_CHECK);
    watch.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut told: Option<std::time::Instant> = None;
    loop {
        let accepted = tokio::select! {
            accepted = socket.accept() => Some(accepted),
            _ = watch.tick() => None,
        };
        let Some(accepted) = accepted else {
            if let Some(why) = socket.replaced() {
                tracing::error!(why, "the app's socket was taken from this Claktory; taking it back");
                crate::diagnostics::record(&factory, crate::diagnostics::CONNECTION_AREA, "app_socket_taken", &format!("why={why}"), 0);
                if told.is_none_or(|told| told.elapsed() > APP_SOCKET_TOLD_GAP) {
                    told = Some(std::time::Instant::now());
                    socket_taken(&factory);
                }
                socket.rebind();
            }
            continue;
        };
        let Some((stream, checked)) = accepted else { continue };
        let factory = factory.clone();
        tokio::spawn(async move {
            if let Err(error) = serve_via(stream, factory, Via::App(checked)).await {
                tracing::warn!(%error, "an app connection failed");
            }
        });
    }
}

/// Tells the person the app's socket was taken: the connected apps and
/// the devices notifications are pushed to.
fn socket_taken(factory: &Factory) {
    let config = factory.lock().config.clone();
    let name = config.claktory_name();
    let now = crate::transcript::now_ms();
    let notify = v1::Notify {
        id: format!("{now}-app-socket"),
        kind: v1::NotifyKind::Alert.into(),
        title: format!("A program on this Mac tried to stand in for {name}"),
        body: format!(
            "Claktory stopped it, so the Claktory app connects only to {name}. If you didn't expect this, check what's running on this Mac."
        ),
        collapse: "app-socket".to_owned(),
        thread: "app-socket".to_owned(),
        sent_ms: now,
        ..Default::default()
    };
    factory.send(Body::Notify(notify.clone()));
    let settings = crate::notify::settings(factory);
    crate::notify::push::queue(factory, &config, &settings, &notify, now, crate::notify::push::Reach::UnlessInUse);
}

async fn serve_connection(stream: TcpStream, factory: Arc<Factory>) -> Result<(), ConnectionError> {
    // Protocol messages are small and latency-sensitive; don't let Nagle batch them.
    stream.set_nodelay(true)?;
    serve_via(stream, factory, Via::Port).await
}

/// How a client reached this Claktory.
enum Via {
    /// The loopback port: an agent's command with the tool token.
    Port,
    /// The private tunnel, from a paired device's key.
    Tunnel(crate::remote::Peer),
    /// The app's socket: Ok when its peer is Claktory's own app, or why not.
    App(Result<(), String>),
}

/// Serves one client: on the loopback port, or a device through the
/// private tunnel (`peer`), which must give a paired device's token.
pub(crate) async fn serve_stream<S: Stream>(
    stream: S,
    factory: Arc<Factory>,
    peer: Option<crate::remote::Peer>,
) -> Result<(), ConnectionError> {
    serve_via(stream, factory, peer.map_or(Via::Port, Via::Tunnel)).await
}

async fn serve_via<S: Stream>(stream: S, factory: Arc<Factory>, via: Via) -> Result<(), ConnectionError> {
    // On Windows the loopback port is how the person's app reaches the
    // backend (`windows::app_token`), so a page that rebinds a name of its
    // own to 127.0.0.1 is turned away by its Host as well as its Origin.
    let port = factory.remote.listener_port();
    let checks_host = cfg!(windows) && matches!(via, Via::Port);
    #[allow(clippy::result_large_err)] // The shape tungstenite's callback takes.
    let handshake = move |request: &Request, response: Response| {
        let response = refuse_web_pages(request, response)?;
        let host = request.headers().get(http::header::HOST).and_then(|host| host.to_str().ok());
        if checks_host && !loopback_host(host, port) {
            tracing::warn!(?host, "refused a WebSocket connection naming another host");
            let mut refusal = ErrorResponse::new(Some("Claktory accepts connections on this port only as 127.0.0.1 or localhost.".into()));
            *refusal.status_mut() = http::StatusCode::FORBIDDEN;
            return Err(refusal);
        }
        Ok(response)
    };
    let mut socket = match tokio_tungstenite::accept_hdr_async(stream, handshake).await {
        Ok(socket) => socket,
        // Port checks and stray connections that never speak WebSocket.
        Err(error) => {
            tracing::debug!(%error, "not a WebSocket client");
            return Ok(());
        }
    };

    let peer = match &via {
        Via::Tunnel(peer) => Some(peer.clone()),
        Via::Port | Via::App(_) => None,
    };
    // How it reached this Claktory, for diagnostics.
    let via_name = match &via {
        Via::Port => "port",
        Via::App(_) => "app",
        Via::Tunnel(peer) if peer.loopback => "this_computer",
        Via::Tunnel(peer) if peer.address.is_some() => "direct",
        Via::Tunnel(_) => "relay",
    };
    let device;
    let authority;
    // The account key its app is signed in with, as its assertion showed
    // (E11-8 point 6): a paired device's, as recorded when it was let in;
    // this computer's app's, from its Hello. None for a tool, or without.
    let mut account_key = None;
    let kind;
    let workspace_patches;
    let workspace_revision;
    let held_transcript: (String, String);
    let (platform, app_version);
    let device_locale: (String, Vec<String>);
    // A device of a person of this Claktory's organization: who it asks as.
    let mut member = None;
    let hello_id = loop {
        let frame = socket.next().await;
        let message = match read(&mut socket, frame).await? {
            Frame::Message(message) => message,
            Frame::Skip => continue,
            Frame::Closed => return Ok(()),
        };
        let Some(client_message::Body::Hello(hello)) = message.body else {
            return reject(socket, message.id, ErrorCode::HandshakeRequired, "first message must be hello").await;
        };
        if hello.protocol_version != PROTOCOL_VERSION {
            let reason = format!("server speaks protocol {PROTOCOL_VERSION}, client sent {}", hello.protocol_version);
            return reject(socket, message.id, ErrorCode::UnsupportedProtocolVersion, reason).await;
        }
        kind = hello.device_kind();
        workspace_patches = hello.workspace_patches;
        workspace_revision = hello.workspace_revision.chars().take(64).collect::<String>();
        held_transcript = (hello.transcript_agent_id.chars().take(128).collect(), hello.transcript_revision.chars().take(64).collect());
        (platform, app_version) = (hello.platform.clone(), hello.client_version.clone());
        device_locale = (hello.device_time_zone.clone(), hello.device_languages.clone());
        let knock = crate::remote::Knock {
            token: &hello.token,
            assertion: &hello.assertion,
            kind,
            name: &hello.device_name,
            platform: &hello.platform,
            app_version: &hello.client_version,
            org_pass: &hello.org_pass,
        };
        if let Some(peer) = &peer {
            let connected = match factory.authorize(&knock, peer).await {
                Authorized::Connected(connected) => connected,
                Authorized::Member(connected, person) => {
                    member = Some((person, hello.org_pass.clone()));
                    connected
                }
                Authorized::Pending(waiting) => {
                    // Remote access stays on until it's heard how this ends.
                    let _waiting = factory.waiting();
                    match wait_to_be_allowed(&mut socket, &factory, message.id, &waiting, peer).await? {
                        Pairing::Allowed => match factory.authorize(&knock, peer).await {
                            Authorized::Connected(connected) => connected,
                            // Allowed, and asked for the owner's assertion
                            // first (let in by a program: #527 S3).
                            Authorized::Turned(refusal) => return refuse(socket, message.id, refusal).await,
                            _ => {
                                let reason = "This device was allowed, then removed.";
                                return reject(socket, message.id, ErrorCode::Unauthorized, reason).await;
                            }
                        },
                        Pairing::Ended(reason) => return reject(socket, message.id, ErrorCode::Unauthorized, reason).await,
                        // It went away while it waited.
                        Pairing::Waiting => return Ok(()),
                    }
                }
                Authorized::Refused => {
                    crate::diagnostics::turned_away(&factory, via_name, "unpaired");
                    if crate::remote::device_removed(&factory.home, &peer.endpoint_id) {
                        crate::activity::removed_knocked(&Arc::downgrade(&factory), &peer.endpoint_id);
                    }
                    let reason = "This device is no longer allowed to connect. Add it again in Settings → Devices on the computer that runs Claktory.";
                    return reject(socket, message.id, ErrorCode::Unauthorized, reason).await;
                }
                Authorized::Turned(refusal) => {
                    let why = refusal.code().as_str_name().trim_start_matches("ERROR_CODE_").to_lowercase();
                    crate::diagnostics::turned_away(&factory, via_name, &why);
                    return refuse(socket, message.id, refusal).await;
                }
            };
            tracing::info!(client_version = %hello.client_version, kind = ?kind, device = %connected.device.id, endpoint = %peer.endpoint_id, "device connected");
            account_key = Some(connected.device.account_key.clone()).filter(|key| !key.is_empty());
            device = connected;
            authority = if member.is_some() { crate::authority::Authority::Member } else { crate::authority::Authority::Person };
        } else if let Via::App(checked) = &via {
            // The app's socket: this computer's own app, by its code
            // signature, is the person. Why is in the log (the socket's
            // accept): the app shows these words as they are, so they say
            // what to do.
            if checked.is_err() {
                crate::diagnostics::turned_away(&factory, via_name, "not_the_app");
                return reject(socket, message.id, ErrorCode::Unauthorized, crate::authority::not_the_app()).await;
            }
            device = match factory.connect_local(&knock) {
                Ok(connected) => connected,
                Err((code, reason)) => return reject(socket, message.id, code, reason).await,
            };
            tracing::info!(client_version = %hello.client_version, kind = ?kind, "this computer's app connected");
            account_key = crate::account::app_account_key(&factory, &hello.assertion);
            authority = crate::authority::Authority::Person;
        } else if crate::authority::is_tool_token(&factory.home, &hello.token) {
            // The loopback port, which any user of this machine can reach:
            // the tool token (which only this user can read) lets an
            // agent's command in, held to Tool authority.
            if !crate::cli::is_probe(&hello.client_version) {
                tracing::info!(client_version = %hello.client_version, "a command connected with the tool token");
            }
            device = crate::remote::tool_session();
            authority = crate::authority::Authority::Tool;
        } else if factory.is_app_token(&hello.token) {
            // The Windows app (position B): this computer's app, but held
            // to what `local_may` allows, since the same user's programs
            // can read its token. Its Hello's assertion is left out, so
            // nothing it shows is kept as the local device's account key
            // (a move's approver, `remote::approver`).
            let knock = crate::remote::Knock { assertion: "", ..knock };
            device = match factory.connect_local(&knock) {
                Ok(connected) => connected,
                Err((code, reason)) => return reject(socket, message.id, code, reason).await,
            };
            tracing::info!(client_version = %hello.client_version, kind = ?kind, "the Windows app connected with its token");
            authority = crate::authority::Authority::LocalUncontained;
        } else if let Some(let_in) = crate::authority::test_person(&factory.home, &hello.token) {
            // QA builds on the dev Claktory: an agent's command as the test
            // person, while the dev Claktory holds nothing real.
            if let Err(reason) = let_in {
                tracing::info!(client_version = %hello.client_version, %reason, "turned the test person away");
                return reject(socket, message.id, ErrorCode::Unauthorized, reason).await;
            }
            tracing::info!(client_version = %hello.client_version, "the test person connected");
            device = crate::remote::test_person_session();
            authority = crate::authority::Authority::TestPerson;
        } else if crate::authority::is_person_token(&factory.home, &hello.token) {
            // Test and QA builds only: their client as this computer's app.
            device = match factory.connect_local(&knock) {
                Ok(connected) => connected,
                Err((code, reason)) => return reject(socket, message.id, code, reason).await,
            };
            account_key = crate::account::app_account_key(&factory, &hello.assertion);
            authority = crate::authority::Authority::Person;
        } else {
            // Another user's program, or one of this user's without the
            // token: an app from before the app's socket, with the old pairing code's.
            tracing::info!(client_version = %hello.client_version, kind = ?kind, token = !hello.token.is_empty(), "refused a client on the loopback port without the tool token");
            crate::diagnostics::turned_away(&factory, via_name, if hello.token.is_empty() { "no_token" } else { "wrong_token" });
            if crate::cli::is_cli(&hello.client_version) {
                // Any account of this computer reaches this port: the answer
                // names nothing of the home's path.
                let reason = "This port wants the token in tool-token, in Claktory's folder.";
                return reject(socket, message.id, ErrorCode::Unauthorized, reason).await;
            }
            if hello.token.is_empty() {
                return welcome_outdated_app(socket, message.id).await;
            }
            return reject(socket, message.id, ErrorCode::Unauthorized, UPDATE_THE_APP).await;
        }
        break message.id;
    };
    let person = authority == crate::authority::Authority::Person;
    // The person's app, or the Windows app (which is theirs, held to less).
    let app = matches!(authority, crate::authority::Authority::Person | crate::authority::Authority::LocalUncontained);
    // Only an app let in counts as an app trying an updated backend: one
    // turned away (another user's, say), or an agent's command, can't make
    // an update roll back.
    if app {
        factory.health.connecting();
        crate::account::analytics::device_connected(&factory.store.db(), &device.device.id);
        // The person's own device: its time zone and languages become the
        // browser's while those aren't set, so a server's browser doesn't
        // start in the server's own.
        crate::browser_host::locale::offer(&factory, &device_locale.0, &device_locale.1);
    }
    let claktory = factory.identity();
    let welcome = Welcome {
        protocol_version: PROTOCOL_VERSION,
        server_version: SERVER_VERSION.to_owned(),
        device_id: device.device.id.clone(),
        name: claktory.name,
        color: claktory.color,
        // No deadlines to confirm any more (#527 S3).
        confirm_by_ms: 0,
        cannot_approve: match authority {
            crate::authority::Authority::Person => crate::account::cannot_approve(&factory, account_key.as_deref(), !device.device.local),
            crate::authority::Authority::LocalUncontained => crate::authority::not_on_windows().1.to_owned(),
            crate::authority::Authority::Tool => crate::authority::person_only().1.to_owned(),
            crate::authority::Authority::TestPerson => crate::authority::test_person_cannot_approve().to_owned(),
            crate::authority::Authority::Member => crate::org::members::cannot_approve().to_owned(),
        },
    };
    send(&mut socket, hello_id, Body::Welcome(welcome)).await?;
    // A device on another machine; this computer's app and its commands
    // aren't.
    let remote = (person && !device.device.local) || member.is_some();
    // Where the person's messages come from: a paired device by its name,
    // this computer's own app by the computer's.
    let from = if remote || authority == crate::authority::Authority::TestPerson {
        device.device.name.clone()
    } else {
        crate::remote::machine_name().to_owned()
    };
    let sent_from = crate::transcript::device(&from, kind);
    let files = crate::explorer::Watches::watch(&factory);
    let activity = {
        let device_id = crate::activity::device_id(&device.device.id);
        let device_name = if device.device.local || authority == crate::authority::Authority::Tool {
            crate::remote::machine_name().to_owned()
        } else {
            device.device.name.clone()
        };
        // An agent's commands each connect for a moment: their rows are
        // kept without sessions.
        let session_id = if authority == crate::authority::Authority::Tool {
            0
        } else {
            let path = match &via {
                Via::Port | Via::App(_) => v1::SessionPath::ThisComputer,
                Via::Tunnel(peer) if peer.loopback => v1::SessionPath::ThisComputer,
                Via::Tunnel(peer) if peer.address.is_some() => v1::SessionPath::Direct,
                Via::Tunnel(peer) if peer.claktory_relay => v1::SessionPath::Claktory,
                Via::Tunnel(_) => v1::SessionPath::OtherRelay,
            };
            let shown = v1::ActivityDevice {
                id: device_id.clone(),
                name: device_name.clone(),
                kind: kind as i32,
                platform: platform.clone(),
                added_ms: device.device.allowed_ms.unwrap_or(device.device.created),
                ..v1::ActivityDevice::default()
            };
            crate::activity::start_session(&factory, &shown, peer.as_ref().map(|peer| peer.endpoint_id.as_str()).unwrap_or_default(), path)
        };
        crate::activity::Actor { device_id, device_name, session_id }
    };
    let session_id = activity.session_id;
    let version: String = app_version.chars().take(40).map(|c| if c.is_whitespace() || c == '=' { '_' } else { c }).collect();
    // The supervisor's check, every minute, leaves no trace.
    let probe = authority == crate::authority::Authority::Tool && crate::cli::is_probe(&app_version);
    let connection = Connection {
        remote,
        device: device.device.name.clone(),
        sent_from,
        binding: device.device.id.clone(),
        zoom_device: device.device.id.clone(),
        endpoint_id: peer.as_ref().map(|peer| peer.endpoint_id.clone()).unwrap_or_default(),
        account_key,
        authority,
        member_pass: member.as_ref().map(|(_, pass)| pass.clone()),
        asker: asker_of(authority, member.as_ref().map(|(member, _)| member.person.clone())),
        workspace_patches,
        workspace_revision,
        held_transcript,
        files,
        views: crate::apps::Viewer::new(
            &factory,
            &device.device.id,
            asker_of(authority, member.as_ref().map(|(member, _)| member.person.clone())),
            persons_connection(authority),
        ),
        browser: crate::browser::Port::new(&factory, &device.device.id),
        agent_browser: crate::browser_host::Port::new(&factory, &from, activity.clone()),
        // An agent's command never stands for the person using Claktory.
        presence: factory.notify.connect(&device.device.id, if app { &platform } else { "" }),
        presentation: crate::presentation::Port::new(&factory, &device.device.id),
        dictations: crate::speech::dictation::Port::new(),
        dms: crate::dm_device::Port::new(),
        follows: crate::link::follows::Port::new(),
        history: crate::history::Watch::new(&factory),
        watch: crate::watch::Port::new(&factory),
        activity,
        activity_watch: crate::activity::Watch::new(&factory),
        viewing: crate::panels::Viewing::new(&factory),
        diagnostics: crate::diagnostics::Source::device(&device.device.id, from, kind as i32, platform, app_version),
    };
    let (id, since) = (device.device.id.clone(), std::time::Instant::now());
    if !probe {
        crate::diagnostics::record(
            &factory,
            crate::diagnostics::CONNECTION_AREA,
            "connected",
            &format!("device={id} via={via_name} app={version}"),
            0,
        );
    }
    let mut sent = if person {
        Workspaces::resuming(connection.workspace_patches, factory.resumes.clone(), &connection.binding, &connection.workspace_revision)
    } else {
        // Its Workspaces without the codes and digits, never kept to
        // resume from.
        Workspaces::new(connection.workspace_patches).stripped(connection.authority)
    };
    // An agent's command asks with no grants of its own: what it's sent
    // is stripped instead (`crate::authority::strip_workspace_for`).
    if authority != crate::authority::Authority::Tool {
        sent.held_to(crate::grants::Watcher::new(&factory, connection.asker.clone(), &connection.zoom_device));
        connection.presence.set_hears(sent.sees().hears());
    }
    // A device on another machine gets the Workspace at most once a second,
    // and what a model writes at most every 0.1 s.
    if remote {
        sent = sent.paced(crate::patch::REMOTE_EVERY, crate::patch::REMOTE_TEXT_EVERY);
    }
    let ended = session(&mut socket, &factory, connection, &mut sent, device.closed.clone(), device.refusal.clone()).await;
    crate::activity::end_session(&factory, session_id);
    if probe {
        return Ok(());
    }
    let how = match &ended {
        Ok(()) => "closed".to_owned(),
        Err(ConnectionError::Io(error) | ConnectionError::WebSocket(tungstenite::Error::Io(error))) => {
            format!("io_{:?}", error.kind()).to_lowercase()
        }
        Err(ConnectionError::WebSocket(tungstenite::Error::Protocol(_))) => "protocol".to_owned(),
        Err(ConnectionError::WebSocket(_)) => "websocket".to_owned(),
    };
    let stayed = i64::try_from(since.elapsed().as_millis()).unwrap_or(i64::MAX);
    let tally = sent.tally.words();
    tracing::info!(device = %id, via = via_name, %tally, "what a connection was sent");
    crate::diagnostics::record(
        &factory,
        crate::diagnostics::CONNECTION_AREA,
        "disconnected",
        &format!("device={id} via={via_name} end={how} {tally}"),
        stayed,
    );
    ended?;
    tracing::info!("client disconnected");
    Ok(())
}

/// Who's on the other end of a connection.
struct Connection {
    /// A device on another machine.
    remote: bool,
    /// The device's name, for the vault.
    device: String,
    /// Where the person's messages come from.
    sent_from: factory_agent::SentFrom,
    /// What a flow connecting a service is bound to: the paired device's id.
    binding: String,
    /// Whose zoom SetZoom sets: the paired device's id, "local" for this
    /// machine's own app. Also who confirms with ConfirmDevice.
    zoom_device: String,
    /// The tunnel key it connected with; empty on the loopback port.
    endpoint_id: String,
    /// The account key its app is signed in with (E11-8 point 6), which a
    /// device's DM leaf must be: a paired device's from the assertion it
    /// was let in with (`Device.account_key`), this computer's app's from
    /// the assertion its Hello showed. None for an agent's command, or a
    /// device that never showed one.
    /// Read by ProveAllowedDevice, and by the DM requests' binding check
    /// (Mista's, E11-8 point 6).
    account_key: Option<String>,
    /// The person's (a paired device, this computer's app), or an agent's
    /// command's, held to the tool allowlist.
    authority: crate::authority::Authority,
    /// Whose grants hold its requests and what it's sent (`asker_of`).
    asker: Option<crate::grants::Asker>,
    /// With `Authority::Member`: the pass it showed for its person.
    member_pass: Option<String>,
    /// The app applies WorkspacePatch.
    workspace_patches: bool,
    /// The Workspace it holds (Hello.workspace_revision), to resume from.
    workspace_revision: String,
    /// The conversation it holds: its agent and revision (Hello's), to
    /// resume from (#413).
    held_transcript: (String, String),
    /// The project whose files it shows on their own (WatchFiles).
    files: crate::explorer::Watch,
    /// The app views it shows (OpenAppView); their messages come through it.
    views: crate::apps::Viewer,
    /// Whether the person is using its app now (SetActive).
    presence: crate::notify::Presence,
    /// Browser control's commands for this connection's app alone, when it
    /// brokers for its Chrome (`crate::browser`).
    browser: crate::browser::Port,
    /// Claktory's browser's live view, for this connection alone, while it
    /// watches (#435).
    agent_browser: crate::browser_host::Port,
    /// Where this device was reading, whenever another of its connections
    /// changes it (`crate::presentation`).
    presentation: crate::presentation::Port,
    /// Who sends its diagnostics (`crate::diagnostics`).
    diagnostics: crate::diagnostics::Source,
    /// What its TranscribeAudio requests heard, for it alone.
    dictations: crate::speech::dictation::Port,
    /// What its DmFollow pushes, for it alone (#451).
    dms: crate::dm_device::Port,
    /// The follows it opened of other Claktories (LinkFollow).
    follows: crate::link::follows::Port,
    /// What's new in History while it watches (WatchHistory, #458).
    history: crate::history::Watch,
    /// The conversation it watches without selecting it (WatchTranscript,
    /// #514).
    watch: crate::watch::Port,
    /// Who it is in Device activity, and its session there.
    activity: crate::activity::Actor,
    /// What's new in Device activity while it watches.
    activity_watch: crate::activity::Watch,
    /// The panel it shows as a page (ViewPanel).
    viewing: crate::panels::Viewing,
}

impl Connection {
    /// Who dismisses a notice about a device from here: the Windows app's
    /// token only hides it from the Windows app (`remote::Dismisser`).
    fn dismisser(&self) -> crate::remote::Dismisser {
        match self.authority {
            crate::authority::Authority::LocalUncontained => crate::remote::Dismisser::WindowsApp,
            _ => crate::remote::Dismisser::Person,
        }
    }

    /// Who answers, for an answer handled now or held (`crate::held`).
    fn who(&self) -> crate::held::Who {
        crate::held::Who {
            sent_from: self.sent_from.clone(),
            device_id: self.zoom_device.clone(),
            authority: self.authority.into(),
            member: match (&self.asker, &self.member_pass) {
                (Some(crate::grants::Asker::Person(person)), Some(pass)) => {
                    Some(crate::held::Member { person: person.to_string(), endpoint: self.endpoint_id.clone(), pass: pass.clone() })
                }
                _ => None,
            },
        }
    }

    /// Whether its asker's grants refuse `body`; with no asker, they do.
    fn refused_by_grants(&self, factory: &Factory, body: &client_message::Body) -> Option<(ErrorCode, &'static str)> {
        match &self.asker {
            Some(asker) => crate::grants::refused(factory, asker, body),
            None => Some(crate::grants::not_granted()),
        }
    }

    /// Ends what it watches, which comes for it alone: once it may no
    /// longer `use` this Claktory, nothing it opened goes on.
    fn end_watching(&mut self, factory: &Arc<Factory>) {
        self.files = crate::explorer::Watches::watch(factory);
        self.views = crate::apps::Viewer::new(factory, &self.binding, self.asker.clone(), persons_connection(self.authority));
        self.browser = crate::browser::Port::new(factory, &self.binding);
        self.agent_browser = crate::browser_host::Port::new(factory, &self.sent_from.device, self.activity.clone());
        self.presentation = crate::presentation::Port::new(factory, &self.binding);
        self.dictations = crate::speech::dictation::Port::new();
        self.dms = crate::dm_device::Port::new();
        self.follows = crate::link::follows::Port::new();
        self.history = crate::history::Watch::new(factory);
        self.watch = crate::watch::Port::new(factory);
        self.activity_watch = crate::activity::Watch::new(factory);
        self.viewing = crate::panels::Viewing::new(factory);
    }
}

/// Whether a connection of `authority` is a person's own: one no program
/// of the same user can open.
fn persons_connection(authority: crate::authority::Authority) -> bool {
    use crate::authority::Authority;
    match authority {
        Authority::Person | Authority::Member => true,
        Authority::Tool | Authority::LocalUncontained | Authority::TestPerson => false,
    }
}

/// Whose grants a connection with `authority` asks with, for both its
/// requests and what it's sent: the owner's for the person's devices and
/// this computer's own programs; its person's for a device of the
/// organization's (`member`); none for an agent's command, held to its
/// allowlist instead.
pub(crate) fn asker_of(authority: crate::authority::Authority, member: Option<claktory_link::Principal>) -> Option<crate::grants::Asker> {
    match authority {
        crate::authority::Authority::Tool => None,
        crate::authority::Authority::Person
        | crate::authority::Authority::LocalUncontained
        | crate::authority::Authority::TestPerson => Some(crate::grants::Asker::Owner),
        crate::authority::Authority::Member => member.map(crate::grants::Asker::Person),
    }
}

/// Requests in, events out, until the client leaves. `unpaired` is the
/// device's: notified, the connection closes.
async fn session<S: Stream>(
    socket: &mut Socket<S>,
    factory: &Arc<Factory>,
    mut connection: Connection,
    sent: &mut Workspaces,
    unpaired: Arc<tokio::sync::Notify>,
    refusal: crate::remote::Refusal,
) -> Result<(), ConnectionError> {
    let mut grants_changed = crate::grants::watch(factory);
    let mut vault_session = crate::vault::requests::Session::new(connection.device.clone(), connection.zoom_device.clone());
    let mut reads = Reads::new(factory);
    // How long its answers are held (SetAnswerHold); None until it says.
    let mut answer_hold: Option<u32> = None;
    let (agent, revision) = &connection.held_transcript;
    let held = (!agent.is_empty() && !revision.is_empty()).then_some((agent.as_str(), revision.as_str()));
    let mut events = sync(socket, sent, factory, held).await?;
    // Where this device was reading, for it alone, when it kept anything.
    if let Some(presentation) = crate::presentation::welcome(factory, &connection.binding) {
        out(socket, sent, 0, Body::Presentation(presentation)).await?;
    }
    factory.health.served();
    // A vault still locked after a restart tries the account service again.
    tokio::spawn({
        let factory = factory.clone();
        async move { crate::account::unlock_now(&factory).await }
    });

    loop {
        tokio::select! {
            () = unpaired.notified() => {
                // Turned away now as a new connection would be (row 713:
                // the account it came through signed out), it hears why;
                // unpaired, it just closes.
                let why = refusal.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
                match why {
                    Some(why) => {
                        tracing::info!(code = ?why.code(), "closing a connection the account no longer lets in");
                        send(socket, 0, Body::Error(why)).await?;
                    }
                    None => tracing::info!("closing an unpaired device's connection"),
                }
                socket.close(None).await?;
                return Ok(());
            }
            frame = socket.next() => {
                let message = match read(socket, frame).await? {
                    Frame::Message(message) => message,
                    Frame::Skip => continue,
                    Frame::Closed => return Ok(()),
                };
                // An agent's command sends only what its allowlist names, and
                // the Windows app what `local_may` allows; the rest is
                // refused before it's handled (windows-constraints.md §14).
                // What it is for Device activity, named as things are before
                // it changes them.
                let described = message.body.as_ref().map(|body| crate::activity::describe(factory, body));
                // The person's are held to their grants too (`crate::grants`):
                // on a personal Claktory, its owner's `all`.
                let refused = match connection.authority {
                    crate::authority::Authority::Person => message.body.as_ref().and_then(|body| connection.refused_by_grants(factory, body)),
                    crate::authority::Authority::Tool => {
                        message.body.as_ref().is_some_and(crate::authority::needs_person).then(crate::authority::person_only)
                    }
                    // This computer's own programs acting as the person:
                    // what they may send, then the person's grants.
                    crate::authority::Authority::LocalUncontained => message
                        .body
                        .as_ref()
                        .is_some_and(|body| !crate::authority::local_may(factory, body))
                        .then(crate::authority::not_on_windows)
                        .or_else(|| message.body.as_ref().and_then(|body| connection.refused_by_grants(factory, body))),
                    crate::authority::Authority::TestPerson => match &message.body {
                        Some(body) => match crate::authority::test_person_may(factory, body).await {
                            Err(why) => Some((ErrorCode::PersonOnly, why)),
                            Ok(()) => connection.refused_by_grants(factory, body),
                        },
                        None => None,
                    },
                    // Its person's grants; nothing once it's being turned
                    // away, even a request that came before the close.
                    crate::authority::Authority::Member => {
                        let closing = refusal.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_some();
                        match &message.body {
                            Some(body) if !closing => connection.refused_by_grants(factory, body),
                            _ => Some(crate::grants::not_granted()),
                        }
                    }
                };
                if let Some((code, reason)) = refused {
                    if let Some(crate::activity::Described::Row(entry) | crate::activity::Described::Attempt(entry)) = &described {
                        crate::activity::record(factory, &connection.activity, entry, v1::ActivityOutcome::NotAllowed);
                    }
                    out(socket, sent, message.id, error(code, reason)).await?;
                    continue;
                }
                if let Some(crate::activity::Described::Opened(place, name)) = &described {
                    crate::activity::opened(factory, connection.activity.session_id, place, name);
                }
                // A file is read on its own and answered when it's ready.
                // It changes nothing, so nothing goes before its answer.
                let body = match message.body {
                    Some(client_message::Body::ReadFile(request)) => {
                        if let Some(refused) = reads.take(message.id, request) {
                            out(socket, sent, message.id, refused).await?;
                        }
                        continue;
                    }
                    // Its snapshot goes before its answer (#514).
                    Some(client_message::Body::WatchTranscript(request)) => {
                        let reply = match connection.watch.watch(factory, &request).await {
                            Ok(frames) => {
                                for frame in frames {
                                    forward(socket, sent, frame).await?;
                                }
                                Body::Ack(v1::Ack {})
                            }
                            Err(problem) => error(problem.code(), problem.to_string()),
                        };
                        out(socket, sent, message.id, reply).await?;
                        continue;
                    }
                    body => body,
                };
                // A whole Transcript that follows soon is this connection's own
                // (Polpo 50160): any other is counted as unasked.
                if matches!(body, Some(client_message::Body::SelectAgent(_))) {
                    sent.tally.asked();
                }
                // What it decides is noted as decided from this device (#514).
                let deciding = crate::answered_on::before(factory, body.as_ref());
                let reconnect = connection.remote
                    && crate::dm_device::reconnect_signed_in(factory, &connection.endpoint_id, connection.account_key.as_deref(), body.as_ref());
                let is_read_alerts = matches!(body, Some(client_message::Body::ReadAlerts(_)));
                // An answer to a request waits a moment for Undo, from the person.
                // Only once its app said it offers Undo (SetAnswerHold).
                let holding = match (&body, answer_hold) {
                    // Never one that carries a site's code or an app's secret.
                    (Some(request), Some(_))
                        if connection.authority != crate::authority::Authority::Tool
                            && !crate::extensions::ask::carries_value(factory, request) =>
                    {
                        crate::held::holds_now(factory, request)
                    }
                    _ => None,
                };
                let held_now = holding.is_some();
                // One that goes at once is refused too while another device's
                // answer to the same request is held.
                let answered = match (&holding, &body) {
                    (None, Some(request)) => crate::held::answered_already(factory, request).err(),
                    _ => None,
                };
                let reply = match (holding, body) {
                    _ if let Some(problem) = &answered => error(problem.code(), problem.to_string()),
                    (Some(shown), Some(request)) => {
                        // Its Device activity row comes at delivery, with how it went.
                        let activity = match &described {
                            Some(crate::activity::Described::Row(entry)) => Some((connection.activity.clone(), entry.clone(), false)),
                            Some(crate::activity::Described::Attempt(entry)) => Some((connection.activity.clone(), entry.clone(), true)),
                            _ => None,
                        };
                        answer(crate::held::hold(factory, request, shown, connection.who(), activity, answer_hold.unwrap_or(0)).await, Body::AnswerHeld)
                    }
                    (_, Some(client_message::Body::SetAnswerHold(request))) => {
                        answer_hold = Some(request.hold_ms);
                        Body::Ack(v1::Ack {})
                    }
                    (_, body) => handle(factory, body, &connection, &mut vault_session).await,
                };
                match (&described, crate::activity::outcome(&reply, is_read_alerts)) {
                    _ if held_now => {}
                    (Some(crate::activity::Described::Row(entry)), outcome) => crate::activity::record(factory, &connection.activity, entry, outcome),
                    (Some(crate::activity::Described::Attempt(entry)), outcome) if outcome != v1::ActivityOutcome::Done => {
                        crate::activity::record(factory, &connection.activity, entry, outcome);
                    }
                    _ => {}
                }
                crate::answered_on::after(factory, deciding, &connection.zoom_device, &connection.sent_from.device);
                // Deliver what the request changed before answering it, so a
                // client that sees the ack also sees the new state.
                flush(socket, sent, &mut events, factory).await?;
                out(socket, sent, message.id, reply).await?;
                // Only the WebSocket closes, never the tunnel under it: an
                // app reads a tunnel closed with a reason as its device
                // removed, and a closed socket as one to open again.
                if reconnect {
                    tracing::info!(device = %connection.binding, endpoint = %connection.endpoint_id, "closing a device's connection so it connects again with the account it signed in to");
                    socket.close(None).await?;
                    return Ok(());
                }
            }
            (id, body) = reads.next() => out(socket, sent, id, body).await?,
            body = connection.views.next() => out(socket, sent, 0, body).await?,
            body = connection.browser.next() => out(socket, sent, 0, body).await?,
            body = connection.agent_browser.next() => out(socket, sent, 0, body).await?,
            body = connection.presentation.next() => out(socket, sent, 0, body).await?,
            body = connection.dictations.next() => out(socket, sent, 0, body).await?,
            body = connection.dms.next() => out(socket, sent, 0, body).await?,
            body = connection.follows.next() => out(socket, sent, 0, body).await?,
            body = connection.history.next() => out(socket, sent, 0, body).await?,
            body = connection.activity_watch.next() => out(socket, sent, 0, body).await?,
            frames = connection.watch.next(factory) => {
                for frame in frames {
                    forward(socket, sent, frame).await?;
                }
            }
            event = events.recv() => match event {
                Ok(event) => forward(socket, sent, event).await?,
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(missed, "client fell behind; resending state");
                    events = sync(socket, sent, factory, None).await?;
                }
                Err(RecvError::Closed) => return Ok(()),
            },
            // Its grants changed: what it sees is cut again, the whole
            // state sent as it now may see it.
            Ok(()) = grants_changed.changed() => {
                if sent.take_recut() {
                    connection.presence.set_hears(sent.sees().hears());
                    if !sent.sees().may(crate::grants::Permission::Use) {
                        connection.end_watching(factory);
                    }
                    events = sync(socket, sent, factory, None).await?;
                }
            }
            // What's held for a device on another machine, its while up.
            () = until(sent.due()) => {
                let due = sent.release_due();
                send_all(socket, sent, due).await?;
            }
        }
    }
}

/// Sends the full current state, the Workspace whole, and returns the events
/// that follow it. The conversation shown only from where the app's `held`
/// one leaves off, when it can (#413).
async fn sync<S: Stream>(
    socket: &mut Socket<S>,
    sent: &mut Workspaces,
    factory: &Factory,
    held: Option<(&str, &str)>,
) -> Result<Receiver<Event>, ConnectionError> {
    let snapshot = factory.connect_resuming(held).await;
    sent.reset();
    let pipe = snapshot.workspace.selected_pipe_id.clone();
    let workspace = ServerMessage { reply_to: 0, body: Some(Body::Workspace(Box::new(snapshot.workspace))), ..Default::default() };
    forward(socket, sent, workspace.encode_to_vec().into()).await?;
    if let Some(transcript) = snapshot.transcript.map(Body::Transcript).filter(|body| sent.sends(body)) {
        let message =
            ServerMessage { reply_to: 0, body: Some(transcript), transcript_revision: snapshot.transcript_revision, ..Default::default() };
        let frame: bytes::Bytes = message.encode_to_vec().into();
        // The conversation it holds, for its own Hello or resync: asked.
        sent.tally.asked();
        sent.tally.count(&frame);
        socket.send(Message::Binary(frame)).await?;
    }
    // The pipe shown, its liaison's or alone: its messages, as selecting it
    // sends them. Read after the events were subscribed to, so one that
    // comes meanwhile is in it or follows (the client keeps each once).
    if !pipe.is_empty() {
        out(socket, sent, 0, Body::PipeTranscript(crate::pipes::transcript(factory, &pipe))).await?;
    }
    for explorer in snapshot.explorers {
        out(socket, sent, 0, Body::Explorer(explorer)).await?;
    }
    for view in snapshot.views {
        out(socket, sent, 0, Body::ExtensionView(view)).await?;
    }
    if let Some(queued) = snapshot.queued {
        out(socket, sent, 0, Body::QueuedMessages(queued)).await?;
    }
    if let Some((transcript, queued)) = snapshot.chat {
        out(socket, sent, 0, Body::ChatTranscript(transcript)).await?;
        if !queued.messages.is_empty() {
            out(socket, sent, 0, Body::ChatQueuedMessages(queued)).await?;
        }
    }
    Ok(snapshot.events)
}

async fn flush<S: Stream>(
    socket: &mut Socket<S>,
    sent: &mut Workspaces,
    events: &mut Receiver<Event>,
    factory: &Factory,
) -> Result<(), ConnectionError> {
    loop {
        match events.try_recv() {
            Ok(event) => forward(socket, sent, event).await?,
            // What it changed goes now, the Workspace too.
            Err(TryRecvError::Empty | TryRecvError::Closed) => {
                let held = sent.release();
                return send_all(socket, sent, held).await;
            }
            Err(TryRecvError::Lagged(missed)) => {
                tracing::warn!(missed, "client fell behind; resending state");
                *events = sync(socket, sent, factory, None).await?;
                return Ok(());
            }
        }
    }
}

/// A request's answer, on its way.
type Handling<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = Body> + Send + 'a>>;

/// Answers a request. A remote device's requests are the same, except that
/// it can't have an app bundle on this machine replaced.
///
/// Not async itself: a request that waits runs in its own boxed future
/// (`boxed`, `acked`), so polling one never reserves stack for the others.
/// In a debug build an async fn's poll frame holds every arm's temporaries
/// at once, and this one has hundreds: a new request that waits goes
/// through `boxed` or `acked` too, which the compiler holds it to.
fn handle<'a>(
    factory: &'a Arc<Factory>,
    body: Option<client_message::Body>,
    connection: &'a Connection,
    vault_session: &'a mut crate::vault::requests::Session,
) -> Handling<'a> {
    let remote = connection.remote;
    use crate::vault::requests as vault;
    use client_message::Body as Request;
    let result = match body {
        Some(Request::Hello(_)) => return ready(error(ErrorCode::InvalidRequest, "already connected")),
        // Only a device's waiting connection takes back its request (`wait_to_be_allowed`).
        Some(Request::WithdrawPairing(_)) => {
            return ready(error(ErrorCode::InvalidRequest, "Only a device waiting to be allowed can take back its request."));
        }
        // Answers to requests: held for Undo first, when they're held
        // (`crate::held`, in `session`), else at once.
        Some(
            request @ (Request::AnswerAsk(_)
            | Request::DecideSecretApproval(_)
            | Request::DecidePipeMessage(_)
            | Request::ApprovePipe(_)
            | Request::AcceptPipeIdentity(_)
            | Request::DecidePipeReports(_)
            | Request::DismissPipeStart(_)
            | Request::DecideProposal(_)
            | Request::DecideSuggestion(_)
            | Request::DecideAppAccess(_)
            | Request::DecideAppGrant(_)
            | Request::DecideSecretRequest(_)
            | Request::ApproveDevice(_)
            | Request::DenyDevice(_)),
        ) => return acked(move || async move { crate::held::answer_now(factory, request, &connection.who()).await }),
        Some(Request::UndoAnswer(request)) => crate::held::undo(factory, &request, &connection.zoom_device),
        // `session` keeps it, for the connection.
        Some(Request::SetAnswerHold(_)) => Ok(()),
        Some(Request::CreateProject(request)) => {
            return acked(move || async move { factory.create_project(&request.name, &request.path).await });
        }
        Some(Request::CreateAgent(request)) if !request.computer_id.is_empty() => {
            return acked(move || async move { crate::computers::create_there(factory, &request).await });
        }
        Some(Request::CreateAgent(request)) => return acked(move || async move { factory.create_agent(&request).await }),
        Some(Request::AddComputer(request)) => {
            return boxed(move || async move {
                match crate::computers::add(factory, &request).await {
                    Ok(join) => Body::ComputerJoin(join),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        Some(Request::RemoveComputer(request)) => crate::computers::remove(factory, &request.computer_id),
        Some(Request::SetComputerHeavySlots(request)) => crate::computers::set_heavy_slots(factory, &request.computer_id, request.heavy_slots),
        Some(Request::JoinComputerOverSsh(request)) => crate::computers::ssh::join(factory, &request.computer_id),
        Some(Request::DecideComputerRequest(request)) => {
            return boxed(move || async move {
                match crate::computers::requests::decide(factory, &request).await {
                    Ok(Some(join)) => Body::ComputerJoin(join),
                    Ok(None) => Body::Ack(v1::Ack {}),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        Some(Request::DecideOrgCreate(request)) => {
            return boxed(move || async move {
                match crate::computers::org_create::decide(factory, &request).await {
                    Ok(()) => Body::Ack(v1::Ack {}),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        Some(Request::PlaceAgent(request)) => {
            return ready(match crate::computers::moves::place(factory, &request) {
                Ok(progress) => Body::PlacementProgress(progress),
                Err(problem) => error(problem.code(), problem.to_string()),
            });
        }
        Some(Request::UpdateAgent(request)) if crate::capabilities::is_change(&request) => crate::capabilities::change(factory, &request),
        Some(Request::UpdateAgent(request)) => {
            return boxed(move || async move {
                // `folder` (an absolute path) is deprecated and ignored.
                let v1::UpdateAgent {
                    agent_id,
                    name,
                    prompt,
                    model,
                    effort,
                    project_id,
                    color,
                    extension,
                    placeholder,
                    folder: _,
                    folder_id,
                    avatar_shape,
                    // Faces are gone: ignored.
                    avatar_face: _,
                    role,
                    lead_id,
                    fallback_model,
                    notify,
                } = request;
                // A model its provider's list doesn't have is checked with the
                // provider and added first.
                if let Some(model) = model.as_deref().filter(|model| !model.trim().is_empty())
                    && let Err(why) = crate::catalog::ensure(factory, model, crate::catalog::Check::WhenItCan).await
                {
                    return error(ErrorCode::InvalidRequest, &why);
                }
                let person = factory.lock().config.person().to_owned();
                let why = crate::usage_switch::by_person(&person, &connection.sent_from, "changed it");
                let change = AgentChange {
                    name: name.as_deref(),
                    prompt: prompt.as_deref(),
                    model: model.as_deref(),
                    effort: effort.as_deref(),
                    project: project_id.as_deref(),
                    color: color.as_deref(),
                    extension: extension.as_ref(),
                    placeholder: placeholder.as_deref(),
                    folder: folder_id.as_deref(),
                    avatar_shape: avatar_shape.as_deref(),
                    role: role.as_deref(),
                    lead: lead_id.as_deref(),
                    fallback_model: fallback_model.as_deref(),
                    notify: notify.map(|mode| v1::NotifyMode::try_from(mode).unwrap_or_default()),
                    why: Some(&why),
                };
                // Another model than it had: a form saved as it was chooses nothing.
                let before = factory.lock().config.agent(&agent_id).map(|agent| agent.model.clone());
                let chosen = model.as_deref().is_some_and(|model| !model.trim().is_empty() && before.as_deref() != Some(model));
                let updated = factory.update_agent(&agent_id, change).await;
                if chosen && updated.is_ok() {
                    crate::upgrades::model_chosen(factory, &agent_id);
                }
                acknowledge(updated)
            });
        }
        Some(Request::SelectAgent(request)) => return acked(move || async move { factory.select_agent(&request.agent_id).await }),
        Some(Request::SendMessage(request)) if request.voice && request.checklist_item != 0 => {
            Err(RequestError::Checklist("Type your reply. Voice messages can't be used here.".to_owned()))
        }
        Some(Request::SendMessage(request)) if request.voice => crate::speech::voice::send_from(
            factory,
            &request.agent_id,
            &request.text,
            Some(connection.sent_from.clone()),
            &request.client_id,
            &request.attachments,
            Some(crate::activity::origin::Origin::of(&connection.activity)),
        ),
        Some(Request::SendMessage(request)) => factory.send_message_about(
            &request.agent_id,
            &request.text,
            Some(connection.sent_from.clone()),
            &request.client_id,
            &request.attachments,
            (request.checklist_item != 0).then_some((request.checklist_agent_id.as_str(), request.checklist_item)),
            Some(crate::activity::origin::Origin::of(&connection.activity)),
        ),
        Some(Request::StopAgent(request)) => factory.stop_agent(&request.agent_id),
        Some(Request::DeleteAgent(request)) => return acked(move || async move { factory.delete_agent(&request.agent_id).await }),
        Some(Request::UpdateProject(request)) => return acked(move || async move { factory.update_project(&request).await }),
        Some(Request::SetLandHold(request)) => return acked(move || async move { crate::trees::queue::set_hold(factory, &request).await }),
        Some(Request::DeleteProject(request)) => {
            return acked(move || async move {
                let deleted = factory.delete_project(&request.project_id).await;
                if deleted.is_ok() {
                    crate::pipes::project_gone(factory, &request.project_id);
                }
                deleted
            });
        }
        Some(Request::UpdateSettings(request)) => {
            return boxed(move || async move {
                // An agent's command names the person only while no name is set
                // (a server set up from a shell): it's in every agent's system
                // prompt, so changing it is the person's.
                if connection.authority == crate::authority::Authority::Tool
                    && request.user_name.is_some()
                    && factory.lock().config.user_name().is_some()
                {
                    return error(
                        ErrorCode::PersonOnly,
                        "Change your name in the Claktory app, in Settings → Profile. Commands in a terminal can only set it while it isn't set yet.",
                    );
                }
                acknowledge(factory.update_settings(request).await)
            });
        }
        Some(Request::ShuffleAvatar(request)) => return acked(move || async move { factory.shuffle_avatar(request).await }),
        Some(Request::ScreenOpened(answer)) => {
            crate::extensions::highlight::screen_opened(&answer.id, &connection.sent_from.device, answer.opened);
            Ok(())
        }
        Some(Request::SetZoom(request)) => {
            return acked(move || async move { factory.set_zoom(&connection.zoom_device, request.zoom).await });
        }
        Some(Request::ConfirmDevice(request)) => {
            return acked(move || async move { factory.confirm_device(&connection.zoom_device, &connection.endpoint_id, &request).await });
        }
        Some(Request::RestoreSettings(_)) => return acked(move || async move { factory.restore_settings().await }),
        Some(Request::CheckForUpdates(request)) if request.if_stale => {
            factory.check_if_stale();
            Ok(())
        }
        Some(Request::CheckForUpdates(_)) => factory.check_for_updates(),
        Some(Request::SetDiagnostics(request)) => crate::diagnostics::set(factory, &request),
        Some(Request::SendDiagnostics(request)) => crate::diagnostics::receive(factory, &connection.diagnostics, request),
        // Automated pipes (pipes-automation.md).
        Some(Request::SetPipeForward(request)) => {
            return acked(move || async move { crate::pipes::handoff::set_forward_request(factory, &request).await });
        }
        Some(Request::SetReportReader(request)) => {
            return acked(move || async move { crate::pipes::handoff::set_reader_request(factory, &request).await });
        }
        Some(Request::SaveReportType(request)) => crate::pipes::handoff::save_type_request(factory, &request),
        Some(Request::DeleteReportType(request)) => crate::pipes::handoff::delete_type_request(factory, &request),
        Some(Request::ListPipeReports(request)) => {
            return ready(answer(crate::pipes::handoff::list(factory, &request), Body::PipeReportPage));
        }
        // Direct messages end to end (dms-e2ee.md §2): this Claktory's leaf,
        // given only to the person's own devices, which are all that connect
        // here (a paired device, or this computer's app over its socket;
        // never an agent's command, which the allowlist refuses).
        Some(Request::DmLeafOffer(_) | Request::DmEnrollLeaf(_)) if !crate::user_apps::dms::preview() => {
            return ready(error(ErrorCode::InvalidRequest, "Direct messages aren't available in this Claktory yet."));
        }
        Some(Request::DmLeafOffer(_)) => {
            return ready(match crate::user_apps::dms::leaf::offer(factory) {
                Ok(offer) => Body::DmLeafOffer(offer),
                Err(why) => error(ErrorCode::InvalidRequest, why),
            });
        }
        Some(Request::DmEnrollLeaf(request)) => {
            return ready(match crate::user_apps::dms::leaf::enroll(factory, &request) {
                Ok(()) => Body::Ack(v1::Ack {}),
                Err(why) => error(ErrorCode::InvalidRequest, why),
            });
        }
        // As InstallUpdate: a remote device's app path means nothing here.
        Some(Request::DecideUpdateRequest(request)) => {
            let by = (connection.activity.device_name.clone(), connection.activity.device_id.clone());
            return acked(move || async move {
                let app_path = if remote { "" } else { request.app_path.as_str() };
                crate::update::requests::decide(factory, &request, app_path, (&by.0, &by.1)).await
            });
        }
        // An approved sign-in answers this device with what to start.
        Some(Request::DecideProviderRequest(request)) => {
            let by = (connection.activity.device_name.clone(), connection.activity.device_id.clone());
            return boxed(move || async move {
                match crate::provider_requests::decide(factory, &request, (&by.0, &by.1)).await {
                    Ok(Some(start)) => Body::ProviderSignInStart(start),
                    Ok(None) => Body::Ack(v1::Ack {}),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        // A remote device's app is on another machine: its path means nothing here.
        Some(Request::InstallUpdate(request)) => {
            let by = (connection.activity.device_name.clone(), connection.activity.device_id.clone());
            return acked(move || async move { factory.install_update(if remote { "" } else { &request.app_path }, (&by.0, &by.1)).await });
        }
        Some(Request::FocusProject(request)) => return acked(move || async move { factory.focus_project(&request.project_id).await }),
        Some(Request::ExpandFolder(request)) => {
            return acked(move || async move {
                factory.expand_folder(&request.project_id, &request.folder_id, &request.agent_id, &request.path, request.expanded).await
            });
        }
        Some(Request::ShowAllFiles(request)) => {
            return acked(move || async move { factory.show_all_files(&request.project_id, request.show_all).await });
        }
        Some(Request::OpenPanel(request)) => {
            return acked(move || async move { factory.open_panel(&request.agent_id, &request.extension_id).await });
        }
        Some(Request::ViewPanel(request)) => {
            return ready(acknowledge(connection.viewing.set(factory, &request.agent_id, &request.extension_id)));
        }
        Some(Request::GetChecklist(request)) => {
            return ready(answer(crate::extensions::panel_of(factory, &request.agent_id, "checklist"), Body::ExtensionView));
        }
        Some(Request::ListTasks(request)) => {
            return ready(answer(crate::extensions::panel_of(factory, &request.agent_id, "tasks"), Body::ExtensionView));
        }
        Some(Request::GetTeamChecklist(request)) => {
            return ready(answer(crate::extensions::checklist::team::get(factory, &request), Body::TeamChecklist));
        }
        Some(Request::ListDeviceActivity(request)) => {
            connection.activity_watch.set(&request);
            return ready(match crate::activity::list(factory, &request) {
                Ok(page) => Body::DeviceActivity(page),
                Err(why) => error(ErrorCode::Internal, why),
            });
        }
        Some(Request::ArrangeAgent(request)) => {
            return boxed(move || async move {
                let v1::ArrangeAgent { agent_id, parent_id, before_id, project_id, folder_id, undoable } = request;
                if undoable {
                    // Answered with what Undo puts back (`crate::arrange_undo`);
                    // without it, Ack, which an older app waits for.
                    let some = |text: &str| (!text.is_empty()).then(|| text.to_owned());
                    let (parent, before) = (some(&parent_id), some(&before_id));
                    let arranged = crate::arrange_undo::arrange(
                        factory,
                        &connection.binding,
                        &agent_id,
                        parent.as_deref(),
                        before.as_deref(),
                        project_id.as_deref(),
                        folder_id.as_deref(),
                    )
                    .await;
                    return answer(arranged, Body::Arranged);
                }
                acknowledge(factory.arrange_agent(&agent_id, &parent_id, &before_id, project_id.as_deref(), folder_id.as_deref()).await)
            });
        }
        Some(Request::RestoreArrangement(request)) => {
            return acked(move || async move { crate::arrange_undo::restore(factory, &connection.binding, &request.token).await });
        }
        Some(Request::PreviewArrange(request)) => {
            return ready(answer(crate::arrange_undo::preview(factory, &request), Body::ArrangePreview));
        }
        Some(Request::SetAgentCollapsed(request)) => factory.set_agent_collapsed(&request.agent_id, request.collapsed),
        Some(Request::CreateFolder(request)) => {
            return acked(move || async move { factory.create_folder(&request.project_id, &request.name, &request.path).await });
        }
        Some(Request::UpdateFolder(request)) => {
            return acked(move || async move {
                let v1::UpdateFolder { project_id, folder_id, name, path, before_id } = request;
                factory.update_folder(&project_id, &folder_id, name.as_deref(), path.as_deref(), before_id.as_deref()).await
            });
        }
        Some(Request::DeleteFolder(request)) => {
            return acked(move || async move { factory.delete_folder(&request.project_id, &request.folder_id).await });
        }
        Some(Request::SetHighlights(request)) => return acked(move || async move { factory.set_highlights(request.on).await }),
        Some(Request::SetAttribution(request)) => return acked(move || async move { factory.set_attribution(request.on).await }),
        Some(Request::SetShortcut(request)) => return acked(move || async move { factory.set_shortcut(request).await }),
        Some(Request::StopTask(request)) => factory.stop_task(&request.agent_id, &request.task_id),
        Some(Request::PrioritizeTask(request)) => factory.prioritize_task(&request.agent_id, &request.task_id),
        Some(Request::ChangeMonitor(request)) => factory.change_monitor(&request.agent_id, request.monitor_id, request.action()),
        Some(Request::EditMonitor(request)) => factory.edit_monitor(&request.agent_id, request.monitor_id, &request.prompt),
        Some(Request::SetFolderCollapsed(request)) => {
            factory.set_folder_collapsed(&request.project_id, &request.folder_id, request.collapsed)
        }
        Some(Request::SetProjectCollapsed(request)) => factory.set_project_collapsed(&request.project_id, request.collapsed),
        Some(Request::RunCommand(request)) => {
            return acked(move || async move { factory.run_command(&request.agent_id, &request.name, &request.args).await });
        }
        Some(Request::StartLogin(request)) => {
            let by = crate::sign_in_origins::by_asker(factory, connection.asker.as_ref());
            return acked(move || async move { factory.start_login_by(&request.provider_id, &request.method_id, request.add_account, by).await });
        }
        Some(Request::AnswerLogin(request)) => factory.answer_login(&request.text),
        Some(Request::CancelLogin(_)) => {
            factory.cancel_login();
            Ok(())
        }
        Some(Request::SignOut(request)) => {
            return acked(move || async move { factory.sign_out(&request.provider_id, &request.account_id).await });
        }
        Some(Request::MoveAccount(request)) => {
            return acked(move || async move { factory.move_account(&request.provider_id, &request.account_id, request.position).await });
        }
        Some(Request::UpdateAccount(request)) => {
            return acked(move || async move {
                factory.update_account(&request.provider_id, &request.account_id, request.label.as_deref(), request.retry).await
            });
        }
        Some(Request::SetOnboarding(request)) => factory.set_onboarding(&request),
        Some(Request::ShowPairingCode(request)) => {
            return boxed(move || async move {
                match crate::extensions::devices::code(factory, &request.pairing_id).await {
                    Ok(code) => Body::PairingCode(code),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        Some(Request::BrokerRun(request)) => {
            return boxed(move || async move { Body::BrokerResult(crate::capabilities::homebrew::run(factory, request).await) });
        }
        Some(Request::RequestAddDevice(request)) => {
            return boxed(move || async move {
                match crate::extensions::devices::request(factory, &request.name).await {
                    Ok(requested) => Body::AddDeviceRequested(requested),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        Some(Request::CreatePairing(request)) => {
            return boxed(move || async move {
                match factory.create_pairing(&request.name).await {
                    Ok(code) => Body::PairingCode(code),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        Some(Request::StartUpload(request)) => {
            return ready(match factory.start_upload(request) {
                Ok(progress) => Body::UploadProgress(progress),
                Err(problem) => error(problem.code(), problem.to_string()),
            });
        }
        Some(Request::UploadChunk(request)) => {
            return ready(match factory.upload_chunk(request) {
                Ok(progress) => Body::UploadProgress(progress),
                Err(problem) => error(problem.code(), problem.to_string()),
            });
        }
        Some(Request::FinishUpload(request)) => {
            return ready(match factory.finish_upload(request) {
                Ok(uploaded) => Body::UploadedFile(uploaded),
                Err(problem) => error(problem.code(), problem.to_string()),
            });
        }
        Some(Request::CancelUpload(request)) => {
            factory.cancel_upload(&request);
            Ok(())
        }
        Some(Request::FetchApp(request)) => {
            return boxed(move || async move {
                match factory.fetch_app(&request.version, request.offset, request.max_bytes).await {
                    Ok(chunk) => Body::AppChunk(chunk),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        Some(
            Request::InstallLocalApp(_)
            | Request::SetAppRunning(_)
            | Request::SetAppUpdates(_)
            | Request::UninstallApp(_)
            | Request::GrantApp(_)
            | Request::SubscribeApp(_)
            | Request::SetAppSecret(_)
            | Request::GrantAppSource(_)
            | Request::PinApp(_),
        ) if !factory.apps.available() => return ready(error(ErrorCode::InvalidRequest, "Apps aren't available in this Claktory yet.")),
        Some(Request::InstallLocalApp(request)) => {
            return boxed(move || async move {
                match factory.install_local_app(&request).await {
                    Ok(Some(permissions)) => Body::AppPermissions(permissions),
                    Ok(None) => Body::Ack(v1::Ack {}),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        Some(Request::SetAppRunning(request)) => return acked(move || async move { factory.set_app_running(&request).await }),
        Some(Request::SetAppUpdates(request)) => return acked(move || async move { factory.set_app_updates(&request).await }),
        Some(Request::UninstallApp(request)) => return acked(move || async move { factory.uninstall_app(&request).await }),
        Some(Request::GrantApp(request)) => return acked(move || async move { factory.grant_app(&request).await }),
        Some(Request::SubscribeApp(request)) => return acked(move || async move { factory.subscribe_app(&request).await }),
        Some(Request::SetAppSecret(request)) => return acked(move || async move { factory.set_app_secret(&request).await }),
        Some(Request::GrantAppSource(request)) => return acked(move || async move { factory.grant_app_source(&request).await }),
        Some(Request::PinApp(request)) => factory.pin_app(&request),
        Some(Request::OpenAppView(request)) => return ready(factory.open_app_view(&connection.views, &request)),
        Some(Request::AppViewAction(request)) => return ready(factory.app_view_action(&connection.views, &request)),
        Some(Request::CloseAppView(request)) => return ready(factory.close_app_view(&connection.views, &request.surface_id)),
        Some(Request::ListNeedsYouHistory(request)) => {
            return boxed(move || async move {
                let sees = match &connection.asker {
                    Some(asker) => crate::grants::sees(factory, asker, &connection.zoom_device),
                    None => crate::grants::Sees::nothing(&connection.zoom_device),
                };
                match factory.needs_you_history(&request, &|permission| sees.may(permission)).await {
                    Ok(history) => Body::NeedsYouHistory(history),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        Some(Request::ListMonitors(request)) => {
            return ready(match factory.list_monitors(&request) {
                Ok(list) => Body::MonitorList(list),
                Err(problem) => error(problem.code(), problem.to_string()),
            });
        }
        Some(Request::ListMonitorHistory(request)) => {
            return ready(match factory.monitor_history(&request) {
                Ok(history) => Body::MonitorHistory(history),
                Err(problem) => error(problem.code(), problem.to_string()),
            });
        }
        Some(Request::LoadUsage(request)) => {
            return ready(match factory.load_usage(&request) {
                Ok(report) => Body::UsageReport(report),
                Err(problem) => error(problem.code(), problem.to_string()),
            });
        }
        // A file on another computer is read there: off the connection's thread.
        Some(Request::ListThreads(request)) => {
            let factory = factory.clone();
            return boxed(move || async move {
                match tokio::task::spawn_blocking(move || factory.list_threads(&request)).await.unwrap_or_else(stopped) {
                    Ok(list) => Body::ThreadList(list),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        Some(Request::CreateThread(request)) => {
            let factory = factory.clone();
            return boxed(move || async move {
                match tokio::task::spawn_blocking(move || factory.create_thread(&request)).await.unwrap_or_else(stopped) {
                    Ok(thread) => Body::Thread(thread),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        Some(Request::ReplyThread(request)) => factory.reply_thread(&request),
        Some(Request::SeeThreadComments(request)) => factory.see_thread_comments(&request),
        Some(Request::EditComment(request)) => factory.edit_comment(&request),
        Some(Request::DeleteComment(request)) => factory.delete_comment(&request),
        Some(Request::SetThreadStatus(request)) => factory.set_thread_status(&request),
        Some(Request::ReaddressThread(request)) => factory.readdress_thread(&request),
        Some(Request::ReattachThread(request)) => {
            let factory = factory.clone();
            return acked(move || async move {
                tokio::task::spawn_blocking(move || factory.reattach_thread(&request)).await.unwrap_or_else(stopped)
            });
        }
        Some(Request::SendComments(request)) => {
            let factory = factory.clone();
            return acked(move || async move {
                tokio::task::spawn_blocking(move || factory.send_comments(&request)).await.unwrap_or_else(stopped)
            });
        }
        Some(Request::WatchFiles(request)) => {
            return acked(move || async move { factory.watch_files(&connection.files, &request.project_id).await });
        }
        Some(Request::DiffReviewFile(request)) => {
            return boxed(move || async move {
                match crate::review_since::diff(factory, &request).await {
                    Ok(diff) => Body::ReviewFileDiff(diff),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        Some(Request::LoadEntries(request)) => {
            return boxed(move || async move {
                match factory.load_entries(&request).await {
                    Ok(page) => Body::EntryPage(page),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        Some(Request::ListFolders(request)) => {
            return boxed(move || async move {
                match factory.list_folders(&request.path).await {
                    Ok(list) => Body::FolderList(list),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        Some(Request::CreateVault(request)) => {
            return ready(answer(vault::create_vault_in(factory, vault_session, &request), Body::RecoveryKey));
        }
        Some(Request::UnlockVault(request)) => {
            return boxed(move || async move {
                answer(vault::unlock_in(factory, vault_session, &request.passphrase).await, Body::VaultSession)
            });
        }
        // Nothing to lock: requests need no proof.
        Some(Request::LockVaultSession(_)) => return ready(Body::VaultSession(vault_session.answer())),
        Some(Request::ChangePassphrase(request)) => {
            return boxed(move || async move {
                answer(vault::change_passphrase_in(factory, vault_session, &request).await, Body::VaultSession)
            });
        }
        Some(Request::CreateSecret(request)) => vault::create_secret(factory, &request),
        Some(Request::UpdateSecret(request)) => vault::update_secret(factory, &request),
        Some(Request::SetSecretSites(request)) => vault::set_secret_sites(factory, &request),
        Some(Request::RevokeSecret(request)) => vault::revoke_secret(factory, &request),
        Some(Request::ImportEnv(request)) => vault::import_env(factory, &request),
        Some(Request::PreviewEnv(request)) => return ready(Body::EnvPreview(vault::preview_env(&request.text))),
        Some(Request::ListSecretUses(request)) => return ready(answer(vault::list_uses(factory, &request), Body::SecretUses)),
        Some(Request::DeleteSecret(request)) => {
            return boxed(move || async move { answer(vault::delete_secret(factory, vault_session, &request).await, Body::VaultSession) });
        }
        Some(Request::GrantSecret(request)) => {
            return boxed(move || async move { answer(vault::grant_secret(factory, vault_session, &request).await, Body::VaultSession) });
        }
        Some(Request::SetSecretAskEachTime(request)) => {
            return boxed(
                move || async move { answer(vault::set_ask_each_time(factory, vault_session, &request).await, Body::VaultSession) },
            );
        }
        Some(Request::RevealSecret(request)) => {
            return boxed(move || async move { answer(vault::reveal_secret(factory, vault_session, &request).await, Body::SecretValue) });
        }
        // The account's key, made on the device asking: the statement
        // for it to sign.
        Some(Request::NewRecoveryKey(request)) if !request.public_key.is_empty() => {
            return ready(answer(
                crate::account::recovery::make(factory, connection.account_key.as_deref(), connection.remote, &request),
                Body::RecoveryKeyToSign,
            ));
        }
        Some(Request::NewRecoveryKey(request)) => {
            return boxed(
                move || async move { answer(vault::new_recovery_key(factory, vault_session, &request).await, Body::RecoveryKey) },
            );
        }
        Some(Request::SetVaultLockedMode(request)) => {
            return boxed(
                move || async move { answer(vault::set_locked_mode(factory, vault_session, &request).await, Body::VaultSession) },
            );
        }
        Some(Request::AccountSignIn(request)) => {
            return acked(move || async move {
                let by = if connection.authority == crate::authority::Authority::LocalUncontained {
                    crate::account::SignInBy::WindowsApp
                } else {
                    crate::account::SignInBy::Person
                };
                crate::account::sign_in(factory, &request.email, by).await
            });
        }
        Some(Request::AccountVerify(request)) => {
            return acked(move || async move {
                crate::account::verify(factory, &request.code).await.map(|account_id| {
                    // Signed in on a paired device, it's that device's owner's.
                    if let Some(account_id) = account_id {
                        factory.confirm_signed_in_device(&connection.zoom_device, &connection.endpoint_id, &account_id);
                    }
                })
            });
        }
        // The no-code setup: agents' commands, and the Windows app whose
        // token they can read, may ask only while this Claktory is being
        // set up (`tools_may_authorize`).
        Some(Request::AccountAuthorize(request)) => {
            return boxed(move || async move {
                if connection.authority != crate::authority::Authority::Person && !crate::account::tools_may_authorize(factory) {
                    let (code, why) = crate::authority::person_only();
                    return error(code, why);
                }
                acknowledge(crate::account::authorize(factory, &request.email).await)
            });
        }
        Some(Request::ProveAllowedDevice(request)) => {
            // It may be for approving a move from here: the service is
            // asked for approved moves often for a while.
            crate::account::moves::look_soon(factory);
            return ready(answer(
                crate::account::allowed_device_word(factory, connection.account_key.as_deref(), connection.remote, &request.request_id),
                |allowed| Body::AllowedDeviceWord(v1::AllowedDeviceWord { request_id: request.request_id.clone(), allowed }),
            ));
        }
        Some(Request::AccountResend(_)) => return acked(move || async move { crate::account::resend(factory).await }),
        Some(Request::AccountSignInCancel(_)) => return acked(move || async move { crate::account::cancel_sign_in(factory).await }),
        // The account's recovery key, signed on the device that made it.
        Some(Request::PublishRecoveryKey(request)) => {
            return acked(
                move || async move { crate::account::recovery::publish(factory, connection.account_key.as_deref(), &request).await },
            );
        }
        Some(Request::UseRecoveryKey(_)) => {
            return acked(move || async move {
                crate::account::recovery::use_new(
                    factory,
                    &connection.zoom_device,
                    &connection.device,
                    connection.authority != crate::authority::Authority::Person,
                )
                .await
            });
        }
        Some(Request::AccountSignOut(_)) => {
            return acked(move || async move {
                // Said first: a device let in through the account is turned
                // away by the sign-out itself, so it hears of it only while
                // it's still connected.
                if connection.authority == crate::authority::Authority::LocalUncontained && crate::account::signed_in(factory) {
                    let name = factory.lock().config.claktory_name();
                    crate::authority::windows_app_did(factory, &format!("{name} signed out of your Claktory account"));
                }
                crate::account::sign_out(factory).await
            });
        }
        Some(Request::SkipAccountSignIn(_)) => crate::account::skip(factory),
        // Pipes (#196): `crate::pipes`.
        Some(Request::CreatePipeInvite(request)) => {
            return boxed(move || async move { answer(crate::pipes::create_invite(factory, &request).await, Body::PipeInvite) });
        }
        Some(Request::ReadPipeInvite(request)) => return ready(answer(crate::pipes::read_invite(&request.code), Body::PipeInvitePreview)),
        Some(Request::AcceptPipeInvite(request)) => {
            crate::pipes::accept(factory, &request).inspect(|()| crate::chats::leave_for_pipe(factory))
        }
        Some(Request::UpdatePipe(request)) => crate::pipes::update(factory, &request),
        Some(Request::CreatePipeGroup(request)) => {
            crate::pipes::groups::create(factory, &request.project_id, &request.name, &request.pipe_id).map(drop)
        }
        Some(Request::RenamePipeGroup(request)) => crate::pipes::groups::rename(factory, &request.group_id, &request.name).map(drop),
        Some(Request::DeletePipeGroup(request)) => crate::pipes::groups::delete(factory, &request.group_id).map(drop),
        Some(Request::SetPipeGroup(request)) => crate::pipes::groups::set(factory, &request.pipe_id, &request.group_id).map(drop),
        Some(Request::SetPipeGroupCollapsed(request)) => crate::pipes::groups::set_collapsed(factory, &request.group_id, request.collapsed),
        Some(
            request @ (Request::CreateProjectGroup(_)
            | Request::RenameProjectGroup(_)
            | Request::DeleteProjectGroup(_)
            | Request::SetProjectGroup(_)
            | Request::SetProjectGroupCollapsed(_)
            | Request::MoveProjectGroup(_)),
        ) => return acked(move || async move { crate::project_groups::request(factory, request).await }),
        Some(Request::SetPipeState(request)) => crate::pipes::set_pipe_state(factory, &request),
        Some(Request::SelectPipe(request)) => {
            return acked(move || async move {
                crate::pipes::select(factory, &request.pipe_id).await.inspect(|()| crate::chats::leave_for_pipe(factory))
            });
        }
        Some(Request::SendPipeMessage(request)) => crate::pipes::send_person(factory, &request),
        Some(Request::LoadPipeMessages(request)) => {
            return ready(answer(crate::pipes::load_messages(factory, &request), Body::PipeMessagePage));
        }
        Some(Request::AddPipeLiaison(request)) => return acked(move || async move { crate::pipes::add_liaison(factory, &request).await }),
        Some(Request::UndoAppAccessChange(request)) => {
            return boxed(move || async move {
                match crate::apps::changes::undo(factory, &request).await {
                    Ok(undone) => Body::AppAccessUndone(undone),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        Some(Request::UndoModelChange(request)) => {
            return acked(move || async move { crate::extensions::models::undo(factory, &request, &connection.sent_from).await });
        }
        Some(Request::ListAppFiles(request)) => {
            return boxed(move || async move { answer(crate::apps::data::list_files(factory, &request).await, Body::AppFiles) });
        }
        // Browser control: each binds to this connection itself, never to
        // anything the message says about who sent it.
        Some(Request::BrowserCapability(request)) => connection.browser.capability(&request),
        Some(Request::BrowserGrant(request)) => connection.browser.grant(&request),
        Some(Request::BrowserResult(request)) => connection.browser.result(&request),
        Some(Request::BrowserHeartbeat(request)) => connection.browser.heartbeat(&request),
        Some(Request::BrowserStop(request)) => connection.browser.stop(&request),
        Some(Request::ListBrowserLog(request)) => return ready(answer(factory.browser_log(&request), Body::BrowserLog)),
        Some(Request::ClearBrowserLog(_)) => factory.clear_browser_log(),
        // Ink (#209 phase 3): `crate::ink`.
        Some(Request::ReadInkBlob(request)) => return ready(answer(factory.read_ink_blob(&request), Body::InkBlobData)),
        Some(Request::ListInkLayers(request)) => return ready(answer(factory.list_ink_layers(&request), Body::InkLayerList)),
        Some(Request::SaveInkLayer(request)) => {
            let saver = crate::ink::layers::Saver { device_id: &connection.binding, device_kind: &connection.sent_from.kind };
            return ready(answer(factory.save_ink_layer(&request, &saver), Body::InkLayerSaved));
        }
        Some(Request::DeleteInkLayer(request)) => factory.delete_ink_layer(&request),
        Some(Request::SetPresentation(request)) => crate::presentation::set(factory, &connection.binding, &request),
        Some(Request::SetChecklistScope(request)) => crate::presentation::set_checklist_scope(factory, &connection.binding, &request),
        Some(Request::SetChecklistLayout(request)) => crate::presentation::set_checklist_layout(factory, &connection.binding, &request),
        Some(Request::CreateSketch(request)) => {
            return boxed(move || async move { answer(crate::sketch::create(factory, request).await, Body::SketchCreated) });
        }
        // Chats (#213): `crate::chats`.
        Some(Request::CreateChat(request)) => {
            return acked(move || async move {
                crate::chats::create(factory, &request.text, &request.client_id, Some(connection.sent_from.clone())).await
            });
        }
        Some(Request::SelectChat(request)) => return acked(move || async move { crate::chats::select(factory, &request.chat_id).await }),
        Some(Request::SendChatMessage(request)) if request.voice => crate::chats::send_voice(
            factory,
            &request.chat_id,
            &request.text,
            &request.client_id,
            Some(connection.sent_from.clone()),
            &request.attachments,
        ),
        Some(Request::SendChatMessage(request)) if !request.attachments.is_empty() => {
            Err(RequestError::Upload("A chat takes only voice messages, not files.".to_owned()))
        }
        Some(Request::SendChatMessage(request)) => {
            crate::chats::send(factory, &request.chat_id, &request.text, &request.client_id, Some(connection.sent_from.clone()))
        }
        Some(Request::StopChat(request)) => crate::chats::stop(factory, &request.chat_id),
        Some(Request::DeleteChat(request)) => crate::chats::delete(factory, &request.chat_id),
        Some(Request::LoadChatEntries(request)) => {
            return boxed(move || async move { answer(crate::chats::load_entries(factory, &request).await, Body::ChatEntryPage) });
        }
        Some(Request::SearchConversation(request)) => {
            return boxed(move || async move { answer(crate::find::search(factory, &request).await, Body::ConversationMatches) });
        }
        Some(Request::RenameChat(request)) => crate::chats::rename(factory, &request.chat_id, &request.title),
        Some(Request::SetChatModel(request)) => crate::chats::choose_model(factory, &request.chat_id, &request.model),
        Some(Request::SetKeepAwake(request)) => crate::keep_awake::set(factory, request.on),
        Some(Request::RestoreBackendService(_)) => return acked(move || async move { crate::service::restore(factory).await }),
        // Website sharing over pipes (pipes/shares.rs): the person's only.
        Some(Request::SharePipeWebsite(request)) => {
            return acked(move || async move { crate::pipes::shares::share_request(factory, &request).await });
        }
        Some(Request::StopPipeShare(request)) => crate::pipes::shares::stop(factory, &request),
        Some(Request::SetPipeShareExpiry(request)) => crate::pipes::shares::set_expiry(factory, &request),
        Some(Request::SetCommandContainment(request)) => crate::sandbox::set_request(factory, request.on),
        Some(Request::CheckPipeSharePort(request)) => {
            return boxed(move || async move { Body::PipeSharePort(crate::pipes::shares::check_port(factory, &request).await) });
        }
        // The receiving side's (pipes/share_listener.rs).
        Some(Request::OpenPipeShare(request)) => {
            let opened = crate::pipes::share_listener::open(factory, &request.share_id).map_err(RequestError::Command);
            return ready(answer(opened, |opened| {
                Body::PipeShareOpened(v1::PipeShareOpened {
                    share_id: request.share_id,
                    url: opened.url,
                    fallback_url: opened.fallback_url,
                })
            }));
        }
        Some(Request::HidePipeShare(request)) => {
            crate::pipes::share_listener::set_hidden(factory, &request.share_id, request.hidden).map_err(RequestError::Command)
        }
        // Only this Mac's own app, by the connection's kind (its token),
        // never by where it comes from (friend bug #27).
        Some(Request::StopEngine(request)) => {
            return acked(move || async move { crate::service::stop(factory, !connection.remote, request.quitting).await });
        }
        Some(Request::SetFileCache(request)) => {
            return acked(move || async move { factory.set_file_cache(&connection.zoom_device, request.bytes).await });
        }
        // This connection's own device, never one a request names (Fugo).
        Some(Request::SetFocusMode(request)) => crate::focus_mode::set(factory, &connection.zoom_device, request.on),
        Some(Request::SetFocusLayout(request)) => crate::focus_layout::set(factory, &connection.zoom_device, &request),
        // The person read alerts kept in Needs you, on this connection's own
        // device (Bruno 44235; rivet_reach: Person).
        Some(Request::ReadAlerts(request)) => {
            crate::notify::alerts::read(factory, &request.ids, &connection.zoom_device, &connection.sent_from.device, connection.dismisser())
        }
        // A sealed version's copy (rivet_reach: Person).
        Some(Request::DeleteSealedCopy(request)) => crate::seals::delete_copy(factory, &request),
        // Pinned agents (rivet_reach: the settings file's pinned_agents).
        Some(Request::PinAgent(request)) => return acked(move || async move { crate::pins::pin(factory, &request).await }),
        Some(Request::UnpinAgent(request)) => return acked(move || async move { crate::pins::unpin(factory, &request).await }),
        // macOS's protected places (item 12): the person's devices only
        // (rivet_reach: Person).
        Some(Request::CheckProtectedPlaces(request)) => {
            return acked(move || async move {
                crate::protected::checks_asked(factory, &request.roots).await;
                Ok(())
            });
        }
        Some(Request::DismissProtectedPlace(request)) => crate::protected::dismiss(factory, &request.root),
        // Answered in `session`, its snapshot first.
        Some(Request::WatchTranscript(_)) => return ready(error(ErrorCode::InvalidRequest, "watched in the session")),
        // History (#458): the person's devices only (rivet_reach: Person).
        Some(Request::GetHistoryOverview(request)) => {
            return boxed(move || async move { answer(crate::history::overview(factory, request).await, Body::HistoryOverview) });
        }
        Some(Request::GetHistoryEvents(request)) => {
            return boxed(move || async move { answer(crate::history::page(factory, request).await, Body::HistoryEvents) });
        }
        Some(Request::WatchHistory(request)) => return acked(move || async move { connection.history.set(request).await }),
        // Claktory's browser (#435, `crate::browser_host`): the person's
        // devices only (rivet_reach: Person), never a tool or a pipe.
        Some(Request::WatchAgentBrowser(request)) => connection.agent_browser.watch(&request),
        Some(Request::AgentBrowserFrameAck(request)) => connection.agent_browser.ack(&request),
        Some(Request::AgentBrowserInput(request)) => connection.agent_browser.input(&request),
        Some(Request::TakeOverAgentBrowser(_)) => connection.agent_browser.take_over(),
        Some(Request::HandBackAgentBrowser(_)) => connection.agent_browser.hand_back(),
        Some(Request::StopAgentBrowser(request)) => connection.agent_browser.stop(&request.agent_id),
        Some(Request::OpenAgentBrowser(request)) => connection.agent_browser.open(&request),
        Some(Request::WatchAgentTab(request)) => connection.agent_browser.watch_tab(&request),
        Some(Request::AgentTabFrameAck(request)) => connection.agent_browser.tab_ack(&request),
        Some(Request::AgentTabInput(request)) => connection.agent_browser.tab_input(&request),
        Some(Request::DeleteAgentBrowserData(request)) => connection.agent_browser.delete_data(&request.agent_id),
        Some(Request::SetAgentBrowserLocale(request)) => {
            return acked(move || async move { crate::browser_host::locale::set(factory, &request).await });
        }
        Some(Request::SetBrowserHours(request)) => crate::browser_hours::set(factory, &request),
        Some(
            request @ (Request::SetUpMacBrowser(_)
            | Request::CancelMacBrowserSetup(_)
            | Request::RemoveMacBrowser(_)
            | Request::TestMacBrowserAgain(_)
            | Request::DismissMacBrowserOffer(_)),
        ) => return acked(move || async move { crate::browser_host::mac_browser_request(factory, request).await }),
        Some(Request::SignOutAgentBrowserAccount(request)) => {
            return acked(move || async move { crate::errands::code::sign_out_request(factory, &request).await });
        }
        Some(Request::ListTimeZones(_)) => return ready(Body::TimeZones(crate::browser_host::locale::time_zones())),
        Some(Request::PreviewProjectFolder(request)) => {
            let path = factory.project_folder_preview(&request.name).map(|path| path.display().to_string()).unwrap_or_default();
            return ready(Body::ProjectFolderPreview(v1::ProjectFolderPreview { name: request.name.clone(), path }));
        }
        // A recovery-codes card's codes (#435 W8b): to this connection only.
        Some(Request::ShowRecoveryCodes(request)) => {
            return boxed(move || async move {
                answer(crate::extensions::ask::show_recovery_codes(factory, &request).await, Body::RecoveryCodes)
            });
        }
        Some(Request::KeepRecoveryCodes(request)) => {
            return acked(move || async move { crate::extensions::ask::keep_recovery_codes(factory, &request).await });
        }
        // Claktory's browser (`crate::errands`): the person's (rivet_reach).
        // Agents open their browser themselves since browser-simple, and
        // none is contained for it: an older app's requests are refused.
        Some(Request::OpenErrand(_)) => {
            return ready(error(
                ErrorCode::InvalidRequest,
                "Agents open Claktory's browser themselves now: turn on Browser in the agent's settings.",
            ));
        }
        Some(Request::ListErrandLog(request)) => return ready(answer(crate::errands::log_request(factory, &request), Body::ErrandLog)),
        // The person opened a payment request's page on this device.
        Some(Request::PaymentOpened(request)) => crate::errands::handoff::opened(factory, &request),
        Some(Request::SetAgentContained(_)) => {
            return ready(error(
                ErrorCode::InvalidRequest,
                "Agents aren't kept apart for the browser any more: turn on Browser in the agent's settings.",
            ));
        }
        // Direct messages through the home (#451): `crate::dm_device`.
        // Each under the connection's own leaf only (E11-8 point 6).
        Some(Request::DmSend(request)) => match crate::dm_device::bound(connection.account_key.as_deref(), &request.leaf_id) {
            Ok(()) => return ready(crate::dm_device::send(factory, request)),
            Err(refused) => Err(refused),
        },
        Some(Request::DmFollow(request)) => match crate::dm_device::bound(connection.account_key.as_deref(), &request.leaf_id) {
            Ok(()) => return ready(crate::dm_device::follow(factory, request, &connection.dms)),
            Err(refused) => Err(refused),
        },
        Some(Request::DmAck(request)) => crate::dm_device::bound(connection.account_key.as_deref(), &request.leaf_id)
            .and_then(|()| crate::dm_device::ack(factory, request)),
        // Only for a connection signed in with an account key.
        Some(Request::DmRoutes(request)) => match crate::dm_device::signed_in(connection.account_key.as_deref()) {
            Ok(()) => return ready(crate::dm_device::routes(factory, request)),
            Err(refused) => Err(refused),
        },
        // Only this Mac's own app (its own device, either way in) turns it on.
        Some(Request::SetLidClosed(request)) => crate::lid_closed::set(factory, !connection.remote, &request),
        Some(Request::RefreshModels(request)) => {
            return acked(move || async move {
                crate::catalog::refresh(factory, request.provider_id.trim())
                    .await
                    .map_err(|why| RequestError::Account(ErrorCode::InvalidRequest, why))
            });
        }
        // Answered at once; what's stale is read meanwhile (friend bug #41).
        Some(Request::ProvidersShown(_)) => {
            let factory = factory.clone();
            tokio::spawn(async move {
                tokio::join!(factory.read_shown_credit(), crate::catalog::shown(&factory));
            });
            Ok(())
        }
        // Answered at once; the releases are looked at meanwhile.
        Some(Request::AppsShown(_)) => {
            let factory = factory.clone();
            tokio::spawn(async move { crate::apps::link::check(&factory, true).await });
            Ok(())
        }
        Some(Request::AddModel(request)) => {
            return acked(move || async move {
                crate::catalog::ensure(factory, &request.model, crate::catalog::Check::Always)
                    .await
                    .map_err(|why| RequestError::Account(ErrorCode::InvalidRequest, why))
            });
        }
        Some(Request::SecretRequestDone(request)) => crate::vault::requests::key_in_place(factory, &request),
        // Moving this Claktory (#217): `crate::move_run`.
        Some(Request::StartMove(request)) => crate::move_run::start(factory, &request.code),
        Some(Request::ConfirmMove(_)) => crate::move_run::confirm(factory),
        Some(Request::CancelMove(_)) => crate::move_run::cancel(factory),
        Some(Request::FreezeMove(_)) => crate::move_run::freeze(factory),
        Some(Request::InstallSpeechModel(_)) => crate::speech::model::install(factory),
        Some(Request::RemoveSpeechModel(_)) => crate::speech::model::remove(factory),
        Some(Request::RetryVoiceMessage(request)) => crate::speech::voice::retry(factory, &request.agent_id, request.message_id),
        Some(Request::DiscardVoiceMessage(request)) => crate::speech::voice::discard(factory, &request.agent_id, request.message_id),
        Some(Request::TranscribeAudio(request)) => crate::speech::dictation::request(factory, &request, &connection.dictations),
        Some(Request::SetSpendCap(request)) => crate::pipes::spend::set_caps(factory, &request),
        Some(Request::TryAgainNow(request)) => return acked(move || async move { factory.try_again_now(&request.agent_id).await }),
        Some(Request::ContinueOnAlternative(request)) => {
            return acked(move || async move {
                crate::usage_switch::continue_on(
                    factory,
                    &request.agent_id,
                    request.all_waiting,
                    request.expected_others,
                    Some(&connection.sent_from),
                )
                .await
            });
        }
        Some(Request::SwitchBack(request)) => {
            return acked(move || async move {
                crate::usage_switch::switch_back(factory, &request.agent_id, request.all, request.expected_others, &connection.sent_from)
                    .await
            });
        }
        Some(Request::SetUsageAutoContinue(request)) => crate::usage_switch::set_auto_continue(factory, request.on),
        Some(Request::ReportReply(request)) => {
            return boxed(move || async move { answer(crate::account::reports::report(factory, request).await, Body::ReplyReport) });
        }
        Some(Request::SetAccountService(request)) => {
            return acked(move || async move { crate::account::set_service(factory, &request.url).await });
        }
        // Only this computer's own app signs in to the account through
        // this Claktory (#529): never a paired device.
        Some(Request::VouchDevice(request)) => {
            return boxed(move || async move {
                if connection.remote || connection.zoom_device != crate::remote::LOCAL_DEVICE {
                    return error(ErrorCode::Unauthorized, "Only this computer's own Claktory app can sign in through this Claktory.");
                }
                answer(crate::account::vouch::vouch(factory, &request).await, Body::DeviceVouched)
            });
        }
        Some(Request::ShowRecoveryKey(_)) => return ready(answer(vault::show_recovery_key(factory, vault_session), Body::RecoveryKey)),
        Some(Request::CheckRecoveryKey(_)) => {
            return ready(answer(vault::check_recovery_key(factory, vault_session), Body::RecoveryKeyCheck));
        }
        Some(Request::ConfirmRecoveryKey(request)) => vault::confirm_recovery_key(factory, vault_session, &request),
        Some(Request::ClearBuildCache(request)) => {
            crate::extensions::tree::caches::clear_on_request(factory, &request.path).map(|_| ()).map_err(RequestError::BuildCache)
        }
        // session() reads them on their own (Reads); answered the same here.
        Some(Request::ReadFile(request)) => {
            return boxed(move || async move { read_file(factory.home.root().to_owned(), Arc::downgrade(factory), request).await });
        }
        Some(Request::LinkRequest(request)) => {
            return boxed(move || async move {
                match crate::link::carry(factory, &connection.endpoint_id, request).await {
                    Ok(frame) => Body::LinkResponse(v1::LinkResponse { frame }),
                    Err((code, message)) => error(code, message),
                }
            });
        }
        Some(Request::LinkFollow(request)) => {
            return boxed(move || async move {
                match crate::link::follows::follow(factory, &connection.endpoint_id, request, &connection.follows).await {
                    Ok(()) => Body::Ack(v1::Ack {}),
                    Err((code, message)) => error(code, message),
                }
            });
        }
        Some(Request::DecideOrgRequest(request)) => {
            return boxed(move || async move {
                let on = (connection.zoom_device.clone(), connection.sent_from.device.clone());
                match crate::org::requests::decide(factory, connection.asker.as_ref(), on, &request).await {
                    Ok(()) => Body::Ack(v1::Ack {}),
                    Err((code, message)) => error(code, message),
                }
            });
        }
        Some(Request::LinkUnfollow(request)) => {
            crate::link::follows::unfollow(&connection.follows, &request);
            Ok(())
        }
        Some(Request::ResolveAgentPaths(request)) => {
            return boxed(move || async move {
                match crate::agent_paths::resolve(factory, request).await {
                    Ok(paths) => Body::AgentPaths(paths),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        Some(Request::SetLayout(request)) => {
            crate::extensions::viewer::set_layout(factory, &request.agent_id, request.root, request.focus.as_deref())
        }
        Some(Request::PaneOpened(request)) => crate::extensions::viewer::pane_opened(factory, &request.agent_id, &request.pane_id),
        // Going back in a conversation (friend bug #9): `crate::fork`.
        Some(Request::ForkConversation(request)) => {
            return acked(move || async move {
                crate::fork::fork(factory, &request.agent_id, request.seq, request.timestamp_ms, crate::fork::By::default()).await.map(drop)
            });
        }
        Some(Request::ListBranches(request)) => return ready(answer(crate::fork::list(factory, &request.agent_id), Body::Branches)),
        Some(Request::SwitchBranch(request)) => {
            return acked(move || async move {
                crate::fork::switch(factory, &request.agent_id, &request.branch_id, crate::fork::By::default()).await.map(drop)
            });
        }
        Some(Request::DeleteBranch(request)) => {
            return acked(move || async move { crate::fork::delete(factory, &request.agent_id, &request.branch_id).await });
        }
        Some(Request::AddGoal(request)) => crate::extensions::checklist::person_add_goal(factory, &request),
        Some(Request::UpdateGoal(request)) => crate::extensions::checklist::person_update_goal(factory, &request),
        // Only a Claktory that moved away answers this (move_import::moved).
        Some(Request::DeleteMovedCopy(_)) => {
            return ready(error(ErrorCode::InvalidRequest, "This Claktory hasn't moved to another computer."));
        }
        Some(Request::UnpairDevice(request)) => {
            return acked(move || async move {
                let removed = crate::remote::devices(&factory.home).ok().and_then(|devices| {
                    devices.into_iter().find(|device| !device.local && (device.id == request.device_id || device.name == request.device_id))
                });
                let by = crate::remote::RemovedBy::App { device: &connection.zoom_device };
                factory.unpair_device(&request.device_id, by).await.map(|()| {
                    if let Some(removed) = removed.filter(|_| connection.authority == crate::authority::Authority::LocalUncontained) {
                        let name = factory.lock().config.claktory_name();
                        crate::authority::windows_app_did(factory, &format!("“{}” was removed on {name}", removed.name));
                    }
                })
            });
        }
        Some(Request::DismissAllowNotice(request)) => {
            let by = connection.dismisser();
            return acked(move || async move { factory.dismiss_allow_notice(&request.device_id, by).await });
        }
        Some(Request::UnpairAccountKey(request)) => {
            return acked(move || async move {
                if crate::remote::is_account_key(&request.account_key) {
                    factory.unpair_account_key(&request.account_key, crate::remote::Removal::LockOut).await;
                    Ok(())
                } else {
                    Err(RequestError::Account(ErrorCode::InvalidRequest, "That isn't a device's account key.".to_owned()))
                }
            });
        }
        Some(Request::CancelPairing(request)) => return acked(move || async move { factory.cancel_pairing(&request.device_id).await }),
        // Remote access is on while devices are paired: only the relays and
        // the lookup are set here.
        Some(Request::SetRemoteAccess(request)) if request.set_relays || request.lookup.is_some() => {
            return acked(move || async move {
                if let Some(lookup) = &request.lookup {
                    factory.set_lookup(lookup).await?;
                }
                if request.set_relays {
                    factory.set_relays(&request.relays).await?;
                }
                Ok(())
            });
        }
        Some(Request::SetRemoteAccess(_)) => Ok(()),
        // Empty, or from a newer client that this server doesn't know.
        Some(Request::StartConnect(request)) => {
            return boxed(move || async move {
                match factory.start_connect(&request, &connection.binding, &connection.sent_from.device).await {
                    Ok(started) => Body::ConnectStarted(started),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        Some(Request::FinishConnect(request)) => factory.finish_connect(&request, &connection.binding),
        Some(Request::CancelConnect(request)) => {
            factory.cancel_connect(&request.flow_id);
            Ok(())
        }
        Some(Request::DismissConnectProposal(request)) => crate::connectors::proposals::dismiss(factory, &request),
        Some(Request::ListConnectChoices(request)) => {
            return boxed(move || async move {
                match factory.connect_choices(&request.secret_id).await {
                    Ok(choices) => Body::ConnectChoices(choices),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        Some(Request::ListQuietCopies(request)) => {
            return ready(match crate::extensions::agents::provenance::list(factory, &request) {
                Ok(copies) => Body::QuietCopies(copies),
                Err(problem) => error(problem.code(), problem.to_string()),
            });
        }
        Some(Request::DeriveSecret(request)) => return acked(move || async move { factory.derive_secret(&request, "").await.map(|_| ()) }),
        Some(Request::DisconnectService(request)) => {
            return acked(move || async move { factory.disconnect_service(&request.secret_id, request.revoke).await });
        }
        Some(Request::UseUsageReset(request)) => {
            return boxed(move || async move {
                match factory.use_usage_reset(&request.provider_id, &request.account_id, &request.reset_id).await {
                    Ok(answer) => Body::UsageResetAnswer(answer),
                    Err(problem) => error(problem.code(), problem.to_string()),
                }
            });
        }
        // Notifications: `crate::notify`.
        Some(Request::SetActive(request)) => {
            connection.presence.set_active(request.active);
            if connection.presence.set_permission(request.notifications()) {
                factory.broadcast_workspace(&factory.lock());
            }
            crate::notify::push::set_permission(factory, &connection.zoom_device, request.notifications());
            factory.notifications_reported(&connection.zoom_device, request.notifications());
            Ok(())
        }
        Some(Request::DismissNotificationsOffer(_)) => {
            return acked(move || async move { factory.dismiss_notifications_offer(&connection.zoom_device).await });
        }
        Some(Request::RegisterNotifications(request)) => crate::notify::push::register(factory, &connection.zoom_device, &request),
        Some(Request::SendTestNotification(_)) => {
            crate::notify::send_test(factory);
            Ok(())
        }
        None => return ready(error(ErrorCode::UnknownMessage, "unknown message")),
    };
    ready(acknowledge(result))
}

fn ready<'a>(body: Body) -> Handling<'a> {
    Box::pin(std::future::ready(body))
}

/// A request that waits, made here rather than in `handle`, whose frame
/// would otherwise keep a place for every such request's future.
fn boxed<'a, Answering>(answering: impl FnOnce() -> Answering) -> Handling<'a>
where
    Answering: std::future::Future<Output = Body> + Send + 'a,
{
    Box::pin(answering())
}

/// A request that waits, answered with Ack or why not; as `boxed`.
fn acked<'a, Answering>(answering: impl FnOnce() -> Answering) -> Handling<'a>
where
    Answering: std::future::Future<Output = Result<(), RequestError>> + Send + 'a,
{
    let answering = answering();
    Box::pin(async move { acknowledge(answering.await) })
}

/// What a request answers when the work it handed off stopped.
fn stopped<T>(_: tokio::task::JoinError) -> Result<T, RequestError> {
    Err(RequestError::Comments("Claktory stopped before this was done; try again.".to_owned()))
}

fn acknowledge(result: Result<(), RequestError>) -> Body {
    match result {
        Ok(()) => Body::Ack(v1::Ack {}),
        Err(problem) => error(problem.code(), problem.to_string()),
    }
}

/// Files read for one connection at once (ReadFile), and how many more can
/// wait their turn; past that, one is refused.
const READS_AT_ONCE: usize = 4;
const READS_WAITING: usize = 256;

/// A connection's ReadFile requests, each answered when it's read rather
/// than in turn: a video's preview can take minutes, and meanwhile the
/// connection goes on reading (so pings are answered) and answering the
/// app's other requests in order.
struct Reads {
    /// Claktory's data folder, where previews are kept.
    data: PathBuf,
    /// For files on another computer (ReadFile.computer_id).
    factory: std::sync::Weak<Factory>,
    running: tokio::task::JoinSet<(u64, Body)>,
    waiting: VecDeque<(u64, v1::ReadFile)>,
}

impl Reads {
    fn new(factory: &Arc<Factory>) -> Reads {
        Reads {
            data: factory.home.root().to_owned(),
            factory: Arc::downgrade(factory),
            running: tokio::task::JoinSet::new(),
            waiting: VecDeque::new(),
        }
    }

    /// Starts reading request `id`, or keeps it for when a read ends. The
    /// answer to send at once when too many wait.
    fn take(&mut self, id: u64, request: v1::ReadFile) -> Option<Body> {
        if self.running.len() < READS_AT_ONCE {
            self.start(id, request);
        } else if self.waiting.len() < READS_WAITING {
            self.waiting.push_back((id, request));
        } else {
            let error = "Too many files are being read at once. Try again in a moment.".to_owned();
            return Some(Body::FileContent(v1::FileContent { path: request.path, error, ..Default::default() }));
        }
        None
    }

    fn start(&mut self, id: u64, request: v1::ReadFile) {
        let data = self.data.clone();
        let factory = self.factory.clone();
        self.running.spawn(async move { (id, read_file(data, factory, request).await) });
    }

    /// The next read done: its request's id and answer. Waits for ever while
    /// none runs. Cancel-safe, for select!.
    async fn next(&mut self) -> (u64, Body) {
        loop {
            let Some(done) = self.running.join_next().await else { return std::future::pending().await };
            if self.running.len() < READS_AT_ONCE
                && let Some((id, request)) = self.waiting.pop_front()
            {
                self.start(id, request);
            }
            match done {
                Ok(done) => return done,
                // Only aborted, as the connection ends: never.
                Err(problem) => tracing::warn!(%problem, "a file read ended unanswered"),
            }
        }
    }
}

/// ReadFile's answer, read on a thread of its own, or by the worker of the
/// computer it's on.
async fn read_file(data: PathBuf, factory: std::sync::Weak<Factory>, request: v1::ReadFile) -> Body {
    if !request.computer_id.is_empty() {
        let Some(factory) = factory.upgrade() else { return error(ErrorCode::Internal, "Claktory is stopping.".to_owned()) };
        if !crate::computers::files::uploaded_here(&factory, &request.path) {
            return Body::FileContent(crate::computers::files::read_there(&factory, &request.computer_id, &request).await);
        }
    }
    match tokio::task::spawn_blocking(move || crate::seals::read_requested(&data, &request)).await {
        Ok(content) => Body::FileContent(content),
        Err(problem) => error(ErrorCode::Internal, problem.to_string()),
    }
}

async fn read<S: Stream>(socket: &mut Socket<S>, frame: Option<Result<Message, tungstenite::Error>>) -> Result<Frame, ConnectionError> {
    let frame = match frame {
        Some(Ok(frame)) => frame,
        None => return Ok(Frame::Closed),
        // The client vanished without a close frame (app quit, laptop slept, network
        // dropped). That's a normal way for a client to leave.
        Some(Err(tungstenite::Error::Protocol(ProtocolError::ResetWithoutClosingHandshake))) => return Ok(Frame::Closed),
        Some(Err(problem)) => return Err(problem.into()),
    };
    let payload = match frame {
        Message::Binary(payload) => payload,
        Message::Close(_) => return Ok(Frame::Closed),
        Message::Text(_) => {
            send(socket, 0, error(ErrorCode::MalformedMessage, "text frames are not part of the protocol")).await?;
            return Ok(Frame::Skip);
        }
        // tungstenite answers pings on its own.
        Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => return Ok(Frame::Skip),
    };
    match ClientMessage::decode(payload) {
        Ok(message) => Ok(Frame::Message(Box::new(message))),
        Err(decode_error) => {
            tracing::debug!(%decode_error, "undecodable frame");
            send(socket, 0, error(ErrorCode::MalformedMessage, "frame is not a ClientMessage")).await?;
            Ok(Frame::Skip)
        }
    }
}

/// Sends an event, a Workspace only as what this app doesn't have yet (or
/// later, held with others for a device on another machine, as what a
/// model writes is).
async fn forward<S: Stream>(socket: &mut Socket<S>, sent: &mut Workspaces, event: Event) -> Result<(), ConnectionError> {
    let frames = sent.frames(event);
    send_all(socket, sent, frames).await
}

/// Sends encoded frames, counted.
async fn send_all<S: Stream>(socket: &mut Socket<S>, sent: &mut Workspaces, frames: Vec<bytes::Bytes>) -> Result<(), ConnectionError> {
    for frame in frames {
        sent.tally.count(&frame);
        socket.send(Message::Binary(frame)).await?;
    }
    Ok(())
}

/// Waits until `at`, or for ever.
async fn until(at: Option<std::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at.into()).await,
        None => std::future::pending().await,
    }
}

/// Sends a message of the session's, counted.
async fn out<S: Stream>(socket: &mut Socket<S>, sent: &mut Workspaces, reply_to: u64, body: Body) -> Result<(), ConnectionError> {
    if reply_to == 0 && !sent.sends(&body) {
        return Ok(());
    }
    let message = ServerMessage { reply_to, body: Some(body), ..Default::default() };
    let frame: bytes::Bytes = message.encode_to_vec().into();
    sent.tally.count(&frame);
    socket.send(Message::Binary(frame)).await?;
    Ok(())
}

async fn send<S: Stream>(socket: &mut Socket<S>, reply_to: u64, body: Body) -> Result<(), ConnectionError> {
    let message = ServerMessage { reply_to, body: Some(body), ..Default::default() };
    socket.send(Message::Binary(message.encode_to_vec().into())).await?;
    Ok(())
}

/// A device that used a pairing code first waits here, its Hello answered
/// with PairingPending, until the person allows it (`Allowed`), its code
/// ends (`Ended`, with why), or it goes away or takes back its request
/// (`Waiting`).
async fn wait_to_be_allowed<S: Stream>(
    socket: &mut Socket<S>,
    factory: &Factory,
    hello_id: u64,
    waiting: &crate::remote::Device,
    peer: &crate::remote::Peer,
) -> Result<Pairing, ConnectionError> {
    let pending = v1::PairingPending {
        device_id: waiting.id.clone(),
        name: waiting.name.clone(),
        machine: crate::remote::machine_name().to_owned(),
        expires_ms: waiting.code_expires.unwrap_or_default(),
        discovered: waiting.discovered,
    };
    send(socket, hello_id, Body::PairingPending(pending)).await?;
    loop {
        match factory.pairing(waiting, &peer.endpoint_id) {
            Pairing::Waiting => {}
            settled => return Ok(settled),
        }
        tokio::select! {
            () = factory.pairing_changed() => {}
            frame = socket.next() => match read(socket, frame).await? {
                Frame::Closed => return Ok(Pairing::Waiting),
                // It takes back its own request (#603): this connection's,
                // by the key it connected with, never by an id it sends.
                Frame::Message(message) if matches!(message.body, Some(client_message::Body::WithdrawPairing(_))) => {
                    factory.withdraw_pairing(&waiting.id, &peer.endpoint_id);
                    send(socket, message.id, Body::Ack(v1::Ack {})).await?;
                    socket.close(None).await?;
                    return Ok(Pairing::Waiting);
                }
                // Nothing else it sends counts until it's allowed.
                Frame::Message(_) | Frame::Skip => {}
            },
        }
    }
}

/// Sends a final error and closes the connection.
async fn reject<S: Stream>(
    socket: Socket<S>,
    reply_to: u64,
    code: ErrorCode,
    reason: impl Into<String>,
) -> Result<(), ConnectionError> {
    refuse(socket, reply_to, v1::Error { code: code.into(), message: reason.into(), ..Default::default() }).await
}

/// Answers with `refusal` and closes the connection.
async fn refuse<S: Stream>(mut socket: Socket<S>, reply_to: u64, refusal: v1::Error) -> Result<(), ConnectionError> {
    send(&mut socket, reply_to, Body::Error(refusal)).await?;
    socket.close(None).await?;
    Ok(())
}

/// What an app from before the app's socket on this Mac hears.
const UPDATE_THE_APP: &str = "This copy of Claktory is out of date. Quit it, then open Claktory from your Applications folder.";

/// An app from before the app's socket on this Mac's loopback port, which knocks with
/// no token at all now that its pairing code is gone: welcomed with nothing
/// but Claktory's version, so it shows its own screen saying it's
/// too old for this Claktory (with no update offered: it couldn't carry one
/// out), then every request refused. Nothing in it is more than any program
/// on this computer can read.
async fn welcome_outdated_app<S: Stream>(mut socket: Socket<S>, reply_to: u64) -> Result<(), ConnectionError> {
    // Not even this Claktory's name or color: any user of this computer
    // can knock here.
    let welcome = Welcome { protocol_version: PROTOCOL_VERSION, server_version: SERVER_VERSION.to_owned(), ..Welcome::default() };
    send(&mut socket, reply_to, Body::Welcome(welcome)).await?;
    let workspace = v1::Workspace { version: crate::update::VERSION.to_owned(), ..v1::Workspace::default() };
    send(&mut socket, 0, Body::Workspace(Box::new(workspace))).await?;
    loop {
        let frame = socket.next().await;
        match read(&mut socket, frame).await? {
            Frame::Message(message) => send(&mut socket, message.id, error(ErrorCode::Unauthorized, UPDATE_THE_APP)).await?,
            Frame::Skip => {}
            Frame::Closed => return Ok(()),
        }
    }
}

/// A request's answer, or why it failed.
fn answer<T>(result: Result<T, RequestError>, body: impl FnOnce(T) -> Body) -> Body {
    match result {
        Ok(value) => body(value),
        Err(problem) => error(problem.code(), problem.to_string()),
    }
}

fn error(code: ErrorCode, message: impl Into<String>) -> Body {
    Body::Error(v1::Error { code: code.into(), message: message.into(), ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_computers_loopback_names_with_the_port_pass_the_host_check() {
        let port = Some(7420);
        for host in ["127.0.0.1:7420", "localhost:7420", "LocalHost:7420", "[::1]:7420"] {
            assert!(loopback_host(Some(host), port), "{host}");
        }
        let others = ["127.0.0.1", "localhost", "127.0.0.1:7421", "evil.example:7420", "127.0.0.2:7420", "localhost.evil.example:7420"];
        for host in others.into_iter().chain(["[::1]", ""]) {
            assert!(!loopback_host(Some(host), port), "{host}");
        }
        assert!(!loopback_host(None, port), "no Host");
        assert!(!loopback_host(Some("127.0.0.1:7420"), None), "no port known");
    }

    #[test]
    fn the_app_token_matches_only_itself_and_never_when_empty_or_missing() {
        let held = "a".repeat(64);
        assert!(app_token_matches(Some(&held), &held));
        assert!(!app_token_matches(Some(&held), &"b".repeat(64)));
        assert!(!app_token_matches(Some(&held), &held[..63]));
        assert!(!app_token_matches(Some(&held), ""));
        assert!(!app_token_matches(Some(""), ""));
        assert!(!app_token_matches(None, ""));
        assert!(!app_token_matches(None, &held));
    }
}
