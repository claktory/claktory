//! Joining a computer over ssh (JoinComputerOverSsh): the person's alone;
//! ssh gets the stored target after `--` and the join line only on its
//! stdin, never asks, and what it said comes back without the code.

use std::path::Path;
use std::time::Duration;

use factory_protocol::PROTOCOL_VERSION;
use factory_protocol::v1::{self, client_message::Body as Request, server_message::Body};
use factoryd::computers::worker;

use crate::common::{Client, View, apply_request, start, temp_dir};

fn computer<'a>(view: &'a View, id: &str) -> Option<&'a v1::Computer> {
    view.workspace.computers.iter().find(|computer| computer.id == id)
}

async fn on_this_machine(client: &mut Client, view: &mut View) {
    let relay = "http://127.0.0.1:9/";
    let relays = v1::SetRemoteAccess { relays: vec![relay.into()], set_relays: true, ..Default::default() };
    assert!(matches!(apply_request(client, view, Request::SetRemoteAccess(relays)).await, Body::Ack(_)));
    worker::set_network_for_test(vec![relay.into()], |builder| builder);
}

async fn tool_client(addr: std::net::SocketAddr) -> Client {
    let mut tool = Client::open(addr).await;
    let hello = v1::Hello {
        protocol_version: PROTOCOL_VERSION,
        client_version: "factoryd-cli test".into(),
        token: crate::common::tool_token(addr),
        ..Default::default()
    };
    tool.send(v1::ClientMessage { id: 1, body: Some(Request::Hello(hello)) }).await;
    tool.welcomed().await;
    tool
}

/// Every file under `dir` that holds `text`.
fn holding(dir: &Path, text: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .flat_map(|entry| {
            let path = entry.path();
            if path.is_dir() {
                holding(&path, text)
            } else if std::fs::read(&path).is_ok_and(|bytes| bytes.windows(text.len()).any(|window| window == text.as_bytes())) {
                vec![path.display().to_string()]
            } else {
                Vec::new()
            }
        })
        .collect()
}

/// An `ssh` first on the agents' PATH that keeps its arguments and stdin
/// in `capture`, says the second line of what it got, and fails as ssh
/// does on an unknown host (unless `capture/ok`), after 2 s with
/// `capture/slow`.
fn fake_ssh(tools: &Path, capture: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(tools).expect("tools");
    let script = format!(
        r#"#!/bin/sh
cap='{}'
for a in "$@"; do printf '%s\n' "$a"; done > "$cap/argv"
cat > "$cap/stdin"
[ -f "$cap/slow" ] && sleep 2
[ -f "$cap/ok" ] && exit 0
echo "bash: line 2: $(sed -n 2p "$cap/stdin"): command not found"
echo "Host key verification failed." >&2
exit 255
"#,
        capture.display()
    );
    std::fs::write(tools.join("ssh"), script).expect("the fake");
    std::fs::set_permissions(tools.join("ssh"), std::fs::Permissions::from_mode(0o755)).expect("runs");
}

fn add(name: &str, ssh: &str, again: &str) -> Request {
    Request::AddComputer(v1::AddComputer { name: name.into(), ssh: ssh.into(), computer_id: again.into(), ..Default::default() })
}

fn join(computer: &str) -> Request {
    Request::JoinComputerOverSsh(v1::JoinComputerOverSsh { computer_id: computer.into() })
}

fn error(reply: &Body) -> String {
    match reply {
        Body::Error(error) => error.message.clone(),
        other => panic!("expected an error, got {other:?}"),
    }
}

