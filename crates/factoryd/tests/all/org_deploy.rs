//! Deploying the organization's Claktories from the org app (interface 10
//! §3): `deploy` answers an id at once and the host is asked afterwards;
//! the deploy token and the bootstrap file go to the host alone, never
//! into an answer, History or an argument there; a host's refusal forgets
//! the token, so the organization's one chat place isn't held by a
//! Claktory that was never made.

use std::path::{Path, PathBuf};
use std::time::Duration;

use claktory_link::document::Scope;
use factory_protocol::v1::{self, client_message::Body as Request, server_message::Body};
use factoryd::computers::{deploy, worker};
use factoryd::feed;
use serde_json::{Value, json};

use crate::common::{Client, View, apply_request, temp_dir};
use crate::host_claktories::{GOOD, IP, ONE_RUNTIME, RUNTIME, channel, log, state};
use crate::org_apps::{Org, go, open_people, org, surface_of};

/// The org Claktory's directory, listing it where its tunnel is.
async fn listed(org: &Org) {
    let factory = &org.claktory.factory;
    let mut addresses = Vec::new();
    for _ in 0..300 {
        addresses = factoryd::link::reached_for_tests(factory).1;
        if !addresses.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!addresses.is_empty(), "the tunnel never said where it is");
    let here = org.claktory.here.hex();
    let directory = json!({"name": "Urcompany", "places": [{"id": here, "name": "Urcompany", "role": "org", "addresses": addresses, "archived": false}]});
    feed::publish(factory, "directory", Scope::Everyone, directory).expect("directory");
}

