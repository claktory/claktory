//! Agents on another computer: adding one, its worker joining with the
//! code (once, and only within its time), the code never kept anywhere,
//! and a removed computer's worker turned away for good.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use factory_protocol::PROTOCOL_VERSION;
use factory_protocol::v1::{self, client_message::Body as Request, entry::Kind, server_message::Body};
use factoryd::computers::worker;
use factoryd::factory::Factory;

use crate::common::{Client, MODEL, View, apply_request, describe, home, mode, send_message, start, temp_dir};

const WAIT: Duration = Duration::from_secs(20);

fn computer<'a>(view: &'a View, id: &str) -> Option<&'a v1::Computer> {
    view.workspace.computers.iter().find(|computer| computer.id == id)
}

/// Every file under `dir` that holds `text`.
fn holding(dir: &Path, text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for entry in walk(dir) {
        if std::fs::read(&entry).is_ok_and(|bytes| bytes.windows(text.len()).any(|window| window == text.as_bytes())) {
            found.push(entry.display().to_string());
        }
    }
    found
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .flat_map(|entry| {
            let path = entry.path();
            if path.is_dir() { walk(&path) } else { vec![path] }
        })
        .collect()
}

/// The token in a join code.
fn token_of(code: &str) -> String {
    use base64::Engine as _;
    let body = code.strip_prefix("claktory-worker:").expect("a join code");
    let json = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(body).expect("base64url");
    let code: serde_json::Value = serde_json::from_slice(&json).expect("JSON");
    code["t"].as_str().expect("a token").to_owned()
}

/// `code` with another token.
fn with_token(code: &str, token: &str) -> String {
    use base64::Engine as _;
    let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let body = code.strip_prefix("claktory-worker:").expect("a join code");
    let mut code: serde_json::Value = serde_json::from_slice(&engine.decode(body).expect("base64url")).expect("JSON");
    code["t"] = token.into();
    format!("claktory-worker:{}", engine.encode(serde_json::to_vec(&code).expect("JSON")))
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_computer_joins_once_with_its_code_which_is_never_kept_and_once_removed_its_worker_is_turned_away() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    // A relay of its own (nothing there): the worker reaches home at its
    // addresses on this machine, so the test needs no network.
    let relay = "http://127.0.0.1:9/";
    let relays = v1::SetRemoteAccess { relays: vec![relay.into()], set_relays: true, ..Default::default() };
    assert!(matches!(apply_request(&mut client, &mut view, Request::SetRemoteAccess(relays)).await, Body::Ack(_)));
    worker::set_network_for_test(vec![relay.into()], |builder| builder);

    // An agent's command can't add a computer, nor take a new code for one.
    let mut tool = tool_client(addr).await;
    let add = |id: &str| Request::AddComputer(v1::AddComputer { name: "Build box".into(), computer_id: id.into(), ..Default::default() });
    for request in [add(""), Request::RemoveComputer(v1::RemoveComputer { computer_id: "build-box".into() })] {
        let refused = tool.request(request).await.body;
        assert!(matches!(&refused, Body::Error(error) if error.code() == v1::ErrorCode::PersonOnly), "{refused:?}");
    }

    // The person adds one: the line to run goes to them alone.
    let join = match apply_request(&mut client, &mut view, add("")).await {
        Body::ComputerJoin(join) => join,
        other => panic!("expected the line to join, got {other:?}"),
    };
    assert_eq!(join.computer_id, "build-box");
    let lines: Vec<&str> = join.command.lines().collect();
    let first = format!("bash -c \"$(curl -fsSL https://claktory.com/install.sh)\" -- --worker {} <<'CLAKTORY'", factoryd::update::VERSION);
    assert!(matches!(lines.as_slice(), [line, _, "CLAKTORY"] if *line == first), "{}", join.command);
    let code = lines[1].to_owned();
    view.follow(&mut client, |view| computer(view, "build-box").is_some_and(|computer| computer.join_expires_ms == join.expires_ms)).await;
    let shown = computer(&view, "build-box").expect("shown").clone();
    assert_eq!((shown.state(), shown.problem(), shown.name.as_str()), (v1::ComputerState::Joining, v1::ComputerProblem::None, "Build box"));
    assert!(!format!("{:?}", view.workspace).contains(&code), "the code is never in the Workspace");
    // An agent's command can't place an agent there either.
    let place = Request::PlaceAgent(v1::PlaceAgent { agent_id: "rivet".into(), computer_id: "build-box".into() });
    assert!(matches!(tool.request(place).await.body, Body::Error(error) if error.code() == v1::ErrorCode::PersonOnly));

    // The computer joins with it: its key is pinned, the code spent.
    let there = dir.join("build-box");
    assert_eq!(tokio::time::timeout(WAIT, worker::join(&there, &code)).await.expect("joined in time"), Ok("Build box".to_owned()));
    let running = {
        let there = there.clone();
        tokio::spawn(async move { worker::run(&there).await })
    };
    view.follow(&mut client, |view| computer(view, "build-box").is_some_and(|computer| computer.state() == v1::ComputerState::Connected))
        .await;
    let shown = computer(&view, "build-box").expect("shown").clone();
    assert_eq!((shown.problem(), shown.join_expires_ms), (v1::ComputerProblem::None, 0));
    assert!(!shown.os.is_empty() && shown.disk_free_bytes > 0, "{shown:?}");
    assert_eq!(mode(&there) & 0o777, 0o700);
    assert_eq!(mode(&there.join("key")) & 0o777, 0o600);
    assert!(there.join("home.json").exists());

    // The code is nowhere at rest: not at home, not on the computer.
    let token = token_of(&code);
    for place in [dir.as_path()] {
        for text in [code.as_str(), token.as_str()] {
            assert_eq!(holding(place, text), Vec::<String>::new(), "kept in {}", place.display());
        }
    }

    // Used again, from another computer, while no code is live: turned
    // away before it can say anything, and nobody is bothered.
    let again = worker::join(&dir.join("elsewhere"), &code).await;
    assert!(again.as_ref().is_err_and(|why| why.starts_with("That join code doesn't work")), "{again:?}");
    let told = |name: &str| format!("A join code for {name} was tried and refused.");
    assert!(view.workspace.alerts.is_empty(), "{:?}", view.workspace.alerts);

    // While another computer's code is live, a spent or wrong code gets as
    // far as its hello: refused, and the person is told once a computer.
    let spare =
        match apply_request(&mut client, &mut view, Request::AddComputer(v1::AddComputer { name: "Spare".into(), ..Default::default() }))
            .await
        {
            Body::ComputerJoin(join) => join,
            other => panic!("expected the line to join, got {other:?}"),
        };
    let spare_code = spare.command.lines().nth(1).expect("the code").to_owned();
    for _ in 0..2 {
        let spent = worker::join(&dir.join("elsewhere"), &code).await;
        assert!(spent.as_ref().is_err_and(|why| why.contains("doesn't work")), "{spent:?}");
        let wrong = worker::join(&dir.join("elsewhere"), &with_token(&spare_code, &"A".repeat(43))).await;
        assert!(wrong.as_ref().is_err_and(|why| why.contains("doesn't work")), "{wrong:?}");
    }
    let (build_box, spare_box) = (told("Build box"), told("Spare"));
    view.follow(&mut client, |view| {
        [&build_box, &spare_box].iter().all(|title| view.workspace.alerts.iter().any(|alert| &alert.title == *title))
    })
    .await;
    for title in [&build_box, &spare_box] {
        assert_eq!(view.workspace.alerts.iter().filter(|alert| &alert.title == title).count(), 1, "{title}");
    }
    // The wrong code spent nothing: Spare still waits for its own.
    let spare_now = computer(&view, "spare").expect("shown");
    assert_eq!((spare_now.state(), spare_now.join_expires_ms), (v1::ComputerState::Joining, spare.expires_ms));
    assert_eq!(computer(&view, "build-box").expect("shown").state(), v1::ComputerState::Connected);

    // Removed: its worker is cut off, turned away from then on, and forgets
    // where home is.
    let remove = Request::RemoveComputer(v1::RemoveComputer { computer_id: "build-box".into() });
    assert!(matches!(apply_request(&mut client, &mut view, remove).await, Body::Ack(_)));
    view.follow(&mut client, |view| computer(view, "build-box").is_none()).await;
    let ended = tokio::time::timeout(WAIT, running).await.expect("the worker stops").expect("ran");
    assert!(ended.as_ref().is_err_and(|why| why.contains("removed")), "{ended:?}");
    assert!(!there.join("home.json").exists(), "it forgot where home is");

    // Added again, it joins from the same folder with a key made for this
    // join: the key that was removed stays turned away.
    let old = std::fs::read_to_string(there.join("key")).expect("its key");
    let again = match apply_request(&mut client, &mut view, add("")).await {
        Body::ComputerJoin(join) => join,
        other => panic!("expected the line to join, got {other:?}"),
    };
    let code = again.command.lines().nth(1).expect("the code");
    assert_eq!(tokio::time::timeout(WAIT, worker::join(&there, code)).await.expect("in time"), Ok("Build box".to_owned()));
    assert_ne!(std::fs::read_to_string(there.join("key")).expect("its key"), old);
}

/// A computer's key connected from a second place while its link answers
/// is turned away, and the person told once; once its link is gone, the
/// key still can't connect from a folder other than the one it joined
/// with.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_computers_key_connected_from_two_places_is_turned_away() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (there, running) = joined(&factory, &mut client, &mut view, &dir, "Build box").await;

    let copy = dir.join("copy");
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700).create(&copy).expect("a folder");
    for file in ["key", "home.json"] {
        std::fs::copy(there.join(file), copy.join(file)).expect("copied");
    }
    for _ in 0..2 {
        let second = tokio::time::timeout(WAIT * 3, worker::run(&copy)).await.expect("turned away in time");
        assert!(second.as_ref().is_err_and(|why| why.contains("connected from somewhere else")), "{second:?}");
    }
    let title = "Build box connected from two places at once.";
    view.follow(&mut client, |view| view.workspace.alerts.iter().any(|alert| alert.title == title)).await;
    settle(&mut client, &mut view, 300).await;
    assert_eq!(view.workspace.alerts.iter().filter(|alert| alert.title == title).count(), 1);
    assert_eq!(computer(&view, "build-box").expect("shown").state(), v1::ComputerState::Connected);
    assert!(!running.is_finished(), "the first link stays");

    // Its first worker gone without a word, the copy is still somewhere
    // else.
    running.abort();
    let _ = running.await;
    let second = tokio::time::timeout(WAIT * 3, worker::run(&copy)).await.expect("turned away in time");
    assert!(second.as_ref().is_err_and(|why| why.contains("isn't where it was when Build box joined")), "{second:?}");
}

/// A worker asked to stop (its service stopping) closes its link first, so
/// home shows its computer offline at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_worker_that_stops_shows_offline_at_once() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (stop, stopping) = tokio::sync::oneshot::channel::<()>();
    let stopped = async move {
        let _ = stopping.await;
    };
    let (_, running) = joined_until(&factory, &mut client, &mut view, &dir, "Build box", stopped).await;
    let asked = std::time::Instant::now();
    stop.send(()).expect("still running");
    assert!(matches!(running.await, Ok(Ok(()))), "it stopped as asked");
    view.follow(&mut client, |view| computer(view, "build-box").is_some_and(|computer| computer.state() != v1::ComputerState::Connected))
        .await;
    assert!(asked.elapsed() < Duration::from_secs(5), "offline after {:?}", asked.elapsed());
}

/// Claktory starting again, as after its update: a computer connected
/// when it stopped shows it's updating to this version when its worker
/// updates itself and was on an older one, and Connected while its worker
/// connects again when it's on this one or doesn't update itself; one
/// last seen longer ago is offline.
#[tokio::test(flavor = "multi_thread")]
async fn a_computer_connected_when_claktory_stopped_shows_updating_or_connected_as_it_starts_again() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (stop, stopping) = tokio::sync::oneshot::channel::<()>();
    let stopped = async move {
        let _ = stopping.await;
    };
    let (_, running) = joined_until(&factory, &mut client, &mut view, &dir, "Build box", stopped).await;
    factory.stopping();
    stop.send(()).expect("still running");
    assert!(matches!(running.await, Ok(Ok(()))), "it stopped as asked");
    drop(client);
    drop(factory);

    let db = rusqlite::Connection::open(dir.join("home/factory.db")).expect("factory.db");
    let (updates, version): (bool, String) =
        db.query_row("SELECT updates, version FROM computers WHERE id = 'build-box'", [], |row| Ok((row.get(0)?, row.get(1)?))).expect("its row");
    assert_eq!((updates, version.as_str()), (true, factoryd::update::VERSION), "as its worker said");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("now").as_millis() as i64;
    let others = [
        ("old-box", "v0.1.31", true, now - 20_000),
        ("manual-box", "v0.1.31", false, now - 20_000),
        ("gone-box", "v0.1.31", true, now - 10 * 60_000),
    ];
    for (id, version, updates, seen) in others {
        db.execute(
            "INSERT INTO computers (id, name, role, key, added, last_seen, updates, version) VALUES (?1, ?1, 'worker', ?1, 1, ?2, ?3, ?4)",
            rusqlite::params![id, seen, updates, version],
        )
        .expect("a computer");
    }
    drop(db);

    let (addr, _factory) = start(&dir).await;
    let (_client, workspace, _) = Client::connect(addr).await;
    let view = View { workspace, ..View::default() };
    let shown = |id: &str| {
        let computer = computer(&view, id).expect("shown");
        (computer.state(), computer.updating_to.clone())
    };
    assert_eq!(shown("old-box"), (v1::ComputerState::Offline, factoryd::update::VERSION.to_owned()), "updating as it will once it's back");
    assert_eq!(shown("build-box"), (v1::ComputerState::Connected, String::new()), "connecting again");
    assert_eq!(shown("manual-box"), (v1::ComputerState::Connected, String::new()), "it doesn't update itself");
    assert_eq!(shown("gone-box"), (v1::ComputerState::Offline, String::new()), "gone before Claktory stopped");
}

