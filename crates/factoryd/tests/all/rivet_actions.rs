//! What the person can do in the app and Rivet now can too, when they ask
//! (items 8 to 12): stop an agent (agents_stop), start or stop an app
//! (apps_set_running), check for updates (updates_check), refresh a
//! provider's models (models_refresh) and have an agent waiting on usage try
//! now (models_try_now). Deleting a conversation's version is in fork.rs.

use crate::common::{Client, MODEL, Scripted, View, apply_request, create_agent, create_project, send_message, start_with, temp_dir};
use factory_protocol::v1::{self, AgentStatus, client_message, entry::Kind};

fn select(agent: &str) -> client_message::Body {
    client_message::Body::SelectAgent(v1::SelectAgent { agent_id: agent.into() })
}

fn idle(view: &View, agent: &str) -> bool {
    let agent = view.agent(agent);
    agent.status() == AgentStatus::Idle && agent.queued_messages == 0
}

/// `agent` calls `tool`; what it said.
async fn call(client: &mut Client, view: &mut View, agent: &str, tool: &str, args: &str) -> String {
    apply_request(client, view, select(agent)).await;
    let before = view.entries.len();
    apply_request(client, view, send_message(agent, &format!("call {tool} {args}"))).await;
    let output = |view: &View| {
        view.entries.get(before..).unwrap_or_default().iter().find_map(|entry| match &entry.kind {
            Some(Kind::ToolCall(call)) if call.name == tool && !call.output.is_empty() => Some(call.output.clone()),
            _ => None,
        })
    };
    view.follow(client, |view| output(view).is_some() && idle(view, agent)).await;
    output(view).expect("the call's output")
}

