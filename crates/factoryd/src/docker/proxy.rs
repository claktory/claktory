//! One agent's Docker: an HTTP server on the agent's socket that checks
//! each request (`super::rules`), asks the engine what only it knows
//! (whose a container, volume, network or exec is), and forwards it,
//! rewritten to name what it checked by full id, over a connection of its
//! own. Answers stream back as they come; a stream both ways (attach,
//! exec start) is passed on unread once its request was checked.

use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;

use bytes::Bytes;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::header::{self, HeaderValue};
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::engine::{self, Answer, Engine};
use super::rules::{self, Endpoint, Names, Reach, Refused};

pub(crate) type Body = BoxBody<Bytes, Box<dyn std::error::Error + Send + Sync>>;

/// What one agent's proxy knows: who it serves and how to reach the engine.
pub(crate) struct Agent {
    pub(crate) names: Names,
    /// The agent's own folders, real paths.
    pub(crate) folders: Vec<PathBuf>,
    pub(crate) engines: Arc<super::Engines>,
    /// Where an image archive is kept while its names are read
    /// (`super::load`): in factoryd's own folder.
    pub(crate) spool: PathBuf,
    pub(crate) record: Arc<dyn Fn(Done) + Send + Sync>,
}

/// A request that changed something, or was refused: what the agent's
/// Docker did, for its records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Done {
    pub(crate) agent: String,
    pub(crate) call: String,
    /// Why it was refused; None when it went to the engine.
    pub(crate) refused: Option<String>,
}

/// Serves `listener` until `cancel`.
pub(crate) async fn serve(listener: tokio::net::UnixListener, agent: Arc<Agent>, cancel: CancellationToken) {
    loop {
        let accepted = tokio::select! {
            () = cancel.cancelled() => return,
            accepted = listener.accept() => accepted,
        };
        let Ok((socket, _)) = accepted else { continue };
        let (agent, cancel) = (agent.clone(), cancel.clone());
        tokio::spawn(async move {
            let service = {
                let agent = agent.clone();
                hyper::service::service_fn(move |request| handle(agent.clone(), request))
            };
            let connection = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(socket), service).with_upgrades();
            tokio::select! {
                () = cancel.cancelled() => {}
                _ = connection => {}
            }
        });
    }
}

async fn handle(agent: Arc<Agent>, request: Request<Incoming>) -> Result<Response<Body>, Infallible> {
    let call = format!("{} {}", request.method(), request.uri().path());
    let changes = request.method() != Method::GET && request.method() != Method::HEAD;
    let answer = match checked(&agent, request).await {
        Ok(response) => {
            if changes {
                (agent.record)(Done { agent: agent.names.agent().to_owned(), call, refused: None });
            }
            response
        }
        Err(refused) => {
            (agent.record)(Done { agent: agent.names.agent().to_owned(), call, refused: Some(refused.message().to_owned()) });
            refusal(&refused)
        }
    };
    Ok(answer)
}

/// The engine's error answer, as the CLI prints it.
fn refusal(refused: &Refused) -> Response<Body> {
    let status = match refused {
        Refused::Forbidden(_) => StatusCode::FORBIDDEN,
        Refused::NotFound(_) => StatusCode::NOT_FOUND,
    };
    let mut response = Response::new(full(Bytes::from(json!({"message": refused.message()}).to_string())));
    *response.status_mut() = status;
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    response
}

fn full(bytes: Bytes) -> Body {
    Full::new(bytes).map_err(|never| match never {}).boxed()
}

fn streamed(body: Incoming) -> Body {
    body.map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>).boxed()
}

fn unreachable_engine(why: String) -> Refused {
    Refused::Forbidden(why)
}

