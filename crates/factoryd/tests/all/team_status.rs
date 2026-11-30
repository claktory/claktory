//! Team status (card 666): a lead reads its whole team's checklist in
//! bands (checklist_list agent "team", GetTeamChecklist), each item with the
//! requests about it waiting for the person and the commits that landed for
//! it; an agent updates the item its lead assigned it, there, and says what
//! landed; a device shows a lead's checklist as its team's.

use crate::common::{Client, View, apply_request, create_agent, create_project, send_message, start, temp_dir};
use factory_protocol::v1::{self, AgentStatus, client_message, entry::Kind, server_message::Body};

fn select(agent: &str) -> client_message::Body {
    client_message::Body::SelectAgent(v1::SelectAgent { agent_id: agent.into() })
}

fn ack(reply: Body) {
    assert!(matches!(reply, Body::Ack(_)), "expected ack, got {reply:?}");
}

fn refused(reply: Body) -> String {
    match reply {
        Body::Error(error) => error.message,
        other => panic!("expected an error, got {other:?}"),
    }
}

fn turn_on(agent: &str, extension: &str) -> client_message::Body {
    let change = v1::ExtensionChange { id: extension.into(), enabled: Some(true), ..Default::default() };
    client_message::Body::UpdateAgent(v1::UpdateAgent { agent_id: agent.into(), extension: Some(change), ..Default::default() })
}

fn lead(agent: &str, lead: &str) -> client_message::Body {
    client_message::Body::UpdateAgent(v1::UpdateAgent { agent_id: agent.into(), lead_id: Some(lead.into()), ..Default::default() })
}

