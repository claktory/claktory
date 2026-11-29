//! A secret's value someone writes where the person reads it (an agent's
//! question or alert, the person's answer, a reply on a checklist item, a
//! proposal) is kept and notified hidden, as `[secret NAME/VARIABLE]`:
//! nowhere in factory.db, and never on a lock screen.

use factory_protocol::v1::{self, client_message, server_message::Body};

use crate::common::{Client, MODEL, View, apply_request, create_agent, create_project, start, temp_dir};
use crate::notify::{run, settings};

const VALUE: &str = "tok-5521-q8Zr0nXbV3mK";
const HIDDEN: &str = "[secret Deploy/TOKEN]";
/// The value as an agent's tool call can carry it, its last character
/// escaped in JSON: the message asking for the call doesn't hold it, but the
/// call does.
const ESCAPED: &str = r"tok-5521-q8Zr0nXbV3m\u004b";

/// factory.db as it is on disk, its write-ahead log included.
fn on_disk(dir: &std::path::Path) -> String {
    let mut bytes = std::fs::read(dir.join("home/factory.db")).expect("factory.db");
    bytes.extend(std::fs::read(dir.join("home/factory.db-wal")).unwrap_or_default());
    String::from_utf8_lossy(&bytes).into_owned()
}

#[tokio::test]
async fn values_in_questions_answers_replies_alerts_and_proposals_are_kept_and_notified_hidden() {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect_as(addr, v1::DeviceKind::Phone).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_agent("site", "Builder", "")).await;
    apply_request(&mut client, &mut view, settings(|_| {})).await;
    let on = v1::ExtensionChange { id: "checklist".into(), enabled: Some(true), ..Default::default() };
    let update = v1::UpdateAgent { agent_id: "builder".into(), extension: Some(on), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdateAgent(update)).await;
    let secret = v1::CreateSecret {
        name: "Deploy".into(),
        entries: vec![v1::SecretEntry { variable: "TOKEN".into(), value: VALUE.into(), file: false }],
        ..Default::default()
    };
    apply_request(&mut client, &mut view, client_message::Body::CreateSecret(secret)).await;
    let mut notes = Vec::new();

    // The agent's question, and the notification it makes.
    let ask = format!(r#"call ask_person {{"title": "Use {ESCAPED}?", "body": "The key is {ESCAPED}."}}"#);
    run(&mut client, &mut view, &mut notes, "builder", &ask).await;
    let needs = notes.iter().find(|note| note.kind() == v1::NotifyKind::NeedsYou).expect("the question's notification");
    assert_eq!(needs.body, format!("Use {HIDDEN}?"));

    // A command a request would run exactly as shown: refused instead.
    let command = format!(r#"call ask_person {{"title": "Deploy", "body": "Deploys.", "command": "deploy --key {ESCAPED}"}}"#);
    let refused = run(&mut client, &mut view, &mut notes, "builder", &command).await;
    assert_eq!(refused, "The command holds a secret's value, which a request never shows. Nothing was asked.");

    // The person's answer.
    let seq = view.agent("builder").waiting_seqs[0];
    let answer = v1::AnswerAsk { agent_id: "builder".into(), seq, text: format!("Yes, {VALUE}"), ..Default::default() };
    assert!(matches!(apply_request(&mut client, &mut view, client_message::Body::AnswerAsk(answer)).await, Body::Ack(_)));

    // The agent's alert.
    notes.clear();
    let alert = format!(r#"call notify_person {{"title": "{ESCAPED} leaked", "text": "Rotate {ESCAPED} now."}}"#);
    run(&mut client, &mut view, &mut notes, "builder", &alert).await;
    let sent = notes.iter().find(|note| note.kind() == v1::NotifyKind::Alert).expect("the alert's notification");
    assert_eq!(sent.body, format!("{HIDDEN} leaked\nRotate {HIDDEN} now."));

    // The person's reply on a checklist item.
    run(&mut client, &mut view, &mut notes, "builder", &format!(r#"call checklist_add {{"items": ["Rotate {ESCAPED}"]}}"#)).await;
    let reply = v1::SendMessage {
        agent_id: "builder".into(),
        text: format!("Use {VALUE} until then."),
        checklist_item: 1,
        ..Default::default()
    };
    let replied = apply_request(&mut client, &mut view, client_message::Body::SendMessage(reply)).await;
    assert!(matches!(replied, Body::Ack(_)), "{replied:?}");

    // A proposal to Rivet.
    let proposal = format!(r#"{{"title": "Give Builder the key", "message": "Give Builder {ESCAPED}."}}"#);
    let rivet = v1::UpdateAgent { agent_id: "rivet".into(), model: Some(MODEL.into()), effort: Some("off".into()), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdateAgent(rivet)).await;
    run(&mut client, &mut view, &mut notes, "builder", &format!("call propose_to_rivet {proposal}")).await;

    let db = rusqlite::Connection::open(dir.join("home/factory.db")).expect("db");
    let ask: (String, String, String) =
        db.query_row("SELECT title, body, answer FROM asks", [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).expect("the question");
    assert_eq!(ask, (format!("Use {HIDDEN}?"), format!("The key is {HIDDEN}."), format!("Yes, {HIDDEN}")));
    let alert: (String, String) = db.query_row("SELECT title, text FROM alerts", [], |row| Ok((row.get(0)?, row.get(1)?))).expect("the alert");
    assert_eq!(alert, (format!("{HIDDEN} leaked"), format!("Rotate {HIDDEN} now.")));
    let replied: String =
        db.query_row("SELECT value FROM checklist_events WHERE kind = 'reply'", [], |row| row.get(0)).expect("the reply");
    assert_eq!(replied, format!("Use {HIDDEN} until then."));
    let proposed: String = db.query_row("SELECT text FROM proposals", [], |row| row.get(0)).expect("the proposal");
    assert_eq!(proposed, format!("Give Builder {HIDDEN}."));
    drop(db);
    assert!(!on_disk(&dir).contains(VALUE), "the value is in factory.db");
}
