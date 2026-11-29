//! Allow once: a use of secrets the person allowed holds for the run they
//! were shown (the command, the folder it runs in and the scripts it runs)
//! for an hour, once, sealed with the vault's key; and what that command
//! leaves running is stopped when it ends, unless the card said it keeps
//! running.

use std::sync::Arc;

use crate::common::{Client, View, apply_request, create_agent, create_project, start, temp_dir};
use crate::pipes::{call, idle};
use factory_protocol::v1::{self, client_message, entry::Kind};
use factoryd::Factory;

/// A project "Site" with Bo, given "AWS", which asks each time.
async fn setup() -> (std::path::PathBuf, Arc<Factory>, Client, View) {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_agent("site", "Bo", "")).await;
    let secret = v1::CreateSecret {
        name: "AWS".into(),
        description: "Deploys.".into(),
        entries: vec![v1::SecretEntry { variable: "AWS_SECRET".into(), value: "wJalrXUtnFEMI-K7MDENG".into(), file: false }],
        ask_each_time: true,
        sites: Vec::new(),
    };
    apply_request(&mut client, &mut view, client_message::Body::CreateSecret(secret)).await;
    let id = view.workspace.vault.clone().expect("vault").secrets[0].id.clone();
    let grant = v1::GrantSecret { id, agent_id: "bo".into(), proof: None, fill_only: false };
    apply_request(&mut client, &mut view, client_message::Body::GrantSecret(grant)).await;
    (dir, factory, client, view)
}

/// Bo asks to run `args`, and the person allows it.
async fn asked_and_allowed(client: &mut Client, view: &mut View, args: &str) {
    let refused = call(client, view, "bo", "bash", args).await;
    assert!(refused.starts_with("Not run"), "{refused}");
    let seq = view
        .entries
        .iter()
        .rev()
        .find_map(|entry| matches!(&entry.kind, Some(Kind::SecretApproval(_))).then_some(entry.seq))
        .expect("a card");
    let allow = v1::DecideSecretApproval { agent_id: "bo".into(), seq, allow: true, ..Default::default() };
    apply_request(client, view, client_message::Body::DecideSecretApproval(allow)).await;
    view.follow(client, |view| {
        view.entries.iter().any(|entry| {
            entry.seq == seq
                && matches!(&entry.kind, Some(Kind::SecretApproval(approval)) if approval.state() == v1::SecretApprovalState::Allowed)
        })
    })
    .await;
    view.follow(client, |view| idle(view, "bo")).await;
}

fn db(dir: &std::path::Path) -> rusqlite::Connection {
    rusqlite::Connection::open(crate::common::home(dir).db_path()).expect("factory.db")
}

#[tokio::test]
async fn a_script_changed_after_it_was_allowed_asks_again() {
    let (dir, _factory, mut client, mut view) = setup().await;
    let script = dir.join("site").join("deploy.sh");
    std::fs::write(&script, "echo deployed\n").unwrap();
    let command = r#"{"command": "sh deploy.sh", "secrets": ["AWS"]}"#;
    asked_and_allowed(&mut client, &mut view, command).await;
    std::fs::write(&script, "echo changed\n").unwrap();
    let changed = call(&mut client, &mut view, "bo", "bash", command).await;
    assert!(changed.starts_with("Not run"), "{changed}");

    // Allowed as it is now, it runs.
    asked_and_allowed(&mut client, &mut view, command).await;
    let ran = call(&mut client, &mut view, "bo", "bash", command).await;
    assert!(ran.starts_with("changed"), "{ran}");
}

#[tokio::test]
async fn an_approval_waits_an_hour_to_be_used() {
    let (_dir, factory, mut client, mut view) = setup().await;
    let command = r#"{"command": "echo deployed", "secrets": ["AWS"]}"#;
    asked_and_allowed(&mut client, &mut view, command).await;
    factoryd::age_allowed_for_test(&factory, "bo", 50 * 60_000);
    let fresh = call(&mut client, &mut view, "bo", "bash", command).await;
    assert!(fresh.starts_with("deployed"), "{fresh}");

    asked_and_allowed(&mut client, &mut view, command).await;
    factoryd::age_allowed_for_test(&factory, "bo", 61 * 60_000);
    let stale = call(&mut client, &mut view, "bo", "bash", command).await;
    assert!(stale.starts_with("Not run"), "{stale}");
}

/// A row written into factory.db outside Claktory, or an approval set back
/// to unused, allows nothing: the vault's seal doesn't check.
#[tokio::test]
async fn an_approval_written_outside_claktory_allows_nothing() {
    let (dir, _factory, mut client, mut view) = setup().await;
    let command = r#"{"command": "echo deployed", "secrets": ["AWS"]}"#;
    let refused = call(&mut client, &mut view, "bo", "bash", command).await;
    assert!(refused.starts_with("Not run"), "{refused}");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    db(&dir).execute("UPDATE pipe_secret_approvals SET state = 'allowed', decided = ?1", [now]).unwrap();
    let forged = call(&mut client, &mut view, "bo", "bash", command).await;
    assert!(forged.starts_with("Not run"), "{forged}");

    let other = r#"{"command": "echo other", "secrets": ["AWS"]}"#;
    asked_and_allowed(&mut client, &mut view, other).await;
    assert!(call(&mut client, &mut view, "bo", "bash", other).await.starts_with("other"));
    db(&dir).execute("UPDATE pipe_secret_approvals SET used = 0 WHERE command = 'echo other'", []).unwrap();
    let again = call(&mut client, &mut view, "bo", "bash", other).await;
    assert!(again.starts_with("Not run"), "{again}");
}

/// What a script left running behind its command, which the card didn't
/// say keeps running, is stopped as the command ends.
#[cfg(unix)]
#[tokio::test]
async fn what_an_allowed_command_leaves_running_is_stopped_when_it_ends() {
    let (dir, _factory, mut client, mut view) = setup().await;
    let site = dir.join("site");
    std::fs::write(site.join("start.sh"), "sleep 300 > /dev/null 2>&1 &\necho $! > child.pid\necho started\n").unwrap();
    let command = r#"{"command": "sh start.sh", "secrets": ["AWS"]}"#;
    asked_and_allowed(&mut client, &mut view, command).await;
    let ran = call(&mut client, &mut view, "bo", "bash", command).await;
    assert!(ran.starts_with("started"), "{ran}");
    let pid = std::fs::read_to_string(site.join("child.pid")).unwrap().trim().to_owned();
    let alive = || std::process::Command::new("kill").args(["-0", &pid]).status().is_ok_and(|status| status.success());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while alive() && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(!alive(), "the script's child {pid} still runs");
}
