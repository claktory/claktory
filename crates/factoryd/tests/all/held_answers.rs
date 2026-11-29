//! Undo after a misclick: an app that offers Undo (SetAnswerHold) has
//! the person's answers held a moment before they're delivered; UndoAnswer
//! takes one back, and nothing reaches the agent. Every device sees what's
//! held; a restart delivers it.

use crate::asks::{answer, ask, card, idle, select, setup, told};
use crate::common::{Client, View, apply_request, home, start, temp_dir};
use factory_protocol::v1::{self, AskPersonState, client_message, server_message::Body};

fn hold(ms: u32) -> client_message::Body {
    client_message::Body::SetAnswerHold(v1::SetAnswerHold { hold_ms: ms })
}

fn undo(id: &str) -> client_message::Body {
    client_message::Body::UndoAnswer(v1::UndoAnswer { id: id.into() })
}

fn held_by(reply: Body) -> v1::AnswerHeld {
    match reply {
        Body::AnswerHeld(held) => held,
        other => panic!("not held: {other:?}"),
    }
}

#[tokio::test]
async fn an_answer_is_held_then_delivered_and_every_device_sees_it_held() {
    let dir = temp_dir();
    let (_factory, mut client, mut view) = setup(&dir).await;
    let (_, shown) = ask(&mut client, &mut view, "Ship it?", false).await;
    let (seq, _) = shown.expect("a card");

    // An app that never said it offers Undo: delivered at once, as before.
    let (_, other) = ask(&mut client, &mut view, "And the docs?", false).await;
    let (other, _) = other.expect("a card");
    let reply = apply_request(&mut client, &mut view, answer(other, false, "")).await;
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
    assert_eq!(card(&view, other).state(), AskPersonState::Answered);
    told(&mut client, &mut view, 1).await;

    apply_request(&mut client, &mut view, hold(1_500)).await;
    let before = factoryd::transcript::now_ms();
    let held = held_by(apply_request(&mut client, &mut view, answer(seq, false, "")).await);
    assert!((before + 1_500..=before + 3_000).contains(&held.deliver_at_ms), "{held:?}");
    // Held: shown to every device, and the agent hasn't heard.
    let listed = view.workspace.held_answers.clone();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(
        (listed[0].id.as_str(), listed[0].request.as_str(), listed[0].agent_id.as_str(), listed[0].seq, listed[0].deliver_at_ms),
        (held.id.as_str(), "AnswerAsk", "builder", seq, held.deliver_at_ms)
    );
    // Answered for every device: it no longer waits for the person, though
    // the agent hasn't heard yet.
    assert!(view.agent("builder").waiting_seqs.is_empty(), "{:?}", view.agent("builder").waiting_seqs);
    assert!(view.agent("builder").waiting_versions.is_empty());
    assert_eq!(card(&view, seq).state(), AskPersonState::Pending);

    // Then it goes, as if answered then.
    view.follow(&mut client, |view| view.workspace.held_answers.is_empty() && card(view, seq).state() == AskPersonState::Answered).await;
    let said = told(&mut client, &mut view, 2).await;
    assert!(said.starts_with("The person answered your question \"Ship it?\""), "{said}");
    // Too late to take back.
    let late = apply_request(&mut client, &mut view, undo(&held.id)).await;
    let Body::Error(error) = late else { panic!("{late:?}") };
    assert_eq!(error.code(), v1::ErrorCode::AlreadySent);
}

#[tokio::test]
async fn undo_takes_an_answer_back_and_the_agent_never_hears_of_it() {
    let dir = temp_dir();
    let (factory, mut client, mut view) = setup(&dir).await;
    let (_, shown) = ask(&mut client, &mut view, "Delete the old branch?", false).await;
    let (seq, _) = shown.expect("a card");
    apply_request(&mut client, &mut view, hold(2_000)).await;
    let held = held_by(apply_request(&mut client, &mut view, answer(seq, true, "")).await);
    assert!(view.agent("builder").waiting_seqs.is_empty());

    // Taken back, it waits again, and isn't new: nothing notifies of it.
    let undone = client.request(undo(&held.id)).await;
    let notified: Vec<_> = undone
        .events
        .iter()
        .filter_map(|event| match &event.body {
            Some(Body::Notify(note)) => Some(note.clone()),
            _ => None,
        })
        .collect();
    for event in &undone.events {
        view.apply(event.body.as_ref().expect("body"));
    }
    assert!(matches!(undone.body, Body::Ack(_)), "{:?}", undone.body);
    assert!(notified.is_empty(), "{notified:?}");
    assert!(view.workspace.held_answers.is_empty());
    assert_eq!(view.agent("builder").waiting_seqs, [seq]);
    tokio::time::sleep(std::time::Duration::from_millis(2_500)).await;
    apply_request(&mut client, &mut view, select("builder")).await;
    assert_eq!(card(&view, seq).state(), AskPersonState::Pending);
    assert_eq!(view.agent("builder").waiting_seqs, [seq]);
    assert!(idle(&view, "builder"));
    // It can be answered again.
    let again = held_by(apply_request(&mut client, &mut view, answer(seq, false, "")).await);
    assert_ne!(again.id, held.id);
    drop(factory);
}

