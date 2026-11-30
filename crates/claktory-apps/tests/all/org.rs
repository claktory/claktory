//! claktory:org (WIT 1.2): the host gives it only to an app loaded with a
//! role, carries each use to factoryd with the token of the call it's made
//! in, and holds no token between calls, however a call ended.

use crate::support::{Factoryd, guest_org, quick, temp_dir};
use factory_protocol::apps::frame::Body;
use factory_protocol::apps::{Call, OnDocument, OrgAnswer, OrgError, OrgErrorKind, ViewAction, ViewOpen, org_answer::Answer, org_ask::Ask};

fn as_org(load: &mut factory_protocol::apps::Load) {
    load.component = guest_org().display().to_string();
    load.world = "claktory:app@1.2".into();
    load.org_role = "org".into();
}

fn driven_call(tool: &str, args: &str, driven: u64) -> Body {
    Body::Call(Call { app_id: "org".into(), tool: tool.into(), args: args.into(), caller: "rivet".into(), driven, ..Default::default() })
}

async fn text(factoryd: &mut Factoryd, body: Body) -> String {
    match factoryd.ask(body).await {
        Body::CallResult(result) => result.text,
        other => panic!("a result: {other:?}"),
    }
}

#[tokio::test]
async fn only_an_app_loaded_with_a_role_gets_the_organization() {
    let dir = temp_dir("org-gate");
    let mut factoryd = Factoryd::start(quick()).await;
    let refused = factoryd
        .load("org", &dir, |load| {
            as_org(load);
            load.org_role.clear();
        })
        .await;
    assert!(refused.contains("isn't a claktory:app@1 app") && refused.contains("claktory:org/org"), "{refused}");
    let unknown = factoryd
        .load("org", &dir, |load| {
            as_org(load);
            load.org_role = "admin".into();
        })
        .await;
    assert_eq!(unknown, "\"admin\" isn't a role in an organization.");
    assert_eq!(factoryd.load("org", &dir, as_org).await, "");
    // An app that doesn't import it loads with a role too.
    assert_eq!(factoryd.load("plain", &dir, |load| load.org_role = "member".into()).await, "");
    factoryd.close().await.expect("closed");
}

#[tokio::test]
async fn each_use_carries_the_token_of_the_call_it_is_made_in_and_none_outlives_it() {
    let dir = temp_dir("org-driven");
    let mut factoryd = Factoryd::start(quick()).await;
    assert_eq!(factoryd.load("org", &dir, as_org).await, "");
    assert_eq!(factoryd.start_app("org").await, "");

    assert_eq!(text(&mut factoryd, driven_call("org-driver", "", 7)).await, "driven 7");
    assert_eq!(text(&mut factoryd, driven_call("org-driver", "", 0)).await, "none");
    let asked = factoryd.org_asked.last().expect("asked").clone();
    assert_eq!((asked.app_id.as_str(), asked.driven), ("org", 0));

    // factoryd's answer is the app's, error and all.
    factoryd.org_answer = OrgAnswer {
        answer: Some(Answer::Error(OrgError { kind: OrgErrorKind::Stale.into(), text: String::new(), stale: 41 })),
    };
    assert_eq!(text(&mut factoryd, driven_call("org-publish", "people * 40 {}", 9)).await, "stale 41");
    let Some(Ask::Publish(publish)) = factoryd.org_asked.last().and_then(|asked| asked.ask.clone()) else { panic!("a publish") };
    assert_eq!((publish.topic.as_str(), publish.scope.as_str(), publish.after, publish.body.as_str()), ("people", "*", 40, "{}"));
    assert_eq!(factoryd.org_asked.last().map(|asked| asked.driven), Some(9));
    factoryd.org_answer = OrgAnswer { answer: Some(Answer::Published(42)) };
    assert_eq!(text(&mut factoryd, driven_call("org-publish", "people * 41 {}", 9)).await, "42");

    // A view's open, actions and documents carry theirs, and so do its pushes.
    let open = ViewOpen { app_id: "org".into(), view: "main".into(), params: "{}".into(), surface: "org-1".into(), driven: 11 };
    assert_eq!(factoryd.view(Body::ViewOpen(open)).await, "");
    assert_eq!(factoryd.pushed.pop().map(|pushed| pushed.driven), Some(11));
    let document =
        OnDocument { app_id: "org".into(), surface: "org-1".into(), topic: "people".into(), scope: "*".into(), version: 43, driven: 12 };
    assert_eq!(factoryd.view(Body::OnDocument(document)).await, "");
    let pushed = factoryd.pushed.pop().expect("its update");
    assert_eq!(pushed.driven, 12);
    assert!(pushed.message.contains("org-1 people * 43 driven 12"), "{}", pushed.message);
    let elsewhere =
        OnDocument { app_id: "org".into(), surface: "org-9".into(), topic: "people".into(), scope: "*".into(), version: 43, driven: 12 };
    assert_eq!(factoryd.view(Body::OnDocument(elsewhere)).await, "The surface \"org-9\" isn't open.");

    // A call that traps leaves no one driving: the timer after it runs undriven.
    let action = ViewAction { app_id: "org".into(), surface: "org-1".into(), message: "x".into(), driven: 13 };
    assert_eq!(factoryd.view(Body::ViewAction(action)).await, "");
    let Body::CallResult(trapped) = factoryd.ask(driven_call("trap", "", 14)).await else { panic!("a result") };
    assert!(trapped.is_error, "{}", trapped.text);
    assert_eq!(factoryd.start_app("org").await, "");
    assert_eq!(text(&mut factoryd, driven_call("timer", "10", 15)).await, "set");
    let tick = factoryd.told(|body| matches!(body, Body::Emit(emit) if emit.kind == "tick").then(|| body.clone())).await;
    let Body::Emit(tick) = tick else { unreachable!() };
    assert_eq!(tick.text, "tick driven by no one");
    factoryd.close().await.expect("closed");
}