/// What the request becomes once checked: its path and query, and a body
/// rewritten or passed on.
struct Forward {
    path: String,
    query: Vec<(String, String)>,
    body: Option<Value>,
    /// The engine's answer is read whole and changed before it goes back.
    answer: Rewrite,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rewrite {
    None,
    SystemDf,
    Networks,
    Events,
}

async fn checked(agent: &Arc<Agent>, mut request: Request<Incoming>) -> Result<Response<Body>, Refused> {
    let method = request.method().as_str().to_owned();
    let call = rules::route(&method, request.uri().path())?;
    // A stream both ways is asked for as an upgrade, which is taken before
    // the request comes apart.
    let upgrade = (call.endpoint.hijacks() && request.headers().contains_key(header::UPGRADE)).then(|| hyper::upgrade::on(&mut request));
    let (parts, incoming) = request.into_parts();
    let mut request = Parts { head: parts, body: Some(incoming), upgrade };
    let engine = agent.engines.current().await.map_err(unreachable_engine)?;
    let names = &agent.names;
    let prefix = call.version.map(|version| format!("/v1.{version}")).unwrap_or_default();
    let multi: &[&str] = match &call.endpoint {
        Endpoint::Build => &["t", "cachefrom"],
        Endpoint::Commit => &["changes"],
        Endpoint::ImageRead => &["names"],
        _ => &[],
    };
    let mut query = rules::query(request.head.uri.query(), multi)?;
    let socket = engine.socket.clone();
    let own = |kind: Kind, id: String| own(socket.clone(), names.clone(), kind, id);
    let path = request.head.uri.path().to_owned();
    let mut forward = Forward { path: path.clone(), query: Vec::new(), body: None, answer: Rewrite::None };
    match call.endpoint.clone() {
        Endpoint::Ping | Endpoint::Version | Endpoint::Info | Endpoint::Auth | Endpoint::ImageRead => {}
        Endpoint::SystemDf => forward.answer = Rewrite::SystemDf,
        Endpoint::Events => {
            rules::own_filters(&mut query, names)?;
            forward.answer = Rewrite::Events;
        }
        Endpoint::ContainerList | Endpoint::VolumeList => rules::own_filters(&mut query, names)?,
        Endpoint::NetworkList => {
            rules::own_filters(&mut query, names)?;
            forward.answer = Rewrite::Networks;
        }
        Endpoint::ContainerCreate => {
            if let Some(name) = rules::get(&query, "name").filter(|name| !name.is_empty()) {
                rules::container_named(name, names)?;
            }
            let mut body = json_body(&mut request).await?;
            let reach = Reach { names: names.clone(), folders: agent.folders.clone(), binds: engine.binds() };
            let needs = rules::create(&mut body, &reach)?;
            resolve_needs(&engine, names, &needs, &mut body).await?;
            forward.body = Some(body);
        }
        Endpoint::Container(id) => {
            let found = own(Kind::Container, id).await?;
            forward.path = path_with(&prefix, "containers", &found.id, request.head.uri.path());
        }
        Endpoint::ContainerArchivePut(id) => {
            let found = own(Kind::Container, id).await?;
            if found.inspect["State"]["Running"] == true {
                return Err(Refused::Forbidden(
                    "Claktory doesn't let agents' commands copy into a running container: stop it first, then copy.".to_owned(),
                ));
            }
            forward.path = path_with(&prefix, "containers", &found.id, request.head.uri.path());
        }
        Endpoint::ContainerStart(id) => {
            let found = own(Kind::Container, id).await?;
            let body = raw_body(&mut request).await?;
            if !body.iter().all(u8::is_ascii_whitespace) && body.as_ref() != b"{}" && body.as_ref() != b"null" {
                return Err(Refused::Forbidden(
                    "Claktory doesn't let agents' commands start a container with settings: give them when it's created.".to_owned(),
                ));
            }
            forward.path = path_with(&prefix, "containers", &found.id, request.head.uri.path());
            forward.body = Some(Value::Null);
        }
        Endpoint::ContainerRename(id) => {
            rules::container_named(rules::get(&query, "name").unwrap_or(""), names)?;
            let found = own(Kind::Container, id).await?;
            forward.path = path_with(&prefix, "containers", &found.id, request.head.uri.path());
        }
        Endpoint::ContainerUpdate(id) => {
            let found = own(Kind::Container, id).await?;
            let body = json_body(&mut request).await?;
            rules::update(&body)?;
            forward.path = path_with(&prefix, "containers", &found.id, request.head.uri.path());
            forward.body = Some(body);
        }
        Endpoint::ContainerExec(id) => {
            let found = own(Kind::Container, id).await?;
            let body = json_body(&mut request).await?;
            rules::exec(&body)?;
            forward.path = path_with(&prefix, "containers", &found.id, request.head.uri.path());
            forward.body = Some(body);
        }
        Endpoint::ContainerAttach(id) => {
            if request.upgrade.is_none() {
                return Err(needs_upgrade());
            }
            let found = own(Kind::Container, id).await?;
            forward.path = path_with(&prefix, "containers", &found.id, request.head.uri.path());
        }
        Endpoint::ExecStart(id) | Endpoint::ExecResize(id) | Endpoint::ExecInspect(id) => {
            let exec = own(Kind::Exec, id).await?;
            if matches!(call.endpoint, Endpoint::ExecStart(_)) {
                let body = json_body(&mut request).await?;
                rules::exec_start(&body)?;
                if request.upgrade.is_none() && body["Detach"] != true {
                    return Err(needs_upgrade());
                }
                forward.body = Some(body);
            }
            forward.path = path_with(&prefix, "exec", &exec.id, request.head.uri.path());
        }
        Endpoint::Commit => {
            let mut body = optional_json_body(&mut request).await?;
            let container = rules::commit(&query, &mut body, names)?;
            let found = own(Kind::Container, container).await?;
            query.retain(|(key, _)| key != "container");
            query.push(("container".to_owned(), found.id));
            forward.body = Some(body);
        }
        Endpoint::ImageCreate => {
            rules::image_create(&query, names)?;
            no_engine_login(&mut request);
        }
        Endpoint::ImageLoad => {
            let body = request.body.take().ok_or_else(|| Refused::Forbidden("The image didn't arrive.".to_owned()))?;
            return super::load::forward(&engine, names, &agent.spool, request.head, body, &query).await;
        }
        Endpoint::ImageTag(_) => rules::tag(&query, names)?,
        Endpoint::ImagePush(name) => {
            rules::image_named(&name, names)?;
            no_engine_login(&mut request);
        }
        Endpoint::ImageDelete(name) => {
            image_removable(&engine, names, &name).await?;
        }
        Endpoint::Build => {
            let needs = rules::build(&mut query, names)?;
            for network in &needs.networks {
                let found = own_network(&engine, names, network).await?;
                query.retain(|(key, _)| key != "networkmode");
                query.push(("networkmode".to_owned(), found));
            }
        }
        Endpoint::NetworkCreate => {
            let mut body = json_body(&mut request).await?;
            rules::network_create(&mut body, names)?;
            forward.body = Some(body);
        }
        Endpoint::NetworkInspect(id) => {
            let found = own_or_default_network(&engine, names, &id).await?;
            forward.path = path_with(&prefix, "networks", &found, request.head.uri.path());
        }
        Endpoint::NetworkConnect(id) => {
            let found = own(Kind::Network, id).await?;
            let mut body = json_body(&mut request).await?;
            let container = rules::connect(&body)?;
            let member = own(Kind::Container, container).await?;
            body["Container"] = Value::String(member.id);
            forward.path = path_with(&prefix, "networks", &found.id, request.head.uri.path());
            forward.body = Some(body);
        }
        Endpoint::NetworkDelete(id) => {
            let found = own(Kind::Network, id).await?;
            forward.path = path_with(&prefix, "networks", &found.id, request.head.uri.path());
        }
        Endpoint::VolumeCreate => {
            let mut body = json_body(&mut request).await?;
            rules::volume_create(&mut body, names)?;
            forward.body = Some(body);
        }
        Endpoint::VolumeInspect(name) | Endpoint::VolumeDelete(name) => {
            let found = own(Kind::Volume, name).await?;
            forward.path = path_with(&prefix, "volumes", &found.id, request.head.uri.path());
        }
    }
    forward.query = query;
    send(&engine, names, request, forward).await
}

/// The request as it's checked: its head, its body until it's read, and
/// the stream both ways it asked for.
struct Parts {
    head: hyper::http::request::Parts,
    body: Option<Incoming>,
    upgrade: Option<hyper::upgrade::OnUpgrade>,
}

fn needs_upgrade() -> Refused {
    Refused::Forbidden("Claktory needs this Docker client to ask for the container's stream as an upgrade: update the client.".to_owned())
}

/// `request`'s path with the id it named replaced by `id`: the first
/// segment after `kind`.
fn path_with(prefix: &str, kind: &str, id: &str, path: &str) -> String {
    let rest = path.strip_prefix(prefix).unwrap_or(path);
    let after = rest.strip_prefix(&format!("/{kind}/")).unwrap_or(rest);
    let tail = after.split_once('/').map(|(_, tail)| format!("/{tail}")).unwrap_or_default();
    format!("{prefix}/{kind}/{}{tail}", engine::in_path(id))
}

/// A pull or push without the client's own login gets an empty one, so
/// an engine that would otherwise use a login of the person's (podman's
/// auth file, a signed-in Docker Desktop) uses none.
fn no_engine_login(request: &mut Parts) {
    if !request.head.headers.contains_key("x-registry-auth") {
        request.head.headers.insert("x-registry-auth", HeaderValue::from_static("e30="));
    }
}

async fn raw_body(request: &mut Parts) -> Result<Bytes, Refused> {
    let Some(body) = request.body.take() else { return Ok(Bytes::new()) };
    Limited::new(body, rules::BODY_MOST)
        .collect()
        .await
        .map(|collected| collected.to_bytes())
        .map_err(|_| Refused::Forbidden(format!("Claktory doesn't let agents' commands send settings over {} bytes.", rules::BODY_MOST)))
}

async fn json_body(request: &mut Parts) -> Result<Value, Refused> {
    let bytes = raw_body(request).await?;
    serde_json::from_slice(&bytes).map_err(|_| Refused::Forbidden("Claktory couldn't read the settings this command sent as JSON.".to_owned()))
}

async fn optional_json_body(request: &mut Parts) -> Result<Value, Refused> {
    let bytes = raw_body(request).await?;
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&bytes).map_err(|_| Refused::Forbidden("Claktory couldn't read the settings this command sent as JSON.".to_owned()))
}

