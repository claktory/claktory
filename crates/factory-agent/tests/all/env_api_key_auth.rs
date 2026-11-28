use std::sync::Arc;

use factory_agent::auth::{ApiKeyAuth, Env, EnvApiKeyAuth};
use factory_agent::credentials::Credential;

fn env(pairs: &[(&str, &str)]) -> Env {
    let pairs: Vec<(String, String)> = pairs.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect();
    Arc::new(move |name| pairs.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone()))
}

#[test]
fn the_base_url_variable_replaces_the_providers_url_for_either_key() {
    let auth = EnvApiKeyAuth { name: "Relay key", env_vars: &["RELAY_API_KEY"], base_url_var: Some("RELAY_BASE_URL") };
    let relayed = env(&[("RELAY_API_KEY", "placeholder"), ("RELAY_BASE_URL", "http://10.231.0.1:8080")]);
    let result = auth.resolve(&relayed, None).unwrap().unwrap();
    assert_eq!(result.auth.api_key.as_deref(), Some("placeholder"));
    assert_eq!(result.auth.base_url.as_deref(), Some("http://10.231.0.1:8080"));
    let stored = Credential::ApiKey { key: "stored".into(), extra: Default::default() };
    let result = auth.resolve(&relayed, Some(&stored)).unwrap().unwrap();
    assert_eq!((result.auth.api_key.as_deref(), result.auth.base_url.as_deref()), (Some("stored"), Some("http://10.231.0.1:8080")));
    let result = auth.resolve(&env(&[("RELAY_API_KEY", "key")]), None).unwrap().unwrap();
    assert_eq!(result.auth.base_url, None);
}

fn sent_to(url: &str) -> Result<Option<String>, String> {
    let auth = EnvApiKeyAuth { name: "OpenAI API key", env_vars: &["OPENAI_API_KEY"], base_url_var: Some("OPENAI_BASE_URL") };
    let set = env(&[("OPENAI_API_KEY", "sk-test"), ("OPENAI_BASE_URL", url)]);
    auth.resolve(&set, None).map(|result| result.and_then(|result| result.auth.base_url)).map_err(|error| error.to_string())
}

#[test]
fn a_key_goes_over_https_or_unencrypted_only_to_this_computer_or_a_private_network() {
    for kept in [
        "https://gateway.example/v1",
        "https://203.0.113.7/v1",
        "http://127.0.0.1:7500/v1",
        "http://[::1]:8080",
        "http://10.231.0.1:8080",
        "http://172.16.4.2/v1",
        "http://192.168.1.20:4000",
        "http://169.254.10.1",
        "http://[fd12:3456::1]:4000",
        "http://[fc00::1]",
        "http://[fe80::1]",
        "http://[::ffff:192.168.1.20]:4000",
    ] {
        assert_eq!(sent_to(kept), Ok(Some(kept.to_owned())), "{kept}");
    }
    for refused in [
        "http://203.0.113.7/v1",
        "http://8.8.8.8",
        "http://gateway.local:4000",
        "http://gateway:4000",
        "http://[::ffff:8.8.8.8]/v1",
        "http://100.64.0.1/v1",
        "http://0.0.0.0:4000",
        "http://[2001:db8::1]",
        "ftp://192.168.1.20/",
        "https://me:secret@gateway.example/v1",
        "http://me@127.0.0.1:7500",
        "not an address",
    ] {
        let error = sent_to(refused).expect_err(refused);
        assert!(error.contains("OPENAI_BASE_URL") && error.contains("OpenAI API key"), "{refused}: {error}");
    }
}

#[test]
fn a_refusal_says_why_without_the_addresss_secrets() {
    let error = sent_to("http://203.0.113.7/v1?token=abc").expect_err("public http");
    assert_eq!(
        error,
        "OPENAI_BASE_URL would send the OpenAI API key unencrypted to http://203.0.113.7. Claktory sends it only over https, or over http to an IP address on this computer or your private network."
    );
    let error = sent_to("https://me:hunter2@gateway.example/v1?token=abc").expect_err("userinfo");
    assert!(!error.contains("hunter2") && !error.contains("me:") && !error.contains("token=abc"), "{error}");
    assert!(error.contains("username or password"), "{error}");
}

#[test]
fn an_address_nothing_would_be_sent_to_is_no_error() {
    let auth = EnvApiKeyAuth { name: "OpenAI API key", env_vars: &["OPENAI_API_KEY"], base_url_var: Some("OPENAI_BASE_URL") };
    assert!(auth.resolve(&env(&[("OPENAI_BASE_URL", "http://203.0.113.7/v1")]), None).expect("no key, nothing sent").is_none());
    let stored = Credential::ApiKey { key: "stored".into(), extra: Default::default() };
    assert!(auth.resolve(&env(&[("OPENAI_BASE_URL", "http://203.0.113.7/v1")]), Some(&stored)).is_err(), "a stored key is held too");
}

/// A redirect is followed only to where a key may go: an address that
/// answers with one to plain http on the internet gets that answer back,
/// and the key goes no further.
#[tokio::test]
async fn a_redirect_is_followed_only_where_a_key_may_go() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let elsewhere = crate::support::server::serve(vec![crate::support::server::served_json(200, serde_json::json!({"data": []}))]).await;
    let redirecting = |location: String| async move {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("addr"));
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buffer = [0u8; 4096];
                let _ = socket.read(&mut buffer).await;
                let answer =
                    format!("HTTP/1.1 307 Temporary Redirect\r\nlocation: {location}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
                let _ = socket.write_all(answer.as_bytes()).await;
            }
        });
        base
    };
    let send = |base: String| async move {
        factory_agent::providers::client()
            .get(format!("{base}/models"))
            .header("x-api-key", "sk-test")
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await
            .expect("an answer")
            .status()
            .as_u16()
    };
    let near = redirecting(format!("{}/models", elsewhere.base_url)).await;
    assert_eq!(send(near).await, 200);
    assert_eq!(elsewhere.requests.lock().len(), 1);
    for far in ["http://203.0.113.7:9/models", "http://[::ffff:8.8.8.8]:9/models", "https://me:secret@127.0.0.1:9/models"] {
        let base = redirecting(far.to_owned()).await;
        assert_eq!(send(base).await, 307, "{far}");
    }
}