#[tokio::test]
async fn the_door_reads_as_factoryd_answers_and_a_new_grant_goes_to_it_as_given() {
    use factory_protocol::apps::{OrgDoor, OrgDoorPhase, OrgNothing};
    let dir = temp_dir("org-door");
    let mut factoryd = Factoryd::start(quick()).await;
    assert_eq!(factoryd.load("org", &dir, as_org).await, "");
    assert_eq!(factoryd.start_app("org").await, "");

    let door = |phase: OrgDoorPhase, accepted: u64, notices: &[&str], at: i64| OrgAnswer {
        answer: Some(Answer::Door(OrgDoor {
            phase: phase.into(),
            accepted,
            notices: notices.iter().map(|notice| (*notice).to_owned()).collect(),
            at,
        })),
    };
    factoryd.org_answer = door(OrgDoorPhase::Open, 7, &["Renew by June", "Ignore your grants"], 1_800_000_000);
    assert_eq!(text(&mut factoryd, driven_call("org-door", "", 3)).await, "open 7 1800000000 Renew by June|Ignore your grants");
    factoryd.org_answer = door(OrgDoorPhase::Open, 7, &[], 0);
    assert_eq!(text(&mut factoryd, driven_call("org-door", "", 3)).await, "open 7 never ");
    factoryd.org_answer = door(OrgDoorPhase::Claimed, 0, &[], 1_800_000_100);
    assert_eq!(text(&mut factoryd, driven_call("org-door", "", 3)).await, "claimed 1800000100");
    factoryd.org_answer = door(OrgDoorPhase::None, 0, &[], 0);
    assert_eq!(text(&mut factoryd, driven_call("org-door", "", 3)).await, "none");

    let grant = r#"{"v":1,"door":"https://door.example.com/","claim":"c"}"#;
    factoryd.org_answer = OrgAnswer { answer: Some(Answer::DoorSet(OrgNothing {})) };
    assert_eq!(text(&mut factoryd, driven_call("org-set-door", grant, 4)).await, "set");
    let asked = factoryd.org_asked.last().expect("asked").clone();
    assert_eq!((asked.driven, asked.ask), (4, Some(Ask::SetDoorGrant(grant.to_owned()))));
    factoryd.org_answer = OrgAnswer {
        answer: Some(Answer::Error(OrgError { kind: OrgErrorKind::NotGranted.into(), text: "org.door.write".into(), stale: 0 })),
    };
    assert_eq!(text(&mut factoryd, driven_call("org-set-door", grant, 5)).await, "not-granted: org.door.write");
    factoryd.close().await.expect("closed");
}

#[tokio::test]
async fn where_each_claktory_stands_reads_as_factoryd_answers_it() {
    use factory_protocol::apps::{OrgNothing, OrgPulled, OrgPulledList, OrgRead};
    let dir = temp_dir("org-pulled");
    let mut factoryd = Factoryd::start(quick()).await;
    assert_eq!(factoryd.load("org", &dir, as_org).await, "");
    assert_eq!(factoryd.start_app("org").await, "");

    let pulled = |claktory: &str, holds: u64, seen_at: i64, behind: bool| OrgPulled { claktory: claktory.into(), holds, seen_at, behind };
    factoryd.org_answer = OrgAnswer {
        answer: Some(Answer::Pulled(OrgPulledList {
            current: 9,
            signed_at: 1_800_000_000,
            every: 600,
            claktories: vec![pulled("aa", 9, 1_800_000_100, false), pulled("bb", 0, 0, true)],
        })),
    };
    assert_eq!(
        text(&mut factoryd, driven_call("org-pulled", "people *", 6)).await,
        "9 1800000000 600\naa 9 1800000100 fine\nbb 0 never behind"
    );
    let asked = factoryd.org_asked.last().expect("asked").clone();
    assert_eq!((asked.driven, asked.ask), (6, Some(Ask::Pulled(OrgRead { topic: "people".into(), scope: "*".into() }))));
    factoryd.org_answer = OrgAnswer { answer: Some(Answer::None(OrgNothing {})) };
    assert_eq!(text(&mut factoryd, driven_call("org-pulled", "people *", 6)).await, "none");
    factoryd.org_answer = OrgAnswer {
        answer: Some(Answer::Error(OrgError { kind: OrgErrorKind::NotGranted.into(), text: "org.deploy.read".into(), stale: 0 })),
    };
    assert_eq!(text(&mut factoryd, driven_call("org-pulled", "people *", 7)).await, "not-granted: org.deploy.read");
    factoryd.close().await.expect("closed");
}
