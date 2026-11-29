//! Command cards from an agent on another computer: what the person
//! approves runs there, in the agent's folder there, through its worker;
//! never while the computer is offline, and stopped there when home's side
//! of it goes.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use factory_protocol::v1::{self, CommandRunState, client_message::Body as Request, entry::Kind, server_message::Body};
use factoryd::computers::worker;
use serde_json::json;

use crate::common::{Client, MODEL, View, apply_request, describe, send_message, start, temp_dir};

const SENTINEL: &str = "remote-0123456789abcdef-SENTINEL";

fn computer<'a>(view: &'a View, id: &str) -> Option<&'a v1::Computer> {
    view.workspace.computers.iter().find(|computer| computer.id == id)
}

/// Home's tunnel on a relay of its own (nothing there): a worker reaches
/// it at its addresses on this machine, so the test needs no network.
async fn on_this_machine(client: &mut Client, view: &mut View) {
    let relay = "http://127.0.0.1:9/";
    let relays = v1::SetRemoteAccess { relays: vec![relay.into()], set_relays: true, ..Default::default() };
    assert!(matches!(apply_request(client, view, Request::SetRemoteAccess(relays)).await, Body::Ack(_)));
    worker::set_network_for_test(vec![relay.into()], |builder| builder);
}

/// Adds the computer `name` and runs its worker in `dir/<id>`, joined: its
/// folder there (real path), and the worker's run.
async fn joined(
    client: &mut Client,
    view: &mut View,
    dir: &Path,
    name: &str,
) -> (PathBuf, tokio::task::JoinHandle<Result<std::convert::Infallible, String>>) {
    let add = Request::AddComputer(v1::AddComputer { name: name.into(), ..Default::default() });
    let join = match apply_request(client, view, add).await {
        Body::ComputerJoin(join) => join,
        other => panic!("expected the line to join, got {other:?}"),
    };
    let code = join.command.lines().nth(1).expect("the code").to_owned();
    let there = dir.join(&join.computer_id);
    worker::join(&there, &code).await.expect("joined");
    let running = {
        let there = there.clone();
        tokio::spawn(async move { worker::run(&there).await })
    };
    let id = join.computer_id.clone();
    view.follow(client, |view| computer(view, &id).is_some_and(|computer| computer.state() == v1::ComputerState::Connected)).await;
    (std::fs::canonicalize(&there).expect("its folder"), running)
}

fn connected(view: &View) -> bool {
    computer(view, "build-box").is_some_and(|computer| computer.state() == v1::ComputerState::Connected)
}

fn idle(view: &View) -> bool {
    let agent = view.agent("mei");
    agent.status() == v1::AgentStatus::Idle && agent.queued_messages == 0
}

