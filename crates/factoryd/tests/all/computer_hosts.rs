//! A computer added as a host runs whole Claktories, never agents: it joins
//! with the role it was added as, which is pinned with its key, no agent is
//! placed on it, and adding or removing one needs the organization's deploy
//! permission rather than the Claktory's custody.

use std::time::Duration;

use base64::Engine as _;
use claktory_link::document::Scope;
use claktory_link::{Key, Place, Principal};
use factory_protocol::v1::{self, client_message::Body as Request, server_message::Body};
use factoryd::computers::worker;
use serde_json::json;

use crate::common::{Client, MODEL, View, apply_request, start, temp_dir};

fn computer<'a>(view: &'a View, id: &str) -> Option<&'a v1::Computer> {
    view.workspace.computers.iter().find(|computer| computer.id == id)
}

fn connected(view: &View, id: &str) -> bool {
    computer(view, id).is_some_and(|computer| computer.state() == v1::ComputerState::Connected)
}

async fn on_this_machine(client: &mut Client, view: &mut View) {
    let relay = "http://127.0.0.1:9/";
    let relays = v1::SetRemoteAccess { relays: vec![relay.into()], set_relays: true, ..Default::default() };
    assert!(matches!(apply_request(client, view, Request::SetRemoteAccess(relays)).await, Body::Ack(_)));
    worker::set_network_for_test(vec![relay.into()], |builder| builder);
}

async fn add(client: &mut Client, view: &mut View, name: &str, role: v1::ComputerRole) -> v1::ComputerJoin {
    let add = Request::AddComputer(v1::AddComputer { name: name.into(), role: role.into(), ..Default::default() });
    match apply_request(client, view, add).await {
        Body::ComputerJoin(join) => join,
        other => panic!("expected the line to join, got {other:?}"),
    }
}

fn code(join: &v1::ComputerJoin) -> String {
    join.command.lines().nth(1).expect("the code").to_owned()
}

/// `code` as someone who edited it to say `role` would run it.
fn claiming(code: &str, role: &str) -> String {
    let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let body = code.strip_prefix("claktory-worker:").expect("a join code");
    let mut said: serde_json::Value = serde_json::from_slice(&engine.decode(body).expect("base64")).expect("json");
    said["o"] = json!(role);
    format!("claktory-worker:{}", engine.encode(serde_json::to_vec(&said).expect("json")))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_host_joins_as_one_takes_no_agents_and_a_worker_can_t_claim_to_be_one() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;

    let host = add(&mut client, &mut view, "Rack one", v1::ComputerRole::Host).await;
    let there = dir.join(&host.computer_id);
    worker::join(&there, &code(&host)).await.expect("joined");
    let running = {
        let there = there.clone();
        tokio::spawn(async move { worker::run(&there).await })
    };
    view.follow(&mut client, |view| connected(view, "rack-one")).await;
    assert_eq!(computer(&view, "rack-one").expect("the host").role(), v1::ComputerRole::Host);

    let words = "Rack one is a host, which runs whole Claktories, not agents: choose a computer added as a worker.";
    let create = Request::CreateAgent(v1::CreateAgent {
        name: "Mei".into(),
        model: MODEL.into(),
        effort: "off".into(),
        computer_id: "rack-one".into(),
        ..Default::default()
    });
    let refused = apply_request(&mut client, &mut view, create).await;
    assert!(matches!(&refused, Body::Error(error) if error.message == words), "{refused:?}");
    let create = Request::CreateAgent(v1::CreateAgent { name: "Mei".into(), model: MODEL.into(), effort: "off".into(), ..Default::default() });
    assert!(matches!(apply_request(&mut client, &mut view, create).await, Body::Ack(_)));
    let place = Request::PlaceAgent(v1::PlaceAgent { agent_id: "mei".into(), computer_id: "rack-one".into() });
    let refused = apply_request(&mut client, &mut view, place).await;
    assert!(matches!(&refused, Body::Error(error) if error.message == words), "{refused:?}");
    running.abort();
    let _ = running.await;

    // A worker whose code was edited to say host: refused, and it stays a
    // worker that hasn't joined.
    let worker_join = add(&mut client, &mut view, "Build box", v1::ComputerRole::Unspecified).await;
    let elsewhere = dir.join(&worker_join.computer_id);
    let refused = worker::join(&elsewhere, &claiming(&code(&worker_join), "host")).await.expect_err("another role");
    assert_eq!(refused, "This computer joined as a worker: remove it and add it again to use it as a host.");
    let build_box = computer(&view, "build-box").expect("the worker");
    assert_eq!((build_box.role(), build_box.state()), (v1::ComputerRole::Worker, v1::ComputerState::Joining));
}

