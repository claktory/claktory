//! Containing agents' commands for an admin agent: the settings tool says
//! whether it's on; settings_containment turns it on at once, and turning
//! it off is only ever a card that the person's approval makes.

use serde_json::json;

use crate::common::{Client, MODEL, Scripted, View, apply_request, home, start_with_models, temp_dir};
use crate::pipes::call;
use crate::rivet_cards::{answer, cards, told};
use factory_protocol::v1::{self, client_message::Body as Request};

fn contained(view: &View) -> bool {
    view.workspace.settings.as_ref().is_some_and(|settings| settings.command_containment)
}

#[tokio::test(flavor = "multi_thread")]
async fn rivet_turns_containment_on_and_only_the_persons_approval_turns_it_off() {
    let dir = temp_dir();
    std::fs::create_dir_all(dir.join("home")).expect("home");
    let config = json!({
        "agents": [
            {"id": "rivet", "name": "Rivet", "model": MODEL, "effort": "off", "extensions": {"agents": {"admin": true}}},
        ],
    });
    std::fs::write(dir.join("home/config.json"), config.to_string()).expect("config");
    let (addr, factory) = start_with_models(&dir, std::sync::Arc::new(Scripted::signed_in())).await;
    let (mut person, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };

    let read = call(&mut person, &mut view, "rivet", "settings", "{}").await;
    assert!(read.contains("Contain agents' commands: off ("), "{read}");
    let said = call(&mut person, &mut view, "rivet", "settings_containment", r#"{"on": false, "reason": "x"}"#).await;
    assert_eq!(said, "Contain agents' commands is off already. Nothing was asked.");

    // On, where this computer can't contain commands: refused, as the person's switch is.
    factoryd::sandbox::set_namespace_refused_for_test(&factory);
    let said = call(&mut person, &mut view, "rivet", "settings_containment", r#"{"on": true}"#).await;
    assert!(said.contains(factoryd::sandbox::NO_NAMESPACE) && said.ends_with("Nothing was changed."), "{said}");
    assert!(!contained(&view));
    let read = call(&mut person, &mut view, "rivet", "settings", "{}").await;
    assert!(read.contains(&format!("this computer can't contain them: {}", factoryd::sandbox::NO_NAMESPACE)), "{read}");
    factoryd::sandbox::set_namespace_given_for_test(&factory);

    // Off, from on: a card, and nothing until the person approves.
    let db = rusqlite::Connection::open(home(&dir).db_path()).expect("factory.db");
    db.execute("INSERT INTO sandbox_settings (name, value) VALUES ('contain', 1) ON CONFLICT (name) DO UPDATE SET value = 1", [])
        .expect("contained");
    let said = call(&mut person, &mut view, "rivet", "settings_containment", r#"{"on": false}"#).await;
    assert!(said.starts_with("Give a reason"), "{said}");
    let said =
        call(&mut person, &mut view, "rivet", "settings_containment", r#"{"on": false, "reason": "Matt's build needs his gpg setup."}"#)
            .await;
    assert!(said.starts_with("Asked "), "{said}");
    let (seq, card) = cards(&view).pop().expect("a card");
    assert_eq!(card.title, "Rivet asks to turn off Contain agents' commands");
    assert!(
        card.action_description.starts_with("Approving turns off Contain agents' commands for every agent here"),
        "{}",
        card.action_description
    );
    assert!(!card.action_description.contains("gpg"), "Rivet's words stay apart: {}", card.action_description);
    assert_eq!(card.action_reason, "Matt's build needs his gpg setup.");
    let again = call(&mut person, &mut view, "rivet", "settings_containment", r#"{"on": false, "reason": "Again."}"#).await;
    assert!(again.contains("already waits"), "{again}");

    // Dismissed: still on, and not asked again for a day.
    apply_request(&mut person, &mut view, Request::SelectAgent(v1::SelectAgent { agent_id: "rivet".into() })).await;
    apply_request(&mut person, &mut view, answer(seq, true)).await;
    let read = call(&mut person, &mut view, "rivet", "settings", "{}").await;
    assert!(read.contains("Contain agents' commands: on (as the person chose)"), "{read}");
    let again = call(&mut person, &mut view, "rivet", "settings_containment", r#"{"on": false, "reason": "Again."}"#).await;
    assert!(again.contains("less than a day ago"), "{again}");
    db.execute("UPDATE asks SET decided = decided - 25 * 3600 * 1000 WHERE state = 'dismissed'", []).expect("a day later");

    // Approved: off.
    call(&mut person, &mut view, "rivet", "settings_containment", r#"{"on": false, "reason": "Matt asked."}"#).await;
    let (seq, _) = cards(&view).pop().expect("a card");
    apply_request(&mut person, &mut view, Request::SelectAgent(v1::SelectAgent { agent_id: "rivet".into() })).await;
    apply_request(&mut person, &mut view, answer(seq, false)).await;
    told(&mut person, &mut view, "Contain agents' commands is off").await;
    view.follow(&mut person, |view| !contained(view)).await;

    // A card approved after the person turned it off themselves changes nothing.
    db.execute("UPDATE sandbox_settings SET value = 1 WHERE name = 'contain'", []).expect("contained again");
    call(&mut person, &mut view, "rivet", "settings_containment", r#"{"on": false, "reason": "Matt asked again."}"#).await;
    let (seq, _) = cards(&view).pop().expect("a card");
    apply_request(&mut person, &mut view, Request::SetCommandContainment(v1::SetCommandContainment { on: false })).await;
    apply_request(&mut person, &mut view, Request::SelectAgent(v1::SelectAgent { agent_id: "rivet".into() })).await;
    match apply_request(&mut person, &mut view, answer(seq, false)).await {
        v1::server_message::Body::Error(error) => assert!(error.message.contains("is off already"), "{}", error.message),
        other => panic!("not refused: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_admin_agent_has_the_switch() {
    let dir = temp_dir();
    let (addr, _factory) = crate::common::start(&dir).await;
    let (mut person, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut person, &mut view, crate::common::create_project("Site", &dir.join("site"))).await;
    apply_request(&mut person, &mut view, crate::common::create_agent("site", "Builder", "")).await;
    let said = call(&mut person, &mut view, "builder", "settings_containment", r#"{"on": false, "reason": "x"}"#).await;
    assert!(!said.starts_with("Asked "), "{said}");
    assert!(cards(&view).is_empty());
}
