//! Asks: an agent blocked on something only the person can give asks
//! them with ask_person, a card the person answers or dismisses; the agent
//! is told which. Pending asks wait across restarts, at most 3 at once.

use crate::common::{Client, View, apply_request, create_agent, create_project, send_message, start, temp_dir};
use factory_protocol::v1::{self, AgentStatus, AskPersonState, client_message, entry::Kind, server_message::Body};

pub(crate) fn select(agent: &str) -> client_message::Body {
    client_message::Body::SelectAgent(v1::SelectAgent { agent_id: agent.into() })
}

pub(crate) fn idle(view: &View, agent: &str) -> bool {
    let agent = view.agent(agent);
    agent.status() == AgentStatus::Idle && agent.queued_messages == 0
}

pub(crate) fn answer(seq: u64, dismiss: bool, text: &str) -> client_message::Body {
    client_message::Body::AnswerAsk(v1::AnswerAsk { agent_id: "builder".into(), seq, dismiss, text: text.into(), ..Default::default() })
}

/// A Factory with a project "Site" and its agent Builder.
pub(crate) async fn setup(dir: &std::path::Path) -> (std::sync::Arc<factoryd::Factory>, Client, View) {
    let (addr, factory) = start(dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_agent("site", "Builder", "")).await;
    apply_request(&mut client, &mut view, select("builder")).await;
    (factory, client, view)
}

/// Builder asks; returns what the tool said and the card it shows (with its
/// seq), if any.
pub(crate) async fn ask(client: &mut Client, view: &mut View, title: &str, wants_text: bool) -> (String, Option<(u64, v1::AskPerson)>) {
    let before = view.entries.len();
    let args = serde_json::json!({"title": title, "body": "The release is **ready**; only you can say when.", "wants_text": wants_text});
    apply_request(client, view, send_message("builder", &format!("call ask_person {args}"))).await;
    view.follow(client, |view| view.entries.len() >= before + 3 && idle(view, "builder")).await;
    let new = &view.entries[before..];
    let output = new.iter().find_map(|entry| match &entry.kind {
        Some(Kind::ToolCall(call)) => Some(call.output.clone()),
        _ => None,
    });
    let card = new.iter().find_map(|entry| match &entry.kind {
        Some(Kind::AskPerson(ask)) => Some((entry.seq, ask.clone())),
        _ => None,
    });
    (output.expect("a tool call"), card)
}

pub(crate) fn card(view: &View, seq: u64) -> v1::AskPerson {
    view.entries
        .iter()
        .find_map(|entry| match &entry.kind {
            Some(Kind::AskPerson(ask)) if entry.seq == seq => Some(ask.clone()),
            _ => None,
        })
        .expect("the card")
}