/// What an agent's request names, by kind, for `own`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Container,
    Volume,
    Network,
    Exec,
}

pub(crate) struct Found {
    pub(crate) id: String,
    pub(crate) inspect: Value,
}

fn not_found(kind: Kind, name: &str) -> Refused {
    let what = match kind {
        Kind::Container => "container",
        Kind::Volume => "volume",
        Kind::Network => "network",
        Kind::Exec => "exec instance",
    };
    Refused::NotFound(format!("No such {what} of this agent's: {name}"))
}

/// The agent's own `kind` named `name`, by its full id; the same answer
/// for another's as for none.
pub(crate) async fn own(socket: PathBuf, names: Names, kind: Kind, name: String) -> Result<Found, Refused> {
    if name.is_empty() {
        return Err(not_found(kind, &name));
    }
    let path = match kind {
        Kind::Container => format!("/containers/{}/json", engine::in_path(&name)),
        Kind::Volume => format!("/volumes/{}", engine::in_path(&name)),
        Kind::Network => format!("/networks/{}", engine::in_path(&name)),
        Kind::Exec => format!("/exec/{}/json", engine::in_path(&name)),
    };
    let inspect = match engine::json(&socket, &path).await {
        Ok(inspect) => inspect,
        Err(Answer::Missing) => return Err(not_found(kind, &name)),
        Err(Answer::Failed(why)) => return Err(Refused::Forbidden(why)),
    };
    if kind == Kind::Exec {
        let container = inspect["ContainerID"].as_str().unwrap_or("").to_owned();
        Box::pin(own(socket, names, Kind::Container, container)).await.map_err(|_| not_found(kind, &name))?;
        let id = inspect["ID"].as_str().unwrap_or(&name).to_owned();
        return Ok(Found { id, inspect });
    }
    let labels = match kind {
        Kind::Container => &inspect["Config"]["Labels"],
        _ => &inspect["Labels"],
    };
    if labels[rules::LABEL].as_str() != Some(names.agent()) {
        return Err(not_found(kind, &name));
    }
    let id = match kind {
        Kind::Volume => inspect["Name"].as_str(),
        _ => inspect["Id"].as_str(),
    };
    let id = id.ok_or_else(|| not_found(kind, &name))?.to_owned();
    Ok(Found { id, inspect })
}

