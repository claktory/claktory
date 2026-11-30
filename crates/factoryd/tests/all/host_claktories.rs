//! What a host does with the Claktories it runs (interface 10 §2), on a
//! stand-in for Podman that keeps what it was asked in a folder: each
//! member starts only once its network's rules are loaded and read back,
//! its bootstrap file goes only into its volume, its image only as its
//! release's manifest names it, and archiving never deletes.

use std::path::{Path, PathBuf};
use std::time::Duration;

use claktory_link::document::Scope;
use claktory_link::{Key, Place, Principal};
use factory_protocol::v1::{self, client_message::Body as Request, server_message::Body};
use factoryd::computers::{deploy, org_run, worker};
use serde_json::{Value, json};

use crate::common::{Client, View, apply_request, start, temp_dir};

/// A stand-in for Podman: logs each command, and keeps volumes, running
/// containers (each run numbered), rules and loaded images as files in
/// `state/` beside it. A member whose image is `BAD` never stays up. With
/// `state/store` it names images as Docker's containerd store does, by
/// that file's id alone, and saves the image in `saved/`. With
/// `state/again-on-member` or `state/again-on-rules` a member's start, or
/// rules loaded, start its network's container again, as Podman does with
/// a stopped one.
pub(crate) const RUNTIME: &str = r#"#!/bin/bash
here="$(cd "$(dirname "$0")" && pwd)"
state="$here/state"
mkdir -p "$state/volumes" "$state/running" "$state/rules" "$state/args"
printf '%s\n' "$*" >> "$state/log"
arg() { local want="$1"; shift; while [ $# -gt 1 ]; do [ "$1" = "$want" ] && { echo "$2"; return; }; shift; done; }
next() { local n=$(( $(cat "$state/runs" 2>/dev/null || echo 0) + 1 )); echo "$n" > "$state/runs"; echo "$n"; }
again() { local net; net="$(arg --network "$@")"; next > "$state/running/${net#container:}"; }
case "$1" in
  volume)
    case "$2" in
      create) touch "$state/volumes/${@: -1}"; echo "${@: -1}" ;;
      rm) rm -f "$state/volumes/$3" ;;
    esac ;;
  load)
    touch "$state/loaded"
    if [ -f "$state/store" ]; then echo "Loaded image ID: $(cat "$state/store")"; else echo "Loaded image: sha256:x"; fi ;;
  image)
    [ -f "$state/loaded" ] || exit 1
    if [ -f "$state/store" ] && [ "${@: -1}" != "$(cat "$state/store")" ]; then exit 1; fi
    echo "${@: -1}" ;;
  save) tar -cf - -C "$here/saved" . ;;
  container)
    if [ ! -f "$state/running/${@: -1}" ]; then echo false
    elif [[ "$*" == *Pid* ]]; then echo "true $(cat "$state/running/${@: -1}") 2026-11-30 09:00:00"
    else echo true; fi ;;
  rm) rm -f "$state/running/${@: -1}" ;;
  run)
    entry="$(arg --entrypoint "$@")"
    if [ "$entry" = "/bin/sh" ]; then
      mount="$(arg --mount "$@")"; volume="${mount#*source=}"; volume="${volume%%,*}"
      cat > "$state/volumes/$volume.bootstrap"
    elif [ "$entry" = "/usr/bin/head" ]; then
      file="$(basename "${@: -1}")"
      printf '%s\n' "$@" > "$state/args/head-$file"
      mount="$(arg --mount "$@")"; volume="${mount#*source=}"; volume="${volume%%,*}"
      cat "$state/volumes/$volume.$file" || exit 1
    elif [ "$entry" = "/usr/sbin/nft" ]; then
      net="$(arg --network "$@")"; pause="${net#container:}"
      if [ "${@: -1}" = "-" ]; then
        cat > "$state/rules/$pause"
        if [ -f "$state/again-on-rules" ]; then again "$@"; fi
      else tail -n +3 "$state/rules/$pause"; fi
    else
      name="$(arg --name "$@")"
      printf '%s\n' "$@" > "$state/args/$name"
      if [ "$entry" != "/bin/sleep" ] && grep -qx "sha256:$BAD" "$state/args/$name"; then exit 0; fi
      next > "$state/running/$name"
      if [ -f "$state/again-on-member" ] && [[ "$name" != *.net ]]; then again "$@"; fi
    fi ;;
esac
exit 0
"#;

