//! A secret's value stays hidden wherever text is kept or shown, however
//! it got there: said before it was in the vault and then summarized, cut
//! where a tool shortens what it shows, or written by the person in an
//! answer or a reply, or by an agent in a question.

use std::path::Path;

use crate::common::{Client, NOTE_IN_THE_SUMMARY, View, apply_request, create_agent, create_project, home, send_message, start, temp_dir};
use crate::pipes::{call, idle, select};
use factory_protocol::v1::{self, client_message, entry::Kind, server_message::Body};

/// The value, 20 characters, whose first two ("QZ") appear in nothing the
/// tests write around it.
const VALUE: &str = "QZJ7wvq3KpL9mRt2YbNH";

/// A Claktory with a project "Site" and its agent Ana, and the secret AWS
/// holding `VALUE` once `with_secret`.
async fn site(with_secret: bool) -> (std::path::PathBuf, Client, View) {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_agent("site", "Ana", "")).await;
    if with_secret {
        add_secret(&mut client, &mut view).await;
    }
    (dir, client, view)
}

async fn add_secret(client: &mut Client, view: &mut View) {
    let secret = v1::CreateSecret {
        name: "AWS".into(),
        entries: vec![v1::SecretEntry { variable: "AWS_SECRET".into(), value: VALUE.into(), file: false }],
        ..Default::default()
    };
    assert!(!matches!(apply_request(client, view, client_message::Body::CreateSecret(secret)).await, Body::Error(_)));
}

/// The rows of factory.db's `table` that hold `VALUE`, each as all its
/// columns.
fn rows_holding(dir: &Path, table: &str) -> Vec<String> {
    let db = rusqlite::Connection::open(home(dir).db_path()).expect("factory.db");
    let mut statement = db.prepare(&format!("SELECT * FROM {table}")).expect("the table");
    let columns = statement.column_count();
    statement
        .query_map([], |row| (0..columns).map(|at| row.get::<_, rusqlite::types::Value>(at)).collect::<rusqlite::Result<Vec<_>>>())
        .expect("its rows")
        .map(|row| format!("{:?}", row.expect("a row")))
        .filter(|row| row.contains(VALUE))
        .collect()
}

