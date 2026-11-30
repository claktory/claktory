//! Handoff chains: an item made with a chain of agents passes from each to
//! the next as its step is marked done, the next told with the note in a
//! message from the one that finished, the chain's maker copied quietly,
//! and the last step's done ends it. Only the agent at the item's step
//! changes it on its maker's checklist, and only its status, waits and
//! notes; no one changes its owner but its steps; a chain through an agent
//! its maker can't message is refused.

use crate::common::{Client, View, apply_request, create_agent, create_project, send_message, start, temp_dir};
use factory_protocol::v1::{self, AgentStatus, client_message, entry::Kind, server_message::Body};

fn select(agent: &str) -> client_message::Body {
    client_message::Body::SelectAgent(v1::SelectAgent { agent_id: agent.into() })
}

fn idle(view: &View, agent: &str) -> bool {
    let agent = view.agent(agent);
    agent.status() == AgentStatus::Idle && agent.queued_messages == 0
}

fn checklist_on(agent: &str) -> client_message::Body {
    let change = v1::ExtensionChange { id: "checklist".into(), enabled: Some(true), ..Default::default() };
    client_message::Body::UpdateAgent(v1::UpdateAgent { agent_id: agent.into(), extension: Some(change), ..Default::default() })
}

/// Has `agent` call `tool` with `args` and returns what the tool answered.
async fn call(client: &mut Client, view: &mut View, agent: &str, tool: &str, args: &str) -> String {
    apply_request(client, view, select(agent)).await;
    view.follow(client, |view| idle(view, agent)).await;
    let text = format!("call {tool} {args}");
    for _ in 0..10 {
        let before = view.entries.len();
        apply_request(client, view, send_message(agent, &text)).await;
        let output = |view: &View| {
            view.entries.get(before..).unwrap_or_default().iter().find_map(|entry| match &entry.kind {
                Some(Kind::ToolCall(call)) if call.name == tool => Some(call.output.clone()),
                _ => None,
            })
        };
        let taken = |view: &View| {
            view.entries
                .get(before..)
                .unwrap_or_default()
                .iter()
                .any(|entry| matches!(&entry.kind, Some(Kind::User(user)) if user.text == text))
        };
        view.follow(client, |view| idle(view, agent) && (output(view).is_some() || taken(view))).await;
        if let Some(output) = output(view) {
            return output;
        }
    }
    panic!("{agent} never called {tool}")
}

/// The messages `agent` got from other agents: (from's id, text).
async fn messages(client: &mut Client, view: &mut View, agent: &str) -> Vec<(String, String)> {
    apply_request(client, view, select(agent)).await;
    view.entries
        .iter()
        .filter_map(|entry| match &entry.kind {
            Some(Kind::Event(event)) if event.source() == v1::EventSource::Agent => Some((event.from_id.clone(), event.text.clone())),
            _ => None,
        })
        .collect()
}

/// Waits until `agent` has a message from `from` containing `containing`,
/// and returns its text.
async fn message(client: &mut Client, view: &mut View, agent: &str, from: &str, containing: &str) -> String {
    apply_request(client, view, select(agent)).await;
    let found = |view: &View| {
        view.entries.iter().find_map(|entry| match &entry.kind {
            Some(Kind::Event(event))
                if event.source() == v1::EventSource::Agent && event.from_id == from && event.text.contains(containing) =>
            {
                Some(event.text.clone())
            }
            _ => None,
        })
    };
    view.follow(client, |view| found(view).is_some()).await;
    found(view).expect("found")
}

async fn panel(client: &mut Client, view: &mut View, agent: &str) -> Vec<v1::ChecklistItem> {
    apply_request(client, view, select(agent)).await;
    let open = client_message::Body::OpenPanel(v1::OpenPanel { extension_id: "checklist".into(), agent_id: String::new() });
    assert!(matches!(apply_request(client, view, open).await, Body::Ack(_)));
    match view.extension_view.as_ref().and_then(|view| view.body.clone()) {
        Some(v1::extension_view::Body::Checklist(checklist)) => checklist.items,
        other => panic!("expected the checklist, got {other:?}"),
    }
}

