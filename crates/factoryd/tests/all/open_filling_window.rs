//! How each kind of window opens by default (Settings → Display; the
//! settings file's `display.open_filling_window`): the person sets it, Rivet
//! sets it with the settings tool, and an agent's `show` follows it.

use crate::common::{Client, MODEL, View, apply_request, send_message, start, temp_dir};
use factory_protocol::v1::{self, AgentStatus, client_message, entry::Kind, server_message::Body, view_node::Node};
use std::collections::BTreeMap;

fn idle(view: &View, agent: &str) -> bool {
    let agent = view.agent(agent);
    agent.status() == AgentStatus::Idle && agent.queued_messages == 0
}

/// `agent` calls `tool` with `args`; returns what it said.
async fn call(client: &mut Client, view: &mut View, agent: &str, tool: &str, args: serde_json::Value) -> String {
    apply_request(client, view, client_message::Body::SelectAgent(v1::SelectAgent { agent_id: agent.into() })).await;
    let before = view.entries.len();
    apply_request(client, view, send_message(agent, &format!("call {tool} {args}"))).await;
    view.follow(client, |view| view.entries.len() >= before + 3 && idle(view, agent)).await;
    view.entries[before..]
        .iter()
        .find_map(|entry| match &entry.kind {
            Some(Kind::ToolCall(call)) => Some(call.output.clone()),
            _ => None,
        })
        .expect("the call")
}

fn shown(view: &View) -> BTreeMap<String, bool> {
    view.workspace.settings.clone().expect("settings").open_filling_window
}

fn set(kinds: &[(&str, bool)]) -> client_message::Body {
    let kinds = kinds.iter().map(|(kind, fills)| ((*kind).to_owned(), *fills)).collect();
    client_message::Body::UpdateSettings(v1::UpdateSettings {
        open_filling_window: Some(v1::OpenFillingWindow { kinds }),
        ..Default::default()
    })
}

fn kept(dir: &std::path::Path) -> serde_json::Value {
    let text = std::fs::read_to_string(dir.join("home/config.json")).expect("config.json");
    serde_json::from_str::<serde_json::Value>(&text).expect("json")["display"]["open_filling_window"].clone()
}

/// A config.json with Rivet, an admin, and Lea, who isn't.
async fn started(dir: &std::path::Path) -> (Client, View) {
    std::fs::create_dir_all(dir.join("home")).expect("home");
    let config = serde_json::json!({"agents": [
        {"id": "rivet", "name": "Rivet", "model": MODEL, "effort": "off", "extensions": {"agents": {"admin": true}}},
        {"id": "lea", "name": "Lea", "model": MODEL, "effort": "off", "extensions": {"viewer": {"enabled": true}}},
    ]});
    std::fs::write(dir.join("home/config.json"), config.to_string()).expect("config");
    let (addr, _factory) = start(dir).await;
    let (client, workspace, _) = Client::connect(addr).await;
    (client, View { workspace, ..View::default() })
}

#[tokio::test]
async fn the_person_sets_how_each_kind_of_window_opens_and_an_unknown_kind_changes_nothing() {
    let dir = temp_dir();
    let (mut client, mut view) = started(&dir).await;
    assert!(shown(&view).is_empty(), "every kind opens as it always has");

    let reply = apply_request(&mut client, &mut view, set(&[("pdf", true), ("settings", false), ("app:charts", true)])).await;
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
    let expected: BTreeMap<String, bool> = [("pdf", true), ("settings", false), ("app:charts", true)].map(|(kind, fills)| (kind.to_owned(), fills)).into();
    assert_eq!(shown(&view), expected);
    assert_eq!(kept(&dir), serde_json::json!({"app:charts": true, "pdf": true, "settings": false}));

    // The conversation isn't a window of its own, nor is an app without an
    // id: refused, saying which, and the setting stays whole.
    for kind in ["chat", "app:", "pdfs"] {
        match apply_request(&mut client, &mut view, set(&[("text", true), (kind, true)])).await {
            Body::Error(error) => {
                assert_eq!(error.code(), v1::ErrorCode::InvalidRequest);
                assert_eq!(error.message, format!("\"{kind}\" isn't a kind of window Claktory opens."));
            }
            other => panic!("{kind} wasn't refused: {other:?}"),
        }
    }
    assert_eq!(shown(&view), expected);

    // An empty map puts every kind back, and the file loses the key.
    assert!(matches!(apply_request(&mut client, &mut view, set(&[])).await, Body::Ack(_)));
    assert!(shown(&view).is_empty());
    assert_eq!(kept(&dir), serde_json::Value::Null);
}

