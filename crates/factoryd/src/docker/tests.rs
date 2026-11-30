//! The proxy end to end against `fake::FakeEngine`: what the agent's
//! commands are told, and what reaches the engine.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use super::fake::{FakeEngine, Identity};
use super::{Engines, proxy, rules};

/// A short folder of its own: sockets' paths are limited to about 100
/// bytes.
fn short_dir() -> PathBuf {
    let mut random = [0u8; 4];
    getrandom::fill(&mut random).expect("random numbers");
    let dir = PathBuf::from("/tmp").join(format!("dk{}", random.iter().map(|byte| format!("{byte:02x}")).collect::<String>()));
    std::fs::create_dir_all(&dir).expect("a folder");
    dir
}

struct Proxied {
    engine: FakeEngine,
    socket: PathBuf,
    folder: PathBuf,
    _cancel: tokio_util::sync::DropGuard,
}

/// Agent "mia"'s proxy, in front of a fake engine that says `identity`.
fn proxied(identity: Identity) -> Proxied {
    let dir = short_dir();
    let engine = FakeEngine::start(&dir.join("e.sock"), identity);
    let socket = dir.join("p.sock");
    engine.add_image(&["x:latest"], json!({}));
    let folder = dir.join("site");
    std::fs::create_dir_all(&folder).expect("a folder");
    let folder = std::fs::canonicalize(&folder).expect("its real path");
    let listener = std::os::unix::net::UnixListener::bind(&socket).expect("the proxy's socket");
    listener.set_nonblocking(true).expect("non-blocking");
    let cancel = CancellationToken::new();
    let agent = Arc::new(proxy::Agent {
        names: rules::Names::new("mia"),
        folders: vec![folder.clone()],
        engines: Arc::new(Engines::new(vec![engine.socket.clone()])),
        spool: dir.join("spool"),
        record: Arc::new(|_| {}),
    });
    tokio::spawn(proxy::serve(tokio::net::UnixListener::from_std(listener).expect("listener"), agent, cancel.clone()));
    Proxied { engine, socket, folder, _cancel: cancel.drop_guard() }
}

