//! A reworked file under review says what changed since the person last
//! answered on it (AskPerson.review_since), and the changes are there to
//! read (DiffReviewFile).

use crate::common::{Client, View, apply_request, create_agent, create_project, send_message, start, temp_dir};
use factory_protocol::v1::{self, AgentStatus, AskPersonState, client_message, entry::Kind, server_message::Body};
use sha2::{Digest, Sha256};

fn idle(view: &View) -> bool {
    let agent = view.agent("builder");
    agent.status() == AgentStatus::Idle && agent.queued_messages == 0
}

fn card(view: &View, seq: u64) -> v1::AskPerson {
    view.entries
        .iter()
        .find_map(|entry| match &entry.kind {
            Some(Kind::AskPerson(ask)) if entry.seq == seq => Some(ask.clone()),
            _ => None,
        })
        .expect("the card")
}

fn sha(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Builder asks the person to review plan.md; the card's seq and id.
async fn review(client: &mut Client, view: &mut View, title: &str) -> (u64, v1::AskPerson) {
    let before = view.entries.len();
    let args = serde_json::json!({"title": title, "body": "Is it right?", "review": "plan.md"});
    apply_request(client, view, send_message("builder", &format!("call ask_person {args}"))).await;
    view.follow(client, |view| view.entries.len() >= before + 3 && idle(view)).await;
    view.entries[before..]
        .iter()
        .find_map(|entry| match &entry.kind {
            Some(Kind::AskPerson(ask)) => Some((entry.seq, ask.clone())),
            _ => None,
        })
        .expect("a card")
}

fn diff(seq: u64) -> client_message::Body {
    client_message::Body::DiffReviewFile(v1::DiffReviewFile { agent_id: "builder".into(), seq })
}

#[tokio::test]
async fn a_reworked_file_says_what_changed_since_the_person_last_answered_on_it() {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_agent("site", "Builder", "")).await;
    apply_request(&mut client, &mut view, client_message::Body::SelectAgent(v1::SelectAgent { agent_id: "builder".into() })).await;
    std::fs::create_dir_all(dir.join("site")).expect("site");
    let plan = dir.join("site/plan.md");
    let first = "# Plan\n\nShip on Monday.\n\nTell Ana.\n";
    std::fs::write(&plan, first).expect("plan");

    // Never answered on: nothing to compare with.
    let (seq, shown) = review(&mut client, &mut view, "Review the plan").await;
    assert!(shown.review_since.is_none());
    let refused = apply_request(&mut client, &mut view, diff(seq)).await;
    assert!(matches!(refused, Body::Error(_)), "{refused:?}");

    // A reply is an answer: the file as it read then is what they saw.
    let answer = client_message::Body::AnswerAsk(v1::AnswerAsk {
        agent_id: "builder".into(),
        seq,
        reply: true,
        text: "Tuesday, please.".into(),
        ..Default::default()
    });
    apply_request(&mut client, &mut view, answer).await;
    view.follow(&mut client, idle).await;
    let second = "# Plan\n\nShip on **Tuesday**.\n\nTell Ana.\n";
    std::fs::write(&plan, second).expect("reworked");
    let again = serde_json::json!({"id": shown.id, "text": "Changed it to Tuesday."});
    apply_request(&mut client, &mut view, send_message("builder", &format!("call ask_reply {again}"))).await;
    view.follow(&mut client, |view| idle(view) && card(view, seq).state() == AskPersonState::Pending).await;
    let since = card(&view, seq).review_since.expect("changed since they looked");
    assert_eq!((since.seen_sha256.as_str(), since.diffable), (sha(first).as_str(), true));
    assert!(since.seen_ms > 0);
    let Body::ReviewFileDiff(changes) = apply_request(&mut client, &mut view, diff(seq)).await else { panic!("no changes") };
    assert_eq!(changes.sha256, sha(second));
    let lines: Vec<(u32, u32, u32)> = changes.changes.iter().map(|change| (change.first_line, change.lines, change.removed)).collect();
    assert_eq!(lines, [(3, 1, 1)]);
    assert_eq!(changes.changes[0].rendered.clone().expect("shown").exact, "Ship on Tuesday.");

    // Approved: it's what they saw now, so a new review of it is unchanged.
    let approve = client_message::Body::AnswerAsk(v1::AnswerAsk {
        agent_id: "builder".into(),
        seq,
        revision: Some(card(&view, seq).revision),
        talk_seen: Some(u32::try_from(card(&view, seq).thread.len()).expect("a short talk")),
        ..Default::default()
    });
    let approved = apply_request(&mut client, &mut view, approve).await;
    assert!(matches!(approved, Body::Ack(_)), "{approved:?}");
    view.follow(&mut client, idle).await;
    let (_, unchanged) = review(&mut client, &mut view, "Once more").await;
    assert!(unchanged.review_since.is_none(), "{unchanged:?}");

    // Reworked again before a new card: the new card says so from the start.
    std::fs::write(&plan, "# Plan\n\nShip on **Tuesday**.\n").expect("reworked");
    let (newer, fresh) = review(&mut client, &mut view, "And now?").await;
    let since = fresh.review_since.expect("changed since they approved it");
    assert_eq!(since.seen_sha256, sha(second));
    let Body::ReviewFileDiff(changes) = apply_request(&mut client, &mut view, diff(newer)).await else { panic!("no changes") };
    let lines: Vec<(u32, u32, u32)> = changes.changes.iter().map(|change| (change.first_line, change.lines, change.removed)).collect();
    assert_eq!(lines, [(4, 0, 2)]);
}