/// A project with Maker, Builder, Reviewer and Tester, each with the
/// Checklist on, and Stranger in another project.
async fn team() -> (Client, View) {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_project("Other", &dir.join("other"))).await;
    for name in ["Maker", "Builder", "Reviewer", "Tester"] {
        apply_request(&mut client, &mut view, create_agent("site", name, "")).await;
        apply_request(&mut client, &mut view, checklist_on(&name.to_lowercase())).await;
    }
    apply_request(&mut client, &mut view, create_agent("other", "Stranger", "")).await;
    apply_request(&mut client, &mut view, checklist_on("stranger")).await;
    (client, view)
}

#[tokio::test]
async fn an_item_passes_along_its_chain_each_step_told_and_the_maker_copied() {
    let (mut client, mut view) = team().await;
    let add = r#"{"items":["Fix the login"],"chain":["Builder","Reviewer","Tester"]}"#;
    let said = call(&mut client, &mut view, "maker", "checklist_add", add).await;
    assert!(said.starts_with("Added #1. Each passes along Builder → Reviewer → Tester, as each step is marked done."), "{said}");
    let items = panel(&mut client, &mut view, "maker").await;
    assert_eq!(
        (items[0].owner.as_str(), items[0].chain.clone(), items[0].chain_step),
        ("builder", vec!["builder".to_owned(), "reviewer".to_owned(), "tester".to_owned()], 0)
    );

    // Builder is told, by Maker, that it has it.
    let told = message(&mut client, &mut view, "builder", "maker", "yours now").await;
    assert!(
        told.starts_with("#1 \"Fix the login\" on Maker's checklist is yours now: step 1 of 3 of the handoff chain Builder → Reviewer → Tester."),
        "{told}"
    );
    assert!(told.contains("(checklist_update, agent \"Maker\"): it passes to Reviewer."), "{told}");

    // Only the agent at the item's step changes it, and only its status,
    // waits and notes.
    let early = call(&mut client, &mut view, "reviewer", "checklist_update", r#"{"agent":"Maker","updates":[{"id":1,"status":"done"}]}"#).await;
    assert!(early.contains("isn't assigned to you, so you can't update it."), "{early}");
    let text = call(&mut client, &mut view, "builder", "checklist_update", r#"{"agent":"Maker","updates":[{"id":1,"text":"Something else"}]}"#).await;
    assert!(text.contains("#1: on Maker's checklist you change only its status, what it waits on and notes."), "{text}");
    let owner = call(&mut client, &mut view, "builder", "checklist_update", r#"{"agent":"Maker","updates":[{"id":1,"owner":"Tester"}]}"#).await;
    assert!(owner.contains("#1: only Maker assigns the items on its checklist."), "{owner}");
    let mine = call(&mut client, &mut view, "maker", "checklist_update", r#"{"updates":[{"id":1,"owner":"Tester"}]}"#).await;
    assert!(mine.contains("#1: it follows its handoff chain (Builder → Reviewer → Tester), so its owner changes only as each step is done."), "{mine}");

    // Builder marks it done: it passes to Reviewer with the note.
    let done = r#"{"agent":"Maker","updates":[{"id":1,"status":"done","note":"Built on branch login-fix."}]}"#;
    call(&mut client, &mut view, "builder", "checklist_update", done).await;
    let told = message(&mut client, &mut view, "reviewer", "builder", "yours now").await;
    assert!(told.starts_with("#1 \"Fix the login\" on Maker's checklist is yours now: step 2 of 3"), "{told}");
    assert!(told.contains("My note on my step: Built on branch login-fix."), "{told}");
    let items = panel(&mut client, &mut view, "maker").await;
    assert_eq!(
        (items[0].status(), items[0].owner.as_str(), items[0].chain_step),
        (v1::ChecklistStatus::Open, "reviewer", 1),
        "open again, at the next step"
    );
    // The person reads its history by the agents' names.
    let history: Vec<&str> = items[0].log.iter().map(|change| change.text.as_str()).collect();
    assert!(history.contains(&"Handoff chain: Builder → Reviewer → Tester"), "{history:?}");
    assert!(history.iter().any(|line| line.starts_with("Owner: Reviewer")), "{history:?}");

    // Reviewer, then Tester: the last step's done ends it.
    call(&mut client, &mut view, "reviewer", "checklist_update", r#"{"agent":"Maker","updates":[{"id":1,"status":"done","note":"Looks right."}]}"#).await;
    let told = message(&mut client, &mut view, "tester", "reviewer", "yours now").await;
    assert!(told.contains("Yours is the last step: marking it done (checklist_update, agent \"Maker\") ends it."), "{told}");
    call(&mut client, &mut view, "tester", "checklist_update", r#"{"agent":"Maker","updates":[{"id":1,"status":"done","note":"Passes."}]}"#).await;
    let items = panel(&mut client, &mut view, "maker").await;
    assert_eq!((items[0].status(), items[0].chain_step), (v1::ChecklistStatus::Done, 2));

    // Maker got a quiet copy of each step, from the agent that took it.
    call(&mut client, &mut view, "maker", "checklist_list", "{}").await;
    let copies = messages(&mut client, &mut view, "maker").await;
    let from = |id: &str, containing: &str| copies.iter().any(|(from, text)| from == id && text.contains(containing));
    assert!(from("builder", "I passed it on to Reviewer, step 2 of 3 of Builder → Reviewer → Tester."), "{copies:?}");
    assert!(from("reviewer", "I passed it on to Tester, step 3 of 3"), "{copies:?}");
    assert!(from("tester", "#1 \"Fix the login\" is done: I finished the last step of Builder → Reviewer → Tester."), "{copies:?}");
}

#[tokio::test]
async fn a_chain_reaches_only_agents_its_maker_can_message_and_an_item_stays_its_makers() {
    let (mut client, mut view) = team().await;
    let refused = call(&mut client, &mut view, "maker", "checklist_add", r#"{"items":["Fix it"],"chain":["Builder","Stranger"]}"#).await;
    assert!(refused.contains("Stranger"), "{refused}");
    assert!(!refused.starts_with("Added"), "{refused}");
    let refused = call(&mut client, &mut view, "maker", "checklist_add", r#"{"items":["Fix it"],"chain":["Builder"]}"#).await;
    assert!(refused.contains("A chain passes through 2 to 10 agents"), "{refused}");
    let refused = call(&mut client, &mut view, "maker", "checklist_add", r#"{"items":["Fix it"],"chain":["Builder","Builder"]}"#).await;
    assert!(refused.contains("Builder comes twice in a row in the chain"), "{refused}");
    let refused = call(&mut client, &mut view, "maker", "checklist_add", r#"{"items":["Fix it"],"chain":["Builder","Tester"],"owner":"Builder"}"#).await;
    assert!(refused.contains("Give owner or chain, not both"), "{refused}");
    let refused = call(&mut client, &mut view, "maker", "checklist_add", r#"{"items":["Fix it"],"chain":["Builder","Rivet"]}"#).await;
    assert!(!refused.starts_with("Added"), "never through an admin agent: {refused}");
    let off = v1::ExtensionChange { id: "checklist".into(), enabled: Some(false), ..Default::default() };
    let off = client_message::Body::UpdateAgent(v1::UpdateAgent { agent_id: "tester".into(), extension: Some(off), ..Default::default() });
    apply_request(&mut client, &mut view, off).await;
    let refused = call(&mut client, &mut view, "maker", "checklist_add", r#"{"items":["Fix it"],"chain":["Builder","Tester"]}"#).await;
    assert!(
        refused.contains("Tester doesn't have the Checklist on, so Tester couldn't take the item: the person turns the Checklist on in Tester's settings."),
        "{refused}"
    );
    assert!(panel(&mut client, &mut view, "maker").await.is_empty(), "nothing was added");
}

/// Dropped at a step, a chain ends there: the maker is copied, and no one
/// else is handed it.
#[tokio::test]
async fn a_chain_dropped_at_a_step_ends_there() {
    let (mut client, mut view) = team().await;
    call(&mut client, &mut view, "maker", "checklist_add", r#"{"items":["Try the idea"],"chain":["Builder","Tester"]}"#).await;
    let drop = r#"{"agent":"Maker","updates":[{"id":1,"status":"dropped","note":"Not worth it."}]}"#;
    call(&mut client, &mut view, "builder", "checklist_update", drop).await;
    let items = panel(&mut client, &mut view, "maker").await;
    assert_eq!((items[0].status(), items[0].owner.as_str()), (v1::ChecklistStatus::Dropped, "builder"));
    // A quiet copy: Maker reads it once it next works.
    call(&mut client, &mut view, "maker", "checklist_list", "{}").await;
    let copy = message(&mut client, &mut view, "maker", "builder", "I dropped it").await;
    assert!(copy.starts_with("#1 \"Try the idea\": I dropped it at step 1 of 2 of Builder → Tester."), "{copy}");
    assert!(messages(&mut client, &mut view, "tester").await.is_empty(), "Tester was never handed it");
}
