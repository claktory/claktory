//! The landing queue: tree_land puts agents' branches in line for the
//! branch they land on, and each line lands them one at a time, rebased
//! onto it and checked with the project's check; what conflicts or fails
//! is sent back with why, and the next one lands. A hold stops a line but
//! for what it lets through, and lines and holds outlast a restart.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::common::{Client, View, apply_request, create_agent, create_project, send_message, start, temp_dir};
use factory_protocol::v1::{self, AgentStatus, client_message, entry::Kind};

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git").arg("-C").arg(dir).args(args).output().expect("git");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// A repository with one commit on main, and the branch org.
fn repository(dir: &Path) -> PathBuf {
    let repo = dir.join("site");
    std::fs::create_dir_all(&repo).expect("repo");
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("lib.rs"), "one\n").expect("lib");
    git(&repo, &["add", "."]);
    git(&repo, &["-c", "user.name=T", "-c", "user.email=t@t", "commit", "-q", "-m", "start"]);
    git(&repo, &["branch", "org"]);
    repo
}

fn idle(view: &View, agent: &str) -> bool {
    let agent = view.agent(agent);
    agent.status() == AgentStatus::Idle && agent.queued_messages == 0
}

async fn select(client: &mut Client, view: &mut View, agent: &str) {
    apply_request(client, view, client_message::Body::SelectAgent(v1::SelectAgent { agent_id: agent.into() })).await;
}

