//! A Docker engine for tests: an HTTP server on a Unix socket that keeps
//! containers, volumes, networks, images and execs in memory, answers
//! as Docker does where the proxy asks (ping, version, info, inspects,
//! lists by label), and records every request it gets, so a test can say
//! what reached the engine, not only what the agent was told.

use std::collections::HashMap;
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};

/// A request the engine got.
#[derive(Clone, Debug)]
pub struct Recorded {
    pub method: String,
    /// The path, its version prefix included.
    pub path: String,
    pub query: String,
    pub body: Bytes,
    pub headers: Vec<(String, String)>,
}

impl Recorded {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }
}

/// What the engine says it is.
#[derive(Clone, Debug)]
pub struct Identity {
    pub podman: bool,
    pub version: String,
    pub api: String,
    pub rootless: bool,
}

impl Default for Identity {
    fn default() -> Self {
        Identity { podman: false, version: "27.3.1".to_owned(), api: "1.47".to_owned(), rootless: false }
    }
}

#[derive(Default)]
struct State {
    identity: Identity,
    requests: Vec<Recorded>,
    containers: Vec<Value>,
    volumes: Vec<Value>,
    networks: Vec<Value>,
    images: Vec<Value>,
    execs: Vec<Value>,
    next: u64,
}

impl State {
    fn id(&mut self) -> String {
        self.next += 1;
        format!("{:064x}", self.next.wrapping_mul(0x9e37_79b9_7f4a_7c15))
    }
}

/// The engine: serving until dropped.
pub struct FakeEngine {
    pub socket: PathBuf,
    state: Arc<Mutex<State>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeEngine {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeEngine {
    /// Serves at `socket`, as `identity` says.
    pub fn start(socket: &Path, identity: Identity) -> FakeEngine {
        let _ = std::fs::remove_file(socket);
        let listener = std::os::unix::net::UnixListener::bind(socket).expect("the fake engine's socket");
        listener.set_nonblocking(true).expect("non-blocking");
        let mut state = State { identity, ..State::default() };
        let bridge = state.id();
        state.networks.push(json!({"Name": "bridge", "Id": bridge, "Driver": "bridge", "Labels": {}, "Options": {"com.docker.network.bridge.default_bridge": "true"}}));
        let state = Arc::new(Mutex::new(state));
        let serving = state.clone();
        let task = tokio::spawn(async move {
            let listener = tokio::net::UnixListener::from_std(listener).expect("a tokio listener");
            loop {
                let Ok((stream, _)) = listener.accept().await else { continue };
                let state = serving.clone();
                tokio::spawn(async move {
                    let service = hyper::service::service_fn(move |request| answer(state.clone(), request));
                    let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(stream), service).with_upgrades().await;
                });
            }
        });
        FakeEngine { socket: socket.to_path_buf(), state, task }
    }

    /// Every request so far, but for the proxy's own pings and identity
    /// questions.
    pub fn requests(&self) -> Vec<Recorded> {
        self.state.lock().expect("state").requests.clone()
    }

    /// The requests that would change something.
    pub fn changes(&self) -> Vec<Recorded> {
        self.requests().into_iter().filter(|request| request.method != "GET" && request.method != "HEAD").collect()
    }

    /// Adds an image: its names and its own labels.
    pub fn add_image(&self, tags: &[&str], labels: Value) -> String {
        let mut state = self.state.lock().expect("state");
        let id = format!("sha256:{}", state.id());
        state.images.push(json!({"Id": id, "RepoTags": tags, "Config": {"Labels": labels}}));
        id
    }

    /// Adds a container of `agent`'s (None: no label), running or not.
    pub fn add_container(&self, name: &str, agent: Option<&str>, running: bool) -> String {
        let mut state = self.state.lock().expect("state");
        let id = state.id();
        let labels = agent.map_or(json!({}), |agent| json!({"claktory.agent": agent}));
        state.containers.push(json!({"Id": id, "Name": format!("/{name}"), "Names": [format!("/{name}")], "Config": {"Labels": labels}, "Labels": labels, "State": {"Running": running}}));
        id
    }

    /// Adds a volume of `agent`'s (None: no label).
    pub fn add_volume(&self, name: &str, agent: Option<&str>) {
        let labels = agent.map_or(json!({}), |agent| json!({"claktory.agent": agent}));
        self.state.lock().expect("state").volumes.push(json!({"Name": name, "Labels": labels}));
    }

    /// Adds a network of `agent`'s (None: no label).
    pub fn add_network(&self, name: &str, agent: Option<&str>) -> String {
        let mut state = self.state.lock().expect("state");
        let id = state.id();
        let labels = agent.map_or(json!({}), |agent| json!({"claktory.agent": agent}));
        state.networks.push(json!({"Name": name, "Id": id, "Driver": "bridge", "Labels": labels}));
        id
    }

    /// The containers it holds now.
    pub fn containers(&self) -> Vec<Value> {
        self.state.lock().expect("state").containers.clone()
    }
}

fn reply(status: StatusCode, body: Value) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::from(body.to_string())));
    *response.status_mut() = status;
    response.headers_mut().insert("content-type", "application/json".parse().expect("a header"));
    response.headers_mut().insert("api-version", "1.47".parse().expect("a header"));
    response
}

