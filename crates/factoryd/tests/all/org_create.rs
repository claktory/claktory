//! An admin agent asks to create an organization (org_create): a card the
//! person approves, bound to what it shows and to the starter file's
//! contents. The agent names only the file's path; anything that isn't a
//! starter file makes no card and says one fixed thing; the door's claim
//! is never on the card, in the conversation or in History; approved, the
//! file goes into the vault and only then is the agent's file deleted.

use std::path::Path;
use std::time::Duration;

use factory_protocol::v1::{self, DecideOrgCreateAction as Action, OrgCreateState as State, client_message::Body as Request, entry::Kind, server_message::Body};
use serde_json::json;

use crate::common::{Client, MODEL, View, apply_request, create_agent, send_message, start, temp_dir};

const KEY_A: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";
const CLAIM: &str = "Y2xhaW0tdGhhdC1tdXN0LW5ldmVyLXNob3ctYW55d2hlcmU";

fn starter(name: &str) -> String {
    json!({
        "v": 1,
        "kind": "claktory org starter",
        "name": name,
        "door": {"v": 1, "link": "https://acme.example/join", "relays": ["https://relay.acme.example/"], "lookup": "https://door.acme.example/o/1/pkarr", "door": "https://door.acme.example/o/1/door/", "claim": CLAIM},
        "google": {"client_ids": ["1.apps.googleusercontent.com"]},
        "admins": ["leo@acme.example"],
        "admission": {"emails": [], "domains": ["acme.example"]}
    })
    .to_string()
}

/// The fakes on the agents' PATH: `ssh -G` resolves to `host`, and
/// `ssh-keyscan` shows KEY_A for it; any other ssh succeeds, noted in
/// ssh.log.
fn fakes(tools: &Path, capture: &Path, host: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(tools).expect("tools");
    let known = capture.join("known_hosts");
    std::fs::write(&known, "").expect("known_hosts");
    let g = format!(
        "user me\nhostname {host}\nport 22\nuserknownhostsfile {}\nglobalknownhostsfile /nonexistent/ssh_known_hosts\n",
        known.display()
    );
    std::fs::write(capture.join("g"), g).expect("resolves");
    std::fs::write(capture.join("keys"), format!("{host} ssh-ed25519 {KEY_A}\n")).expect("shows");
    let cap = capture.display();
    let ssh = format!("#!/bin/sh\nif [ \"$1\" = -G ]; then cat '{cap}/g'; exit 0; fi\necho \"$@\" >> '{cap}/ssh.log'\ncat > /dev/null\nexit 0\n");
    let keyscan = format!("#!/bin/sh\ncat '{cap}/keys'\n");
    for (name, script) in [("ssh", ssh), ("ssh-keyscan", keyscan)] {
        std::fs::write(tools.join(name), script).expect("the fake");
        std::fs::set_permissions(tools.join(name), std::fs::Permissions::from_mode(0o755)).expect("runs");
    }
}

fn idle(view: &View, agent: &str) -> bool {
    let agent = view.agent(agent);
    agent.status() == v1::AgentStatus::Idle && agent.queued_messages == 0
}

/// What `agent`'s call of `tool` with `args` answered.
async fn call(client: &mut Client, view: &mut View, agent: &str, tool: &str, args: serde_json::Value) -> String {
    apply_request(client, view, Request::SelectAgent(v1::SelectAgent { agent_id: agent.into() })).await;
    let before = view.entries.len();
    apply_request(client, view, send_message(agent, &format!("call {tool} {args}"))).await;
    let answered = |view: &View| {
        let entries = &view.entries[before.min(view.entries.len())..];
        let (at, output) = entries.iter().enumerate().find_map(|(at, entry)| match &entry.kind {
            Some(Kind::ToolCall(call)) if call.name == tool => Some((at, call.output.clone())),
            _ => None,
        })?;
        entries[at + 1..].iter().any(|entry| matches!(entry.kind, Some(Kind::Assistant(_)))).then_some(output)
    };
    view.follow(client, |view| answered(view).is_some() && idle(view, agent)).await;
    answered(view).expect("a tool call")
}

fn card(view: &View) -> Option<(u64, v1::OrgCreateRequest)> {
    view.entries.iter().rev().find_map(|entry| match &entry.kind {
        Some(Kind::OrgCreateRequest(card)) => Some((entry.seq, card.clone())),
        _ => None,
    })
}

