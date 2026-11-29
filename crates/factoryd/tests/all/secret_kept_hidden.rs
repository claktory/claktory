//! A secret's value is hidden wherever Claktory keeps or shows an agent's
//! words, whoever wrote them and however they got there: the agent's own
//! reply and what it passes to its tools, its instructions files, and what
//! was said before the value was in the vault.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::common::{Client, Scripted, View, apply_request, create_agent, create_project, home, send_message, start, start_with, temp_dir};
use crate::pipes::{call, idle, select};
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
    let branch = serde_json::json!({
        "id": "1", "label": format!("The key is {VALUE}."), "set_aside_ms": 1, "fork": {"segment": 1, "index": 0, "ms": 1}, "messages": 1,
    });
    std::fs::write(agent.join("branches/1/branch.json"), serde_json::to_vec_pretty(&branch).expect("JSON")).expect("its label");
    let before = kept(&dir);
    assert!(before.len() >= 5, "the value isn't in the files and messages, so this proves nothing: {before:?}");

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

    let list = client_message::Body::ListBranches(v1::ListBranches { agent_id: "ana".into() });
    let Body::Branches(versions) = client.request(list).await.body else { panic!("no versions") };

    assert!(after.is_empty(), "the value is still kept in: {after:?}");
    assert!(rewritten.contains("The key is [secret Deploy/DEPLOY_KEY]."), "the conversation is kept hidden: {rewritten}");
    let labels: Vec<&str> = versions.branches.iter().map(|branch| branch.label.as_str()).collect();
    assert_eq!(labels, ["The key is [secret Deploy/DEPLOY_KEY]."]);
    assert!(shown(&view).is_empty() && view.entries.len() >= 4, "the conversation goes on, hidden: {:?}", view.entries);
}

/// `VALUE` as a JSON string's insides with its first letter escaped: what
/// a model writes in its reply or a tool's arguments, which the person's
/// message holding these words doesn't show.
fn escaped() -> String {
    format!("\\u0052{}", &VALUE[1..])
}

async fn turn_on(client: &mut Client, view: &mut View, extension: &str) {
    let on = v1::ExtensionChange { id: extension.into(), enabled: Some(true), ..Default::default() };
    let on = client_message::Body::UpdateAgent(v1::UpdateAgent { agent_id: "ana".into(), extension: Some(on), ..Default::default() });
    assert!(matches!(apply_request(client, view, on).await, Body::Ack(_)));
}

/// Where Claktory's home keeps `VALUE`: each file (but the vault's) and
/// each row of factory.db holding it.
fn kept_anywhere(dir: &Path) -> Vec<String> {
    let root = home(dir).root().to_owned();
    let mut found = Vec::new();
    let mut folders = vec![root.clone()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            if path == root.join("vault") || name.starts_with("factory.db") {
                continue;
            }
            if path.is_dir() {
                folders.push(path);
            } else if std::fs::read(&path).is_ok_and(|bytes| bytes.windows(VALUE.len()).any(|window| window == VALUE.as_bytes())) {
                found.push(path.display().to_string());
            }
        }
    }
    let db = rusqlite::Connection::open(home(dir).db_path()).expect("factory.db");
    let tables: Vec<String> = db
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .expect("the tables")
        .query_map([], |row| row.get(0))
        .expect("their names")
        .map(|name| name.expect("a name"))
        .collect();
    for table in tables {
        let mut statement = db.prepare(&format!("SELECT * FROM \"{table}\"")).expect("the table");
        let columns = statement.column_count();
        let rows = statement
            .query_map([], |row| (0..columns).map(|at| row.get::<_, rusqlite::types::Value>(at)).collect::<rusqlite::Result<Vec<_>>>())
            .expect("its rows");
        for row in rows {
            let row = format!("{:?}", row.expect("a row"));
            if row.contains(VALUE) {
                found.push(format!("{table}: {row}"));
            }
        }
    }
    found
}

