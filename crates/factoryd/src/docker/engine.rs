//! The person's Docker engine, as factoryd finds and talks to it: only at
//! the places engines are installed and nothing an agent can write (no
//! docker contexts, no folders searched), only a socket that is no link
//! and is the person's or root's, and only one that says it's Docker
//! Engine or podman, new enough for the checks (Docker 19.03.1, podman 4).

use std::path::{Path, PathBuf};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::Value;

/// How long factoryd waits for the engine's answer to one of its own
/// questions (an inspect, a ping).
const ASKING: Duration = Duration::from_secs(30);

/// The most factoryd reads of an answer to its own questions.
const ANSWER_MOST: usize = 16 << 20;

/// Which engine answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Docker,
    Podman,
}

/// An engine found and checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Engine {
    pub(crate) socket: PathBuf,
    pub(crate) kind: Kind,
    /// Whether it runs as the person rather than root on this computer.
    pub(crate) rootless: bool,
}

impl Engine {
    /// Whether an agent's folders may be bound into its containers: on a
    /// Mac every engine runs in a virtual machine, whose shared folders
    /// keep the person as the owner of what's made in them; on Linux only
    /// an engine that runs as the person.
    pub(crate) fn binds(&self) -> bool {
        cfg!(target_os = "macos") || self.rootless
    }
}

/// The places to look, first to last: `DOCKER_HOST` as factoryd started
/// with it (a socket), then where Docker Desktop, OrbStack, Colima,
/// Rancher Desktop, a system Docker, rootless Docker and podman keep theirs.
pub(crate) fn places(user: &Path, temp: Option<&Path>) -> Vec<PathBuf> {
    let mut places = Vec::new();
    if let Some(host) = started_with() {
        places.push(host);
    }
    for inside in [".docker/run/docker.sock", ".orbstack/run/docker.sock", ".colima/default/docker.sock", ".rd/docker.sock"] {
        places.push(user.join(inside));
    }
    #[cfg(target_os = "linux")]
    {
        // SAFETY: getuid only reads this process's id.
        let uid = unsafe { libc::getuid() };
        places.push(PathBuf::from(format!("/run/user/{uid}/docker.sock")));
        places.push(PathBuf::from(format!("/run/user/{uid}/podman/podman.sock")));
    }
    places.push(PathBuf::from("/var/run/docker.sock"));
    places.push(PathBuf::from("/run/podman/podman.sock"));
    if let Some(temp) = temp {
        places.push(temp.join("podman/podman-machine-default-api.sock"));
    }
    places
}

/// `DOCKER_HOST`'s socket as factoryd's environment had it when it
/// started: the person's, since nothing an agent runs sets factoryd's.
fn started_with() -> Option<PathBuf> {
    static STARTED: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    STARTED
        .get_or_init(|| {
            let host = std::env::var("DOCKER_HOST").ok()?;
            host.strip_prefix("unix://").filter(|path| path.starts_with('/')).map(PathBuf::from)
        })
        .clone()
}

/// The first of `places` that is an engine (`check`), or why none is.
pub(crate) async fn find(places: &[PathBuf]) -> Result<Engine, String> {
    let mut why = None;
    for place in places {
        match check(place).await {
            Ok(engine) => return Ok(engine),
            Err(Found::Nothing) => {}
            Err(Found::Refused(reason)) => why = why.or(Some(reason)),
        }
    }
    Err(why.unwrap_or_else(|| "Claktory can't find Docker, OrbStack, Colima or podman running on this computer.".to_owned()))
}

enum Found {
    /// Nothing that could be an engine is there.
    Nothing,
    /// Something is, and why it isn't used.
    Refused(String),
}

