//! Resources of a computer agents are placed on: home asks its worker for
//! its numbers about once a minute, shows them under the computer while
//! it's connected, and an admin agent reads them with the resources tool.

use std::path::{Path, PathBuf};
use std::time::Duration;

use factory_protocol::v1::{self, client_message::Body as Request, entry::Kind, server_message::Body};
use factoryd::computers::worker;

use crate::common::{Client, MODEL, View, apply_request, send_message, start, temp_dir};

fn computer<'a>(view: &'a View, id: &str) -> Option<&'a v1::Computer> {
    view.workspace.computers.iter().find(|computer| computer.id == id)
}

/// Home's tunnel on a relay of its own (nothing there): a worker reaches
/// it at its addresses on this machine, so the test needs no network.
async fn on_this_machine(client: &mut Client, view: &mut View) {
    let relay = "http://127.0.0.1:9/";
    let relays = v1::SetRemoteAccess { relays: vec![relay.into()], set_relays: true, ..Default::default() };
    assert!(matches!(apply_request(client, view, Request::SetRemoteAccess(relays)).await, Body::Ack(_)));
    worker::set_network_for_test(vec![relay.into()], |builder| builder);
}

/// Adds the computer `name` and runs its worker in `dir/<id>`, joined.
async fn joined(
    client: &mut Client,
    view: &mut View,
    dir: &Path,
    name: &str,
) -> (PathBuf, tokio::task::JoinHandle<Result<std::convert::Infallible, String>>) {
    let add = Request::AddComputer(v1::AddComputer { name: name.into(), ..Default::default() });
    let join = match apply_request(client, view, add).await {
        Body::ComputerJoin(join) => join,
        other => panic!("expected the line to join, got {other:?}"),
    };
    let code = join.command.lines().nth(1).expect("the code").to_owned();
    let there = dir.join(&join.computer_id);
    worker::join(&there, &code).await.expect("joined");
    let running = {
        let there = there.clone();
        tokio::spawn(async move { worker::run(&there).await })
    };
    let id = join.computer_id.clone();
    view.follow(client, |view| computer(view, &id).is_some_and(|computer| computer.state() == v1::ComputerState::Connected)).await;
    (there, running)
}

/// What `agent`'s call of `tool` with `args` answered.
async fn call(client: &mut Client, view: &mut View, agent: &str, tool: &str, args: &str) -> String {
    apply_request(client, view, Request::SelectAgent(v1::SelectAgent { agent_id: agent.into() })).await;
    let before = view.entries.len();
    apply_request(client, view, send_message(agent, &format!("call {tool} {args}"))).await;
    view.follow(client, |view| {
        let agent = view.agent(agent);
        view.entries.len() >= before + 3 && agent.status() == v1::AgentStatus::Idle && agent.queued_messages == 0
    })
    .await;
    view.entries[before..]
        .iter()
        .find_map(|entry| match &entry.kind {
            Some(Kind::ToolCall(call)) => Some(call.output.clone()),
            _ => None,
        })
        .expect("a tool call")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_computer_s_numbers_show_under_it_while_it_s_connected_and_an_admin_agent_reads_them() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    factory.set_resources_every(Duration::from_millis(200), Duration::from_secs(3600));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let rivet = v1::UpdateAgent { agent_id: "rivet".into(), model: Some(MODEL.into()), effort: Some("off".into()), ..Default::default() };
    apply_request(&mut client, &mut view, Request::UpdateAgent(rivet)).await;
    on_this_machine(&mut client, &mut view).await;
    let (_there, running) = joined(&mut client, &mut view, &dir, "Build box").await;

    view.follow(&mut client, |view| computer(view, "build-box").is_some_and(|computer| computer.sampled_ms > 0)).await;
    let shown = computer(&view, "build-box").expect("the computer").clone();
    let machine = shown.machine.expect("its numbers");
    assert!(machine.cores > 0 && machine.memory_total > 0 && machine.memory_used <= machine.memory_total, "{machine:?}");
    assert!(machine.volumes.iter().any(|volume| volume.total > 0), "the volume its folder is on: {machine:?}");

    let said = call(&mut client, &mut view, "rivet", "resources", r#"{"computer":"Build box"}"#).await;
    assert!(said.starts_with("Build box (build-box), as it reported itself: CPU"), "{said}");
    assert!(said.contains("Programs using the most memory there"), "{said}");
    let summary = call(&mut client, &mut view, "rivet", "resources", "{}").await;
    assert!(summary.contains("On Build box (build-box): CPU"), "{summary}");
    let unknown = call(&mut client, &mut view, "rivet", "resources", r#"{"computer":"nas"}"#).await;
    assert!(unknown.contains("There's no computer \"nas\". The computers are Build box (build-box)."), "{unknown}");

    // Offline, nothing of it shows.
    running.abort();
    view.follow(&mut client, |view| computer(view, "build-box").is_some_and(|computer| computer.state() == v1::ComputerState::Offline)).await;
    let gone = computer(&view, "build-box").expect("the computer");
    assert!(gone.machine.is_none() && gone.sampled_ms == 0, "{gone:?}");
}