fn missing(what: &str) -> Response<Full<Bytes>> {
    reply(StatusCode::NOT_FOUND, json!({"message": format!("No such {what}")}))
}

/// The object in `list` named `name`: by full id, id prefix or name.
fn find<'a>(list: &'a mut [Value], name: &str, key: &str) -> Option<&'a mut Value> {
    let name = name.strip_prefix('/').unwrap_or(name);
    list.iter_mut().find(|item| {
        let id = item[key].as_str().unwrap_or("");
        let own = item["Name"].as_str().unwrap_or("");
        id == name || (name.len() >= 4 && id.starts_with(name)) || own.trim_start_matches('/') == name
    })
}

fn labelled(item: &Value, labels: &Value, filters: &str) -> bool {
    let Ok(filters) = serde_json::from_str::<Value>(filters) else { return true };
    let wanted: Vec<String> = match &filters["label"] {
        Value::Array(list) => list.iter().filter_map(|item| item.as_str().map(str::to_owned)).collect(),
        Value::Object(map) => map.keys().cloned().collect(),
        _ => Vec::new(),
    };
    let _ = item;
    wanted.iter().all(|label| match label.split_once('=') {
        Some((key, value)) => labels[key].as_str() == Some(value),
        None => !labels[label.as_str()].is_null(),
    })
}