/// Whether `place` is an engine factoryd may use.
async fn check(place: &Path) -> Result<Engine, Found> {
    use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
    let Ok(meta) = std::fs::symlink_metadata(place) else { return Err(Found::Nothing) };
    if !meta.file_type().is_socket() {
        return Err(Found::Nothing);
    }
    // SAFETY: getuid only reads this process's id.
    let me = unsafe { libc::getuid() };
    if meta.uid() != me && meta.uid() != 0 {
        return Err(Found::Refused(format!("Claktory won't use {}: it isn't yours or the system's.", place.display())));
    }
    let not_an_engine = || Found::Refused(format!("{} doesn't answer as Docker or podman does.", place.display()));
    let (status, headers, body) = ask_raw(place, Method::GET, "/_ping", None).await.map_err(|_| Found::Nothing)?;
    if status != StatusCode::OK || body.as_ref() != b"OK" || !headers.contains_key("api-version") {
        return Err(not_an_engine());
    }
    let version = json(place, "/version").await.map_err(|_| not_an_engine())?;
    let components = version["Components"].as_array().cloned().unwrap_or_default();
    let named = |name: &str| components.iter().find(|component| component["Name"] == name);
    let kind = if named("Podman Engine").is_some() {
        Kind::Podman
    } else if named("Engine").is_some() {
        Kind::Docker
    } else {
        return Err(not_an_engine());
    };
    let api = version["ApiVersion"].as_str().and_then(|api| api.strip_prefix("1.")).and_then(|minor| minor.parse::<u32>().ok());
    let podman_major = named("Podman Engine")
        .and_then(|component| component["Version"].as_str())
        .and_then(|version| version.split('.').next())
        .and_then(|major| major.parse::<u32>().ok());
    // 19.03.0 copies through a link a container swaps in (CVE-2018-15664).
    let docker_old = kind == Kind::Docker && named("Engine").and_then(|engine| engine["Version"].as_str()).and_then(release).is_none_or(|version| version < (19, 3, 1));
    let old = api.is_none_or(|api| api < super::rules::OLDEST_API) || (kind == Kind::Podman && podman_major.is_none_or(|major| major < 4)) || docker_old;
    if old {
        return Err(Found::Refused("Claktory needs Docker 19.03.1 or podman 4 or later for agents.".to_owned()));
    }
    let info = json(place, "/info").await.unwrap_or(Value::Null);
    let rootless_said = info["SecurityOptions"].as_array().is_some_and(|options| options.iter().any(|option| option.as_str() == Some("name=rootless")));
    let rootless = match kind {
        Kind::Docker => rootless_said,
        Kind::Podman => {
            rootless_said || json(place, "/v4.0.0/libpod/info").await.is_ok_and(|info| info["host"]["security"]["rootless"] == true)
        }
    };
    Ok(Engine { socket: place.to_path_buf(), kind, rootless })
}

/// A connection to the engine at `socket`, for one request.
pub(crate) async fn connect<B>(socket: &Path) -> Result<hyper::client::conn::http1::SendRequest<B>, String>
where
    B: hyper::body::Body + Send + 'static,
    B::Data: Send,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let stream = tokio::net::UnixStream::connect(socket).await.map_err(|error| format!("Docker can't be reached: {error}"))?;
    let (sender, connection) =
        hyper::client::conn::http1::handshake(TokioIo::new(stream)).await.map_err(|error| format!("Docker can't be reached: {error}"))?;
    tokio::spawn(async move {
        let _ = connection.with_upgrades().await;
    });
    Ok(sender)
}

/// factoryd's own question to the engine: its status, headers and whole
/// answer.
pub(crate) async fn ask_raw(
    socket: &Path,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> Result<(StatusCode, hyper::HeaderMap, Bytes), String> {
    tokio::time::timeout(ASKING, async {
        let mut sender = connect::<Full<Bytes>>(socket).await?;
        let mut request = Request::builder().method(method).uri(path).header("Host", "docker");
        let bytes = match body {
            Some(body) => {
                request = request.header("Content-Type", "application/json");
                Bytes::from(body.to_string())
            }
            None => Bytes::new(),
        };
        let request = request.body(Full::new(bytes)).map_err(|error| error.to_string())?;
        let response = sender.send_request(request).await.map_err(|error| format!("Docker didn't answer: {error}"))?;
        let (parts, body) = response.into_parts();
        let body = Limited::new(body, ANSWER_MOST).collect().await.map_err(|error| format!("Docker's answer didn't arrive: {error}"))?;
        Ok((parts.status, parts.headers, body.to_bytes()))
    })
    .await
    .map_err(|_| "Docker didn't answer in time.".to_owned())?
}

/// A GET whose answer is JSON; Err for any other status.
pub(crate) async fn json(socket: &Path, path: &str) -> Result<Value, Answer> {
    let (status, _, body) = ask_raw(socket, Method::GET, path, None).await.map_err(Answer::Failed)?;
    if status == StatusCode::NOT_FOUND {
        return Err(Answer::Missing);
    }
    if !status.is_success() {
        return Err(Answer::Failed(format!("Docker answered {status}")));
    }
    serde_json::from_slice(&body).map_err(|error| Answer::Failed(format!("Docker's answer doesn't read: {error}")))
}

/// Why `json` has no answer.
#[derive(Debug)]
pub(crate) enum Answer {
    /// The engine has no such thing.
    Missing,
    /// It failed or couldn't be reached.
    Failed(String),
}

/// `text` as it goes in a path: an id or a name, which never needs
/// escaping, or an image's name with its slashes kept.
pub(crate) fn in_path(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>().replace("%2F", "/").replace("%3A", ":").replace("%40", "@")
}

/// "24.0.7", "19.03.1-ce" or "20.10.24+dfsg1" as its three numbers.
fn release(version: &str) -> Option<(u32, u32, u32)> {
    let mut parts = version.split('.').map(|part| part.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u32>().ok());
    Some((parts.next()??, parts.next()??, parts.next().flatten().unwrap_or(0)))
}