/// Project Site with Lead, and Builder and Helper led by it, each with the
/// checklist on.
async fn team(dir: &std::path::Path) -> (Client, View) {
    let (addr, _factory) = start(dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    for name in ["Lead", "Builder", "Helper"] {
        apply_request(&mut client, &mut view, create_agent("site", name, "")).await;
        ack(apply_request(&mut client, &mut view, turn_on(&name.to_lowercase(), "checklist")).await);
    }
    for agent in ["builder", "helper"] {
        ack(apply_request(&mut client, &mut view, lead(agent, "lead")).await);
    }
    (client, view)
}

fn idle(view: &View, agent: &str) -> bool {
    let agent = view.agent(agent);
    agent.status() == AgentStatus::Idle && agent.queued_messages == 0
}

/// Has `agent` call `tool` with `args` (the scripted model does what it's
/// told) and returns what the tool answered.
async fn call(client: &mut Client, view: &mut View, agent: &str, tool: &str, args: &str) -> String {
    apply_request(client, view, select(agent)).await;
    let before = view.entries.len();
    apply_request(client, view, send_message(agent, &format!("call {tool} {args}"))).await;
    let output = |view: &View| {
        view.entries.get(before..).unwrap_or_default().iter().find_map(|entry| match &entry.kind {
            Some(Kind::ToolCall(call)) if call.name == tool => Some(call.output.clone()),
            _ => None,
        })
    };
    view.follow(client, |view| idle(view, agent) && output(view).is_some()).await;
    output(view).expect("the call")
}

fn get(agent: &str) -> v1::GetTeamChecklist {
    v1::GetTeamChecklist { agent_id: agent.into(), ..Default::default() }
}

async fn team_checklist(client: &mut Client, view: &mut View, request: v1::GetTeamChecklist) -> v1::TeamChecklist {
    match apply_request(client, view, client_message::Body::GetTeamChecklist(request)).await {
        Body::TeamChecklist(team) => team,
        other => panic!("expected the team's checklist, got {other:?}"),
    }
}

/// `agent`'s checklist as its panel shows it.
async fn checklist(client: &mut Client, view: &mut View, agent: &str) -> v1::Checklist {
    let get = client_message::Body::GetChecklist(v1::GetChecklist { agent_id: agent.into() });
    match apply_request(client, view, get).await {
        Body::ExtensionView(shown) => match shown.body {
            Some(v1::extension_view::Body::Checklist(checklist)) => checklist,
            other => panic!("expected a checklist, got {other:?}"),
        },
        other => panic!("expected the checklist, got {other:?}"),
    }
}

#[tokio::test]
async fn a_lead_reads_its_whole_teams_checklist_in_bands() {
    let dir = temp_dir();
    let (mut client, mut view) = team(&dir).await;
    call(&mut client, &mut view, "lead", "checklist_add", r#"{"items":["Ship the release","Tidy the docs","Plan the launch"]}"#).await;
    call(&mut client, &mut view, "builder", "checklist_add", r#"{"items":["Build the APK","Pick the icon","Sign the build"]}"#).await;
    call(&mut client, &mut view, "helper", "checklist_add", r#"{"items":["Write the notes","Get the store login"]}"#).await;
    call(&mut client, &mut view, "builder", "checklist_update", r#"{"updates":[{"id":3,"status":"in_progress"}]}"#).await;
    // Two wait on Lead's #1; one waits on a decision, asked; one on the
    // person's action, never asked.
    let on_ship = r#"{"updates":[{"id":1,"status":"blocked","waits_on":"item","ref":"Lead#1"}]}"#;
    call(&mut client, &mut view, "builder", "checklist_update", on_ship).await;
    call(&mut client, &mut view, "helper", "checklist_update", on_ship).await;
    call(
        &mut client,
        &mut view,
        "builder",
        "checklist_update",
        r#"{"updates":[{"id":2,"status":"blocked","waits_on":"person_decision"}]}"#,
    )
    .await;
    call(&mut client, &mut view, "builder", "ask_person", r#"{"title":"Round or square?","body":"For the icon.","item":"2"}"#).await;
    call(&mut client, &mut view, "helper", "checklist_update", r#"{"updates":[{"id":2,"status":"blocked","waits_on":"person_action"}]}"#)
        .await;
    call(&mut client, &mut view, "lead", "checklist_update", r#"{"updates":[{"id":2,"status":"parked"},{"id":3,"status":"done"}]}"#).await;

    let whole = team_checklist(&mut client, &mut view, get("lead")).await;
    assert_eq!(whole.agents, 3);
    let counts = whole.counts.expect("counts");
    assert_eq!(
        (counts.waiting, counts.in_progress, counts.blocked, counts.blocker_groups, counts.open, counts.parked, counts.done_today),
        (2, 1, 2, 1, 1, 1, 1)
    );
    // Asked first, with its request; then the one nobody asked about.
    let waiting: Vec<(&str, &str)> = whole.waiting.iter().map(|item| (item.list.as_str(), item.text.as_str())).collect();
    assert_eq!(waiting, [("builder", "Pick the icon"), ("helper", "Get the store login")]);
    assert!(whole.waiting.iter().all(|item| item.waits_on_person));
    let request = &whole.waiting[0].requests[0];
    assert_eq!((request.kind.as_str(), request.asker.as_str(), request.title.as_str()), ("question", "builder", "Round or square?"));
    assert!(request.asked_ms > 0 && request.seq > 0, "{request:?}");
    assert!(whole.waiting[1].requests.is_empty());
    assert_eq!(whole.in_progress.iter().map(|item| item.text.as_str()).collect::<Vec<_>>(), ["Sign the build"]);
    // Blocked, grouped by what it waits on.
    let group = &whole.blocked[0];
    assert_eq!(
        (group.kind(), group.key.as_str(), group.text.as_str(), group.holding),
        (v1::BlockedKind::Item, "lead#1", "Ship the release", 2)
    );
    assert_eq!(group.items.iter().map(|item| item.list.as_str()).collect::<Vec<_>>(), ["builder", "helper"]);
    assert_eq!(whole.open.iter().map(|item| item.text.as_str()).collect::<Vec<_>>(), ["Ship the release"]);
    assert!(whole.parked.len() == 1 && whole.done.len() == 1);

    // A group's items, a page at a time.
    let page = v1::GetTeamChecklist { band: "blocked".into(), group: "lead#1".into(), offset: 1, limit: 1, ..get("lead") };
    let page = team_checklist(&mut client, &mut view, page).await;
    assert_eq!(page.blocked[0].items.iter().map(|item| item.list.as_str()).collect::<Vec<_>>(), ["helper"]);
    assert!(page.waiting.is_empty() && page.open.is_empty(), "a band asked for alone comes alone");
    // Narrowed to an owner's.
    let builders = team_checklist(&mut client, &mut view, v1::GetTeamChecklist { owner: "builder".into(), ..get("lead") }).await;
    assert!(builders.open.is_empty(), "Lead's items aren't Builder's");

    // Refused: an agent that leads no one, and a band there isn't.
    let none = refused(apply_request(&mut client, &mut view, client_message::Body::GetTeamChecklist(get("builder"))).await);
    assert_eq!(none, "Builder leads no one, so its checklist has no team.");
    let band = v1::GetTeamChecklist { band: "soon".into(), ..get("lead") };
    assert!(refused(apply_request(&mut client, &mut view, client_message::Body::GetTeamChecklist(band)).await).contains("no band"));

    // The lead's own tool reads the same.
    let said = call(&mut client, &mut view, "lead", "checklist_list", r#"{"agent":"team"}"#).await;
    assert!(said.starts_with("3 agents, 6 items not done: 2 wait on "), "{said}");
    assert!(said.contains("Builder#2"), "{said}");
    assert!(said.contains("request #") && said.contains("Round or square?"), "{said}");
    assert!(said.contains("no request: Helper hasn't asked"), "{said}");
    assert!(said.contains("holds up 2: Builder#1, Helper#1"), "{said}");
    assert!(said.contains("Open (1): #1 Ship the release"), "{said}");
    let parked = call(&mut client, &mut view, "lead", "checklist_list", r#"{"agent":"team","status":"parked"}"#).await;
    assert!(parked.contains("Tidy the docs") && !parked.contains("Ship the release"), "{parked}");
    let alone = call(&mut client, &mut view, "builder", "checklist_list", r#"{"agent":"team"}"#).await;
    assert!(alone.contains("You lead no one"), "{alone}");
}

#[tokio::test]
async fn an_agent_updates_the_item_its_lead_assigned_it_and_says_what_landed() {
    let dir = temp_dir();
    let (mut client, mut view) = team(&dir).await;
    call(&mut client, &mut view, "lead", "checklist_add", r#"{"items":["Fix the login"],"owner":"builder"}"#).await;
    call(&mut client, &mut view, "lead", "checklist_add", r#"{"items":["Write the post"]}"#).await;

    // Its own list begins with what's assigned to it elsewhere.
    let mine = call(&mut client, &mut view, "builder", "checklist_list", "{}").await;
    assert!(mine.starts_with("Assigned to you on Lead's checklist: #1"), "{mine}");

    let revision = view.workspace.checklists_revision;
    let hash = "a71c0e2f9b3d4c5e6f708192a3b4c5d6e7f80912";
    let update = format!(
        r#"{{"agent":"lead","updates":[{{"id":1,"status":"in_progress","landed":{{"hash":"{hash}","message":"Fix the login\nmore","onto":"main"}}}}]}}"#
    );
    let said = call(&mut client, &mut view, "builder", "checklist_update", &update).await;
    assert!(said.contains("#1 landed recorded"), "{said}");
    let item = checklist(&mut client, &mut view, "lead").await.items[0].clone();
    assert_eq!(item.status(), v1::ChecklistStatus::InProgress);
    let landed = &item.landed[0];
    assert_eq!(
        (landed.hash.as_str(), landed.message.as_str(), landed.onto.as_str(), landed.by.as_str()),
        (hash, "Fix the login", "main", "builder")
    );
    assert!(item.log.iter().any(|change| change.text == "Landed a71c0e2 on main: Fix the login"), "{:?}", item.log);
    view.follow(&mut client, |view| view.workspace.checklists_revision > revision).await;

    // The same commit again is kept once; a landing alone changes nothing else.
    let again = format!(r#"{{"agent":"lead","updates":[{{"id":1,"landed":{{"hash":"{hash}"}}}}]}}"#);
    call(&mut client, &mut view, "builder", "checklist_update", &again).await;
    assert_eq!(checklist(&mut client, &mut view, "lead").await.items[0].landed.len(), 1);

    // Refused: an item not assigned to it, assigning on another's list,
    // and something that isn't a hash.
    let theirs =
        call(&mut client, &mut view, "builder", "checklist_update", r#"{"agent":"lead","updates":[{"id":2,"status":"done"}]}"#).await;
    assert!(theirs.contains("isn't assigned to you"), "{theirs}");
    let assign =
        call(&mut client, &mut view, "builder", "checklist_update", r#"{"agent":"lead","updates":[{"id":1,"owner":"helper"}]}"#).await;
    assert!(assign.contains("only Lead assigns"), "{assign}");
    let bad = call(
        &mut client,
        &mut view,
        "builder",
        "checklist_update",
        r#"{"agent":"lead","updates":[{"id":1,"landed":{"hash":"not-a-hash"}}]}"#,
    )
    .await;
    assert!(bad.contains("isn't a commit's hash"), "{bad}");

    // Its lead's team list shows what landed under the item in progress.
    let team = call(&mut client, &mut view, "lead", "checklist_list", r#"{"agent":"team"}"#).await;
    assert!(team.contains("landed a71c0e2 on main"), "{team}");
}

#[tokio::test]
async fn a_device_shows_a_leads_checklist_as_its_teams() {
    let dir = temp_dir();
    let (mut client, mut view) = team(&dir).await;
    let scope = |agent: &str, team: bool| client_message::Body::SetChecklistScope(v1::SetChecklistScope { agent_id: agent.into(), team });
    ack(apply_request(&mut client, &mut view, scope("lead", true)).await);
    client.wait_for(|body| matches!(body, Body::Presentation(shown) if shown.checklist_team == ["lead"]).then_some(())).await;
    let none = refused(apply_request(&mut client, &mut view, scope("builder", true)).await);
    assert_eq!(none, "Builder leads no one, so its checklist has no team.");
    ack(apply_request(&mut client, &mut view, scope("lead", false)).await);
    client.wait_for(|body| matches!(body, Body::Presentation(shown) if shown.checklist_team.is_empty()).then_some(())).await;
}

/// What a blocked item waits on reaches a device with any value from the
/// vault hidden: in the group's words, and not at all in its key, which
/// still pages the group.
#[tokio::test]
async fn a_groups_words_reach_a_device_with_the_vaults_values_hidden_and_its_key_holds_none() {
    const VALUE: &str = "kq7Zp2xW9vLm4Rt8Yb3N";
    let dir = temp_dir();
    let (mut client, mut view) = team(&dir).await;
    let secret = v1::CreateSecret {
        name: "Store".into(),
        entries: vec![v1::SecretEntry { variable: "STORE_KEY".into(), value: VALUE.into(), file: false }],
        ..Default::default()
    };
    assert!(!matches!(apply_request(&mut client, &mut view, client_message::Body::CreateSecret(secret)).await, Body::Error(_)));
    call(&mut client, &mut view, "builder", "checklist_add", r#"{"items":["Upload the build","Tag the release"]}"#).await;
    call(&mut client, &mut view, "helper", "checklist_add", r#"{"items":["Post the notes"]}"#).await;
    let words = format!("the store to take key {VALUE}");
    let outside = |id: u32, words: &str| {
        serde_json::json!({"updates": [{"id": id, "status": "blocked", "waits_on": "external", "blocked_on": words}]}).to_string()
    };
    call(&mut client, &mut view, "builder", "checklist_update", &outside(1, &words)).await;
    call(&mut client, &mut view, "helper", "checklist_update", &outside(1, &words)).await;
    call(&mut client, &mut view, "builder", "checklist_update", &outside(2, "the CI queue")).await;

    let whole = team_checklist(&mut client, &mut view, get("lead")).await;
    assert_eq!(whole.blocked.len(), 2, "{:?}", whole.blocked);
    let group = whole.blocked.iter().find(|group| group.holding == 2).expect("the store's group");
    assert_eq!(group.kind(), v1::BlockedKind::External);
    assert!(group.text.starts_with("the store to take key [secret"), "{}", group.text);
    let hex = group.key.strip_prefix("words:").expect("a key that holds no words");
    assert!(hex.len() == 16 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()), "{}", group.key);
    let other = whole.blocked.iter().find(|group| group.holding == 1).expect("the CI's group");
    assert_ne!(other.key, group.key);
    assert!(!format!("{whole:?}").contains(VALUE), "nothing a device gets holds the value");

    // Its key pages it.
    let page = v1::GetTeamChecklist { band: "blocked".into(), group: group.key.clone(), offset: 1, limit: 1, ..get("lead") };
    let page = team_checklist(&mut client, &mut view, page).await;
    assert_eq!(page.blocked.len(), 1);
    assert_eq!((page.blocked[0].key.as_str(), page.blocked[0].holding), (group.key.as_str(), 2));
    assert_eq!(page.blocked[0].items.iter().map(|item| item.list.as_str()).collect::<Vec<_>>(), ["helper"]);
    assert!(!format!("{page:?}").contains(VALUE));
    // The words themselves don't.
    let words = v1::GetTeamChecklist { band: "blocked".into(), group: words, ..get("lead") };
    assert!(refused(apply_request(&mut client, &mut view, client_message::Body::GetTeamChecklist(words)).await).contains("any more"));
}

#[tokio::test]
async fn agents_status_says_what_each_agent_is_on_or_waits_on() {
    let dir = temp_dir();
    let (mut client, mut view) = team(&dir).await;
    let (client, view) = (&mut client, &mut view);
    call(client, view, "lead", "checklist_add", r#"{"items":["Fix the selection offset"],"owner":"builder"}"#).await;
    call(client, view, "lead", "checklist_update", r#"{"updates":[{"id":1,"status":"in_progress"}]}"#).await;
    call(client, view, "helper", "checklist_add", r#"{"items":["Ship the logo"]}"#).await;
    let blocked = r#"{"updates":[{"id":1,"status":"blocked","waits_on":"person_decision","blocked_on":"which logo"}]}"#;
    call(client, view, "helper", "checklist_update", blocked).await;
    let asked =
        call(client, view, "helper", "ask_person", r#"{"title":"Which logo?","body":"The round one or the square one.","item":"1"}"#).await;
    let request = asked.split("Its id is ").nth(1).and_then(|rest| rest.split(':').next()).expect("its id").to_owned();

    let status = call(client, view, "lead", "agents_status", "{}").await;
    let line = |id: &str| status.lines().find(|line| line.starts_with(&format!("{id} "))).unwrap_or_default().to_owned();
    assert!(line("builder").contains("; on Lead#1 Fix the selection offset"), "{status}");
    assert!(line("helper").contains(&format!("; waits on the person: #1 request #{request}, ")), "{status}");
    let status = call(client, view, "builder", "agents_status", r#"{"agent":"lead"}"#).await;
    assert!(status.contains("; no item in progress"), "{status}");
}

#[tokio::test]
async fn a_request_on_no_item_says_so_to_an_agent_with_a_lead_and_ask_update_puts_it_on_one() {
    let dir = temp_dir();
    let (mut client, mut view) = team(&dir).await;
    let (client, view) = (&mut client, &mut view);
    call(client, view, "lead", "checklist_add", r#"{"items":["Fix the login"],"owner":"builder"}"#).await;
    call(client, view, "helper", "checklist_add", r#"{"items":["Helper's own"]}"#).await;

    let asked = call(client, view, "builder", "ask_person", r#"{"title":"Which account?","body":"The test one or the real one."}"#).await;
    let id = asked.split("Its id is ").nth(1).and_then(|rest| rest.split(':').next()).expect("its id").to_owned();
    assert!(
        asked.ends_with(&format!(
            "This request is on no checklist item, so your lead won't see it with its work. Pass item next time. To put this one on an item: ask_update with id {id} and item."
        )),
        "{asked}"
    );
    // An agent no one leads isn't told.
    let unled = call(client, view, "lead", "ask_person", r#"{"title":"Which day?","body":"Friday or Monday."}"#).await;
    assert!(!unled.contains("on no checklist item"), "{unled}");

    // Put on the item its lead assigned it, without changing what the person reads.
    let theirs = call(client, view, "builder", "ask_update", &format!(r#"{{"id":"{id}","item":"Helper#1"}}"#)).await;
    assert!(
        theirs.contains("item: Helper#1 is on Helper's checklist and isn't yours") && theirs.ends_with("Nothing was changed."),
        "{theirs}"
    );
    let put = call(client, view, "builder", "ask_update", &format!(r#"{{"id":"{id}","item":"Lead#1"}}"#)).await;
    assert!(put.starts_with(&format!("Question {id} is on Lead#1 now")), "{put}");
    let item = checklist(client, view, "lead").await.items.into_iter().find(|item| item.id == 1).expect("the item");
    assert_eq!(item.requests.iter().map(|request| request.id.as_str()).collect::<Vec<_>>(), [id.as_str()]);
    let again = call(client, view, "builder", "ask_update", &format!(r#"{{"id":"{id}","item":"Lead#1"}}"#)).await;
    assert_eq!(again, format!("Question {id} is on Lead#1 already."));
    let card = view.entries.iter().rev().find_map(|entry| match &entry.kind {
        Some(Kind::AskPerson(ask)) if ask.id == id => Some(ask.clone()),
        _ => None,
    });
    assert!(card.is_some_and(|card| card.updated_ms == 0), "putting it on an item doesn't mark it updated");
}
