//! claktory-device: one of the person's paired devices, with no screen, for
//! a machine that must act as one (the store review box approves its
//! reviewers' phones with it). It reaches its Claktory as the app does,
//! through the private tunnel, as the device its key makes it.
//!
//!   claktory-device pair --state FILE [--name NAME] < CODE
//!       Makes this device's key, keeps it and the pairing code in FILE
//!       (made 0600; an existing FILE is refused), and connects with the
//!       code read from stdin, never from the command line, where other
//!       users could read it. Prints the four digits to allow it with and
//!       waits until it's allowed or turned away.
//!   claktory-device devices --state FILE
//!       Prints the Claktory's devices: paired, and waiting with their
//!       digits (RemoteAccess).
//!   claktory-device request --state FILE NAME [JSON]
//!       Sends one request, NAME with JSON's fields as the proto file names
//!       them, and prints its answer. Only the requests a device's owner
//!       makes about devices: CreatePairing, ApproveDevice, DenyDevice,
//!       UnpairDevice.
//!
//! Each run makes one connection and does what it's asked and nothing
//! else. What it prints is JSON on stdout; it never prints the key or the
//! code. FILE must be the user's own and readable by no one else, or
//! it's refused. Exit status: 0 done, 1 the Claktory refused it, 2 a
//! wrong command or state file, 3 the Claktory couldn't be reached.

use std::io::{Read as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use claktory_tunnel::tunnel::{self, MakeEndpoint, Tunnel};
use factory_protocol::v1::{self, ClientMessage, ServerMessage, client_message, server_message::Body};
use futures_util::{SinkExt as _, StreamExt as _};
use prost::Message as _;
use prost_reflect::{DescriptorPool, DynamicMessage, Kind, MessageDescriptor, SerializeOptions};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::net::TcpStream;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message as Frame};

/// The requests this device may send: about devices, as their owner.
const REQUESTS: [&str; 4] = ["CreatePairing", "ApproveDevice", "DenyDevice", "UnpairDevice"];

/// How long the tunnel, Hello and each answer may take.
const WAIT: Duration = Duration::from_secs(45);

const USAGE: &str = "usage: claktory-device pair --state FILE [--name NAME] < CODE
       claktory-device devices --state FILE
       claktory-device request --state FILE NAME [JSON]";

/// The protocol's descriptors, from the proto file this was built with.
static POOL: LazyLock<DescriptorPool> = LazyLock::new(|| {
    const SCHEMA: &str = include_str!("../../../../proto/factory/v1/factory.proto");
    struct Schema;
    impl protox::file::FileResolver for Schema {
        fn open_file(&self, name: &str) -> Result<protox::file::File, protox::Error> {
            match name {
                "factory/v1/factory.proto" => protox::file::File::from_source(name, SCHEMA),
                _ => Err(protox::Error::file_not_found(name)),
            }
        }
    }
    let mut compiler = protox::Compiler::with_file_resolver(Schema);
    compiler.include_imports(true);
    compiler.open_file("factory/v1/factory.proto").expect("the protocol schema compiles");
    compiler.descriptor_pool()
});

fn descriptor(name: &str) -> MessageDescriptor {
    POOL.get_message_by_name(&format!("factory.v1.{name}")).expect("a message of the protocol")
}

/// Why a run failed, and its exit status.
#[derive(Debug)]
enum Failure {
    /// The Claktory refused it: its error, as JSON.
    Refused(Value),
    Usage(String),
    Unreachable(String),
}

impl Failure {
    fn report(self) -> ExitCode {
        match self {
            Failure::Refused(error) => {
                println!("{}", json!({ "error": error }));
                ExitCode::from(1)
            }
            Failure::Usage(why) => {
                eprintln!("{why}");
                ExitCode::from(2)
            }
            Failure::Unreachable(why) => {
                eprintln!("{why}");
                ExitCode::from(3)
            }
        }
    }
}

fn usage(why: impl Into<String>) -> Failure {
    Failure::Usage(why.into())
}

