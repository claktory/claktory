//! What an agent's commands may ask of Docker, checked before anything
//! reaches the engine: which calls, which names, which labels, and the
//! settings of what they create. Pure: what needs the engine's answer
//! (whose an object is, an image's own labels) is returned as `Needs`, and
//! the proxy (`super::proxy`) asks.
//!
//! Bodies are checked as parsed JSON and forwarded as written again from
//! that parse, never as sent: the engine's Go decoder matches keys without
//! regard to case and keeps the last of a repeated one, so a body is
//! forwarded only in the form that was checked, and every level is an
//! allowlist of exact keys.

use std::path::PathBuf;

use serde_json::{Map, Value};

/// The label on everything an agent's commands make, with its id.
pub(crate) const LABEL: &str = "claktory.agent";

/// The oldest API version a request may name: Docker 19.03's. Older ones
/// bring back what the checks don't model (HostConfig in `/start`'s body
/// before 1.24, its fields at the top of create before 1.18).
pub(crate) const OLDEST_API: u32 = 40;

/// The most a JSON body may hold, read whole before it's checked.
pub(crate) const BODY_MOST: usize = 1 << 20;

/// Why a request is turned away, as the agent's command shows it ("Error
/// response from daemon: …").
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// Claktory doesn't allow it: 403.
    Forbidden(String),
    /// Not one of the agent's, or there's no such thing: 404, the same
    /// either way, so other agents' names don't show.
    NotFound(String),
}

impl Refused {
    pub(crate) fn message(&self) -> &str {
        match self {
            Refused::Forbidden(message) | Refused::NotFound(message) => message,
        }
    }
}

fn forbidden(what: &str, why: &str) -> Refused {
    Refused::Forbidden(format!("Claktory doesn't let agents' commands {what}: {why}."))
}

fn setting(key: &str) -> Refused {
    forbidden(&format!("set {key}"), "it reaches outside the container")
}

/// The agent's own names: containers, volumes and networks start with
/// `claktory-<id>_` (ids are `[a-z0-9-]`, so `_` ends the id, and agent
/// `ab` can't take names of agent `ab-c`); images live under
/// `claktory-<id>/`, on any registry.
#[derive(Clone, Debug)]
pub(crate) struct Names {
    agent: String,
}

impl Names {
    pub(crate) fn new(agent: &str) -> Self {
        Names { agent: agent.to_owned() }
    }

    pub(crate) fn agent(&self) -> &str {
        &self.agent
    }

    /// The prefix of its containers', volumes' and networks' names.
    pub(crate) fn prefix(&self) -> String {
        format!("claktory-{}_", self.agent)
    }

    pub(crate) fn object(&self, name: &str) -> bool {
        let name = name.strip_prefix('/').unwrap_or(name);
        name.strip_prefix(&self.prefix()).is_some_and(|rest| !rest.is_empty())
    }

    /// An image reference (`[registry/]path[:tag][@digest]`) whose path
    /// starts `claktory-<id>/`.
    pub(crate) fn image(&self, reference: &str) -> bool {
        let path = without_registry(reference);
        path.strip_prefix(&format!("claktory-{}/", self.agent)).is_some_and(|rest| !rest.is_empty())
    }

    fn refuse_object(&self, what: &str, name: &str) -> Refused {
        forbidden(&format!("name {what} \"{name}\""), &format!("agents' names start with \"{}\"", self.prefix()))
    }

    fn refuse_image(&self, name: &str) -> Refused {
        forbidden(
            &format!("name an image \"{name}\""),
            &format!("an agent's images are named claktory-{}/…, so it never changes an image anyone else runs", self.agent),
        )
    }
}

/// `reference` without its registry: the first part when it names a host
/// (has a `.` or `:`, or is `localhost`), as Docker reads it.
fn without_registry(reference: &str) -> &str {
    match reference.split_once('/') {
        Some((first, rest)) if first.contains('.') || first.contains(':') || first == "localhost" => rest,
        _ => reference,
    }
}

/// What a request is, by its method and path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Endpoint {
    Ping,
    Version,
    Info,
    SystemDf,
    Events,
    Auth,
    ContainerCreate,
    ContainerList,
    /// A call on one container that changes nothing outside it.
    Container(String),
    ContainerArchivePut(String),
    ContainerStart(String),
    ContainerRename(String),
    ContainerUpdate(String),
    ContainerExec(String),
    /// Attach: a stream once checked.
    ContainerAttach(String),
    ExecStart(String),
    ExecResize(String),
    ExecInspect(String),
    Commit,
    /// Pull (`fromImage`) or import (`fromSrc`).
    ImageCreate,
    ImageLoad,
    ImageTag(String),
    ImagePush(String),
    ImageDelete(String),
    /// Listing, inspecting, saving or searching images.
    ImageRead,
    Build,
    NetworkCreate,
    NetworkList,
    NetworkInspect(String),
    NetworkConnect(String),
    NetworkDelete(String),
    VolumeCreate,
    VolumeList,
    VolumeInspect(String),
    VolumeDelete(String),
}

impl Endpoint {
    /// Whether its answer may be a stream both ways (attach, exec start).
    pub(crate) fn hijacks(&self) -> bool {
        matches!(self, Endpoint::ContainerAttach(_) | Endpoint::ExecStart(_))
    }
}

/// A request's endpoint and the API version its path names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Call {
    pub(crate) version: Option<u32>,
    pub(crate) endpoint: Endpoint,
}

/// Which call `method` on `path` is, or why it's refused: only the paths
/// below, after an optional `/v1.NN` of 1.40 or later, exactly. Every
/// other path, podman's own `/libpod/` API included, is refused.
pub(crate) fn route(method: &str, path: &str) -> Result<Call, Refused> {
    let refuse = || forbidden(&format!("call {method} {path}"), "it isn't one of the calls agents may make");
    if path.contains(['%', '\\']) || path.split('/').skip(1).any(|part| part.is_empty() || part == "." || part == "..") {
        return Err(refuse());
    }
    let (version, rest) = match path.strip_prefix("/v1.") {
        Some(versioned) => {
            let (number, rest) = versioned.split_once('/').ok_or_else(refuse)?;
            let number: u32 = number.parse().map_err(|_| refuse())?;
            if number < OLDEST_API {
                return Err(forbidden(
                    &format!("use API version 1.{number}"),
                    &format!("it's older than 1.{OLDEST_API}, Docker 19.03's"),
                ));
            }
            (Some(number), format!("/{rest}"))
        }
        None => (None, path.to_owned()),
    };
    let endpoint = endpoint(method, &rest).ok_or_else(refuse)?;
    Ok(Call { version, endpoint })
}