async fn own_network(engine: &Engine, names: &Names, name: &str) -> Result<String, Refused> {
    Ok(own(engine.socket.clone(), names.clone(), Kind::Network, name.to_owned()).await?.id)
}

/// An agent's network, or the engine's default bridge, which every
/// container may join.
async fn own_or_default_network(engine: &Engine, names: &Names, name: &str) -> Result<String, Refused> {
    match own_network(engine, names, name).await {
        Ok(id) => Ok(id),
        Err(refused) => match engine::json(&engine.socket, &format!("/networks/{}", engine::in_path(name))).await {
            Ok(network) if network["Name"] == "bridge" && network["Options"]["com.docker.network.bridge.default_bridge"] == "true" => {
                Ok(network["Id"].as_str().unwrap_or(name).to_owned())
            }
            Ok(network) if network["Name"] == "podman" && network["Driver"] == "bridge" => Ok(network["Id"].as_str().unwrap_or(name).to_owned()),
            _ => Err(refused),
        },
    }
}

/// Checks what a create names that only the engine can say is the agent's,
/// and points the body at each by full id: its image (whose own labels
/// mayn't be the runtime's), its networks and the containers it takes
/// volumes from or links to.
async fn resolve_needs(engine: &Engine, names: &Names, needs: &rules::Needs, body: &mut Value) -> Result<(), Refused> {
    // The engine mounts them later, by path, outside containment: each is
    // kept from being renamed while the agent's commands run, and one
    // swapped for a link before is refused here too.
    if let Some(swapped) = needs.folders.iter().find(|folder| !still_itself(folder)) {
        return Err(Refused::Forbidden(format!(
            "Claktory doesn't let agents' commands bind \"{}\": it isn't the agent's folder itself any more.",
            swapped.display()
        )));
    }
    for volume in &needs.volumes {
        own(engine.socket.clone(), names.clone(), Kind::Volume, volume.clone()).await?;
    }
    for linked in &needs.containers {
        let id = own(engine.socket.clone(), names.clone(), Kind::Container, linked.name.clone()).await?.id;
        match body["HostConfig"].get_mut(linked.key).and_then(|list| list.get_mut(linked.index)) {
            Some(entry) => *entry = Value::String(linked.to(&id)),
            None => return Err(Refused::Forbidden(format!("Claktory couldn't read {}.", linked.key))),
        }
    }
    for network in &needs.networks {
        let id = own_network(engine, names, network).await?;
        let host = &mut body["HostConfig"];
        if host["NetworkMode"].as_str() == Some(network.as_str()) {
            host["NetworkMode"] = Value::String(id.clone());
        }
        if let Some(endpoints) = body["NetworkingConfig"]["EndpointsConfig"].as_object_mut()
            && let Some(settings) = endpoints.remove(network)
        {
            endpoints.insert(id, settings);
        }
    }
    if let Some(image) = &needs.image {
        match engine::json(&engine.socket, &format!("/images/{}/json", engine::in_path(image))).await {
            Ok(inspect) => {
                if let Some(refused) = rules::image_labels_refused(inspect["Config"]["Labels"].as_object()) {
                    return Err(refused);
                }
                if let Some(id) = inspect["Id"].as_str() {
                    body["Image"] = Value::String(id.to_owned());
                }
            }
            // Never forwarded by name: one made by then wasn't checked.
            Err(Answer::Missing) => return Err(Refused::NotFound(format!("No such image: {image}"))),
            Err(Answer::Failed(why)) => return Err(Refused::Forbidden(why)),
        }
    }
    Ok(())
}