fn unreachable(why: impl std::fmt::Display) -> Failure {
    Failure::Unreachable(format!("Couldn't reach the Claktory: {why}"))
}

enum Command {
    Pair { state: PathBuf, name: String },
    Devices { state: PathBuf },
    Request { state: PathBuf, name: String, body: Value },
}

fn command(args: &[String]) -> Result<Command, Failure> {
    let Some((verb, rest)) = args.split_first() else { return Err(usage(USAGE)) };
    let (mut state, mut name, mut plain) = (None, None, Vec::new());
    let mut rest = rest.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--state" => state = Some(PathBuf::from(rest.next().ok_or_else(|| usage(USAGE))?)),
            "--name" if verb == "pair" => name = Some(rest.next().ok_or_else(|| usage(USAGE))?.clone()),
            flag if flag.starts_with("--") => return Err(usage(format!("Unknown option {flag}.\n{USAGE}"))),
            _ => plain.push(arg.clone()),
        }
    }
    let state = state.ok_or_else(|| usage(format!("--state FILE is needed.\n{USAGE}")))?;
    match (verb.as_str(), plain.as_slice()) {
        ("pair", []) => Ok(Command::Pair { state, name: name.unwrap_or_default() }),
        ("devices", []) => Ok(Command::Devices { state }),
        ("request", [request, body @ ..]) if body.len() <= 1 => {
            let request = allowed(request)?;
            let body = match body.first() {
                Some(text) => serde_json::from_str(text).map_err(|error| usage(format!("That isn't JSON: {error}")))?,
                None => json!({}),
            };
            Ok(Command::Request { state, name: request, body })
        }
        _ => Err(usage(USAGE)),
    }
}

/// `name` as the proto file names its message, if it's one this device
/// may send ("ApproveDevice", or its field's name, "approve_device").
fn allowed(name: &str) -> Result<String, Failure> {
    let wanted = name.replace(['_', '-'], "").to_lowercase();
    REQUESTS
        .iter()
        .find(|request| request.to_lowercase() == wanted)
        .map(|request| (*request).to_owned())
        .ok_or_else(|| usage(format!("claktory-device sends only {}.", REQUESTS.join(", "))))
}

/// What a device keeps: its key and the code it paired with.
struct State {
    key: String,
    code: Code,
}

/// A pairing code, `factory://?t=<token>&e=<endpoint id>&r=<relay>…&a=<address>…&l=<lookup>`.
#[derive(Clone)]
struct Code {
    text: String,
    token: String,
    endpoint: String,
    relays: Vec<String>,
    addresses: Vec<String>,
    lookup: Option<String>,
}

fn parse_code(text: &str) -> Option<Code> {
    let text = text.trim();
    let url = url::Url::parse(text).ok().filter(|url| matches!(url.scheme(), "factory" | "claktory"))?;
    let (mut token, mut endpoint, mut relays, mut addresses, mut lookup) = (String::new(), String::new(), Vec::new(), Vec::new(), None);
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "t" => token = value.into_owned(),
            "e" => endpoint = value.into_owned(),
            "r" => relays.push(value.into_owned()),
            "a" => addresses.push(value.into_owned()),
            "l" => lookup = Some(value.into_owned()),
            _ => {}
        }
    }
    (!token.is_empty() && !endpoint.is_empty()).then(|| Code { text: text.to_owned(), token, endpoint, relays, addresses, lookup })
}

fn bad_state(path: &Path, why: impl std::fmt::Display) -> Failure {
    usage(format!("{}: {why}", path.display()))
}

/// Writes a new state file, readable by its owner alone; one already there
/// is never replaced, since it may hold a paired device's key.
fn write_state(path: &Path, state: &State) -> Result<(), Failure> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::AlreadyExists => bad_state(path, "it already holds a device; pair with a new file"),
            _ => bad_state(path, error),
        })?;
    let text = json!({ "key": state.key, "code": state.code.text }).to_string();
    file.write_all(text.as_bytes()).and_then(|()| file.sync_all()).map_err(|error| bad_state(path, error))
}