#[tokio::test]
async fn a_restart_delivers_what_was_held() {
    let dir = temp_dir();
    let (factory, mut client, mut view) = setup(&dir).await;
    let (_, shown) = ask(&mut client, &mut view, "Merge it?", false).await;
    let (seq, _) = shown.expect("a card");
    apply_request(&mut client, &mut view, hold(30_000)).await;
    let held = held_by(apply_request(&mut client, &mut view, answer(seq, false, "")).await);
    drop(client);
    drop(factory);

    let (addr, factory) = start(&dir).await;
    factoryd::held::resume(&factory);
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, select("builder")).await;
    // Due in half a minute still: held as it was, until then.
    assert_eq!(view.workspace.held_answers.iter().map(|held| held.id.as_str()).collect::<Vec<_>>(), [held.id.as_str()]);
    assert_eq!(card(&view, seq).state(), AskPersonState::Pending);
    // Then delivered as it would have been.
    factoryd::held::deliver_all_for_test(&factory).await;
    view.follow(&mut client, |view| view.workspace.held_answers.is_empty() && card(view, seq).state() == AskPersonState::Answered).await;
}

/// Taken back meanwhile by its agent: the held answer can't go, and stays
/// listed a while saying why, for the device that answered to show.
#[tokio::test]
async fn a_held_answer_that_cant_go_says_why() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, crate::common::create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, crate::common::create_agent("site", "Builder", "")).await;
    apply_request(&mut client, &mut view, select("builder")).await;
    let (said, shown) = ask(&mut client, &mut view, "Rename the repo?", false).await;
    let (seq, _) = shown.expect("a card");
    let (_, id) = said.split_once("Its id is ").expect("an id");
    let id = id.split(':').next().expect("the id");
    apply_request(&mut client, &mut view, hold(30_000)).await;
    let held = held_by(apply_request(&mut client, &mut view, answer(seq, true, "")).await);

    let withdraw = serde_json::json!({"id": id, "reason": "Renamed already."});
    apply_request(&mut client, &mut view, crate::common::send_message("builder", &format!("call ask_withdraw {withdraw}"))).await;
    view.follow(&mut client, |view| idle(view, "builder") && card(view, seq).state() != AskPersonState::Pending).await;

    factoryd::held::deliver_all_for_test(&factory).await;
    view.follow(&mut client, |view| view.workspace.held_answers.iter().any(|shown| shown.id == held.id && !shown.error.is_empty())).await;
}

