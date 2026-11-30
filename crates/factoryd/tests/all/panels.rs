//! Panels as windows: an extension's panel is a pane of its agent's layout,
//! there only while the agent has the extension on; a panel kept open the
//! old way becomes one, once; a device can view a panel as a page outside
//! the layout (ViewPanel). And what a checklist's panel and Needs you read
//! of it: notes on items in progress, when an item was asked about, what
//! holds up a lead's team, and items waiting on the person unasked.

use crate::common::{Client, View, apply_request, create_agent, create_project, home_of, send_message, start, temp_dir};
use factory_protocol::v1::{self, AgentStatus, client_message, entry::Kind, server_message::Body, view_node::Node};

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

fn turn(agent: &str, extension: &str, on: bool) -> client_message::Body {
    let change = v1::ExtensionChange { id: extension.into(), enabled: Some(on), ..Default::default() };
    client_message::Body::UpdateAgent(v1::UpdateAgent { agent_id: agent.into(), extension: Some(change), ..Default::default() })
}

fn lead(agent: &str, lead: &str) -> client_message::Body {
    client_message::Body::UpdateAgent(v1::UpdateAgent { agent_id: agent.into(), lead_id: Some(lead.into()), ..Default::default() })
}

fn leaf(id: &str, kind: &str, path: &str) -> v1::ViewNode {
    v1::ViewNode { id: id.into(), node: Some(Node::Leaf(v1::ViewLeaf { kind: kind.into(), path: path.into(), ..Default::default() })) }
}

fn row(children: Vec<v1::ViewNode>) -> v1::ViewNode {
    v1::ViewNode {
        id: "s".into(),
        node: Some(Node::Split(v1::ViewSplit { axis: v1::ViewAxis::Row.into(), children, weights: Vec::new() })),
    }
}

fn set_layout(agent: &str, root: Option<v1::ViewNode>) -> client_message::Body {
    client_message::Body::SetLayout(v1::SetLayout { agent_id: agent.into(), root, focus: None })
}

fn view_panel(agent: &str, extension: &str) -> client_message::Body {
    client_message::Body::ViewPanel(v1::ViewPanel { agent_id: agent.into(), extension_id: extension.into() })
}

/// The layout's panes, in order: kind and path.
fn panes(node: Option<&v1::ViewNode>) -> Vec<(String, String)> {
    fn walk(node: &v1::ViewNode, into: &mut Vec<(String, String)>) {
        match &node.node {
            Some(Node::Leaf(leaf)) => into.push((leaf.kind.clone(), leaf.path.clone())),
            Some(Node::Split(split)) => split.children.iter().for_each(|child| walk(child, into)),
            None => {}
        }
    }
    let mut panes = Vec::new();
    if let Some(node) = node {
        walk(node, &mut panes);
    }
    panes
}

fn pane(kind: &str, path: &str) -> (String, String) {
    (kind.to_owned(), path.to_owned())
}

/// A Factory with project Site and its agents Lead and Builder, Lead with
/// the checklist on.
async fn site(dir: &std::path::Path) -> (std::net::SocketAddr, std::sync::Arc<factoryd::Factory>, Client, View) {
    let (addr, factory) = start(dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_agent("site", "Lead", "")).await;
    apply_request(&mut client, &mut view, create_agent("site", "Builder", "")).await;
    ack(apply_request(&mut client, &mut view, turn("lead", "checklist", true)).await);
    (addr, factory, client, view)
}

#[tokio::test]
async fn a_panel_kept_open_the_old_way_becomes_a_pane_once() {
    let dir = temp_dir();
    let (addr, _factory, _client, _view) = site(&dir).await;
    // Kept the old way: Lead's checklist, and Builder's, which it has off.
    let db = rusqlite::Connection::open(home_of(addr).db_path()).expect("factory.db");
    db.execute("INSERT INTO open_panels (agent, extension) VALUES ('lead', 'checklist'), ('builder', 'checklist')", []).expect("kept");
    drop(db);

    let (addr, _again) = start(&dir).await;
    let (_client, workspace, _) = Client::connect(addr).await;
    let view = View { workspace, ..View::default() };
    // Right of the conversation, with a third of the room.
    let layout = view.agent("lead").layout.clone().expect("a layout");
    match &layout.node {
        Some(Node::Split(split)) => assert_eq!((split.axis(), split.weights.as_slice()), (v1::ViewAxis::Row, [2.0, 1.0].as_slice())),
        other => panic!("expected a split, got {other:?}"),
    }
    assert_eq!(panes(Some(&layout)), [pane("chat", ""), pane("extension", "checklist")]);
    // Older apps read it as the agent's open panel, for one release.
    assert_eq!(view.agent("lead").open_panel, "checklist");
    // One for an extension it has off is dropped.
    assert_eq!(view.agent("builder").layout, None);
    let db = rusqlite::Connection::open(home_of(addr).db_path()).expect("factory.db");
    let left: i64 = db.query_row("SELECT COUNT(*) FROM open_panels", [], |row| row.get(0)).expect("count");
    assert_eq!(left, 0, "the rows go");
    drop(db);

    // Once: another start leaves the layout as it is.
    let (addr, _third) = start(&dir).await;
    let (_client, workspace, _) = Client::connect(addr).await;
    let view = View { workspace, ..View::default() };
    assert_eq!(panes(view.agent("lead").layout.as_ref()), [pane("chat", ""), pane("extension", "checklist")]);
}