/// Reads the state file: a regular file of this user's, that no one else
/// can read or write.
fn read_state(path: &Path) -> Result<State, Failure> {
    let mut file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path).map_err(|error| bad_state(path, error))?;
    let meta = file.metadata().map_err(|error| bad_state(path, error))?;
    check_private(&meta).map_err(|why| bad_state(path, why))?;
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(|error| bad_state(path, error))?;
    let value: Value = serde_json::from_str(&text).map_err(|_| bad_state(path, "it isn't a claktory-device state file"))?;
    let key = value["key"].as_str().filter(|key| tunnel::parse_key(key).is_ok());
    let code = value["code"].as_str().and_then(parse_code);
    match (key, code) {
        (Some(key), Some(code)) => Ok(State { key: key.to_owned(), code }),
        _ => Err(bad_state(path, "it isn't a claktory-device state file")),
    }
}

/// Why a state file can't be used, if it can't: it must be a regular file,
/// this user's, with no permission for its group or others.
fn check_private(meta: &std::fs::Metadata) -> Result<(), String> {
    if !meta.is_file() {
        return Err("it isn't a regular file".to_owned());
    }
    // SAFETY: geteuid has no preconditions and can't fail.
    if meta.uid() != unsafe { libc::geteuid() } {
        return Err("it belongs to another user".to_owned());
    }
    if meta.mode() & 0o077 != 0 {
        return Err(format!("others can read or write it (mode {:o}): chmod 600 it", meta.mode() & 0o777));
    }
    Ok(())
}

/// The four digits a waiting device shows, and the Claktory beside it
/// (PendingDevice.number), from both endpoint ids and the code's token.
fn pairing_number(backend: &str, device: &str, token: &str) -> String {
    let token = hex::encode(Sha256::digest(token.as_bytes()));
    let digest = Sha256::digest(format!("claktory pairing\n{backend}\n{device}\n{token}").as_bytes());
    let value = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
    format!("{:04}", value % 10_000)
}

/// What a message of the protocol says, as JSON, its fields named as the
/// proto file names them.
fn to_json(name: &str, bytes: &[u8]) -> Value {
    let options = SerializeOptions::new().skip_default_fields(false).use_proto_field_name(true).stringify_64_bit_integers(false);
    match DynamicMessage::decode(descriptor(name), bytes) {
        Ok(message) => message.serialize_with_options(serde_json::value::Serializer, &options).unwrap_or(Value::Null),
        Err(error) => json!({ "undecodable": error.to_string() }),
    }
}

/// The request `name` with `body`'s fields, as ClientMessage's wire bytes.
fn encode(name: &str, body: &Value, id: u64) -> Result<Vec<u8>, Failure> {
    let field = descriptor("ClientMessage")
        .fields()
        .find(|field| matches!(field.kind(), Kind::Message(message) if message.name() == name) && field.containing_oneof().is_some())
        .ok_or_else(|| usage(format!("This build's protocol has no {name}.")))?;
    let Kind::Message(message) = field.kind() else { return Err(usage(format!("This build's protocol has no {name}."))) };
    let request = DynamicMessage::deserialize(message, body.clone()).map_err(|error| usage(format!("{name} doesn't take that: {error}")))?;
    let mut envelope = DynamicMessage::new(descriptor("ClientMessage"));
    envelope.set_field_by_name("id", prost_reflect::Value::U64(id));
    envelope.set_field(&field, prost_reflect::Value::Message(request));
    Ok(envelope.encode_to_vec())
}

/// A connection to the Claktory through the tunnel, as the app's.
struct Connection {
    tunnel: Tunnel,
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next: u64,
}