/// What `ip -j addr` says on the host: loopback, a public address and its
/// IPv6 network, and the private network.
pub(crate) const IP: &str = r#"[{"ifname":"lo","addr_info":[{"local":"127.0.0.1","prefixlen":8}]},
    {"ifname":"eth0","addr_info":[{"local":"203.0.113.9","prefixlen":24},{"local":"2001:db8::9","prefixlen":64}]},
    {"ifname":"ens10","addr_info":[{"local":"10.0.0.4","prefixlen":24}]}]"#;

pub(crate) const GOOD: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const NEWER: &str = "2222222222222222222222222222222222222222222222222222222222222222";
const BAD: &str = "3333333333333333333333333333333333333333333333333333333333333333";

fn sha256(path: &Path) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(std::fs::read(path).expect("read")).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A channel in a folder whose manifest names `image` as its release's.
pub(crate) fn channel(dir: &Path, version: &str, image: &str) -> String {
    let archive = dir.join(format!("image-{version}.tar.xz"));
    std::fs::write(&archive, format!("image {image}")).expect("archive");
    let tarball = dir.join("mac.tar.gz");
    std::fs::write(&tarball, "mac").expect("tarball");
    let manifest = json!({
        "version": version,
        "url": format!("file://{}", tarball.display()),
        "sha256": sha256(&tarball),
        "size": 3,
        "image": {format!("linux-{}", std::env::consts::ARCH): {
            "url": format!("file://{}", archive.display()),
            "sha256": sha256(&archive),
            "size": std::fs::metadata(&archive).expect("size").len(),
            "id": format!("sha256:{image}"),
        }},
    });
    let path = dir.join(format!("latest-{version}.json"));
    std::fs::write(&path, manifest.to_string()).expect("manifest");
    format!("file://{}", path.display())
}

pub(crate) fn state(runtime: &Path) -> PathBuf {
    runtime.parent().expect("folder").join("state")
}

pub(crate) fn log(runtime: &Path) -> Vec<String> {
    std::fs::read_to_string(state(runtime).join("log")).unwrap_or_default().lines().map(str::to_owned).collect()
}

fn running(runtime: &Path, container: &str) -> bool {
    state(runtime).join("running").join(container).exists()
}

/// The containers the runtime's log shows run detached (members and their
/// networks' containers), named starting with `prefix`: each one's name,
/// the word after `--name`.
fn run_named(lines: &[String], prefix: &str) -> Vec<String> {
    lines
        .iter()
        .filter(|line| line.starts_with("run --detach "))
        .filter_map(|line| line.split(' ').skip_while(|word| *word != "--name").nth(1))
        .filter(|name| name.starts_with(prefix))
        .map(str::to_owned)
        .collect()
}

fn args(runtime: &Path, container: &str) -> Vec<String> {
    std::fs::read_to_string(state(runtime).join("args").join(container)).unwrap_or_default().lines().map(str::to_owned).collect()
}

fn after<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
    args.windows(2).filter(|pair| pair[0] == flag).map(|pair| pair[1].as_str()).collect()
}

/// The stand-in runtime is the whole test binary's: one test uses it at a
/// time.
pub(crate) static ONE_RUNTIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn ask(factory: &factoryd::Factory, op: Value) -> Result<Value, String> {
    deploy::ask_for_test(factory, "rack-one", op).await
}

