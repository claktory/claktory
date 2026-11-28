//! Needs you's Replied: a question the person replied to awaits its agent
//! (Agent.replied_seqs, AskPerson.awaits_agent) until the agent answers on
//! it, either side closes it, or the agent's run that read the reply ends
//! without either.

use crate::common::{Client, View, apply_request, create_agent, create_project, send_message, start, temp_dir};
use factory_protocol::v1::{self, AgentStatus, AskPersonState, client_message, entry::Kind, server_message::Body};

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

fn reply(seq: u64, text: &str) -> client_message::Body {
    client_message::Body::AnswerAsk(v1::AnswerAsk { agent_id: "builder".into(), seq, reply: true, text: text.into(), ..Default::default() })
}

/// Builder asks; the card's seq and id.
async fn ask(client: &mut Client, view: &mut View, title: &str) -> (u64, String) {
    let before = view.entries.len();
    let args = serde_json::json!({"title": title, "body": "Only you can say."});
    apply_request(client, view, send_message("builder", &format!("call ask_person {args}"))).await;
    view.follow(client, |view| view.entries.len() >= before + 3 && idle(view)).await;
    view.entries[before..]
        .iter()
        .find_map(|entry| match &entry.kind {
            Some(Kind::AskPerson(ask)) => Some((entry.seq, ask.id.clone())),
            _ => None,
        })
        .expect("a card")
}

#[tokio::test]
async fn a_reply_awaits_its_agent_until_it_answers_on_the_card_or_its_run_ends() {
    let dir = temp_dir();
    let (_addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(_addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_agent("site", "Builder", "")).await;
    apply_request(&mut client, &mut view, client_message::Body::SelectAgent(v1::SelectAgent { agent_id: "builder".into() })).await;

    // Replied: it leaves the waiting cards and awaits Builder.
    let (seq, _) = ask(&mut client, &mut view, "Deploy tonight?").await;
    assert!(matches!(apply_request(&mut client, &mut view, reply(seq, "Staging first?")).await, Body::Ack(_)));
    assert!(card(&view, seq).awaits_agent);
    assert_eq!((view.agent("builder").replied_seqs.as_slice(), view.agent("builder").waiting_seqs.as_slice()), ([seq].as_slice(), [].as_slice()));
    // Its run read the reply and ended without answering on the card:
    // it answered in its conversation, so nothing awaits it.
    view.follow(&mut client, |view| idle(view) && view.agent("builder").replied_seqs.is_empty()).await;
    let done = card(&view, seq);
    assert!(done.replied && !done.awaits_agent && done.state() == AskPersonState::Answered, "{done:?}");

    // While Builder works on something else, the reply waits for it.
    let (second, id) = ask(&mut client, &mut view, "Rotate the keys?").await;
    apply_request(&mut client, &mut view, send_message("builder", "hang")).await;
    view.follow(&mut client, |view| view.agent("builder").status() == AgentStatus::Working).await;
    apply_request(&mut client, &mut view, reply(second, "Which ones?")).await;
    assert_eq!(view.agent("builder").replied_seqs, [second]);
    apply_request(&mut client, &mut view, client_message::Body::StopAgent(v1::StopAgent { agent_id: "builder".into() })).await;
    view.follow(&mut client, |view| view.agent("builder").status() == AgentStatus::Idle).await;

    // Answering on the card makes it wait for the person again.
    let answer = serde_json::json!({"id": id, "text": "The deploy keys."});
    apply_request(&mut client, &mut view, send_message("builder", &format!("call ask_reply {answer}"))).await;
    view.follow(&mut client, |view| idle(view) && card(view, second).state() == AskPersonState::Pending).await;
    let builder = view.agent("builder");
    assert_eq!((builder.waiting_seqs.as_slice(), builder.replied_seqs.as_slice()), ([second].as_slice(), [].as_slice()));
    assert!(!card(&view, second).awaits_agent);
}
