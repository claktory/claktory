//! The test person: an agent's command acting as the person on the dev
//! Claktory of a QA build (`authority::test_person`). It answers questions
//! and ordinary cards, never one that runs a command as the person, and is
//! turned away while the Claktory holds anything real of the person's.

use crate::common::{Client, View, apply_request, create_agent, create_project, send_message, start, temp_dir};
use factory_protocol::v1::{self, AgentStatus, client_message::Body as Request, entry::Kind};
use factoryd::authority::{REAL_SIGN_IN, VAULT_HOLDS_SECRETS, nothing_real, test_person_may_for_tests};
use serde_json::json;

fn idle(view: &View) -> bool {
    let agent = view.agent("builder");
    agent.status() == AgentStatus::Idle && agent.queued_messages == 0
}

/// Builder asks the person with ask_person's `args`; the card's seq.
async fn ask(client: &mut Client, view: &mut View, args: serde_json::Value) -> u64 {
    let before = view.entries.len();
    apply_request(client, view, send_message("builder", &format!("call ask_person {args}"))).await;
    view.follow(client, |view| view.entries.len() >= before + 3 && idle(view)).await;
    view.entries[before..]
        .iter()
        .find_map(|entry| matches!(entry.kind, Some(Kind::AskPerson(_))).then_some(entry.seq))
        .expect("a card")
}

fn approve(seq: u64) -> Request {
    Request::AnswerAsk(v1::AnswerAsk { agent_id: "builder".into(), seq, confirmed: true, ..Default::default() })
}

#[tokio::test]
async fn the_test_person_answers_a_question_but_never_executes_a_command() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    factoryd::browser_host::persons_data_deleted_for_test(factory.home().root());
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_agent("site", "Builder", "")).await;
    let select = Request::SelectAgent(v1::SelectAgent { agent_id: "builder".into() });
    apply_request(&mut client, &mut view, select).await;

    let question = ask(&mut client, &mut view, json!({"title": "Ship it?", "body": "The build passed."})).await;
    let execute = ask(&mut client, &mut view, json!({"title": "Restart", "body": "New certificate.", "command": "true"})).await;

    assert_eq!(test_person_may_for_tests(&factory, &approve(question)).await, Ok(()));
    let refused = test_person_may_for_tests(&factory, &approve(execute)).await;
    assert!(refused.is_err_and(|why| why.contains("run commands")), "{refused:?}");
    let dismiss = Request::AnswerAsk(v1::AnswerAsk { agent_id: "builder".into(), seq: execute, dismiss: true, ..Default::default() });
    assert_eq!(test_person_may_for_tests(&factory, &dismiss).await, Ok(()));
    assert_eq!(test_person_may_for_tests(&factory, &send_message("builder", "Carry on.")).await, Ok(()));
}

#[tokio::test]
async fn the_test_person_is_turned_away_while_the_vault_or_the_browser_holds_something_real() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    let home = factory.home().root().to_owned();
    assert_eq!(nothing_real(&home), Err(REAL_SIGN_IN), "the person's own browser, never read, may be signed in anywhere");
    factoryd::browser_host::persons_data_deleted_for_test(&home);
    assert_eq!(nothing_real(&home), Ok(()));
    let sites = |sites: &[&str]| sites.iter().map(|site| (*site).to_owned()).collect::<Vec<_>>();
    factoryd::browser_host::sites_read_for_test(&home, "builder", &sites(&["localhost", "shop.test"]));
    assert_eq!(nothing_real(&home), Ok(()), "test sites only");
    factoryd::browser_host::sites_read_for_test(&home, "builder", &sites(&["shop.test", "linkedin.com"]));
    assert_eq!(nothing_real(&home), Err(REAL_SIGN_IN));
    factoryd::browser_host::sites_read_for_test(&home, "builder", &[]);

    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let secret = v1::CreateSecret {
        name: "Cloudflare".into(),
        entries: vec![v1::SecretEntry { variable: "CLOUDFLARE_API_TOKEN".into(), value: "cf-0123456789abcdef".into(), file: false }],
        ..Default::default()
    };
    apply_request(&mut client, &mut view, Request::CreateSecret(secret)).await;
    assert_eq!(nothing_real(&home), Err(VAULT_HOLDS_SECRETS));
    let after = test_person_may_for_tests(&factory, &send_message("builder", "Carry on.")).await;
    assert_eq!(after, Err(VAULT_HOLDS_SECRETS), "a connection let in before is refused too");
}