/// A device removed while its answers were held (a lost phone, say) has
/// none of them delivered, even after a restart; a device still paired
/// has its delivered.
#[tokio::test]
async fn a_device_removed_while_its_answer_was_held_never_has_it_delivered() {
    let dir = temp_dir();
    let (factory, mut client, mut view) = setup(&dir).await;
    let (_, shown) = ask(&mut client, &mut view, "Pair the tablet?", false).await;
    let (kept, _) = shown.expect("a card");
    let (_, shown) = ask(&mut client, &mut view, "Pair the laptop?", false).await;
    let (lost, _) = shown.expect("a card");
    apply_request(&mut client, &mut view, hold(30_000)).await;
    let from_kept = held_by(apply_request(&mut client, &mut view, answer(kept, false, "")).await);
    let from_lost = held_by(apply_request(&mut client, &mut view, answer(lost, false, "")).await);
    drop(client);
    drop(factory);

    // As if each was answered on a phone of its own.
    let (_, tablet) = factoryd::remote::pair(&home(&dir), "Kept phone").expect("paired");
    let (_, phone) = factoryd::remote::pair(&home(&dir), "Lost phone").expect("paired");
    let db = rusqlite::Connection::open(home(&dir).db_path()).expect("factory.db");
    for (id, device) in [(&from_kept.id, &tablet.id), (&from_lost.id, &phone.id)] {
        db.execute("UPDATE held_answers SET who = json_set(who, '$.device_id', ?2) WHERE id = ?1", rusqlite::params![id, device])
            .expect("who answered");
    }
    drop(db);

    let (addr, factory) = start(&dir).await;
    factoryd::held::resume(&factory);
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, select("builder")).await;
    let removed = apply_request(&mut client, &mut view, client_message::Body::UnpairDevice(v1::UnpairDevice { device_id: phone.id })).await;
    assert!(matches!(removed, Body::Ack(_)), "{removed:?}");

    factoryd::held::deliver_all_for_test(&factory).await;
    view.follow(&mut client, |view| {
        card(view, kept).state() == AskPersonState::Answered
            && view.workspace.held_answers.iter().any(|shown| shown.id == from_lost.id && !shown.error.is_empty())
    })
    .await;
    let failed = view.workspace.held_answers.iter().find(|shown| shown.id == from_lost.id).expect("listed");
    assert_eq!(failed.error, "The device it was answered on was removed, so it wasn't sent.");
    assert_eq!(card(&view, lost).state(), AskPersonState::Pending);
}

/// A second answer to a request whose answer is held is refused, from any
/// device: the first goes, once, unless it's taken back.
#[tokio::test]
async fn a_request_answered_and_held_cant_be_answered_again() {
    let dir = temp_dir();
    let (factory, mut client, mut view) = setup(&dir).await;
    let (_, shown) = ask(&mut client, &mut view, "Tag the release?", false).await;
    let (seq, _) = shown.expect("a card");
    apply_request(&mut client, &mut view, hold(30_000)).await;
    let held = held_by(apply_request(&mut client, &mut view, answer(seq, true, "")).await);

    let again = apply_request(&mut client, &mut view, answer(seq, false, "")).await;
    let Body::Error(error) = again else { panic!("{again:?}") };
    assert_eq!(error.message, "You answered this already. Undo that answer to change it.");
    let listed: Vec<&str> = view.workspace.held_answers.iter().map(|shown| shown.id.as_str()).collect();
    assert_eq!(listed, [held.id.as_str()]);

    // Taken back, it can be answered again.
    assert!(matches!(apply_request(&mut client, &mut view, undo(&held.id)).await, Body::Ack(_)));
    let after = held_by(apply_request(&mut client, &mut view, answer(seq, false, "")).await);
    factoryd::held::deliver_all_for_test(&factory).await;
    view.follow(&mut client, |view| view.workspace.held_answers.is_empty() && card(view, seq).state() == AskPersonState::Answered).await;
    let said = told(&mut client, &mut view, 1).await;
    assert!(said.starts_with("The person answered your question \"Tag the release?\""), "{said}");
    assert_ne!(after.id, held.id);
}

/// An answer from a connection that doesn't hold (an older app) to a
/// request another device's held answer answers is refused as well: the
/// held one goes, once.
#[tokio::test]
async fn an_answer_that_goes_at_once_is_refused_while_another_is_held() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, crate::common::create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, crate::common::create_agent("site", "Builder", "")).await;
    apply_request(&mut client, &mut view, select("builder")).await;
    let (_, shown) = ask(&mut client, &mut view, "Bump the version?", false).await;
    let (seq, _) = shown.expect("a card");
    apply_request(&mut client, &mut view, hold(30_000)).await;
    let held = held_by(apply_request(&mut client, &mut view, answer(seq, false, "")).await);

    let (mut older, workspace, _) = Client::connect(addr).await;
    let mut older_view = View { workspace, ..View::default() };
    let again = apply_request(&mut older, &mut older_view, answer(seq, true, "")).await;
    let Body::Error(error) = again else { panic!("{again:?}") };
    assert_eq!(error.message, "You answered this already. Undo that answer to change it.");

    factoryd::held::deliver_all_for_test(&factory).await;
    view.follow(&mut client, |view| view.workspace.held_answers.is_empty() && card(view, seq).state() == AskPersonState::Answered).await;
    assert!(view.workspace.held_answers.iter().all(|shown| shown.id != held.id));
}
