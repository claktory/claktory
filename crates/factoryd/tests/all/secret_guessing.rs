//! An agent can't learn a secret it wasn't given by guessing: what it reads
//! back of its own guesses, and what a pipe says of a message holding one,
//! is the same whichever guess is a secret's value, as with an empty vault.
//! Values too strong to guess, and every value of a secret it was given,
//! stay hidden.

use crate::common::{Client, View, apply_request, create_agent, create_project, start, temp_dir};
use crate::pipes::{call, setup};
use factory_protocol::v1::{self, client_message, server_message::Body};
use factoryd::pipes;

/// The person's PIN, never given to Ana.
const PIN: &str = "4821";
/// The person's password for a website, never given to Ana.
const PASSWORD: &str = "sunshine1";
/// A token too strong to guess, never given to Ana.
const TOKEN: &str = "Vq8RtZ3mWk2LpX9sNb4HjC7dFy6GaE1u";
/// A weak value of a secret Ana was given.
const GIVEN: &str = "drag12";

/// The last tool result in `agent`'s conversation as it reads it: the
/// app shows every value hidden, so what the agent read is what it keeps.
fn last_read(dir: &std::path::Path, agent: &str) -> String {
    let segment = factoryd::transcript::segment_file_for_test(&dir.join("home/agents").join(agent), 1).expect("segment");
    let kept = std::fs::read_to_string(segment).expect("segment");
    kept.lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .rfind(|line| line["message"]["role"] == "toolResult")
        .and_then(|line| line["message"]["content"][0]["text"].as_str().map(str::to_owned))
        .expect("a tool result")
}

fn hex(text: &str) -> String {
    text.bytes().map(|byte| format!("{byte:02x}")).collect()
}

async fn add(client: &mut Client, view: &mut View, name: &str, entries: &[(&str, &str)], sites: &[&str]) -> String {
    let secret = v1::CreateSecret {
        name: name.into(),
        entries: entries
            .iter()
            .map(|(variable, value)| v1::SecretEntry { variable: (*variable).into(), value: (*value).into(), file: false })
            .collect(),
        sites: sites.iter().map(|site| (*site).to_owned()).collect(),
        ..Default::default()
    };
    assert!(!matches!(apply_request(client, view, client_message::Body::CreateSecret(secret)).await, Body::Error(_)));
    view.workspace.vault.clone().expect("the vault").secrets.into_iter().find(|secret| secret.name == name).expect("added").id
}

/// The person's PIN and a website's login in the vault, and a token,
/// none given to `agent`; and a secret given to it, with a weak value.
async fn vault(client: &mut Client, view: &mut View, agent: &str) {
    add(client, view, "PIN", &[("PIN", PIN)], &[]).await;
    add(client, view, "Bank login", &[("USERNAME", "matt@example.com"), ("PASSWORD", PASSWORD)], &["https://bank.example.com"]).await;
    add(client, view, "Token", &[("TOKEN", TOKEN)], &[]).await;
    let given = add(client, view, "Given", &[("GIVEN", GIVEN)], &[]).await;
    let grant = v1::GrantSecret { id: given, agent_id: agent.into(), proof: None, fill_only: false };
    assert!(!matches!(apply_request(client, view, client_message::Body::GrantSecret(grant)).await, Body::Error(_)));
}

