//! An admin agent asks to install the update that's ready (updates_install):
//! a card the person approves, which then does what Update does, and
//! nothing before. It's bound to what it shows and to the release's files,
//! worked out again at approval; the asker hears how it went, after the
//! restart when there's one.

use factory_protocol::v1::{self, UpdateRequestState as State, client_message::Body as Request, entry::Kind, server_message::Body};
use serde_json::json;

use crate::common::{Client, MODEL, View, apply_request, create_agent, send_message, start, temp_dir};

fn idle(view: &View, agent: &str) -> bool {
    let agent = view.agent(agent);
    agent.status() == v1::AgentStatus::Idle && agent.queued_messages == 0
}

/// What `agent`'s call of `tool` with `args` answered.
async fn call(client: &mut Client, view: &mut View, agent: &str, tool: &str, args: serde_json::Value) -> String {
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

/// The latest card in the conversation shown, with its seq.
fn card(view: &View) -> Option<(u64, v1::UpdateRequest)> {
    view.entries.iter().rev().find_map(|entry| match &entry.kind {
        Some(Kind::UpdateRequest(card)) => Some((entry.seq, card.clone())),
        _ => None,
    })
}

fn states(view: &View) -> Vec<State> {
    view.entries
        .iter()
        .filter_map(|entry| match &entry.kind {
            Some(Kind::UpdateRequest(card)) => Some(card.state()),
            _ => None,
        })
        .collect()
}

fn decide(seq: u64, approve: bool, digest: &str) -> Request {
    Request::DecideUpdateRequest(v1::DecideUpdateRequest { agent_id: "rivet".into(), seq, approve, digest: digest.into(), ..Default::default() })
}

/// What the conversation shown was told by Claktory, every event's text.
fn told(view: &View) -> String {
    view.entries
        .iter()
        .filter_map(|entry| match &entry.kind {
            Some(Kind::Event(event)) => Some(event.text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

async fn history(client: &mut Client, view: &mut View) -> Vec<v1::NeedsYouRecord> {
    let list = v1::ListNeedsYouHistory { query: String::new(), before_ms: 0, limit: 0 };
    let Body::NeedsYouHistory(history) = apply_request(client, view, Request::ListNeedsYouHistory(list)).await else { panic!("history") };
    history.records.into_iter().filter(|record| record.kind() == v1::NeedsYouRecordKind::UpdateRequest).collect()
}

/// Publishes the release `version` into the home, its backend `bytes`;
/// `backend` names the backend it brings when that's another ("dev": the
/// one running, so only the app changes).
fn publish(dir: &std::path::Path, version: &str, bytes: &str, backend: Option<&str>) {
    let release = dir.join("home/releases").join(version);
    std::fs::create_dir_all(&release).expect("mkdir");
    std::fs::write(release.join(factoryd::home::program("factoryd")), bytes).expect("write");
    if let Some(backend) = backend {
        std::fs::write(release.join("backend-version"), format!("{backend}\n")).expect("write");
    }
    std::fs::write(dir.join("home/releases/latest"), version).expect("write");
}

async fn rivet_answers(client: &mut Client, view: &mut View) {
    let rivet = v1::UpdateAgent { agent_id: "rivet".into(), model: Some(MODEL.into()), effort: Some("off".into()), ..Default::default() };
    apply_request(client, view, Request::UpdateAgent(rivet)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_update_goes_in_only_when_the_person_approves_the_card_as_it_reads_now() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    rivet_answers(&mut client, &mut view).await;
    let ask = |version: &str| json!({"version": version, "reason": "it fixes the stalls"});

    // Nothing ready: no card.
    let refused = call(&mut client, &mut view, "rivet", "updates_install", ask("v9.0.4")).await;
    assert!(refused.contains("No update is ready to install"), "{refused}");
    publish(&dir, "v9.0.4", "backend one", None);
    view.follow(&mut client, |view| view.workspace.latest_release == "v9.0.4").await;
    // Only the very version ready.
    let refused = call(&mut client, &mut view, "rivet", "updates_install", ask("v9.0.3")).await;
    assert!(refused.contains("The update ready to install is v9.0.4, not v9.0.3"), "{refused}");
    assert!(card(&view).is_none());

    // An agent that isn't an admin can't ask, even with the extension on.
    apply_request(&mut client, &mut view, create_agent("", "Lea", "")).await;
    let on = v1::ExtensionChange { id: "resources".into(), enabled: Some(true), ..Default::default() };
    let on = Request::UpdateAgent(v1::UpdateAgent { agent_id: "lea".into(), extension: Some(on), ..Default::default() });
    assert!(matches!(apply_request(&mut client, &mut view, on).await, Body::Ack(_)));
    let lea = call(&mut client, &mut view, "lea", "extension_call", json!({"tool": "updates_install", "args": ask("v9.0.4")})).await;
    assert!(!lea.starts_with("Asked"), "{lea}");
    assert!(card(&view).is_none());

    // Rivet asks: a card, and nothing installs.
    let asked = call(&mut client, &mut view, "rivet", "updates_install", ask("v9.0.4")).await;
    assert!(asked.starts_with("Asked"), "{asked}");
    let (seq, shown) = card(&view).expect("the card");
    assert_eq!(shown.state(), State::Pending);
    assert_eq!((shown.from.as_str(), shown.to.as_str(), shown.backend.as_str()), ("dev", "v9.0.4", "v9.0.4"));
    assert!(!shown.app_only && !shown.app, "{shown:?}");
    assert_eq!(shown.reason, "it fixes the stalls");

    // Neither an agent's command nor the test person can approve it.
    let mut tool = Client::open(addr).await;
    let hello = v1::Hello {
        protocol_version: factory_protocol::PROTOCOL_VERSION,
        client_version: "factoryd-cli test".into(),
        token: crate::common::tool_token(addr),
        ..Default::default()
    };
    tool.send(v1::ClientMessage { id: 1, body: Some(Request::Hello(hello)) }).await;
    tool.welcomed().await;
    assert!(matches!(tool.request(decide(seq, true, &shown.digest)).await.body, Body::Error(_)));
    assert!(factoryd::authority::test_person_may_for_tests(&factory, &decide(seq, true, &shown.digest)).await.is_err());

    // The release's backend changed since: the approval of what the card
    // showed does nothing, and the card is bound to what's there now.
    publish(&dir, "v9.0.4", "backend two", None);
    let reply = apply_request(&mut client, &mut view, decide(seq, true, &shown.digest)).await;
    assert!(matches!(&reply, Body::Error(error) if error.message.contains("This changed since you read it")), "{reply:?}");
    view.follow(&mut client, |view| card(view).is_some_and(|(_, now)| now.digest != shown.digest)).await;
    let (_, now) = card(&view).expect("the card");
    assert_eq!(now.state(), State::Pending);
    assert!(!dir.join("home/bin").join(factoryd::home::program("factoryd")).exists(), "nothing installed");

    // Declined: nothing, and Rivet is told.
    assert!(matches!(apply_request(&mut client, &mut view, decide(seq, false, "")).await, Body::Ack(_)));
    view.follow(&mut client, |view| told(view).contains("declined updating Claktory to v9.0.4")).await;
    assert_eq!(card(&view).expect("the card").1.state(), State::Declined);

    // Asking again replaces the card waiting.
    call(&mut client, &mut view, "rivet", "updates_install", ask("v9.0.4")).await;
    call(&mut client, &mut view, "rivet", "updates_install", ask("v9.0.4")).await;
    assert_eq!(states(&view), [State::Declined, State::Replaced, State::Pending]);

    // An update of the app alone: approved, it goes in without a restart,
    // and Rivet is told.
    publish(&dir, "v9.0.5", "backend three", Some("dev"));
    view.follow(&mut client, |view| view.workspace.latest_release == "v9.0.5").await;
    call(&mut client, &mut view, "rivet", "updates_install", ask("v9.0.5")).await;
    let (seq, shown) = card(&view).expect("the card");
    assert!(shown.app_only && shown.backend == "dev", "{shown:?}");
    let reply = apply_request(&mut client, &mut view, decide(seq, true, &shown.digest)).await;
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
    view.follow(&mut client, |view| card(view).is_some_and(|(_, card)| card.state() == State::Installed)).await;
    view.follow(&mut client, |view| told(view).contains("approved updating Claktory to v9.0.5: it went in")).await;
    assert!(!dir.join("home/bin").join(factoryd::home::program("factoryd")).exists(), "the backend wasn't replaced");
    assert!(!card(&view).expect("the card").1.device.is_empty(), "the device it was approved on");

    let records = history(&mut client, &mut view).await;
    let titles: Vec<&str> = records.iter().map(|record| record.title.as_str()).collect();
    assert_eq!(titles, ["Rivet asked to update Claktory to v9.0.5", "Rivet asked to update Claktory to v9.0.4"]);
    assert_eq!(records[0].outcome(), v1::NeedsYouOutcome::Approved);
    assert_eq!(records[1].outcome(), v1::NeedsYouOutcome::Denied);
    assert_eq!(records[0].agent_reason, "it fixes the stalls");
    assert!(records[0].answered_on.is_some(), "{:?}", records[0]);
    assert_eq!(records[0].update_request.as_ref().map(|card| card.state()), Some(State::Installed));
}

/// After the restart an approved card's update made, the asker hears that
/// Claktory restarted on it, or that it went back, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_asker_hears_after_the_restart_whether_the_update_went_in() {
    let dir = temp_dir();
    let home = crate::common::home(&dir);
    let mut ids = Vec::new();
    {
        let (addr, _factory) = start(&dir).await;
        let (mut client, workspace, _) = Client::connect(addr).await;
        let mut view = View { workspace, ..View::default() };
        rivet_answers(&mut client, &mut view).await;
        publish(&dir, "v9.0.4", "backend", None);
        view.follow(&mut client, |view| view.workspace.latest_release == "v9.0.4").await;
        for _ in 0..2 {
            call(&mut client, &mut view, "rivet", "updates_install", json!({"version": "v9.0.4", "reason": "a fix"})).await;
            ids.push(card(&view).expect("the card").1.id);
        }
    }
    // Approved on a device, as decide leaves it before the backend stops.
    let approve = |id: &str| {
        let db = rusqlite::Connection::open(home.db_path()).expect("the records");
        db.execute("UPDATE update_requests SET state = 'approved', decided = 1, device = 'Mac' WHERE id = ?1", [id]).expect("approved");
    };
    let record = |to: &str, id: &str| {
        let record = json!({"from": "v9.0.3", "to": to, "by": "Mac", "by_device_id": "d1", "started_ms": 1, "asker": "rivet", "request": id});
        std::fs::write(home.update_record_path(), record.to_string()).expect("record");
    };

    // It went in: this backend is its version ("dev" in tests), with no trial.
    approve(&ids[1]);
    record("dev", &ids[1]);
    {
        let (addr, _factory) = start(&dir).await;
        let (mut client, workspace, _) = Client::connect(addr).await;
        let mut view = View { workspace, ..View::default() };
        apply_request(&mut client, &mut view, Request::SelectAgent(v1::SelectAgent { agent_id: "rivet".into() })).await;
        view.follow(&mut client, |view| told(view).contains("Claktory restarted on v9.0.4")).await;
        view.follow(&mut client, |view| card(view).is_some_and(|(_, card)| card.state() == State::Installed)).await;
        assert_eq!(view.workspace.last_update.as_ref().map(|record| record.asker_id.as_str()), Some("rivet"));
    }

    // It didn't start, and the supervisor went back: failed, saying why.
    approve(&ids[0]);
    record("v9.0.4", &ids[0]);
    let failed = json!({"version": "v9.0.4", "back_to": "dev", "reason": "It couldn't serve the app."});
    std::fs::write(home.update_failed_path(), failed.to_string()).expect("failed");
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, Request::SelectAgent(v1::SelectAgent { agent_id: "rivet".into() })).await;
    let why = "Claktory tried v9.0.4 but it didn't start, so it went back to dev. It couldn't serve the app.";
    view.follow(&mut client, |view| told(view).contains(why)).await;
    let first = view.entries.iter().find_map(|entry| match &entry.kind {
        Some(Kind::UpdateRequest(card)) if card.id == ids[0] => Some(card.clone()),
        _ => None,
    });
    assert_eq!(first.as_ref().map(|card| (card.state(), card.error.as_str())), Some((State::Failed, why)));
    // Told once: the first card's restart isn't told again.
    assert_eq!(told(&view).matches("Claktory restarted on v9.0.4").count(), 1, "{}", told(&view));
}