fn endpoint(method: &str, path: &str) -> Option<Endpoint> {
    use Endpoint as E;
    let parts: Vec<&str> = path.split('/').skip(1).collect();
    let id = |at: usize| parts.get(at).map(|part| (*part).to_owned());
    Some(match (method, parts.as_slice()) {
        ("GET" | "HEAD", ["_ping"]) => E::Ping,
        ("GET", ["version"]) => E::Version,
        ("GET", ["info"]) => E::Info,
        ("GET", ["system", "df"]) => E::SystemDf,
        ("GET", ["events"]) => E::Events,
        ("POST", ["auth"]) => E::Auth,
        ("POST", ["containers", "create"]) => E::ContainerCreate,
        ("GET", ["containers", "json"]) => E::ContainerList,
        ("GET", ["containers", _, "json" | "top" | "stats" | "logs" | "changes" | "export"])
        | ("GET" | "HEAD", ["containers", _, "archive"])
        | ("POST", ["containers", _, "stop" | "restart" | "kill" | "pause" | "unpause" | "wait" | "resize"])
        | ("DELETE", ["containers", _]) => E::Container(id(1)?),
        ("PUT", ["containers", _, "archive"]) => E::ContainerArchivePut(id(1)?),
        ("POST", ["containers", _, "start"]) => E::ContainerStart(id(1)?),
        ("POST", ["containers", _, "rename"]) => E::ContainerRename(id(1)?),
        ("POST", ["containers", _, "update"]) => E::ContainerUpdate(id(1)?),
        ("POST", ["containers", _, "exec"]) => E::ContainerExec(id(1)?),
        ("POST", ["containers", _, "attach"]) => E::ContainerAttach(id(1)?),
        ("POST", ["exec", _, "start"]) => E::ExecStart(id(1)?),
        ("POST", ["exec", _, "resize"]) => E::ExecResize(id(1)?),
        ("GET", ["exec", _, "json"]) => E::ExecInspect(id(1)?),
        ("POST", ["commit"]) => E::Commit,
        ("POST", ["images", "create"]) => E::ImageCreate,
        ("POST", ["images", "load"]) => E::ImageLoad,
        ("GET", ["images", "json" | "search" | "get"]) => E::ImageRead,
        ("POST", ["build"]) => E::Build,
        ("POST", ["networks", "create"]) => E::NetworkCreate,
        ("GET", ["networks"]) => E::NetworkList,
        ("GET", ["networks", _]) => E::NetworkInspect(id(1)?),
        ("POST", ["networks", _, "connect" | "disconnect"]) => E::NetworkConnect(id(1)?),
        ("DELETE", ["networks", _]) => E::NetworkDelete(id(1)?),
        ("POST", ["volumes", "create"]) => E::VolumeCreate,
        ("GET", ["volumes"]) => E::VolumeList,
        ("GET", ["volumes", _]) => E::VolumeInspect(id(1)?),
        ("DELETE", ["volumes", _]) => E::VolumeDelete(id(1)?),
        ("DELETE", ["images", ..]) => return image_delete(method, path),
        // An image's name may hold slashes: /images/{name}/{verb}.
        (_, ["images", name @ .., verb]) if !name.is_empty() => {
            let name = name.join("/");
            match (method, *verb) {
                ("GET", "json" | "history" | "get") => E::ImageRead,
                ("POST", "tag") => E::ImageTag(name),
                ("POST", "push") => E::ImagePush(name),
                _ => return None,
            }
        }
        _ => return None,
    })
}

/// DELETE /images/{name}, whose name may hold slashes.
fn image_delete(method: &str, path: &str) -> Option<Endpoint> {
    let name = path.strip_prefix("/images/")?;
    (method == "DELETE" && !name.is_empty()).then(|| Endpoint::ImageDelete(name.to_owned()))
}

/// A query's pairs, decoded, in order. A key given twice is refused, since
/// which one the engine reads isn't the checker's to guess, but for those
/// that are lists (`multi`).
pub(crate) fn query(text: Option<&str>, multi: &[&str]) -> Result<Vec<(String, String)>, Refused> {
    let pairs: Vec<(String, String)> =
        url::form_urlencoded::parse(text.unwrap_or("").as_bytes()).map(|(key, value)| (key.into_owned(), value.into_owned())).collect();
    for (at, (key, _)) in pairs.iter().enumerate() {
        if !multi.contains(&key.as_str()) && pairs[..at].iter().any(|(earlier, _)| earlier == key) {
            return Err(forbidden(&format!("give \"{key}\" twice"), "a call takes each setting once"));
        }
    }
    Ok(pairs)
}

/// `pairs` as a query again.
pub(crate) fn query_text(pairs: &[(String, String)]) -> String {
    let mut text = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        text.append_pair(key, value);
    }
    text.finish()
}

pub(crate) fn get<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs.iter().find(|(name, _)| name == key).map(|(_, value)| value.as_str())
}

/// Only the keys in `allowed` from `pairs`.
fn query_only(pairs: &[(String, String)], allowed: &[&str], what: &str) -> Result<(), Refused> {
    match pairs.iter().find(|(key, _)| !allowed.contains(&key.as_str())) {
        Some((key, _)) => Err(forbidden(&format!("{what} with \"{key}\""), "it isn't a setting agents may use")),
        None => Ok(()),
    }
}

/// The list query `filters` (JSON: `{"label": ["…"], …}`) narrowed to the
/// agent's objects: its label filter is added to any it gave, which the
/// engine ANDs. The old form (`{"label": {"x": true}}`) is read too.
pub(crate) fn own_filters(pairs: &mut Vec<(String, String)>, names: &Names) -> Result<(), Refused> {
    let own = format!("{LABEL}={}", names.agent());
    let mut filters: Map<String, Value> = match get(pairs, "filters") {
        Some(text) if !text.is_empty() => match serde_json::from_str(text) {
            Ok(Value::Object(map)) => map,
            _ => return Err(forbidden("give filters that aren't a JSON object", "they couldn't be read")),
        },
        _ => Map::new(),
    };
    let label = filters.entry("label").or_insert_with(|| Value::Array(Vec::new()));
    match label {
        Value::Array(list) => list.push(Value::String(own)),
        Value::Object(map) => {
            map.insert(own, Value::Bool(true));
        }
        _ => return Err(forbidden("give a label filter that isn't a list", "it couldn't be read")),
    }
    pairs.retain(|(key, _)| key != "filters");
    pairs.push(("filters".to_owned(), Value::Object(filters).to_string()));
    Ok(())
}

/// Whether `value` is its type's zero: what the engine reads as unset.
fn zero(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(on) => !on,
        Value::Number(number) => number.as_f64() == Some(0.0),
        Value::String(text) => text.is_empty(),
        Value::Array(list) => list.is_empty(),
        Value::Object(map) => map.is_empty(),
    }
}

/// `value` as an object, or none for null; anything else is refused.
fn object<'a>(value: &'a mut Value, what: &str) -> Result<Option<&'a mut Map<String, Value>>, Refused> {
    match value {
        Value::Null => Ok(None),
        Value::Object(map) => Ok(Some(map)),
        _ => Err(forbidden(&format!("give {what} that isn't an object"), "it couldn't be read")),
    }
}

fn strings<'a>(value: &'a Value, what: &str) -> Result<Vec<&'a str>, Refused> {
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(list) => list
            .iter()
            .map(|item| item.as_str().ok_or_else(|| forbidden(&format!("give {what} that isn't text"), "it couldn't be read")))
            .collect(),
        _ => Err(forbidden(&format!("give {what} that isn't a list"), "it couldn't be read")),
    }
}

/// Refuses any key of `map` not in `allowed`.
fn only(map: &Map<String, Value>, allowed: &[&str], within: &str) -> Result<(), Refused> {
    match map.keys().find(|key| !allowed.contains(&key.as_str())) {
        Some(key) => Err(forbidden(&format!("set {within}{key}"), "it isn't a setting agents may use")),
        None => Ok(()),
    }
}

/// Labels an agent sets: Compose's own and an image's descriptive ones;
/// `claktory.agent` is the proxy's to add, and nothing a runtime reads
/// (`run.oci.*`, `io.podman.*`, `io.containers.*`) gets through.
fn labels(value: &mut Value, names: &Names, add: bool) -> Result<(), Refused> {
    if value.is_null() && add {
        *value = Value::Object(Map::new());
    }
    let Some(map) = object(value, "labels")? else { return Ok(()) };
    if let Some(key) =
        map.keys().find(|key| !(key.starts_with("com.docker.compose.") || key.starts_with("org.opencontainers.image.")))
    {
        return Err(forbidden(&format!("set the label \"{key}\""), "agents' labels are Compose's and an image's descriptions"));
    }
    if map.values().any(|value| !value.is_string()) {
        return Err(forbidden("give a label that isn't text", "it couldn't be read"));
    }
    if add {
        map.insert(LABEL.to_owned(), Value::String(names.agent().to_owned()));
    }
    Ok(())
}