/// What the person writes in an answer to an agent's question, or in a
/// reply on a checklist item, and what an agent writes in a question, is
/// kept with the value hidden.
#[tokio::test]
async fn a_value_in_an_answer_a_reply_or_a_question_is_kept_hidden() {
    let (dir, mut client, mut view) = site(true).await;
    let on = v1::ExtensionChange { id: "checklist".into(), enabled: Some(true), ..Default::default() };
    let on = client_message::Body::UpdateAgent(v1::UpdateAgent { agent_id: "ana".into(), extension: Some(on), ..Default::default() });
    assert!(matches!(apply_request(&mut client, &mut view, on).await, Body::Ack(_)));
    let ask = serde_json::json!({"title": "Which key?", "body": "Paste it here.", "wants_text": true});
    call(&mut client, &mut view, "ana", "ask_person", &ask.to_string()).await;
    let seq = view.agent("ana").waiting_seqs[0];
    let answer =
        client_message::Body::AnswerAsk(v1::AnswerAsk { agent_id: "ana".into(), seq, text: format!("It's {VALUE}"), ..Default::default() });
    assert!(matches!(apply_request(&mut client, &mut view, answer).await, Body::Ack(_)));
    view.follow(&mut client, |view| idle(view, "ana")).await;
    // An agent writes the value in an encoding the person's message to it
    // doesn't show: its question holds the value itself.
    let escaped = format!(r#"{{"title": "Is this it?", "body": "\u0051{}"}}"#, &VALUE[1..]);
    call(&mut client, &mut view, "ana", "ask_person", &escaped).await;

    call(&mut client, &mut view, "ana", "checklist_add", r#"{"items":["Rotate the key"]}"#).await;
    let reply = client_message::Body::SendMessage(v1::SendMessage {
        agent_id: "ana".into(),
        text: format!("The new one is {VALUE}"),
        checklist_item: 1,
        ..Default::default()
    });
    let replied = apply_request(&mut client, &mut view, reply).await;
    assert!(matches!(replied, Body::Ack(_)), "{replied:?}");
    view.follow(&mut client, |view| idle(view, "ana")).await;

    let asks = rows_holding(&dir, "asks");
    let events = rows_holding(&dir, "checklist_events");
    assert!(
        asks.is_empty() && events.is_empty(),
        "the value is kept in a question or its answer: {asks:?}\nand in a checklist item's history: {events:?}"
    );
}

/// A value two secrets hold, written by the person to an agent given only
/// one of them, is named after that one, never the one it wasn't given.
#[tokio::test]
async fn a_shared_value_the_person_writes_is_named_after_the_secret_the_agent_was_given() {
    let (_dir, mut client, mut view) = site(false).await;
    for name in ["Other", "Mine"] {
        let secret = v1::CreateSecret {
            name: name.into(),
            entries: vec![v1::SecretEntry { variable: name.to_uppercase(), value: VALUE.into(), file: false }],
            ..Default::default()
        };
        assert!(!matches!(apply_request(&mut client, &mut view, client_message::Body::CreateSecret(secret)).await, Body::Error(_)));
    }
    let vault = view.workspace.vault.as_ref().expect("the vault");
    let mine = vault.secrets.iter().find(|secret| secret.name == "Mine").expect("Mine").id.clone();
    let grant = client_message::Body::GrantSecret(v1::GrantSecret { id: mine, agent_id: "ana".into(), proof: None, fill_only: false });
    assert!(!matches!(apply_request(&mut client, &mut view, grant).await, Body::Error(_)));
    apply_request(&mut client, &mut view, select("ana")).await;
    apply_request(&mut client, &mut view, send_message("ana", &format!("echo {VALUE}"))).await;
    view.follow(&mut client, |view| view.entries.len() >= 2 && idle(view, "ana")).await;
    let shown = format!("{:?}", view.entries);
    assert!(shown.contains("echo [secret Mine/MINE]"), "{shown}");
    assert!(!shown.contains("Other/") && !shown.contains(VALUE), "{shown}");
}

/// A value said before it was in the vault, then summarized by a model that
/// copies it into the summary, is hidden in the summary as shown and as kept
/// for the conversation that carries on from it.
#[tokio::test]
async fn a_value_said_before_it_was_in_the_vault_is_hidden_in_the_summary() {
    let (dir, mut client, mut view) = site(false).await;
    apply_request(&mut client, &mut view, select("ana")).await;
    apply_request(&mut client, &mut view, send_message("ana", &format!("{NOTE_IN_THE_SUMMARY}{VALUE}"))).await;
    view.follow(&mut client, |view| view.entries.len() >= 2 && idle(view, "ana")).await;
    add_secret(&mut client, &mut view).await;
    let compact = client_message::Body::RunCommand(v1::RunCommand { agent_id: "ana".into(), name: "compact".into(), args: String::new() });
    assert!(matches!(apply_request(&mut client, &mut view, compact).await, Body::Ack(_)));
    let summary = |view: &View| {
        view.entries.iter().find_map(|entry| match &entry.kind {
            Some(Kind::Compaction(compaction)) => Some(compaction.summary.clone()),
            _ => None,
        })
    };
    view.follow(&mut client, |view| summary(view).is_some() && idle(view, "ana")).await;
    let shown = summary(&view).expect("the summary");
    let kept = factoryd::transcript::segment_for_test(&home(&dir).agent_dir("ana"), 2).expect("the conversation after it").to_string();

    assert!(shown.contains("earlier messages."), "{shown}");
    assert!(!shown.contains(VALUE), "the summary shows the value: {shown}");
    assert!(!kept.contains(VALUE), "the summary keeps the value for the conversation that carries on: {kept}");
}

/// Where read_file cuts what it shows (24,000 characters), a value across
/// the cut shows no piece of itself, not even its first two characters.
#[tokio::test]
async fn a_value_across_read_files_cut_shows_no_piece_of_itself() {
    let (dir, mut client, mut view) = site(true).await;
    for before in [2, 10, 18] {
        // "1: " comes before the line, then `before` characters of the
        // value fit before the cut.
        let filler = ".".repeat(factory_agent::tools::MAX_OUTPUT - 3 - before);
        let name = format!("long-{before}.txt");
        std::fs::write(dir.join("site").join(&name), format!("{filler}{VALUE}{}\n", ".".repeat(50))).expect("the file");
        let read = call(&mut client, &mut view, "ana", "read_file", &serde_json::json!({"path": name}).to_string()).await;
        assert!(
            read.contains("[Output truncated."),
            "{before}: not cut, so this proves nothing: {}",
            &read[read.len().saturating_sub(200)..]
        );
        assert!(!read.contains(&VALUE[..2]), "{before}: a piece of the value shows: {}", &read[read.len().saturating_sub(200)..]);
    }
}

/// Where edit_file shows the lines closest to a text it didn't find (each
/// cut at 120 characters), a value across the cut shows no piece of itself.
#[tokio::test]
async fn a_value_across_edit_files_closest_lines_shows_no_piece_of_itself() {
    let (dir, mut client, mut view) = site(true).await;
    for before in [2, 10, 18] {
        let name = format!("near-{before}.txt");
        std::fs::write(dir.join("site").join(&name), format!("{}{VALUE}{}\n", "x".repeat(120 - before), "x".repeat(20))).expect("the file");
        let edit =
            serde_json::json!({"path": name, "edits": [{"oldText": format!("y{}", "x".repeat(110)), "newText": "z", "replaceAll": null}]});
        let said = call(&mut client, &mut view, "ana", "edit_file", &edit.to_string()).await;
        assert!(said.contains("closest lines"), "{before}: no closest lines shown, so this proves nothing: {said}");
        assert!(!said.contains(&VALUE[..2]), "{before}: a piece of the value shows: {said}");
    }
}