/// A folder that's a folder, not a link, at its real path.
fn still_itself(folder: &std::path::Path) -> bool {
    std::fs::symlink_metadata(folder).is_ok_and(|meta| meta.is_dir()) && std::fs::canonicalize(folder).is_ok_and(|real| real == folder)
}

/// DELETE /images/{name}: a name of the agent's, or an image whose every
/// name is the agent's (or, unnamed, that it built).
async fn image_removable(engine: &Engine, names: &Names, name: &str) -> Result<(), Refused> {
    if names.image(name) {
        return Ok(());
    }
    let refused = || rules::image_named(name, names).err().unwrap_or_else(|| Refused::NotFound(format!("No such image: {name}")));
    let inspect = match engine::json(&engine.socket, &format!("/images/{}/json", engine::in_path(name))).await {
        Ok(inspect) => inspect,
        Err(_) => return Err(refused()),
    };
    let tags: Vec<&str> = inspect["RepoTags"].as_array().map(|tags| tags.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let theirs = if tags.is_empty() {
        inspect["Config"]["Labels"][rules::LABEL].as_str() == Some(names.agent())
    } else {
        tags.iter().all(|tag| names.image(tag))
    };
    if theirs { Ok(()) } else { Err(refused()) }
}

/// Sends the checked request to the engine and its answer back.
async fn send(engine: &Engine, names: &Names, request: Parts, forward: Forward) -> Result<Response<Body>, Refused> {
    let Parts { head: parts, body: incoming, upgrade: client } = request;
    let query = rules::query_text(&forward.query);
    let uri = if query.is_empty() { forward.path.clone() } else { format!("{}?{query}", forward.path) };
    let mut outgoing = Request::builder().method(parts.method.clone()).uri(uri);
    for (name, value) in &parts.headers {
        if forward.body.is_some() && (name == header::CONTENT_LENGTH || name == header::TRANSFER_ENCODING) {
            continue;
        }
        outgoing = outgoing.header(name, value);
    }
    let body = match forward.body {
        Some(Value::Null) => full(Bytes::new()),
        Some(body) => {
            let bytes = Bytes::from(body.to_string());
            outgoing = outgoing.header(header::CONTENT_LENGTH, bytes.len()).header(header::CONTENT_TYPE, "application/json");
            full(bytes)
        }
        None => incoming.map_or_else(|| full(Bytes::new()), streamed),
    };
    let outgoing = outgoing.body(body).map_err(|error| Refused::Forbidden(error.to_string()))?;
    let mut sender = engine::connect::<Body>(&engine.socket).await.map_err(Refused::Forbidden)?;
    let mut response = sender.send_request(outgoing).await.map_err(|error| Refused::Forbidden(format!("Docker didn't answer: {error}")))?;
    if response.status() == StatusCode::SWITCHING_PROTOCOLS
        && let Some(client) = client
    {
        let engine_side = hyper::upgrade::on(&mut response);
        tokio::spawn(async move {
            let (Ok(client), Ok(engine_side)) = tokio::join!(client, engine_side) else { return };
            let (mut client, mut engine_side) = (TokioIo::new(client), TokioIo::new(engine_side));
            let _ = tokio::io::copy_bidirectional(&mut client, &mut engine_side).await;
        });
        return Ok(response.map(|_| full(Bytes::new())));
    }
    match forward.answer {
        Rewrite::None => Ok(response.map(streamed)),
        Rewrite::Events => Ok(response.map(|body| super::answers::events(body, names.agent().to_owned()))),
        Rewrite::SystemDf | Rewrite::Networks => {
            let (mut parts, body) = response.into_parts();
            let bytes = Limited::new(body, 64 << 20).collect().await.map_err(|_| Refused::Forbidden("Docker's answer didn't arrive.".to_owned()))?.to_bytes();
            let bytes = if parts.status.is_success() {
                match forward.answer {
                    Rewrite::SystemDf => super::answers::system_df(&bytes, names),
                    _ => super::answers::networks(engine, &bytes).await,
                }
            } else {
                bytes
            };
            parts.headers.remove(header::CONTENT_LENGTH);
            parts.headers.remove(header::TRANSFER_ENCODING);
            parts.headers.insert(header::CONTENT_LENGTH, HeaderValue::from(bytes.len()));
            Ok(Response::from_parts(parts, full(bytes)))
        }
    }
}