/// Labels a pulled or built image may not carry into a container, since
/// the runtime reads them.
pub(crate) fn image_labels_refused(labels: Option<&Map<String, Value>>) -> Option<Refused> {
    let key = labels?.keys().find(|key| ["run.oci.", "io.podman.", "io.containers."].iter().any(|prefix| key.starts_with(prefix)))?;
    Some(forbidden(&format!("run an image labelled \"{key}\""), "the container runtime reads that label"))
}

/// What the agent's settings let its containers reach.
#[derive(Clone, Debug)]
pub(crate) struct Reach {
    pub(crate) names: Names,
    /// The agent's own folders, real paths: the only ones a container may
    /// have bound in, each whole.
    pub(crate) folders: Vec<PathBuf>,
    /// Whether folders may be bound at all: not on an engine that runs as
    /// root on this computer (Linux), where a container's root would be
    /// root in the folder too and could leave a program that runs as root,
    /// or a device, for the person's own commands.
    pub(crate) binds: bool,
}

/// A container a create takes volumes from (`VolumesFrom`) or links to
/// (`Links`): the `index`th entry under `key`, naming `name`, with what
/// follows it (the mode, the alias). The engine finds a container by id
/// prefix too, so it's forwarded as the full id of the agent's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Linked {
    pub(crate) key: &'static str,
    pub(crate) index: usize,
    pub(crate) name: String,
    pub(crate) rest: String,
}

impl Linked {
    pub(crate) fn to(&self, id: &str) -> String {
        if self.rest.is_empty() { id.to_owned() } else { format!("{id}:{}", self.rest) }
    }
}

/// What a create (or connect) names that only the engine can say is the
/// agent's: checked by the proxy before it forwards.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Needs {
    pub(crate) volumes: Vec<String>,
    pub(crate) networks: Vec<String>,
    pub(crate) containers: Vec<Linked>,
    /// The agent's folders bound in, as written.
    pub(crate) folders: Vec<PathBuf>,
    pub(crate) image: Option<String>,
}

const CREATE_KEYS: &[&str] = &[
    "Hostname",
    "Domainname",
    "User",
    "AttachStdin",
    "AttachStdout",
    "AttachStderr",
    "ExposedPorts",
    "Tty",
    "OpenStdin",
    "StdinOnce",
    "Env",
    "Cmd",
    "Healthcheck",
    "ArgsEscaped",
    "Image",
    "Volumes",
    "WorkingDir",
    "Entrypoint",
    "NetworkDisabled",
    "MacAddress",
    "OnBuild",
    "Labels",
    "StopSignal",
    "StopTimeout",
    "Shell",
    "HostConfig",
    "NetworkingConfig",
];

/// HostConfig's keys an agent sets freely: limits and the container's own
/// business.
const HOST_FREE: &[&str] = &[
    "CpuShares",
    "Memory",
    "MemoryReservation",
    "MemorySwap",
    "MemorySwappiness",
    "NanoCpus",
    "CpuPeriod",
    "CpuQuota",
    "CpusetCpus",
    "CpusetMems",
    "BlkioWeight",
    "PidsLimit",
    "Ulimits",
    "AutoRemove",
    "Init",
    "ReadonlyRootfs",
    "ShmSize",
    "Tmpfs",
    "Dns",
    "DnsOptions",
    "DnsSearch",
    "ExtraHosts",
    "GroupAdd",
    "ConsoleSize",
    "CapDrop",
];

/// HostConfig's keys checked below.
const HOST_CHECKED: &[&str] = &[
    "Binds",
    "Mounts",
    "VolumesFrom",
    "Links",
    "PortBindings",
    "PublishAllPorts",
    "NetworkMode",
    "LogConfig",
    "SecurityOpt",
    "CgroupnsMode",
    "Isolation",
    "OomScoreAdj",
    "RestartPolicy",
    "MaskedPaths",
    "ReadonlyPaths",
];

/// HostConfig's keys taken only at their zero: each reaches the computer
/// (privileges, devices, the host's namespaces, the runtime).
const HOST_ZERO: &[&str] = &[
    "Privileged",
    "CapAdd",
    "Capabilities",
    "Devices",
    "DeviceRequests",
    "DeviceCgroupRules",
    "PidMode",
    "IpcMode",
    "UTSMode",
    "UsernsMode",
    "Sysctls",
    "CgroupParent",
    "StorageOpt",
    "VolumeDriver",
    "OomKillDisable",
    "BlkioWeightDevice",
    "BlkioDeviceReadBps",
    "BlkioDeviceWriteBps",
    "BlkioDeviceReadIOps",
    "BlkioDeviceWriteIOps",
    "KernelMemory",
    "KernelMemoryTCP",
    "CpuRealtimePeriod",
    "CpuRealtimeRuntime",
    "CpuCount",
    "CpuPercent",
    "IOMaximumIOps",
    "IOMaximumBandwidth",
    "Runtime",
    "Annotations",
    "ContainerIDFile",
];

/// POST /containers/create's body: checked, with the label added and every
/// port bound on this computer alone. What only the engine can say is the
/// agent's comes back as `Needs`.
pub(crate) fn create(body: &mut Value, reach: &Reach) -> Result<Needs, Refused> {
    let Some(top) = object(body, "a container")? else { return Err(forbidden("create a container with no settings", "it needs an image")) };
    only(top, CREATE_KEYS, "")?;
    labels(top.entry("Labels").or_insert(Value::Null), &reach.names, true)?;
    let mut needs = Needs { image: top.get("Image").and_then(Value::as_str).map(str::to_owned), ..Needs::default() };
    if let Some(host) = object(top.entry("HostConfig").or_insert(Value::Null), "HostConfig")? {
        host_config(host, reach, &mut needs)?;
    }
    if let Some(networking) = object(top.entry("NetworkingConfig").or_insert(Value::Null), "NetworkingConfig")? {
        only(networking, &["EndpointsConfig"], "NetworkingConfig.")?;
        if let Some(endpoints) = object(networking.entry("EndpointsConfig").or_insert(Value::Null), "EndpointsConfig")? {
            for (network, settings) in endpoints.iter_mut() {
                endpoint_settings(settings)?;
                network_named(network, &mut needs);
            }
        }
    }
    Ok(needs)
}

/// A network a container joins: the default ones are anyone's, any other
/// must be the agent's.
fn network_named(network: &str, needs: &mut Needs) {
    if !matches!(network, "bridge" | "default" | "none" | "") {
        needs.networks.push(network.to_owned());
    }
}

fn endpoint_settings(settings: &mut Value) -> Result<(), Refused> {
    let Some(settings) = object(settings, "a network's settings")? else { return Ok(()) };
    only(
        settings,
        &["IPAMConfig", "Links", "Aliases", "MacAddress", "NetworkID", "EndpointID", "Gateway", "IPAddress", "IPPrefixLen", "IPv6Gateway", "GlobalIPv6Address", "GlobalIPv6PrefixLen", "DNSNames"],
        "a network's ",
    )?;
    if settings.get("Links").is_some_and(|links| !zero(links)) {
        return Err(setting("a network's Links"));
    }
    // The engine fills these in itself; given, one could pick the network
    // joined in place of the key that names it.
    for key in ["NetworkID", "EndpointID", "Gateway", "IPAddress", "IPPrefixLen", "IPv6Gateway", "GlobalIPv6Address", "GlobalIPv6PrefixLen"] {
        if settings.get(key).is_some_and(|value| !zero(value)) {
            return Err(setting(&format!("a network's {key}")));
        }
    }
    Ok(())
}

