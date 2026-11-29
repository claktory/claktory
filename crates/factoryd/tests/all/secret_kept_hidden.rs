//! A secret's value is hidden wherever Claktory keeps or shows an agent's
//! words, whoever wrote them and however they got there: the agent's own
//! reply and what it passes to its tools, its instructions files, and what
//! was said before the value was in the vault.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::common::{Client, Scripted, View, apply_request, create_agent, create_project, home, send_message, start, start_with, temp_dir};
use crate::pipes::{idle, select};
use factory_protocol::v1::{self, client_message, server_message::Body};

/// The value, too strong to guess.
const VALUE: &str = "Rz5Kq8WmT2xLp7VbN4cHs9Dj";

async fn site(dir: &Path, models: Scripted) -> (Client, View) {
    let (addr, _factory) = start_with(dir, models).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_agent("site", "Ana", "")).await;
    (client, view)
}

async fn add_secret(client: &mut Client, view: &mut View) {
    let secret = v1::CreateSecret {
        name: "Deploy".into(),
        entries: vec![v1::SecretEntry { variable: "DEPLOY_KEY".into(), value: VALUE.into(), file: false }],
        ..Default::default()
    };
    assert!(!matches!(apply_request(client, view, client_message::Body::CreateSecret(secret)).await, Body::Error(_)));
}

/// What the open conversation shows that holds `VALUE`.
fn shown(view: &View) -> Vec<String> {
    view.entries.iter().map(|entry| format!("{entry:?}")).filter(|entry| entry.contains(VALUE)).collect()
}

/// A value said before it was in the vault shows hidden from then on: in
/// the conversation as the app opens it, and after Claktory starts again.
#[tokio::test]
async fn a_value_said_before_it_was_in_the_vault_shows_hidden_once_it_is() {
    let dir = temp_dir();
    let (mut client, mut view) = site(&dir, Scripted::signed_in()).await;
    apply_request(&mut client, &mut view, select("ana")).await;
    apply_request(&mut client, &mut view, send_message("ana", &format!("The key is {VALUE}."))).await;
    view.follow(&mut client, |view| view.entries.len() >= 2 && idle(view, "ana")).await;
    assert!(!shown(&view).is_empty(), "the value didn't show before it was a secret, so this proves nothing");
    add_secret(&mut client, &mut view).await;
    apply_request(&mut client, &mut view, select("ana")).await;
    let opened = shown(&view);

    drop(client);
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, select("ana")).await;
    let again = shown(&view);

    assert!(opened.is_empty(), "the conversation the app opens shows the value: {opened:?}");
    assert!(again.is_empty(), "after Claktory starts again, the conversation shows the value: {again:?}");
}

/// The files of the conversation holding `VALUE`, and the messages agents
/// were sent that do.
fn kept(dir: &Path) -> Vec<String> {
    let root = home(dir).agent_dir("ana");
    let mut found = Vec::new();
    let mut folders = vec![root];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if std::fs::read(&path).is_ok_and(|bytes| bytes.windows(VALUE.len()).any(|window| window == VALUE.as_bytes())) {
                found.push(path.display().to_string());
            }
        }
    }
    let db = rusqlite::Connection::open(home(dir).db_path()).expect("factory.db");
    let mut statement = db.prepare("SELECT summary || ' ' || text FROM messages").expect("the messages");
    let messages = statement.query_map([], |row| row.get::<_, String>(0)).expect("their text");
    found.extend(messages.map(|text| text.expect("a message")).filter(|text| text.contains(VALUE)));
    found
}

/// A value said before it was in the vault is written again hidden, in the
/// conversation's files (its versions set aside too, and a conversation
/// /clear archived) and in the messages agents were sent; the conversation
/// goes on after.
#[tokio::test]
async fn a_value_said_before_it_was_in_the_vault_is_kept_hidden_once_it_is() {
    let dir = temp_dir();
    let (mut client, mut view) = site(&dir, Scripted::signed_in()).await;
    apply_request(&mut client, &mut view, select("ana")).await;
    apply_request(&mut client, &mut view, send_message("ana", &format!("The key is {VALUE}."))).await;
    view.follow(&mut client, |view| view.entries.len() >= 2 && idle(view, "ana")).await;
    let agent = home(&dir).agent_dir("ana");
    let segment = std::fs::read_dir(&agent)
        .expect("its folder")
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("segment-")))
        .expect("its conversation's file");
    for kept in ["archive/1/segment-0001.jsonl", "branches/1/segment-0001.json"] {
        let copy = agent.join(kept);
        std::fs::create_dir_all(copy.parent().expect("a folder")).expect("the folder");
        let bytes = std::fs::read(&segment).expect("the file");
        if kept.ends_with(".json") {
            let messages: Vec<serde_json::Value> =
                bytes.split(|byte| *byte == b'\n').filter_map(|line| serde_json::from_slice::<serde_json::Value>(line).ok()?.get("message").cloned()).collect();
            std::fs::write(&copy, serde_json::to_vec(&serde_json::json!({ "messages": messages })).expect("JSON")).expect("the copy");
        } else {
            std::fs::write(&copy, bytes).expect("the copy");
        }
    }
    let before = kept(&dir);
    assert!(before.len() >= 4, "the value isn't in the files and messages, so this proves nothing: {before:?}");

    add_secret(&mut client, &mut view).await;
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut after = kept(&dir);
    while !after.is_empty() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
        after = kept(&dir);
    }
    let rewritten = std::fs::read_to_string(&segment).expect("the file");
    apply_request(&mut client, &mut view, send_message("ana", "Go on")).await;
    view.follow(&mut client, |view| view.entries.len() >= 4 && idle(view, "ana")).await;

    assert!(after.is_empty(), "the value is still kept in: {after:?}");
    assert!(rewritten.contains("The key is [secret Deploy/DEPLOY_KEY]."), "the conversation is kept hidden: {rewritten}");
    assert!(shown(&view).is_empty() && view.entries.len() >= 4, "the conversation goes on, hidden: {:?}", view.entries);
}
