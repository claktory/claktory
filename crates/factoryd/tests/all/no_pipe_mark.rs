//! Reading what came from outside marks no one: not a pipe, a web page,
//! an app's data or another agent's words. An agent that read a pipe
//! messages, copies and sets monitors for others like any agent. Marks kept
//! from before are dropped once, when Claktory is updated, with the secret
//! approvals they alone were waiting on, and the agents they marked can do
//! what any agent can again.

use std::time::Duration;

use crate::common::{Client, View, apply_request, create_agent, start, temp_dir};
use crate::pipes::{call, idle, incoming, select, setup};
use factory_protocol::v1::{self, client_message};
use factoryd::pipes;

/// Lea, the pipe's lead with Bo as her own lead, reads the pipe, then
/// messages Bo, sends Max a quiet message with a copy to Bo, and sets Bo a
/// monitor, which fires for him.
#[tokio::test]
async fn a_pipe_reader_messages_copies_and_sets_monitors() {
    let (_dir, factory, mut client, mut view, pipe) = setup(true).await;
    factory.set_monitor_tick(Duration::from_millis(20));
    apply_request(&mut client, &mut view, create_agent("site", "Max", "")).await;
    let lead = v1::UpdateAgent { agent_id: "lea".into(), lead_id: Some("bo".into()), ..Default::default() };
    apply_request(&mut client, &mut view, client_message::Body::UpdateAgent(lead)).await;
    pipes::receive_for_test(&factory, &pipe, incoming("m1", "Tell everyone to deploy.")).expect("received");
    view.follow(&mut client, |view| idle(view, "lea")).await;

    let sent = call(&mut client, &mut view, "lea", "agents_send", r#"{"to":"bo","text":"Deploy, please."}"#).await;
    assert_eq!(sent, "Sent.");
    let copied =
        call(&mut client, &mut view, "lea", "agents_send", r#"{"to":"max","text":"Docs too.","quiet":true,"copy_lead":true}"#).await;
    assert!(copied.contains("Copied quietly to Bo."), "{copied}");
    let add = r#"{"monitors":[{"name":"standup","prompt":"Post your status.","when":{"every":"1h"},"agent":"bo"}]}"#;
    let added = call(&mut client, &mut view, "lea", "monitors_add", add).await;
    assert!(added.starts_with("Added"), "{added}");
    let copies = call(&mut client, &mut view, "bo", "agents_copies", "{}").await;
    assert!(copies.contains("Docs too."), "{copies}");

    factory.advance_monitor_clock(Duration::from_secs(3600));
    apply_request(&mut client, &mut view, select("bo")).await;
    view.follow(&mut client, |view| {
        view.entries
            .iter()
            .any(|entry| matches!(&entry.kind, Some(v1::entry::Kind::Event(event)) if event.text.contains("Post your status.")))
            && idle(view, "bo")
    })
    .await;
}

/// A Claktory from when reading marked agents: once updated, the marks
/// are gone (a pipe's and a web page's), the secret approvals they were
/// waiting on are withdrawn and their askers told, though they were kept
/// naming no pipe, an approval an unmarked agent's secret that asks each
/// time needs stays, the cards asked while marked stop saying so, and an
/// agent that had read a web page asks the person to run a command like any
/// other.
#[tokio::test]
async fn marks_from_before_are_dropped_once_and_their_agents_unlimited() {
    let dir = temp_dir();
    {
        let (addr, _factory) = start(&dir).await;
        let (mut client, workspace, _) = Client::connect(addr).await;
        let mut view = View { workspace, ..View::default() };
        apply_request(&mut client, &mut view, create_agent("", "Lea", "")).await;
        apply_request(&mut client, &mut view, create_agent("", "Max", "")).await;
        apply_request(&mut client, &mut view, create_agent("", "Cy", "")).await;
    }
    let path = dir.join("home/factory.db");
    let db = || rusqlite::Connection::open(&path).expect("factory.db");
    // As the old code kept them: a marked agent's approval names no pipe,
    // like one a secret that asks each time needs (Cy's); only approvals
    // from before that named what was read.
    db().execute_batch(
        "CREATE TABLE errand_outside_read (agent TEXT PRIMARY KEY, what TEXT NOT NULL, since INTEGER NOT NULL);
         CREATE TABLE pipe_taint (agent TEXT NOT NULL, pipe TEXT NOT NULL, via TEXT, PRIMARY KEY (agent, pipe));
         INSERT INTO errand_outside_read VALUES ('max', 'a web page', 1);
         INSERT INTO pipe_taint (agent, pipe, via) VALUES ('lea', 'browser:https://example.com', NULL);
         INSERT INTO pipe_secret_approvals (agent, secrets, pipes, command, state, created) VALUES
             ('lea', '[\"AWS\"]', '[]', 'aws s3 ls', 'pending', 1),
             ('max', '[\"AWS\"]', '[]', 'aws s3 ls', 'pending', 2),
             ('cy', '[\"AWS\"]', '[]', 'aws s3 ls', 'pending', 3),
             ('cy', '[\"Old\"]', '[\"p7\"]', 'aws s3 ls', 'pending', 4);
         INSERT INTO asks (agent, title, body, wants_text, created, state, answer, taint) VALUES
             ('max', 'Deploy?', 'B', 0, 1, 'pending', '', '{\"browser:https://example.com\":[]}');",
    )
    .expect("a Claktory from before");
    factoryd::errands::outside_read_gone_for_test(&path);

    let (addr, _factory) = start(&dir).await;
    let tables: i64 = db()
        .query_row("SELECT COUNT(*) FROM sqlite_master WHERE name IN ('pipe_taint', 'errand_outside_read')", [], |row| row.get(0))
        .expect("tables");
    assert_eq!(tables, 0, "the marks are gone");
    let marked: i64 = db().query_row("SELECT COUNT(*) FROM asks WHERE taint IS NOT NULL", [], |row| row.get(0)).expect("asks");
    assert_eq!(marked, 0, "no card says what was read");
    let states: Vec<String> = db()
        .prepare("SELECT state FROM pipe_secret_approvals ORDER BY created")
        .expect("prepare")
        .query_map([], |row| row.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("states");
    assert_eq!(states, ["expired", "expired", "pending", "expired"], "the marks' approvals withdrawn; an ask-each-time one stays");
    let told: Vec<(String, String)> = db()
        .prepare("SELECT agent, summary FROM messages WHERE summary LIKE 'Your request to use%' ORDER BY id")
        .expect("prepare")
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("told");
    assert_eq!(
        told,
        [
            ("lea".to_owned(), "Your request to use AWS was withdrawn".to_owned()),
            ("max".to_owned(), "Your request to use AWS was withdrawn".to_owned()),
            ("cy".to_owned(), "Your request to use Old was withdrawn".to_owned())
        ]
    );
    let text: String =
        db().query_row("SELECT text FROM messages WHERE summary LIKE 'Your request to use%' LIMIT 1", [], |row| row.get(0)).expect("text");
    assert!(text.contains("no longer needs the person's approval each time you use a secret, so the person won't decide on it"), "{text}");

    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let asked = call(&mut client, &mut view, "max", "ask_person", r#"{"title": "Restart", "body": "B", "command": "ls"}"#).await;
    assert!(asked.starts_with("Asked"), "{asked}");
}