fn host_config(host: &mut Map<String, Value>, reach: &Reach, needs: &mut Needs) -> Result<(), Refused> {
    if let Some(key) = host.keys().find(|key| !HOST_FREE.contains(&key.as_str()) && !HOST_CHECKED.contains(&key.as_str()) && !HOST_ZERO.contains(&key.as_str())) {
        return Err(forbidden(&format!("set HostConfig.{key}"), "it isn't a setting agents may use"));
    }
    if let Some(key) = HOST_ZERO.iter().find(|key| host.get(**key).is_some_and(|value| !zero(value))) {
        return Err(setting(key));
    }
    // Given at all, even empty, they replace the engine's own list, so
    // they can only take away what the container is kept from.
    if let Some(key) = ["MaskedPaths", "ReadonlyPaths"].iter().find(|key| host.get(**key).is_some_and(|value| !value.is_null())) {
        return Err(setting(key));
    }
    if host.get("PublishAllPorts").is_some_and(|value| !zero(value)) {
        return Err(forbidden("publish every port", "name the ports to publish instead, which Claktory binds on this computer alone"));
    }
    for bind in strings(host.get("Binds").unwrap_or(&Value::Null), "Binds")? {
        bound(bind, reach, needs)?;
    }
    if let Some(Value::Array(mounts)) = host.get_mut("Mounts") {
        for mount in mounts {
            mounted(mount, reach, needs)?;
        }
    } else if host.get("Mounts").is_some_and(|value| !value.is_null()) {
        return Err(forbidden("give Mounts that isn't a list", "it couldn't be read"));
    }
    for (index, from) in strings(host.get("VolumesFrom").unwrap_or(&Value::Null), "VolumesFrom")?.into_iter().enumerate() {
        let (name, mode) = from.split_once(':').unwrap_or((from, ""));
        if !matches!(mode, "" | "ro" | "rw") {
            return Err(setting(&format!("VolumesFrom \"{from}\"")));
        }
        needs.containers.push(Linked { key: "VolumesFrom", index, name: name.to_owned(), rest: mode.to_owned() });
    }
    for (index, link) in strings(host.get("Links").unwrap_or(&Value::Null), "Links")?.into_iter().enumerate() {
        let (name, alias) = link.split_once(':').unwrap_or((link, link));
        let name = name.strip_prefix('/').unwrap_or(name);
        let alias = alias.strip_prefix('/').unwrap_or(alias);
        needs.containers.push(Linked { key: "Links", index, name: name.to_owned(), rest: alias.to_owned() });
    }
    ports(host)?;
    match host.get("NetworkMode").map(|mode| mode.as_str().ok_or_else(|| setting("NetworkMode"))).transpose()? {
        None | Some("" | "default" | "bridge" | "none") => {}
        Some(mode) if mode == "host" || mode.contains(':') => return Err(setting(&format!("NetworkMode \"{mode}\""))),
        Some(network) => needs.networks.push(network.to_owned()),
    }
    log_config(host.get("LogConfig"))?;
    for option in strings(host.get("SecurityOpt").unwrap_or(&Value::Null), "SecurityOpt")? {
        if !matches!(option, "no-new-privileges" | "no-new-privileges:true" | "no-new-privileges=true") {
            return Err(setting(&format!("SecurityOpt \"{option}\"")));
        }
    }
    if host.get("CgroupnsMode").and_then(Value::as_str).is_some_and(|mode| !matches!(mode, "" | "private")) {
        return Err(setting("CgroupnsMode"));
    }
    if host.get("Isolation").and_then(Value::as_str).is_some_and(|mode| !matches!(mode, "" | "default")) {
        return Err(setting("Isolation"));
    }
    if host.get("OomScoreAdj").and_then(Value::as_i64).is_some_and(|adjust| adjust < 0) {
        return Err(setting("OomScoreAdj below 0"));
    }
    restart_policy(host.get("RestartPolicy"))?;
    Ok(())
}

/// A restart policy that outlives the agent's grant (`always`,
/// `unless-stopped`) is refused: the container would keep running after
/// Docker is taken from the agent.
fn restart_policy(policy: Option<&Value>) -> Result<(), Refused> {
    let Some(policy) = policy.filter(|policy| !policy.is_null()) else { return Ok(()) };
    let map = policy.as_object().ok_or_else(|| setting("RestartPolicy"))?;
    only(map, &["Name", "MaximumRetryCount"], "RestartPolicy.")?;
    match map.get("Name").and_then(Value::as_str).unwrap_or("") {
        "" | "no" | "on-failure" => Ok(()),
        name => Err(forbidden(
            &format!("restart a container \"{name}\""),
            "it would keep running after the agent no longer has Docker; use \"no\" or \"on-failure\"",
        )),
    }
}

/// Logs go to the engine's own files: another driver has the engine, outside
/// the agent's sandbox, send them to any address or socket.
fn log_config(config: Option<&Value>) -> Result<(), Refused> {
    let Some(config) = config.filter(|config| !config.is_null()) else { return Ok(()) };
    let map = config.as_object().ok_or_else(|| setting("LogConfig"))?;
    only(map, &["Type", "Config"], "LogConfig.")?;
    let kind = map.get("Type").and_then(Value::as_str).unwrap_or("");
    if !matches!(kind, "" | "json-file" | "local") {
        return Err(forbidden(&format!("log with \"{kind}\""), "only the engine's own files, json-file or local, keep logs on this computer"));
    }
    if let Some(options) = map.get("Config").filter(|options| !options.is_null()) {
        let options = options.as_object().ok_or_else(|| setting("LogConfig.Config"))?;
        only(options, &["max-size", "max-file"], "LogConfig.Config.")?;
    }
    Ok(())
}

/// Every published port on this computer alone: a HostIp other than
/// `::1` becomes `127.0.0.1` (an empty one would be every address).
fn ports(host: &mut Map<String, Value>) -> Result<(), Refused> {
    let Some(bindings) = object(host.entry("PortBindings").or_insert(Value::Null), "PortBindings")? else { return Ok(()) };
    for list in bindings.values_mut() {
        let Value::Array(list) = list else {
            if list.is_null() {
                continue;
            }
            return Err(setting("PortBindings"));
        };
        for binding in list {
            let Some(binding) = object(binding, "a port binding")? else { continue };
            only(binding, &["HostIp", "HostPort"], "a port's ")?;
            if binding.get("HostIp").and_then(Value::as_str) != Some("::1") {
                binding.insert("HostIp".to_owned(), Value::String("127.0.0.1".to_owned()));
            }
        }
    }
    Ok(())
}

/// One of `Binds`: `source:target[:options]`. A source with no `/` is a
/// volume, which must be the agent's; a path must be one of its folders,
/// whole.
fn bound(bind: &str, reach: &Reach, needs: &mut Needs) -> Result<(), Refused> {
    let mut parts = bind.split(':');
    let source = parts.next().unwrap_or("");
    let target = parts.next().ok_or_else(|| forbidden(&format!("bind \"{bind}\""), "it names no place in the container"))?;
    let options = parts.next().unwrap_or("");
    if parts.next().is_some() || target.is_empty() {
        return Err(forbidden(&format!("bind \"{bind}\""), "it couldn't be read"));
    }
    for option in options.split(',').filter(|option| !option.is_empty()) {
        if !matches!(option, "ro" | "rw" | "z" | "Z" | "rprivate" | "private" | "nocopy" | "delegated" | "cached" | "consistent") {
            return Err(forbidden(&format!("bind with \"{option}\""), "it shares mounts beyond the container"));
        }
    }
    if source.contains('/') {
        folder(source, reach, needs)
    } else if source.is_empty() {
        Err(forbidden(&format!("bind \"{bind}\""), "it names nothing to bind"))
    } else {
        needs.volumes.push(source.to_owned());
        Ok(())
    }
}