/// Mei asks the person to run `command`; the card's seq and its command.
async fn ask_to_run(client: &mut Client, view: &mut View, command: &str) -> (u64, v1::AskCommand) {
    let before = view.entries.len();
    let args = json!({"title": "Check the build", "body": "I can't see it from here.", "command": command});
    apply_request(client, view, send_message("mei", &format!("call ask_person {args}"))).await;
    view.follow(client, |view| view.entries.len() >= before + 3 && idle(view)).await;
    view.entries[before..]
        .iter()
        .find_map(|entry| match &entry.kind {
            Some(Kind::AskPerson(ask)) => Some((entry.seq, ask.command.clone().expect("a command card"))),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no card: {:?}", describe(&view.entries[before..])))
}

fn run(view: &View, seq: u64) -> Option<v1::CommandRun> {
    view.entries.iter().find(|entry| entry.seq == seq).and_then(|entry| match &entry.kind {
        Some(Kind::AskPerson(ask)) => ask.command.as_ref().and_then(|command| command.run.clone()),
        _ => None,
    })
}

async fn execute(client: &mut Client, view: &mut View, seq: u64) {
    let execute = Request::AnswerAsk(v1::AnswerAsk { agent_id: "mei".into(), seq, confirmed: true, ..Default::default() });
    let executed = apply_request(client, view, execute).await;
    assert!(matches!(executed, Body::Ack(_)), "{executed:?}");
}

/// Follows card `seq` until its run ended; the run.
async fn ended(client: &mut Client, view: &mut View, seq: u64) -> v1::CommandRun {
    view.follow(client, |view| run(view, seq).is_some_and(|run| run.state() != CommandRunState::Running)).await;
    run(view, seq).expect("a run")
}

/// Once she has been told of `count` runs, and ran on them.
async fn told(client: &mut Client, view: &mut View, count: usize) {
    view.follow(client, |view| {
        let told = describe(&view.entries).iter().filter(|line| line.contains("The person ran your command on Build box")).count();
        idle(view) && told >= count
    })
    .await;
}

fn alive(pid: i64) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", "--", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// The number written to `file`, once it is.
fn number_in(file: &Path) -> i64 {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(number) = std::fs::read_to_string(file).ok().and_then(|text| text.trim().parse().ok()) {
            return number;
        }
        assert!(Instant::now() < until, "{} never written", file.display());
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_card_from_an_agent_on_another_computer_runs_there_and_never_while_it_s_offline() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (there, running) = joined(&mut client, &mut view, &dir, "Build box").await;
    let create = Request::CreateAgent(v1::CreateAgent {
        name: "Mei".into(),
        model: MODEL.into(),
        effort: "off".into(),
        computer_id: "build-box".into(),
        ..Default::default()
    });
    assert!(matches!(apply_request(&mut client, &mut view, create).await, Body::Ack(_)));
    let secret = v1::CreateSecret {
        name: "Demo".into(),
        entries: vec![v1::SecretEntry { variable: "DEMO_TOKEN".into(), value: SENTINEL.into(), file: false }],
        ..Default::default()
    };
    assert!(!matches!(apply_request(&mut client, &mut view, Request::CreateSecret(secret)).await, Body::Error(_)));
    let folder = there.join("workspace");

    // Before she has used a tool there, her folder there is made for it.
    assert!(!folder.exists());
    let (first, _) = ask_to_run(&mut client, &mut view, "pwd").await;
    execute(&mut client, &mut view, first).await;
    let ran = ended(&mut client, &mut view, first).await;
    assert_eq!((ran.state(), ran.exit_code, ran.output.trim()), (CommandRunState::Exited, 0, folder.to_str().expect("a path")), "{ran:?}");
    told(&mut client, &mut view, 1).await;
    std::fs::write(folder.join("token.txt"), format!("{SENTINEL}\n")).expect("a file there");

    // Her card names the computer, and her folder there.
    let (seq, asked) = ask_to_run(&mut client, &mut view, "pwd; cat token.txt; exit 4").await;
    assert_eq!((asked.machine.as_str(), Path::new(&asked.cwd)), ("Build box", folder.as_path()), "{asked:?}");

    // Run there, it's followed here, secrets hidden; she's told.
    execute(&mut client, &mut view, seq).await;
    let ran = ended(&mut client, &mut view, seq).await;
    assert_eq!((ran.state(), ran.exit_code), (CommandRunState::Exited, 4), "{ran:?}");
    let lines: Vec<&str> = ran.output.lines().collect();
    assert_eq!(lines, [folder.to_str().expect("a path"), "[secret Demo/DEMO_TOKEN]"], "{ran:?}");
    told(&mut client, &mut view, 2).await;
    assert!(!describe(&view.entries).iter().any(|line| line.contains(SENTINEL)));

    // Offline, an approved card runs nothing, and says so.
    let (offline, _) = ask_to_run(&mut client, &mut view, "touch ran-offline").await;
    running.abort();
    let _ = running.await;
    view.follow(&mut client, |view| !connected(view)).await;
    execute(&mut client, &mut view, offline).await;
    let refused = ended(&mut client, &mut view, offline).await;
    assert_eq!((refused.state(), refused.error.as_str()), (CommandRunState::FailedToStart, "Build box is offline, so it didn't run."));

    // Home's side going stops it there, with what it started.
    let running = {
        let there = there.clone();
        tokio::spawn(async move { worker::run(&there).await })
    };
    view.follow(&mut client, connected).await;
    assert!(!folder.join("ran-offline").exists());
    let (long, _) = ask_to_run(&mut client, &mut view, "echo $$ > group.txt; sleep 60 & sleep 60").await;
    execute(&mut client, &mut view, long).await;
    let group = number_in(&folder.join("group.txt"));
    assert!(alive(-group));
    let remove = Request::RemoveComputer(v1::RemoveComputer { computer_id: "build-box".into() });
    assert!(matches!(apply_request(&mut client, &mut view, remove).await, Body::Ack(_)));
    let lost = ended(&mut client, &mut view, long).await;
    assert_eq!(lost.state(), CommandRunState::Interrupted, "{lost:?}");
    assert!(lost.error.contains("stopped when Build box went offline"), "{lost:?}");
    let until = Instant::now() + Duration::from_secs(10);
    while alive(-group) {
        assert!(Instant::now() < until, "its process group outlived home's side");
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = tokio::time::timeout(Duration::from_secs(20), running).await;
}
