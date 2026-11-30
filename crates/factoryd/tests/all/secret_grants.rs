//! A request for a secret its agent already has: answered at once, sending
//! it back to its error; asked again with `replace`, the person replaces
//! the secret's value, or asks it what failed, and never hands it the same
//! value again without saying so.

use crate::common::{Client, View, apply_request, create_agent, create_project, start, temp_dir};
use crate::pipes::{call, idle};
use factory_protocol::v1::{self, client_message::Body as Request, entry::Kind, server_message::Body};

/// Bo, holding GitHub (GITHUB_TOKEN).
async fn setup() -> (Client, View) {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_agent("site", "Bo", "")).await;
    let secret = v1::CreateSecret {
        name: "GitHub".into(),
        entries: vec![v1::SecretEntry { variable: "GITHUB_TOKEN".into(), value: "ghp_old_value_000000".into(), file: false }],
        ..Default::default()
    };
    apply_request(&mut client, &mut view, Request::CreateSecret(secret)).await;
    let id = github(&view).id;
    let grant = v1::GrantSecret { id, agent_id: "bo".into(), proof: None, fill_only: false };
    apply_request(&mut client, &mut view, Request::GrantSecret(grant)).await;
    (client, view)
}

fn github(view: &View) -> v1::SecretInfo {
    view.workspace.vault.clone().unwrap_or_default().secrets.into_iter().find(|secret| secret.name == "GitHub").expect("GitHub")
}

/// Bo's latest request.
fn latest(view: &View) -> v1::SecretRequest {
    view.entries
        .iter()
        .rev()
        .find_map(|entry| match &entry.kind {
            Some(Kind::SecretRequest(request)) => Some(request.clone()),
            _ => None,
        })
        .expect("a request")
}

/// The latest event from Claktory whose summary starts with `start`, once Bo
/// is idle again.
async fn told(client: &mut Client, view: &mut View, start: &str) -> v1::Event {
    let found = |view: &View| {
        view.entries.iter().rev().find_map(|entry| match &entry.kind {
            Some(Kind::Event(event)) if event.summary.starts_with(start) => Some(event.clone()),
            _ => None,
        })
    };
    view.follow(client, |view| found(view).is_some() && idle(view, "bo")).await;
    found(view).expect("told")
}

fn asking(replace: bool) -> String {
    serde_json::json!({
        "name": "GitHub token",
        "description": "Push to claktory/factory.",
        "variables": [{"name": "GITHUB_TOKEN"}],
        "reason": "git push says 401 Bad credentials.",
        "replace": replace,
    })
    .to_string()
}

fn decide(request: &v1::SecretRequest) -> v1::DecideSecretRequest {
    v1::DecideSecretRequest {
        agent_id: "bo".into(),
        request_id: request.id.clone(),
        revision: Some(request.revision),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_secret_the_agent_has_is_never_handed_over_again_as_if_new() {
    let (mut client, mut view) = setup().await;

    // Asked by its variable, under another name: answered at once, no card.
    let said = call(&mut client, &mut view, "bo", "secrets_request", &asking(false)).await;
    assert_eq!(
        said,
        "You already have GitHub (sets GITHUB_TOKEN). If a command using it failed, read the error first. If it says the key is expired, \
         revoked or lacks a permission, ask again with replace: true and say so in reason: the person can replace its value. Nothing was asked."
    );
    assert!(!view.entries.iter().any(|entry| matches!(&entry.kind, Some(Kind::SecretRequest(_)))), "no request was made");

    // Asked again to replace it: the person sends it back to its error.
    call(&mut client, &mut view, "bo", "secrets_request", &asking(true)).await;
    let request = latest(&view);
    assert_eq!(request.fitting_secret_id, github(&view).id);
    let both = apply_request(
        &mut client,
        &mut view,
        Request::DecideSecretRequest(v1::DecideSecretRequest { approve: true, ask_what_failed: true, ..decide(&request) }),
    )
    .await;
    assert!(matches!(&both, Body::Error(error) if error.message == "Ask what failed, or give a secret: not both."), "{both:?}");
    let asked = v1::DecideSecretRequest { ask_what_failed: true, comment: "Did the push use the right remote?".into(), ..decide(&request) };
    apply_request(&mut client, &mut view, Request::DecideSecretRequest(asked)).await;
    let event = told(&mut client, &mut view, "The person asked what failed with GitHub").await;
    assert!(
        event.text.contains("you already have GitHub (sets GITHUB_TOKEN), so giving it again would hand you the same value"),
        "{}",
        event.text
    );
    assert!(event.text.contains("Did the push use the right remote?"), "{}", event.text);
    let closed = latest(&view);
    assert_eq!(
        (closed.state(), closed.asked_what_failed, closed.replied, closed.given_secret_id.as_str()),
        (v1::SecretRequestState::Dismissed, true, false, "")
    );

    // Given the same secret again on the card: said as it is.
    call(&mut client, &mut view, "bo", "secrets_request", &asking(true)).await;
    let request = latest(&view);
    let again = v1::DecideSecretRequest { approve: true, secret_id: github(&view).id, ..decide(&request) };
    apply_request(&mut client, &mut view, Request::DecideSecretRequest(again)).await;
    told(&mut client, &mut view, "The person gave you GitHub again, with the same value").await;

    // Replaced: new values for each of its variables, for everyone who has it.
    call(&mut client, &mut view, "bo", "secrets_request", &asking(true)).await;
    let request = latest(&view);
    let before = github(&view).version;
    let entry = |variable: &str| v1::SecretEntry { variable: variable.into(), value: "ghp_new_value_111111".into(), file: false };
    let wrong =
        v1::DecideSecretRequest { approve: true, secret_id: github(&view).id, entries: vec![entry("GH_TOKEN")], ..decide(&request) };
    let refused = apply_request(&mut client, &mut view, Request::DecideSecretRequest(wrong)).await;
    assert!(
        matches!(&refused, Body::Error(error) if error.message == "Give a new value for each of GitHub's variables: GITHUB_TOKEN."),
        "{refused:?}"
    );
    let replace =
        v1::DecideSecretRequest { approve: true, secret_id: github(&view).id, entries: vec![entry("GITHUB_TOKEN")], ..decide(&request) };
    apply_request(&mut client, &mut view, Request::DecideSecretRequest(replace)).await;
    told(&mut client, &mut view, "The person replaced GitHub's value and gave it to you").await;
    let replaced = latest(&view);
    assert_eq!((replaced.state(), replaced.replaced), (v1::SecretRequestState::Granted, true));
    view.follow(&mut client, |view| github(view).version > before).await;
    assert_eq!(view.workspace.vault.clone().unwrap_or_default().secrets.len(), 1, "replaced in place, not added");
}

#[tokio::test]
async fn an_api_key_asked_for_as_a_file_gets_a_note() {
    let (mut client, mut view) = setup().await;
    let ask = serde_json::json!({
        "name": "OpenAI key",
        "description": "Run the site's tests.",
        "variables": [{"name": "OPENAI_API_KEY", "file": true}],
        "reason": "The tests call the API.",
    });
    let said = call(&mut client, &mut view, "bo", "secrets_request", &ask.to_string()).await;
    assert!(said.contains("Most tools want an API key itself; ask for a file only if the tool needs one."), "{said}");
}