/// One of `Mounts`.
fn mounted(mount: &mut Value, reach: &Reach, needs: &mut Needs) -> Result<(), Refused> {
    let Some(mount) = object(mount, "a mount")? else { return Ok(()) };
    only(mount, &["Type", "Source", "Target", "ReadOnly", "Consistency", "BindOptions", "VolumeOptions", "TmpfsOptions"], "a mount's ")?;
    let source = mount.get("Source").and_then(Value::as_str).unwrap_or("").to_owned();
    match mount.get("Type").and_then(Value::as_str).unwrap_or("") {
        "bind" => {
            if let Some(options) = mount.get("BindOptions").filter(|options| !options.is_null()) {
                let options = options.as_object().ok_or_else(|| setting("BindOptions"))?;
                only(options, &["Propagation", "ReadOnlyNonRecursive", "ReadOnlyForceRecursive"], "BindOptions.")?;
                if !matches!(options.get("Propagation").and_then(Value::as_str).unwrap_or(""), "" | "rprivate" | "private") {
                    return Err(forbidden("bind with shared propagation", "it shares mounts beyond the container"));
                }
            }
            folder(&source, reach, needs)
        }
        "volume" => {
            // One made for this container alone is the agent's too.
            let options = mount.entry("VolumeOptions").or_insert(Value::Null);
            if options.is_null() && source.is_empty() {
                *options = Value::Object(Map::new());
            }
            if let Some(options) = object(options, "VolumeOptions")? {
                only(options, &["NoCopy", "Labels", "Subpath"], "VolumeOptions.")?;
                labels(options.entry("Labels").or_insert(Value::Null), &reach.names, source.is_empty())?;
            }
            if !source.is_empty() {
                needs.volumes.push(source);
            }
            Ok(())
        }
        "tmpfs" => {
            if !source.is_empty() {
                return Err(forbidden("mount a tmpfs from somewhere", "a tmpfs has no source"));
            }
            Ok(())
        }
        kind => Err(forbidden(&format!("mount \"{kind}\""), "only folders of the agent's own, volumes and tmpfs are mounted")),
    }
}

/// A folder bound in: exactly one of the agent's own folders, written
/// plainly, and only where binds are allowed at all.
fn folder(source: &str, reach: &Reach, needs: &mut Needs) -> Result<(), Refused> {
    if !reach.binds {
        return Err(Refused::Forbidden(
            "On this computer Docker runs as root, so Claktory doesn't let agents' containers use your folders: use rootless podman or Docker, or a volume."
                .to_owned(),
        ));
    }
    // Exactly as written: the folders are real paths, so a `.`, a `..`, a
    // doubled or trailing `/` or a link's name never matches one.
    if reach.folders.iter().any(|own| own.as_os_str() == std::ffi::OsStr::new(source)) {
        needs.folders.push(PathBuf::from(source));
        return Ok(());
    }
    Err(forbidden(
        &format!("bind \"{source}\""),
        "a container may have only the agent's own folders bound, each whole, as the agent's settings name them",
    ))
}

/// POST /networks/{id}/connect's body: the container (which must be the
/// agent's), and its settings on the network.
pub(crate) fn connect(body: &Value) -> Result<String, Refused> {
    let map = body.as_object().ok_or_else(|| forbidden("connect with no settings", "they couldn't be read"))?;
    only(map, &["Container", "EndpointConfig"], "")?;
    if let Some(settings) = map.get("EndpointConfig") {
        endpoint_settings(&mut settings.clone())?;
    }
    Ok(map.get("Container").and_then(Value::as_str).unwrap_or("").to_owned())
}

/// POST /containers/{id}/exec's body.
pub(crate) fn exec(body: &Value) -> Result<(), Refused> {
    let map = body.as_object().ok_or_else(|| forbidden("run a command with no settings", "it couldn't be read"))?;
    only(
        map,
        &["AttachStdin", "AttachStdout", "AttachStderr", "DetachKeys", "Tty", "ConsoleSize", "Env", "Cmd", "User", "WorkingDir", "Privileged"],
        "",
    )?;
    if map.get("Privileged").is_some_and(|value| !zero(value)) {
        return Err(setting("Privileged"));
    }
    Ok(())
}

/// POST /exec/{id}/start's body.
pub(crate) fn exec_start(body: &Value) -> Result<(), Refused> {
    match body {
        Value::Null => Ok(()),
        Value::Object(map) => only(map, &["Detach", "Tty", "ConsoleSize"], ""),
        _ => Err(forbidden("start a command with settings that aren't an object", "they couldn't be read")),
    }
}

/// POST /containers/{id}/update's body: limits and the restart policy.
pub(crate) fn update(body: &Value) -> Result<(), Refused> {
    let map = body.as_object().ok_or_else(|| forbidden("update a container with no settings", "they couldn't be read"))?;
    only(
        map,
        &[
            "CpuShares",
            "Memory",
            "MemoryReservation",
            "MemorySwap",
            "NanoCpus",
            "CpuPeriod",
            "CpuQuota",
            "CpusetCpus",
            "CpusetMems",
            "BlkioWeight",
            "PidsLimit",
            "RestartPolicy",
        ],
        "",
    )?;
    restart_policy(map.get("RestartPolicy"))
}

/// POST /networks/create's body: a bridge of the agent's, with the address
/// range the engine picks (one of the agent's could take over the
/// person's own network's routes).
pub(crate) fn network_create(body: &mut Value, names: &Names) -> Result<(), Refused> {
    let map = object(body, "a network")?.ok_or_else(|| forbidden("create a network with no settings", "it needs a name"))?;
    only(map, &["Name", "CheckDuplicate", "Driver", "Internal", "Attachable", "EnableIPv4", "EnableIPv6", "IPAM", "Options", "Labels"], "")?;
    let name = map.get("Name").and_then(Value::as_str).unwrap_or("");
    if !names.object(name) {
        return Err(names.refuse_object("a network", name));
    }
    if !matches!(map.get("Driver").and_then(Value::as_str).unwrap_or(""), "" | "bridge") {
        return Err(forbidden("create a network that isn't a bridge", "other drivers reach the computer's own network"));
    }
    if map.get("Options").is_some_and(|options| !zero(options)) {
        return Err(setting("a network's Options"));
    }
    if let Some(ipam) = map.get("IPAM").filter(|ipam| !ipam.is_null()) {
        let ipam = ipam.as_object().ok_or_else(|| setting("IPAM"))?;
        only(ipam, &["Driver", "Config", "Options"], "IPAM.")?;
        if !matches!(ipam.get("Driver").and_then(Value::as_str).unwrap_or(""), "" | "default") || ["Config", "Options"].iter().any(|key| ipam.get(*key).is_some_and(|value| !zero(value))) {
            return Err(forbidden("choose a network's addresses", "one could take over your own network's; the engine picks them"));
        }
    }
    labels(map.entry("Labels").or_insert(Value::Null), names, true)
}

