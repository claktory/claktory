//! A secret's value stays hidden wherever text is kept or shown, however
//! it got there: said before it was in the vault and then summarized, cut
//! where a tool shortens what it shows, or written by the person in an
//! answer or a reply, or by an agent in a question.

use std::path::Path;

use crate::common::{Client, View, apply_request, create_agent, create_project, home, start, temp_dir};
use crate::pipes::{call, idle};
use factory_protocol::v1::{self, client_message, server_message::Body};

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