impl Connection {
    async fn open(state: &State) -> Result<Connection, Failure> {
        let key = tunnel::parse_key(&state.key).map_err(|error| usage(error.to_string()))?;
        let code = &state.code;
        let backend = tunnel::backend_addr(&code.endpoint, &code.relays, &code.addresses).map_err(|error| usage(error.to_string()))?;
        let homes = tunnel::relay_urls(&code.relays);
        let lookup = tunnel::pairing_lookup(code.lookup.as_deref()).map_err(|error| usage(error.to_string()))?;
        let make: MakeEndpoint = Arc::new(move || {
            let (key, homes, lookup) = (key.clone(), homes.clone(), lookup.clone());
            Box::pin(async move { tunnel::device_endpoint(key, &homes, &lookup).await })
        });
        let tunnel = Tunnel::open_with(make, tunnel::REBUILD_AFTER, backend).await.map_err(unreachable)?;
        let url = format!("ws://127.0.0.1:{}{}", tunnel.port(), tunnel.path());
        let (socket, _) = tokio::time::timeout(WAIT, tokio_tungstenite::connect_async(url.as_str()))
            .await
            .map_err(|_| unreachable(format!("no answer in {} s", WAIT.as_secs())))?
            .map_err(|_| turned_away_or_unreachable(&tunnel.status()))?;
        Ok(Connection { tunnel, socket, next: 1 })
    }

    async fn send(&mut self, bytes: Vec<u8>) -> Result<(), Failure> {
        self.socket.send(Frame::Binary(bytes.into())).await.map_err(unreachable)
    }

    async fn hello(&mut self, state: &State, name: &str) -> Result<(), Failure> {
        let hello = v1::Hello {
            protocol_version: factory_protocol::PROTOCOL_VERSION,
            client_version: format!("claktory-device {}", env!("CARGO_PKG_VERSION")),
            token: state.code.token.clone(),
            device_name: name.to_owned(),
            platform: std::env::consts::OS.to_owned(),
            ..Default::default()
        };
        let id = self.next;
        self.next += 1;
        self.send(ClientMessage { id, body: Some(client_message::Body::Hello(hello)) }.encode_to_vec()).await
    }

    /// The next message, waiting up to `wait`.
    async fn receive(&mut self, wait: Duration) -> Result<ServerMessage, Failure> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let frame = match tokio::time::timeout_at(deadline, self.socket.next()).await {
                Err(_) => return Err(unreachable(format!("no answer in {} s", wait.as_secs()))),
                Ok(None) => return Err(unreachable("it closed the connection")),
                Ok(Some(Err(error))) => return Err(unreachable(error)),
                Ok(Some(Ok(frame))) => frame,
            };
            let Frame::Binary(bytes) = frame else { continue };
            if let Ok(message) = ServerMessage::decode(bytes) {
                return Ok(message);
            }
        }
    }

    /// Past Hello, as a paired device: its Welcome, then its Workspace.
    async fn welcomed(&mut self) -> Result<v1::Workspace, Failure> {
        let mut welcomed = false;
        loop {
            match self.receive(WAIT).await?.body {
                Some(Body::Welcome(_)) => welcomed = true,
                Some(Body::Workspace(workspace)) if welcomed => return Ok(*workspace),
                Some(Body::PairingPending(_)) => {
                    return Err(Failure::Refused(json!({ "message": "This device still waits to be allowed: run pair again with a new code." })));
                }
                Some(Body::Error(error)) => return Err(refused(&error)),
                _ => {}
            }
        }
    }

    /// Sends `name` with `body` and returns its answer's body.
    async fn request(&mut self, name: &str, body: &Value) -> Result<Value, Failure> {
        let id = self.next;
        self.next += 1;
        self.send(encode(name, body, id)?).await?;
        loop {
            let message = self.receive(WAIT).await?;
            if message.reply_to != id {
                continue;
            }
            if let Some(Body::Error(error)) = &message.body {
                return Err(refused(error));
            }
            return Ok(body_of(to_json("ServerMessage", &message.encode_to_vec())));
        }
    }

    async fn close(mut self) {
        let _ = self.socket.close(None).await;
        self.tunnel.close().await;
    }
}

/// Why the tunnel didn't connect: the Claktory turned this device away
/// (removed, or never allowed), or nothing answered.
fn turned_away_or_unreachable(status: &tunnel::Status) -> Failure {
    match status.failure {
        tunnel::Failure::Refused => Failure::Refused(json!({ "message": status.error })),
        _ => unreachable(&status.error),
    }
}

