//! Asking for Docker (`ask_for_docker`): only the person's approval of the
//! card an agent opens turns it on, for the agent it was asked for; an
//! admin agent asks for another, naming it.

use serde_json::json;

use crate::common::{Client, MODEL, Scripted, View, apply_request, create_agent, create_project, home, start_with_models, temp_dir};
use crate::pipes::call;
use crate::rivet_cards::{cards, told};
use factory_protocol::v1::{self, client_message::Body as Request};

fn answer(agent: &str, seq: u64, dismiss: bool) -> Request {
    Request::AnswerAsk(v1::AnswerAsk { agent_id: agent.into(), seq, dismiss, ..Default::default() })
}

fn select(agent: &str) -> Request {
    Request::SelectAgent(v1::SelectAgent { agent_id: agent.into() })
}

fn docker(view: &View, agent: &str) -> bool {
    view.agent(agent).extensions.iter().any(|extension| extension.id == "docker" && extension.enabled)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_asks_for_docker_and_only_the_persons_approval_turns_it_on() {
    let dir = temp_dir();
    std::fs::create_dir_all(dir.join("home")).expect("home");
    let config = json!({
        "agents": [
            {"id": "rivet", "name": "Rivet", "model": MODEL, "effort": "off", "extensions": {"agents": {"admin": true}}},
        ],
    });
    std::fs::write(dir.join("home/config.json"), config.to_string()).expect("config");
    let (addr, _factory) = start_with_models(&dir, std::sync::Arc::new(Scripted::signed_in())).await;
    let (mut person, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut person, &mut view, create_project("Site", &dir.join("site"))).await;
    for name in ["Builder", "Cy"] {
        apply_request(&mut person, &mut view, create_agent("site", name, "")).await;
    }

    // Uncontained, docker runs as it is: nothing to ask.
    let said = call(&mut person, &mut view, "builder", "ask_for_docker", r#"{"reason": "The site's tests need Postgres."}"#).await;
    assert!(said.contains("doesn't contain agents' commands here, so run docker as it is"), "{said}");
    let db = rusqlite::Connection::open(home(&dir).db_path()).expect("factory.db");
    db.execute("INSERT INTO sandbox_settings (name, value) VALUES ('contain', 1) ON CONFLICT (name) DO UPDATE SET value = 1", [])
        .expect("contained");

    // Dismissed: nothing is on, and it isn't asked again for a day.
    call(&mut person, &mut view, "builder", "ask_for_docker", r#"{"reason": "The site's tests need Postgres."}"#).await;
    let (seq, card) = cards(&view).pop().expect("a card");
    assert_eq!(card.title, "Builder asks to use Docker");
    assert!(card.action_description.contains("can reach the internet"), "{}", card.action_description);
    assert_eq!(card.action_reason, "The site's tests need Postgres.");
    let again = call(&mut person, &mut view, "builder", "ask_for_docker", r#"{"reason": "Still Postgres."}"#).await;
    assert!(again.contains("already waits"), "{again}");
    apply_request(&mut person, &mut view, select("builder")).await;
    apply_request(&mut person, &mut view, answer("builder", seq, true)).await;
    assert!(!docker(&view, "builder"));
    let again = call(&mut person, &mut view, "builder", "ask_for_docker", r#"{"reason": "Still Postgres."}"#).await;
    assert!(again.contains("less than a day ago"), "{again}");
    db.execute("UPDATE asks SET decided = decided - 25 * 3600 * 1000 WHERE state = 'dismissed'", []).expect("a day later");

    // Rivet asks for Builder, by name; approved, it's on for Builder.
    let said =
        call(&mut person, &mut view, "rivet", "ask_for_docker", r#"{"agent": "Builder", "reason": "Builder's tests need Postgres."}"#)
            .await;
    assert!(said.starts_with("Asked "), "{said}");
    let (seq, card) = cards(&view).pop().expect("a card");
    assert_eq!(card.title, "Rivet asks to let Builder use Docker");
    apply_request(&mut person, &mut view, answer("rivet", seq, false)).await;
    told(&mut person, &mut view, "Docker is on for Builder").await;
    view.follow(&mut person, |view| docker(view, "builder")).await;
    assert!(!docker(&view, "cy"), "only the agent asked for");
    let again = call(&mut person, &mut view, "rivet", "ask_for_docker", r#"{"agent": "builder", "reason": "Postgres"}"#).await;
    assert_eq!(again, "Docker is on for Builder already.");

    // A card for an agent that's gone turns nothing on.
    call(&mut person, &mut view, "rivet", "ask_for_docker", r#"{"agent": "cy", "reason": "Cy's tests need Redis."}"#).await;
    let (seq, _) = cards(&view).pop().expect("a card");
    apply_request(&mut person, &mut view, Request::DeleteAgent(v1::DeleteAgent { agent_id: "cy".into() })).await;
    apply_request(&mut person, &mut view, create_agent("site", "Cy", "")).await;
    apply_request(&mut person, &mut view, select("rivet")).await;
    match apply_request(&mut person, &mut view, answer("rivet", seq, false)).await {
        v1::server_message::Body::Error(error) => assert!(error.message.contains("no longer in this Claktory"), "{}", error.message),
        other => panic!("not refused: {other:?}"),
    }
    assert!(!docker(&view, "cy"));
}
