//! A value a secret had before stays hidden after the person edits the
//! secret or deletes it, and after Claktory starts again: an agent may have
//! read it, and could write it out later.

use std::path::Path;

use crate::common::{Client, Scripted, View, apply_request, create_agent, send_message, start, start_with, temp_dir};
use crate::pipes::{idle, select};
use factory_protocol::v1::{self, client_message, entry::Kind, server_message::Body};

/// The values, too strong to guess: the first, and the one an edit puts in
/// its place.
const VALUE: &str = "Rz5Kq8WmT2xLp7VbN4cHs9Dj";
const NEW: &str = "Pq3Lx9VnB6tYw2KsM8dRf4Gh";

async fn connect(addr: std::net::SocketAddr) -> (Client, View) {
    let (client, workspace, _) = Client::connect(addr).await;
    (client, View { workspace, ..View::default() })
}

/// What Ana's reply shows when she writes `value`, which the person's
/// message asks for escaped, so it isn't in their words.
async fn writes(client: &mut Client, view: &mut View, value: &str) -> String {
    apply_request(client, view, select("ana")).await;
    let escaped = format!("\\u{:04x}{}", u32::from(value.as_bytes()[0]), &value[1..]);
    let before = view.entries.len();
    apply_request(client, view, send_message("ana", &format!("say \"{escaped}\""))).await;
    view.follow(client, |view| {
        idle(view, "ana") && view.entries[before..].iter().any(|entry| matches!(entry.kind, Some(Kind::Assistant(_))))
    })
    .await;
    view.entries[before..]
        .iter()
        .find_map(|entry| match &entry.kind {
            Some(Kind::Assistant(text)) => Some(text.text.clone()),
            _ => None,
        })
        .expect("her reply")
}

fn assert_hidden(said: &str, value: &str) {
    assert!(!said.contains(value) && said.contains("[secret"), "{said}");
}

async fn edit(client: &mut Client, view: &mut View, value: &str) {
    let entries = vec![v1::SecretEntry { variable: "DEPLOY_KEY".into(), value: value.into(), file: false }];
    let edit = v1::UpdateSecret { id: "Deploy".into(), name: "Deploy".into(), description: String::new(), entries };
    assert!(matches!(apply_request(client, view, client_message::Body::UpdateSecret(edit)).await, Body::Ack(_)));
}

async fn site(dir: &Path) -> (Client, View) {
    let (addr, _factory) = start_with(dir, Scripted::signed_in()).await;
    let (mut client, mut view) = connect(addr).await;
    apply_request(&mut client, &mut view, create_agent("", "Ana", "")).await;
    let secret = v1::CreateSecret {
        name: "Deploy".into(),
        entries: vec![v1::SecretEntry { variable: "DEPLOY_KEY".into(), value: VALUE.into(), file: false }],
        ..Default::default()
    };
    assert!(!matches!(apply_request(&mut client, &mut view, client_message::Body::CreateSecret(secret)).await, Body::Error(_)));
    (client, view)
}

/// Edited: the old value and the new are hidden; after Claktory starts
/// again, the old one still is.
#[tokio::test]
async fn a_value_edited_away_stays_hidden_after_a_restart() {
    let dir = temp_dir();
    let (mut client, mut view) = site(&dir).await;
    edit(&mut client, &mut view, NEW).await;
    assert_hidden(&writes(&mut client, &mut view, VALUE).await, VALUE);
    assert_hidden(&writes(&mut client, &mut view, NEW).await, NEW);

    drop(client);
    let (addr, _factory) = start(&dir).await;
    let (mut client, mut view) = connect(addr).await;
    assert_hidden(&writes(&mut client, &mut view, VALUE).await, VALUE);
}

/// Deleted: its value stays hidden, after a restart too.
#[tokio::test]
async fn a_deleted_secrets_value_stays_hidden() {
    let dir = temp_dir();
    let (mut client, mut view) = site(&dir).await;
    let delete = client_message::Body::DeleteSecret(v1::DeleteSecret { id: "Deploy".into(), ..Default::default() });
    assert!(!matches!(apply_request(&mut client, &mut view, delete).await, Body::Error(_)));
    assert_hidden(&writes(&mut client, &mut view, VALUE).await, VALUE);

    drop(client);
    let (addr, _factory) = start(&dir).await;
    let (mut client, mut view) = connect(addr).await;
    assert_hidden(&writes(&mut client, &mut view, VALUE).await, VALUE);
}