fn refused(error: &v1::Error) -> Failure {
    Failure::Refused(to_json("Error", &error.encode_to_vec()))
}

/// A ServerMessage's JSON without its envelope: only its body.
fn body_of(message: Value) -> Value {
    let envelope: Vec<String> =
        descriptor("ServerMessage").fields().filter(|field| field.containing_oneof().is_none()).map(|field| field.name().to_owned()).collect();
    match message {
        Value::Object(fields) => {
            Value::Object(fields.into_iter().filter(|(key, value)| !envelope.contains(key) && !value.is_null()).collect())
        }
        other => other,
    }
}

/// Pairs a new device: a key of its own, kept with the code, then Hello
/// with the code's token, and the wait for Allow.
async fn pair(path: &Path, name: &str) -> Result<Value, Failure> {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).map_err(|error| usage(format!("Couldn't read the code from stdin: {error}")))?;
    let code = parse_code(&text).ok_or_else(|| usage("stdin isn't a pairing code (factory://?t=…&e=…)"))?;
    let state = State { key: tunnel::generate_key(), code };
    let (device, backend) = tunnel::pairing_ids(&state.key, &state.code.endpoint).map_err(|error| usage(error.to_string()))?;
    write_state(path, &state)?;
    let mut connection = Connection::open(&state).await?;
    connection.hello(&state, name).await?;
    let answer = loop {
        match connection.receive(WAIT).await?.body {
            Some(Body::PairingPending(pending)) => {
                let number = pairing_number(&backend, &device, &state.code.token);
                let waiting = json!({ "waiting": { "device_id": pending.device_id, "number": number, "expires_ms": pending.expires_ms } });
                println!("{waiting}");
                let _ = std::io::stdout().flush();
                break wait_for_allow(&mut connection, pending.expires_ms).await;
            }
            Some(Body::Welcome(welcome)) => break Ok(json!({ "paired": { "device_id": welcome.device_id } })),
            Some(Body::Error(error)) => break Err(refused(&error)),
            _ => {}
        }
    };
    connection.close().await;
    answer
}

/// Waits for the person to allow this device, until its code expires
/// (`expires_ms`, ms since 1970; none: an hour).
async fn wait_for_allow(connection: &mut Connection, expires_ms: i64) -> Result<Value, Failure> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
    let left = if expires_ms > now { Duration::from_millis((expires_ms - now) as u64) } else { Duration::from_secs(3600) };
    let deadline = tokio::time::Instant::now() + left + Duration::from_secs(5);
    loop {
        let wait = deadline.saturating_duration_since(tokio::time::Instant::now());
        match connection.receive(wait).await {
            Ok(message) => match message.body {
                Some(Body::Welcome(welcome)) => return Ok(json!({ "paired": { "device_id": welcome.device_id } })),
                Some(Body::Error(error)) => return Err(refused(&error)),
                _ => {}
            },
            Err(Failure::Unreachable(_)) if wait.is_zero() => {
                return Err(Failure::Refused(json!({ "message": "No one allowed this device before its code expired." })));
            }
            Err(Failure::Unreachable(why)) => {
                return Err(Failure::Refused(json!({ "message": format!("The Claktory turned this device away ({why}).") })));
            }
            Err(other) => return Err(other),
        }
    }
}