fn refused_for_no_grant(body: &Body) -> bool {
    matches!(body, Body::Error(error) if error.code == v1::ErrorCode::NoGrant as i32)
}

/// Grants this Claktory's owner `permission` alone, on it, beside the
/// organization's admin.
fn grant(factory: &std::sync::Arc<factoryd::Factory>, org: Key, permission: &str) {
    let here = Key(*factoryd::remote::secret_key(factory.home()).expect("key").public().as_bytes());
    let place = format!("claktory:{}", here.hex());
    let admin = Principal::org_person("cto@urcompany.com", org).expect("admin").to_string();
    let grants = json!({"grants": [
        {"who": admin, "bundle": "admin", "place": place},
        {"who": Principal::owner_of(here).to_string(), "permission": permission, "place": place}
    ]});
    factoryd::feed::publish(factory, "grants", Scope::Place(Place::Claktory(here)), grants).expect("granted");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn adding_or_removing_a_host_needs_the_organization_s_deploy_permission_and_a_worker_custody() {
    let dir = temp_dir();
    let mut config = factoryd::config::Config::default();
    config.org.enabled = true;
    std::fs::create_dir_all(dir.join("home")).expect("home");
    std::fs::write(dir.join("home/config.json"), config.to_json(&dir.join("home")).expect("json")).expect("config");
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let org = factoryd::feed::found_for_tests(&factory).expect("an organization");
    let added = |name: &str, role: v1::ComputerRole| {
        Request::AddComputer(v1::AddComputer { name: name.into(), role: role.into(), ..Default::default() })
    };

    grant(&factory, org, "custody");
    let reply = client.request(added("Rack one", v1::ComputerRole::Host)).await;
    assert!(refused_for_no_grant(&reply.body), "custody doesn't deploy: {:?}", reply.body);
    let reply = client.request(added("Build box", v1::ComputerRole::Worker)).await;
    assert!(matches!(reply.body, Body::ComputerJoin(_)), "{:?}", reply.body);

    grant(&factory, org, "org.deploy.write");
    let reply = client.request(added("Other box", v1::ComputerRole::Worker)).await;
    assert!(refused_for_no_grant(&reply.body), "deploying isn't custody: {:?}", reply.body);
    let reply = client.request(added("Rack one", v1::ComputerRole::Host)).await;
    assert!(matches!(reply.body, Body::ComputerJoin(_)), "{:?}", reply.body);
    // About a computer added already: what its role needs, whatever the
    // request says.
    let again = Request::AddComputer(v1::AddComputer {
        computer_id: "build-box".into(),
        role: v1::ComputerRole::Host.into(),
        ..Default::default()
    });
    assert!(refused_for_no_grant(&client.request(again).await.body), "a worker's new code is custody's");
    let remove = |id: &str| Request::RemoveComputer(v1::RemoveComputer { computer_id: id.into() });
    assert!(refused_for_no_grant(&client.request(remove("build-box")).await.body), "removing a worker is custody's");
    assert!(matches!(client.request(remove("rack-one")).await.body, Body::Ack(_)), "removing a host is deploying");
}

/// A device of the organization's person on its own Claktory: its
/// connection, the socket to ask on, and what it's first shown.
async fn member_device(
    claktory: &crate::members::Claktory,
    device: &iroh::Endpoint,
    email: &str,
) -> (iroh::endpoint::Connection, crate::remote::Socket, v1::Workspace) {
    let pass = factoryd::org::pass_for_tests(&claktory.factory, crate::members::key_of(device), email, &format!("g-{email}"), None);
    let connection = crate::remote::dial(device, &claktory.local, &claktory.local.addresses).await.expect("listed");
    let mut socket = crate::remote::open(&connection).await;
    assert!(matches!(crate::members::hello(&mut socket, &pass).await, Some(Body::Welcome(_))));
    match crate::remote::next(&mut socket).await {
        Some(Body::Workspace(workspace)) => (connection, socket, *workspace),
        other => panic!("expected its Workspace, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_s_device_named_to_deploy_sees_and_adds_hosts_and_an_admin_s_bundle_alone_neither() {
    use crate::members::{key_of, people, person};
    let mut claktory = crate::members::claktory().await;
    worker::set_network_for_test(vec!["http://127.0.0.1:9/".into()], |builder| builder);
    let org = factoryd::feed::found_for_tests(&claktory.factory).expect("founded");
    let (giulio, bea) = (crate::remote::new_device().await, crate::remote::new_device().await);
    let listed = people(
        json!([
            {"email": "giulio@urcompany.com", "sub": "g-giulio@urcompany.com", "devices": [{"key": key_of(&giulio).hex()}]},
            {"email": "bea@urcompany.com", "sub": "g-bea@urcompany.com", "devices": [{"key": key_of(&bea).hex()}]}
        ]),
        &[],
    );
    factoryd::feed::publish(&claktory.factory, "people", Scope::Everyone, listed).expect("people");
    let place = format!("claktory:{}", claktory.here.hex());
    let grants = json!({"grants": [
        {"who": person("bea@urcompany.com", org), "bundle": "admin", "place": place},
        {"who": person("giulio@urcompany.com", org), "permission": "enter", "place": place},
        {"who": person("giulio@urcompany.com", org), "permission": "org.deploy.write", "place": place},
        {"who": Principal::owner_of(claktory.here).to_string(), "permission": "custody", "place": place}
    ]});
    factoryd::feed::publish(&claktory.factory, "grants", Scope::Place(Place::Claktory(claktory.here)), grants).expect("grants");
    let added = |name: &str, role: v1::ComputerRole| Request::AddComputer(v1::AddComputer { name: name.into(), role: role.into(), ..Default::default() });
    let reply = claktory.client.request(added("Build box", v1::ComputerRole::Worker)).await;
    assert!(matches!(reply.body, Body::ComputerJoin(_)), "a worker, the Claktory's custody: {:?}", reply.body);
    let reply = claktory.client.request(added("Rack one", v1::ComputerRole::Host)).await;
    assert!(refused_for_no_grant(&reply.body), "custody doesn't deploy: {:?}", reply.body);

    // Giulio, named to deploy: told so, shown no worker, and adds a host,
    // then sees it and removes it.
    let ids = |workspace: &v1::Workspace| workspace.computers.iter().map(|computer| computer.id.clone()).collect::<Vec<_>>();
    let may_deploy = |workspace: &v1::Workspace| workspace.org.as_ref().map(|org| org.may_deploy);
    let (_connection, mut socket, workspace) = member_device(&claktory, &giulio, "giulio@urcompany.com").await;
    assert_eq!((may_deploy(&workspace), ids(&workspace)), (Some(true), Vec::<String>::new()));
    let reply = crate::members::ask(&mut socket, 10, added("Rack one", v1::ComputerRole::Host)).await;
    assert!(matches!(reply, Some(Body::ComputerJoin(_))), "{reply:?}");
    drop(socket);
    let (_connection, mut socket, workspace) = member_device(&claktory, &giulio, "giulio@urcompany.com").await;
    assert_eq!(ids(&workspace), ["rack-one"], "the host it added, never the worker");
    let remove = |id: &str| Request::RemoveComputer(v1::RemoveComputer { computer_id: id.into() });
    let reply = crate::members::ask(&mut socket, 11, remove("build-box")).await;
    assert!(matches!(&reply, Some(body) if refused_for_no_grant(body)), "a worker is custody's: {reply:?}");
    let reply = crate::members::ask(&mut socket, 12, added("Rack two", v1::ComputerRole::Host)).await;
    assert!(matches!(reply, Some(Body::ComputerJoin(_))), "{reply:?}");

    // Bea, an admin by her bundle alone: from her device that names
    // nothing, so she isn't told she may, sees no host, and is refused.
    let (_connection, mut socket, workspace) = member_device(&claktory, &bea, "bea@urcompany.com").await;
    assert_eq!((may_deploy(&workspace), ids(&workspace)), (Some(false), Vec::<String>::new()));
    let reply = crate::members::ask(&mut socket, 13, added("Rack three", v1::ComputerRole::Host)).await;
    assert!(matches!(&reply, Some(body) if refused_for_no_grant(body)), "{reply:?}");
    let reply = crate::members::ask(&mut socket, 14, remove("rack-one")).await;
    assert!(matches!(&reply, Some(body) if refused_for_no_grant(body)), "{reply:?}");
    let (_again, mut giulios, _) = member_device(&claktory, &giulio, "giulio@urcompany.com").await;
    let reply = crate::members::ask(&mut giulios, 15, remove("rack-one")).await;
    assert!(matches!(reply, Some(Body::Ack(_))), "{reply:?}");
}