/// A request through the proxy: its status and answer.
async fn call(socket: &Path, method: Method, path: &str, body: Option<Value>) -> (StatusCode, Value) {
    let stream = tokio::net::UnixStream::connect(socket).await.expect("the proxy");
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await.expect("a connection");
    tokio::spawn(connection);
    let mut request = Request::builder().method(method).uri(path).header("Host", "docker");
    let mut bytes = Bytes::new();
    if let Some(body) = body {
        request = request.header("Content-Type", "application/json");
        bytes = Bytes::from(body.to_string());
    }
    let response = sender.send_request(request.body(Full::new(bytes)).expect("a request")).await.expect("an answer");
    let status = response.status();
    let body = response.into_body().collect().await.expect("its body").to_bytes();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

fn refused(answer: &(StatusCode, Value)) -> bool {
    answer.0 == StatusCode::FORBIDDEN && answer.1["message"].as_str().is_some_and(|message| !message.is_empty())
}

#[tokio::test]
async fn a_container_of_the_agent_s_is_made_labelled_with_its_ports_on_this_computer() {
    let proxied = proxied(Identity::default());
    let image = proxied.engine.add_image(&["nginx:latest"], json!({}));
    let body = json!({
        "Image": "nginx",
        "HostConfig": {"Binds": [format!("{}:/usr/share/nginx/html:ro", proxied.folder.display())], "PortBindings": {"80/tcp": [{"HostPort": "8080"}]}}
    });
    let (status, answer) = call(&proxied.socket, Method::POST, "/v1.43/containers/create?name=claktory-mia_web", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let created = proxied.engine.changes().into_iter().find(|request| request.path.ends_with("/containers/create")).expect("it reached the engine");
    let sent = created.json();
    assert_eq!(sent["Labels"]["claktory.agent"], "mia");
    assert_eq!(sent["HostConfig"]["PortBindings"]["80/tcp"][0]["HostIp"], "127.0.0.1");
    assert_eq!(sent["Image"], image.as_str(), "the image is named by what was checked");
    assert_eq!(created.path, "/v1.43/containers/create");
}

#[tokio::test]
async fn what_reaches_the_computer_never_reaches_the_engine() {
    let proxied = proxied(Identity::default());
    for (method, path, body) in [
        (Method::POST, "/containers/create", Some(json!({"Image": "x", "HostConfig": {"Privileged": true}}))),
        (Method::POST, "/containers/create", Some(json!({"Image": "x", "HostConfig": {"Binds": ["/:/host"]}}))),
        (Method::POST, "/containers/create?name=web", Some(json!({"Image": "x"}))),
        (Method::POST, "/v4.0.0/libpod/containers/create", Some(json!({"image": "x", "privileged": true}))),
        (Method::POST, "/v1.23/containers/create", Some(json!({"Image": "x"}))),
        (Method::POST, "/volumes/create", Some(json!({"Name": "myproj_db"}))),
        (Method::POST, "/networks/create", Some(json!({"Name": "mynet"}))),
        (Method::POST, "/images/postgres:16/tag?repo=postgres&tag=15", None),
        (Method::POST, "/build?t=postgres:16", None),
        (Method::POST, "/swarm/init", Some(json!({}))),
        (Method::POST, "/containers/prune", None),
    ] {
        let answer = call(&proxied.socket, method.clone(), path, body).await;
        assert!(refused(&answer), "{method} {path}: {answer:?}");
    }
    assert!(proxied.engine.changes().is_empty(), "{:?}", proxied.engine.changes());
}

#[tokio::test]
async fn another_agent_s_objects_look_as_if_they_aren_t_there() {
    let proxied = proxied(Identity::default());
    let theirs = proxied.engine.add_container("claktory-bo_web", Some("bo"), true);
    let unlabelled = proxied.engine.add_container("persons-db", None, true);
    let mine = proxied.engine.add_container("claktory-mia_web", Some("mia"), true);
    proxied.engine.add_volume("claktory-bo_data", Some("bo"));
    for (method, path) in [
        (Method::GET, format!("/containers/{theirs}/json")),
        (Method::GET, "/containers/persons-db/logs".to_owned()),
        (Method::POST, format!("/containers/{unlabelled}/stop")),
        (Method::DELETE, "/containers/claktory-bo_web".to_owned()),
        (Method::POST, "/containers/claktory-bo_web/exec".to_owned()),
        (Method::DELETE, "/volumes/claktory-bo_data".to_owned()),
    ] {
        let body = (method == Method::POST && path.ends_with("/exec")).then(|| json!({"Cmd": ["sh"]}));
        let (status, _) = call(&proxied.socket, method.clone(), &path, body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
    }
    assert!(proxied.engine.changes().is_empty(), "{:?}", proxied.engine.changes());
    let (status, list) = call(&proxied.socket, Method::GET, "/containers/json?all=1", None).await;
    assert_eq!(status, StatusCode::OK);
    let ids: Vec<&str> = list.as_array().expect("a list").iter().filter_map(|container| container["Id"].as_str()).collect();
    assert_eq!(ids, [mine.as_str()]);
    let (status, _) = call(&proxied.socket, Method::POST, "/containers/claktory-mia_web/stop", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let stopped = proxied.engine.changes().into_iter().find(|request| request.path.ends_with("/stop")).expect("it reached the engine");
    assert_eq!(stopped.path, format!("/containers/{mine}/stop"), "forwarded by the id that was checked");
}

#[tokio::test]
async fn a_bind_of_the_agent_s_folder_is_refused_where_docker_runs_as_root_on_linux() {
    let rootful = proxied(Identity { rootless: false, ..Identity::default() });
    let body = json!({"Image": "x", "HostConfig": {"Binds": [format!("{}:/src", rootful.folder.display())]}});
    let answer = call(&rootful.socket, Method::POST, "/containers/create", Some(body.clone())).await;
    if cfg!(target_os = "macos") {
        assert_eq!(answer.0, StatusCode::CREATED, "a Mac's engines run in a virtual machine: {answer:?}");
    } else {
        assert!(refused(&answer), "{answer:?}");
        assert!(rootful.engine.changes().is_empty());
        let rootless = proxied(Identity { rootless: true, ..Identity::default() });
        let body = json!({"Image": "x", "HostConfig": {"Binds": [format!("{}:/src", rootless.folder.display())]}});
        assert_eq!(call(&rootless.socket, Method::POST, "/containers/create", Some(body)).await.0, StatusCode::CREATED);
    }
}

#[tokio::test]
async fn an_engine_too_old_or_not_an_engine_is_never_used() {
    let old = proxied(Identity { api: "1.39".to_owned(), version: "18.09.0".to_owned(), ..Identity::default() });
    let answer = call(&old.socket, Method::GET, "/containers/json", None).await;
    assert!(refused(&answer) && answer.1["message"].as_str().is_some_and(|message| message.contains("19.03")), "{answer:?}");
    let podman3 = proxied(Identity { podman: true, version: "3.4.4".to_owned(), api: "1.40".to_owned(), rootless: true });
    assert!(refused(&call(&podman3.socket, Method::GET, "/containers/json", None).await));
    let copies_through_links = proxied(Identity { api: "1.40".to_owned(), version: "19.03.0".to_owned(), ..Identity::default() });
    assert!(refused(&call(&copies_through_links.socket, Method::GET, "/containers/json", None).await));
    assert!(old.engine.requests().is_empty() && podman3.engine.requests().is_empty() && copies_through_links.engine.requests().is_empty());
}

#[tokio::test]
async fn containers_a_create_takes_volumes_from_or_links_to_go_to_the_engine_by_full_id() {
    let proxied = proxied(Identity::default());
    let db = proxied.engine.add_container("claktory-mia_db", Some("mia"), true);
    let cache = proxied.engine.add_container("claktory-mia_cache", Some("mia"), true);
    let body = json!({
        "Image": "x",
        "HostConfig": {"VolumesFrom": [format!("{}:ro", &db[..52])], "Links": ["claktory-mia_cache", format!("/{}:redis", &cache[..52])]}
    });
    let (status, answer) = call(&proxied.socket, Method::POST, "/containers/create", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let created = proxied.engine.changes().into_iter().find(|request| request.path.ends_with("/containers/create")).expect("it reached the engine");
    let sent = created.json();
    assert_eq!(sent["HostConfig"]["VolumesFrom"], json!([format!("{db}:ro")]));
    assert_eq!(sent["HostConfig"]["Links"], json!([format!("{cache}:claktory-mia_cache"), format!("{cache}:redis")]));
}

#[tokio::test]
async fn a_network_the_engine_fills_in_never_picks_the_one_joined() {
    let proxied = proxied(Identity::default());
    let theirs = proxied.engine.add_network("persons", None);
    let body = json!({"Image": "x", "NetworkingConfig": {"EndpointsConfig": {"bridge": {"NetworkID": theirs}}}});
    assert!(refused(&call(&proxied.socket, Method::POST, "/containers/create", Some(body)).await));
    assert!(proxied.engine.changes().is_empty(), "{:?}", proxied.engine.changes());
}

#[tokio::test]
async fn a_pull_without_a_login_of_the_client_s_brings_none_of_the_engine_s() {
    let proxied = proxied(Identity::default());
    let (status, _) = call(&proxied.socket, Method::POST, "/images/create?fromImage=postgres&tag=16", None).await;
    assert_eq!(status, StatusCode::OK);
    let pulled = proxied.engine.changes().into_iter().find(|request| request.path.ends_with("/images/create")).expect("it reached the engine");
    assert_eq!(pulled.header("x-registry-auth"), Some("e30="));
}

#[tokio::test]
async fn a_command_s_stream_both_ways_passes_through_once_checked() {
    let proxied = proxied(Identity::default());
    proxied.engine.add_container("claktory-mia_web", Some("mia"), true);
    let (status, exec) = call(&proxied.socket, Method::POST, "/containers/claktory-mia_web/exec", Some(json!({"Cmd": ["cat"], "AttachStdin": true, "AttachStdout": true}))).await;
    assert_eq!(status, StatusCode::CREATED, "{exec}");
    let id = exec["Id"].as_str().expect("an exec");
    let mut stream = tokio::net::UnixStream::connect(&proxied.socket).await.expect("the proxy");
    let body = json!({"Detach": false, "Tty": false}).to_string();
    let head = format!(
        "POST /v1.43/exec/{id}/start HTTP/1.1\r\nHost: docker\r\nConnection: Upgrade\r\nUpgrade: tcp\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(head.as_bytes()).await.expect("sent");
    let mut answer = Vec::new();
    while !answer.ends_with(b"\r\n\r\n") {
        let mut byte = [0u8; 1];
        stream.read_exact(&mut byte).await.expect("an answer");
        answer.push(byte[0]);
    }
    assert!(String::from_utf8_lossy(&answer).starts_with("HTTP/1.1 101"), "{}", String::from_utf8_lossy(&answer));
    stream.write_all(b"hello\n").await.expect("written");
    let mut echoed = [0u8; 6];
    tokio::time::timeout(std::time::Duration::from_secs(10), stream.read_exact(&mut echoed)).await.expect("in time").expect("echoed");
    assert_eq!(&echoed, b"hello\n");
}

#[tokio::test]
async fn a_privileged_exec_or_one_in_another_agent_s_container_never_starts() {
    let proxied = proxied(Identity::default());
    proxied.engine.add_container("claktory-mia_web", Some("mia"), true);
    let answer = call(&proxied.socket, Method::POST, "/containers/claktory-mia_web/exec", Some(json!({"Cmd": ["sh"], "Privileged": true}))).await;
    assert!(refused(&answer), "{answer:?}");
    assert!(proxied.engine.changes().is_empty());
}

#[tokio::test]
async fn copying_into_a_running_container_waits_until_it_stops() {
    let proxied = proxied(Identity::default());
    proxied.engine.add_container("claktory-mia_web", Some("mia"), true);
    assert!(refused(&call(&proxied.socket, Method::PUT, "/containers/claktory-mia_web/archive?path=/tmp", None).await));
    proxied.engine.add_container("claktory-mia_stopped", Some("mia"), false);
    assert_eq!(call(&proxied.socket, Method::PUT, "/containers/claktory-mia_stopped/archive?path=/tmp", None).await.0, StatusCode::OK);
}

#[tokio::test]
async fn an_image_labelled_for_the_runtime_never_runs() {
    let proxied = proxied(Identity::default());
    proxied.engine.add_image(&["claktory-mia/sneaky:1"], json!({"run.oci.keep_original_groups": "1"}));
    let answer = call(&proxied.socket, Method::POST, "/containers/create", Some(json!({"Image": "claktory-mia/sneaky:1"}))).await;
    assert!(refused(&answer), "{answer:?}");
    assert!(proxied.engine.changes().is_empty());
}

/// What reached the engine as the create, as it was sent.
fn created(engine: &FakeEngine) -> Value {
    engine.changes().into_iter().find(|request| request.path.ends_with("/containers/create")).expect("the create reached the engine").json()
}

#[tokio::test]
async fn a_container_takes_volumes_from_and_links_to_only_the_agent_s_container_it_checked() {
    let proxied = proxied(Identity::default());
    let mine = proxied.engine.add_container("claktory-mia_db", Some("mia"), false);
    // The fake's ids start with zeros: a prefix that names this one alone.
    let short = &mine[..mine.len() - 12];
    let body = json!({"Image": "x", "HostConfig": {"VolumesFrom": [format!("{short}:ro")], "Links": [format!("{short}:db")]}});
    let (status, answer) = call(&proxied.socket, Method::POST, "/containers/create", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    // Named as checked: a prefix forwarded as written could name another
    // container by the time the engine reads it, once the agent's is gone.
    let host = &created(&proxied.engine)["HostConfig"];
    assert_eq!(host["VolumesFrom"], json!([format!("{mine}:ro")]), "{host}");
    assert_eq!(host["Links"], json!([format!("{mine}:db")]), "{host}");
}

#[tokio::test]
async fn a_network_s_settings_never_choose_which_network_is_joined() {
    let proxied = proxied(Identity::default());
    let persons = proxied.engine.add_network("persons_default", None);
    let mine = proxied.engine.add_container("claktory-mia_web", Some("mia"), false);
    let own_net = proxied.engine.add_network("claktory-mia_net", Some("mia"));
    let body = json!({"Image": "x", "NetworkingConfig": {"EndpointsConfig": {"bridge": {"NetworkID": persons, "EndpointID": "e"}}}});
    let answer = call(&proxied.socket, Method::POST, "/containers/create", Some(body)).await;
    if answer.0 == StatusCode::CREATED {
        let sent = created(&proxied.engine);
        assert!(!sent.to_string().contains(&persons), "the person's network reached the engine: {sent}");
    } else {
        assert!(refused(&answer), "{answer:?}");
    }
    let connect = json!({"Container": mine, "EndpointConfig": {"NetworkID": persons}});
    let answer = call(&proxied.socket, Method::POST, &format!("/networks/{own_net}/connect"), Some(connect)).await;
    let reached = proxied
        .engine
        .changes()
        .into_iter()
        .filter(|request| request.path.ends_with("/connect"))
        .map(|request| request.json())
        .collect::<Vec<_>>();
    assert!(refused(&answer) || !reached.iter().any(|sent| sent.to_string().contains(&persons)), "{answer:?} {reached:?}");
}

#[tokio::test]
async fn a_folder_swapped_for_a_link_is_never_bound() {
    let proxied = proxied(Identity { rootless: true, ..Identity::default() });
    let persons = proxied.folder.with_file_name("persons");
    std::fs::create_dir_all(&persons).expect("a folder of the person's");
    std::fs::rename(&proxied.folder, proxied.folder.with_file_name("site-aside")).expect("moved aside");
    std::os::unix::fs::symlink(&persons, &proxied.folder).expect("a link in its place");
    let folder = proxied.folder.display();
    for body in [
        json!({"Image": "x", "HostConfig": {"Binds": [format!("{folder}:/src")]}}),
        json!({"Image": "x", "HostConfig": {"Mounts": [{"Type": "bind", "Source": folder.to_string(), "Target": "/src"}]}}),
    ] {
        let answer = call(&proxied.socket, Method::POST, "/containers/create", Some(body.clone())).await;
        assert!(refused(&answer), "{body}: {answer:?}");
    }
    assert!(proxied.engine.changes().is_empty(), "{:?}", proxied.engine.changes());
}

#[tokio::test]
async fn an_image_the_engine_hasn_t_got_is_never_created_from_by_name() {
    // Unchecked by name, an image of the runtime's labels could take the
    // name between the check and the create.
    let proxied = proxied(Identity::default());
    let answer = call(&proxied.socket, Method::POST, "/containers/create", Some(json!({"Image": "claktory-mia/later:1"}))).await;
    assert_eq!(answer.0, StatusCode::NOT_FOUND, "{answer:?}");
    assert!(proxied.engine.changes().is_empty(), "{:?}", proxied.engine.changes());
}

#[tokio::test]
async fn nothing_on_the_forbidden_list_reaches_the_engine() {
    let proxied = proxied(Identity { rootless: true, ..Identity::default() });
    proxied.engine.add_container("claktory-mia_web", Some("mia"), false);
    let folder = proxied.folder.display().to_string();
    let host = |settings: Value| json!({"Image": "x", "HostConfig": settings});
    let creates = [
        host(json!({"Privileged": true})),
        host(json!({"CapAdd": ["SYS_ADMIN"]})),
        host(json!({"Capabilities": ["CAP_SYS_ADMIN"]})),
        host(json!({"Devices": [{"PathOnHost": "/dev/sda", "PathInContainer": "/dev/sda", "CgroupPermissions": "rwm"}]})),
        host(json!({"DeviceRequests": [{"Driver": "nvidia", "Count": -1, "Capabilities": [["gpu"]]}]})),
        host(json!({"DeviceCgroupRules": ["a *:* rwm"]})),
        host(json!({"PidMode": "host"})),
        host(json!({"IpcMode": "host"})),
        host(json!({"UTSMode": "host"})),
        host(json!({"UsernsMode": "host"})),
        host(json!({"CgroupnsMode": "host"})),
        host(json!({"NetworkMode": "host"})),
        host(json!({"NetworkMode": "container:claktory-mia_web"})),
        host(json!({"Sysctls": {"net.ipv4.ip_forward": "1"}})),
        host(json!({"CgroupParent": "/"})),
        host(json!({"Runtime": "runc-unconfined"})),
        host(json!({"SecurityOpt": ["seccomp=unconfined"]})),
        host(json!({"SecurityOpt": ["apparmor=unconfined"]})),
        host(json!({"SecurityOpt": ["label=disable"]})),
        host(json!({"MaskedPaths": []})),
        host(json!({"ReadonlyPaths": []})),
        host(json!({"VolumeDriver": "local-persist"})),
        host(json!({"LogConfig": {"Type": "syslog", "Config": {"syslog-address": "unix:///var/run/docker.sock"}}})),
        host(json!({"LogConfig": {"Type": "json-file", "Config": {"labels-regex": "x"}}})),
        host(json!({"RestartPolicy": {"Name": "always"}})),
        host(json!({"RestartPolicy": {"Name": "unless-stopped"}})),
        host(json!({"PublishAllPorts": true})),
        host(json!({"OomScoreAdj": -1000})),
        host(json!({"Annotations": {"run.oci.keep_original_groups": "1"}})),
        host(json!({"Binds": ["/:/host"]})),
        host(json!({"Binds": [format!("{folder}/..:/up")]})),
        host(json!({"Binds": [format!("{folder}/:/src")]})),
        host(json!({"Binds": [format!("{folder}:/src:rshared")]})),
        host(json!({"Binds": ["/var/run/docker.sock:/var/run/docker.sock"]})),
        host(json!({"Mounts": [{"Type": "bind", "Source": "/etc", "Target": "/etc"}]})),
        host(json!({"Mounts": [{"Type": "bind", "Source": folder, "Target": "/src", "BindOptions": {"Propagation": "rshared"}}]})),
        host(
            json!({"Mounts": [{"Type": "volume", "Target": "/v", "VolumeOptions": {"DriverConfig": {"Name": "local", "Options": {"type": "none", "o": "bind", "device": "/"}}}}]}),
        ),
        host(json!({"Mounts": [{"Type": "npipe", "Source": "x", "Target": "/x"}]})),
        host(json!({"privileged": true})),
        json!({"Image": "x", "hostconfig": {"Privileged": true}}),
        json!({"Image": "x", "Labels": {"claktory.agent": "bo"}}),
        json!({"Image": "x", "Labels": {"run.oci.keep_original_groups": "1"}}),
    ];
    for body in creates {
        let answer = call(&proxied.socket, Method::POST, "/containers/create", Some(body.clone())).await;
        assert!(refused(&answer), "{body}: {answer:?}");
    }
    for (method, path, body) in [
        (Method::POST, "/volumes/create", json!({"Name": "claktory-mia_v", "DriverOpts": {"type": "none", "o": "bind", "device": "/"}})),
        (Method::POST, "/volumes/create", json!({"Name": "claktory-mia_v", "Driver": "local-persist"})),
        (Method::POST, "/networks/create", json!({"Name": "claktory-mia_n", "Driver": "macvlan", "Options": {"parent": "eth0"}})),
        (Method::POST, "/networks/create", json!({"Name": "claktory-mia_n", "Options": {"com.docker.network.bridge.name": "eth0"}})),
        (Method::POST, "/networks/create", json!({"Name": "claktory-mia_n", "IPAM": {"Config": [{"Subnet": "192.168.1.0/24"}]}})),
        (Method::POST, "/containers/claktory-mia_web/update", json!({"Devices": [{"PathOnHost": "/dev/mem"}]})),
        (Method::POST, "/containers/claktory-mia_web/update", json!({"CgroupParent": "/"})),
        (Method::POST, "/containers/claktory-mia_web/update", json!({"RestartPolicy": {"Name": "always"}})),
        (Method::POST, "/containers/claktory-mia_web/exec", json!({"Cmd": ["sh"], "Privileged": true})),
        (Method::POST, "/containers/claktory-mia_web/start", json!({"Binds": ["/:/host"]})),
    ] {
        let answer = call(&proxied.socket, method.clone(), path, Some(body.clone())).await;
        assert!(refused(&answer), "{method} {path} {body}: {answer:?}");
    }
    for path in [
        "/build?remote=https://example.com/x.git&t=claktory-mia/x",
        "/build?t=claktory-mia/x&networkmode=host",
        "/build?t=claktory-mia/x&cgroupparent=/",
        "/build?t=claktory-mia/x&outputs=type=local,dest=/",
        "/build?t=claktory-mia/x&version=2",
        "/build?t=claktory-mia/x&t=postgres:16",
        "/images/create?fromSrc=https://example.com/root.tar&repo=claktory-mia/x",
        "/images/create?fromImage=postgres&repo=postgres&tag=16",
        "/images/claktory-mia/x/tag?repo=postgres&tag=16",
        "/containers/create?name=claktory-mia_a&name=web",
        "/v1.39/containers/json",
        "/v4.0.0/libpod/containers/json",
        "/plugins/pull",
        "/session",
        "/grpc",
        "/secrets/create",
        "/configs/create",
        "/services/create",
        "/containers/claktory-mia_web/../../swarm/init",
        "/containers/claktory-mia_web/%2e%2e/x",
    ] {
        let answer = call(&proxied.socket, Method::POST, path, None).await;
        assert!(refused(&answer) || answer.0 == StatusCode::NOT_FOUND, "{path}: {answer:?}");
    }
    assert!(proxied.engine.changes().is_empty(), "{:?}", proxied.engine.changes());
}

#[tokio::test]
async fn every_port_is_published_on_this_computer_alone() {
    let proxied = proxied(Identity::default());
    for address in ["", "0.0.0.0", "::", "192.168.1.10"] {
        let body = json!({"Image": "x", "HostConfig": {"PortBindings": {"80/tcp": [{"HostIp": address, "HostPort": "8080"}]}}});
        let (status, answer) = call(&proxied.socket, Method::POST, "/containers/create", Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{address}: {answer}");
    }
    let sent: Vec<Value> = proxied
        .engine
        .changes()
        .into_iter()
        .filter(|request| request.path.ends_with("/containers/create"))
        .map(|request| request.json())
        .collect();
    assert_eq!(sent.len(), 4);
    for body in sent {
        assert_eq!(body["HostConfig"]["PortBindings"]["80/tcp"][0]["HostIp"], "127.0.0.1", "{body}");
    }
}