/// The host "rack-one" joined to the org Claktory, its runtime the
/// stand-in in `dir`, and unable to contain agents' commands while the org
/// Claktory contains them: a deploy starts none there, so it doesn't
/// matter. The runtime's path and the worker.
async fn host(org: &Org, dir: &Path) -> (PathBuf, PathBuf, String, tokio::task::JoinHandle<Result<std::convert::Infallible, String>>) {
    let (mut client, workspace, _) = Client::connect(org.claktory.addr).await;
    let mut view = View { workspace, ..View::default() };
    worker::set_network_for_test(vec!["http://127.0.0.1:9/".into()], |builder| builder);
    let runtime = dir.join("runtime/podman");
    std::fs::create_dir_all(runtime.parent().expect("folder")).expect("folder");
    std::fs::write(&runtime, RUNTIME.replace("$BAD", "none")).expect("runtime");
    std::fs::set_permissions(&runtime, std::os::unix::fs::PermissionsExt::from_mode(0o755)).expect("executable");
    let seccomp = dir.join("seccomp.json");
    std::fs::write(&seccomp, "{}").expect("profile");
    let releases = dir.join("releases");
    std::fs::create_dir_all(&releases).expect("releases");
    let release = channel(&releases, "v0.1.40", GOOD);
    deploy::set_runtime_for_test(runtime.clone(), seccomp.clone(), release.clone(), Duration::from_millis(500), IP);

    let add = Request::AddComputer(v1::AddComputer { name: "Rack one".into(), role: v1::ComputerRole::Host.into(), ..Default::default() });
    let Body::ComputerJoin(join) = apply_request(&mut client, &mut view, add).await else { panic!("a join code") };
    let there = dir.join(&join.computer_id);
    worker::join(&there, join.command.lines().nth(1).expect("code")).await.expect("joined");
    factoryd::sandbox::worker_available_for_test(&std::fs::canonicalize(&there).expect("its folder"));
    let factory = &org.claktory.factory;
    let joining = factoryd::computers::link_for_test(factory, "rack-one");
    std::fs::write(there.join("host.json"), r#"{"private_address":"10.0.0.4","private_prefix":24,"resolver":"10.0.0.2"}"#)
        .expect("settings");
    factoryd::sandbox::worker_namespace_refused_for_test(&there, true);
    let there_now = there.clone();
    let worker = tokio::spawn(async move { worker::run(&there).await });
    view.follow(&mut client, |view| {
        let connected =
            view.workspace.computers.iter().any(|computer| computer.id == "rack-one" && computer.state() == v1::ComputerState::Connected);
        connected && factoryd::computers::link_for_test(factory, "rack-one").is_some_and(|link| Some(link) != joining)
    })
    .await;
    factoryd::sandbox::turn_on_for_test(factory);
    let read = json!({
        "asker": "rivet",
        "places": {"cwd": there_now, "extra_dirs": [], "read_only": [], "denied": []},
        "op": {"op": "read_opened", "path": there_now.join("host.json")},
    });
    let refused = factoryd::computers::files_for_test(factory, "rack-one", read).await;
    assert_eq!(refused["error"]["error"], "offline", "what runs for an agent there is refused: {refused}");
    (runtime, seccomp, release, worker)
}

/// What `deploys` says of the deploy named `name`, once it's no longer
/// asking.
async fn settled(org: &Org, name: &str) -> String {
    for _ in 0..400 {
        let said = org.ask("ivo", "deploys").await;
        let rest = said.strip_prefix("deploys ").unwrap_or_else(|| panic!("{said}"));
        if let Some(line) = rest.split('|').find(|line| line.starts_with(&format!("{name} ")))
            && !line.starts_with(&format!("{name} Asking"))
        {
            return line.to_owned();
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{name} never left asking: {}", org.ask("ivo", "deploys").await);
}

/// Ana, a person, asks the org app `what` in its view: its answer.
async fn as_ana(org: &Org, what: &str) -> String {
    as_person(org, "ana", what).await
}

/// `who`, a person, asks the org app `what` in its view, on their phone.
pub(crate) async fn as_person(org: &Org, who: &str, what: &str) -> String {
    let viewer = org.claktory.factory.app_viewer_of_for_test(&format!("{who}-phone"), org.person(who));
    asked_in_view(org, &viewer, what).await
}

/// The org app's answer to `what`, asked in its view on `ana`.
pub(crate) async fn asked_in_view(org: &Org, ana: &factoryd::apps::ViewerForTest, what: &str) -> String {
    let factory = &org.claktory.factory;
    let surface = surface_of(ana.open(factory, &open_people())).surface_id;
    org.stand.wait_for(|line| line.starts_with(&format!("open {surface}"))).await;
    let before = org.stand.log().len();
    assert!(matches!(ana.act(factory, &go(&surface, json!({"ask": what}))), Body::Ack(_)));
    let line = org.stand.wait_for_after(before, |line| line.starts_with(&format!("action {surface}"))).await;
    let said = line.split_once(" said: ").and_then(|(_, rest)| rest.rsplit_once("; here: ")).map(|(said, _)| said.to_owned());
    said.unwrap_or_else(|| panic!("{line}"))
}

/// The bootstrap files the host wrote into its volumes.
fn bootstraps(runtime: &Path) -> Vec<Value> {
    let volumes = state(runtime).join("volumes");
    let mut files: Vec<Value> = std::fs::read_dir(volumes)
        .map(|entries| entries.flatten().map(|entry| entry.path()).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|path| path.extension().is_some_and(|extension| extension == "bootstrap"))
        .map(|path| serde_json::from_slice(&std::fs::read(path).expect("read")).expect("JSON"))
        .collect();
    files.sort_by_key(|file| file["role"].as_str().unwrap_or_default().to_owned());
    files
}

/// Whether the bootstrap file `file` reads as a first start reads it, and as what.
fn checked(dir: &Path, file: &Value) -> Result<&'static str, String> {
    let path = dir.join(format!("bootstrap-{}.json", file["role"].as_str().unwrap_or_default()));
    std::fs::write(&path, file.to_string()).expect("written");
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).expect("0600");
    factoryd::org::bootstrap::check(&path)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deploy_goes_to_its_host_alone_and_a_refused_chat_claktory_holds_no_place() {
    let _one = ONE_RUNTIME.lock().await;
    let dir = temp_dir();
    let org = org().await;
    let factory = org.claktory.factory.clone();
    let cto = crate::members::person("cto@urcompany.com", org.org);
    // A Claktory pinned to its organization shows its owner what its
    // grants let it see: its hosts need custody, and entering, to show.
    let owner = claktory_link::Principal::owner_of(org.claktory.here).to_string();
    org.grant(&[
        json!({"who": org.agent("ivo"), "permission": "org.deploy.write", "by": cto, "at": 1}),
        json!({"who": org.agent("ivo"), "permission": "org.deploy.read"}),
        json!({"who": crate::members::person("ana@urcompany.com", org.org), "bundle": "admin"}),
        json!({"who": crate::members::person("bo@urcompany.com", org.org), "bundle": "visitor"}),
        json!({"who": owner, "permission": "enter"}),
        json!({"who": owner, "permission": "custody"}),
    ]);
    listed(&org).await;
    let (runtime, seccomp, release, worker) = host(&org, &dir).await;

    // A deploy is a person's, from their device: never an agent's, even
    // one granted org.deploy.write, and never a person's without it. What
    // can't be deployed is refused at once, and nothing is made.
    let agents = "NotGranted only a person deploys the organization's Claktories, from their device";
    assert_eq!(org.ask("rivet", "deploy Ana light rack-one member").await, "NotGranted org.deploy.write");
    assert_eq!(org.ask("ivo", "deploy Ana light rack-one member").await, agents);
    assert_eq!(as_person(&org, "bo", "deploy Ana light rack-one member").await, "NotGranted org.deploy.write", "a visitor's device");
    let windows = factory.app_viewer_local_for_test("local", org.person("ana"));
    assert_eq!(asked_in_view(&org, &windows, "deploy Ana light rack-one member").await, agents, "a token the same user's programs hold");
    let elsewhere = factory.call_org_app_for_test("org_ask", json!({"ask": "deploy Ana light rack-one member"}), org.person("ana")).await;
    assert_eq!(elsewhere.unwrap_or_else(|why| why), agents, "Claktory carrying out what Ana asked elsewhere, with no device");
    assert_eq!(as_ana(&org, "deploy Ana huge rack-one member").await, r#"Invalid "huge" isn't a size: light, standard or large."#);
    assert_eq!(as_ana(&org, "deploy Ana light nowhere member").await, "Invalid There's no such computer.");
    assert_eq!(as_ana(&org, "deploy Ana light rack-one 7").await, "Invalid That isn't a kind of Claktory: member or chat.");
    assert_eq!(org.ask("ivo", "deploys").await, "deploys ", "agents read them");

    // A member: its id at once, then started on the host, its bootstrap
    // file in its volume and nowhere else.
    let said = as_ana(&org, "deploy Ana light rack-one member").await;
    let id = said.strip_prefix("deploying ").unwrap_or_else(|| panic!("{said}")).to_owned();
    assert_eq!(settled(&org, "Ana").await, "Ana Started");
    let [member] = bootstraps(&runtime).try_into().expect("one bootstrap file");
    assert_eq!(
        (&member["role"], &member["org"], &member["org_claktory"]),
        (&json!("member"), &json!(org.org.b64()), &json!(org.claktory.here.hex()))
    );
    assert_eq!(checked(&dir, &member), Ok("member"), "it starts the member it says");
    let token = member["deploy_token"].as_str().expect("its token").to_owned();
    let kept = factoryd::org::deploy::token_of_for_tests(&factory, &id).expect("its row");
    assert_ne!(kept, token, "the row keeps the token's random part, never the token");

    // The chat Claktory: one the host refuses failed with its words, and
    // its token is forgotten, so the next chat Claktory may be deployed.
    assert_eq!(org.ask("ivo", "deploy Groups light rack-one chat").await, agents);
    deploy::set_runtime_for_test(runtime.clone(), seccomp.clone(), release.clone(), Duration::from_millis(500), "");
    let mut answers = vec![said, as_ana(&org, "deploy Groups light rack-one chat").await];
    assert!(answers[1].starts_with("deploying "), "{answers:?}");
    let refused = settled(&org, "Groups").await;
    assert_eq!(
        refused,
        "Groups Failed This host's own addresses couldn't be read (ip -j addr), so no Claktory starts there: install iproute2."
    );
    deploy::set_runtime_for_test(runtime.clone(), seccomp, release, Duration::from_millis(500), IP);
    answers.push(as_ana(&org, "deploy Rooms light rack-one chat").await);
    assert!(answers[2].starts_with("deploying "), "{answers:?}");
    let again = as_ana(&org, "deploy More light rack-one chat").await;
    assert_eq!(again, "Invalid The organization's groups already run on another Claktory.", "one chat Claktory on its way at a time");
    assert_eq!(settled(&org, "Rooms").await, "Rooms Started");
    let [chat, _] = bootstraps(&runtime).try_into().expect("two bootstrap files");
    assert_eq!(chat["role"], "chat");
    assert_eq!(checked(&dir, &chat), Ok("chat"));
    let chat_token = chat["deploy_token"].as_str().expect("its token").to_owned();

    // Neither token went anywhere but the volumes: not into an answer,
    // not into History, not into the runtime's arguments. Agents deployed
    // nothing, so History holds no deploy; a person's is in their Device
    // activity.
    answers.push(org.ask("ivo", "deploys").await);
    let failed = "This host's own addresses couldn't be read (ip -j addr), so no Claktory starts there: install iproute2.";
    assert_eq!(answers[3], format!("deploys Rooms Started|Groups Failed {failed}|Ana Started"));
    answers.push(as_ana(&org, "deploys").await);
    assert_eq!(answers[4], answers[3]);
    let history = factoryd::org::history::agent_writes_for_tests(&factory);
    let subjects: Vec<(&str, &str)> = history.iter().map(|(_, what, subject, _)| (what.as_str(), subject.as_str())).collect();
    assert!(!subjects.iter().any(|(what, _)| *what == "deploy"), "{subjects:?}");
    for token in [&token, &chat_token] {
        assert!(!answers.iter().chain(&org.stand.log()).any(|said| said.contains(token.as_str())), "never in an answer");
        assert!(!format!("{history:?}").contains(token.as_str()), "never in History");
        assert!(!log(&runtime).iter().any(|line| line.contains(token.as_str())), "never an argument on the host");
        for file in ["factory.db", "factory.db-wal"] {
            let held = std::fs::read(factory.home().root().join(file)).unwrap_or_default();
            assert!(!held.windows(token.len()).any(|window| window == token.as_bytes()), "never in the org Claktory's records ({file})");
        }
    }

    // Claktory restarted while two deploys were still asking: the one its
    // host runs by that name is started, the other failed, saying so.
    factoryd::org::deploy::asking_for_tests(&factory, "Ana", "rack-one");
    factoryd::org::deploy::asking_for_tests(&factory, "Gone", "rack-one");
    factoryd::org::deploy::resume_for_tests(&factory);
    let mut said = String::new();
    for _ in 0..400 {
        said = org.ask("ivo", "deploys").await;
        if !said.contains(" Asking") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        said,
        format!("deploys Gone Failed Claktory restarted before the host answered.|Ana Started|{}", &answers[3]["deploys ".len()..])
    );

    worker.abort();
    let _ = worker.await;
}
