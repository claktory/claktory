//! The app's shortcuts: Back and Forward's bindings, with their defaults,
//! changed from Settings (SetShortcut) or the settings file, every device
//! seeing them in the Workspace; bindings that can't work refused, saying why.

use crate::common::{Client, View, apply_request, home_of, start, temp_dir};
use factory_protocol::v1::{self, client_message::Body as Request, server_message::Body};
use serde_json::json;

fn binding(keys: &str, platforms: &[&str]) -> v1::ShortcutBinding {
    v1::ShortcutBinding { keys: keys.into(), platforms: platforms.iter().map(|platform| (*platform).to_owned()).collect() }
}

fn set(action: &str, bindings: &[v1::ShortcutBinding]) -> Request {
    Request::SetShortcut(v1::SetShortcut { action: action.into(), bindings: bindings.to_vec(), reset: false })
}

fn reset(action: &str) -> Request {
    Request::SetShortcut(v1::SetShortcut { action: action.into(), bindings: Vec::new(), reset: true })
}

fn shortcut(view: &View, action: &str) -> v1::Shortcut {
    view.workspace.shortcuts.iter().find(|shortcut| shortcut.action == action).cloned().expect("listed")
}

fn keys(shortcut: &v1::Shortcut) -> Vec<(String, Vec<String>)> {
    shortcut.bindings.iter().map(|binding| (binding.keys.clone(), binding.platforms.clone())).collect()
}

fn ack(reply: Body) {
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
}

