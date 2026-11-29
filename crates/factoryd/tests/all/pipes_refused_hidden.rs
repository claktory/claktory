//! A pipe message that isn't sent is kept for the person to read, with
//! every value in the vault hidden, even one saved after it was written.

use crate::common::{Client, View, apply_request, home};
use crate::pipes::{call, setup};
use factory_protocol::v1::{self, client_message, server_message::Body};
use std::path::Path;

/// Strong enough that every check hides it, whoever wasn't given it.
const VALUE: &str = "Hq7Zr2Vx9KpLm4TwYc3N";

async fn save_value(client: &mut Client, view: &mut View) -> String {
    let secret = v1::CreateSecret {
        name: "Staging".into(),
        entries: vec![v1::SecretEntry { variable: "STAGING_KEY".into(), value: VALUE.into(), file: false }],
        ..Default::default()
    };
    assert!(!matches!(apply_request(client, view, client_message::Body::CreateSecret(secret)).await, Body::Error(_)));
    view.workspace.vault.clone().expect("vault").secrets.iter().find(|secret| secret.name == "Staging").expect("it").id.clone()
}

/// The pipe's rows in factory.db that still hold `VALUE`, as they're kept.
fn kept(dir: &Path, pipe: &str) -> Vec<String> {
    let db = rusqlite::Connection::open(home(dir).db_path()).expect("factory.db");
    let mut statement = db.prepare("SELECT seq, state, text, note FROM pipe_messages WHERE pipe = ?1").expect("pipe_messages");
    let rows = statement
        .query_map([pipe], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?)))
        .expect("its rows");
    rows.map(|row| row.expect("a row"))
        .filter(|(_, _, text, note)| text.contains(VALUE) || note.contains(VALUE))
        .map(|(seq, state, text, note)| format!("{seq} ({state}): {text:?}, note {note:?}"))
        .collect()
}

#[tokio::test]
async fn a_held_message_refused_for_a_value_saved_after_it_was_written_keeps_it_hidden() {
    let (dir, factory, mut client, mut view, pipe) = setup(true).await;
    let held =
        call(&mut client, &mut view, "lea", "pipe_send", &serde_json::json!({"text": format!("The staging key is {VALUE}.")}).to_string())
            .await;
    assert!(held.starts_with("Held for"), "{held}");
    let seq = factoryd::pipes::messages_for_test(&factory, &pipe).last().expect("the message").seq;

    // The person saves its value as a secret, given to Lea, then lets the
    // message go: it's refused for holding it.
    let id = save_value(&mut client, &mut view).await;
    let grant = v1::GrantSecret { id, agent_id: "lea".into(), proof: None, fill_only: false };
    assert!(!matches!(apply_request(&mut client, &mut view, client_message::Body::GrantSecret(grant)).await, Body::Error(_)));
    let send = v1::DecidePipeMessage { pipe_id: pipe.clone(), seq, allow: true, ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::DecidePipeMessage(send)).await;
    let refused = factoryd::pipes::messages_for_test(&factory, &pipe).into_iter().find(|message| message.seq == seq).expect("it");
    assert_eq!((refused.state(), refused.note.as_str()), (v1::PipeMessageState::Refused, "It contains your secret Staging."));

    assert_eq!(kept(&dir, &pipe), Vec::<String>::new(), "factory.db keeps the value of a message refused for holding it");
}

/// The other ways a message ends up refused keep no value either: the
/// other side refusing it (its reason quoting the value back too), and the
/// pipe closing before it went.
#[tokio::test]
async fn a_message_refused_by_the_other_side_or_left_when_the_pipe_closes_keeps_a_saved_value_hidden() {
    let (dir, factory, mut client, mut view, pipe) = setup(false).await;
    let theirs = factoryd::pipes::sent_for_test(&factory, &pipe, &format!("Use {VALUE} for staging."), false);
    let waiting = factoryd::pipes::sent_for_test(&factory, &pipe, &format!("Again: {VALUE}."), false);
    save_value(&mut client, &mut view).await;

    factoryd::pipes::refused_for_test(&factory, &pipe, theirs, &format!("We don't take keys like {VALUE}."));
    let close = v1::SetPipeState { pipe_id: pipe.clone(), action: v1::PipeAction::Close.into() };
    apply_request(&mut client, &mut view, client_message::Body::SetPipeState(close)).await;
    let states: Vec<_> = factoryd::pipes::messages_for_test(&factory, &pipe)
        .into_iter()
        .filter(|message| [theirs, waiting].contains(&message.seq))
        .map(|message| message.state())
        .collect();
    assert_eq!(states, [v1::PipeMessageState::Refused; 2]);
    // One that had left before the pipe closed went after all: delivered,
    // with nothing saying the pipe closed before it went.
    factoryd::pipes::delivered_for_test(&factory, &pipe, waiting);
    let went = factoryd::pipes::messages_for_test(&factory, &pipe).into_iter().find(|message| message.seq == waiting).expect("it");
    assert_eq!((went.state(), went.note.as_str()), (v1::PipeMessageState::Delivered, ""));

    assert_eq!(kept(&dir, &pipe), Vec::<String>::new(), "factory.db keeps the value of a message that wasn't sent");
}

/// A message of Lea's that's refused (here, with no other side to take
/// it), holding a value easy to guess that she wasn't given, keeps it
/// hidden too, as the app shows it.
#[tokio::test]
async fn a_refused_message_keeps_even_a_value_easy_to_guess_hidden() {
    let (dir, factory, mut client, mut view, pipe) = setup(true).await;
    let held = call(&mut client, &mut view, "lea", "pipe_send", r#"{"text": "Is it 4821 now?"}"#).await;
    assert!(held.starts_with("Held for"), "{held}");
    let seq = factoryd::pipes::messages_for_test(&factory, &pipe).last().expect("the message").seq;
    let pin = v1::CreateSecret {
        name: "PIN".into(),
        entries: vec![v1::SecretEntry { variable: "PIN".into(), value: "4821".into(), file: false }],
        ..Default::default()
    };
    assert!(!matches!(apply_request(&mut client, &mut view, client_message::Body::CreateSecret(pin)).await, Body::Error(_)));
    let send = v1::DecidePipeMessage { pipe_id: pipe.clone(), seq, allow: true, ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::DecidePipeMessage(send)).await;

    let shown = factoryd::pipes::messages_for_test(&factory, &pipe).into_iter().find(|message| message.seq == seq).expect("it");
    assert_eq!((shown.state(), shown.text.as_str()), (v1::PipeMessageState::Refused, "Is it [secret PIN/PIN] now?"));
    let db = rusqlite::Connection::open(home(&dir).db_path()).expect("factory.db");
    let kept: String = db
        .query_row("SELECT text FROM pipe_messages WHERE pipe = ?1 AND state = 'refused'", [&pipe], |row| row.get(0))
        .expect("the refused row");
    assert_eq!(kept, "Is it [secret PIN/PIN] now?");
}
