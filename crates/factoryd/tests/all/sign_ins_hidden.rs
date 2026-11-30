//! A provider sign-in's key or tokens are hidden in what agents read, like
//! a secret's value, named after the provider.

use crate::common::{Client, Scripted, View, apply_request, create_agent, home, send_message, start_with, temp_dir};
use crate::pipes::{idle, select};
use factory_protocol::v1::entry::Kind;

/// Made up, too strong to guess: an API key, and a sign-in's tokens.
const KEY: &str = "sk-ant-api03-Rz5Kq8WmT2xLp7VbN4cHs9Dj";
const ACCESS: &str = "eyJhbGciOiJSUzI1NiJ9.Pq3Lx9VnB6tYw2KsM8dRf4Gh";
const REFRESH: &str = "rt_Vb7Hn2Qm9Xc4Lk8Wz3Pd6Tf1";

/// What Ana's reply shows when she writes `value`, which the person's
/// message asks for with its first letter escaped, so it isn't in their
/// words.
async fn writes(client: &mut Client, view: &mut View, value: &str) -> String {
    let escaped = format!("\\u{:04x}{}", u32::from(value.as_bytes()[0]), &value[1..]);
    let before = view.entries.len();
    apply_request(client, view, send_message("ana", &format!("say \"{escaped}\""))).await;
    view.follow(client, |view| {
        idle(view, "ana") && view.entries[before..].iter().any(|entry| matches!(entry.kind, Some(Kind::Assistant(_))))
    })
    .await;
    view.entries[before..]
        .iter()
        .find_map(|entry| match &entry.kind {
            Some(Kind::Assistant(text)) => Some(text.text.clone()),
            _ => None,
        })
        .expect("her reply")
}

#[tokio::test]
async fn a_sign_ins_key_and_tokens_are_hidden_named_after_the_provider() {
    let dir = temp_dir();
    let auth = home(&dir).auth_path();
    std::fs::create_dir_all(auth.parent().expect("its folder")).expect("home");
    let signed_in = serde_json::json!({
        "anthropic": {"type": "api_key", "key": KEY},
        "openai-codex": {"type": "oauth", "access": ACCESS, "refresh": REFRESH, "expires": 0},
    });
    std::fs::write(&auth, serde_json::to_vec(&signed_in).expect("JSON")).expect("auth.json");
    let (addr, _factory) = start_with(&dir, Scripted::signed_in()).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_agent("", "Ana", "")).await;
    apply_request(&mut client, &mut view, select("ana")).await;

    assert_eq!(writes(&mut client, &mut view, KEY).await, "[secret Anthropic sign-in/API key]");
    assert_eq!(writes(&mut client, &mut view, ACCESS).await, "[secret OpenAI Codex sign-in/access token]");
    assert_eq!(writes(&mut client, &mut view, REFRESH).await, "[secret OpenAI Codex sign-in/refresh token]");
}
