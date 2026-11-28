//! A Gemini API key, as the Claktory keeps it: checked with Google when
//! added, kept only in the vault (never in `auth.json`, nor its copy for an
//! older backend, and refused while the vault is locked), and in no other
//! file; an agent runs on it.

use std::path::Path;
use std::sync::Arc;

use crate::accounts::account;
use crate::common::{View, apply_request, describe, home, send_message, temp_dir};
use crate::sign_ins::{locked_after_restart, moved, open, plain, until};
use crate::usage_switch::{Answer, Route, Seen, create, serve_routes};
use factory_protocol::v1::{self, LoginPromptKind, client_message::Body as Request, server_message::Body};
use serde_json::json;

/// The key: never to be found in plaintext.
const KEY: &str = "AIza-gemini-sentinel-0123";

/// Gemini on this computer: its model list for the key's check, and "hi
/// from gemini" for any turn.
async fn serve_gemini() -> (String, Seen) {
    let route: Route = Arc::new(|path, _| -> Answer {
        if path.contains(":streamGenerateContent") {
            let event = json!({"candidates": [{"content": {"role": "model", "parts": [{"text": "hi from gemini"}]}, "finishReason": "STOP"}],
                "usageMetadata": {"promptTokenCount": 12, "candidatesTokenCount": 3, "totalTokenCount": 15}});
            return (200, String::new(), "text/event-stream", format!("data: {event}\n\n"));
        }
        if path.contains("/models") {
            return (200, String::new(), "application/json", json!({"models": [{"name": "models/gemini-4-neon"}]}).to_string());
        }
        (404, String::new(), "application/json", "{}".to_owned())
    });
    serve_routes(tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind"), route)
}

fn gemini(view: &View) -> v1::Provider {
    view.workspace.providers.iter().find(|provider| provider.id == "gemini").cloned().expect("gemini")
}

/// Adds the key through Settings → Providers' flow: asked for as a secret.
async fn add_key(client: &mut crate::common::Client, view: &mut View) {
    let start = Request::StartLogin(v1::StartLogin { provider_id: "gemini".into(), method_id: "api_key".into(), ..Default::default() });
    assert!(matches!(apply_request(client, view, start).await, Body::Ack(_)));
    view.follow(client, |view| {
        view.workspace.login.as_ref().and_then(|flow| flow.prompt.as_ref()).is_some_and(|prompt| prompt.kind() == LoginPromptKind::Secret)
    })
    .await;
    apply_request(client, view, Request::AnswerLogin(v1::AnswerLogin { text: KEY.into() })).await;
}

/// The files under `dir` with the key in them, sealed ones aside.
fn keys_in(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(path) = pending.pop() {
        let Ok(metadata) = std::fs::symlink_metadata(&path) else { continue };
        if metadata.is_dir() {
            pending.extend(std::fs::read_dir(&path).expect("dir").map(|entry| entry.expect("entry").path()));
        } else if std::fs::read(&path).is_ok_and(|bytes| bytes.windows(KEY.len()).any(|window| window == KEY.as_bytes())) {
            found.push(path.display().to_string());
        }
    }
    found
}

/// A key added in Settings is checked with Gemini, kept in the vault
/// alone (`auth.json`'s copy for the backend before keeps the others), and
/// an agent on Gemini answers with it.
#[tokio::test]
async fn a_gemini_key_is_kept_in_the_vault_alone_and_an_agent_runs_on_it() {
    let dir = temp_dir();
    let (base_url, seen) = serve_gemini().await;
    let bin = home(&dir).root().join("bin");
    std::fs::create_dir_all(&bin).expect("bin");
    std::fs::write(bin.join("factoryd.previous"), b"an older backend").expect("previous");
    std::fs::write(dir.join("auth.json"), json!({"anthropic": account("a")}).to_string()).expect("credentials");
    let (_running, mut client, mut view) = open(&dir, &base_url).await;
    until("the sign-ins move into the vault", || moved(&dir)).await;

    add_key(&mut client, &mut view).await;
    view.follow(&mut client, |view| view.workspace.login.is_none() && !gemini(view).signed_in_with.is_empty()).await;
    assert_eq!(gemini(&view).accounts.iter().map(|account| account.method_id.as_str()).collect::<Vec<_>>(), ["api_key"]);
    assert!(seen.lock().expect("lock").iter().any(|(path, _)| path == "/models?pageSize=1"), "the key was checked");

    create(&mut client, &mut view, "Builder", "gemini/gemini-4-neon", "high").await;
    apply_request(&mut client, &mut view, Request::SelectAgent(v1::SelectAgent { agent_id: "builder".into() })).await;
    apply_request(&mut client, &mut view, send_message("builder", "hello")).await;
    view.follow(&mut client, |view| describe(&view.entries).iter().any(|entry| entry == "assistant: hi from gemini")).await;
    assert!(seen.lock().expect("lock").iter().all(|(path, _)| !path.contains(KEY)), "the key went in an address");

    let copy = plain(&dir);
    assert_eq!(copy["anthropic"]["access"], "sk-ant-oat01-a", "the copy for the backend before stays");
    assert!(copy.get("gemini").is_none(), "{copy}");
    assert_eq!(keys_in(&dir), Vec::<String>::new());
}

/// Adding a Gemini key while the vault is locked is refused, saying why:
/// it's never kept in plaintext instead.
#[tokio::test]
async fn a_gemini_key_added_while_the_vault_is_locked_is_refused() {
    let dir = temp_dir();
    let (base_url, _) = serve_gemini().await;
    let (_factory, mut client, mut view, _) = locked_after_restart(&dir, &base_url).await;
    add_key(&mut client, &mut view).await;
    view.follow(&mut client, |view| view.workspace.login.as_ref().is_some_and(|login| !login.error.is_empty())).await;
    let error = view.workspace.login.clone().expect("login").error;
    assert!(error.starts_with("Your Gemini API key is kept with your secrets, which are locked now."), "{error}");
    assert!(plain(&dir).get("gemini").is_none());
    assert_eq!(gemini(&view).signed_in_with, "");
    assert_eq!(keys_in(&dir), Vec::<String>::new());
}