/// What `agent`'s call of `tool` with `args` answered.
async fn call(client: &mut Client, view: &mut View, agent: &str, tool: &str, args: serde_json::Value) -> String {
    select(client, view, agent).await;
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

/// Commits `file` with `text` in `agent`'s checkout, as `message`.
async fn commit(client: &mut Client, view: &mut View, agent: &str, file: &str, text: &str, message: &str) {
    let command = format!("printf '{text}\\n' > {file} && git add -A && git -c user.name=T -c user.email=t@t commit -qm '{message}'");
    let committed = call(client, view, agent, "bash", serde_json::json!({ "command": command })).await;
    assert!(committed.contains("[exit 0"), "{committed}");
}

/// The text of the event `agent` got whose summary is `summary`, once it
/// has it.
async fn event(client: &mut Client, view: &mut View, agent: &str, summary: &str) -> String {
    select(client, view, agent).await;
    let found = |view: &View| {
        view.entries.iter().find_map(|entry| match &entry.kind {
            Some(Kind::Event(event)) if event.summary == summary => Some(event.text.clone()),
            _ => None,
        })
    };
    view.follow(client, |view| found(view).is_some()).await;
    found(view).expect("the event")
}

fn lines(view: &View) -> Vec<v1::LandQueue> {
    view.workspace.projects.iter().find(|project| project.id == "site").map(|project| project.land_queues.clone()).unwrap_or_default()
}

/// A Claktory with the project Site on `repo` and agents of these names,
/// each with its own checkout.
async fn site(dir: &Path, repo: &Path, names: &[&str]) -> (Client, View, std::sync::Arc<factoryd::Factory>) {
    let (addr, factory) = start(dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", repo)).await;
    for name in names {
        apply_request(&mut client, &mut view, create_agent("site", name, "")).await;
        let tree_on = v1::ExtensionChange { id: "tree".into(), enabled: Some(true), ..Default::default() };
        let update = v1::UpdateAgent { agent_id: name.to_lowercase(), extension: Some(tree_on), ..Default::default() };
        apply_request(&mut client, &mut view, client_message::Body::UpdateAgent(update)).await;
    }
    (client, view, factory)
}

fn land_check(command: &str) -> client_message::Body {
    client_message::Body::UpdateProject(v1::UpdateProject {
        project_id: "site".into(),
        land_check: Some(command.into()),
        ..Default::default()
    })
}

#[tokio::test]
async fn branches_in_line_land_in_order_rebased_and_one_that_conflicts_or_fails_the_check_goes_back() {
    let dir = temp_dir();
    let repo = repository(&dir);
    let (mut client, mut view, _factory) = site(&dir, &repo, &["Builder", "Helper", "Writer", "Tester"]).await;
    let (client, view) = (&mut client, &mut view);
    commit(client, view, "builder", "lib.rs", "builder", "by builder").await;
    commit(client, view, "helper", "help.txt", "help", "by helper").await;
    commit(client, view, "writer", "lib.rs", "writer", "by writer").await;
    commit(client, view, "tester", "bad.txt", "bad", "by tester").await;
    let writer_tip = git(&dir.join("home/trees/writer/site"), &["rev-parse", "HEAD"]);

    // The project's check: slow enough that all four are in line together.
    let check = "sleep 3; if [ -f bad.txt ]; then echo 'bad.txt is here'; exit 3; fi";
    apply_request(client, view, land_check(check)).await;
    let first = call(client, view, "builder", "tree_land", serde_json::json!({})).await;
    assert!(first.starts_with("1st in line for main") && first.contains(check), "{first}");
    let second = call(client, view, "helper", "tree_land", serde_json::json!({})).await;
    assert!(second.starts_with("2nd in line for main"), "{second}");
    for agent in ["writer", "tester"] {
        let queued = call(client, view, agent, "tree_land", serde_json::json!({})).await;
        assert!(queued.contains("in line for main"), "{queued}");
    }
    let line = lines(view);
    assert_eq!(line.len(), 1, "{line:?}");
    assert_eq!(line[0].target, "main");
    assert!(line[0].queued.iter().any(|queued| queued.agent_id == "tester" && !queued.running), "{line:?}");
    let queue = call(client, view, "tester", "tree_queue", serde_json::json!({})).await;
    assert!(queue.contains("Tester (you): waiting"), "{queue}");

    // Each lands in turn, the second rebased onto the first.
    let landed = event(client, view, "builder", "Your branch landed on main").await;
    assert!(landed.starts_with("Landed 1 commit on main"), "{landed}");
    let landed = event(client, view, "helper", "Your branch landed on main").await;
    assert!(landed.starts_with("Landed 1 commit on main"), "{landed}");
    // The third conflicts with the first: sent back, its checkout as it was.
    let conflicted = event(client, view, "writer", "Your branch didn't land on main").await;
    assert!(conflicted.contains("rebasing onto main had conflicts in lib.rs"), "{conflicted}");
    let writer = dir.join("home/trees/writer/site");
    assert_eq!(git(&writer, &["rev-parse", "HEAD"]), writer_tip);
    assert_eq!(git(&writer, &["status", "--porcelain"]), "");
    // The fourth fails the check: sent back with what it printed.
    let failed = event(client, view, "tester", "Your branch didn't land on main").await;
    assert!(failed.contains("failed after rebasing onto main; it exited with 3") && failed.contains("bad.txt is here"), "{failed}");

    assert_eq!(git(&repo, &["log", "--format=%s", "main"]), "by helper\nby builder\nstart");
    assert_eq!(std::fs::read_to_string(repo.join("lib.rs")).expect("lib").replace("\r\n", "\n"), "builder\n");
    assert!(repo.join("help.txt").exists() && !repo.join("bad.txt").exists());
    view.follow(client, |view| lines(view).is_empty()).await;
}

#[tokio::test]
async fn a_hold_stops_a_line_but_for_what_it_lets_through_and_lines_and_holds_outlast_a_restart() {
    let dir = temp_dir();
    let repo = repository(&dir);
    let (mut client, mut view, _factory) = site(&dir, &repo, &["Lead", "Builder", "Helper", "Writer"]).await;
    let (client, view) = (&mut client, &mut view);
    let lead = v1::UpdateAgent { agent_id: "builder".into(), lead_id: Some("lead".into()), ..Default::default() };
    apply_request(client, view, client_message::Body::UpdateAgent(lead)).await;
    commit(client, view, "builder", "built.txt", "built", "by builder").await;
    commit(client, view, "helper", "help.txt", "help", "by helper").await;
    commit(client, view, "writer", "org.txt", "org", "by writer").await;

    // Only the person, an admin agent or a lead in the project may hold.
    let refused = call(client, view, "builder", "tree_hold", serde_json::json!({ "reason": "mine" })).await;
    assert!(refused.starts_with("Only the person, an admin agent"), "{refused}");
    assert!(refused.contains("an agent that leads others in this project (Lead) can hold or lift landings"), "{refused}");

    // The person holds main: a branch waits in line.
    let hold = v1::SetLandHold { project_id: "site".into(), reason: "release v1".into(), ..Default::default() };
    apply_request(client, view, client_message::Body::SetLandHold(hold)).await;
    let waiting = call(client, view, "builder", "tree_land", serde_json::json!({})).await;
    assert!(waiting.starts_with("1st in line for main") && waiting.contains("is on hold, so your branch waits"), "{waiting}");

    // The lead holds it again, letting Helper through: Builder hears.
    let held = call(client, view, "lead", "tree_hold", serde_json::json!({ "reason": "release v2.", "allow": ["Helper"] })).await;
    assert!(held.contains("is on hold except for Helper: release v2. Lift it with"), "a reason's own full stop isn't doubled: {held}");
    let told = event(client, view, "builder", "Landing on main is on hold").await;
    assert!(told.starts_with("Lead put landing on main on hold. Why, in Lead's words:\n<reason-"), "{told}");
    assert!(told.contains("\nrelease v2.\n</reason-"), "an agent's reason is fenced as its words: {told}");
    let queue = call(client, view, "builder", "tree_queue", serde_json::json!({})).await;
    assert!(queue.contains("by Lead; it lets through Helper. Why, in Lead's words:\n<reason-"), "{queue}");
    let through = call(client, view, "helper", "tree_land", serde_json::json!({})).await;
    assert!(through.starts_with("2nd in line for main"), "{through}");
    event(client, view, "helper", "Your branch landed on main").await;
    // Another branch has a line of its own.
    let org = call(client, view, "writer", "tree_land", serde_json::json!({ "onto": "org" })).await;
    assert!(org.starts_with("Landed 1 commit on org"), "{org}");
    assert!(repo.join("help.txt").exists() && !repo.join("built.txt").exists());

    // Restarted, the line and its hold are as they were.
    let (addr, _restarted) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let (client, view) = (&mut client, &mut view);
    let line = lines(view);
    assert_eq!(line.len(), 1, "{line:?}");
    let ids: Vec<&str> = line[0].queued.iter().map(|queued| queued.agent_id.as_str()).collect();
    assert_eq!(ids, ["builder"]);
    let hold = line[0].hold.as_ref().expect("the hold");
    assert_eq!(
        (hold.reason.as_str(), hold.by_agent_id.as_str(), hold.allow.as_slice()),
        ("release v2.", "lead", &["Helper".to_owned()][..])
    );

    // Lifted, Builder hears and lands.
    let lift = v1::SetLandHold { project_id: "site".into(), off: true, ..Default::default() };
    apply_request(client, view, client_message::Body::SetLandHold(lift)).await;
    let lifted = event(client, view, "builder", "Landing on main is open again").await;
    assert!(lifted.contains("lifted the hold on landing on main."), "{lifted}");
    let landed = event(client, view, "builder", "Your branch landed on main").await;
    assert!(landed.starts_with("Landed 1 commit on main"), "{landed}");
    assert!(repo.join("built.txt").exists());
}

/// `agent`'s checklist as its panel shows it.
async fn checklist(client: &mut Client, view: &mut View, agent: &str) -> v1::Checklist {
    let get = client_message::Body::GetChecklist(v1::GetChecklist { agent_id: agent.into() });
    match apply_request(client, view, get).await {
        v1::server_message::Body::ExtensionView(shown) => match shown.body {
            Some(v1::extension_view::Body::Checklist(checklist)) => checklist,
            other => panic!("expected a checklist, got {other:?}"),
        },
        other => panic!("expected the checklist, got {other:?}"),
    }
}

/// The commits that landed for item `id` on `agent`'s checklist: each
/// one's hash, message and branch.
async fn landed_for(client: &mut Client, view: &mut View, agent: &str, id: u32) -> Vec<(String, String, String)> {
    let item = checklist(client, view, agent).await.items.into_iter().find(|item| item.id == id).expect("the item");
    item.landed.into_iter().map(|landed| (landed.hash, landed.message, landed.onto)).collect()
}

#[tokio::test]
async fn what_lands_is_recorded_on_the_item_named_or_the_one_in_progress_and_else_tree_land_says_how() {
    let dir = temp_dir();
    let repo = repository(&dir);
    let (mut client, mut view, _factory) = site(&dir, &repo, &["Builder", "Helper"]).await;
    let (client, view) = (&mut client, &mut view);
    for agent in ["builder", "helper"] {
        let on = v1::ExtensionChange { id: "checklist".into(), enabled: Some(true), ..Default::default() };
        let update = v1::UpdateAgent { agent_id: agent.into(), extension: Some(on), ..Default::default() };
        apply_request(client, view, client_message::Body::UpdateAgent(update)).await;
    }
    call(client, view, "builder", "checklist_add", serde_json::json!({ "items": ["Fix the login", "Write the post"] })).await;
    call(client, view, "helper", "checklist_add", serde_json::json!({ "items": ["Helper's own"] })).await;
    call(client, view, "helper", "checklist_add", serde_json::json!({ "items": ["For Builder"], "owner": "builder" })).await;
    let checkout = dir.join("home/trees/builder/site");

    // No item named and none in progress: it lands, and says how to record it.
    commit(client, view, "builder", "one.txt", "one", "first").await;
    let tip = git(&checkout, &["rev-parse", "HEAD"]);
    let landed = call(client, view, "builder", "tree_land", serde_json::json!({})).await;
    assert!(landed.starts_with("Landed 1 commit on main"), "{landed}");
    let how = format!(
        "Not recorded on an item: you have none in progress. Record it with checklist_update {{\"updates\":[{{\"id\":N,\"landed\":{{\"hash\":\"{tip}\",\"onto\":\"main\"}}}}]}}, N being the item's number"
    );
    assert!(landed.contains(&how), "{landed}");

    // Its one item in progress is taken: both commits are recorded on it.
    call(client, view, "builder", "checklist_update", serde_json::json!({ "updates": [{"id": 1, "status": "in_progress"}] })).await;
    commit(client, view, "builder", "two.txt", "two", "second").await;
    commit(client, view, "builder", "three.txt", "three", "third").await;
    let tip = git(&checkout, &["rev-parse", "HEAD"]);
    let landed = call(client, view, "builder", "tree_land", serde_json::json!({})).await;
    assert!(landed.starts_with("Landed 2 commits on main") && landed.ends_with("Recorded on #1."), "{landed}");
    let recorded = landed_for(client, view, "builder", 1).await;
    let messages: Vec<&str> = recorded.iter().map(|(_, message, _)| message.as_str()).collect();
    assert_eq!(messages.len(), 2, "{recorded:?}");
    assert!(messages.contains(&"second") && messages.contains(&"third"), "{recorded:?}");
    assert!(recorded.iter().any(|(hash, _, onto)| *hash == tip && onto == "main"), "{recorded:?}");

    // Two in progress and none named: not recorded, naming both.
    call(client, view, "builder", "checklist_update", serde_json::json!({ "updates": [{"id": 2, "status": "in_progress"}] })).await;
    commit(client, view, "builder", "four.txt", "four", "fourth").await;
    let landed = call(client, view, "builder", "tree_land", serde_json::json!({})).await;
    assert!(landed.contains("Not recorded on an item: you have 2 in progress (#1, #2). Record it with checklist_update {"), "{landed}");
    assert_eq!(landed_for(client, view, "builder", 1).await.len(), 2);

    // One assigned to it on another's checklist, named.
    commit(client, view, "builder", "five.txt", "five", "fifth").await;
    let landed = call(client, view, "builder", "tree_land", serde_json::json!({ "item": "Helper#2" })).await;
    assert!(landed.ends_with("Recorded on Helper#2."), "{landed}");
    let recorded = landed_for(client, view, "helper", 2).await;
    assert_eq!(recorded.iter().map(|(_, message, _)| message.as_str()).collect::<Vec<_>>(), ["fifth"]);

    // Refused before anything lands: an item not its own, or not there.
    commit(client, view, "builder", "six.txt", "six", "sixth").await;
    let theirs = call(client, view, "builder", "tree_land", serde_json::json!({ "item": "Helper#1" })).await;
    assert!(theirs.contains("isn't assigned to you, so you can't update it. Nothing was landed."), "{theirs}");
    let missing = call(client, view, "builder", "tree_land", serde_json::json!({ "item": "9" })).await;
    assert!(missing.contains("item: there's no #9 on Builder's checklist. Nothing was landed."), "{missing}");
    assert!(!repo.join("six.txt").exists());
}