#[tokio::test]
async fn a_panel_pane_is_there_only_while_its_extension_is_on() {
    let dir = temp_dir();
    let (_addr, _factory, mut client, mut view) = site(&dir).await;
    let chat = || leaf("chat", "chat", "");
    // Refused: an extension the agent has off, one Claktory doesn't have,
    // and the same one twice.
    let off = refused(
        apply_request(&mut client, &mut view, set_layout("builder", Some(row(vec![chat(), leaf("p", "extension", "checklist")])))).await,
    );
    assert_eq!(off, "Checklist is off for this agent, so its panel can't be in its layout.");
    let unknown = refused(
        apply_request(&mut client, &mut view, set_layout("lead", Some(row(vec![chat(), leaf("p", "extension", "nonsense")])))).await,
    );
    assert!(unknown.contains("nonsense"), "{unknown}");
    let twice = vec![chat(), leaf("p", "extension", "checklist"), leaf("q", "extension", "checklist")];
    let twice = refused(apply_request(&mut client, &mut view, set_layout("lead", Some(row(twice)))).await);
    assert!(twice.contains("twice"), "{twice}");

    ack(apply_request(&mut client, &mut view, set_layout("lead", Some(row(vec![chat(), leaf("p", "extension", "checklist")])))).await);
    assert_eq!(view.agent("lead").open_panel, "checklist");
    // The selected agent's panel panes show their content.
    apply_request(&mut client, &mut view, select("lead")).await;
    view.follow(&mut client, |view| {
        view.extension_view.as_ref().is_some_and(|shown| (shown.agent_id.as_str(), shown.extension_id.as_str()) == ("lead", "checklist"))
    })
    .await;

    // Turned off, its pane goes; turned on again, it stays closed.
    ack(apply_request(&mut client, &mut view, turn("lead", "checklist", false)).await);
    view.follow(&mut client, |view| view.agent("lead").layout.is_none()).await;
    assert_eq!(view.agent("lead").open_panel, "");
    ack(apply_request(&mut client, &mut view, turn("lead", "checklist", true)).await);
    assert_eq!(view.agent("lead").layout, None);

    // An older app's OpenPanel opens it as a pane, in place of the first
    // panel when there is one; empty, it closes the first.
    let open = |extension: &str| client_message::Body::OpenPanel(v1::OpenPanel { extension_id: extension.into(), agent_id: "lead".into() });
    ack(apply_request(&mut client, &mut view, open("checklist")).await);
    assert_eq!(panes(view.agent("lead").layout.as_ref()), [pane("chat", ""), pane("extension", "checklist")]);
    ack(apply_request(&mut client, &mut view, turn("lead", "monitors", true)).await);
    ack(apply_request(&mut client, &mut view, open("monitors")).await);
    assert_eq!(panes(view.agent("lead").layout.as_ref()), [pane("chat", ""), pane("extension", "monitors")]);
    let off = refused(
        apply_request(
            &mut client,
            &mut view,
            client_message::Body::OpenPanel(v1::OpenPanel { extension_id: "checklist".into(), agent_id: "builder".into() }),
        )
        .await,
    );
    assert_eq!(off, "Checklist is off for this agent, so its panel can't open.");
    ack(apply_request(&mut client, &mut view, open("")).await);
    assert_eq!(view.agent("lead").layout, None);
}