/// POST /volumes/create's body: a local volume of the agent's, without
/// driver options (the local driver's bind any folder of the computer).
pub(crate) fn volume_create(body: &mut Value, names: &Names) -> Result<(), Refused> {
    let map = object(body, "a volume")?.ok_or_else(|| forbidden("create a volume with no settings", "it couldn't be read"))?;
    only(map, &["Name", "Driver", "DriverOpts", "Labels"], "")?;
    let name = map.get("Name").and_then(Value::as_str).unwrap_or("");
    if !name.is_empty() && !names.object(name) {
        return Err(names.refuse_object("a volume", name));
    }
    if !matches!(map.get("Driver").and_then(Value::as_str).unwrap_or(""), "" | "local") {
        return Err(forbidden("create a volume with another driver", "only local volumes stay in the engine"));
    }
    if map.get("DriverOpts").is_some_and(|options| !zero(options)) {
        return Err(forbidden("give a volume driver options", "they bind folders of the computer"));
    }
    labels(map.entry("Labels").or_insert(Value::Null), names, true)
}

/// POST /build's query: the classic builder, tags of the agent's, its
/// label added, no network or cgroup of the computer's.
pub(crate) fn build(pairs: &mut Vec<(String, String)>, names: &Names) -> Result<Needs, Refused> {
    query_only(
        pairs,
        &[
            "dockerfile", "t", "extrahosts", "q", "nocache", "cachefrom", "pull", "rm", "forcerm", "memory", "memswap",
            "cpushares", "cpusetcpus", "cpuperiod", "cpuquota", "buildargs", "shmsize", "squash", "labels", "networkmode",
            "platform", "target", "version", "isolation", "ulimits",
        ],
        "build",
    )?;
    if get(pairs, "version").is_some_and(|version| version != "1") {
        return Err(forbidden(
            "build with BuildKit",
            "Claktory can't check what a BuildKit build asks for yet; agents' builds use the classic builder (DOCKER_BUILDKIT=0)",
        ));
    }
    if let Some((_, tag)) = pairs.iter().find(|(key, tag)| key == "t" && !names.image(tag)) {
        return Err(names.refuse_image(tag));
    }
    if get(pairs, "isolation").is_some_and(|isolation| !matches!(isolation, "" | "default")) {
        return Err(setting("isolation"));
    }
    let mut needs = Needs::default();
    match get(pairs, "networkmode").unwrap_or("") {
        "" | "default" | "bridge" | "none" => {}
        mode if mode == "host" || mode.contains(':') => return Err(forbidden(&format!("build on the network \"{mode}\""), "it's the computer's own")),
        network => needs.networks.push(network.to_owned()),
    }
    let mut labels_value = match get(pairs, "labels") {
        Some(text) if !text.is_empty() => serde_json::from_str(text).map_err(|_| forbidden("give labels that aren't JSON", "they couldn't be read"))?,
        _ => Value::Null,
    };
    labels(&mut labels_value, names, true)?;
    pairs.retain(|(key, _)| key != "labels");
    pairs.push(("labels".to_owned(), labels_value.to_string()));
    Ok(needs)
}

/// POST /commit: the image goes under the agent's names; `changes` only
/// set what a container from it runs.
pub(crate) fn commit(pairs: &[(String, String)], body: &mut Value, names: &Names) -> Result<String, Refused> {
    query_only(pairs, &["container", "repo", "tag", "comment", "author", "pause", "changes"], "commit")?;
    let repo = get(pairs, "repo").unwrap_or("");
    if !names.image(repo) {
        return Err(names.refuse_image(repo));
    }
    for line in pairs.iter().filter(|(key, _)| key == "changes").flat_map(|(_, changes)| changes.lines()) {
        let line = line.trim();
        let instruction = line.split_whitespace().next().unwrap_or("").to_ascii_uppercase();
        match instruction.as_str() {
            "" | "CMD" | "ENTRYPOINT" | "ENV" | "EXPOSE" | "USER" | "VOLUME" | "WORKDIR" | "ONBUILD" | "STOPSIGNAL" => {}
            _ => return Err(forbidden(&format!("commit with \"{instruction}\""), "it isn't one a commit takes")),
        }
    }
    if let Some(config) = object(body, "a commit's settings")? {
        let allowed: Vec<&str> = CREATE_KEYS.iter().copied().filter(|key| !matches!(*key, "HostConfig" | "NetworkingConfig")).collect();
        only(config, &allowed, "")?;
        labels(config.entry("Labels").or_insert(Value::Null), names, false)?;
    }
    Ok(get(pairs, "container").unwrap_or("").to_owned())
}

/// POST /images/create: a pull of any name (what it is comes from the
/// registry), or an import from the request into the agent's names.
pub(crate) fn image_create(pairs: &[(String, String)], names: &Names) -> Result<(), Refused> {
    query_only(pairs, &["fromImage", "fromSrc", "repo", "tag", "message", "changes", "platform"], "pull")?;
    match (get(pairs, "fromImage"), get(pairs, "fromSrc")) {
        (Some(image), None) if !image.is_empty() => {
            if get(pairs, "repo").is_some() || get(pairs, "changes").is_some() {
                return Err(forbidden("pull with repo or changes", "a pull keeps the registry's name"));
            }
            Ok(())
        }
        (None, Some("-")) => {
            let repo = get(pairs, "repo").unwrap_or("");
            if !names.image(repo) {
                return Err(names.refuse_image(repo));
            }
            if get(pairs, "changes").is_some() {
                return Err(forbidden("import with changes", "commit the changes from a container instead"));
            }
            Ok(())
        }
        (None, Some(_)) => Err(forbidden("import from an address", "the engine would fetch it from outside the agent's sandbox; send the file instead")),
        _ => Err(forbidden("create an image that way", "it couldn't be read")),
    }
}

/// POST /images/{name}/tag: the new name is the agent's.
pub(crate) fn tag(pairs: &[(String, String)], names: &Names) -> Result<(), Refused> {
    query_only(pairs, &["repo", "tag"], "tag")?;
    let repo = get(pairs, "repo").unwrap_or("");
    if names.image(repo) { Ok(()) } else { Err(names.refuse_image(repo)) }
}

/// An image name, or a container's, volume's or network's, the agent may
/// remove or push: one of its own names.
pub(crate) fn image_named(name: &str, names: &Names) -> Result<(), Refused> {
    if names.image(name) { Ok(()) } else { Err(names.refuse_image(name)) }
}