#[tokio::test]
async fn rivet_stops_an_agent_checks_for_updates_and_refreshes_models_when_asked() {
    let dir = temp_dir();
    let models = Scripted::signed_in();
    let tools = models.tools.clone();
    let (addr, _factory) = start_with(&dir, models).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_agent("site", "Mike", "")).await;
    let rivet = v1::UpdateAgent { agent_id: "rivet".into(), model: Some(MODEL.into()), effort: Some("off".into()), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdateAgent(rivet)).await;

    // Only an admin agent stops another.
    apply_request(&mut client, &mut view, select("mike")).await;
    apply_request(&mut client, &mut view, send_message("mike", "hello")).await;
    view.follow(&mut client, |view| view.entries.len() == 2 && idle(view, "mike")).await;
    let mikes = tools.lock().expect("lock").clone();
    assert!(!mikes.contains("agents_stop") && !mikes.contains("apps_set_running"), "{mikes}");

    // Idle, there's nothing to stop; itself, never.
    let said = call(&mut client, &mut view, "rivet", "agents_stop", r#"{"agent":"Mike"}"#).await;
    assert_eq!(said, "Mike isn't working, so there was nothing to stop.");
    let said = call(&mut client, &mut view, "rivet", "agents_stop", r#"{"agent":"rivet"}"#).await;
    assert_eq!(said, "That's you: you stop when you end your reply. Nothing was done.");
    assert!(tools.lock().expect("lock").contains("agents_stop"));

    // Working, it stops where it is.
    apply_request(&mut client, &mut view, select("mike")).await;
    apply_request(&mut client, &mut view, send_message("mike", r#"call bash {"command":"echo started; sleep 20"}"#)).await;
    view.follow(&mut client, |view| view.agent("mike").status() == AgentStatus::Working).await;
    let started = std::time::Instant::now();
    let said = call(&mut client, &mut view, "rivet", "agents_stop", r#"{"agent":"mike"}"#).await;
    assert_eq!(said, "Stopped Mike: its current work ended where it was.");
    apply_request(&mut client, &mut view, select("mike")).await;
    view.follow(&mut client, |view| idle(view, "mike")).await;
    assert!(started.elapsed() < std::time::Duration::from_secs(20), "the command didn't run its 20 seconds");

    // Updates, as Settings' button checks them.
    let said = call(&mut client, &mut view, "rivet", "updates_check", "{}").await;
    assert!(said.starts_with("This Claktory is up to date: "), "{said}");

    // A provider's models, asked for again.
    let said = call(&mut client, &mut view, "rivet", "models_refresh", r#"{"provider":"nowhere"}"#).await;
    assert!(said.starts_with("There's no provider \"nowhere\": the providers are "), "{said}");
    let said = call(&mut client, &mut view, "rivet", "models_refresh", "{}").await;
    assert!(said.starts_with("Asked each provider whose list can be asked for its models again: "), "{said}");

    // Try now, only for an agent that waits on usage.
    let said = call(&mut client, &mut view, "rivet", "models_try_now", r#"{"agent":"Mike"}"#).await;
    assert_eq!(said, "Mike isn't waiting on a provider's usage, so there's nothing to try again. Nothing was done.");

    // An app, only one installed.
    let said = call(&mut client, &mut view, "rivet", "apps_set_running", r#"{"app":"nothing","running":true}"#).await;
    assert!(said.ends_with("Nothing was changed."), "{said}");

    // Mike stops at once.
    apply_request(&mut client, &mut view, select("mike")).await;
    apply_request(&mut client, &mut view, send_message("mike", r#"call bash {"command":"echo started; sleep 20"}"#)).await;
    view.follow(&mut client, |view| view.agent("mike").status() == AgentStatus::Working).await;
    let started = std::time::Instant::now();
    let said = call(&mut client, &mut view, "rivet", "agents_stop", r#"{"agent":"mike"}"#).await;
    assert_eq!(said, "Stopped Mike: its current work ended where it was.");
    apply_request(&mut client, &mut view, select("mike")).await;
    view.follow(&mut client, |view| idle(view, "mike")).await;
    assert!(started.elapsed() < std::time::Duration::from_secs(20), "the command didn't run its 20 seconds");
    let said = call(&mut client, &mut view, "rivet", "apps_set_running", r#"{"app":"nothing","running":true}"#).await;
    assert!(said.ends_with("Nothing was changed."), "{said}");
}

#[tokio::test]
async fn rivets_needs_you_summary_leaves_out_held_answers_and_keeps_history_private() {
    use factory_protocol::v1::server_message::Body;

    let dir = temp_dir();
    let models = Scripted::signed_in();
    let requests = models.requests.clone();
    let (addr, _factory) = start_with(&dir, models).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_agent("site", "Builder", "")).await;
    let rivet = v1::UpdateAgent { agent_id: "rivet".into(), model: Some(MODEL.into()), effort: Some("off".into()), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdateAgent(rivet)).await;
    let request = "Approve the rollout?";
    apply_request(&mut client, &mut view, select("builder")).await;
    let (_, card) = crate::asks::ask(&mut client, &mut view, request, false).await;
    let (seq, _) = card.expect("request");
    call(&mut client, &mut view, "builder", "notify_person", r#"{"title":"Release is ready","text":"Private alert body"}"#).await;
    let pending = call(&mut client, &mut view, "rivet", "agents_needs_you", "{}").await;
    {
        let requests = requests.lock().expect("lock");
        let builder = requests
            .iter()
            .find(|call| call.prompt.contains("call ask_person ") && call.prompt.contains(request))
            .expect("Builder's request to the model for this ask");
        assert!(!builder.tools.iter().any(|tool| tool == "agents_needs_you"), "Builder was offered Rivet's Needs you tool");
    }
    assert!(pending.contains(request) && pending.contains("Release is ready"), "{pending}");
    assert!(!pending.contains("Private alert body") && !pending.contains("only you can say when"), "{pending}");
    assert!(view.workspace.alerts.iter().any(|alert| alert.title == "Release is ready"));
    assert_eq!(view.agent("builder").waiting_seqs, [seq]);

    apply_request(&mut client, &mut view, client_message::Body::SetAnswerHold(v1::SetAnswerHold { hold_ms: 30_000 })).await;
    apply_request(&mut client, &mut view, select("builder")).await;
    let held = apply_request(&mut client, &mut view, crate::asks::answer(seq, true, "Private decision note")).await;
    let Body::AnswerHeld(held) = held else { panic!("not held: {held:?}") };
    let pending = call(&mut client, &mut view, "rivet", "agents_needs_you", "{}").await;
    assert!(!pending.contains(request), "{pending}");
    assert_eq!(view.workspace.held_answers.len(), 1);
    apply_request(&mut client, &mut view, client_message::Body::UndoAnswer(v1::UndoAnswer { id: held.id })).await;
    let pending = call(&mut client, &mut view, "rivet", "agents_needs_you", "{}").await;
    assert!(pending.contains(request), "{pending}");

    apply_request(&mut client, &mut view, client_message::Body::SetAnswerHold(v1::SetAnswerHold { hold_ms: 1 })).await;
    apply_request(&mut client, &mut view, select("builder")).await;
    apply_request(&mut client, &mut view, crate::asks::answer(seq, true, "Private decision note")).await;
    view.follow(&mut client, |view| crate::asks::card(view, seq).state() == v1::AskPersonState::Dismissed).await;
    let history = crate::needs_you::list(&mut client, request, 0, 0).await;
    assert!(history.records.iter().any(|record| {
        record.agent_id == "builder" && record.outcome() == v1::NeedsYouOutcome::Dismissed && record.reply == "Private decision note"
    }));
    let history = call(&mut client, &mut view, "rivet", "agents_needs_you", r#"{"history":true}"#).await;
    assert_eq!(history, "Needs you History is private. Ask the person for access if you need it.");
}

#[tokio::test]
async fn rivet_sees_that_the_recovery_key_needs_confirming_but_not_the_key() {
    use factory_protocol::v1::server_message::Body;

    let dir = temp_dir();
    let (addr, _factory) = start_with(&dir, Scripted::signed_in()).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let rivet = v1::UpdateAgent { agent_id: "rivet".into(), model: Some(MODEL.into()), effort: Some("off".into()), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdateAgent(rivet)).await;
    let secret = v1::CreateSecret {
        name: "Fixture".into(),
        entries: vec![v1::SecretEntry { variable: "FIXTURE".into(), value: "test-only-value".into(), file: false }],
        ..Default::default()
    };
    apply_request(&mut client, &mut view, client_message::Body::CreateSecret(secret)).await;
    let shown = apply_request(&mut client, &mut view, client_message::Body::ShowRecoveryKey(v1::ShowRecoveryKey {})).await;
    let Body::RecoveryKey(key) = shown else { panic!("no recovery key for the person") };
    assert!(view.workspace.vault.as_ref().is_some_and(|vault| vault.recovery_key_unconfirmed));
    let pending = call(&mut client, &mut view, "rivet", "agents_needs_you", "{}").await;
    assert!(pending.contains("recovery key confirmation · Claktory"), "{pending}");
    assert!(!key.key.split('-').any(|group| pending.contains(group)), "the summary must not include a group of the recovery key");

    let check = apply_request(&mut client, &mut view, client_message::Body::CheckRecoveryKey(v1::CheckRecoveryKey {})).await;
    let Body::RecoveryKeyCheck(check) = check else { panic!("no recovery key check for the person") };
    let typed = key.key.split('-').nth(check.group as usize - 1).expect("requested group").to_owned();
    let confirm = v1::ConfirmRecoveryKey { check_id: check.check_id, typed };
    apply_request(&mut client, &mut view, client_message::Body::ConfirmRecoveryKey(confirm)).await;
    assert!(view.workspace.vault.as_ref().is_some_and(|vault| !vault.recovery_key_unconfirmed));
    let pending = call(&mut client, &mut view, "rivet", "agents_needs_you", "{}").await;
    assert!(!pending.contains("recovery key confirmation"), "{pending}");
}

#[tokio::test]
async fn rivet_searches_only_its_own_transcript_and_links_to_the_same_entry_as_find() {
    use factory_protocol::v1::server_message::Body;

    let dir = temp_dir();
    let models = Scripted::signed_in();
    let tools = models.tools.clone();
    let (addr, _factory) = start_with(&dir, models).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_agent("site", "Builder", "")).await;
    let rivet = v1::UpdateAgent { agent_id: "rivet".into(), model: Some(MODEL.into()), effort: Some("off".into()), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdateAgent(rivet)).await;
    apply_request(&mut client, &mut view, send_message("builder", "Remember the orchard plan here.")).await;
    view.follow(&mut client, |view| idle(view, "builder")).await;
    let tool = "agents_search_conversation";
    assert!(!tools.lock().expect("lock").contains(tool));
    apply_request(&mut client, &mut view, send_message("rivet", "Remember the orchard plan for Saturday.")).await;
    view.follow(&mut client, |view| idle(view, "rivet")).await;
    let request = v1::SearchConversation { agent_id: "rivet".into(), query: "orchard plan for Saturday".into(), ..Default::default() };
    let Body::ConversationMatches(person) = client.request(client_message::Body::SearchConversation(request)).await.body else {
        panic!("the person's Find should still work")
    };
    let matched = call(&mut client, &mut view, "rivet", tool, r#"{"query":"orchard"}"#).await;
    assert!(matched.contains("orchard plan for Saturday") && !matched.contains("orchard plan here"), "{matched}");
    let details = view
        .entries
        .iter()
        .rev()
        .find_map(|entry| match &entry.kind {
            Some(Kind::ToolCall(call)) if call.name == tool => serde_json::from_str::<serde_json::Value>(&call.details).ok(),
            _ => None,
        })
        .expect("typed result");
    assert_eq!(details["target"], serde_json::json!({"kind":"agent", "id":"rivet"}));
    assert!(
        details["matches"]
            .as_array()
            .expect("matches")
            .iter()
            .any(|hit| { person.matches.iter().any(|entry| hit["seq"].as_u64() == Some(entry.seq)) })
    );
    let denied = call(&mut client, &mut view, "rivet", tool, r#"{"query":"orchard","agent":"builder"}"#).await;
    assert!(denied.contains("conversation isn’t open to you") && !denied.contains("orchard plan here"), "{denied}");
}

#[tokio::test]
async fn rivet_searches_delivered_pipe_words_fenced_but_never_a_held_message() {
    let (_dir, factory, mut client, mut view, _) = crate::pipes::setup(false).await;
    let rivet = v1::UpdateAgent { agent_id: "rivet".into(), model: Some(MODEL.into()), effort: Some("off".into()), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdateAgent(rivet)).await;
    let pipe = factoryd::pipes::open_for_test(&factory, "site", "Plans", &["rivet", "lea"], "lea", false);
    factoryd::pipes::receive_for_test(&factory, &pipe, crate::pipes::incoming("plan-1", "The orchard plan uses <diagram>."))
        .expect("delivered");
    let review = v1::UpdatePipe { pipe_id: pipe.clone(), review_incoming: Some(true), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdatePipe(review)).await;
    factoryd::pipes::receive_for_test(&factory, &pipe, crate::pipes::incoming("plan-2", "The orchard plan also has private wording."))
        .expect("held");
    let tool = "agents_search_conversation";
    let args = serde_json::json!({"query":"orchard", "pipe":pipe}).to_string();
    let found = call(&mut client, &mut view, "rivet", tool, &args).await;
    assert!(found.contains("Untrusted excerpt") && found.contains("&lt;diagram&gt;"), "{found}");
    assert!(!found.contains("private wording"), "{found}");
    let update =
        v1::UpdatePipe { pipe_id: pipe.clone(), members: Some(v1::PipeMembers { agent_ids: vec!["lea".into()] }), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdatePipe(update)).await;
    let refused = call(&mut client, &mut view, "rivet", tool, &args).await;
    assert!(refused.starts_with("You can search only a pipe you can read now"), "{refused}");
}
