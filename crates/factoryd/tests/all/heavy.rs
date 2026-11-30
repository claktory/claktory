//! Heavy jobs: background commands started with `heavy` wait for one of
//! this computer's build slots, in the order they came, a release's first
//! with a slot of its own; a lead moves a waiting one to the front, a slot
//! frees when its job ends or is stopped, and a job stopped while it waits
//! never runs. A computer agents are placed on has its own slots, as many
//! as the person sets for it.

use std::path::Path;
use std::time::Duration;

use crate::common::{Client, View, apply_request, create_agent, create_project, describe, send_message, start, temp_dir};
use factory_protocol::v1::{self, AgentStatus, client_message, entry::Kind};

fn idle(view: &View, agent: &str) -> bool {
    let agent = view.agent(agent);
    agent.status() == AgentStatus::Idle && agent.queued_messages == 0
}

/// What `agent`'s call of `tool` with `args` answered.
async fn call(client: &mut Client, view: &mut View, agent: &str, tool: &str, args: &serde_json::Value) -> String {
    apply_request(client, view, client_message::Body::SelectAgent(v1::SelectAgent { agent_id: agent.into() })).await;
    let before = view.entries.len();
    apply_request(client, view, send_message(agent, &format!("call {tool} {args}"))).await;
    view.follow(client, |view| view.entries.len() >= before + 3 && idle(view, agent)).await;
    view.entries[before..]
        .iter()
        .find_map(|entry| match &entry.kind {
            Some(Kind::ToolCall(call)) => Some(call.output.clone()),
            _ => None,
        })
        .expect("a tool call")
}

fn heavy(command: &str) -> serde_json::Value {
    serde_json::json!({"command": command, "run_in_background": true, "heavy": true})
}