async fn answer(state: Arc<Mutex<State>>, mut request: Request<Incoming>) -> Result<Response<Full<Bytes>>, Infallible> {
    let upgrade = request.headers().contains_key("upgrade").then(|| hyper::upgrade::on(&mut request));
    let (parts, body) = request.into_parts();
    let body = body.collect().await.map(|body| body.to_bytes()).unwrap_or_default();
    let full_path = parts.uri.path().to_owned();
    let path = match full_path.strip_prefix("/v1.") {
        Some(rest) => format!("/{}", rest.split_once('/').map_or("", |(_, rest)| rest)),
        None => full_path.clone(),
    };
    let query = parts.uri.query().unwrap_or("").to_owned();
    let pairs: HashMap<String, String> = url::form_urlencoded::parse(query.as_bytes()).into_owned().collect();
    let method = parts.method.as_str().to_owned();
    let mut state = state.lock().expect("state");
    let identity = state.identity.clone();
    let asked = matches!(path.as_str(), "/_ping" | "/version" | "/info" | "/v4.0.0/libpod/info");
    if !asked {
        state.requests.push(Recorded {
            method: method.clone(),
            path: full_path.clone(),
            query: query.clone(),
            body: body.clone(),
            headers: parts.headers.iter().map(|(name, value)| (name.to_string(), value.to_str().unwrap_or("").to_owned())).collect(),
        });
    }
    let json_body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let parts_list: Vec<&str> = path.split('/').skip(1).collect();
    let response = match (method.as_str(), parts_list.as_slice()) {
        (_, ["_ping"]) => {
            let mut response = Response::new(Full::new(Bytes::from_static(b"OK")));
            response.headers_mut().insert("api-version", identity.api.parse().expect("a header"));
            response
        }
        ("GET", ["version"]) => {
            let name = if identity.podman { "Podman Engine" } else { "Engine" };
            reply(StatusCode::OK, json!({"ApiVersion": identity.api, "Version": identity.version, "Components": [{"Name": name, "Version": identity.version}]}))
        }
        ("GET", ["info"]) => {
            let options: Vec<&str> = if identity.rootless { vec!["name=seccomp,profile=default", "name=rootless"] } else { vec!["name=seccomp,profile=default"] };
            reply(StatusCode::OK, json!({"SecurityOptions": options, "Containers": state.containers.len()}))
        }
        ("GET", ["v4.0.0", "libpod", "info"]) if identity.podman => reply(StatusCode::OK, json!({"host": {"security": {"rootless": identity.rootless}}})),
        ("POST", ["containers", "create"]) => {
            let id = state.id();
            let name = pairs.get("name").cloned().unwrap_or_else(|| format!("random_{}", &id[..6]));
            let labels = json_body["Labels"].clone();
            state.containers.push(json!({"Id": id, "Name": format!("/{name}"), "Names": [format!("/{name}")], "Config": {"Labels": labels, "Image": json_body["Image"]}, "Labels": labels, "HostConfig": json_body["HostConfig"], "State": {"Running": false}}));
            reply(StatusCode::CREATED, json!({"Id": id, "Warnings": []}))
        }
        ("GET", ["containers", "json"]) => {
            let filters = pairs.get("filters").cloned().unwrap_or_default();
            let list: Vec<Value> = state.containers.iter().filter(|item| labelled(item, &item["Labels"], &filters)).cloned().collect();
            reply(StatusCode::OK, Value::Array(list))
        }
        ("GET", ["containers", id, "json"]) => match find(&mut state.containers, id, "Id") {
            Some(container) => reply(StatusCode::OK, container.clone()),
            None => missing("container"),
        },
        ("POST", ["containers", id, verb @ ("start" | "stop" | "restart" | "kill")]) => match find(&mut state.containers, id, "Id") {
            Some(container) => {
                container["State"]["Running"] = Value::Bool(matches!(*verb, "start" | "restart"));
                reply(StatusCode::NO_CONTENT, Value::Null)
            }
            None => missing("container"),
        },
        ("DELETE", ["containers", id]) => {
            let found = find(&mut state.containers, id, "Id").map(|container| container["Id"].clone());
            match found {
                Some(found) => {
                    state.containers.retain(|container| container["Id"] != found);
                    reply(StatusCode::NO_CONTENT, Value::Null)
                }
                None => missing("container"),
            }
        }
        ("POST", ["containers", id, "exec"]) => match find(&mut state.containers, id, "Id").map(|container| container["Id"].clone()) {
            Some(container) => {
                let exec = state.id();
                state.execs.push(json!({"ID": exec, "ContainerID": container, "Name": exec}));
                reply(StatusCode::CREATED, json!({"Id": exec}))
            }
            None => missing("container"),
        },
        ("GET", ["exec", id, "json"]) => match find(&mut state.execs, id, "ID") {
            Some(exec) => reply(StatusCode::OK, exec.clone()),
            None => missing("exec instance"),
        },
        ("POST", ["exec", _, "start"] | ["containers", _, "attach"]) if upgrade.is_some() => {
            drop(state);
            if let Some(upgrade) = upgrade {
                tokio::spawn(async move {
                    // Echoes what the client sends: a process's stdin to its stdout.
                    if let Ok(stream) = upgrade.await {
                        let (mut reading, mut writing) = tokio::io::split(TokioIo::new(stream));
                        let _ = tokio::io::copy(&mut reading, &mut writing).await;
                    }
                });
            }
            let mut response = Response::new(Full::new(Bytes::new()));
            *response.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
            response.headers_mut().insert("connection", "Upgrade".parse().expect("a header"));
            response.headers_mut().insert("upgrade", "tcp".parse().expect("a header"));
            return Ok(response);
        }
        ("POST", ["volumes", "create"]) => {
            let name = json_body["Name"].as_str().map(str::to_owned).unwrap_or_else(|| state.id());
            let volume = json!({"Name": name, "Labels": json_body["Labels"], "Driver": "local"});
            state.volumes.push(volume.clone());
            reply(StatusCode::CREATED, volume)
        }
        ("GET", ["volumes"]) => {
            let filters = pairs.get("filters").cloned().unwrap_or_default();
            let list: Vec<Value> = state.volumes.iter().filter(|item| labelled(item, &item["Labels"], &filters)).cloned().collect();
            reply(StatusCode::OK, json!({"Volumes": list, "Warnings": []}))
        }
        ("GET", ["volumes", name]) => match find(&mut state.volumes, name, "Name") {
            Some(volume) => reply(StatusCode::OK, volume.clone()),
            None => missing("volume"),
        },
        ("DELETE", ["volumes", name]) => {
            let name = (*name).to_owned();
            state.volumes.retain(|volume| volume["Name"] != name.as_str());
            reply(StatusCode::NO_CONTENT, Value::Null)
        }
        ("POST", ["networks", "create"]) => {
            let id = state.id();
            state.networks.push(json!({"Name": json_body["Name"], "Id": id, "Driver": "bridge", "Labels": json_body["Labels"]}));
            reply(StatusCode::CREATED, json!({"Id": id}))
        }
        ("GET", ["networks"]) => {
            let filters = pairs.get("filters").cloned().unwrap_or_default();
            let list: Vec<Value> = state.networks.iter().filter(|item| labelled(item, &item["Labels"], &filters)).cloned().collect();
            reply(StatusCode::OK, Value::Array(list))
        }
        ("GET", ["networks", id]) => match find(&mut state.networks, id, "Id") {
            Some(network) => reply(StatusCode::OK, network.clone()),
            None => missing("network"),
        },
        ("GET", ["images", name @ .., "json"]) => {
            let name = name.join("/");
            let found = state.images.iter().find(|image| {
                image["Id"] == name.as_str() || image["RepoTags"].as_array().is_some_and(|tags| tags.iter().any(|tag| tag == name.as_str() || tag.as_str() == Some(&format!("{name}:latest"))))
            });
            match found {
                Some(image) => reply(StatusCode::OK, image.clone()),
                None => missing("image"),
            }
        }
        _ => reply(StatusCode::OK, json!({})),
    };
    Ok(response)
}