/// A container's new name (`rename`, create's `name`).
pub(crate) fn container_named(name: &str, names: &Names) -> Result<(), Refused> {
    if names.object(name) { Ok(()) } else { Err(names.refuse_object("a container", name)) }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn reach() -> Reach {
        Reach { names: Names::new("mia"), folders: vec![PathBuf::from("/work/site"), PathBuf::from("/tmp/claktory/mia-1a2b")], binds: true }
    }

    fn forbids(result: Result<impl std::fmt::Debug, Refused>) -> String {
        match result {
            Err(Refused::Forbidden(message)) => message,
            other => panic!("not refused: {other:?}"),
        }
    }

    #[test]
    fn only_the_listed_calls_after_a_version_from_1_40_go_through() {
        assert_eq!(route("GET", "/v1.43/containers/web/json"), Ok(Call { version: Some(43), endpoint: Endpoint::Container("web".into()) }));
        assert_eq!(route("GET", "/_ping").map(|call| call.endpoint), Ok(Endpoint::Ping));
        assert_eq!(route("DELETE", "/images/claktory-mia/app:1").map(|call| call.endpoint), Ok(Endpoint::ImageDelete("claktory-mia/app:1".into())));
        assert_eq!(route("DELETE", "/images/postgres").map(|call| call.endpoint), Ok(Endpoint::ImageDelete("postgres".into())));
        assert_eq!(route("POST", "/v1.44/images/ghcr.io/x/y/tag").map(|call| call.endpoint), Ok(Endpoint::ImageTag("ghcr.io/x/y".into())));
        for (method, path) in [
            ("POST", "/v4.0.0/libpod/containers/create"),
            ("POST", "/libpod/containers/create"),
            ("POST", "/v1.23/containers/web/start"),
            ("POST", "/v1.39/containers/create"),
            ("POST", "/v1.43/containers/../containers/create"),
            ("POST", "/v1.43//containers/create"),
            ("POST", "/v1.43/containers%2Fcreate"),
            ("POST", "/swarm/init"),
            ("POST", "/containers/prune"),
            ("GET", "/containers/web/attach/ws"),
            ("POST", "/session"),
            ("POST", "/grpc"),
            ("POST", "/plugins/pull"),
            ("POST", "/secrets/create"),
            ("PUT", "/volumes/data"),
        ] {
            assert!(route(method, path).is_err(), "{method} {path}");
        }
    }

    #[test]
    fn a_setting_given_twice_is_refused_but_a_list_s() {
        assert!(query(Some("name=a&name=b"), &[]).is_err());
        assert_eq!(query(Some("t=a&t=b"), &["t"]).map(|pairs| pairs.len()), Ok(2));
    }

    #[test]
    fn lists_show_only_the_agent_s_own() {
        let names = Names::new("mia");
        let mut pairs = query(Some("all=1&filters=%7B%22label%22%3A%5B%22x%3Dy%22%5D%7D"), &[]).expect("read");
        own_filters(&mut pairs, &names).expect("narrowed");
        let filters: Value = serde_json::from_str(get(&pairs, "filters").expect("filters")).expect("json");
        assert_eq!(filters["label"], json!(["x=y", "claktory.agent=mia"]));
        let mut none = Vec::new();
        own_filters(&mut none, &names).expect("narrowed");
        assert_eq!(serde_json::from_str::<Value>(get(&none, "filters").expect("filters")).expect("json")["label"], json!(["claktory.agent=mia"]));
    }

    #[test]
    fn names_are_the_agent_s_own_and_no_other_agent_s() {
        let names = Names::new("ab");
        assert!(names.object("claktory-ab_web") && names.object("/claktory-ab_web"));
        assert!(!names.object("claktory-ab-c_web") && !names.object("web") && !names.object("claktory-ab_"));
        assert!(names.image("claktory-ab/app:1") && names.image("ghcr.io/claktory-ab/app") && names.image("localhost:5000/claktory-ab/app"));
        assert!(!names.image("postgres:16") && !names.image("claktory-ab-c/app") && !names.image("claktory-ab/") && !names.image("x/claktory-ab/app"));
        let project = crate::extensions::docker::compose_project("mia", "My Site");
        assert_eq!(project, "claktory-mia_my-site");
        assert!(Names::new("mia").object(&format!("{project}-web-1")) && Names::new("mia").object(&format!("{project}_db")));
    }

    #[test]
    fn a_container_gets_the_agent_s_label_and_its_ports_on_this_computer_alone() {
        let mut body = json!({
            "Image": "nginx",
            "Labels": {"com.docker.compose.project": "claktory-mia_site"},
            "HostConfig": {
                "Binds": ["/work/site:/usr/share/nginx/html:ro", "claktory-mia_data:/data"],
                "PortBindings": {"80/tcp": [{"HostIp": "", "HostPort": "8080"}, {"HostIp": "0.0.0.0", "HostPort": "8081"}, {"HostIp": "::1", "HostPort": "8082"}]},
                "RestartPolicy": {"Name": "on-failure", "MaximumRetryCount": 3},
                "LogConfig": {"Type": "json-file", "Config": {"max-size": "10m"}},
                "SecurityOpt": ["no-new-privileges"],
                "Memory": 0,
                "Privileged": false
            },
            "NetworkingConfig": {"EndpointsConfig": {"claktory-mia_net": {"Aliases": ["web"]}, "bridge": {}}}
        });
        let needs = create(&mut body, &reach()).expect("allowed");
        assert_eq!(body["Labels"]["claktory.agent"], "mia");
        let hosts: Vec<&Value> = body["HostConfig"]["PortBindings"]["80/tcp"].as_array().expect("list").iter().map(|binding| &binding["HostIp"]).collect();
        assert_eq!(hosts, [&json!("127.0.0.1"), &json!("127.0.0.1"), &json!("::1")]);
        assert_eq!(needs.volumes, ["claktory-mia_data"]);
        assert_eq!(needs.networks, ["claktory-mia_net"]);
        assert_eq!(needs.image.as_deref(), Some("nginx"));
    }

    #[test]
    fn what_reaches_the_computer_is_refused_in_a_container() {
        for host in [
            json!({"Privileged": true}),
            json!({"privileged": true}),
            json!({"CapAdd": ["SYS_ADMIN"]}),
            json!({"Devices": [{"PathOnHost": "/dev/sda"}]}),
            json!({"DeviceRequests": [{"Count": -1, "Capabilities": [["gpu"]]}]}),
            json!({"PidMode": "host"}),
            json!({"IpcMode": "host"}),
            json!({"UTSMode": "host"}),
            json!({"UsernsMode": "host"}),
            json!({"NetworkMode": "host"}),
            json!({"NetworkMode": "container:other"}),
            json!({"SecurityOpt": ["seccomp=unconfined"]}),
            json!({"SecurityOpt": ["apparmor=unconfined"]}),
            json!({"MaskedPaths": []}),
            json!({"MaskedPaths": ["/proc/kcore"]}),
            json!({"Sysctls": {"net.ipv4.ip_forward": "1"}}),
            json!({"CgroupParent": "/"}),
            json!({"Runtime": "runc-unsafe"}),
            json!({"StorageOpt": {"size": "1G"}}),
            json!({"PublishAllPorts": true}),
            json!({"VolumeDriver": "x"}),
            json!({"LogConfig": {"Type": "syslog", "Config": {"syslog-address": "unix:///tmp/tmux-501/default"}}}),
            json!({"LogConfig": {"Type": "json-file", "Config": {"path": "/etc"}}}),
            json!({"Annotations": {"run.oci.hooks.stdout": "/tmp/x"}}),
            json!({"ContainerIDFile": "/etc/x"}),
            json!({"RestartPolicy": {"Name": "always"}}),
            json!({"RestartPolicy": {"Name": "unless-stopped"}}),
            json!({"OomKillDisable": true}),
            json!({"ReadonlyPaths": []}),
            json!({"CgroupnsMode": "host"}),
            json!({"SomethingNew": 1}),
        ] {
            let mut body = json!({"Image": "x", "HostConfig": host.clone()});
            forbids(create(&mut body, &reach()));
        }
    }

    #[test]
    fn only_the_agent_s_own_folders_are_bound_each_whole() {
        let mut ok = json!({"Image": "x", "HostConfig": {"Binds": ["/work/site:/src"], "Mounts": [{"Type": "bind", "Source": "/tmp/claktory/mia-1a2b", "Target": "/t"}]}});
        create(&mut ok, &reach()).expect("its folders");
        for bind in [
            "/:/host",
            "/work:/w",
            "/work/site/sub:/s",
            "/work/site/:/s",
            "/work/site/../other:/s",
            "/work/./site:/s",
            "/var/run/docker.sock:/var/run/docker.sock",
            "/work/site:/s:rshared",
            "relative/site:/s",
        ] {
            let mut body = json!({"Image": "x", "HostConfig": {"Binds": [bind]}});
            forbids(create(&mut body, &reach()));
        }
        for mount in [
            json!({"Type": "bind", "Source": "/work/site/sub", "Target": "/s"}),
            json!({"Type": "bind", "Source": "/work/site", "Target": "/s", "BindOptions": {"Propagation": "rshared"}}),
            json!({"Type": "bind", "Source": "/work/site", "Target": "/s", "BindOptions": {"CreateMountpoint": true}}),
            json!({"Type": "npipe", "Source": "x", "Target": "/s"}),
            json!({"Type": "volume", "Source": "v", "Target": "/s", "VolumeOptions": {"DriverConfig": {"Name": "local", "Options": {"device": "/"}}}}),
        ] {
            let mut body = json!({"Image": "x", "HostConfig": {"Mounts": [mount]}});
            forbids(create(&mut body, &reach()));
        }
        let rootful = Reach { binds: false, ..reach() };
        let mut body = json!({"Image": "x", "HostConfig": {"Binds": ["/work/site:/src"]}});
        assert!(forbids(create(&mut body, &rootful)).starts_with("On this computer Docker runs as root"));
        let mut volume = json!({"Image": "x", "HostConfig": {"Binds": ["claktory-mia_data:/data"], "Mounts": [{"Type": "tmpfs", "Target": "/t"}]}});
        create(&mut volume, &rootful).expect("volumes and tmpfs still");
    }

    #[test]
    fn an_anonymous_volume_is_labelled_the_agent_s() {
        let mut body = json!({"Image": "x", "HostConfig": {"Mounts": [{"Type": "volume", "Target": "/data"}]}});
        create(&mut body, &reach()).expect("allowed");
        assert_eq!(body["HostConfig"]["Mounts"][0]["VolumeOptions"]["Labels"]["claktory.agent"], "mia");
    }

    #[test]
    fn labels_are_compose_s_and_descriptions_never_the_agent_label_or_a_runtime_s() {
        for key in ["claktory.agent", "run.oci.keep_original_groups", "io.podman.annotations.x", "io.containers.autoupdate", "traefik.enable"] {
            let mut body = json!({"Image": "x", "Labels": {key: "1"}});
            forbids(create(&mut body, &reach()));
        }
        let labels = json!({"run.oci.hooks.stdout": "/x"});
        assert!(image_labels_refused(labels.as_object()).is_some());
        assert!(image_labels_refused(json!({"org.opencontainers.image.title": "x"}).as_object()).is_none());
    }

    #[test]
    fn a_connection_is_a_container_and_its_settings_on_the_network() {
        assert_eq!(connect(&json!({"Container": "web", "EndpointConfig": {"Aliases": ["db"]}})), Ok("web".to_owned()));
        forbids(connect(&json!({"Container": "web", "Force": true})));
        forbids(connect(&json!({"Container": "web", "EndpointConfig": {"DriverOpts": {"x": "y"}}})));
    }

    #[test]
    fn exec_is_never_privileged() {
        exec(&json!({"Cmd": ["sh"], "AttachStdout": true})).expect("allowed");
        forbids(exec(&json!({"Cmd": ["sh"], "Privileged": true})));
        forbids(exec(&json!({"Cmd": ["sh"], "privileged": true})));
    }

    #[test]
    fn an_update_sets_limits_only() {
        update(&json!({"Memory": 1024, "RestartPolicy": {"Name": "no"}})).expect("allowed");
        forbids(update(&json!({"CgroupParent": "/"})));
        forbids(update(&json!({"Devices": []})));
        forbids(update(&json!({"RestartPolicy": {"Name": "always"}})));
    }

    #[test]
    fn networks_are_the_agent_s_bridges_with_addresses_the_engine_picks() {
        let names = Names::new("mia");
        let mut ok = json!({"Name": "claktory-mia_net", "Internal": true});
        network_create(&mut ok, &names).expect("allowed");
        assert_eq!(ok["Labels"]["claktory.agent"], "mia");
        for body in [
            json!({"Name": "mynet"}),
            json!({"Name": "claktory-mia_net", "Driver": "macvlan"}),
            json!({"Name": "claktory-mia_net", "Options": {"com.docker.network.bridge.name": "en0"}}),
            json!({"Name": "claktory-mia_net", "IPAM": {"Config": [{"Subnet": "192.168.1.0/24"}]}}),
            json!({"Name": "claktory-mia_net", "ConfigFrom": {"Network": "x"}}),
            json!({"Name": "claktory-mia_net", "Ingress": true}),
        ] {
            forbids(network_create(&mut body.clone(), &names));
        }
    }

    #[test]
    fn volumes_are_the_agent_s_local_ones_without_options() {
        let names = Names::new("mia");
        let mut ok = json!({"Name": "claktory-mia_db"});
        volume_create(&mut ok, &names).expect("allowed");
        assert_eq!(ok["Labels"]["claktory.agent"], "mia");
        volume_create(&mut json!({}), &names).expect("an anonymous one");
        forbids(volume_create(&mut json!({"Name": "myproj_db"}), &names));
        forbids(volume_create(&mut json!({"Name": "claktory-mia_db", "DriverOpts": {"type": "none", "o": "bind", "device": "/"}}), &names));
        forbids(volume_create(&mut json!({"Name": "claktory-mia_db", "Driver": "nfs"}), &names));
    }

    #[test]
    fn builds_are_classic_tagged_the_agent_s_and_off_the_computer_s_network() {
        let names = Names::new("mia");
        let mut ok = query(Some("t=claktory-mia/app:1&networkmode=default"), &["t"]).expect("read");
        build(&mut ok, &names).expect("allowed");
        assert_eq!(serde_json::from_str::<Value>(get(&ok, "labels").expect("labels")).expect("json")["claktory.agent"], "mia");
        for text in ["t=postgres:16", "networkmode=host", "version=2", "remote=https://x/y.git", "cgroupparent=/", "outputs=type=local", "session=x"] {
            let mut pairs = query(Some(text), &["t"]).expect("read");
            forbids(build(&mut pairs, &names));
        }
    }

    #[test]
    fn images_get_only_the_agent_s_names_but_pulls_keep_the_registry_s() {
        let names = Names::new("mia");
        image_create(&query(Some("fromImage=postgres&tag=16"), &[]).expect("read"), &names).expect("a pull");
        image_create(&query(Some("fromSrc=-&repo=claktory-mia/base"), &[]).expect("read"), &names).expect("an import");
        forbids(image_create(&query(Some("fromSrc=-&repo=postgres"), &[]).expect("read"), &names));
        forbids(image_create(&query(Some("fromSrc=http://10.0.0.1/x.tar&repo=claktory-mia/x"), &[]).expect("read"), &names));
        tag(&query(Some("repo=claktory-mia/app&tag=1"), &[]).expect("read"), &names).expect("its own");
        forbids(tag(&query(Some("repo=postgres&tag=16"), &[]).expect("read"), &names));
        forbids(image_named("postgres:16", &names));
        let mut body = Value::Null;
        forbids(commit(&query(Some("container=x&repo=postgres&tag=16"), &[]).expect("read"), &mut body, &names));
        forbids(commit(&query(Some("container=x&repo=claktory-mia/x&changes=RUN+rm+-rf+/"), &[]).expect("read"), &mut body, &names));
        forbids(commit(&query(Some("container=x&repo=claktory-mia/x&changes=LABEL+run.oci.keep_original_groups%3D1"), &[]).expect("read"), &mut body, &names));
        assert_eq!(commit(&query(Some("container=x&repo=claktory-mia/x&changes=CMD+%5B%22sh%22%5D"), &[]).expect("read"), &mut body, &names), Ok("x".to_owned()));
    }
}