/// What Ana reads back of a file of guesses, with read_file and with `cat`,
/// is what she wrote, whichever of them is a value in the vault: every PIN
/// near the person's, and each in hex, as she could write any of them. A
/// token too strong to guess, a password of 8 characters or more, and the
/// value of a secret she was given however weak, are still hidden.
#[tokio::test]
async fn guesses_read_back_say_nothing_of_which_is_a_secret() {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_agent("site", "Ana", "")).await;
    vault(&mut client, &mut view, "ana").await;

    let mut guesses: Vec<String> = (4780..4860).map(|pin| format!("{pin:04}")).collect();
    guesses.extend(["password", "letmein", "sunshine2", "qwerty123"].map(str::to_owned));
    let hexed: Vec<String> = guesses.iter().map(|guess| hex(guess)).collect();
    guesses.extend(hexed);
    let file = format!("{}\n", guesses.join("\n"));
    std::fs::write(dir.join("site/guesses.txt"), &file).expect("the guesses");
    std::fs::write(dir.join("site/kept.txt"), format!("token {TOKEN}\ngiven {GIVEN}\npassword {PASSWORD}\n")).expect("the values to keep hidden");

    let shown = call(&mut client, &mut view, "ana", "read_file", r#"{"path": "guesses.txt"}"#).await;
    let read = last_read(&dir, "ana");
    call(&mut client, &mut view, "ana", "bash", r#"{"command": "cat guesses.txt"}"#).await;
    let cat = last_read(&dir, "ana");
    call(&mut client, &mut view, "ana", "bash", r#"{"command": "cat kept.txt"}"#).await;
    let kept = last_read(&dir, "ana");
    // The person's app hides them all.
    assert!(shown.contains("[secret PIN/PIN]") && !shown.lines().any(|line| line.ends_with(PIN)), "{shown}");

    assert!(!kept.contains(TOKEN), "a token too strong to guess showed, given to no one: {kept}");
    assert!(kept.contains("token [secret Token/TOKEN]"), "{kept}");
    assert!(!kept.contains(GIVEN), "the value of a secret Ana was given showed: {kept}");
    assert!(kept.contains("given [secret Given/GIVEN]"), "{kept}");
    assert!(kept.contains("password [secret Bank login/PASSWORD]") && !kept.contains(PASSWORD), "{kept}");
    for (how, output) in [("read_file", &read), ("cat", &cat)] {
        let told: Vec<&str> = output.lines().filter(|line| line.contains("[secret")).collect();
        assert!(told.is_empty(), "{how} told which guess is a secret Ana wasn't given: {told:?}");
        for guess in &guesses {
            assert!(output.lines().any(|line| line.ends_with(guess.as_str())), "{how} didn't give back the guess {guess}: {output}");
        }
    }
}

/// A pipe message holding the value of a secret its agent wasn't given is
/// held for the person rather than refused by the secret's name, and what
/// the agent is told is the same whichever secret it holds: it can't test
/// guesses against the vault through the pipe.
#[tokio::test]
async fn a_pipe_message_holding_a_secret_its_agent_wasnt_given_is_held_and_names_none() {
    let (_dir, factory, mut client, mut view, pipe) = setup(false).await;
    vault(&mut client, &mut view, "lea").await;

    let mut said = Vec::new();
    // A short value beside punctuation is found too, as it's sent as is.
    for (value, text) in [(PIN, format!("Is it {PIN}?")), (PIN, format!("pin({PIN})")), (PASSWORD, format!("Is it {PASSWORD}?")), (TOKEN, format!("Is it {TOKEN}?"))] {
        let send = serde_json::json!({ "text": text }).to_string();
        let reply = call(&mut client, &mut view, "lea", "pipe_send", &send).await;
        let kept = pipes::messages_for_test(&factory, &pipe).pop().expect("the message");
        said.push((value, reply, kept));
    }

    for (value, reply, kept) in &said {
        for name in ["PIN", "Bank login", "Token", "PASSWORD", "TOKEN"] {
            assert!(!reply.contains(name), "the reply to a message holding {value} names a secret: {reply}");
        }
        assert_eq!(kept.state(), v1::PipeMessageState::Held, "a message holding {value} wasn't held for the person: {reply}\n{kept:?}");
    }
    let shape = |text: &str| text.chars().map(|letter| if letter.is_ascii_digit() { '0' } else { letter }).collect::<String>();
    for (_, reply, _) in &said[1..] {
        assert_eq!(shape(&said[0].1), shape(reply), "what the agent is told tells the secrets apart");
    }
}

/// With Review outgoing off, held or sent can't test guesses one after
/// another: once a message is held for a secret its agent wasn't given,
/// everything it sends waits for the person, told the same words, until
/// the person sends or discards one of its held messages. Taking the
/// message back doesn't let it go on, and the person is told why the
/// others wait.
#[tokio::test]
async fn after_a_message_held_for_a_secret_its_agents_messages_wait_until_the_person_decides() {
    let (_dir, factory, mut client, mut view, pipe) = setup(false).await;
    vault(&mut client, &mut view, "lea").await;
    let send = |text: &str| serde_json::json!({ "text": text }).to_string();
    let last = |factory: &std::sync::Arc<factoryd::Factory>| pipes::messages_for_test(factory, &pipe).pop().expect("the message");

    call(&mut client, &mut view, "lea", "pipe_send", &send("Launch is Friday.")).await;
    assert_ne!(last(&factory).state(), v1::PipeMessageState::Held, "nothing holds a clean one");
    let guessed = call(&mut client, &mut view, "lea", "pipe_send", &send(&format!("Is it {PIN}?"))).await;
    let first = last(&factory);
    assert_eq!(first.state(), v1::PipeMessageState::Held);
    assert!(first.note.contains("everything Lea sends to a pipe waits for you"), "{}", first.note);

    // Clean, and held all the same, with the same words.
    let shape = |text: &str| text.chars().map(|letter| if letter.is_ascii_digit() { '0' } else { letter }).collect::<String>();
    let clean = call(&mut client, &mut view, "lea", "pipe_send", &send("Is it 1234?")).await;
    let second = last(&factory);
    assert_eq!(second.state(), v1::PipeMessageState::Held, "{clean}");
    assert_eq!(shape(&clean), shape(&guessed), "what the agent is told tells them apart");
    assert!(second.note.contains(&format!("It waits behind message {} here", first.seq)), "{}", second.note);

    // Taking the first back lets nothing go.
    let reason = serde_json::json!({"message": first.seq, "reason": "Never mind."}).to_string();
    call(&mut client, &mut view, "lea", "pipe_withdraw", &reason).await;
    call(&mut client, &mut view, "lea", "pipe_send", &send("Is it 5678?")).await;
    let third = last(&factory);
    assert_eq!(third.state(), v1::PipeMessageState::Held, "still waits for the person");
    assert!(third.note.contains(&format!("message {} here. Lea took that one back, but it held one of your secrets", first.seq)), "{}", third.note);

    // The person discards one of them: what Lea sends goes as before.
    let discard = v1::DecidePipeMessage { pipe_id: pipe.clone(), seq: second.seq, allow: false, ..Default::default() };
    assert!(!matches!(apply_request(&mut client, &mut view, client_message::Body::DecidePipeMessage(discard)).await, Body::Error(_)));
    call(&mut client, &mut view, "lea", "pipe_send", &send("Is it 9012?")).await;
    assert_ne!(last(&factory).state(), v1::PipeMessageState::Held, "it goes once the person has looked");
}