/// The text of the last event from Claktory, once Builder has run on it.
pub(crate) async fn told(client: &mut Client, view: &mut View, count: usize) -> String {
    let told = |view: &View| {
        view.entries
            .iter()
            .filter_map(|entry| match &entry.kind {
                Some(Kind::Event(event)) if event.source() == v1::EventSource::Factory => Some(event.text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    view.follow(client, |view| told(view).len() >= count && idle(view, "builder")).await;
    told(view).pop().expect("an event")
}

/// How many events from Claktory Builder has run on.
fn told_count(view: &View) -> usize {
    view.entries.iter().filter(|entry| matches!(&entry.kind, Some(Kind::Event(event)) if event.source() == v1::EventSource::Factory)).count()
}

/// A quiet event from Claktory: it waits, leaving Builder
/// idle, until something else wakes it (here the person's message), and
/// then comes marked quiet; its text, the `count`th event from Claktory.
async fn told_quietly(client: &mut Client, view: &mut View, count: usize) -> String {
    view.follow(client, |view| view.agent("builder").quiet_waiting == 1).await;
    assert!(idle(view, "builder") && told_count(view) == count - 1, "it didn't wake Builder");
    apply_request(client, view, send_message("builder", "Carry on.")).await;
    let text = told(client, view, count).await;
    let quiet = view.entries.iter().rev().find_map(|entry| match &entry.kind {
        Some(Kind::Event(event)) if event.source() == v1::EventSource::Factory => Some(event.quiet),
        _ => None,
    });
    assert_eq!(quiet, Some(true), "{text}");
    assert_eq!(view.agent("builder").quiet_waiting, 0);
    text
}

#[tokio::test]
async fn an_ask_waits_for_the_person_who_answers_it() {
    let dir = temp_dir();
    let (_factory, mut client, mut view) = setup(&dir).await;
    let (said, shown) = ask(&mut client, &mut view, "Which color for the launch page?", true).await;
    assert!(said.starts_with("Asked the person: they see it as a request"), "{said}");
    let (seq, shown) = shown.expect("a request after the call");
    assert_eq!(
        (shown.title.as_str(), shown.wants_text, shown.state()),
        ("Which color for the launch page?", true, AskPersonState::Pending)
    );
    assert!(shown.body.contains("**ready**"));
    // It waits for the person, as every card does.
    assert_eq!(view.agent("builder").waiting_seqs, [seq]);

    // A written answer is needed when it wants one.
    let empty = apply_request(&mut client, &mut view, answer(seq, false, " ")).await;
    let Body::Error(error) = empty else { panic!("{empty:?}") };
    assert_eq!(error.message, "Write an answer, or dismiss the question.");
    let reply = apply_request(&mut client, &mut view, answer(seq, false, "Blue, the dark one.")).await;
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
    let decided = card(&view, seq);
    assert_eq!((decided.state(), decided.answer.as_str()), (AskPersonState::Answered, "Blue, the dark one."));
    assert!(decided.decided_ms > 0);
    let text = told(&mut client, &mut view, 1).await;
    assert!(text.starts_with("The person answered your question \"Which color for the launch page?\":\n\nBlue, the dark one."), "{text}");
    assert!(view.agent("builder").waiting_seqs.is_empty());

    // Answered once.
    let again = apply_request(&mut client, &mut view, answer(seq, true, "")).await;
    let Body::Error(error) = again else { panic!("{again:?}") };
    assert_eq!(error.message, "This question was already answered.");
    let nothing = apply_request(&mut client, &mut view, answer(1, false, "x")).await;
    assert!(matches!(nothing, Body::Error(_)), "{nothing:?}");
}

#[tokio::test]
async fn a_dismissed_ask_tells_the_agent_to_use_its_judgment_and_a_yes_needs_no_words() {
    let dir = temp_dir();
    let (_factory, mut client, mut view) = setup(&dir).await;
    let (_, first) = ask(&mut client, &mut view, "Deploy to production tonight?", false).await;
    let (seq, _) = first.expect("a card");
    apply_request(&mut client, &mut view, answer(seq, true, "")).await;
    assert_eq!(card(&view, seq).state(), AskPersonState::Dismissed);
    // Dismissed without a word, it's told quietly: at
    // Builder's next wake, never waking it.
    let text = told_quietly(&mut client, &mut view, 1).await;
    assert!(text.starts_with("The person dismissed your question \"Deploy to production tonight?\""), "{text}");
    assert!(text.contains("Use your best judgment"), "{text}");

    // With a comment, the person's words wake it.
    let (_, commented) = ask(&mut client, &mut view, "Rotate the keys now?", false).await;
    let (seq, _) = commented.expect("a card");
    apply_request(&mut client, &mut view, answer(seq, true, "Not before Friday.")).await;
    let text = told(&mut client, &mut view, 2).await;
    assert!(text.starts_with("The person dismissed your question \"Rotate the keys now?\""), "{text}");
    assert!(text.contains("Not before Friday."), "{text}");

    let (_, second) = ask(&mut client, &mut view, "Delete the old bucket?", false).await;
    let (seq, _) = second.expect("a card");
    let reply = apply_request(&mut client, &mut view, answer(seq, false, "")).await;
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
    let text = told(&mut client, &mut view, 3).await;
    assert!(text.starts_with("The person answered your question \"Delete the old bucket?\": yes, go ahead."), "{text}");
}

/// Submit: a comment instead of Approve or Dismiss is a reply,
/// neither a yes nor a no. The agent gets the person's words to act on.
#[tokio::test]
async fn a_reply_is_told_as_the_persons_words_never_as_a_yes() {
    let dir = temp_dir();
    let (factory, mut client, mut view) = setup(&dir).await;
    let reply = |seq: u64, text: &str| {
        client_message::Body::AnswerAsk(v1::AnswerAsk {
            agent_id: "builder".into(),
            seq,
            reply: true,
            text: text.into(),
            ..Default::default()
        })
    };
    let (_, shown) = ask(&mut client, &mut view, "Deploy to production?", false).await;
    let (seq, _) = shown.expect("a card");
    let empty = apply_request(&mut client, &mut view, reply(seq, " ")).await;
    let Body::Error(error) = empty else { panic!("{empty:?}") };
    assert_eq!(error.message, "Write a reply or attach a file, or approve or dismiss the question.");

    // Sent with dismiss too, it's still a reply: the reply wins.
    let mut both = v1::AnswerAsk { agent_id: "builder".into(), seq, reply: true, dismiss: true, ..Default::default() };
    both.text = "No, staging first.".into();
    let answered = apply_request(&mut client, &mut view, client_message::Body::AnswerAsk(both)).await;
    assert!(matches!(answered, Body::Ack(_)), "{answered:?}");
    let decided = card(&view, seq);
    assert_eq!((decided.state(), decided.replied, decided.answer.as_str()), (AskPersonState::Answered, true, "No, staging first."));
    let text = told(&mut client, &mut view, 1).await;
    assert!(
        text.starts_with(
            "The person replied to your question \"Deploy to production?\":\n\nNo, staging first.\n\nIf what they wrote needs an answer from you, reply in the request with ask_reply (id 1) so it reaches them where they are, rather than in your chat.\n\nYou asked:"
        ),
        "{text}"
    );
    assert!(!text.contains("yes, go ahead") && !text.contains("dismissed"), "{text}");
    assert!(view.agent("builder").waiting_seqs.is_empty());

    // A question that wants a written answer takes the answer itself.
    let (_, shown) = ask(&mut client, &mut view, "Which color?", true).await;
    let (seq, _) = shown.expect("a card");
    let refused = apply_request(&mut client, &mut view, reply(seq, "Blue.")).await;
    let Body::Error(error) = refused else { panic!("{refused:?}") };
    assert_eq!(error.message, "This question wants a written answer: send it as the answer.");

    // It reads back replied after a restart.
    drop(client);
    drop(factory);
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, select("builder")).await;
    let kept = view.entries.iter().find_map(|entry| match &entry.kind {
        Some(Kind::AskPerson(ask)) if ask.title == "Deploy to production?" => Some(ask.clone()),
        _ => None,
    });
    let kept = kept.expect("the card");
    assert!(kept.replied && kept.answer == "No, staging first.", "{kept:?}");
}

#[tokio::test]
async fn at_most_three_wait_and_they_survive_a_restart() {
    let dir = temp_dir();
    let (factory, mut client, mut view) = setup(&dir).await;
    let mut seqs = Vec::new();
    for title in ["One?", "Two?", "Three?"] {
        let (_, shown) = ask(&mut client, &mut view, title, true).await;
        seqs.push(shown.expect("a card").0);
    }
    let (said, shown) = ask(&mut client, &mut view, "Four?", true).await;
    assert!(shown.is_none());
    assert!(said.contains("You already have 3 questions waiting for the person"), "{said}");
    assert_eq!(view.agent("builder").waiting_seqs, seqs);
    apply_request(&mut client, &mut view, answer(seqs[0], false, "Yes.")).await;
    told(&mut client, &mut view, 1).await;
    // Room for one more now.
    let (_, shown) = ask(&mut client, &mut view, "Four?", true).await;
    seqs.push(shown.expect("a card").0);
    drop(client);
    drop(factory);

    // After a restart: decided ones show decided, pending ones still wait,
    // without the conversation open, and can be answered.
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    view.follow(&mut client, |view| view.agent("builder").waiting_seqs == seqs[1..]).await;
    apply_request(&mut client, &mut view, select("builder")).await;
    let first = card(&view, seqs[0]);
    assert_eq!((first.state(), first.answer.as_str()), (AskPersonState::Answered, "Yes."));
    assert_eq!(card(&view, seqs[1]).state(), AskPersonState::Pending);
    let reply = apply_request(&mut client, &mut view, answer(seqs[1], false, "No.")).await;
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
    assert_eq!(view.agent("builder").waiting_seqs, seqs[2..]);

    // /clear dismisses what waits, so new questions have room.
    let clear = v1::RunCommand { agent_id: "builder".into(), name: "clear".into(), args: String::new() };
    apply_request(&mut client, &mut view, client_message::Body::RunCommand(clear)).await;
    view.follow(&mut client, |view| view.agent("builder").waiting_seqs.is_empty()).await;
    for title in ["A?", "B?", "C?"] {
        let (_, shown) = ask(&mut client, &mut view, title, true).await;
        assert!(shown.is_some(), "{title}");
    }
}

/// Builder calls ask_person with `args`; what the tool said, and the card.
async fn ask_with(client: &mut Client, view: &mut View, args: serde_json::Value) -> (String, Option<(u64, v1::AskPerson)>) {
    let before = view.entries.len();
    apply_request(client, view, send_message("builder", &format!("call ask_person {args}"))).await;
    view.follow(client, |view| view.entries.len() >= before + 3 && idle(view, "builder")).await;
    let new = &view.entries[before..];
    let output = new.iter().find_map(|entry| match &entry.kind {
        Some(Kind::ToolCall(call)) => Some(call.output.clone()),
        _ => None,
    });
    let card = new.iter().find_map(|entry| match &entry.kind {
        Some(Kind::AskPerson(ask)) => Some((entry.seq, ask.clone())),
        _ => None,
    });
    (output.expect("a tool call"), card)
}

fn comment(path: &str, exact: &str, body: &str, send_now: bool) -> client_message::Body {
    let quote = serde_json::json!({"type": "TextQuoteSelector", "exact": exact, "prefix": "", "suffix": ""}).to_string();
    client_message::Body::CreateThread(v1::CreateThread {
        computer_id: String::new(),
        agent_id: "builder".into(),
        path: path.into(),
        kind: "markdown".into(),
        version_sha256: String::new(),
        selectors: vec![v1::Selector { json: quote }],
        body: body.into(),
        send_now,
        suggestion: None,
        ink: None,
    })
}

#[tokio::test]
async fn a_review_ask_names_a_file_it_can_read_and_is_told_how_many_comments_the_person_left() {
    let dir = temp_dir();
    let (_factory, mut client, mut view) = setup(&dir).await;
    std::fs::create_dir_all(dir.join("site")).expect("site");
    std::fs::write(dir.join("site/plan.md"), "# Plan\n\nShip on Monday.\n\nThen tell everyone.\n").expect("plan");
    std::fs::write(dir.join("site/blob.bin"), [0u8, 1, 2, 3, 0, 9]).expect("blob");
    std::fs::write(dir.join("elsewhere.md"), "# Not yours\n").expect("elsewhere");

    // Only a file it can read, and one comments work on.
    let refused = |said: &str, card: &Option<(u64, v1::AskPerson)>| said.ends_with("Nothing was asked.") && card.is_none();
    let args = |review: &str| serde_json::json!({"title": "Review the plan", "body": "Is Monday right?", "review": review});
    let (said, made) = ask_with(&mut client, &mut view, args("missing.md")).await;
    assert!(refused(&said, &made) && said.starts_with("There's no file"), "{said}");
    let outside = dir.join("elsewhere.md").display().to_string();
    let (said, made) = ask_with(&mut client, &mut view, args(&outside)).await;
    assert!(refused(&said, &made) && said.contains("isn't in your folders"), "{said}");
    let (said, made) = ask_with(&mut client, &mut view, args("blob.bin")).await;
    assert!(refused(&said, &made) && said.contains("isn't a file comments work on"), "{said}");

    // Relative to its folder; the card names it in full.
    let (said, made) = ask_with(&mut client, &mut view, args("plan.md")).await;
    let path = std::fs::canonicalize(dir.join("site/plan.md")).expect("real").display().to_string();
    assert!(said.starts_with(&format!("Asked the person to review {path}")), "{said}");
    let (seq, shown) = made.expect("a card");
    assert_eq!((shown.review_path.as_str(), shown.state()), (path.as_str(), AskPersonState::Pending));
    assert_eq!(view.agent("builder").waiting_seqs, [seq]);

    // The person comments on it, one comment sent at once and one not yet;
    // approving sends the one left, and says how many.
    let sent = apply_request(&mut client, &mut view, comment(&path, "Ship on Monday.", "Tuesday, after the review.", true)).await;
    assert!(matches!(sent, Body::Thread(_)), "{sent:?}");
    let draft = apply_request(&mut client, &mut view, comment(&path, "Then tell everyone.", "Only the team first.", false)).await;
    assert!(matches!(draft, Body::Thread(_)), "{draft:?}");
    assert!(matches!(apply_request(&mut client, &mut view, answer(seq, false, "")).await, Body::Ack(_)));
    assert_eq!(card(&view, seq).review_path, path);
    let answered = |view: &View| {
        view.entries.iter().find_map(|entry| match &entry.kind {
            Some(Kind::Event(event)) if event.text.contains("answered your question \"Review the plan\"") => Some(event.text.clone()),
            _ => None,
        })
    };
    view.follow(&mut client, |view| answered(view).is_some() && idle(view, "builder")).await;
    let text = answered(&view).expect("told");
    assert!(text.contains(&format!("They left 2 comments on {path}; they came to you as comments")), "{text}");
    let unsent =
        view.entries.iter().any(|entry| matches!(&entry.kind, Some(Kind::Event(event)) if event.text.contains("Only the team first.")));
    assert!(unsent, "the comment not sent yet came to Builder");

    // A review ask with no comments says so.
    let (_, made) =
        ask_with(&mut client, &mut view, serde_json::json!({"title": "Look again", "body": "Anything else?", "review": path})).await;
    let (seq, _) = made.expect("a card");
    apply_request(&mut client, &mut view, answer(seq, true, "")).await;
    let before = told_count(&view);
    let dismissed = told_quietly(&mut client, &mut view, before + 1).await;
    assert!(dismissed.contains("dismissed your question \"Look again\""), "{dismissed}");
    assert!(dismissed.contains(&format!("They left no comments on {path}.")), "{dismissed}");
}

#[tokio::test]
async fn a_pdf_review_is_answered_with_drawings_of_its_pages_which_the_agent_is_told_of() {
    let dir = temp_dir();
    let (_factory, mut client, mut view) = setup(&dir).await;
    std::fs::create_dir_all(dir.join("site")).expect("site");
    std::fs::write(dir.join("site/paper.pdf"), b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n1 0 obj\n<<>>\nendobj\n%%EOF\n").expect("pdf");

    // A PDF is a file to review.
    let args = serde_json::json!({"title": "Mark up the paper", "body": "Circle what's wrong.", "review": "paper.pdf"});
    let (said, made) = ask_with(&mut client, &mut view, args.clone()).await;
    let path = std::fs::canonicalize(dir.join("site/paper.pdf")).expect("real").display().to_string();
    assert!(said.starts_with(&format!("Asked the person to review {path}")), "{said}");
    let (seq, _) = made.expect("a card");

    // Drawings are the agent's uploads, or the answer is refused.
    let uploads = dir.join("home/agents/builder/uploads/2026-11-22");
    std::fs::create_dir_all(&uploads).expect("uploads");
    let page = |name: &str| {
        let path = uploads.join(name);
        std::fs::write(&path, b"\x89PNG\r\n\x1a\n").expect("png");
        v1::Attachment { path: path.display().to_string(), name: name.into(), size: 8, mime: "image/png".into() }
    };
    let (third, seventh) = (page("paper-p3.png"), page("paper-p7.png"));
    std::fs::write(dir.join("stray.png"), b"\x89PNG\r\n\x1a\n").expect("stray");
    let stray = v1::Attachment { path: dir.join("stray.png").display().to_string(), name: "stray.png".into(), ..Default::default() };
    let drawn = |attachments: Vec<v1::Attachment>, dismiss: bool| {
        client_message::Body::AnswerAsk(v1::AnswerAsk {
            agent_id: "builder".into(),
            seq,
            dismiss,
            text: String::new(),
            attachments,
            ..Default::default()
        })
    };
    let refused = apply_request(&mut client, &mut view, drawn(vec![third.clone(), stray], false)).await;
    let Body::Error(error) = refused else { panic!("{refused:?}") };
    assert!(error.message.ends_with("isn't one of this agent's uploads."), "{}", error.message);
    assert_eq!(card(&view, seq).state(), AskPersonState::Pending, "nothing was decided");

    // Answered with two pages: the card keeps them, and the agent is told
    // which pages, by path.
    let reply = apply_request(&mut client, &mut view, drawn(vec![third.clone(), seventh.clone()], false)).await;
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
    let decided = card(&view, seq);
    let kept: Vec<&str> = decided.answer_attachments.iter().map(|attachment| attachment.name.as_str()).collect();
    assert_eq!((decided.state(), kept), (AskPersonState::Answered, vec!["paper-p3.png", "paper-p7.png"]));
    let text = told(&mut client, &mut view, 1).await;
    assert!(
        text.contains(&format!(
            "They left no comments on {path}.\n\nThe person drew on 2 pages (pages 3 and 7); look at them with read_image: {}, {}",
            third.path, seventh.path
        )),
        "{text}"
    );

    // Dismissed with one: the same line after the dismissal's.
    let (_, made) = ask_with(&mut client, &mut view, args).await;
    let (again, _) = made.expect("a card");
    let one = client_message::Body::AnswerAsk(v1::AnswerAsk {
        agent_id: "builder".into(),
        seq: again,
        dismiss: true,
        text: String::new(),
        attachments: vec![third.clone()],
        ..Default::default()
    });
    assert!(matches!(apply_request(&mut client, &mut view, one).await, Body::Ack(_)));
    let text = told(&mut client, &mut view, 2).await;
    assert!(text.starts_with("The person dismissed your question \"Mark up the paper\""), "{text}");
    assert!(text.contains(&format!("The person drew on 1 page (page 3); look at it with read_image: {}", third.path)), "{text}");
}

fn step(seq: u64, step: u32, cant: bool, text: &str) -> client_message::Body {
    client_message::Body::AnswerAsk(v1::AnswerAsk {
        agent_id: "builder".into(),
        seq,
        dismiss: cant,
        text: text.into(),
        step: Some(step),
        ..Default::default()
    })
}

fn states(ask: &v1::AskPerson) -> Vec<v1::AskStepState> {
    ask.steps.iter().map(|step| step.state()).collect()
}

async fn refused(client: &mut Client, view: &mut View, body: client_message::Body) -> String {
    match apply_request(client, view, body).await {
        Body::Error(error) => error.message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn a_procedure_goes_one_step_at_a_time_and_counts_once() {
    let dir = temp_dir();
    let (factory, mut client, mut view) = setup(&dir).await;
    let steps = ["Open Settings → Signing.", "Click **Add key**.", "Paste the key from 1Password."];
    let args = |steps: &[&str]| serde_json::json!({"title": "Set up signing", "body": "So releases are signed.", "steps": steps});

    // What steps can't be.
    let (said, shown) = ask_with(&mut client, &mut view, args(&steps[..1])).await;
    assert!(shown.is_none() && said.contains("steps: must not have fewer than 2 items"), "{said}");
    let mut with_text = args(&steps);
    with_text["wants_text"] = true.into();
    let (said, shown) = ask_with(&mut client, &mut view, with_text).await;
    assert!(shown.is_none() && said.contains("steps go without wants_text and review"), "{said}");

    let (said, shown) = ask_with(&mut client, &mut view, args(&steps)).await;
    assert!(said.starts_with("Asked the person to go through 3 steps"), "{said}");
    let (seq, shown) = shown.expect("a card");
    assert_eq!(shown.steps.iter().map(|step| step.text.as_str()).collect::<Vec<_>>(), steps);
    assert_eq!(states(&shown), [v1::AskStepState::Pending; 3]);
    assert_eq!(view.agent("builder").waiting_seqs, [seq], "one request, however many steps");

    // Only the current step can be answered; a step needs saying which.
    assert_eq!(refused(&mut client, &mut view, step(seq, 1, false, "")).await, "You haven't reached that step yet.");
    assert_eq!(refused(&mut client, &mut view, answer(seq, false, "")).await, "Answer the step the request shows.");

    // Done: the agent is told, and the next step is current.
    assert!(matches!(apply_request(&mut client, &mut view, step(seq, 0, false, "It's under General.")).await, Body::Ack(_)));
    let said = told(&mut client, &mut view, 1).await;
    assert!(
        said.starts_with(
            "The person did step 1 of 3 of \"Set up signing\": Open Settings → Signing.\n\nTheir comment:\n\nIt's under General.\n\nIf what they wrote needs an answer from you, reply in the request with ask_reply (id 1) so it reaches them where they are, rather than in your chat.\n\nThey see step 2 next: Click **Add key**."
        ),
        "{said}"
    );
    let now = card(&view, seq);
    assert_eq!(states(&now), [v1::AskStepState::Done, v1::AskStepState::Pending, v1::AskStepState::Pending]);
    assert_eq!((now.state(), now.steps[0].comment.as_str()), (AskPersonState::Pending, "It's under General."));
    assert!(now.steps[0].decided_ms > 0);
    assert_eq!(view.agent("builder").waiting_seqs, [seq]);
    // A second tap on the same step does nothing.
    assert_eq!(refused(&mut client, &mut view, step(seq, 0, false, "")).await, "That step was already answered.");
    assert!(matches!(apply_request(&mut client, &mut view, step(seq, 1, false, "")).await, Body::Ack(_)));
    told(&mut client, &mut view, 2).await;
    drop(client);
    drop(factory);

    // Across a restart it's where it was, and the last step finishes it.
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, select("builder")).await;
    assert_eq!(states(&card(&view, seq)), [v1::AskStepState::Done, v1::AskStepState::Done, v1::AskStepState::Pending]);
    assert!(matches!(apply_request(&mut client, &mut view, step(seq, 2, false, "")).await, Body::Ack(_)));
    let said = told(&mut client, &mut view, 3).await;
    assert!(said.starts_with("The person did the last step, 3 of 3, of \"Set up signing\": Paste the key from 1Password.\n\nAll 3 steps are done."), "{said}");
    assert_eq!(card(&view, seq).state(), AskPersonState::Answered);
    assert!(view.agent("builder").waiting_seqs.is_empty());

    // Can't do this stops it: the steps after it are never shown.
    let (_, shown) = ask_with(&mut client, &mut view, args(&steps)).await;
    let (seq, _) = shown.expect("a card");
    assert!(matches!(apply_request(&mut client, &mut view, step(seq, 0, true, "There's no Signing.")).await, Body::Ack(_)));
    let said = told(&mut client, &mut view, 4).await;
    assert!(
        said.starts_with(
            "The person can't or won't do step 1 of 3 of \"Set up signing\": Open Settings → Signing.\n\nTheir comment:\n\nThere's no Signing.\n\nIt stops there, waiting for you, and nothing was marked done. Steps 2 to 3 weren't shown to them. If they can't, find a way without them and rewrite the steps in this request: ask_reply (id 2) with steps, step 1 rewritten, and a short answer, and it opens again at step 1. If their words say they won't, respect it: stop the request, and don't do that step another way. To stop: ask_reply (id 2) with resolve: true and a short word for them, and the request shows it stopped at step 1; then use your best judgment"
        ),
        "{said}"
    );
    let stopped = card(&view, seq);
    assert_eq!((stopped.state(), states(&stopped)[0]), (AskPersonState::Dismissed, v1::AskStepState::Cant));
    assert_eq!(states(&stopped)[1..], [v1::AskStepState::Pending; 2]);
    assert_eq!(refused(&mut client, &mut view, step(seq, 1, false, "")).await, "This question was already dismissed.");

    // An ordinary question has no steps to answer.
    let (_, shown) = ask(&mut client, &mut view, "Ship it?", false).await;
    let (seq, _) = shown.expect("a card");
    assert_eq!(refused(&mut client, &mut view, step(seq, 0, false, "")).await, "This question has no steps.");
}

fn choose(seq: u64, choice: &str, text: &str) -> client_message::Body {
    client_message::Body::AnswerAsk(v1::AnswerAsk { agent_id: "builder".into(), seq, choice: choice.into(), text: text.into(), ..Default::default() })
}

/// A question whose answer is one of a few options: 2 to 4 choices of at
/// most 40 characters, each its own button on the card. Approving is
/// picking one (an older app's plain Approve is refused, naming them); the
/// agent hears the choice with any comment, the card and History keep it.
#[tokio::test]
async fn a_question_with_choices_is_answered_by_picking_one() {
    let dir = temp_dir();
    let (_factory, mut client, mut view) = setup(&dir).await;
    let asked = |choices: serde_json::Value| serde_json::json!({"title": "When do we ship?", "body": "QA is halfway.", "choices": choices});
    for (choices, why) in [
        (serde_json::json!(["Ship on Friday", "Wait for QA to finish every check on the phone"]), "Keep each choice to 40 characters or fewer; put the detail in the body."),
        (serde_json::json!(["Ship on Friday", "ship on friday"]), "each must differ from the others"),
    ] {
        let (said, card) = ask_with(&mut client, &mut view, asked(choices)).await;
        assert!(card.is_none() && said.contains(why) && said.ends_with("Nothing was asked."), "{said}");
    }
    let with_text = serde_json::json!({"title": "When?", "body": "B", "choices": ["Friday", "Monday"], "wants_text": true});
    let (said, _) = ask_with(&mut client, &mut view, with_text).await;
    assert!(said.starts_with("choices go without wants_text, review and steps"), "{said}");

    let (said, shown) = ask_with(&mut client, &mut view, asked(serde_json::json!(["Ship on Friday", "Wait for QA"]))).await;
    assert!(said.contains("a button for each of your choices"), "{said}");
    let (seq, shown) = shown.expect("the card");
    assert_eq!(shown.choices, ["Ship on Friday", "Wait for QA"]);

    // Approve without a choice, from an app that doesn't show them.
    assert_eq!(refused(&mut client, &mut view, answer(seq, false, "")).await, "Pick one of its choices: \"Ship on Friday\" or \"Wait for QA\". Or reply in words.");
    assert_eq!(refused(&mut client, &mut view, choose(seq, "Ship tonight", "")).await, "That isn't one of its choices: look at the request again.");
    let dismissing = v1::AnswerAsk { agent_id: "builder".into(), seq, dismiss: true, choice: "Wait for QA".into(), ..Default::default() };
    assert!(refused(&mut client, &mut view, client_message::Body::AnswerAsk(dismissing)).await.starts_with("Tap a choice to answer with it"));

    let reply = apply_request(&mut client, &mut view, choose(seq, "Wait for QA", "The phone checks matter most.")).await;
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
    let decided = card(&view, seq);
    assert_eq!(
        (decided.state(), decided.choice.as_str(), decided.answer.as_str()),
        (AskPersonState::Answered, "Wait for QA", "The phone checks matter most.")
    );
    let text = told(&mut client, &mut view, 1).await;
    assert!(
        text.starts_with("The person answered your question \"When do we ship?\": they chose \"Wait for QA\". Their comment:\n\nThe phone checks matter most."),
        "{text}"
    );

    // A card without choices takes none.
    let (_, plain) = ask(&mut client, &mut view, "Deploy tonight?", false).await;
    let (plain, _) = plain.expect("a card");
    assert_eq!(refused(&mut client, &mut view, choose(plain, "Yes", "")).await, "This question has no choices.");

    let history = client.request(client_message::Body::ListNeedsYouHistory(v1::ListNeedsYouHistory::default())).await;
    let Body::NeedsYouHistory(history) = &history.body else { panic!("{:?}", history.body) };
    let record = history.records.iter().find(|record| record.title == "When do we ship?").expect("in History");
    assert_eq!((record.choice.as_str(), record.reply.as_str()), ("Wait for QA", "The phone checks matter most."));
}

/// Approving a question changes nothing, so the Windows app's token may;
/// a card Claktory doesn't keep any more is approved by no one but the
/// person, whatever its entry shows.
#[tokio::test]
async fn the_windows_app_approves_a_question_but_never_a_card_it_cant_read() {
    let dir = temp_dir();
    let (factory, mut client, mut view) = setup(&dir).await;
    let (_, card) = ask(&mut client, &mut view, "Ship it?", false).await;
    let (seq, asked) = card.expect("a card");
    assert!(factoryd::authority::local_may_for_tests(&factory, &answer(seq, false, "")));
    let db = rusqlite::Connection::open(dir.join("home/factory.db")).expect("factory.db");
    db.execute("DELETE FROM asks WHERE id = ?1", [asked.id.parse::<i64>().expect("an id")]).expect("delete");
    assert!(!factoryd::authority::local_may_for_tests(&factory, &answer(seq, false, "")));
    assert!(factoryd::authority::local_may_for_tests(&factory, &answer(seq, true, "")), "dismissing stays open");
}