fn decide(seq: u64, action: Action, digest: &str) -> v1::DecideOrgCreate {
    v1::DecideOrgCreate { agent_id: "rivet".into(), seq, action: action.into(), digest: digest.into(), ..Default::default() }
}

fn error(reply: &Body) -> String {
    match reply {
        Body::Error(error) => error.message.clone(),
        other => panic!("expected an error, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_organization_is_asked_for_from_a_starter_file_that_only_claktory_reads() {
    let dir = temp_dir();
    let capture = temp_dir();
    let (addr, factory) = start(&dir).await;
    fakes(&factoryd::update::tools_dir(factory.home()), &capture, "box.local");
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let rivet = v1::UpdateAgent { agent_id: "rivet".into(), model: Some(MODEL.into()), effort: Some("off".into()), ..Default::default() };
    apply_request(&mut client, &mut view, Request::UpdateAgent(rivet)).await;

    // Anything that isn't a starter file: no card, one fixed answer, the
    // file left as it was.
    let key = capture.join("id_ed25519");
    std::fs::write(&key, "-----BEGIN OPENSSH PRIVATE KEY-----\nsecret\n").expect("a key");
    let refused = call(&mut client, &mut view, "rivet", "org_create", json!({"servers": ["box"], "starter": key.display().to_string(), "reason": "x"})).await;
    assert_eq!(refused, "That isn't a starter file.");
    assert!(card(&view).is_none() && key.exists());
    let link = capture.join("link.json");
    let real = capture.join("acme-claktory-starter.json");
    std::fs::write(&real, starter("Acme")).expect("starter");
    std::os::unix::fs::symlink(&real, &link).expect("link");
    let refused = call(&mut client, &mut view, "rivet", "org_create", json!({"servers": ["box"], "starter": link.display().to_string(), "reason": "x"})).await;
    assert_eq!(refused, "That isn't a starter file.", "never through a link");
    assert!(card(&view).is_none());
    let two = json!({"servers": ["box", "box2"], "starter": real.display().to_string(), "reason": "x"});
    let refused = call(&mut client, &mut view, "rivet", "org_create", two).await;
    assert_eq!(refused, "Start with one server; add the others from the organization once it runs.");
    assert!(card(&view).is_none() && real.exists(), "nothing asked, nothing pinned");

    // A starter file: the card shows the organization and the server, and
    // the agent is told only that it's open.
    let asked = call(&mut client, &mut view, "rivet", "org_create", json!({"servers": ["box"], "starter": real.display().to_string(), "reason": "set up Acme"})).await;
    assert!(asked.starts_with("Asked") && !asked.contains("Acme") && !asked.contains("leo@"), "{asked}");
    let (seq, shown) = card(&view).expect("the card");
    assert_eq!(shown.state(), State::Pending);
    assert_eq!(
        (shown.org_name.as_str(), shown.link_host.as_str(), shown.door_host.as_str(), shown.first_admin.as_str()),
        ("Acme", "acme.example", "door.acme.example", "leo@acme.example")
    );
    assert_eq!(shown.admission_domains, ["acme.example"]);
    assert_eq!((shown.relay_hosts.as_slice(), shown.lookup_host.as_str()), (["relay.acme.example".to_owned()].as_slice(), "door.acme.example"));
    assert_eq!(shown.starter_file_name, "acme-claktory-starter.json");
    assert_eq!((shown.servers.len(), shown.servers[0].ssh_host.as_str(), shown.org_server.as_str()), (1, "box.local", "box"));
    assert!(!shown.starter_missing && !shown.starter_from_device);
    assert!(!format!("{:?}", view.entries).contains(CLAIM), "the claim is nowhere in the conversation");
    let approve = Request::DecideOrgCreate(decide(seq, Action::Approve, &shown.digest));
    assert!(factoryd::authority::test_person_may_for_tests(&factory, &approve).await.is_err(), "the person's alone");

    // The file changed since the card was read: the approval is refused and
    // the card shows what it is now.
    std::fs::write(&real, starter("Acme Corp")).expect("changed");
    let reply = apply_request(&mut client, &mut view, Request::DecideOrgCreate(decide(seq, Action::Approve, &shown.digest))).await;
    assert!(error(&reply).contains("This changed since you read it"), "{reply:?}");
    view.follow(&mut client, |view| card(view).is_some_and(|(_, now)| now.org_name == "Acme Corp")).await;
    let (_, now) = card(&view).expect("the card");
    assert_ne!(now.digest, shown.digest);

    // Another file chosen on a device: the card is redrawn from it, and
    // approving it leaves the agent's file where it is.
    let chosen = v1::DecideOrgCreate { starter: starter("Acme Two").into_bytes(), starter_name: "/Users/x/Desktop/two.json".into(), ..decide(seq, Action::ChooseStarter, "") };
    assert!(matches!(apply_request(&mut client, &mut view, Request::DecideOrgCreate(chosen)).await, Body::Ack(_)));
    view.follow(&mut client, |view| card(view).is_some_and(|(_, now)| now.org_name == "Acme Two")).await;
    let (_, two) = card(&view).expect("the card");
    assert!(two.starter_from_device);
    assert_eq!(two.starter_file_name, "two.json");
    let kept: Vec<u8> = ["factory.db", "factory.db-wal"]
        .iter()
        .flat_map(|file| std::fs::read(factory.home().root().join(file)).unwrap_or_default())
        .collect();
    assert!(!kept.is_empty(), "the database is there");
    assert!(!kept.windows(CLAIM.len()).any(|bytes| bytes == CLAIM.as_bytes()), "a file chosen on a device is never kept on disk");
    let not_one = v1::DecideOrgCreate { starter: b"{}".to_vec(), ..decide(seq, Action::ChooseStarter, "") };
    assert_eq!(error(&apply_request(&mut client, &mut view, Request::DecideOrgCreate(not_one)).await), "That isn't a starter file.");
    let reply = apply_request(&mut client, &mut view, Request::DecideOrgCreate(decide(seq, Action::Approve, &two.digest))).await;
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
    // Then its run goes on (and here, with no worker to join, stops): the
    // card says how, but what approving did stays on it.
    view.follow(&mut client, |view| card(view).is_some_and(|(_, now)| now.state() != State::Pending)).await;
    let (_, approved) = card(&view).expect("the card");
    assert!(approved.starter_left && !approved.starter_deleted && real.exists());
    let vault = view.workspace.vault.clone().expect("the vault");
    let kept = vault.secrets.iter().find(|secret| secret.name.starts_with("Organization starter")).expect("kept in the vault");
    assert!(kept.grants.is_empty(), "given to no agent");

    // Asked again from the agent's file and approved: the vault keeps it,
    // then that file, and only it, is deleted.
    std::fs::write(&real, starter("Acme")).expect("starter");
    call(&mut client, &mut view, "rivet", "org_create", json!({"servers": ["box"], "starter": real.display().to_string(), "reason": "again"})).await;
    let (seq, again) = card(&view).expect("the card");
    assert_eq!(again.state(), State::Pending);
    let reply = apply_request(&mut client, &mut view, Request::DecideOrgCreate(decide(seq, Action::Approve, &again.digest))).await;
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
    view.follow(&mut client, |view| card(view).is_some_and(|(_, now)| now.starter_deleted)).await;
    assert!(!real.exists() && link.symlink_metadata().is_ok(), "the file deleted, the link left");
    assert!(!format!("{:?}", view.entries).contains(CLAIM));
    tokio::time::sleep(Duration::from_millis(50)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_an_admin_agent_has_org_create() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    let capture = temp_dir();
    fakes(&factoryd::update::tools_dir(factory.home()), &capture, "box.local");
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_agent("", "Mo", "")).await;
    let change = v1::ExtensionChange { id: "computers".into(), enabled: Some(true), ..Default::default() };
    let on = v1::UpdateAgent { agent_id: "mo".into(), extension: Some(change), ..Default::default() };
    apply_request(&mut client, &mut view, Request::UpdateAgent(on)).await;
    let real = capture.join("acme-claktory-starter.json");
    std::fs::write(&real, starter("Acme")).expect("starter");
    let args = json!({"tool": "org_create", "args": {"servers": ["box"], "starter": real.display().to_string(), "reason": "x"}});
    let refused = call(&mut client, &mut view, "mo", "extension_call", args).await;
    assert!(!refused.starts_with("Asked"), "{refused}");
    assert!(card(&view).is_none() && real.exists());
}

/// Check again takes a run up again only where it stopped: at the hand-over
/// once its Claktory started and took its door, with the hand-over alone
/// (no server joined again over ssh, no second Claktory started); never a
/// run that stopped before its door was claimed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_that_stopped_at_the_hand_over_is_taken_up_again_with_the_hand_over_alone() {
    let dir = temp_dir();
    let capture = temp_dir();
    let (addr, factory) = start(&dir).await;
    fakes(&factoryd::update::tools_dir(factory.home()), &capture, "box.local");
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let rivet = v1::UpdateAgent { agent_id: "rivet".into(), model: Some(MODEL.into()), effort: Some("off".into()), ..Default::default() };
    apply_request(&mut client, &mut view, Request::UpdateAgent(rivet)).await;
    let real = capture.join("acme-claktory-starter.json");
    std::fs::write(&real, starter("Acme")).expect("starter");
    call(&mut client, &mut view, "rivet", "org_create", json!({"servers": ["box"], "starter": real.display().to_string(), "reason": "set up Acme"})).await;
    let (seq, shown) = card(&view).expect("the card");
    // ssh to the server fails, so the run stops at once, at the check.
    let tools = factoryd::update::tools_dir(factory.home());
    let ssh = std::fs::read_to_string(tools.join("ssh")).expect("the fake");
    std::fs::write(tools.join("ssh"), ssh.replace("cat > /dev/null\nexit 0\n", "cat > /dev/null\nexit 255\n")).expect("failing");
    let reply = apply_request(&mut client, &mut view, Request::DecideOrgCreate(decide(seq, Action::Approve, &shown.digest))).await;
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
    view.follow(&mut client, |view| card(view).is_some_and(|(_, now)| now.state() == State::Failed)).await;
    let (_, stopped) = card(&view).expect("the card");
    assert_ne!(stopped.failure(), v1::OrgCreateFailure::NoRuntime);
    let again = || Request::DecideOrgCreate(decide(seq, Action::CheckAgain, ""));
    let refused = error(&apply_request(&mut client, &mut view, again()).await);
    assert_eq!(refused, "Only a request that stopped for a server without Podman or Docker, or at the hand-over, is tried again.");

    // Stopped at Connect, before its door was claimed: not taken up again.
    factoryd::computers::org_run::stopped_after_start_for_test(&factory, &stopped.id, "org-member", "gone", false);
    assert_eq!(error(&apply_request(&mut client, &mut view, again()).await), refused);

    // Stopped at the hand-over: taken up again there. Its server is gone,
    // so the hand-over fails again; nothing before it ran again.
    factoryd::computers::org_run::stopped_after_start_for_test(&factory, &stopped.id, "org-member", "gone", true);
    let ssh_before = std::fs::read_to_string(capture.join("ssh.log")).unwrap_or_default();
    let computers_before = view.workspace.computers.len();
    let reply = apply_request(&mut client, &mut view, again()).await;
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
    view.follow(&mut client, |view| card(view).is_some_and(|(_, now)| now.state() == State::Approved)).await;
    view.follow(&mut client, |view| card(view).is_some_and(|(_, now)| now.state() == State::Failed)).await;
    let (_, ended) = card(&view).expect("the card");
    let states: Vec<_> = ended.steps.iter().map(|step| (step.kind(), step.state())).collect();
    use v1::{OrgCreateStepKind as StepKind, OrgCreateStepState as Step};
    assert_eq!(
        states,
        [(StepKind::Check, Step::Done), (StepKind::Start, Step::Done), (StepKind::Connect, Step::Done), (StepKind::HandOver, Step::Failed)],
        "only the hand-over ran"
    );
    assert_eq!(ended.failure(), v1::OrgCreateFailure::Other);
    assert_eq!(std::fs::read_to_string(capture.join("ssh.log")).unwrap_or_default(), ssh_before, "no server joined again");
    assert_eq!(view.workspace.computers.len(), computers_before, "no server added");
    let vault = view.workspace.vault.clone().expect("the vault");
    assert!(vault.secrets.iter().any(|secret| secret.name.starts_with("Organization starter")), "the starter file is kept to try again");
}