#[tokio::test]
async fn rivet_sets_how_windows_open_with_the_settings_tool_only_for_the_kinds_it_names() {
    let dir = temp_dir();
    let (mut client, mut view) = started(&dir).await;
    let read = call(&mut client, &mut view, "rivet", "settings", serde_json::json!({})).await;
    assert!(read.contains("Windows: every kind opens as it does by default\n"), "{read}");

    let changed = call(&mut client, &mut view, "rivet", "settings", serde_json::json!({"open_filling_window": {"pdf": true, "map": false}})).await;
    assert!(changed.starts_with("Changed: how windows open."), "{changed}");
    assert!(changed.contains("Windows: filling the window pdf; as a pane map; the rest as by default\n"), "{changed}");

    // null puts one back; the others stay.
    let changed = call(&mut client, &mut view, "rivet", "settings", serde_json::json!({"open_filling_window": {"pdf": null}})).await;
    assert!(changed.contains("Windows: as a pane map; the rest as by default\n"), "{changed}");
    assert_eq!(shown(&view), BTreeMap::from([("map".to_owned(), false)]));

    let refused = call(&mut client, &mut view, "rivet", "settings", serde_json::json!({"open_filling_window": {"chat": true}})).await;
    assert_eq!(refused, "\"chat\" isn't a kind of window Claktory opens.");
    assert_eq!(shown(&view), BTreeMap::from([("map".to_owned(), false)]));
}

#[tokio::test]
async fn a_file_an_agent_shows_fills_the_window_when_its_kind_is_set_to() {
    let dir = temp_dir();
    let (mut client, mut view) = started(&dir).await;
    let notes = dir.join("notes.md");
    std::fs::write(&notes, "# Notes\n").expect("a file");
    let image = dir.join("dot.png");
    std::fs::write(&image, b"\x89PNG\r\n\x1a\n").expect("an image");

    // Text as it always opens: a pane, nothing expanded.
    call(&mut client, &mut view, "lea", "show", serde_json::json!({"path": notes.display().to_string()})).await;
    assert_eq!(view.agent("lea").layout_focus, "");

    // Images set to fill: the image's new pane is the one filling the window.
    assert!(matches!(apply_request(&mut client, &mut view, set(&[("image", true)])).await, Body::Ack(_)));
    call(&mut client, &mut view, "lea", "show", serde_json::json!({"path": image.display().to_string(), "kind": "image"})).await;
    let pane = pane_of(view.agent("lea").layout.as_ref(), "/dot.png");
    assert_eq!(view.agent("lea").layout_focus, pane);

    // Text set to fill: the text, already open, comes to fill it.
    assert!(matches!(apply_request(&mut client, &mut view, set(&[("text", true)])).await, Body::Ack(_)));
    call(&mut client, &mut view, "lea", "show", serde_json::json!({"path": notes.display().to_string()})).await;
    assert_eq!(view.agent("lea").layout_focus, pane_of(view.agent("lea").layout.as_ref(), "/notes.md"));
}

/// The id of the pane showing a file whose path ends so.
fn pane_of(node: Option<&v1::ViewNode>, path: &str) -> String {
    fn find(node: &v1::ViewNode, path: &str) -> Option<String> {
        match &node.node {
            Some(Node::Leaf(leaf)) if leaf.path.ends_with(path) => Some(node.id.clone()),
            Some(Node::Split(split)) => split.children.iter().find_map(|child| find(child, path)),
            _ => None,
        }
    }
    node.and_then(|node| find(node, path)).expect("its pane")
}