#[tokio::test]
async fn a_device_views_a_panel_as_a_page_outside_the_layout() {
    let dir = temp_dir();
    let (addr, _factory, mut client, mut view) = site(&dir).await;
    apply_request(&mut client, &mut view, select("builder")).await;
    let (mut phone, workspace, _) = Client::connect(addr).await;
    let mut on_phone = View { workspace, ..View::default() };

    // Lead isn't selected, and its layout stays as it was.
    ack(apply_request(&mut phone, &mut on_phone, view_panel("lead", "checklist")).await);
    on_phone
        .follow(&mut phone, |view| {
            view.extension_view
                .as_ref()
                .is_some_and(|shown| (shown.agent_id.as_str(), shown.extension_id.as_str()) == ("lead", "checklist"))
        })
        .await;
    assert_eq!(on_phone.agent("lead").layout, None);
    assert_eq!(on_phone.agent("lead").open_panel, "");

    // Refused for an extension the agent has off, or one Claktory doesn't have.
    let off = refused(apply_request(&mut phone, &mut on_phone, view_panel("builder", "checklist")).await);
    assert_eq!(off, "Checklist is off for this agent, so its panel can't open.");
    assert!(matches!(apply_request(&mut phone, &mut on_phone, view_panel("lead", "nonsense")).await, Body::Error(_)));

    // Its content follows what changes while the page is open.
    on_phone.extension_view = None;
    call(&mut client, &mut view, "lead", "checklist_add", r#"{"items":["Ship it"]}"#).await;
    let items = |view: &View| match view.extension_view.as_ref().and_then(|shown| shown.body.clone()) {
        Some(v1::extension_view::Body::Checklist(checklist)) => checklist.items.len(),
        _ => 0,
    };
    on_phone.follow(&mut phone, |view| items(view) == 1).await;

    // Empty, it views none.
    ack(apply_request(&mut phone, &mut on_phone, view_panel("", "")).await);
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
async fn a_checklist_shows_notes_questions_and_what_holds_up_a_team() {
    let dir = temp_dir();
    let (_addr, _factory, mut client, mut view) = site(&dir).await;
    apply_request(&mut client, &mut view, create_agent("site", "Helper", "")).await;
    for agent in ["builder", "helper"] {
        ack(apply_request(&mut client, &mut view, turn(agent, "checklist", true)).await);
        ack(apply_request(&mut client, &mut view, lead(agent, "lead")).await);
    }
    call(&mut client, &mut view, "lead", "checklist_add", r#"{"items":["Ship the release","Tidy the docs"]}"#).await;
    call(&mut client, &mut view, "builder", "checklist_add", r#"{"items":["Build the APK","Pick the icon"]}"#).await;
    call(&mut client, &mut view, "helper", "checklist_add", r#"{"items":["Write the notes"]}"#).await;

    // A note on an item in progress shows with it.
    call(&mut client, &mut view, "lead", "checklist_update", r#"{"updates":[{"id":2,"status":"in_progress","note":"half the pages"}]}"#)
        .await;
    let lead_list = checklist(&mut client, &mut view, "lead").await;
    assert_eq!(lead_list.items[1].note, "half the pages");

    // Two of Lead's team wait on its #1: it holds them up.
    let on_ship = r#"{"updates":[{"id":1,"status":"blocked","waits_on":"item","ref":"Lead#1"}]}"#;
    call(&mut client, &mut view, "builder", "checklist_update", on_ship).await;
    assert!(checklist(&mut client, &mut view, "lead").await.holding_up.is_empty(), "one waiting isn't several");
    call(&mut client, &mut view, "helper", "checklist_update", on_ship).await;
    let holding = checklist(&mut client, &mut view, "lead").await.holding_up;
    assert_eq!(holding.len(), 1);
    let item = |agent: &str, id: u32| v1::ItemRef { agent_id: agent.into(), id };
    assert_eq!((holding[0].item.clone(), holding[0].text.as_str()), (Some(item("lead", 1)), "Ship the release"));
    assert_eq!(holding[0].waiting, [item("builder", 1), item("helper", 1)]);
    // An agent that leads no one has none.
    assert!(checklist(&mut client, &mut view, "builder").await.holding_up.is_empty());

    // Waiting on the person, unasked: in "Also waiting for you"; asked,
    // it's a card instead, and its item says when it was asked.
    let decide = r#"{"updates":[{"id":2,"status":"blocked","waits_on":"person_decision"}]}"#;
    call(&mut client, &mut view, "builder", "checklist_update", decide).await;
    view.follow(&mut client, |view| view.workspace.unasked_items.iter().any(|unasked| unasked.item == Some(item("builder", 2)))).await;
    let unasked = view.workspace.unasked_items.iter().find(|unasked| unasked.item == Some(item("builder", 2))).expect("unasked").clone();
    assert_eq!((unasked.text.as_str(), unasked.blocked_kind()), ("Pick the icon", v1::BlockedKind::PersonDecision));
    assert!(unasked.blocked_since_ms > 0);
    assert_eq!(checklist(&mut client, &mut view, "builder").await.items[1].asked_ms, 0);
    let asked =
        call(&mut client, &mut view, "builder", "ask_person", r#"{"title":"Round or square?","body":"For the icon.","item":"2"}"#).await;
    assert!(asked.starts_with("Asked the person"), "{asked}");
    view.follow(&mut client, |view| view.workspace.unasked_items.is_empty()).await;
    assert!(checklist(&mut client, &mut view, "builder").await.items[1].asked_ms > 0);
}