async fn run(command: Command) -> Result<Value, Failure> {
    match command {
        Command::Pair { state, name } => pair(&state, &name).await,
        Command::Devices { state } => {
            let state = read_state(&state)?;
            let mut connection = Connection::open(&state).await?;
            connection.hello(&state, "").await?;
            let workspace = connection.welcomed().await;
            connection.close().await;
            let remote = workspace?.remote.unwrap_or_default();
            Ok(json!({ "remote": to_json("RemoteAccess", &remote.encode_to_vec()) }))
        }
        Command::Request { state, name, body } => {
            let state = read_state(&state)?;
            let mut connection = Connection::open(&state).await?;
            connection.hello(&state, "").await?;
            let answer = match connection.welcomed().await {
                Ok(_) => connection.request(&name, &body).await,
                Err(failure) => Err(failure),
            };
            connection.close().await;
            answer
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = match command(&args) {
        Ok(command) => command,
        Err(failure) => return failure.report(),
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => return unreachable(error).report(),
    };
    match runtime.block_on(run(command)) {
        Ok(answer) => {
            println!("{answer}");
            ExitCode::SUCCESS
        }
        Err(failure) => failure.report(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_requests_about_devices_are_sent() {
        let args = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
        assert!(matches!(
            command(&args("request --state s approve_device {\"device_id\":\"d\",\"number\":\"1234\"}")),
            Ok(Command::Request { ref name, .. }) if name == "ApproveDevice"
        ));
        for refused in ["request --state s SendMessage {}", "request --state s SetRemoteAccess {}", "request --state s Hello {}"] {
            assert!(matches!(command(&args(refused)), Err(Failure::Usage(_))), "{refused}");
        }
        assert!(matches!(command(&args("pair --state s factory://?t=x&e=y")), Err(Failure::Usage(_))), "the code comes on stdin only");
        assert!(matches!(command(&args("devices")), Err(Failure::Usage(_))), "a state file is needed");
    }

    #[test]
    fn every_allowed_request_is_in_the_protocol_and_goes_to_the_wire() {
        for name in REQUESTS {
            let bytes = encode(name, &json!({}), 3).expect(name);
            let message = ClientMessage::decode(bytes.as_slice()).expect("decoded");
            assert_eq!(message.id, 3);
        }
        let bytes = encode("ApproveDevice", &json!({"device_id": "d1", "number": "0042"}), 9).expect("encoded");
        let Some(client_message::Body::ApproveDevice(approve)) = ClientMessage::decode(bytes.as_slice()).expect("decoded").body else {
            panic!("not ApproveDevice")
        };
        assert_eq!((approve.device_id.as_str(), approve.number.as_str(), approve.from_terminal), ("d1", "0042", false));
        assert!(matches!(encode("ApproveDevice", &json!({"nonsense": 1}), 1), Err(Failure::Usage(_))));
    }

    #[test]
    fn a_pairing_code_is_read_with_its_relays_and_addresses() {
        let code = parse_code("factory://?t=abc&name=Mac%20mini&e=ff00&color=blue&r=https%3A%2F%2Frelay.claktory.com%2F&a=127.0.0.1%3A4000\n")
            .expect("a code");
        assert_eq!((code.token.as_str(), code.endpoint.as_str()), ("abc", "ff00"));
        assert_eq!(code.relays, ["https://relay.claktory.com/"]);
        assert_eq!(code.addresses, ["127.0.0.1:4000"]);
        assert!(parse_code("factory://?name=x&e=ff00").is_none(), "no token");
        assert!(parse_code("https://example.com/?t=abc&e=ff00").is_none());
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("claktory-device-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir.join("state.json")
    }

    fn state() -> State {
        State { key: tunnel::generate_key(), code: parse_code("factory://?t=abc&e=ff00").expect("a code") }
    }

    #[test]
    fn the_state_file_is_the_owners_alone() {
        use std::os::unix::fs::PermissionsExt as _;
        let path = temp("private");
        let kept = state();
        write_state(&path, &kept).expect("written");
        assert_eq!(std::fs::metadata(&path).expect("there").mode() & 0o777, 0o600);
        assert_eq!(read_state(&path).expect("read").key, kept.key);
        assert!(matches!(write_state(&path, &state()), Err(Failure::Usage(_))), "never replaced");
        assert_eq!(read_state(&path).expect("read").key, kept.key);
        for mode in [0o640, 0o604, 0o620] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).expect("chmod");
            assert!(matches!(read_state(&path), Err(Failure::Usage(_))), "{mode:o}");
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).expect("chmod");
        assert!(read_state(&path).is_ok());
        let link = path.with_file_name("link.json");
        std::os::unix::fs::symlink(&path, &link).expect("symlink");
        assert!(matches!(read_state(&link), Err(Failure::Usage(_))), "not through a link");
    }
}
