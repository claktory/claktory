//! An agent whose computer is offline can't be messaged by another agent:
//! the send is refused at once, saying so, agents_status says it too, and
//! the sender is told once when the computer is back.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use factory_protocol::v1::{self, client_message::Body as Request, entry::Kind, server_message::Body};
use factoryd::computers::worker;
use factoryd::factory::Factory;

use crate::common::{Client, MODEL, View, apply_request, describe, send_message, start, temp_dir};

fn computer<'a>(view: &'a View, id: &str) -> Option<&'a v1::Computer> {
    view.workspace.computers.iter().find(|computer| computer.id == id)
}

fn connected(view: &View) -> bool {
    computer(view, "build-box").is_some_and(|computer| computer.state() == v1::ComputerState::Connected)
}

async fn on_this_machine(client: &mut Client, view: &mut View) {
    let relay = "http://127.0.0.1:9/";
    let relays = v1::SetRemoteAccess { relays: vec![relay.into()], set_relays: true, ..Default::default() };
    assert!(matches!(apply_request(client, view, Request::SetRemoteAccess(relays)).await, Body::Ack(_)));
    worker::set_network_for_test(vec![relay.into()], |builder| builder);
}

/// Adds "Build box" and runs its worker in `dir/build-box`, joined.
async fn joined(
    factory: &Arc<Factory>,
    client: &mut Client,
    view: &mut View,
    dir: &Path,
) -> (PathBuf, tokio::task::JoinHandle<Result<std::convert::Infallible, String>>) {
    let add = Request::AddComputer(v1::AddComputer { name: "Build box".into(), ..Default::default() });
    let join = match apply_request(client, view, add).await {
        Body::ComputerJoin(join) => join,
        other => panic!("expected the line to join, got {other:?}"),
    };
    let code = join.command.lines().nth(1).expect("the code").to_owned();
    let there = dir.join(&join.computer_id);
    worker::join(&there, &code).await.expect("joined");
    let joining = factoryd::computers::link_for_test(factory, &join.computer_id);
    let running = {
        let there = there.clone();
        tokio::spawn(async move { worker::run(&there).await })
    };
    view.follow_within(client, Duration::from_secs(30), |view| {
        connected(view) && factoryd::computers::link_for_test(factory, &join.computer_id).is_some_and(|link| Some(link) != joining)
    })
    .await;
    (there, running)
}

fn idle(view: &View, agent: &str) -> bool {
    let agent = view.agent(agent);
    agent.status() == v1::AgentStatus::Idle && agent.queued_messages == 0
}

/// What `agent`'s call of `tool` with `args` answered.
async fn call(client: &mut Client, view: &mut View, agent: &str, tool: &str, args: &str) -> String {
    apply_request(client, view, Request::SelectAgent(v1::SelectAgent { agent_id: agent.into() })).await;
    let before = view.entries.len();
    apply_request(client, view, send_message(agent, &format!("call {tool} {args}"))).await;
    let answered = |view: &View| {
        let entries = &view.entries[before.min(view.entries.len())..];
        let (at, output) = entries.iter().enumerate().find_map(|(at, entry)| match &entry.kind {
            Some(Kind::ToolCall(call)) if call.name == tool => Some((at, call.output.clone())),
            _ => None,
        })?;
        entries[at + 1..].iter().any(|entry| matches!(entry.kind, Some(Kind::Assistant(_)))).then_some(output)
    };
    view.follow(client, |view| answered(view).is_some() && idle(view, agent)).await;
    answered(view).expect("a tool call")
}

const BACK: &str = "You tried to message Mei (mei) while its computer was offline. It's back, so you can try now.";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_to_an_agent_whose_computer_is_offline_is_refused_and_the_sender_told_when_it_s_back() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let rivet = v1::UpdateAgent { agent_id: "rivet".into(), model: Some(MODEL.into()), effort: Some("off".into()), ..Default::default() };
    apply_request(&mut client, &mut view, Request::UpdateAgent(rivet)).await;
    on_this_machine(&mut client, &mut view).await;
    let (there, running) = joined(&factory, &mut client, &mut view, &dir).await;
    for (name, computer) in [("Mei", "build-box"), ("Ivo", "")] {
        let create = Request::CreateAgent(v1::CreateAgent {
            name: name.into(),
            model: MODEL.into(),
            effort: "off".into(),
            computer_id: computer.into(),
            ..Default::default()
        });
        assert!(matches!(apply_request(&mut client, &mut view, create).await, Body::Ack(_)));
    }

    let link = || factoryd::computers::link_for_test(&factory, "build-box");
    assert!(link().is_some(), "the running worker must be connected before it dies");
    running.abort();
    assert!(running.await.expect_err("worker aborted").is_cancelled());
    view.follow(&mut client, |view| !connected(view) && link().is_none()).await;

    // Refused at once, saying why; nothing reaches her.
    let refused = call(&mut client, &mut view, "rivet", "agents_send", r#"{"to":"mei","text":"Ship it."}"#).await;
    assert!(refused.contains("Mei (mei) can't be reached now: its computer, Build box, is offline, so nothing was sent."), "{refused}");
    let several = call(&mut client, &mut view, "rivet", "agents_send", r#"{"to":["mei","ivo"],"text":"Ship it."}"#).await;
    assert!(several.contains("mei: Mei (mei) can't be reached now") && several.contains("Ivo (ivo): sent"), "{several}");
    let status = call(&mut client, &mut view, "rivet", "agents_status", r#"{"agent":"mei"}"#).await;
    assert!(status.contains("can't be reached now: its computer, Build box, is offline"), "{status}");
    assert_eq!(view.agent("mei").queued_messages, 0);

    // Back: Rivet is told once, and the next send goes.
    let running = tokio::spawn(async move { worker::run(&there).await });
    view.follow(&mut client, connected).await;
    apply_request(&mut client, &mut view, Request::SelectAgent(v1::SelectAgent { agent_id: "rivet".into() })).await;
    view.follow(&mut client, |view| describe(&view.entries).iter().any(|line| line.contains(BACK)) && idle(view, "rivet")).await;
    let told: Vec<String> =
        describe(&view.entries).into_iter().filter(|line| line.starts_with("event from") && line.contains(BACK)).collect();
    assert_eq!(told.len(), 1, "{:#?}", describe(&view.entries));
    let sent = call(&mut client, &mut view, "rivet", "agents_send", r#"{"to":"mei","text":"Ship it."}"#).await;
    assert!(sent.starts_with("Sent"), "{sent}");
    running.abort();
}