/// An agent's own reply, and what it passes to its tools (a checklist
/// item, a memory note), holding a value in the vault are kept and shown
/// with the value hidden, though the agent wrote it in an encoding no
/// message to it showed.
#[tokio::test]
async fn an_agents_reply_and_tool_arguments_keep_a_value_hidden() {
    let dir = temp_dir();
    let (mut client, mut view) = site(&dir, Scripted::signed_in()).await;
    add_secret(&mut client, &mut view).await;
    turn_on(&mut client, &mut view, "checklist").await;
    turn_on(&mut client, &mut view, "memory").await;
    apply_request(&mut client, &mut view, select("ana")).await;
    apply_request(&mut client, &mut view, send_message("ana", &format!("say \"The key is {}.\"", escaped()))).await;
    view.follow(&mut client, |view| view.entries.len() >= 2 && idle(view, "ana")).await;
    call(&mut client, &mut view, "ana", "checklist_add", &format!(r#"{{"items": ["Rotate {}"]}}"#, escaped())).await;
    let note =
        format!(r#"{{"ops": [{{"op": "note_write", "slug": "deploy", "summary": "Deploying", "body": "The key is {}."}}]}}"#, escaped());
    let noted = call(&mut client, &mut view, "ana", "memory_update", &note).await;
    apply_request(&mut client, &mut view, select("ana")).await;

    assert!(noted.starts_with("ok"), "the note wasn't written, so this proves nothing: {noted}");
    let (shown, kept) = (shown(&view), kept_anywhere(&dir));
    assert!(shown.is_empty() && kept.is_empty(), "the value shows in the conversation: {shown:?}\nand is kept in: {kept:?}");
}

/// A value in the vault written in a project's AGENTS.md, which goes into
/// its agents' instructions, is hidden there: in what the model is sent
/// and in what's kept of the conversation.
#[tokio::test]
async fn a_value_in_an_instructions_file_is_hidden_in_the_agents_instructions() {
    let dir = temp_dir();
    let models = Scripted::signed_in();
    let system_prompt = models.system_prompt.clone();
    let (mut client, mut view) = site(&dir, models).await;
    add_secret(&mut client, &mut view).await;
    std::fs::write(dir.join("site/AGENTS.md"), format!("# Deploying\n\nThe deploy key is {VALUE}.\n")).expect("AGENTS.md");
    apply_request(&mut client, &mut view, select("ana")).await;
    apply_request(&mut client, &mut view, send_message("ana", "Hello")).await;
    view.follow(&mut client, |view| view.entries.len() >= 2 && idle(view, "ana")).await;

    let sent = system_prompt.lock().expect("the system prompt").clone();
    assert!(sent.contains("The deploy key is"), "AGENTS.md isn't in the instructions, so this proves nothing: {sent}");
    let kept = kept_anywhere(&dir);
    assert!(!sent.contains(VALUE) && kept.is_empty(), "the value is in the instructions the model is sent, or kept in: {kept:?}");
}

/// Older entries read back from disk while the conversation is open (its
/// segments before the newest, kept in the entries file a restart reads
/// them from) are written again hidden too, and still read back.
#[tokio::test(flavor = "multi_thread")]
async fn older_entries_on_disk_while_the_conversation_is_open_are_kept_hidden() {
    let dir = temp_dir();
    let (mut client, mut view) = site(&dir, Scripted::signed_in()).await;
    apply_request(&mut client, &mut view, select("ana")).await;
    let say = |text: String| send_message("ana", &text);
    apply_request(&mut client, &mut view, say(format!("The key is {VALUE}."))).await;
    view.follow(&mut client, |view| idle(view, "ana")).await;
    let compact = v1::RunCommand { agent_id: "ana".into(), name: "compact".into(), args: String::new() };
    assert!(matches!(apply_request(&mut client, &mut view, client_message::Body::RunCommand(compact)).await, Body::Ack(_)));
    view.follow(&mut client, |view| {
        view.entries.iter().any(|entry| matches!(entry.kind, Some(v1::entry::Kind::Compaction(_)))) && idle(view, "ana")
    })
    .await;
    // Enough after it that the first page needs nothing before.
    for n in 0..110 {
        apply_request(&mut client, &mut view, say(format!("message {n}"))).await;
        view.follow(&mut client, |view| idle(view, "ana")).await;
    }
    drop(client);
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, select("ana")).await;
    let entries_file = home(&dir).agent_dir("ana").join("transcript-entries.bin").display().to_string();
    let before = kept(&dir);
    assert!(before.contains(&entries_file), "the older entries aren't on disk with the value, so this proves nothing: {before:?}");

    add_secret(&mut client, &mut view).await;
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut after = kept(&dir);
    while !after.is_empty() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
        after = kept(&dir);
    }
    let first = view.entries.first().expect("the first page").seq;
    let load = client_message::Body::LoadEntries(v1::LoadEntries { agent_id: "ana".into(), before_seq: first, limit: 0, from_seq: Some(0) });
    let Body::EntryPage(older) = client.request(load).await.body else { panic!("no older entries") };

    assert!(after.is_empty(), "the value is still kept in: {after:?}");
    assert_eq!(older.entries.iter().map(|entry| entry.seq).collect::<Vec<_>>(), (0..first).collect::<Vec<_>>());
    let said = format!("{:?}", older.entries);
    assert!(said.contains("The key is [secret Deploy/DEPLOY_KEY].") && !said.contains(VALUE), "{said}");
}

/// A pipe's messages holding a value put in the vault after they came or
/// went are kept hidden from then on: the other side's and the agent's own.
#[tokio::test]
async fn a_pipes_messages_are_kept_hidden_once_the_vault_has_their_value() {
    let dir = temp_dir();
    let (mut client, mut view) = site(&dir, Scripted::signed_in()).await;
    let db = rusqlite::Connection::open(home(&dir).db_path()).expect("factory.db");
    for (seq, author, agent) in [(1, "their_agent", ""), (2, "my_agent", "ana")] {
        db.execute(
            "INSERT INTO pipe_messages (pipe, seq, msg_id, created, author, name, role, agent, text, files, state, note)
             VALUES ('partner', ?1, ?2, 1, ?3, 'Bo', '', ?4, ?5, '[]', 'delivered', '')",
            rusqlite::params![seq, format!("m{seq}"), author, agent, format!("The key is {VALUE}.")],
        )
        .expect("a pipe's message");
    }
    let texts = || -> Vec<String> {
        let mut statement = db.prepare("SELECT text FROM pipe_messages ORDER BY seq").expect("the messages");
        statement.query_map([], |row| row.get(0)).expect("their text").map(|text| text.expect("a text")).collect()
    };

    add_secret(&mut client, &mut view).await;
    let deadline = Instant::now() + Duration::from_secs(20);
    while texts().iter().any(|text| text.contains(VALUE)) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    assert_eq!(texts(), ["The key is [secret Deploy/DEPLOY_KEY].", "The key is [secret Deploy/DEPLOY_KEY]."]);
}

/// What's taken out of factory.db's rows once the vault has the value is
/// gone from the file's bytes too: no free page, old row or write-ahead
/// log frame keeps it for a reader of the file.
#[tokio::test]
async fn a_value_taken_out_of_factory_db_is_gone_from_its_bytes() {
    let dir = temp_dir();
    let (mut client, mut view) = site(&dir, Scripted::signed_in()).await;
    {
        let db = rusqlite::Connection::open(home(&dir).db_path()).expect("factory.db");
        db.execute(
            "INSERT INTO pipe_messages (pipe, seq, msg_id, created, author, name, role, agent, text, files, state, note)
             VALUES ('partner', 1, 'm1', 1, 'their_agent', 'Bo', '', '', ?1, '[]', 'delivered', '')",
            [format!("The key is {VALUE}.")],
        )
        .expect("a pipe's message");
        db.execute(
            "INSERT INTO messages (agent, source, sender, sender_id, summary, text, created) VALUES ('ana', 'person', '', '', '', ?1, 1)",
            [format!("The key is {VALUE}.")],
        )
        .expect("a message");
    }
    let files = ["factory.db", "factory.db-wal", "factory.db-shm"].map(|name| home(&dir).root().join(name));
    let holding = || -> Vec<String> {
        files
            .iter()
            .filter(|file| std::fs::read(file).is_ok_and(|bytes| bytes.windows(VALUE.len()).any(|window| window == VALUE.as_bytes())))
            .map(|file| file.display().to_string())
            .collect()
    };
    assert!(!holding().is_empty(), "factory.db's files don't hold the value, so this proves nothing");

    add_secret(&mut client, &mut view).await;
    let deadline = Instant::now() + Duration::from_secs(20);
    while !holding().is_empty() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    assert!(holding().is_empty(), "the value's bytes are still in {:?}", holding());

    // A database from before this, whose rehides left a value's bytes in
    // its free pages: cleared once, at the update.
    {
        let db = rusqlite::Connection::open(home(&dir).db_path()).expect("factory.db");
        db.pragma_update(None, "secure_delete", "OFF").expect("as before");
        db.execute(
            "INSERT INTO messages (agent, source, sender, sender_id, summary, text, created) VALUES ('ana', 'person', '', '', '', ?1, 2)",
            [format!("{VALUE} {}", "x".repeat(8000))],
        )
        .expect("a message");
        db.execute("DELETE FROM messages WHERE created = 2", []).expect("deleted");
        db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).expect("into the file");
        db.execute("INSERT INTO rehide VALUES ('#free')", []).expect("as the update records it");
    }
    assert!(!holding().is_empty(), "the free pages don't hold the value, so this proves nothing");
    drop(client);
    let (_addr, _factory) = start(&dir).await;
    let deadline = Instant::now() + Duration::from_secs(20);
    while !holding().is_empty() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    assert!(holding().is_empty(), "the value's bytes are still in {:?}", holding());
}