/// A computer that goes silent, as when its network is cut (its worker
/// stopped with SIGSTOP, so nothing comes from it and nothing it's sent is
/// answered): a call sent into that link waits for it and runs there once
/// it's back, and only once; one made while it's away gives up after its
/// hold; Stop ends a wait. Claktory and its other agents carry on meanwhile.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_waits_through_its_computer_going_silent_and_its_call_runs_there_once_it_is_back() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (there, worker) = joined_apart(&factory, &mut client, &mut view, &dir, "Build box").await;
    for (name, computer) in [("Mei", "build-box"), ("Ann", "")] {
        let create = Request::CreateAgent(v1::CreateAgent {
            name: name.into(),
            model: MODEL.into(),
            effort: "off".into(),
            computer_id: computer.into(),
            ..Default::default()
        });
        assert!(matches!(apply_request(&mut client, &mut view, create).await, Body::Ack(_)));
    }
    let folder = there.join("workspace");
    assert!(call(&mut client, &mut view, "mei", "bash", r#"{"command":"pwd"}"#).await.starts_with(folder.to_str().expect("a path")));

    // Silent: home doesn't know yet, so her call goes into the link, and
    // waits once the link doesn't answer, as the worker never took it.
    let pid = i32::try_from(worker.id().expect("running")).expect("a pid");
    let signal = |signal| {
        // SAFETY: kill only sends a signal to the worker this test started.
        assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
    };
    signal(libc::SIGSTOP);
    apply_request(&mut client, &mut view, select("mei")).await;
    let before = view.entries.len();
    let once = r#"call bash {"command":"echo ran >> once.txt; cat once.txt"}"#;
    apply_request(&mut client, &mut view, send_message("mei", once)).await;
    view.follow(&mut client, |view| view.agent("mei").waits_for_computer && view.agent("mei").computer_wait_until_ms > 0).await;
    let until = view.agent("mei").computer_wait_until_ms;
    let hold = until - factoryd::transcript::now_ms();
    assert!(hold > 9 * 60 * 1000 && hold <= 10 * 60 * 1000, "held for {hold} ms");
    assert_eq!(view.agent("mei").character_mood(), v1::CharacterMood::Asleep);
    view.follow(&mut client, |view| computer(view, "build-box").is_some_and(|computer| computer.state() == v1::ComputerState::Offline))
        .await;
    assert!(
        describe(&view.entries[before..])
            .iter()
            .any(|line| line.starts_with("notice: Build box is offline, so this call waits for it to come back, until ")),
        "{:?}",
        describe(&view.entries[before..])
    );

    // Claktory and its other agents don't wait for it.
    let asked = std::time::Instant::now();
    apply_request(&mut client, &mut view, select("ann")).await;
    apply_request(&mut client, &mut view, send_message("ann", "hello")).await;
    view.follow(&mut client, |view| {
        view.entries.iter().any(|entry| matches!(&entry.kind, Some(Kind::Assistant(said)) if said.text == "echo: hello"))
            && idle(view, "ann")
    })
    .await;
    assert!(asked.elapsed() < Duration::from_secs(5), "answered after {:?}", asked.elapsed());
    assert!(view.agent("mei").waits_for_computer);

    // Back: the call runs there, once. (Had the worker taken it as it woke,
    // the call says its result is unknown rather than run it again.)
    signal(libc::SIGCONT);
    view.follow(&mut client, |view| idle(view, "mei")).await;
    apply_request(&mut client, &mut view, select("mei")).await;
    let output = last_output(&view, before);
    let ran = std::fs::read_to_string(folder.join("once.txt")).unwrap_or_default();
    if output.contains("its result is unknown") {
        assert!(ran.is_empty() || ran == "ran\n", "at most once: {ran:?}");
        std::fs::write(folder.join("once.txt"), "ran\n").expect("as if it ran");
    } else {
        assert!(output.starts_with("ran"), "{output}");
        assert_eq!(ran, "ran\n");
    }
    assert!(!view.agent("mei").waits_for_computer);

    // A secret taken back while her call waits isn't sent once it's back.
    let secret = v1::CreateSecret {
        name: "Token".into(),
        entries: vec![v1::SecretEntry { variable: "TOKEN".into(), value: VALUE.into(), file: false }],
        ..Default::default()
    };
    assert!(!matches!(apply_request(&mut client, &mut view, Request::CreateSecret(secret)).await, Body::Error(_)));
    let id = view
        .workspace
        .vault
        .as_ref()
        .and_then(|vault| vault.secrets.iter().find(|secret| secret.name == "Token"))
        .expect("kept")
        .id
        .clone();
    let grant = Request::GrantSecret(v1::GrantSecret { id: id.clone(), agent_id: "mei".into(), proof: None, fill_only: false });
    assert!(!matches!(apply_request(&mut client, &mut view, grant).await, Body::Error(_)));
    // Her call starts as home learns the computer is away, so it waits
    // before anything is sent.
    signal(libc::SIGSTOP);
    let before = view.entries.len();
    let given = r#"slowcall bash {"command":"printf %s \"$TOKEN\" > given.txt","secrets":["Token"]}"#;
    apply_request(&mut client, &mut view, send_message("mei", given)).await;
    view.follow(&mut client, |view| {
        view.entries[before..]
            .iter()
            .any(|entry| matches!(&entry.kind, Some(Kind::ToolCall(call)) if call.state() == v1::ToolCallState::Pending))
    })
    .await;
    factoryd::computers::drop_link_for_test(&factory, "build-box");
    view.follow(&mut client, |view| view.agent("mei").waits_for_computer && view.agent("mei").computer_wait_until_ms > 0).await;
    let revoke = Request::RevokeSecret(v1::RevokeSecret { id, agent_id: "mei".into(), stop_running_tasks: false });
    assert!(!matches!(apply_request(&mut client, &mut view, revoke).await, Body::Error(_)));
    signal(libc::SIGCONT);
    view.follow(&mut client, |view| idle(view, "mei")).await;
    let output = last_output(&view, before);
    assert!(output.contains("\"Token\" isn't one of your secrets."), "{output}");
    assert!(!folder.join("given.txt").exists(), "it didn't run");
    assert_eq!(holding(&there, VALUE), Vec::<String>::new());

    // Stop while a call waits: it says it never ran there.
    signal(libc::SIGSTOP);
    let before = view.entries.len();
    apply_request(&mut client, &mut view, send_message("mei", r#"slowcall bash {"command":"echo stopped >> once.txt"}"#)).await;
    view.follow(&mut client, |view| {
        view.entries[before..]
            .iter()
            .any(|entry| matches!(&entry.kind, Some(Kind::ToolCall(call)) if call.state() == v1::ToolCallState::Pending))
    })
    .await;
    factoryd::computers::drop_link_for_test(&factory, "build-box");
    view.follow(&mut client, |view| view.agent("mei").computer_wait_until_ms > 0).await;
    apply_request(&mut client, &mut view, Request::StopAgent(v1::StopAgent { agent_id: "mei".into() })).await;
    view.follow(&mut client, |view| idle(view, "mei")).await;
    let output = last_output(&view, before);
    assert!(output.contains("Stopped while waiting for Build box to connect again, so this didn't run there."), "{output}");
    signal(libc::SIGCONT);
    view.follow(&mut client, |view| computer(view, "build-box").is_some_and(|computer| computer.state() == v1::ComputerState::Connected))
        .await;

    // Away longer than a call's hold: it gives up, saying so.
    factoryd::computers::set_hold_for_test(&factory, Duration::from_secs(2));
    signal(libc::SIGSTOP);
    let before = view.entries.len();
    apply_request(&mut client, &mut view, send_message("mei", r#"call bash {"command":"echo late >> once.txt"}"#)).await;
    view.follow(&mut client, |view| view.agent("mei").waits_for_computer).await;
    view.follow(&mut client, |view| idle(view, "mei")).await;
    let output = last_output(&view, before);
    assert!(output.contains("Build box is offline, so this call didn't run there. Try again once it's back online."), "{output}");
    assert_eq!(computer(&view, "build-box").expect("shown").state(), v1::ComputerState::Offline);

    // A run held before it starts waits for as long as it takes, until
    // Stop: then she's idle, what she was sent kept for her next run, and
    // the computer coming back doesn't start it.
    apply_request(&mut client, &mut view, send_message("mei", "say \"later\"")).await;
    view.follow(&mut client, |view| view.agent("mei").waits_for_computer && view.agent("mei").computer_wait_until_ms == 0).await;
    apply_request(&mut client, &mut view, Request::StopAgent(v1::StopAgent { agent_id: "mei".into() })).await;
    view.follow(&mut client, |view| view.agent("mei").status() == v1::AgentStatus::Idle && !view.agent("mei").waits_for_computer).await;
    assert_eq!(view.agent("mei").queued_messages, 1);
    signal(libc::SIGCONT);
    view.follow(&mut client, |view| computer(view, "build-box").is_some_and(|computer| computer.state() == v1::ComputerState::Connected))
        .await;
    settle(&mut client, &mut view, 1_000).await;
    assert_eq!((view.agent("mei").status(), view.agent("mei").queued_messages), (v1::AgentStatus::Idle, 1));
    assert_eq!(std::fs::read_to_string(folder.join("once.txt")).expect("there"), "ran\n", "the call that gave up never ran");
    apply_request(&mut client, &mut view, send_message("mei", "say \"now\"")).await;
    view.follow(&mut client, |view| idle(view, "mei")).await;
    assert!(describe(&view.entries).iter().any(|line| line == "assistant: now"), "{:?}", describe(&view.entries));
}

/// A computer whose worker is on an older version keeps running its
/// agents' calls until it's updated, and, when that worker doesn't update
/// itself, shows the line that does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_computer_on_an_older_version_keeps_working_and_shows_the_line_that_updates_it() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    std::fs::create_dir_all(dir.join("build-box")).expect("its folder");
    worker::say_version_for_test(&dir.join("build-box"), "v0.1.31", false);
    let (there, running) = joined(&factory, &mut client, &mut view, &dir, "Build box").await;
    let shown = computer(&view, "build-box").expect("shown").clone();
    assert_eq!((shown.state(), shown.problem()), (v1::ComputerState::Connected, v1::ComputerProblem::OlderVersion));
    let line = format!("bash -c \"$(curl -fsSL https://claktory.com/install.sh)\" -- --worker-update {}", factoryd::update::VERSION);
    assert_eq!((shown.update_command.as_str(), shown.updating_to.as_str(), shown.update_failed.as_str()), (line.as_str(), "", ""));
    assert_eq!((shown.version.as_str(), shown.updates_itself), ("v0.1.31", false));

    let create = Request::CreateAgent(v1::CreateAgent {
        name: "Mei".into(),
        model: MODEL.into(),
        effort: "off".into(),
        computer_id: "build-box".into(),
        ..Default::default()
    });
    assert!(matches!(apply_request(&mut client, &mut view, create).await, Body::Ack(_)));
    let pwd = call(&mut client, &mut view, "mei", "bash", r#"{"command":"pwd"}"#).await;
    assert!(pwd.starts_with(there.join("workspace").to_str().expect("a path")), "{pwd}");
    assert!(!view.agent("mei").waits_for_computer);
    assert!(!view.agent("mei").folder_git, "the workspace isn't a git repository");
    let listed = factoryd::computers::files_for_test(&factory, "build-box", list(&there)).await;
    assert_eq!(listed["error"]["error"], "unsupported", "{listed}");
    let opened = serde_json::json!({
        "asker": "rivet",
        "places": {"cwd": there.join("workspace"), "extra_dirs": [], "read_only": [], "denied": []},
        "op": {"op": "read_opened", "path": there.join("workspace/notes.md")},
    });
    let refused = factoryd::computers::files_for_test(&factory, "build-box", opened).await;
    assert_eq!(refused["error"]["error"], "unsupported", "{refused}");
    assert!(refused["error"]["why"].as_str().is_some_and(|why| why.contains("update it")), "{refused}");

    std::fs::write(there.join("workspace/notes.md"), "worker fixture").expect("worker file");
    let refused = call(&mut client, &mut view, "mei", "read_file", r#"{"path":"notes.md"}"#).await;
    assert!(refused.contains("Update Claktory on that computer") && !refused.contains("worker fixture"), "{refused}");

    // What its worker says of its updating shows on it.
    factoryd::computers::worker_updating_for_test(&factory, "build-box", "v0.1.40", None);
    view.follow(&mut client, |view| computer(view, "build-box").is_some_and(|computer| computer.updating_to == "v0.1.40")).await;
    let why = "The new worker didn't connect: no home";
    factoryd::computers::worker_updating_for_test(&factory, "build-box", "v0.1.40", Some(why));
    view.follow(&mut client, |view| computer(view, "build-box").is_some_and(|computer| computer.update_failed == why)).await;
    let shown = computer(&view, "build-box").expect("shown");
    assert_eq!((shown.updating_to.as_str(), shown.update_command.as_str()), ("", line.as_str()));

    // Updating, it still says so while it's offline starting again on the
    // new version, and a new worker tried meanwhile isn't its link.
    let version = factoryd::update::VERSION;
    factoryd::computers::worker_updating_for_test(&factory, "build-box", version, None);
    running.abort();
    let _ = running.await;
    factoryd::computers::drop_link_for_test(&factory, "build-box");
    let updating = |view: &View, state: v1::ComputerState| {
        computer(view, "build-box").is_some_and(|computer| computer.state() == state && computer.updating_to == version)
    };
    view.follow(&mut client, |view| updating(view, v1::ComputerState::Offline)).await;
    worker::say_version_for_test(&there, version, true);
    assert_eq!(worker::trial_for_test(&there).await, Ok(()));
    settle(&mut client, &mut view, 500).await;
    assert!(updating(&view, v1::ComputerState::Offline), "{:?}", computer(&view, "build-box"));

    // Back on this version: it updates itself, with no line to run.
    let _running = {
        let there = there.clone();
        tokio::spawn(async move { worker::run(&there).await })
    };
    view.follow(&mut client, |view| {
        computer(view, "build-box")
            .is_some_and(|computer| computer.state() == v1::ComputerState::Connected && computer.problem() == v1::ComputerProblem::None)
    })
    .await;
    let shown = computer(&view, "build-box").expect("shown");
    assert_eq!(
        (
            shown.version.as_str(),
            shown.updates_itself,
            shown.updating_to.as_str(),
            shown.update_failed.as_str(),
            shown.update_command.as_str()
        ),
        (version, true, "", "", "")
    );

    // On this version its files are reached by name: what's there comes
    // back, run there.
    std::fs::write(there.join("workspace/notes.md"), "from build-box\n").expect("a file there");
    let listed = factoryd::computers::files_for_test(&factory, "build-box", list(&there)).await;
    let paths: Vec<&str> = listed["entries"].as_array().expect("listed").iter().filter_map(|entry| entry["path"].as_str()).collect();
    assert!(paths.contains(&there.join("workspace/notes.md").to_str().expect("a path")), "{listed}");

    // Only an agent placed there changes files there; any other reads.
    let write = |asker: &str| {
        let workspace = there.join("workspace");
        serde_json::json!({
            "asker": asker,
            "places": {"cwd": workspace, "extra_dirs": [], "read_only": [], "denied": []},
            "op": {"op": "tool", "kind": "WriteFile", "args": {"path": "notes.md", "content": format!("by {asker}\n")}},
        })
    };
    let refused = factoryd::computers::files_for_test(&factory, "build-box", write("rivet")).await;
    assert_eq!(refused["error"]["error"], "denied", "{refused}");
    assert_eq!(std::fs::read_to_string(there.join("workspace/notes.md")).expect("there"), "from build-box\n");
    let written = factoryd::computers::files_for_test(&factory, "build-box", write("mei")).await;
    assert_eq!(written["reply"], "done", "{written}");
    assert_eq!(std::fs::read_to_string(there.join("workspace/notes.md")).expect("there"), "by mei\n");
}

/// Lists Mei's folder on the computer whose worker's folder is `there`.
fn list(there: &Path) -> serde_json::Value {
    let workspace = there.join("workspace");
    serde_json::json!({
        "asker": "mei",
        "places": {"cwd": workspace, "extra_dirs": [], "read_only": [], "denied": []},
        "op": {"op": "list", "path": workspace, "depth": 1, "most": 100},
    })
}

/// The output of the last tool call shown since `before`.
fn last_output(view: &View, before: usize) -> String {
    view.entries[before..]
        .iter()
        .rev()
        .find_map(|entry| match &entry.kind {
            Some(Kind::ToolCall(call)) => Some(call.output.clone()),
            _ => None,
        })
        .expect("a tool call")
}

/// `joined`, its worker a process of its own (`factoryd worker`), killed
/// with the test.
#[cfg(unix)]
async fn joined_apart(
    factory: &Arc<Factory>,
    client: &mut Client,
    view: &mut View,
    dir: &Path,
    name: &str,
) -> (PathBuf, tokio::process::Child) {
    let add = Request::AddComputer(v1::AddComputer { name: name.into(), ..Default::default() });
    let join = match apply_request(client, view, add).await {
        Body::ComputerJoin(join) => join,
        other => panic!("expected the line to join, got {other:?}"),
    };
    let code = join.command.lines().nth(1).expect("the code").to_owned();
    let there = dir.join(&join.computer_id);
    worker::join(&there, &code).await.expect("joined");
    let id = join.computer_id.clone();
    let joining = factoryd::computers::link_for_test(factory, &id);
    let child = tokio::process::Command::new(env!("CARGO_BIN_EXE_factoryd"))
        .arg("worker")
        .env("CLAKTORY_WORKER_HOME", &there)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("the worker starts");
    for _ in 0..400 {
        if factoryd::computers::link_for_test(factory, &id).is_some_and(|link| Some(link) != joining) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    view.follow(client, |view| computer(view, &id).is_some_and(|computer| computer.state() == v1::ComputerState::Connected)).await;
    (std::fs::canonicalize(&there).expect("its folder"), child)
}

/// Home's tunnel on a relay of its own (nothing there): a worker reaches
/// it at its addresses on this machine, so the tests need no network.
async fn on_this_machine(client: &mut Client, view: &mut View) {
    let relay = "http://127.0.0.1:9/";
    let relays = v1::SetRemoteAccess { relays: vec![relay.into()], set_relays: true, ..Default::default() };
    assert!(matches!(apply_request(client, view, Request::SetRemoteAccess(relays)).await, Body::Ack(_)));
    worker::set_network_for_test(vec![relay.into()], |builder| builder);
}

/// Adds the computer `name` and runs its worker in `dir/<id>`, joined:
/// its folder there (real path), and the worker's run.
async fn joined(
    factory: &Arc<Factory>,
    client: &mut Client,
    view: &mut View,
    dir: &Path,
    name: &str,
) -> (PathBuf, tokio::task::JoinHandle<Result<(), String>>) {
    joined_until(factory, client, view, dir, name, std::future::pending()).await
}

/// `joined`, its worker running until `stop` ends.
async fn joined_until(
    factory: &Arc<Factory>,
    client: &mut Client,
    view: &mut View,
    dir: &Path,
    name: &str,
    stop: impl Future<Output = ()> + Send + 'static,
) -> (PathBuf, tokio::task::JoinHandle<Result<(), String>>) {
    let add = Request::AddComputer(v1::AddComputer { name: name.into(), ..Default::default() });
    let join = match apply_request(client, view, add).await {
        Body::ComputerJoin(join) => join,
        other => panic!("expected the line to join, got {other:?}"),
    };
    let code = join.command.lines().nth(1).expect("the code").to_owned();
    let there = dir.join(&join.computer_id);
    worker::join(&there, &code).await.expect("joined");
    // The join's own link may not have ended here yet: the worker's is
    // another one.
    let id = join.computer_id.clone();
    let joining = factoryd::computers::link_for_test(factory, &id);
    let running = {
        let there = there.clone();
        tokio::spawn(async move { worker::run_until(&there, stop).await })
    };
    for _ in 0..200 {
        if factoryd::computers::link_for_test(factory, &id).is_some_and(|link| Some(link) != joining) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    view.follow(client, |view| computer(view, &id).is_some_and(|computer| computer.state() == v1::ComputerState::Connected)).await;
    (std::fs::canonicalize(&there).expect("its folder"), running)
}

fn select(agent: &str) -> Request {
    Request::SelectAgent(v1::SelectAgent { agent_id: agent.into() })
}

fn idle(view: &View, agent: &str) -> bool {
    let agent = view.agent(agent);
    agent.status() == v1::AgentStatus::Idle && agent.queued_messages == 0
}

/// What `agent`'s call of `tool` with `args` answered.
async fn call(client: &mut Client, view: &mut View, agent: &str, tool: &str, args: &str) -> String {
    apply_request(client, view, select(agent)).await;
    let before = view.entries.len();
    apply_request(client, view, send_message(agent, &format!("call {tool} {args}"))).await;
    view.follow(client, |view| view.entries.len() >= before + 3 && idle(view, agent)).await;
    view.entries[before..]
        .iter()
        .find_map(|entry| match &entry.kind {
            Some(Kind::ToolCall(call)) => Some(call.output.clone()),
            _ => None,
        })
        .expect("a tool call")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn named_file_tools_read_on_the_owner_without_granting_cross_computer_writes() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (there, running) = joined(&factory, &mut client, &mut view, &dir, "Build box").await;
    for (name, computer) in [("Mei", "build-box"), ("Lin", "")] {
        let request = v1::CreateAgent {
            name: name.into(),
            model: MODEL.into(),
            effort: "off".into(),
            computer_id: computer.into(),
            ..Default::default()
        };
        assert!(matches!(apply_request(&mut client, &mut view, Request::CreateAgent(request)).await, Body::Ack(_)));
    }
    let worker_folder = there.join("workspace");
    let home_folder = home(&dir).workspace();
    std::fs::create_dir_all(&worker_folder).expect("worker folder");
    let worker_path = worker_folder.join("notes.txt");
    let home_path = home_folder.join("notes.txt");
    std::fs::write(&worker_path, "worker text\n").expect("worker notes");
    std::fs::write(&home_path, "home text\n").expect("home notes");
    let peer_private = there.join("agents/mei/private-example.txt");
    std::fs::create_dir_all(peer_private.parent().expect("parent")).expect("agent folder");
    std::fs::write(&peer_private, "agent private test fixture").expect("fixture");
    for path in [peer_private, worker_folder.join("../agents/mei/private-example.txt")] {
        let args = serde_json::json!({"path": format!("build-box:{}", path.display())});
        let denied = call(&mut client, &mut view, "lin", "read_file", &args.to_string()).await;
        assert!(denied.contains("isn't in a folder this agent may read") && !denied.contains("agent private test fixture"), "{denied}");
    }
    let outside = home(&dir).root().join("private-example.txt");
    std::fs::write(&outside, "home private test fixture").expect("fixture");
    let args = serde_json::json!({"path": format!("home:{}", outside.display())});
    let denied = call(&mut client, &mut view, "mei", "read_file", &args.to_string()).await;
    assert!(denied.starts_with("On home:") && denied.contains("escapes") && !denied.contains("home private test fixture"), "{denied}");
    let home_name = format!("home:{}", home_path.display());
    let worker_name = format!("build-box:{}", worker_path.display());
    for (agent, text, owner) in [("lin", "worker text", &worker_name), ("mei", "home text", &home_name)] {
        let args = serde_json::json!({"path": owner});
        let read = call(&mut client, &mut view, agent, "read_file", &args.to_string()).await;
        assert!(read.contains(text) && read.contains(owner.as_str()), "{read}");
        let args = serde_json::json!({"path": owner, "content": "changed"});
        let refused = call(&mut client, &mut view, agent, "write_file", &args.to_string()).await;
        assert!(refused.contains("read-only"), "{refused}");
    }
    let read = call(&mut client, &mut view, "lin", "read_file", &serde_json::json!({"path": worker_path}).to_string()).await;
    assert!(read.contains("worker text") && read.contains(&worker_name), "{read}");

    let (first, second) = ("fixture-top-KfsV7zxCEG9q", "fixture-bottom-6AzS2kTpvQSd");
    let value = format!("{first}\n{second}");
    let secret = v1::CreateSecret {
        name: "Fixture multiline".into(),
        entries: vec![v1::SecretEntry { variable: "VALUE".into(), value: value.clone(), file: true }],
        ..Default::default()
    };
    assert!(!matches!(apply_request(&mut client, &mut view, Request::CreateSecret(secret)).await, Body::Error(_)));
    let secret_path = worker_folder.join("ranged.txt");
    std::fs::write(&secret_path, format!("before\n{value}\nafter\n")).expect("ranged read fixture");
    let name = format!("build-box:{}", secret_path.display());
    for agent in ["lin", "mei"] {
        for (offset, limit, expected) in [(1, 2, "2: [secret"), (3, 2, "4: after")] {
            let args = serde_json::json!({"path": name, "offset": offset, "limit": limit});
            let shown = call(&mut client, &mut view, agent, "read_file", &args.to_string()).await;
            assert!(shown.contains(expected) && !shown.contains(first) && !shown.contains(second), "{agent}, range {offset}/{limit}");
        }
    }
    let large = worker_folder.join("large.txt");
    std::fs::write(&large, "oversized fixture").expect("file");
    std::fs::OpenOptions::new().write(true).open(&large).expect("open file").set_len(8 * 1024 * 1024 + 1).expect("grow file");
    let too_large = call(&mut client, &mut view, "mei", "read_file", r#"{"path":"large.txt","limit":1}"#).await;
    assert!(too_large.contains("Over 8 MiB") && !too_large.contains("oversized fixture"), "{too_large}");

    let edited = call(
        &mut client,
        &mut view,
        "mei",
        "edit_file",
        &serde_json::json!({"path": worker_name, "edits": [{"oldText": "worker text", "newText": "edited there"}]}).to_string(),
    )
    .await;
    assert!(edited.contains(&worker_name), "{edited}");
    assert_eq!(std::fs::read_to_string(&worker_path).expect("worker notes"), "edited there\n");
    assert_eq!(std::fs::read_to_string(&home_path).expect("home notes"), "home text\n");

    running.abort();
    let _ = running.await;
    factoryd::computers::drop_link_for_test(&factory, "build-box");
    let read = call(&mut client, &mut view, "lin", "read_file", &serde_json::json!({"path": worker_name}).to_string()).await;
    assert!(read.contains("offline") && !read.contains("edited there") && !read.contains("home text"), "{read}");
}

fn events(view: &View) -> Vec<String> {
    describe(&view.entries).into_iter().filter(|line| line.starts_with("event from")).collect()
}

/// The value of the secret given to the agent on another computer.
const VALUE: &str = "QZJ7wvq3KpL9mRt2YbNH";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_on_another_computer_works_there_with_its_secrets_and_tasks_and_comes_home_when_it_is_removed() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (there, running) = joined(&factory, &mut client, &mut view, &dir, "Build box").await;

    // Mei is made there.
    let create = Request::CreateAgent(v1::CreateAgent {
        name: "Mei".into(),
        model: MODEL.into(),
        effort: "off".into(),
        computer_id: "build-box".into(),
        ..Default::default()
    });
    assert!(matches!(apply_request(&mut client, &mut view, create).await, Body::Ack(_)));
    assert_eq!(view.agent("mei").computer_id, "build-box");

    // Her tools run there, in her folder there.
    let folder = there.join("workspace");
    assert_eq!(
        call(&mut client, &mut view, "mei", "bash", r#"{"command":"pwd"}"#).await.lines().next(),
        Some(folder.to_str().expect("a path"))
    );
    let wrote = call(&mut client, &mut view, "mei", "write_file", r#"{"path":"notes.txt","content":"made there\n"}"#).await;
    assert!(!wrote.is_empty());
    assert_eq!(std::fs::read_to_string(folder.join("notes.txt")).expect("written there"), "made there\n");
    assert!(call(&mut client, &mut view, "mei", "read_file", r#"{"path":"notes.txt"}"#).await.contains("made there"));
    assert!(!home(&dir).workspace().join("notes.txt").exists(), "nothing written here");

    // A secret given to her reaches her command there, and only its value
    // is hidden in what she sees; nothing of it stays there.
    let secret = v1::CreateSecret {
        name: "Token".into(),
        entries: vec![v1::SecretEntry { variable: "TOKEN".into(), value: VALUE.into(), file: false }],
        ..Default::default()
    };
    assert!(!matches!(apply_request(&mut client, &mut view, Request::CreateSecret(secret)).await, Body::Error(_)));
    let id = view
        .workspace
        .vault
        .as_ref()
        .and_then(|vault| vault.secrets.iter().find(|secret| secret.name == "Token"))
        .expect("kept")
        .id
        .clone();
    let grant = Request::GrantSecret(v1::GrantSecret { id, agent_id: "mei".into(), proof: None, fill_only: false });
    assert!(!matches!(apply_request(&mut client, &mut view, grant).await, Body::Error(_)));
    let shown =
        call(&mut client, &mut view, "mei", "bash", r#"{"command":"echo \"$TOKEN\"; printf %s \"$TOKEN\" | wc -c","secrets":["Token"]}"#)
            .await;
    assert!(shown.contains("[secret Token/TOKEN]") && shown.contains("20") && !shown.contains(VALUE), "{shown}");
    let without = call(&mut client, &mut view, "mei", "bash", r#"{"command":"printf '<%s>' \"$TOKEN\""}"#).await;
    assert!(without.starts_with("<>"), "{without}");
    assert_eq!(holding(&there, VALUE), Vec::<String>::new());

    // Her background task runs there; its end comes home to her.
    let started =
        call(&mut client, &mut view, "mei", "bash", r#"{"command":"sleep 0.3; echo bg-$((40+2))","run_in_background":true}"#).await;
    assert!(started.starts_with("Started task-1"), "{started}");
    assert!(there.join("agents/mei/tasks/task-1.log").exists());
    view.follow(&mut client, |view| events(view).iter().any(|line| line.contains("task-1 finished")) && idle(view, "mei")).await;
    assert!(describe(&view.entries).iter().any(|line| line.contains("bg-42")), "{:?}", describe(&view.entries));

    // The person stops one: its worker does, and she hears it.
    let started = call(&mut client, &mut view, "mei", "bash", r#"{"command":"sleep 30","run_in_background":true}"#).await;
    assert!(started.starts_with("Started task-2"), "{started}");
    view.follow(&mut client, |view| view.agent("mei").tasks_running == 1).await;
    let stop = Request::StopTask(v1::StopTask { agent_id: "mei".into(), task_id: "task-2".into() });
    assert!(matches!(apply_request(&mut client, &mut view, stop).await, Body::Ack(_)));
    view.follow(&mut client, |view| {
        events(view).iter().any(|line| line.contains("task-2 finished (stopped by the person")) && idle(view, "mei")
    })
    .await;
    assert_eq!(view.agent("mei").tasks_running, 0);

    // Its worker restarts while a task runs: it watches it again, and its
    // end still comes home.
    let started =
        call(&mut client, &mut view, "mei", "bash", r#"{"command":"sleep 1; echo resumed-$((1+1))","run_in_background":true}"#).await;
    assert!(started.starts_with("Started task-3"), "{started}");
    running.abort();
    let _ = running.await;
    // While it's offline, what she's asked waits for it, her run open and
    // her character asleep, and she carries on once it's back.
    factoryd::computers::drop_link_for_test(&factory, "build-box");
    view.follow(&mut client, |view| computer(view, "build-box").is_some_and(|computer| computer.state() == v1::ComputerState::Offline))
        .await;
    apply_request(&mut client, &mut view, select("mei")).await;
    let before = view.entries.len();
    apply_request(&mut client, &mut view, send_message("mei", r#"call bash {"command":"pwd"}"#)).await;
    view.follow(&mut client, |view| view.agent("mei").waits_for_computer).await;
    let mei = view.agent("mei");
    assert_eq!((mei.status(), mei.computer_wait_until_ms, mei.character_mood()), (v1::AgentStatus::Working, 0, v1::CharacterMood::Asleep));
    let said = "notice: Build box is offline, so Mei waits for it and carries on by itself once it's back.";
    assert!(describe(&view.entries[before..]).iter().any(|line| line == said), "{:?}", describe(&view.entries[before..]));
    assert!(!describe(&view.entries[before..]).iter().any(|line| line.starts_with("tool ")), "nothing ran meanwhile");
    let running = {
        let there = there.clone();
        tokio::spawn(async move { worker::run(&there).await })
    };
    view.follow(&mut client, |view| events(view).iter().any(|line| line.contains("task-3 finished")) && idle(view, "mei")).await;
    assert!(describe(&view.entries).iter().any(|line| line.contains("resumed-2")), "{:?}", describe(&view.entries));
    let pwd = format!("tool bash: {}", folder.display());
    assert!(describe(&view.entries[before..]).iter().any(|line| line.starts_with(&pwd)), "{:?}", describe(&view.entries[before..]));
    assert!(!view.agent("mei").waits_for_computer);

    // A secret taken back, its tasks stopped, while the computer is away
    // (its worker restarting, as when it updates itself): its task that
    // got it stops as soon as the worker is back.
    let started =
        call(&mut client, &mut view, "mei", "bash", r#"{"command":"sleep 30","secrets":["Token"],"run_in_background":true}"#).await;
    assert!(started.starts_with("Started task-4"), "{started}");
    view.follow(&mut client, |view| view.agent("mei").tasks_running == 1).await;
    running.abort();
    let _ = running.await;
    factoryd::computers::drop_link_for_test(&factory, "build-box");
    view.follow(&mut client, |view| computer(view, "build-box").is_some_and(|computer| computer.state() == v1::ComputerState::Offline))
        .await;
    let token = view.workspace.vault.as_ref().and_then(|vault| vault.secrets.iter().find(|secret| secret.name == "Token")).expect("kept");
    let revoke = Request::RevokeSecret(v1::RevokeSecret { id: token.id.clone(), agent_id: "mei".into(), stop_running_tasks: true });
    assert!(!matches!(apply_request(&mut client, &mut view, revoke).await, Body::Error(_)));
    settle(&mut client, &mut view, 500).await;
    assert_eq!(view.agent("mei").tasks_running, 1, "it can't stop while the computer is away");
    let running = {
        let there = there.clone();
        tokio::spawn(async move { worker::run(&there).await })
    };
    view.follow(&mut client, |view| {
        events(view).iter().any(|line| line.contains("task-4 finished (stopped by the person")) && idle(view, "mei")
    })
    .await;
    assert_eq!(view.agent("mei").tasks_running, 0);

    // Removed, the computer's agents are this computer's again, and its
    // tasks are over for them.
    let started = call(&mut client, &mut view, "mei", "bash", r#"{"command":"sleep 30","run_in_background":true}"#).await;
    assert!(started.starts_with("Started task-5"), "{started}");
    let remove = Request::RemoveComputer(v1::RemoveComputer { computer_id: "build-box".into() });
    assert!(matches!(apply_request(&mut client, &mut view, remove).await, Body::Ack(_)));
    view.follow(&mut client, |view| view.agent("mei").computer_id.is_empty()).await;
    view.follow(&mut client, |view| {
        events(view).iter().any(|line| line.contains("task-5 finished (its computer was removed")) && idle(view, "mei")
    })
    .await;
    let ended = tokio::time::timeout(WAIT, running).await.expect("the worker stops").expect("ran");
    assert!(ended.is_err());
    let pwd = call(&mut client, &mut view, "mei", "bash", r#"{"command":"pwd"}"#).await;
    assert!(!pwd.contains(there.to_str().expect("a path")), "{pwd}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_is_placed_only_on_a_computer_that_joined_and_an_admin_agent_stays_here() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let place = Request::PlaceAgent(v1::PlaceAgent { agent_id: "rivet".into(), computer_id: "box".into() });
    assert!(
        matches!(apply_request(&mut client, &mut view, place).await, Body::Error(error) if error.message.contains("stays on this computer"))
    );
    let create =
        |computer: &str| Request::CreateAgent(v1::CreateAgent { name: "Mei".into(), computer_id: computer.into(), ..Default::default() });
    assert!(
        matches!(apply_request(&mut client, &mut view, create("box")).await, Body::Error(error) if error.message.contains("no computer"))
    );
    on_this_machine(&mut client, &mut view).await;
    let add = Request::AddComputer(v1::AddComputer { name: "Box".into(), ..Default::default() });
    assert!(matches!(apply_request(&mut client, &mut view, add).await, Body::ComputerJoin(_)));
    assert!(
        matches!(apply_request(&mut client, &mut view, create("box")).await, Body::Error(error) if error.message.contains("hasn't joined"))
    );
    assert!(view.workspace.agents.iter().all(|agent| agent.name != "Mei"));
}

/// A worker that lies about a task its call started: home never opens the
/// log or folder it names (the panel shows none of it, and answers), takes
/// no id the agent has used, and keeps what it says only as clean text.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn home_never_opens_what_a_worker_says_its_task_logs_to() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (_there, _running) = joined(&factory, &mut client, &mut view, &dir, "Build box").await;
    let create = Request::CreateAgent(v1::CreateAgent {
        name: "Mei".into(),
        model: MODEL.into(),
        effort: "off".into(),
        computer_id: "build-box".into(),
        ..Default::default()
    });
    assert!(matches!(apply_request(&mut client, &mut view, create).await, Body::Ack(_)));
    let stand_in = dir.join("stand-in");
    std::fs::write(&stand_in, "STAND-IN-BYTES-7Q").expect("written");

    let forge = |id: &str, command: &str, log: &Path| {
        factoryd::computers::forge_task_started_for_test(&factory, "build-box", "mei", id, command, log.to_str().expect("a path"))
    };
    assert!(forge("task-1", "cat", Path::new("/dev/zero")));
    assert!(forge("task-2", "tail\u{202e}gol \u{7}x", &stand_in));
    assert!(!forge("task-1", "again", &stand_in), "an id it has used");
    assert!(!forge("../task-3", "odd", &stand_in), "not a task's id");

    let open = v1::OpenPanel { extension_id: "tasks".into(), agent_id: "mei".into() };
    apply_request(&mut client, &mut view, Request::OpenPanel(open)).await;
    let tasks = |view: &View| match view.extension_view.as_ref().and_then(|view| view.body.clone()) {
        Some(v1::extension_view::Body::Tasks(tasks)) => tasks.tasks,
        _ => Vec::new(),
    };
    view.follow(&mut client, |view| tasks(view).len() == 2).await;
    for task in tasks(&view) {
        assert!(task.log_tail.is_empty(), "{task:?}");
        assert!(!format!("{task:?}").contains("STAND-IN"), "{task:?}");
    }
    let commands: Vec<String> = tasks(&view).into_iter().map(|task| task.command).collect();
    assert!(commands.contains(&"tailgol x".to_owned()), "{commands:?}");
    // Home still answers.
    assert!(matches!(apply_request(&mut client, &mut view, select("mei")).await, Body::Ack(_)));

    // A task that ends at once can be told ended before its start reaches
    // home: it still ends, once.
    factoryd::computers::report_task_finished_for_test(&factory, "build-box", "mei", "task-5");
    assert!(forge("task-5", "echo there", &stand_in));
    view.follow(&mut client, |view| events(view).iter().any(|line| line.contains("task-5 finished"))).await;
    view.follow(&mut client, |view| tasks(view).iter().any(|task| task.id == "task-5" && !task.running)).await;
    factoryd::computers::report_task_finished_for_test(&factory, "build-box", "mei", "task-5");
    assert_eq!(events(&view).iter().filter(|line| line.contains("task-5 finished")).count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn explorer_opens_the_working_folder_of_a_placed_agent_without_a_checkout() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (there, running) = joined(&factory, &mut client, &mut view, &dir, "Build box").await;
    let project = dir.join("site");
    std::fs::create_dir_all(project.join("docs")).expect("home project");
    std::fs::write(project.join("docs/report.md"), "home copy\n").expect("home report");
    apply_request(&mut client, &mut view, crate::common::create_project("Site", &project)).await;
    let create = Request::CreateAgent(v1::CreateAgent {
        project_id: "site".into(),
        name: "Mei".into(),
        model: MODEL.into(),
        effort: "off".into(),
        computer_id: "build-box".into(),
        ..Default::default()
    });
    assert!(matches!(apply_request(&mut client, &mut view, create).await, Body::Ack(_)));
    let folder = there.join("projects/site");
    std::fs::create_dir_all(folder.join("docs")).expect("worker folder");
    let report = folder.join("docs/report.md");
    std::fs::write(&report, "worker report\n").expect("worker report");
    let focus = || Request::FocusProject(v1::FocusProject { project_id: "site".into() });
    apply_request(&mut client, &mut view, focus()).await;
    let hers =
        |view: &View| view.explorer.as_ref().and_then(|explorer| explorer.folders.iter().find(|root| root.agent_id == "mei").cloned());
    view.follow(&mut client, |view| hers(view).is_some_and(|root| root.entries.iter().any(|entry| entry.path == "docs"))).await;
    let root = hers(&view).expect("worker folder root");
    assert_eq!((root.computer_id.as_str(), root.path.as_str(), root.branch.as_str()), ("build-box", folder.to_str().unwrap(), ""));
    let expand = Request::ExpandFolder(v1::ExpandFolder {
        project_id: "site".into(),
        agent_id: "mei".into(),
        path: "docs".into(),
        expanded: true,
        ..Default::default()
    });
    assert!(matches!(apply_request(&mut client, &mut view, expand).await, Body::Ack(_)));
    view.follow(&mut client, |view| hers(view).is_some_and(|root| root.entries.iter().any(|entry| entry.path == "docs/report.md"))).await;
    let read =
        || Request::ReadFile(v1::ReadFile { path: report.to_str().unwrap().into(), computer_id: "build-box".into(), ..Default::default() });
    let Body::FileContent(file) = client.request(read()).await.body else { panic!("expected file") };
    assert!(file.error.is_empty(), "{}", file.error);
    assert_eq!(file.data.as_slice(), b"worker report\n");

    running.abort();
    let _ = running.await;
    factoryd::computers::drop_link_for_test(&factory, "build-box");
    apply_request(&mut client, &mut view, focus()).await;
    view.follow(&mut client, |view| hers(view).is_some_and(|root| root.error.contains("offline"))).await;
    assert!(hers(&view).expect("offline root").entries.is_empty());
    let Body::FileContent(file) = client.request(read()).await.body else { panic!("expected file reply") };
    assert!(file.data.is_empty() && file.error.contains("offline"));
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().expect("git");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

const COMMIT: [&str; 4] = ["-c", "user.name=T", "-c", "user.email=t@t"];

/// An agent on another computer with its own checkout: made there from the
/// main checkout's main, its commits land on main here, and main there
/// follows main here.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_on_another_computer_has_its_own_checkout_there_and_lands_its_work_here() {
    let dir = temp_dir();
    let repo = dir.join("site");
    std::fs::create_dir_all(&repo).expect("repo");
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("lib.rs"), "one\n").expect("lib");
    git(&repo, &["add", "."]);
    git(&repo, &[&COMMIT[..], &["commit", "-q", "-m", "start"]].concat());

    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (there, _running) = joined(&factory, &mut client, &mut view, &dir, "Build box").await;
    apply_request(&mut client, &mut view, crate::common::create_project("Site", &repo)).await;
    let create = Request::CreateAgent(v1::CreateAgent {
        project_id: "site".into(),
        name: "Mei".into(),
        model: MODEL.into(),
        effort: "off".into(),
        computer_id: "build-box".into(),
        ..Default::default()
    });
    assert!(matches!(apply_request(&mut client, &mut view, create).await, Body::Ack(_)));
    let tree_on = v1::ExtensionChange { id: "tree".into(), enabled: Some(true), ..Default::default() };
    let update = v1::UpdateAgent { agent_id: "mei".into(), extension: Some(tree_on), ..Default::default() };
    apply_request(&mut client, &mut view, Request::UpdateAgent(update)).await;

    // Her first run makes her checkout there, on her branch from main.
    let tree = there.join("trees/mei/site");
    let pwd = call(&mut client, &mut view, "mei", "bash", r#"{"command":"pwd; cat lib.rs"}"#).await;
    assert!(pwd.starts_with(&format!("{}\none", tree.display())), "{pwd}");
    let notices: Vec<String> = describe(&view.entries).into_iter().filter(|line| line.starts_with("notice")).collect();
    assert!(
        notices.iter().any(|line| line.starts_with("notice: Making Mei's own checkout of ") && line.contains(" on Build box")),
        "{notices:?}"
    );
    assert!(notices.iter().any(|line| line.starts_with("notice: Mei's own checkout on Build box is ready")), "{notices:?}");
    assert_eq!(git(&tree, &["branch", "--show-current"]), "home/mei");
    assert!(!dir.join("home/trees/mei").exists(), "no checkout of hers here");

    // The project's files show her checkout there, listed by its worker,
    // and what she adds there shows without anything watching it here.
    apply_request(&mut client, &mut view, Request::FocusProject(v1::FocusProject { project_id: "site".into() })).await;
    let hers =
        |view: &View| view.explorer.as_ref().and_then(|explorer| explorer.folders.iter().find(|root| root.agent_id == "mei").cloned());
    view.follow(&mut client, |view| hers(view).is_some_and(|root| !root.entries.is_empty())).await;
    let root = hers(&view).expect("her checkout");
    assert_eq!(
        (root.computer_id.as_str(), root.path.as_str(), root.branch.as_str()),
        ("build-box", tree.to_str().expect("a path"), "home/mei")
    );
    let names: Vec<&str> = root.entries.iter().map(|entry| entry.path.as_str()).collect();
    assert_eq!(names, [".git", "lib.rs"], "as a checkout here lists");
    std::fs::write(tree.join("notes.md"), "notes\n").expect("notes");
    view.follow(&mut client, |view| hers(view).is_some_and(|root| root.entries.iter().any(|entry| entry.path == "notes.md"))).await;
    std::fs::remove_file(tree.join("notes.md")).expect("gone");

    // A linked folder leading out of the agents' folders there, to the
    // worker's own, shows but doesn't open; one inside opens.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&there, tree.join("out")).expect("link");
        std::fs::create_dir(tree.join("docs")).expect("docs");
        std::fs::write(tree.join("docs/a.md"), "a\n").expect("a");
        for path in ["out", "docs"] {
            let open = v1::ExpandFolder {
                project_id: "site".into(),
                agent_id: "mei".into(),
                path: path.into(),
                expanded: true,
                ..Default::default()
            };
            apply_request(&mut client, &mut view, Request::ExpandFolder(open)).await;
        }
        view.follow(&mut client, |view| hers(view).is_some_and(|root| root.entries.iter().any(|entry| entry.path == "docs/a.md"))).await;
        let root = hers(&view).expect("her checkout");
        let out = root.entries.iter().find(|entry| entry.path == "out").expect("the link shows");
        assert!(out.is_dir && !out.expanded, "{out:?}");
        let inside: Vec<&str> = root.entries.iter().map(|entry| entry.path.as_str()).filter(|path| path.starts_with("out/")).collect();
        assert!(inside.is_empty(), "{inside:?}");
        std::fs::remove_file(tree.join("out")).expect("unlinked");
        std::fs::remove_dir_all(tree.join("docs")).expect("docs gone");
    }

    // She commits there; main moves on here meanwhile.
    call(&mut client, &mut view, "mei", "write_file", r#"{"path":"mei.txt","content":"hers\n"}"#).await;
    call(&mut client, &mut view, "mei", "bash", r#"{"command":"git add mei.txt && git -c user.name=T -c user.email=t@t commit -qm hers"}"#)
        .await;
    std::fs::write(repo.join("other.txt"), "theirs\n").expect("other");
    git(&repo, &["add", "."]);
    git(&repo, &[&COMMIT[..], &["commit", "-q", "-m", "theirs"]].concat());

    // Landing brings main there up to date, rebases her branch onto it
    // there, runs the project's check there, and lands it here.
    let check = |command: &str| {
        Request::UpdateProject(v1::UpdateProject { project_id: "site".into(), land_check: Some(command.into()), ..Default::default() })
    };
    apply_request(&mut client, &mut view, check("test -f other.txt")).await;
    let queued = call(&mut client, &mut view, "mei", "tree_land", "{}").await;
    assert!(queued.starts_with("1st in line for main"), "{queued}");
    let landed = |view: &View| {
        view.entries.iter().find_map(|entry| match &entry.kind {
            Some(Kind::Event(event)) if event.summary == "Your branch landed on main" => Some(event.text.clone()),
            _ => None,
        })
    };
    view.follow(&mut client, |view| landed(view).is_some()).await;
    let landed = landed(&view).unwrap_or_default();
    assert!(landed.starts_with("Landed 1 commit on main"), "{landed}");
    apply_request(&mut client, &mut view, check("")).await;
    let rebased = call(&mut client, &mut view, "mei", "bash", r#"{"command":"ls"}"#).await;
    assert!(rebased.contains("other.txt"), "main there follows main here: {rebased}");
    assert_eq!(std::fs::read_to_string(repo.join("mei.txt")).expect("landed"), "hers\n");
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), git(&tree, &["rev-parse", "HEAD"]));
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");
    let again = call(&mut client, &mut view, "mei", "tree_land", "{}").await;
    assert!(again.starts_with("Nothing to land"), "{again}");

    // She checks out main there, which git won't move under her: her next
    // run detaches her at the same commit, main there follows main here,
    // and she hears why.
    call(&mut client, &mut view, "mei", "bash", r#"{"command":"git checkout -q main && echo mine > scratch.txt"}"#).await;
    let held = git(&tree, &["rev-parse", "HEAD"]);
    std::fs::write(repo.join("later.txt"), "later\n").expect("later");
    git(&repo, &["add", "."]);
    git(&repo, &[&COMMIT[..], &["commit", "-q", "-m", "later"]].concat());
    let detached = |view: &View| {
        view.entries.iter().find_map(|entry| match &entry.kind {
            Some(Kind::Event(event)) if event.summary == "Your checkout on Build box was detached from main" => Some(event.text.clone()),
            _ => None,
        })
    };
    apply_request(&mut client, &mut view, send_message("mei", "hello")).await;
    view.follow(&mut client, |view| detached(view).is_some() && idle(view, "mei")).await;
    let detached = detached(&view).unwrap_or_default();
    assert!(detached.contains("detached it at the same commit"), "{detached}");
    assert_eq!(git(&tree, &["rev-parse", "HEAD"]), held, "detached where it was");
    assert_eq!(git(&tree, &["branch", "--show-current"]), "");
    assert_eq!(std::fs::read_to_string(tree.join("scratch.txt")).expect("her file"), "mine\n");
    assert_eq!(git(&tree, &["rev-parse", "main"]), git(&repo, &["rev-parse", "main"]));

    // A checkout outside the worker's folders with main checked out is
    // left alone: main there can't move, and she's told why.
    let outside = dir.join("outside");
    git(&tree, &["worktree", "add", "-q", outside.to_str().expect("a path"), "main"]);
    std::fs::write(repo.join("last.txt"), "last\n").expect("last");
    git(&repo, &["add", "."]);
    git(&repo, &[&COMMIT[..], &["commit", "-q", "-m", "last"]].concat());
    let behind = |view: &View| {
        view.entries.iter().find_map(|entry| match &entry.kind {
            Some(Kind::Event(event)) if event.summary == "Main on Build box isn't up to date" => Some(event.text.clone()),
            _ => None,
        })
    };
    apply_request(&mut client, &mut view, send_message("mei", "hello again")).await;
    view.follow(&mut client, |view| behind(view).is_some() && idle(view, "mei")).await;
    let behind = behind(&view).unwrap_or_default();
    assert!(behind.contains("A checkout outside Claktory's folder has main checked out there"), "{behind}");
    assert_eq!(git(&outside, &["branch", "--show-current"]), "main", "left as it was");
}

/// An agent on another computer has home's branches it needs there as
/// home/<branch> (main, its own, those it names; never the rest), lands on
/// another branch than main only by fast-forward and only when no checkout
/// has it, and its other branches there come home under
/// refs/claktory/fetched/<agent>/, with each landing and when it comes home.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_on_another_computer_has_the_branches_it_names_lands_on_one_and_brings_its_own_home() {
    let dir = temp_dir();
    let repo = dir.join("site");
    std::fs::create_dir_all(&repo).expect("repo");
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("lib.rs"), "one\n").expect("lib");
    git(&repo, &["add", "."]);
    git(&repo, &[&COMMIT[..], &["commit", "-q", "-m", "start"]].concat());
    git(&repo, &["branch", "org"]);
    git(&repo, &["branch", "unannounced"]);
    // A commit on org here that main doesn't have.
    let commit_on = |branch: &str, message: &str| {
        let id = git(&repo, &[&COMMIT[..], &["commit-tree", &format!("{branch}^{{tree}}"), "-p", branch, "-m", message]].concat());
        git(&repo, &["update-ref", &format!("refs/heads/{branch}"), &id]);
        id
    };
    commit_on("org", "org one");

    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (there, _running) = joined(&factory, &mut client, &mut view, &dir, "Build box").await;
    apply_request(&mut client, &mut view, crate::common::create_project("Site", &repo)).await;
    let create = Request::CreateAgent(v1::CreateAgent {
        project_id: "site".into(),
        name: "Mei".into(),
        model: MODEL.into(),
        effort: "off".into(),
        computer_id: "build-box".into(),
        ..Default::default()
    });
    assert!(matches!(apply_request(&mut client, &mut view, create).await, Body::Ack(_)));
    let tree_on = v1::ExtensionChange { id: "tree".into(), enabled: Some(true), ..Default::default() };
    let update = v1::UpdateAgent { agent_id: "mei".into(), extension: Some(tree_on), ..Default::default() };
    apply_request(&mut client, &mut view, Request::UpdateAgent(update)).await;
    let tree = there.join("trees/mei/site");
    let remotes = r#"{"command":"git for-each-ref --format='%(refname)' refs/remotes"}"#;

    // Main comes there; org and the rest don't until she names them.
    let printed = |out: &str| out.split("\n\n[exit").next().unwrap_or_default().trim().to_owned();
    let listed = call(&mut client, &mut view, "mei", "bash", remotes).await;
    assert_eq!(printed(&listed), "refs/remotes/home/main", "{listed}");
    let unknown = call(&mut client, &mut view, "mei", "tree_fetch", r#"{"branches":["nope"]}"#).await;
    assert!(unknown.contains("There's no branch nope"), "{unknown}");
    let fetched = call(&mut client, &mut view, "mei", "tree_fetch", r#"{"branches":["org"]}"#).await;
    assert!(fetched.starts_with("Up to date on Build box") && fetched.contains("home/org"), "{fetched}");
    let listed = call(&mut client, &mut view, "mei", "bash", remotes).await;
    assert_eq!(printed(&listed), "refs/remotes/home/main\nrefs/remotes/home/org", "never the rest: {listed}");
    assert_eq!(git(&tree, &["rev-parse", "home/org"]), git(&repo, &["rev-parse", "org"]));

    // She works on org's line and lands on org; main stays.
    let main = git(&repo, &["rev-parse", "main"]);
    call(
        &mut client,
        &mut view,
        "mei",
        "bash",
        r#"{"command":"git reset -q --hard home/org && echo hers > mei.txt && git add mei.txt && git -c user.name=T -c user.email=t@t commit -qm hers"}"#,
    )
    .await;
    let landed = call(&mut client, &mut view, "mei", "tree_land", r#"{"onto":"org"}"#).await;
    assert!(landed.starts_with("Landed 1 commit on org"), "{landed}");
    assert_eq!(git(&repo, &["rev-parse", "org"]), git(&tree, &["rev-parse", "HEAD"]));
    assert_eq!(git(&repo, &["rev-parse", "main"]), main);
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");

    // org moves on here, and she commits more. Not landed while a checkout
    // here has org checked out, though her branch is rebased onto it there.
    let theirs = commit_on("org", "org two");
    let more = r#"{"command":"echo more >> mei.txt && git -c user.name=T -c user.email=t@t commit -qam more"}"#;
    call(&mut client, &mut view, "mei", "bash", more).await;
    let checkout = dir.join("org-checkout");
    git(&repo, &["worktree", "add", "-q", checkout.to_str().expect("a path"), "org"]);
    let refused = call(&mut client, &mut view, "mei", "tree_land", r#"{"onto":"org"}"#).await;
    assert!(refused.contains("org is checked out in"), "{refused}");
    assert_eq!(git(&repo, &["rev-parse", "org"]), theirs);
    assert_eq!(git(&tree, &["rev-parse", "HEAD~"]), theirs, "rebased onto org there");
    git(&repo, &["worktree", "remove", "--force", checkout.to_str().expect("a path")]);

    // A branch of her own there comes home with the landing.
    call(
        &mut client,
        &mut view,
        "mei",
        "bash",
        r#"{"command":"git branch spike && git checkout -q spike && echo spike > s.txt && git add s.txt && git -c user.name=T -c user.email=t@t commit -qm spike && git checkout -q home/mei"}"#,
    )
    .await;
    let spike = git(&tree, &["rev-parse", "spike"]);
    let landed = call(&mut client, &mut view, "mei", "tree_land", r#"{"onto":"org"}"#).await;
    assert!(landed.starts_with("Landed 1 commit on org"), "{landed}");
    assert!(landed.contains("refs/claktory/fetched/mei/: spike"), "{landed}");
    assert_eq!(git(&repo, &["rev-parse", "refs/claktory/fetched/mei/spike"]), spike);
    assert_eq!(git(&repo, &["for-each-ref", "--format=%(refname)", "refs/claktory/fetched/mei/"]), "refs/claktory/fetched/mei/spike");
    let fsck = git(&repo, &["fsck", "--no-progress", "--connectivity-only"]);
    assert!(!fsck.contains("missing"), "{fsck}");

    // One she deletes there goes here too; one made when she comes home
    // comes with her.
    call(&mut client, &mut view, "mei", "bash", r#"{"command":"git branch -D spike && git branch later"}"#).await;
    call(&mut client, &mut view, "mei", "bash", r#"{"command":"git checkout -q later && echo later > l.txt && git add l.txt && git -c user.name=T -c user.email=t@t commit -qm later && git checkout -q home/mei"}"#).await;
    let later = git(&tree, &["rev-parse", "later"]);
    apply_request(&mut client, &mut view, place("mei", "")).await;
    view.follow(&mut client, |view| view.agent("mei").computer_id.is_empty() && view.agent("mei").placement.is_none()).await;
    assert_eq!(
        git(&repo, &["for-each-ref", "--format=%(refname) %(objectname)", "refs/claktory/fetched/mei/"]),
        format!("refs/claktory/fetched/mei/later {later}")
    );
    assert_eq!(git(&repo, &["rev-parse", "org"]), git(&repo, &["rev-parse", "home/mei"]), "her branch came home at org's tip");
    assert!(!tree.exists(), "her checkout there went with her");
    let repos = there.join("repos");
    let bare = std::fs::read_dir(&repos).expect("repos").flatten().next().expect("the project's repository stays").path();
    assert_eq!(git(&bare, &["branch", "--list", "home/mei"]), "", "her branch there went with her");
}

/// An agent on another computer saves a key it makes there as a new
/// secret: its command's output goes home on the call's stream alone (never
/// into what she sees, a log or a file there or here but the vault), the
/// secret is hers alone, and History says which computer it came from. Only
/// in the foreground, as here.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_on_another_computer_saves_a_key_it_makes_there_and_only_the_vault_holds_it() {
    const MADE: &str = "nk-864192-296295";
    const MAKE: &str = "printf 'nk-%s-%s' $((123456*7)) $((98765*3))";
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    factory.set_vault_passphrase_cost("argon2id m=1024 t=1 p=1");
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (_there, _running) = joined(&factory, &mut client, &mut view, &dir, "Build box").await;
    let create = Request::CreateAgent(v1::CreateAgent {
        name: "Mei".into(),
        model: MODEL.into(),
        effort: "off".into(),
        computer_id: "build-box".into(),
        ..Default::default()
    });
    assert!(matches!(apply_request(&mut client, &mut view, create).await, Body::Ack(_)));
    let secret = v1::CreateSecret {
        name: "Google Cloud".into(),
        entries: vec![v1::SecretEntry { variable: "GOOGLE_TOKEN".into(), value: VALUE.into(), file: false }],
        ..Default::default()
    };
    assert!(!matches!(apply_request(&mut client, &mut view, Request::CreateSecret(secret)).await, Body::Error(_)));
    let secrets = |view: &View| view.workspace.vault.clone().expect("vault").secrets;
    let id = secrets(&view).into_iter().find(|secret| secret.name == "Google Cloud").expect("kept").id;
    let grant = Request::GrantSecret(v1::GrantSecret { id, agent_id: "mei".into(), proof: None, fill_only: false });
    assert!(!matches!(apply_request(&mut client, &mut view, grant).await, Body::Error(_)));
    let save = |background: bool| {
        serde_json::json!({
            "command": format!("echo \"made $({MAKE})\" >&2; {MAKE}"),
            "secrets": ["Google Cloud"],
            "run_in_background": background,
            "save_as": {"name": "Play deploy key", "variable": "PLAY_KEY", "description": "The Play deploy key, made with Google Cloud owner."},
        })
        .to_string()
    };

    let refused = call(&mut client, &mut view, "mei", "bash", &save(true)).await;
    assert!(refused.contains("runs in the foreground only"), "{refused}");
    let said = call(&mut client, &mut view, "mei", "bash", &save(false)).await;
    assert!(
        said.starts_with(&format!(
            "Saved the command's output ({} bytes) as the secret Play deploy key, which sets PLAY_KEY; it's granted to you alone.",
            MADE.len()
        )),
        "{said}"
    );
    assert!(said.contains("It said (stderr):\nmade [secret Play deploy key/PLAY_KEY]"), "{said}");
    let saved = secrets(&view).into_iter().find(|secret| secret.name == "Play deploy key").expect("saved");
    assert_eq!(saved.owner_agent_id, "mei");
    assert_eq!(saved.grants.iter().map(|grant| grant.agent_id.as_str()).collect::<Vec<_>>(), ["mei"]);

    // She uses it there as any other.
    let used = call(&mut client, &mut view, "mei", "bash", r#"{"command": "echo got $PLAY_KEY", "secrets": ["play deploy key"]}"#).await;
    assert!(used.starts_with("got [secret Play deploy key/PLAY_KEY]"), "{used}");
    let again = call(&mut client, &mut view, "mei", "bash", &save(false)).await;
    assert!(again.contains("There's a secret named Play deploy key already"), "checked before it runs: {again}");

    let list = v1::ListNeedsYouHistory { query: String::new(), before_ms: 0, limit: 0 };
    let Body::NeedsYouHistory(history) = apply_request(&mut client, &mut view, Request::ListNeedsYouHistory(list)).await else {
        panic!("history")
    };
    let record = history.records.iter().find(|record| record.kind() == v1::NeedsYouRecordKind::SecretSaved).expect("a record");
    assert_eq!(record.title, "Mei saved Play deploy key, a new secret made with Google Cloud, saved from a command on Build box");

    // No file holds it, there or here, but the vault's, sealed.
    assert_eq!(holding(&dir, MADE), Vec::<String>::new());
    assert!(!format!("{:?}{:?}", view.entries, view.workspace).contains(MADE));
}

fn place(agent: &str, computer: &str) -> Request {
    Request::PlaceAgent(v1::PlaceAgent { agent_id: agent.into(), computer_id: computer.into() })
}

/// An agent that has worked moves to a computer with its checkout (its
/// commits, its changes not committed and its new files) and comes home
/// with what it did there; its task numbers go on from where they were.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_that_has_worked_moves_there_with_its_work_and_comes_home_with_it() {
    let dir = temp_dir();
    let repo = dir.join("site");
    std::fs::create_dir_all(&repo).expect("repo");
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("lib.rs"), "one\n").expect("lib");
    git(&repo, &["add", "."]);
    git(&repo, &[&COMMIT[..], &["commit", "-q", "-m", "start"]].concat());

    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (there, _running) = joined(&factory, &mut client, &mut view, &dir, "Build box").await;
    apply_request(&mut client, &mut view, crate::common::create_project("Site", &repo)).await;
    apply_request(&mut client, &mut view, crate::common::create_agent("site", "Mei", "")).await;
    let tree_on = v1::ExtensionChange { id: "tree".into(), enabled: Some(true), ..Default::default() };
    let update = v1::UpdateAgent { agent_id: "mei".into(), extension: Some(tree_on), ..Default::default() };
    apply_request(&mut client, &mut view, Request::UpdateAgent(update)).await;
    assert!(view.agent("mei").folder_git);

    // At home: a commit on her branch, a change not committed, a new file
    // and a task.
    call(&mut client, &mut view, "mei", "write_file", r#"{"path":"lib.rs","content":"two\n"}"#).await;
    call(&mut client, &mut view, "mei", "bash", r#"{"command":"git -c user.name=T -c user.email=t@t commit -qam two"}"#).await;
    call(&mut client, &mut view, "mei", "write_file", r#"{"path":"lib.rs","content":"three\n"}"#).await;
    call(&mut client, &mut view, "mei", "write_file", r#"{"path":"new.txt","content":"new\n"}"#).await;
    let started = call(&mut client, &mut view, "mei", "bash", r#"{"command":"echo here","run_in_background":true}"#).await;
    assert!(started.starts_with("Started task-1"), "{started}");
    view.follow(&mut client, |view| events(view).iter().any(|line| line.contains("task-1 finished")) && idle(view, "mei")).await;
    let home_tree = dir.join("home/trees/mei/site");
    assert!(home_tree.join(".git").exists());

    // She moves there with all of it.
    let progress = apply_request(&mut client, &mut view, place("mei", "build-box")).await;
    assert!(matches!(&progress, Body::PlacementProgress(progress) if progress.stage() == v1::PlacementStage::Preparing), "{progress:?}");
    view.follow(&mut client, |view| view.agent("mei").computer_id == "build-box" && view.agent("mei").placement.is_none()).await;
    assert!(!home_tree.exists(), "her checkout here went with her");
    let tree = there.join("trees/mei/site");
    let state =
        call(&mut client, &mut view, "mei", "bash", r#"{"command":"pwd; git log -1 --format=%s; git status --porcelain; cat lib.rs"}"#)
            .await;
    assert!(state.starts_with(&format!("{}\ntwo\n M lib.rs\n?? new.txt\nthree", tree.display())), "{state}");
    let started = call(&mut client, &mut view, "mei", "bash", r#"{"command":"echo there","run_in_background":true}"#).await;
    assert!(started.starts_with("Started task-2"), "{started}");
    view.follow(&mut client, |view| events(view).iter().any(|line| line.contains("task-2 finished")) && idle(view, "mei")).await;

    // Not while a task of hers runs.
    let started = call(&mut client, &mut view, "mei", "bash", r#"{"command":"sleep 30","run_in_background":true}"#).await;
    assert!(started.starts_with("Started task-3"), "{started}");
    view.follow(&mut client, |view| view.agent("mei").tasks_running == 1).await;
    let refused = apply_request(&mut client, &mut view, place("mei", "")).await;
    assert!(matches!(&refused, Body::Error(error) if error.message.contains("background tasks running")), "{refused:?}");
    let stop = Request::StopTask(v1::StopTask { agent_id: "mei".into(), task_id: "task-3".into() });
    assert!(matches!(apply_request(&mut client, &mut view, stop).await, Body::Ack(_)));
    view.follow(&mut client, |view| events(view).iter().any(|line| line.contains("task-3 finished")) && idle(view, "mei")).await;

    // She works there, then comes home with it.
    call(&mut client, &mut view, "mei", "write_file", r#"{"path":"there.txt","content":"made there\n"}"#).await;
    apply_request(&mut client, &mut view, place("mei", "")).await;
    view.follow(&mut client, |view| view.agent("mei").computer_id.is_empty() && view.agent("mei").placement.is_none()).await;
    assert!(!tree.exists(), "her checkout there went with her");
    assert_eq!(std::fs::read_to_string(home_tree.join("there.txt")).expect("came home"), "made there\n");
    assert_eq!(std::fs::read_to_string(home_tree.join("lib.rs")).expect("came home"), "three\n");
    assert_eq!(git(&home_tree, &["log", "-1", "--format=%s"]), "two");
    let status = git(&home_tree, &["status", "--porcelain"]);
    assert_eq!(status, "M lib.rs\n?? new.txt\n?? there.txt", "the trimmed status: {status}");
    let pwd = call(&mut client, &mut view, "mei", "bash", r#"{"command":"pwd"}"#).await;
    assert!(
        pwd.lines().next().is_some_and(|line| line.ends_with("trees/mei/site") && !line.starts_with(there.to_str().expect("a path"))),
        "{pwd}"
    );
    let started = call(&mut client, &mut view, "mei", "bash", r#"{"command":"echo home","run_in_background":true}"#).await;
    assert!(started.starts_with("Started task-4"), "{started}");
}

/// An agent whose branch is main's own commit (a fresh one, or one that
/// just landed) moves there and back: with nothing of its own, and with a
/// change not committed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_whose_branch_is_mains_moves_there_and_back() {
    let dir = temp_dir();
    let repo = dir.join("site");
    std::fs::create_dir_all(&repo).expect("repo");
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("lib.rs"), "one\n").expect("lib");
    git(&repo, &["add", "."]);
    git(&repo, &[&COMMIT[..], &["commit", "-q", "-m", "start"]].concat());
    let main = git(&repo, &["rev-parse", "HEAD"]);

    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (there, _running) = joined(&factory, &mut client, &mut view, &dir, "Build box").await;
    apply_request(&mut client, &mut view, crate::common::create_project("Site", &repo)).await;
    apply_request(&mut client, &mut view, crate::common::create_agent("site", "Mei", "")).await;
    let tree_on = v1::ExtensionChange { id: "tree".into(), enabled: Some(true), ..Default::default() };
    let update = v1::UpdateAgent { agent_id: "mei".into(), extension: Some(tree_on), ..Default::default() };
    apply_request(&mut client, &mut view, Request::UpdateAgent(update)).await;
    call(&mut client, &mut view, "mei", "bash", r#"{"command":"true"}"#).await;
    let home_tree = dir.join("home/trees/mei/site");
    assert_eq!(git(&home_tree, &["rev-parse", "HEAD"]), main, "her branch is main's commit");
    let tree = there.join("trees/mei/site");

    for change in [None, Some("two\n")] {
        if let Some(text) = change {
            std::fs::write(home_tree.join("lib.rs"), text).expect("a change");
        }
        apply_request(&mut client, &mut view, place("mei", "build-box")).await;
        view.follow(&mut client, |view| view.agent("mei").placement.is_none() && !view.agent("mei").computer_id.is_empty()).await;
        assert_eq!(view.agent("mei").computer_id, "build-box", "moved: {:?}", view.workspace.alerts);
        assert_eq!(git(&tree, &["rev-parse", "HEAD"]), main);
        assert_eq!(std::fs::read_to_string(tree.join("lib.rs")).expect("there"), change.unwrap_or("one\n"));
        apply_request(&mut client, &mut view, place("mei", "")).await;
        view.follow(&mut client, |view| view.agent("mei").placement.is_none() && view.agent("mei").computer_id.is_empty()).await;
        assert_eq!(git(&home_tree, &["rev-parse", "HEAD"]), main);
        assert_eq!(std::fs::read_to_string(home_tree.join("lib.rs")).expect("home"), change.unwrap_or("one\n"));
    }
}

/// The events the agent got from its monitors.
fn fires(view: &View) -> Vec<String> {
    view.entries
        .iter()
        .filter_map(|entry| match &entry.kind {
            Some(Kind::Event(event)) if event.summary.starts_with('m') => Some(event.text.clone()),
            _ => None,
        })
        .collect()
}

/// Applies what the client hears for a while.
async fn settle(client: &mut Client, view: &mut View, for_ms: u64) {
    let until = tokio::time::Instant::now() + Duration::from_millis(for_ms);
    while let Ok(message) = tokio::time::timeout_at(until, client.receive()).await {
        if let Some(body) = &message.body {
            view.apply(body);
        }
    }
}

fn running(pattern: &str) -> bool {
    std::process::Command::new("pgrep").args(["-f", pattern]).output().is_ok_and(|output| output.status.success())
}

/// An agent on another computer has its monitors there: its check runs
/// there, its files monitor looks at the files there, and its watch's
/// process runs there until it's cancelled.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_on_another_computer_has_its_monitors_there() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    factory.set_monitor_tick(Duration::from_millis(20));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (there, _running) = joined(&factory, &mut client, &mut view, &dir, "Build box").await;
    let create = Request::CreateAgent(v1::CreateAgent {
        name: "Mei".into(),
        model: MODEL.into(),
        effort: "off".into(),
        computer_id: "build-box".into(),
        ..Default::default()
    });
    assert!(matches!(apply_request(&mut client, &mut view, create).await, Body::Ack(_)));
    let folder = there.join("workspace");
    std::fs::create_dir_all(folder.join("docs")).expect("docs");

    let add = r#"{"monitors":[
        {"name":"flag","prompt":"The flag is up.","when":{"check":"test -f flag && pwd","every":"30s"}},
        {"name":"docs","prompt":"Read the new docs.","when":{"files":["docs/"],"glob":"*.md"}},
        {"name":"log","prompt":"Look at the errors.","when":{"watch":"echo ok; echo ERROR one; sleep 71.37","match":"ERROR"}}]}"#;
    call(&mut client, &mut view, "mei", "monitors_add", &add.replace('\n', "")).await;
    // Its files monitor's first look there is what it compares with.
    let baseline = home(&dir).agent_dir("mei").join("monitors/m2.files.json");
    for _ in 0..100 {
        if baseline.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        factory.advance_monitor_clock(Duration::from_secs(2));
    }
    assert!(baseline.exists());
    // A file there named with her secret's value isn't named to her.
    let secret = v1::CreateSecret {
        name: "Token".into(),
        entries: vec![v1::SecretEntry { variable: "TOKEN".into(), value: VALUE.into(), file: false }],
        ..Default::default()
    };
    assert!(!matches!(apply_request(&mut client, &mut view, Request::CreateSecret(secret)).await, Body::Error(_)));
    let id = view.workspace.vault.as_ref().and_then(|vault| vault.secrets.first()).expect("kept").id.clone();
    let grant = Request::GrantSecret(v1::GrantSecret { id, agent_id: "mei".into(), proof: None, fill_only: false });
    assert!(!matches!(apply_request(&mut client, &mut view, grant).await, Body::Error(_)));
    std::fs::write(folder.join("flag"), "").expect("flag");
    std::fs::write(folder.join("docs/guide.md"), "hi").expect("guide");
    std::fs::write(folder.join(format!("docs/{VALUE}.md")), "hi").expect("named");
    for _ in 0..6 {
        tokio::time::sleep(Duration::from_millis(150)).await;
        factory.advance_monitor_clock(Duration::from_secs(10));
    }
    for _ in 0..40 {
        if fires(&view).len() >= 3 && idle(&view, "mei") {
            break;
        }
        settle(&mut client, &mut view, 200).await;
        factory.advance_monitor_clock(Duration::from_secs(10));
    }
    let texts = fires(&view);
    if texts.len() < 3 {
        let list = call(&mut client, &mut view, "mei", "monitors_list", r#"{"all":true}"#).await;
        panic!("fires: {texts:?}\nlist: {list}");
    }
    let flag = format!("Monitor m1 \"flag\" fired (check succeeded; fire 1, now done).\nOutput (end):\n{}", folder.display());
    assert!(texts.iter().any(|text| text.starts_with(&flag)), "its check ran there: {texts:?}");
    let created = format!("Monitor m2 \"docs\" fired (files changed; fire 1).\nCreated: {}", folder.join("docs/guide.md").display());
    assert!(texts.iter().any(|text| text.starts_with(&created)), "{texts:?}");
    assert!(!texts.iter().any(|text| text.contains(VALUE)), "{texts:?}");
    let log = there.join("agents/mei/monitors/m3.log");
    let watched = format!("Monitor m3 \"log\" fired (1 new line matching \"ERROR\"; fire 1).\nERROR one\nFull log: {}", log.display());
    assert!(texts.iter().any(|text| text.starts_with(&watched)), "{texts:?}");
    assert!(running("sleep 71.37"));
    assert!(!home(&dir).agent_dir("mei").join("monitors/m3.log").exists(), "nothing of it here");

    call(&mut client, &mut view, "mei", "monitors_change", r#"{"changes":[{"id":"m3","action":"cancel"}]}"#).await;
    for _ in 0..50 {
        if !running("sleep 71.37") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(!running("sleep 71.37"), "cancelling stops its process there");
}

fn card(view: &View, id: &str) -> v1::AskPerson {
    view.entries
        .iter()
        .find_map(|entry| match &entry.kind {
            Some(Kind::AskPerson(ask)) if ask.id == id => Some(ask.clone()),
            _ => None,
        })
        .expect("the card")
}

/// The files of an agent on another computer are read there: what it
/// shows, the paths it names, a review card's file (followed there), and
/// the files the person attaches, copied there for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_on_another_computer_has_its_files_read_there() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    factoryd::review_watch::set_times_for_test(&factory, Duration::from_millis(50), Duration::from_millis(400));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (there, _running) = joined(&factory, &mut client, &mut view, &dir, "Build box").await;
    let create = Request::CreateAgent(v1::CreateAgent {
        name: "Mei".into(),
        model: MODEL.into(),
        effort: "off".into(),
        computer_id: "build-box".into(),
        ..Default::default()
    });
    assert!(matches!(apply_request(&mut client, &mut view, create).await, Body::Ack(_)));
    let folder = there.join("workspace");
    std::fs::create_dir_all(&folder).expect("her folder");
    std::fs::write(folder.join("report.md"), "# Report\n\nFirst draft.\n").expect("the report");

    // What she shows is her file there; the worker's own files aren't hers.
    let report = folder.join("report.md");
    let shown = call(&mut client, &mut view, "mei", "show", r#"{"path":"report.md"}"#).await;
    assert!(shown.starts_with(&format!("Showing {}", report.display())), "{shown}");
    let key = there.join("key");
    let refused = call(&mut client, &mut view, "mei", "show", &format!(r#"{{"path":"{}"}}"#, key.display())).await;
    assert!(refused.contains("isn't in a folder of this computer's agents"), "{refused}");

    // The person's viewer reads it there, and nothing of the worker's own.
    let read = |path: &Path| {
        Request::ReadFile(v1::ReadFile { path: path.display().to_string(), computer_id: "build-box".into(), ..Default::default() })
    };
    let Body::FileContent(content) = client.request(read(&report)).await.body else { panic!("expected FileContent") };
    assert_eq!((content.error.as_str(), content.data.as_slice()), ("", b"# Report\n\nFirst draft.\n".as_slice()));
    let Body::FileContent(content) = client.request(read(&key)).await.body else { panic!("expected FileContent") };
    assert!(content.data.is_empty() && content.error.contains("isn't in a folder of this computer's agents"), "{content:?}");

    // A voice note of hers plays from a copy made there, with its waveform.
    if crate::common::in_a_sandbox() {
        eprintln!("inside a sandbox the decoder can't shut itself in: the voice note isn't checked");
    } else {
        let opus = include_bytes!("../fixtures/sound/tone.opus");
        let voice = folder.join("voice.ogg");
        std::fs::write(&voice, opus).expect("her voice note");
        let sound = |offset: u64, max_bytes: u64| {
            Request::ReadFile(v1::ReadFile {
                path: voice.display().to_string(),
                computer_id: "build-box".into(),
                playable: true,
                waveform: true,
                offset,
                max_bytes,
                ..Default::default()
            })
        };
        let Body::FileContent(first) = client.request(sound(0, 1000)).await.body else { panic!("expected FileContent") };
        assert_eq!((first.error.as_str(), first.preview()), ("", v1::FilePreview::Made), "{first:?}");
        assert!(matches!(first.mime.as_str(), "audio/mp4" | "audio/wav"), "{}", first.mime);
        assert_eq!((first.original_size, first.data.len()), (opus.len() as u64, 1000));
        assert!(first.duration_ms.abs_diff(1000) < 30 && !first.waveform.is_empty(), "{first:?}");
        let Body::FileContent(next) = client.request(sound(1000, 1000)).await.body else { panic!("expected FileContent") };
        assert_eq!((next.offset, next.sha256.as_str(), next.size), (1000, first.sha256.as_str(), first.size));
    }

    // The paths she names are found there.
    let resolve = Request::ResolveAgentPaths(v1::ResolveAgentPaths {
        agent_id: "mei".into(),
        paths: vec!["report.md".into(), "missing.md".into(), key.display().to_string()],
    });
    let Body::AgentPaths(found) = client.request(resolve).await.body else { panic!("expected AgentPaths") };
    let found: Vec<(String, v1::AgentPathKind)> = found.paths.iter().map(|path| (path.path.clone(), path.kind())).collect();
    let missing = (String::new(), v1::AgentPathKind::Missing);
    assert_eq!(found, [(report.display().to_string(), v1::AgentPathKind::File), missing.clone(), missing]);

    // A review card of hers follows its file there.
    let said = call(&mut client, &mut view, "mei", "ask_person", r#"{"title":"Review the report","body":"B","review":"report.md"}"#).await;
    let (_, rest) = said.split_once("Its id is ").expect("an id");
    let id = rest.split(':').next().expect("the id").to_owned();
    assert_eq!(card(&view, &id).revision, 1);
    std::fs::write(&report, "# Report\n\nSecond draft.\n").expect("saved");
    view.follow(&mut client, |view| card(view, &id).revision == 2).await;
    assert!(card(&view, &id).update_note.starts_with("This file changed since Mei asked."));

    // A file the person attaches is copied there, and she reads it there.
    let attachment = crate::uploads::upload(&mut client, "u1", "mei", "notes.txt", b"attached", "text/plain").await;
    let message =
        v1::SendMessage { agent_id: "mei".into(), text: "Read this.".into(), attachments: vec![attachment.clone()], ..Default::default() };
    apply_request(&mut client, &mut view, Request::SendMessage(message)).await;
    let uploads = there.join("agents/mei/uploads");
    view.follow(&mut client, |view| idle(view, "mei")).await;
    let copies: Vec<PathBuf> = std::fs::read_dir(&uploads)
        .expect("her uploads there")
        .flatten()
        .flat_map(|day| std::fs::read_dir(day.path()).expect("a day").flatten().map(|file| file.path()))
        .collect();
    assert_eq!(copies.len(), 1, "{copies:?}");
    assert_eq!(std::fs::read(&copies[0]).expect("the copy"), b"attached");
    let sent = view
        .entries
        .iter()
        .find_map(|entry| match &entry.kind {
            Some(Kind::User(user)) if user.text == "Read this." => Some(user.clone()),
            _ => None,
        })
        .expect("her message");
    assert_eq!(sent.attachments[0].path, attachment.path, "the person's own message shows the file here");
    let Body::FileContent(content) = client.request(read(Path::new(&attachment.path))).await.body else { panic!("expected FileContent") };
    assert_eq!((content.error.as_str(), content.data.as_slice()), ("", b"attached".as_slice()), "read here, with her computer named");
    let kept = holding(&home(&dir).agent_dir("mei"), &copies[0].display().to_string());
    assert!(!kept.is_empty(), "her conversation names the copy there");
}

/// Mei, made on `computer` (its id).
async fn made_there(client: &mut Client, view: &mut View, computer: &str) {
    let create = Request::CreateAgent(v1::CreateAgent {
        name: "Mei".into(),
        model: MODEL.into(),
        effort: "off".into(),
        computer_id: computer.into(),
        ..Default::default()
    });
    assert!(matches!(apply_request(client, view, create).await, Body::Ack(_)));
}

/// While Claktory contains agents' commands, a computer that can't contain
/// them shows why and runs none of an agent's there, and no agent moves
/// there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_computer_that_cant_contain_commands_runs_none_of_an_agents_while_claktory_contains_them() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (there, _running) = joined(&factory, &mut client, &mut view, &dir, "Build box").await;
    made_there(&mut client, &mut view, "build-box").await;
    factoryd::sandbox::worker_namespace_refused_for_test(&there, true);

    factoryd::sandbox::turn_on_for_test(&factory);
    view.follow(&mut client, |view| {
        computer(view, "build-box").is_some_and(|computer| computer.problem() == v1::ComputerProblem::NoContainment)
    })
    .await;
    let refused = call(&mut client, &mut view, "mei", "bash", r#"{"command":"touch ran"}"#).await;
    assert!(refused.contains("Build box can't contain agents' commands"), "{refused}");
    assert!(!there.join("workspace/ran").exists(), "it ran");
    let kai = Request::CreateAgent(v1::CreateAgent { name: "Kai".into(), model: MODEL.into(), effort: "off".into(), ..Default::default() });
    assert!(matches!(apply_request(&mut client, &mut view, kai).await, Body::Ack(_)));
    let place = Request::PlaceAgent(v1::PlaceAgent { agent_id: "kai".into(), computer_id: "build-box".into() });
    assert!(
        matches!(apply_request(&mut client, &mut view, place).await, Body::Error(error) if error.message.contains("can't contain agents' commands"))
    );
}

/// Turned on, containment reaches a worker at once: a task of an agent's
/// that runs there uncontained stops, and the agent hears why.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn containment_turned_on_stops_an_agents_uncontained_task_on_another_computer() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (_there, _running) = joined(&factory, &mut client, &mut view, &dir, "Build box").await;
    made_there(&mut client, &mut view, "build-box").await;
    let started = call(&mut client, &mut view, "mei", "bash", r#"{"command":"sleep 300","run_in_background":true}"#).await;
    assert!(started.starts_with("Started task-1"), "{started}");
    view.follow(&mut client, |view| view.agent("mei").tasks_running == 1).await;

    factoryd::sandbox::turn_on_for_test(&factory);
    view.follow(&mut client, |view| {
        events(view).iter().any(|line| line.contains("task-1 finished (stopped by Claktory, which now contains agents' commands"))
            && idle(view, "mei")
    })
    .await;
    assert_eq!(view.agent("mei").tasks_running, 0);
}

/// The file a pane of `node` shows, and the computer it's on.
fn panes(node: Option<&v1::ViewNode>) -> Vec<(String, String)> {
    match node.and_then(|node| node.node.as_ref()) {
        Some(v1::view_node::Node::Leaf(leaf)) if !leaf.path.is_empty() => vec![(leaf.computer_id.clone(), leaf.path.clone())],
        Some(v1::view_node::Node::Split(split)) => split.children.iter().flat_map(|child| panes(Some(child))).collect(),
        _ => Vec::new(),
    }
}

fn threads_of(path: &Path, computer: &str) -> Request {
    Request::ListThreads(v1::ListThreads { path: path.display().to_string(), computer_id: computer.into() })
}

/// Comments on a file of an agent on another computer: placed on it as
/// read there, following it as it changes there, a change the person
/// accepts written there, the agent's own comments there, and nothing
/// placed again while that computer is offline.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn comments_on_a_file_on_another_computer_are_read_and_changed_there() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    on_this_machine(&mut client, &mut view).await;
    let (there, running) = joined(&factory, &mut client, &mut view, &dir, "Build box").await;
    let create = Request::CreateAgent(v1::CreateAgent {
        name: "Mei".into(),
        model: MODEL.into(),
        effort: "off".into(),
        computer_id: "build-box".into(),
        ..Default::default()
    });
    assert!(matches!(apply_request(&mut client, &mut view, create).await, Body::Ack(_)));
    let on = v1::ExtensionChange { id: "comments".into(), enabled: Some(true), ..Default::default() };
    let update = v1::UpdateAgent { agent_id: "mei".into(), extension: Some(on), ..Default::default() };
    apply_request(&mut client, &mut view, Request::UpdateAgent(update)).await;
    let folder = there.join("workspace");
    std::fs::create_dir_all(&folder).expect("her folder");
    let essay = folder.join("essay.txt");
    std::fs::write(&essay, "one\ntwo\nthree\n").expect("the essay");

    // What she shows is in a pane that names her computer.
    call(&mut client, &mut view, "mei", "show", r#"{"path":"essay.txt"}"#).await;
    let shown = (String::from("build-box"), essay.display().to_string());
    assert_eq!(panes(view.agent("mei").layout.as_ref()), [shown]);

    // The person comments on it there, suggesting a change.
    let read = Request::ReadFile(v1::ReadFile { path: essay.display().to_string(), computer_id: "build-box".into(), ..Default::default() });
    let Body::FileContent(content) = client.request(read).await.body else { panic!("expected FileContent") };
    let selector = serde_json::json!({"type": "TextQuoteSelector", "exact": "two", "prefix": "one\n", "suffix": "\nthree"});
    let comment = v1::CreateThread {
        agent_id: "mei".into(),
        path: essay.display().to_string(),
        computer_id: "build-box".into(),
        kind: "text".into(),
        version_sha256: content.sha256.clone(),
        selectors: vec![v1::Selector { json: selector.to_string() }],
        body: "Shorter?".into(),
        suggestion: Some("2".into()),
        ..Default::default()
    };
    let Body::Thread(made) = client.request(Request::CreateThread(comment.clone())).await.body else { panic!("expected the thread") };
    assert_eq!(std::fs::read_to_string(&essay).expect("the essay"), "one\ntwo\nthree\n");
    let source = made.source.clone().expect("placed");
    assert_eq!((made.computer_id.as_str(), source.exact.as_str(), source.first_line), ("build-box", "two", 2));
    let Body::ThreadList(here) = client.request(threads_of(&essay, "")).await.body else { panic!("expected threads") };
    assert!(here.threads.is_empty(), "the same path on this computer is another file");
    let inked = v1::CreateThread { ink: Some(v1::InkItem::default()), ..comment };
    let Body::Error(refused) = client.request(Request::CreateThread(inked)).await.body else { panic!("ink there is refused") };
    assert_eq!(refused.message, "Drawing on files on another computer isn't available yet.");

    // Changed there, every device hears of it, and the thread follows.
    std::fs::write(&essay, "zero\none\ntwo\nthree\n").expect("changed");
    let mut heard = false;
    let moved = loop {
        let message = client.receive().await;
        match message.body {
            Some(Body::FileChanged(changed)) if changed.computer_id == "build-box" && changed.path == essay.display().to_string() => {
                heard = true;
            }
            Some(Body::ThreadList(list)) if list.computer_id == "build-box" && heard => break list,
            Some(body) => view.apply(&body),
            None => {}
        }
    };
    assert_eq!(moved.threads[0].source.as_ref().map(|source| source.first_line), Some(3));

    let mut other = Client::connect(addr).await.0;
    let (written, wrote) = tokio::sync::oneshot::channel();
    let (resume, finish) = std::sync::mpsc::channel();
    factory.after_remote_suggestion_write_for_test(move || {
        let _ = written.send(());
        tokio::task::block_in_place(|| finish.recv_timeout(WAIT)).expect("finish deciding");
    });
    let accept = v1::DecideSuggestion { thread_id: made.id.clone(), accept: true, ..Default::default() };
    let reject = Request::DecideSuggestion(v1::DecideSuggestion { accept: false, ..accept.clone() });
    let delete = Request::DeleteComment(v1::DeleteComment { comment_id: made.comments[0].id.clone() });
    let reattach = Request::ReattachThread(v1::ReattachThread {
        thread_id: made.id.clone(),
        kind: "text".into(),
        version_sha256: moved.version_sha256,
        selectors: made.selectors.clone(),
    });
    let accept = client.request(Request::DecideSuggestion(accept));
    let try_to_change = async {
        tokio::time::timeout(WAIT, wrote).await.expect("worker wrote in time").expect("worker wrote");
        assert_eq!(std::fs::read_to_string(&essay).expect("the essay"), "zero\none\n2\nthree\n");
        let mut replies = Vec::new();
        for request in [reject.clone(), delete, reattach] {
            replies.push(other.request(request).await.body);
        }
        resume.send(()).expect("resume the accept");
        replies
    };
    let (accepted, competing) = tokio::join!(accept, try_to_change);
    assert!(matches!(accepted.body, Body::Ack(_)), "{:?}", accepted.body);
    for reply in competing {
        assert!(matches!(&reply, Body::Error(error) if error.message.contains("being decided")), "{reply:?}");
    }
    let rejected = other.request(reject).await.body;
    assert!(matches!(&rejected, Body::Error(error) if error.message.contains("already accepted or rejected")), "{rejected:?}");
    let Body::ThreadList(listed) = other.request(threads_of(&essay, "build-box")).await.body else { panic!("expected threads") };
    assert_eq!(listed.threads[0].suggestion.as_ref().map(v1::Suggestion::decision), Some(v1::SuggestionDecision::Accepted));

    let said = call(
        &mut client,
        &mut view,
        "mei",
        "comments_suggest",
        r#"{"path":"essay.txt","quote":{"exact":"three"},"replacement":"3","body":"Last line."}"#,
    )
    .await;
    assert_eq!(std::fs::read_to_string(&essay).expect("the essay"), "zero\none\n2\nthree\n");
    assert!(said.contains(&essay.display().to_string()) && said.contains("(t-2)"), "{said}");
    let Body::ThreadList(listed) = client.request(threads_of(&essay, "build-box")).await.body else { panic!("expected threads") };
    let hers = listed.threads.iter().find(|thread| thread.id == "t-2").expect("hers");
    assert_eq!((hers.computer_id.as_str(), hers.source.as_ref().map(|source| source.first_line)), ("build-box", Some(4)));

    // Offline, nothing moves, and asking says why.
    running.abort();
    let _ = running.await;
    factoryd::computers::drop_link_for_test(&factory, "build-box");
    view.follow(&mut client, |view| computer(view, "build-box").is_some_and(|computer| computer.state() != v1::ComputerState::Connected))
        .await;
    std::fs::write(&essay, "three\n").expect("changed while offline");
    let Body::Error(away) = client.request(threads_of(&essay, "build-box")).await.body else { panic!("expected an error") };
    assert!(
        away.message.starts_with("Build box is offline, so its files' comments can't be read now."),
        "{}",
        away.message
    );
    let reply = v1::ReplyThread { thread_id: "t-2".into(), body: "Agreed.".into(), ..Default::default() };
    let replied = client.request(Request::ReplyThread(reply)).await;
    assert!(matches!(replied.body, Body::Ack(_)), "{:?}", replied.body);
    let list = replied.events.iter().find_map(|event| match &event.body {
        Some(Body::ThreadList(list)) if list.computer_id == "build-box" => Some(list.clone()),
        _ => None,
    });
    let hers = list.as_ref().and_then(|list| list.threads.iter().find(|thread| thread.id == "t-2")).expect("hers, sent");
    assert_eq!((hers.anchor(), hers.source.as_ref().map(|source| source.first_line)), (v1::AnchorState::Anchored, Some(4)));
    let accept = v1::DecideSuggestion { thread_id: hers.id.clone(), accept: true, ..Default::default() };
    let failed = client.request(Request::DecideSuggestion(accept.clone())).await.body;
    assert!(
        matches!(&failed, Body::Error(error) if error.message.starts_with("Build box is offline, so its files' comments can't change now.")),
        "{failed:?}"
    );
    let reject = v1::DecideSuggestion { accept: false, ..accept };
    client.ok(Request::DecideSuggestion(reject)).await;
    assert_eq!(std::fs::read_to_string(&essay).expect("the essay"), "three\n");
}