fn refused(reply: Body) -> String {
    match reply {
        Body::Error(error) => error.message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn shortcuts_start_at_their_defaults_and_change_from_settings_or_the_settings_file() {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let actions: Vec<&str> = view.workspace.shortcuts.iter().map(|shortcut| shortcut.action.as_str()).collect();
    assert_eq!(actions, ["back", "forward", "checklist_layout"]);
    assert_eq!(keys(&shortcut(&view, "checklist_layout")), [("Primary+b".to_owned(), vec![])]);
    let back = shortcut(&view, "back");
    let defaults = vec![
        ("MouseBack".to_owned(), vec![]),
        ("Primary+[".to_owned(), vec![]),
        ("Alt+ArrowLeft".to_owned(), vec!["windows".to_owned(), "linux".to_owned()]),
    ];
    assert_eq!((keys(&back), back.changed), (defaults.clone(), false));
    assert_eq!(back.bindings, back.defaults);
    let config = || -> serde_json::Value { serde_json::from_slice(&std::fs::read(home_of(addr).config_path()).expect("config")).expect("JSON") };
    assert!(config().get("shortcuts").is_none(), "nothing written while all are defaults");

    // From Settings: one default turned off and a key recorded, kept in one order.
    ack(apply_request(&mut client, &mut view, set("back", &[binding("MouseBack", &[]), binding("Shift+b+Primary", &["macos"])])).await);
    let back = shortcut(&view, "back");
    assert_eq!(keys(&back), [("MouseBack".to_owned(), vec![]), ("Primary+Shift+b".to_owned(), vec!["macos".to_owned()])]);
    assert!(back.changed && !shortcut(&view, "forward").changed);
    assert_eq!(config()["shortcuts"], json!({"back": ["MouseBack", {"keys": "Primary+Shift+b", "platforms": ["macos"]}]}));
    // All off is an empty list; the defaults again are no change at all.
    ack(apply_request(&mut client, &mut view, set("forward", &[])).await);
    assert!(shortcut(&view, "forward").bindings.is_empty() && shortcut(&view, "forward").changed);
    ack(apply_request(&mut client, &mut view, reset("forward")).await);
    ack(apply_request(&mut client, &mut view, set("back", &back.defaults)).await);
    assert!(!shortcut(&view, "back").changed && !shortcut(&view, "forward").changed);
    assert!(config().get("shortcuts").is_none());

    // Rivet's way: the settings file, which every device then shows.
    let mut edited = config();
    edited["shortcuts"] = json!({"forward": ["MouseForward", {"keys": "Alt+ArrowRight", "platforms": ["macos"]}]});
    std::fs::write(home_of(addr).config_path(), serde_json::to_vec_pretty(&edited).expect("JSON")).expect("written");
    view.follow(&mut client, |view| shortcut(view, "forward").changed).await;
    assert_eq!(keys(&shortcut(&view, "forward")), [("MouseForward".to_owned(), vec![]), ("Alt+ArrowRight".to_owned(), vec!["macos".to_owned()])]);
    assert_eq!(keys(&shortcut(&view, "back")), defaults);
}

#[tokio::test]
async fn a_binding_that_cant_work_is_refused_saying_why() {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    for (request, why) in [
        (set("back", &[binding("b", &[])]), "\"b\" needs Primary (⌘ or Ctrl), Control, Alt or Meta with it, or it would take the key from your typing."),
        (set("back", &[binding("Primary+Meta+[", &[])]), "can't have Primary and Meta together"),
        (set("forward", &[binding("Primary+[", &[])]), "Primary+[ already goes Back by default, so it can't go Forward too."),
        (set("back", &[binding("Primary+b", &[]), binding("b+Primary", &["linux"])]), "Primary+b is in Back twice."),
        (set("back", &[binding("Primary+b", &["ios"])]), "\"ios\" isn't a platform: macos, windows, linux, ipados."),
        (set("back", &vec![binding("MouseBack", &[]); 9]), "Back has 9 keys; at most 8."),
        (set("up", &[binding("Primary+b", &[])]), "There's no shortcut \"up\": the shortcuts are back, forward and checklist_layout."),
        (reset("up"), "There's no shortcut \"up\""),
    ] {
        let said = refused(apply_request(&mut client, &mut view, request).await);
        assert!(said.contains(why), "{said}");
    }
    // The same key on different platforms is two bindings, not a clash.
    ack(apply_request(&mut client, &mut view, set("back", &[binding("Alt+ArrowLeft", &["windows"]), binding("Alt+ArrowLeft", &["linux"])])).await);
    assert!(shortcut(&view, "back").changed);

    // A settings file that breaks them is refused as a whole, saying why,
    // and the shortcuts stay as they were.
    let path = home_of(addr).config_path();
    let mut config: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).expect("config")).expect("JSON");
    let kept = config.clone();
    config["shortcuts"] = json!({"forward": ["Primary+F"]});
    std::fs::write(&path, serde_json::to_vec_pretty(&config).expect("JSON")).expect("written");
    view.follow(&mut client, |view| !view.workspace.config_error.is_empty()).await;
    assert!(view.workspace.config_error.contains("Write the letter in \"Primary+F\" in lowercase (\"f\")"), "{}", view.workspace.config_error);
    assert!(!shortcut(&view, "forward").changed);
    std::fs::write(&path, serde_json::to_vec_pretty(&kept).expect("JSON")).expect("written");
    view.follow(&mut client, |view| view.workspace.config_error.is_empty()).await;
}

/// A shortcut added after people set their own keys gives way to a key one
/// of them already gave another action, so their settings still read.
#[tokio::test]
async fn a_later_shortcut_s_default_gives_way_to_a_key_the_person_already_gave_another() {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let path = home_of(addr).config_path();
    let mut config: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).expect("config")).expect("JSON");
    config["shortcuts"] = json!({"back": ["MouseBack", "Primary+b"]});
    std::fs::write(&path, serde_json::to_vec_pretty(&config).expect("JSON")).expect("written");
    view.follow(&mut client, |view| shortcut(view, "back").changed).await;
    assert!(view.workspace.config_error.is_empty(), "{}", view.workspace.config_error);
    let layout = shortcut(&view, "checklist_layout");
    assert!(layout.bindings.is_empty() && !layout.changed, "{layout:?}");

    // Given back, the default is its own again.
    ack(apply_request(&mut client, &mut view, reset("back")).await);
    assert_eq!(keys(&shortcut(&view, "checklist_layout")), [("Primary+b".to_owned(), vec![])]);
    // The older shortcuts' defaults still don't give way.
    let said = refused(apply_request(&mut client, &mut view, set("checklist_layout", &[binding("Primary+[", &[])])).await);
    assert!(said.contains("Primary+[ already goes Back by default"), "{said}");
}