/// Waits until `path` holds `lines`, or fails.
async fn holds(path: &Path, lines: &[&str]) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let read = std::fs::read_to_string(path).unwrap_or_default();
        if read.lines().collect::<Vec<_>>() == lines {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "{} holds {read:?}, not {lines:?}", path.display());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn heavy_jobs_wait_for_a_build_slot_in_order_and_a_lead_moves_one_to_the_front() {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    // One slot, as the person would set it in the settings file; read
    // when the next change is made.
    let path = dir.join("home/config.json");
    let mut config: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("config")).expect("json");
    config["resources"]["heavy_slots"] = 1.into();
    std::fs::write(&path, serde_json::to_string_pretty(&config).expect("json")).expect("write");
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_agent("site", "Builder", "")).await;
    apply_request(&mut client, &mut view, create_agent("site", "Writer", "")).await;
    let rivet = v1::UpdateAgent { agent_id: "rivet".into(), model: Some(crate::common::MODEL.into()), effort: Some("off".into()), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdateAgent(rivet)).await;
    let order = dir.join("order");
    let append = |word: &str| format!("echo {word} >> {}", order.display());

    let first = call(&mut client, &mut view, "builder", "bash", &heavy("sleep 300")).await;
    assert!(first.starts_with("Started task-1 in the background"), "{first}");
    let second = call(&mut client, &mut view, "builder", "bash", &heavy(&append("second"))).await;
    assert!(second.starts_with("Queued task-2: it waits for a build slot (0 ahead of it)"), "{second}");
    let third = call(&mut client, &mut view, "writer", "bash", &heavy(&append("third"))).await;
    assert!(third.starts_with("Queued task-1: it waits for a build slot (1 ahead of it)"), "{third}");
    let listed = call(&mut client, &mut view, "rivet", "tasks_list", &serde_json::json!({"agent": "*"})).await;
    assert!(listed.contains(" — waiting for a build slot (1st in line) for <1m") && listed.contains(" — waiting for a build slot (2nd in line) for <1m"), "{listed}");
    assert!(listed.contains("task-1 builder: sleep 300 — running <1m"), "{listed}");

    // Only a lead (or the person) moves one up.
    let move_up = serde_json::json!({"task": "task-1", "agent": "writer"});
    let refused = call(&mut client, &mut view, "builder", "tasks_prioritize", &move_up).await;
    assert_eq!(refused, "Only Writer's lead or the person can move its heavy jobs to the front of the queue.");
    let moved = call(&mut client, &mut view, "rivet", "tasks_prioritize", &move_up).await;
    assert_eq!(moved, "Moved Writer's task-1 to the front of the queue for build slots: it starts next.");

    // Stopping the first frees its slot: the rest run one at a time, the
    // one moved up first.
    call(&mut client, &mut view, "builder", "tasks_stop", &serde_json::json!({"task": "task-1"})).await;
    holds(&order, &["third", "second"]).await;

    // A release goes ahead, on its own slot while the shared one is busy;
    // one stopped while it waits never runs.
    let busy = call(&mut client, &mut view, "builder", "bash", &heavy("sleep 300")).await;
    assert!(busy.starts_with("Started task-3"), "{busy}");
    let never = dir.join("never");
    let waiting = call(&mut client, &mut view, "builder", "bash", &heavy(&format!("touch {}", never.display()))).await;
    assert!(waiting.starts_with("Queued task-4"), "{waiting}");
    let release = serde_json::json!({"command": append("release"), "run_in_background": true, "heavy": "release"});
    let released = call(&mut client, &mut view, "writer", "bash", &release).await;
    assert!(released.starts_with("Started task-2"), "{released}");
    holds(&order, &["third", "second", "release"]).await;
    let stopped = call(&mut client, &mut view, "builder", "tasks_stop", &serde_json::json!({"task": "task-4"})).await;
    assert_eq!(stopped, "Stopping task-4; you'll get an event when it ends.");
    view.follow(&mut client, |view| describe(&view.entries).iter().any(|line| line.contains("task-4 finished (stopped by Builder"))).await;
    call(&mut client, &mut view, "builder", "tasks_stop", &serde_json::json!({"task": "task-3"})).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!never.exists(), "a job stopped while it waited never runs");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_computer_s_heavy_jobs_take_turns_for_the_slots_the_person_set_for_it() {
    use client_message::Body as Request;
    use factory_protocol::v1::server_message::Body;
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    crate::computer_resources::on_this_machine(&mut client, &mut view).await;
    let (there, _running) = crate::computer_resources::joined(&mut client, &mut view, &dir, "Build box").await;
    let set = |computer: &str, heavy_slots: u32| {
        Request::SetComputerHeavySlots(v1::SetComputerHeavySlots { computer_id: computer.into(), heavy_slots })
    };
    assert!(matches!(apply_request(&mut client, &mut view, set("nowhere", 1)).await, Body::Error(_)));
    assert!(matches!(apply_request(&mut client, &mut view, set("build-box", 65)).await, Body::Error(_)));
    assert!(matches!(apply_request(&mut client, &mut view, set("build-box", 1)).await, Body::Ack(_)));
    let shown = view.workspace.computers.iter().find(|computer| computer.id == "build-box").map(|computer| computer.heavy_slots);
    assert_eq!(shown, Some(1));
    let create = Request::CreateAgent(v1::CreateAgent {
        name: "Mei".into(),
        model: crate::common::MODEL.into(),
        effort: "off".into(),
        computer_id: "build-box".into(),
        ..Default::default()
    });
    assert!(matches!(apply_request(&mut client, &mut view, create).await, Body::Ack(_)));

    let first = call(&mut client, &mut view, "mei", "bash", &heavy("sleep 300")).await;
    assert!(first.starts_with("Started task-1 in the background"), "{first}");
    let ran = there.join("ran");
    let second = call(&mut client, &mut view, "mei", "bash", &heavy(&format!("echo second >> {}", ran.display()))).await;
    assert!(second.starts_with("Queued task-2: it waits for a build slot (0 ahead of it)"), "{second}");
    call(&mut client, &mut view, "mei", "tasks_stop", &serde_json::json!({"task": "task-1"})).await;
    holds(&ran, &["second"]).await;
}