async fn line(client: &mut Client, view: &mut View, request: Request) -> String {
    match apply_request(client, view, request).await {
        Body::ComputerJoin(join) => join.command,
        other => panic!("expected the line to join, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_person_joins_a_computer_over_ssh_with_the_code_on_stdin_alone() {
    let dir = temp_dir();
    let capture = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    factoryd::browser_host::persons_data_deleted_for_test(factory.home().root());
    fake_ssh(&factoryd::update::tools_dir(factory.home()), &capture);
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;

    // An address ssh would read as an option is never kept.
    let refused = apply_request(&mut client, &mut view, add("Proxy", "-oProxyCommand=touch /tmp/owned", "")).await;
    assert!(error(&refused).contains("isn't an ssh address"), "{refused:?}");
    // Without an ssh address there's nothing to join over.
    line(&mut client, &mut view, add("Plain", "", "")).await;
    assert!(error(&apply_request(&mut client, &mut view, join("plain")).await).contains("has no ssh address"));

    let command = line(&mut client, &mut view, add("Build box", "me@build.local:2222", "")).await;
    let code = command.lines().nth(1).expect("the code").to_owned();

    // Neither an agent's command, Rivet's included, nor the test person.
    let mut tool = tool_client(addr).await;
    let refused = tool.request(join("build-box")).await.body;
    assert!(matches!(&refused, Body::Error(error) if error.code() == v1::ErrorCode::PersonOnly), "{refused:?}");
    assert!(factoryd::authority::test_person_may_for_tests(&factory, &join("build-box")).await.is_err());
    assert!(!capture.join("argv").exists(), "ssh never ran");

    // The person: ssh runs, one at a time.
    std::fs::write(capture.join("slow"), "").expect("slow");
    assert!(matches!(apply_request(&mut client, &mut view, join("build-box")).await, Body::Ack(_)));
    view.follow(&mut client, |view| computer(view, "build-box").is_some_and(|computer| computer.ssh_joining)).await;
    assert!(error(&apply_request(&mut client, &mut view, join("build-box")).await).contains("already joining Build box over ssh"));
    // While it joins, the code is nowhere at rest.
    assert_eq!(holding(&dir, &code), Vec::<String>::new());
    view.follow(&mut client, |view| computer(view, "build-box").is_some_and(|computer| !computer.ssh_joining)).await;

    let argv = std::fs::read_to_string(capture.join("argv")).expect("its arguments");
    // ssh -G fails here, so the person's known_hosts is ssh's default.
    let home = std::env::var("HOME").expect("a home");
    let claktorys = factory.home().root().join("computers").join("known_hosts");
    let files = format!("UserKnownHostsFile=\"{home}/.ssh/known_hosts\" \"{}\"", claktorys.display());
    assert_eq!(
        argv.lines().collect::<Vec<_>>(),
        [
            "-o",
            "BatchMode=yes",
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            "ConnectTimeout=15",
            "-o",
            files.as_str(),
            "-o",
            "UpdateHostKeys=no",
            "-p",
            "2222",
            "--",
            "me@build.local",
            "bash",
            "-s"
        ]
    );
    assert!(!argv.contains(&code));
    assert_eq!(std::fs::read_to_string(capture.join("stdin")).expect("its input"), format!("{command}\n"));
    let failed = computer(&view, "build-box").expect("shown").ssh_error.clone();
    assert!(failed.starts_with("ssh doesn't know me@build.local:2222 yet"), "{failed}");
    assert!(failed.contains("Host key verification failed.") && failed.contains("command not found"), "what ssh said: {failed}");
    assert!(!failed.contains(&code) && !failed.contains(&code[20..40]), "{failed}");
    assert_eq!(holding(&dir, &code), Vec::<String>::new());

    // Its code ran out: nothing runs.
    std::fs::remove_file(capture.join("argv")).expect("cleared");
    factoryd::computers::expire_join_for_test(&factory, "build-box");
    assert!(error(&apply_request(&mut client, &mut view, join("build-box")).await).contains("The command to join Build box was used already, or ran out"));
    assert!(!capture.join("argv").exists(), "ssh never ran");

    // A new code joins over ssh; once ssh worked, nothing shows as failed.
    let command = line(&mut client, &mut view, add("", "", "build-box")).await;
    std::fs::remove_file(capture.join("slow")).expect("quick");
    std::fs::write(capture.join("ok"), "").expect("ok");
    assert!(matches!(apply_request(&mut client, &mut view, join("build-box")).await, Body::Ack(_)));
    view.follow(&mut client, |view| {
        computer(view, "build-box").is_some_and(|computer| !computer.ssh_joining && computer.ssh_error.is_empty())
    })
    .await;
    assert_eq!(std::fs::read_to_string(capture.join("stdin")).expect("its input"), format!("{command}\n"));

    // Its code spent, it has joined: nothing more to run.
    let code = command.lines().nth(1).expect("the code").to_owned();
    let there = dir.join("build-box");
    worker::join(&there, &code).await.expect("joined");
    let running = tokio::spawn(async move { worker::run(&there).await });
    view.follow(&mut client, |view| computer(view, "build-box").is_some_and(|computer| computer.state() == v1::ComputerState::Connected))
        .await;
    assert!(error(&apply_request(&mut client, &mut view, join("build-box")).await).contains("has joined already"));
    running.abort();
}