fn image(version: &str, id: &str) -> Value {
    json!({"version": version, "id": format!("sha256:{id}")})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_host_starts_a_claktory_only_inside_its_rules_and_archives_without_deleting() {
    let _one = ONE_RUNTIME.lock().await;
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let relay = "http://127.0.0.1:9/";
    let relays = v1::SetRemoteAccess { relays: vec![relay.into()], set_relays: true, ..Default::default() };
    assert!(matches!(apply_request(&mut client, &mut view, Request::SetRemoteAccess(relays)).await, Body::Ack(_)));
    worker::set_network_for_test(vec![relay.into()], |builder| builder);

    let runtime = dir.join("runtime/podman");
    std::fs::create_dir_all(runtime.parent().expect("folder")).expect("folder");
    std::fs::write(&runtime, RUNTIME.replace("$BAD", BAD)).expect("runtime");
    std::fs::set_permissions(&runtime, std::os::unix::fs::PermissionsExt::from_mode(0o755)).expect("executable");
    let seccomp = dir.join("seccomp.json");
    std::fs::write(&seccomp, "{}").expect("profile");
    let releases = dir.join("releases");
    std::fs::create_dir_all(&releases).expect("releases");
    let first = channel(&releases, "v0.1.40", GOOD);
    // The host's own addresses unreadable: nothing starts.
    deploy::set_runtime_for_test(runtime.clone(), seccomp.clone(), first.clone(), Duration::from_millis(500), "");

    let add = Request::AddComputer(v1::AddComputer { name: "Rack one".into(), role: v1::ComputerRole::Host.into(), ..Default::default() });
    let Body::ComputerJoin(join) = apply_request(&mut client, &mut view, add).await else { panic!("a join code") };
    let there = dir.join(&join.computer_id);
    worker::join(&there, join.command.lines().nth(1).expect("code")).await.expect("joined");
    let joining = factoryd::computers::link_for_test(&factory, "rack-one");
    std::fs::write(there.join("host.json"), r#"{"private_address":"10.0.0.4","private_prefix":24,"resolver":"10.0.0.2"}"#).expect("settings");
    let worker = {
        let there = there.clone();
        tokio::spawn(async move { worker::run(&there).await })
    };
    view.follow(&mut client, |view| {
        view.workspace.computers.iter().any(|computer| computer.id == "rack-one" && computer.state() == v1::ComputerState::Connected)
            && factoryd::computers::link_for_test(&factory, "rack-one").is_some_and(|link| Some(link) != joining)
    })
    .await;

    let unread = json!({"op": "create", "body": {"name": "Ana", "image": image("v0.1.40", GOOD), "size": "light", "bootstrap": "{}"}});
    let refused = ask(&factory, unread).await.expect_err("no addresses, no start");
    assert_eq!(refused, "This host's own addresses couldn't be read (ip -j addr), so no Claktory starts there: install iproute2.");
    assert!(!log(&runtime).iter().any(|line| line.contains("--detach")), "{:#?}", log(&runtime));
    deploy::set_runtime_for_test(runtime.clone(), seccomp.clone(), first, Duration::from_millis(500), IP);

    // Made: its volume, its bootstrap file in it, its network, the rules
    // read back, then it, in that order.
    let bootstrap = r#"{"v":1,"kind":"claktory member bootstrap","token":"never-in-an-argument"}"#;
    let create = json!({"op": "create", "body": {"name": "Ana", "image": image("v0.1.40", GOOD), "size": "light", "bootstrap": bootstrap}});
    let created = ask(&factory, create).await.expect("created");
    assert_eq!(created["kind"], "created", "{created}");
    let id = created["body"]["id"].as_str().expect("an id").to_owned();
    assert!(id.starts_with("ana-"), "{id}");
    assert_eq!(created["body"]["address"], "10.0.0.4:7501");
    let (member, pause) = (format!("claktory-{id}"), format!("claktory-{id}.net"));
    let lines = log(&runtime);
    let at = |needle: &str| lines.iter().position(|line| line.contains(needle)).unwrap_or_else(|| panic!("{needle} in {lines:#?}"));
    assert!(at("volume create") < at("/bin/sh"), "the volume, then its bootstrap file");
    assert!(at(&format!("--name {pause}")) < at("-f -"), "the network, then its rules");
    assert!(at("-f -") < at("list table inet claktory"), "the rules read back");
    for (rules, step) in [(at("-f -"), "load"), (at("list table inet claktory"), "read")] {
        let labels = format!("--label claktory.rules={id} --label claktory.rules.step={step} ");
        assert!(lines[rules].contains(&labels), "whose rules, which step: {}", lines[rules]);
    }
    assert!(at("list table inet claktory") < at(&format!("--name {member} ")), "only then the member");
    assert!(!lines.iter().any(|line| line.contains("never-in-an-argument")), "the bootstrap file is never an argument");
    let written = std::fs::read_to_string(state(&runtime).join(format!("volumes/claktory-{id}.bootstrap"))).expect("written");
    assert_eq!(written, bootstrap);
    let started = args(&runtime, &member);
    assert_eq!(after(&started, "--env"), ["FACTORY_BOOTSTRAP=/home/claktory/bootstrap.json"]);
    assert_eq!(after(&started, "--security-opt"), ["no-new-privileges".to_owned(), format!("seccomp={}", seccomp.display())]);
    assert_eq!(after(&started, "--network"), [format!("container:{pause}")]);
    assert_eq!(after(&args(&runtime, &pause), "--dns"), ["10.0.0.2"]);
    assert_eq!(after(&args(&runtime, &pause), "--security-opt"), ["no-new-privileges".to_owned(), format!("seccomp={}", seccomp.display())]);
    assert!(running(&runtime, &member) && running(&runtime, &pause));
    let rules = std::fs::read_to_string(state(&runtime).join("rules").join(&pause)).expect("rules");
    for drop in ["ip daddr 169.254.0.0/16 drop", "ip daddr 10.0.0.0/24 drop", "ip daddr 203.0.113.9 drop", "ip6 daddr 2001:db8::/64 drop"] {
        assert!(rules.contains(drop), "{drop} in {rules}");
    }

    // The door's state and the endpoint it wrote, and nothing else of its
    // volume: read by a container with no network and no capability, the
    // volume read-only; anything but one of the four words is unknown, and
    // anything but 64 lower-case hex no endpoint.
    let status = || ask(&factory, json!({"op": "status", "body": {"id": id}}));
    let says = |door: &str, endpoint: &str| json!({"kind": "status", "body": {"door": door, "endpoint": endpoint}});
    assert_eq!(status().await.expect("asked"), says("unknown", ""), "nothing written yet");
    let said = state(&runtime).join(format!("volumes/claktory-{id}.door-state"));
    for (written, read) in [("none", "none"), ("claimed_ok", "claimed_ok"), ("claimed_by_other", "claimed_by_other"), ("expired", "expired")] {
        std::fs::write(&said, written).expect("written");
        assert_eq!(status().await.expect("asked"), says(read, ""));
    }
    for written in ["claimed_ok\n".to_owned(), "Claimed_OK".to_owned(), "x".repeat(65), "claimed_ok; and more".to_owned()] {
        std::fs::write(&said, &written).expect("written");
        assert_eq!(status().await.expect("asked"), says("unknown", ""), "{written:?}");
    }
    let wrote = state(&runtime).join(format!("volumes/claktory-{id}.endpoint"));
    let member_endpoint = "ab".repeat(32);
    for written in ["AB".repeat(32), format!("{member_endpoint}\n"), "ab".repeat(33), "not hex".to_owned()] {
        std::fs::write(&wrote, &written).expect("written");
        assert_eq!(status().await.expect("asked"), says("unknown", ""), "{written:?}");
    }
    std::fs::write(&wrote, &member_endpoint).expect("written");
    assert_eq!(status().await.expect("asked"), says("unknown", &member_endpoint));
    for (file, path) in [("door-state", "/home/claktory/.factory/door-state"), ("endpoint", "/home/claktory/.factory/remote/endpoint")] {
        let reader = args(&runtime, &format!("head-{file}"));
        assert_eq!(after(&reader, "--network"), ["none"]);
        assert_eq!(after(&reader, "--user"), ["1000:1000"]);
        assert!(reader.contains(&"--cap-drop=ALL".to_owned()) && reader.contains(&"--read-only".to_owned()));
        assert_eq!(after(&reader, "--mount"), [format!("type=volume,source=claktory-{id},target=/home/claktory,readonly")]);
        assert_eq!(reader.last().map(String::as_str), Some(path));
    }

    // A new home that isn't a Claktory this host runs, or is this one:
    // nothing changes.
    let home_before = std::fs::read(there.join("home.json")).expect("home");
    let not_ours = "it doesn't run that Claktory.";
    let not_one = ask(&factory, json!({"op": "rehome", "body": {"endpoint": "not-an-endpoint", "relays": []}})).await;
    assert_eq!(not_one.expect_err("refused"), not_ours);
    let elsewhere = ask(&factory, json!({"op": "rehome", "body": {"endpoint": "cd".repeat(32), "relays": []}})).await;
    assert_eq!(elsewhere.expect_err("refused"), not_ours, "an endpoint no member of it wrote");
    let here: Value = serde_json::from_slice(&home_before).expect("home");
    let home_endpoint = here["endpoint"].as_str().expect("its home").to_owned();
    std::fs::write(&wrote, &home_endpoint).expect("written");
    let same = ask(&factory, json!({"op": "rehome", "body": {"endpoint": home_endpoint, "relays": []}})).await;
    assert_eq!(same.expect_err("refused"), "This host's home is that Claktory already.");
    assert_eq!(std::fs::read(there.join("home.json")).expect("home"), home_before);

    // An image its release doesn't name isn't run.
    let other = json!({"op": "create", "body": {"name": "Bo", "image": image("v0.1.40", NEWER), "size": "light", "bootstrap": "{}"}});
    let refused = ask(&factory, other).await.expect_err("not the release's");
    assert_eq!(refused, "Claktory v0.1.40's release names another image than the one asked for.");

    // The organization's addresses: only those on a member's port go in.
    let entries = json!({"op": "directory", "body": {"entries": ["10.0.0.9:7502", "10.0.0.6:5432"]}});
    ask(&factory, entries).await.expect("directory");
    let rules = std::fs::read_to_string(state(&runtime).join("rules").join(&pause)).expect("rules");
    assert!(rules.contains("ip daddr 10.0.0.9 th dport 7502 accept"), "{rules}");
    assert!(!rules.contains("5432"), "{rules}");

    // Resized: started again at the new size, its rules first.
    ask(&factory, json!({"op": "resize", "body": {"id": id, "size": "standard"}})).await.expect("resized");
    assert_eq!(after(&args(&runtime, &member), "--memory"), ["4096m"]);
    let rename = json!({"op": "rename", "body": {"id": id, "name": "Ana's"}});
    ask(&factory, rename).await.expect("renamed");

    // Archived: stopped, its volume kept; then brought back.
    ask(&factory, json!({"op": "archive", "body": {"id": id}})).await.expect("archived");
    assert!(!running(&runtime, &member) && !running(&runtime, &pause));
    assert!(state(&runtime).join(format!("volumes/claktory-{id}")).exists(), "never a delete");
    assert!(!log(&runtime).iter().any(|line| line.starts_with("volume rm")), "{:#?}", log(&runtime));
    deploy::list_all_for_test(factory.clone()).await;
    let shown = |view: &View| -> Vec<(String, v1::HostedClaktoryState)> {
        let rack = view.workspace.computers.iter().find(|computer| computer.id == "rack-one");
        rack.map(|rack| rack.claktories.iter().map(|hosted| (hosted.name.clone(), hosted.state())).collect()).unwrap_or_default()
    };
    view.follow(&mut client, |view| !shown(view).is_empty()).await;
    assert_eq!(shown(&view), [("Ana's".to_owned(), v1::HostedClaktoryState::Archived)]);
    let before = log(&runtime).len();
    ask(&factory, json!({"op": "unarchive", "body": {"id": id}})).await.expect("unarchived");
    let again = log(&runtime)[before..].to_vec();
    let rules_at = again.iter().position(|line| line.contains("-f -")).expect("rules loaded again");
    let member_at = again.iter().position(|line| line.contains(&format!("--name {member} "))).expect("started again");
    assert!(rules_at < member_at, "{again:#?}");
    assert!(running(&runtime, &member));

    // An update that doesn't stay up: the image before comes back.
    let bad = channel(&releases, "v0.1.41", BAD);
    deploy::set_runtime_for_test(runtime.clone(), seccomp.clone(), bad, Duration::from_millis(500), IP);
    let refused = ask(&factory, json!({"op": "update", "body": {"id": id, "image": image("v0.1.41", BAD)}})).await.expect_err("rolled back");
    assert!(refused.starts_with("The new version didn't start, so it runs its old one again"), "{refused}");
    assert_eq!(args(&runtime, &member).last().map(String::as_str), Some(format!("sha256:{GOOD}").as_str()));
    assert!(running(&runtime, &member));
    let newer = channel(&releases, "v0.1.42", NEWER);
    deploy::set_runtime_for_test(runtime.clone(), seccomp.clone(), newer, Duration::from_millis(500), IP);
    ask(&factory, json!({"op": "update", "body": {"id": id, "image": image("v0.1.42", NEWER)}})).await.expect("updated");
    assert_eq!(args(&runtime, &member).last().map(String::as_str), Some(format!("sha256:{NEWER}").as_str()));

    // Its network's container started again as a member starts, or as its
    // rules change (Podman starts a stopped one anything joins, with no
    // rules): it isn't left running.
    std::fs::write(state(&runtime).join("again-on-member"), "").expect("again");
    let cy = json!({"op": "create", "body": {"name": "Cy", "image": image("v0.1.42", NEWER), "size": "light", "bootstrap": "{}"}});
    let refused = ask(&factory, cy).await.expect_err("its network started again");
    assert_eq!(refused, "Its network started again while its rules were put in place, so it may have none: it was stopped.");
    let cy_left: Vec<_> = std::fs::read_dir(state(&runtime).join("running")).expect("running").flatten().filter(|entry| entry.file_name().to_string_lossy().starts_with("claktory-cy-")).collect();
    assert!(cy_left.is_empty(), "{cy_left:?}");
    std::fs::remove_file(state(&runtime).join("again-on-member")).expect("again");
    std::fs::write(state(&runtime).join("again-on-rules"), "").expect("again");
    let before = log(&runtime).len();
    let dee = json!({"op": "create", "body": {"name": "Dee", "image": image("v0.1.42", NEWER), "size": "light", "bootstrap": "{}"}});
    let refused = ask(&factory, dee).await.expect_err("its network started again before it started");
    assert_eq!(refused, "Its network started again while its rules were put in place, so it wasn't started.");
    let tried = log(&runtime)[before..].to_vec();
    assert!(tried.iter().any(|line| line.contains("-f -")), "{tried:#?}");
    assert!(run_named(&log(&runtime)[..before], "claktory-ana-").iter().any(|name| !name.ends_with(".net")), "a member's start is one this finds");
    let dee = run_named(&tried, "claktory-dee-");
    assert!(dee.len() == 1 && dee[0].ends_with(".net"), "only its network started: {dee:?}");
    let refused = ask(&factory, json!({"op": "directory", "body": {"entries": ["10.0.0.9:7502"]}})).await.expect_err("stopped");
    assert!(refused.ends_with("Its network started again while its rules were put in place, so it may have none: it was stopped."), "{refused}");
    assert!(!running(&runtime, &member) && !running(&runtime, &pause));
    std::fs::remove_file(state(&runtime).join("again-on-rules")).expect("again");
    ask(&factory, json!({"op": "resize", "body": {"id": id, "size": "light"}})).await.expect("started again");
    assert!(running(&runtime, &member));

    // A store that names images otherwise (Docker's containerd store): the
    // image runs by the store's id only once the store's own saved copy
    // shows the config the release signs, and only while it still has it.
    let config = br#"{"architecture":"amd64","rootfs":{"type":"layers","diff_ids":[]}}"#;
    let signed = {
        use sha2::Digest;
        sha2::Sha256::digest(config).iter().map(|byte| format!("{byte:02x}")).collect::<String>()
    };
    let saved = runtime.parent().expect("folder").join("saved");
    std::fs::create_dir_all(saved.join("blobs/sha256")).expect("saved");
    std::fs::write(saved.join("blobs/sha256").join(&signed), config).expect("config");
    std::fs::write(saved.join("manifest.json"), json!([{"Config": format!("blobs/sha256/{signed}"), "Layers": []}]).to_string()).expect("manifest");
    let local = format!("sha256:{}", "4".repeat(64));
    std::fs::write(state(&runtime).join("store"), &local).expect("store");
    std::fs::remove_file(state(&runtime).join("loaded")).expect("loaded");
    let stored = channel(&releases, "v0.1.43", &signed);
    deploy::set_runtime_for_test(runtime.clone(), seccomp.clone(), stored, Duration::from_millis(500), IP);
    ask(&factory, json!({"op": "update", "body": {"id": id, "image": image("v0.1.43", &signed)}})).await.expect("updated in that store");
    assert_eq!(args(&runtime, &member).last().map(String::as_str), Some(local.as_str()));
    let kept: Value = serde_json::from_slice(&std::fs::read(there.join("host/members.json")).expect("records")).expect("records");
    assert_eq!(kept["images"], json!([{"version": "v0.1.43", "config": format!("sha256:{signed}"), "local": local}]));
    let other = "5".repeat(64);
    let unsigned = channel(&releases, "v0.1.44", &other);
    deploy::set_runtime_for_test(runtime.clone(), seccomp.clone(), unsigned, Duration::from_millis(500), IP);
    let refused = ask(&factory, json!({"op": "update", "body": {"id": id, "image": image("v0.1.44", &other)}})).await.expect_err("another config");
    assert_eq!(refused, "Claktory v0.1.44's image didn't load as the one its release names.");
    assert_eq!(args(&runtime, &member).last().map(String::as_str), Some(local.as_str()));
    std::fs::write(state(&runtime).join("store"), format!("sha256:{other}")).expect("store");
    let refused = ask(&factory, json!({"op": "resize", "body": {"id": id, "size": "light"}})).await.expect_err("its image isn't the one kept");
    assert!(refused.contains("Claktory's image isn't on this host as its release names it"), "{refused}");
    std::fs::write(state(&runtime).join("store"), &local).expect("store");
    ask(&factory, json!({"op": "resize", "body": {"id": id, "size": "light"}})).await.expect("its kept image again");
    assert_eq!(args(&runtime, &member).last().map(String::as_str), Some(local.as_str()));

    // Under Docker with AppArmor on and Claktory's profile not loaded:
    // nothing starts, never on Docker's own profile.
    deploy::set_docker_for_test(Some(false));
    let before = log(&runtime).len();
    let refused = ask(&factory, json!({"op": "resize", "body": {"id": id, "size": "light"}})).await.expect_err("no profile, no start");
    assert!(refused.contains("Claktory's profile for its Claktories (claktory-member) isn't loaded"), "{refused}");
    let tried = log(&runtime)[before..].to_vec();
    assert!(!tried.iter().any(|line| line.contains("--detach")), "{tried:#?}");
    deploy::set_docker_for_test(Some(true));
    ask(&factory, json!({"op": "resize", "body": {"id": id, "size": "light"}})).await.expect("resized under Docker");
    assert!(after(&args(&runtime, &member), "--security-opt").contains(&"apparmor=claktory-member"));

    // Moved to the organization's Claktory it runs, whose bootstrap named
    // it: welcomed there with its own key, and only then is its new home
    // kept, in one write.
    let door = crate::org_door::stand_in(Vec::new()).await;
    let host_key = std::fs::read_to_string(there.join("key")).expect("the worker's key");
    let host_key = Key::from_hex(host_key.trim()).expect("hex");
    let host_key = iroh::SecretKey::from_bytes(&host_key.0).public().to_string();
    let (org, mut org_client, mut org_view) = org_claktory(&dir.join("org"), &door.url, &host_key).await;
    let org_endpoint = factoryd::remote::secret_key(org.home()).expect("its key").public();
    let (_, addresses) = reached(&org).await;
    worker::find_for_test(addresses.iter().fold(iroh::EndpointAddr::new(org_endpoint), |at, address| {
        at.with_ip_addr(address.parse().expect("an address"))
    }));
    let org_endpoint = org_endpoint.to_string();
    std::fs::write(&wrote, &org_endpoint).expect("written");
    let link = crate::org_door::stand_in(vec![
        (200, link_answer(json!("cd".repeat(32)))),
        (200, link_answer(json!([org_endpoint]))),
        (200, link_answer(json!(org_endpoint.to_uppercase()))),
        (200, link_answer(json!(org_endpoint))),
        (200, link_answer(json!(org_endpoint))),
    ])
    .await;
    let hosts = ["rack-one".to_owned()];
    let hand_over = || org_run::hand_over_for_test(&factory, &link.url, &hosts, &id);
    let unchanged = || {
        assert_eq!(std::fs::read(there.join("home.json")).expect("home"), home_before);
        let beside: Vec<String> = std::fs::read_dir(&there)
            .expect("its folder")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("home.") && name != "home.json")
            .collect();
        assert!(beside.is_empty(), "nothing half written beside it: {beside:?}");
    };

    // The organization's link names another Claktory than the one the host
    // runs: no host is asked to move, and this Claktory keeps them all.
    let other = hand_over().await.expect_err("not the one started");
    assert!(other.starts_with("Your organization's address points to a different Claktory than the one started on your server"), "{other}");
    unchanged();
    let listed = ask(&factory, json!({"op": "list"})).await.expect("still this Claktory's");
    assert_eq!(listed["kind"], "listed", "{listed}");
    // Nor when it names it otherwise than as one endpoint in lower-case hex.
    let list = hand_over().await.expect_err("a list");
    assert_eq!(list, "The organization's link didn't answer as a door.");
    let upper = hand_over().await.expect_err("upper-case");
    assert_eq!(upper, "The organization's link doesn't name exactly one Claktory to join.");
    unchanged();

    // Stopped once welcomed, before its new home is kept, as a worker
    // killed there would be: the home it had is kept whole, nothing half
    // written beside it, and that home still drives it.
    worker::stop_next_move_for_test(&there);
    assert!(!hand_over().await.expect("asked"), "it didn't move");
    unchanged();
    let listed = ask(&factory, json!({"op": "list"})).await.expect("still this Claktory's");
    assert_eq!(listed["kind"], "listed", "{listed}");

    // Asked again: kept, this Claktory lets go of it, and its worker starts
    // again with its new home, which shows it connected.
    assert!(hand_over().await.expect("asked"), "it moved");
    let ended = tokio::time::timeout(Duration::from_secs(30), worker).await.expect("the worker ends to start again");
    assert_eq!(ended.expect("ran").expect_err("ended"), "The worker stopped.");
    let home: Value = serde_json::from_slice(&std::fs::read(there.join("home.json")).expect("home")).expect("json");
    assert_eq!(home["endpoint"], json!(org_endpoint));
    assert_eq!(home["role"], "host");
    let computer = home["computer"].as_str().expect("its computer there").to_owned();
    view.follow(&mut client, |view| !view.workspace.computers.iter().any(|row| row.id == "rack-one")).await;
    factoryd::sandbox::worker_namespace_refused_for_test(&there, true);
    let worker = {
        let there = there.clone();
        tokio::spawn(async move { worker::run(&there).await })
    };
    org_view
        .follow(&mut org_client, |view| {
            view.workspace.computers.iter().any(|row| {
                row.id == computer && row.role() == v1::ComputerRole::Host && row.state() == v1::ComputerState::Connected
            }) && factoryd::computers::link_for_test(&org, &computer).is_some()
        })
        .await;
    // While the organization's Claktory contains agents' commands, a host
    // that can't contain them still runs its Claktories: they start no
    // agent's command there.
    factoryd::sandbox::turn_on_for_test(&org);
    let listed = deploy::ask_for_test(&org, &computer, json!({"op": "list"})).await.expect("a host's Claktory ops need no containment");
    assert_eq!(listed["kind"], "listed", "{listed}");
    // The door lets it through the organization's relays.
    let listed = || door.got.lock().unwrap().iter().any(|push| push.body["endpoints"].as_array().is_some_and(|keys| keys.contains(&json!(host_key))));
    for _ in 0..200 {
        if listed() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(listed(), "the door's lists name the host");

    // Removed there: the next lists don't name it.
    let pushed = door.got.lock().unwrap().len();
    let remove = Request::RemoveComputer(v1::RemoveComputer { computer_id: computer.clone() });
    assert!(matches!(apply_request(&mut org_client, &mut org_view, remove).await, Body::Ack(_)));
    let unlisted = || {
        door.got.lock().unwrap()[pushed..]
            .iter()
            .any(|push| push.body["endpoints"].as_array().is_some_and(|keys| !keys.contains(&json!(host_key))))
    };
    for _ in 0..200 {
        if unlisted() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(unlisted(), "a removed host's relay admission goes with it");

    worker.abort();
    let _ = worker.await;
}

/// What an organization's link answers, as claktory-link serves it, naming
/// `enroll` as the Claktory to join.
fn link_answer(enroll: Value) -> Value {
    let answer = claktory_link::door::LinkAnswer {
        v: 1,
        relays: vec!["https://relay.acme.example/".to_owned()],
        lookup: Some("https://door.acme.example/o/1/pkarr".to_owned()),
        door: Some("https://door.acme.example/o/1/door/".to_owned()),
        org: Some("b3JnLWtleS1mb3ItdGhlLWxpbmstYW5zd2VyLXRlc3Q".to_owned()),
        enroll: Some(String::new()),
        name: Some("Acme".to_owned()),
        domain: Some("acme.example".to_owned()),
        google: [("apple".to_owned(), "1.apps.googleusercontent.com".to_owned())].into(),
    };
    let mut answer = serde_json::to_value(answer).expect("json");
    answer["enroll"] = enroll;
    answer
}

/// A Claktory with organizations on, started from an org bootstrap file
/// whose door is `door` and whose hosts are `host`; its tunnel answering.
async fn org_claktory(dir: &Path, door: &str, host: &str) -> (std::sync::Arc<factoryd::Factory>, Client, View) {
    let mut config = factoryd::config::Config::default();
    config.org.enabled = true;
    std::fs::create_dir_all(dir.join("home")).expect("home");
    std::fs::write(dir.join("home/config.json"), config.to_json(&dir.join("home")).expect("json")).expect("config");
    let (addr, factory) = start(dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let relays = v1::SetRemoteAccess { relays: vec!["http://127.0.0.1:9/".into()], set_relays: true, ..Default::default() };
    assert!(matches!(apply_request(&mut client, &mut view, Request::SetRemoteAccess(relays)).await, Body::Ack(_)));
    let file = json!({"v": 1, "role": "org", "name": "Urcompany",
        "door": {"v": 1, "link": "https://urcompany.example/join", "relays": ["http://127.0.0.1:9/"],
            "lookup": "https://lookup.example/pkarr", "door": door, "claim": "Y2xhaW0"},
        "admins": ["cto@urcompany.com"], "admission": {"emails": [], "domains": ["urcompany.com"]},
        "google": {"client_ids": ["client.apps.googleusercontent.com"]},
        "devices": {"per_person": 3, "approval": "after_first"}, "hosts": [host]});
    let path = dir.join("bootstrap.json");
    std::fs::write(&path, file.to_string()).expect("written");
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).expect("0600");
    factoryd::org::bootstrap::at_start(&factory, Some(path)).await.expect("started from it");
    // Its owner sees and removes its hosts.
    let here = Key(*factoryd::remote::secret_key(factory.home()).expect("key").public().as_bytes());
    let scope = Scope::Place(Place::Claktory(here));
    let mut grants = factoryd::feed::document_for_tests(&factory, "grants", &scope).unwrap_or_else(|| json!({"grants": []}));
    let (owner, place) = (Principal::owner_of(here).to_string(), format!("claktory:{}", here.hex()));
    for permission in ["enter", "custody", "org.deploy.write"] {
        grants["grants"].as_array_mut().expect("grants").push(json!({"who": owner, "permission": permission, "place": place}));
    }
    factoryd::feed::publish(&factory, "grants", scope, grants).expect("granted");
    (factory, client, view)
}

async fn reached(factory: &factoryd::Factory) -> (Vec<String>, Vec<String>) {
    for _ in 0..300 {
        let reached = factoryd::link::reached_for_tests(factory);
        if !reached.1.is_empty() {
            return reached;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the tunnel never said where it is");
}
