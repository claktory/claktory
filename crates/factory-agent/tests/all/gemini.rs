//! Gemini with an API key: the request (the key only in its header, the
//! conversation with its thought signatures, tools and thinking level),
//! the streamed answer and its usage, Google's refusals, the key's check
//! and the model list.

use factory_agent::auth::RequestAuth;
use factory_agent::providers::catalog::models;
use factory_agent::providers::gemini::{self, stream_simple};
use factory_agent::providers::keys::{self, KeyCheck};
use factory_agent::providers::listing;
use factory_agent::stream::{LlmContext, StreamOptions, ThinkingLevel};
use factory_agent::tools::ToolSpec;
use factory_agent::types::{AssistantMessage, AssistantPart, Message, Model, StopReason, ToolResultMessage, ToolResultPart, UserMessage};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::support::server::{Served, serve, served_json};

const KEY: &str = "AIzaTestKey-0123456789";

fn model(id: &str, base_url: &str) -> Model {
    let mut model = models("gemini").into_iter().find(|model| model.id == id).expect("bundled");
    model.base_url = format!("{base_url}/v1beta");
    model
}

fn options(effort: Option<ThinkingLevel>) -> StreamOptions {
    StreamOptions { api_key: Some(KEY.into()), reasoning: effort, ..StreamOptions::default() }
}

fn sse(events: &[Value]) -> Served {
    Served {
        status: 200,
        content_type: "text/event-stream",
        chunks: events.iter().map(|event| format!("data: {event}\r\n\r\n")).collect(),
        hold: false,
        hold_before_headers: false,
    }
}

fn bash() -> ToolSpec {
    ToolSpec {
        name: "bash".into(),
        label: "bash".into(),
        description: "Run a command.".into(),
        parameters: json!({"type": "object", "required": ["command"], "properties": {"command": {"type": "string"}}}),
        constrained_sampling: Value::Null,
    }
}

fn context(messages: Vec<Message>) -> LlmContext {
    LlmContext { system_prompt: Some("You are Ada.".into()), messages, tools: vec![bash()] }
}

/// A turn that thinks, says something and calls a tool, as Gemini streams it.
fn a_turn_with_a_call() -> Vec<Value> {
    vec![
        json!({"candidates": [{"content": {"role": "model", "parts": [{"text": "Looking at ", "thought": true}]}}], "responseId": "resp-1"}),
        json!({"candidates": [{"content": {"role": "model", "parts": [{"text": "the folder.", "thought": true, "thoughtSignature": "c2lnLXRob3VnaHQ="}]}}]}),
        json!({"candidates": [{"content": {"role": "model", "parts": [{"text": "Let me "}]}}]}),
        json!({"candidates": [{"content": {"role": "model", "parts": [{"text": "look."}]}}]}),
        json!({"candidates": [{"content": {"role": "model", "parts": [
            {"functionCall": {"id": "fc-1", "name": "bash", "args": {"command": "ls"}}, "thoughtSignature": "c2lnLWNhbGw="},
            {"functionCall": {"id": "fc-2", "name": "bash", "args": {"command": "pwd"}}}
        ]}, "finishReason": "STOP"}],
            "usageMetadata": {"promptTokenCount": 5000, "cachedContentTokenCount": 4096, "candidatesTokenCount": 40, "thoughtsTokenCount": 60, "totalTokenCount": 5100}}),
    ]
}

/// A turn: the request carries the key only in its header, the system
/// prompt, the tools as JSON Schema and the thinking level Gemini takes
/// for the effort; the answer keeps each part's signature and the calls'
/// ids, ends on its tool calls, and counts the cached prompt as read.
#[tokio::test]
async fn a_turn_streams_thoughts_text_and_calls_with_their_signatures_and_usage() {
    let server = serve(vec![sse(&a_turn_with_a_call())]).await;
    let carbon = model("gemini-4-carbon", &server.base_url);
    let context = context(vec![Message::User(UserMessage::text("What's here?", 1))]);
    let message = stream_simple(&carbon, context, options(Some(ThinkingLevel::Minimal))).expect("stream").result().await.expect("message");

    let request = server.requests.lock()[0].clone();
    assert_eq!(request.path, "/v1beta/models/gemini-4-carbon:streamGenerateContent?alt=sse");
    assert!(!request.path.contains(KEY));
    assert_eq!(request.headers.iter().find(|(name, _)| name == "x-goog-api-key").map(|(_, value)| value.as_str()), Some(KEY));
    assert!(!request.headers.iter().any(|(name, _)| name == "authorization"));
    let body = &request.body;
    assert_eq!(body["systemInstruction"], json!({"parts": [{"text": "You are Ada."}]}));
    assert_eq!(body["contents"], json!([{"role": "user", "parts": [{"text": "What's here?"}]}]));
    assert_eq!(body["tools"][0]["functionDeclarations"][0]["parametersJsonSchema"], bash().parameters);
    // Gemini 4 Carbon thinks at low at the least.
    assert_eq!(body["generationConfig"]["thinkingConfig"], json!({"includeThoughts": true, "thinkingLevel": "low"}));
    // As much as the model gives, never more.
    assert_eq!(body["generationConfig"]["maxOutputTokens"], json!(carbon.max_tokens));

    assert_eq!((message.stop_reason, message.error_message.as_deref()), (StopReason::ToolUse, None));
    assert_eq!(
        message.content,
        vec![
            AssistantPart::Thinking {
                thinking: "Looking at the folder.".into(),
                thinking_signature: Some("c2lnLXRob3VnaHQ=".into()),
                redacted: None
            },
            AssistantPart::Text { text: "Let me look.".into(), text_signature: None },
            AssistantPart::ToolCall {
                id: "fc-1".into(),
                name: "bash".into(),
                arguments: json!({"command": "ls"}),
                thought_signature: Some("c2lnLWNhbGw=".into())
            },
            AssistantPart::ToolCall {
                id: "fc-2".into(),
                name: "bash".into(),
                arguments: json!({"command": "pwd"}),
                thought_signature: None
            },
        ]
    );
    let usage = &message.usage;
    assert_eq!((usage.input, usage.cache_read, usage.output, usage.reasoning, usage.total_tokens), (904, 4096, 100, Some(60), 5100));
    let expected = (904.0 * 4.0 + 4096.0 * 0.2 + 100.0 * 20.0) / 1_000_000.0;
    assert!((usage.cost.total - expected).abs() < 1e-12, "{}", usage.cost.total);
    assert_eq!(message.extra["responseId"], "resp-1");
}

fn result(id: &str, content: Vec<ToolResultPart>, is_error: bool) -> Message {
    Message::ToolResult(ToolResultMessage {
        tool_call_id: id.into(),
        tool_name: "bash".into(),
        content,
        details: Value::Null,
        usage: None,
        is_error,
        timestamp: 3,
        started: None,
    })
}

/// The next request: Gemini's own answer goes back as it came (thoughts,
/// signatures and call ids), the tool results as one turn of function
/// responses by id, an image inside its response. Another model's calls go
/// with the stand-in signature on the first and no ids, and its thinking
/// as text.
#[tokio::test]
async fn history_goes_back_with_its_signatures_and_another_models_calls_with_the_stand_in() {
    let server = serve(vec![
        sse(&a_turn_with_a_call()),
        sse(&[json!({"candidates": [{"content": {"parts": [{"text": "Done."}]}, "finishReason": "STOP"}]})]),
    ])
    .await;
    let carbon = model("gemini-4-carbon", &server.base_url);
    let first = context(vec![Message::User(UserMessage::text("What's here?", 1))]);
    let answer = stream_simple(&carbon, first.clone(), options(None)).expect("stream").result().await.expect("message");

    let other = AssistantMessage {
        content: vec![
            AssistantPart::Thinking { thinking: "Check first.".into(), thinking_signature: Some("anthropic-sig".into()), redacted: None },
            AssistantPart::ToolCall {
                id: "toolu_1".into(),
                name: "bash".into(),
                arguments: json!({"command": "date"}),
                thought_signature: None,
            },
        ],
        provider: "anthropic".into(),
        api: "anthropic-messages".into(),
        model: "claude-opus-5-5".into(),
        ..answer.clone()
    };
    let mut context = first;
    context.messages.extend([
        Message::Assistant(other),
        result("toolu_1", vec![ToolResultPart::Text { text: "Sat".into() }], false),
        Message::Assistant(answer),
        result(
            "fc-1",
            vec![
                ToolResultPart::Text { text: "a.txt".into() },
                ToolResultPart::Image { data: "aW1n".into(), mime_type: "image/png".into(), digest: None },
            ],
            false,
        ),
        result("fc-2", vec![ToolResultPart::Text { text: "no such dir".into() }], true),
    ]);
    let done = stream_simple(&carbon, context, options(None)).expect("stream").result().await.expect("message");
    assert_eq!(done.stop_reason, StopReason::Stop);

    let body = server.requests.lock()[1].body.clone();
    assert!(body["generationConfig"]["thinkingConfig"].get("thinkingLevel").is_none(), "no effort: the model's own");
    assert_eq!(
        body["contents"],
        json!([
            {"role": "user", "parts": [{"text": "What's here?"}]},
            {"role": "model", "parts": [
                {"text": "Check first."},
                {"functionCall": {"name": "bash", "args": {"command": "date"}}, "thoughtSignature": gemini::STAND_IN_SIGNATURE}
            ]},
            {"role": "user", "parts": [{"functionResponse": {"name": "bash", "response": {"output": "Sat"}}}]},
            {"role": "model", "parts": [
                {"thought": true, "text": "Looking at the folder.", "thoughtSignature": "c2lnLXRob3VnaHQ="},
                {"text": "Let me look."},
                {"functionCall": {"name": "bash", "args": {"command": "ls"}, "id": "fc-1"}, "thoughtSignature": "c2lnLWNhbGw="},
                {"functionCall": {"name": "bash", "args": {"command": "pwd"}, "id": "fc-2"}}
            ]},
            {"role": "user", "parts": [
                {"functionResponse": {"name": "bash", "id": "fc-1", "response": {"output": "a.txt"}, "parts": [{"inlineData": {"mimeType": "image/png", "data": "aW1n"}}]}},
                {"functionResponse": {"name": "bash", "id": "fc-2", "response": {"error": "no such dir"}}}
            ]}
        ])
    );
}

async fn failure(status: u16, error: Value) -> AssistantMessage {
    let server = serve(vec![served_json(status, json!({"error": error}))]).await;
    let neon = model("gemini-4-neon", &server.base_url);
    stream_simple(&neon, context(vec![Message::User(UserMessage::text("hi", 1))]), options(None))
        .expect("stream")
        .result()
        .await
        .expect("message")
}

/// Google's refusals: a key it doesn't take marks the key refused, used-up
/// credit marks it out of credit, a rate limit waits as long as Google
/// asks and isn't said as a quota (which would end the agent's turn), the
/// day's quota is. The key never shows in what's said.
#[tokio::test]
async fn refusals_mark_the_key_and_a_rate_limit_waits_as_asked() {
    let bad = failure(
        400,
        json!({"code": 400, "message": format!("API key not valid ({KEY}). Please pass a valid API key."), "status": "INVALID_ARGUMENT",
            "details": [{"@type": "type.googleapis.com/google.rpc.ErrorInfo", "reason": "API_KEY_INVALID", "domain": "googleapis.com"}]}),
    )
    .await;
    let said = bad.error_message.clone().unwrap_or_default();
    assert_eq!(bad.stop_reason, StopReason::Error);
    assert!(said.starts_with("Gemini API error (400): API key not valid ([key])"), "{said}");
    assert!(factory_agent::accounts::refused(&bad).is_some(), "{:?}", bad.extra);

    let spent = failure(429, json!({"code": 429, "message": "Your prepayment credits are depleted. Please go to AI Studio to manage your billing.", "status": "RESOURCE_EXHAUSTED"})).await;
    assert!(factory_agent::accounts::out_of_credit(&spent), "{:?}", spent.extra);

    let busy = failure(
        429,
        json!({"code": 429, "message": "You exceeded your current quota, please check your plan and billing details.", "status": "RESOURCE_EXHAUSTED",
            "details": [
                {"@type": "type.googleapis.com/google.rpc.QuotaFailure", "violations": [{"quotaId": "GenerateRequestsPerMinutePerProjectPerModel"}]},
                {"@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": "37s"}
            ]}),
    )
    .await;
    let said = busy.error_message.clone().unwrap_or_default();
    assert_eq!(factory_agent::accounts::retry_after(&busy), Some(37_000));
    assert!(factory_agent::guard::lasting_outage(&said) && factory_agent::guard::recoverable_response(&said), "{said}");

    let day = failure(
        429,
        json!({"code": 429, "message": "You exceeded your current quota.", "status": "RESOURCE_EXHAUSTED",
            "details": [{"@type": "type.googleapis.com/google.rpc.QuotaFailure", "violations": [{"quotaId": "GenerateRequestsPerDayPerProjectPerModel"}]}]}),
    )
    .await;
    assert!(!factory_agent::guard::recoverable_response(day.error_message.as_deref().unwrap_or_default()), "{:?}", day.error_message);
}

/// An address a key may not go to is refused before anything is sent.
#[tokio::test]
async fn a_key_never_goes_to_another_computer_over_http() {
    let mut neon = model("gemini-4-neon", "http://192.168.1.20:8080");
    let refused = stream_simple(&neon, context(Vec::new()), options(None)).expect_err("refused").to_string();
    assert!(refused.contains("192.168.1.20"), "{refused}");
    neon.base_url = "http://192.168.1.20:8080/v1beta".into();
    let check = keys::gemini(neon.base_url.clone(), RequestAuth { api_key: Some(KEY.into()), ..RequestAuth::default() }).await;
    assert!(matches!(check, KeyCheck::Unchecked(_)), "{check:?}");
}

/// One answer bigger than Claktory reads ends the stream.
#[tokio::test]
async fn an_event_too_big_ends_the_answer() {
    let huge = format!("data: {{\"candidates\": [{{\"content\": {{\"parts\": [{{\"text\": \"{}", "a".repeat(33 * 1024 * 1024));
    let server =
        serve(vec![Served { status: 200, content_type: "text/event-stream", chunks: vec![huge], hold: false, hold_before_headers: false }])
            .await;
    let neon = model("gemini-4-neon", &server.base_url);
    let message = stream_simple(&neon, context(vec![Message::User(UserMessage::text("hi", 1))]), options(None))
        .expect("stream")
        .result()
        .await
        .expect("message");
    assert_eq!(message.stop_reason, StopReason::Error);
    assert!(
        message.error_message.as_deref().is_some_and(|said| said.contains("longer than Claktory reads")),
        "{:?}",
        message.error_message
    );
}

/// The key's check: one model of the list, the key in its header; a key
/// Google calls not valid is refused.
#[tokio::test]
async fn a_new_key_is_checked_with_one_model_of_the_list() {
    let server = serve(vec![
        served_json(200, json!({"models": [{"name": "models/gemini-4-neon"}]})),
        served_json(
            400,
            json!({"error": {"code": 400, "message": "API key not valid. Please pass a valid API key.", "status": "INVALID_ARGUMENT",
            "details": [{"reason": "API_KEY_INVALID"}]}}),
        ),
    ])
    .await;
    let base = format!("{}/v1beta", server.base_url);
    let auth = RequestAuth { api_key: Some(KEY.into()), ..RequestAuth::default() };
    assert_eq!(keys::gemini(base.clone(), auth.clone()).await, KeyCheck::Accepted);
    assert!(matches!(keys::gemini(base, auth).await, KeyCheck::Refused(_)));
    let requests = server.requests.lock().clone();
    assert_eq!(requests[0].path, "/v1beta/models?pageSize=1");
    assert!(requests.iter().all(|request| request.headers.contains(&("x-goog-api-key".to_owned(), KEY.to_owned()))));
}

/// A redirect isn't followed: the key would go with it, to wherever it
/// points.
#[tokio::test]
async fn a_redirect_is_never_followed_with_the_key() {
    let elsewhere = serve(vec![served_json(200, json!({"models": []}))]).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let base = format!("http://{}/v1beta", listener.local_addr().expect("addr"));
    let location = format!("{}/v1beta/models", elsewhere.base_url);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buffer = [0u8; 4096];
            let _ = socket.read(&mut buffer).await;
            let answer =
                format!("HTTP/1.1 307 Temporary Redirect\r\nlocation: {location}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
            let _ = socket.write_all(answer.as_bytes()).await;
        }
    });
    let check = keys::gemini(base.clone(), RequestAuth { api_key: Some(KEY.into()), ..RequestAuth::default() }).await;
    assert!(matches!(check, KeyCheck::Unchecked(_)), "{check:?}");
    let listed = listing::fetch("gemini", &base, &RequestAuth { api_key: Some(KEY.into()), ..RequestAuth::default() }).await;
    assert!(listed.is_err());
    let neon = model("gemini-4-neon", base.trim_end_matches("/v1beta"));
    let message = stream_simple(&neon, context(vec![Message::User(UserMessage::text("hi", 1))]), options(None))
        .expect("stream")
        .result()
        .await
        .expect("message");
    assert_eq!(message.stop_reason, StopReason::Error);
    assert!(elsewhere.requests.lock().is_empty());
}

/// Gemini's list: the models that write text with tools, Claktory's own
/// first with what the list says of them, a new one made from the closest
/// with its own name; one answer is never more than a stream gives.
#[test]
fn the_list_keeps_models_agents_run_on() {
    let listing = json!({"models": [
        {"name": "models/gemini-4-neon", "displayName": "Gemini 4 Neon", "inputTokenLimit": 1048576, "outputTokenLimit": 1048576,
            "supportedGenerationMethods": ["generateContent", "countTokens"], "thinking": true},
        {"name": "models/gemini-4-krypton", "displayName": "Gemini 4 Krypton\u{7}", "inputTokenLimit": 2097152, "outputTokenLimit": 65536,
            "supportedGenerationMethods": ["generateContent"], "thinking": true},
        {"name": "models/gemini-3.8-flash-tts", "displayName": "TTS", "supportedGenerationMethods": ["generateContent"]},
        {"name": "models/gemini-nano-banana-2.1", "supportedGenerationMethods": ["generateContent"]},
        {"name": "models/gemini-embedding-2", "supportedGenerationMethods": ["embedContent"]},
        {"name": "models/gemini-2.5-flash-preview-09-2025", "supportedGenerationMethods": ["generateContent"]},
        {"name": "models/gemini-4-argon", "supportedGenerationMethods": ["countTokens"]}
    ]});
    let models = listing::parse("gemini", listing.to_string().as_bytes()).expect("Gemini's list");
    let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
    for bundled in factory_agent::providers::catalog::models("gemini") {
        assert!(ids.contains(&bundled.id.as_str()), "{}", bundled.id);
    }
    assert!(
        !ids.iter().any(|id| id.contains("tts") || id.contains("banana") || id.contains("embedding") || id.contains("09-2025")),
        "{ids:?}"
    );
    let neon = models.iter().find(|model| model.id == "gemini-4-neon").expect("neon");
    assert_eq!(neon.max_tokens, 65_536);
    let krypton = models.iter().find(|model| model.id == "gemini-4-krypton").expect("krypton");
    assert_eq!((krypton.name.as_str(), krypton.context_window, krypton.provider.as_str()), ("Gemini 4 Krypton", 2_097_152, "gemini"));
    assert!(listing::parse("gemini", br#"{"data": []}"#).is_err());
}

/// Against Gemini itself, with a test key in `GEMINI_API_KEY` (never
/// printed): a turn that calls a tool, its result back with the call's
/// signature, the answer after it, and the model list. Run by hand:
/// `cargo test -p factory-agent --test all gemini::live -- --ignored`.
#[tokio::test]
#[ignore = "calls Gemini with a real key"]
async fn live_a_turn_with_a_tool_and_the_list() {
    let Ok(key) = std::env::var("GEMINI_API_KEY") else { panic!("GEMINI_API_KEY isn't set") };
    let id = std::env::var("GEMINI_LIVE_MODEL").unwrap_or_else(|_| "gemini-4-hydrogen".into());
    let model = models("gemini").into_iter().find(|model| model.id == id).expect("bundled");
    let options = StreamOptions { api_key: Some(key.clone()), reasoning: Some(ThinkingLevel::Low), ..StreamOptions::default() };
    let mut context = context(vec![Message::User(UserMessage::text(
        "Run `echo gemini-ok` with your bash tool, then tell me in one short sentence what it printed.",
        1,
    ))]);
    let first = stream_simple(&model, context.clone(), options.clone()).expect("stream").result().await.expect("message");
    assert_eq!((first.stop_reason, first.error_message.as_deref()), (StopReason::ToolUse, None));
    let calls: Vec<(String, Option<String>)> = first
        .content
        .iter()
        .filter_map(|part| match part {
            AssistantPart::ToolCall { id, thought_signature, .. } => Some((id.clone(), thought_signature.clone())),
            _ => None,
        })
        .collect();
    assert!(calls.first().is_some_and(|(_, signature)| signature.is_some()), "the first call carries a signature");
    println!(
        "first: {} parts, usage in {} cached {} out {} thinking {:?}",
        first.content.len(),
        first.usage.input,
        first.usage.cache_read,
        first.usage.output,
        first.usage.reasoning
    );
    context.messages.push(Message::Assistant(first));
    for (id, _) in calls {
        context.messages.push(result(&id, vec![ToolResultPart::Text { text: "gemini-ok".into() }], false));
    }
    let second = stream_simple(&model, context, options).expect("stream").result().await.expect("message");
    assert_eq!((second.stop_reason, second.error_message.as_deref()), (StopReason::Stop, None));
    let text: String = second
        .content
        .iter()
        .filter_map(|part| match part {
            AssistantPart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(text.contains("gemini-ok"), "{text}");
    assert!(second.usage.input + second.usage.cache_read > 0 && second.usage.output > 0 && second.usage.cost.total > 0.0);
    println!(
        "second: {text:?}, usage in {} cached {} out {} cost {:.6}",
        second.usage.input, second.usage.cache_read, second.usage.output, second.usage.cost.total
    );

    let auth = RequestAuth { api_key: Some(key), ..RequestAuth::default() };
    assert_eq!(keys::gemini(gemini::BASE_URL.into(), auth.clone()).await, KeyCheck::Accepted);
    let body = listing::fetch("gemini", gemini::BASE_URL, &auth).await.expect("the list");
    let listed = listing::parse("gemini", &body).expect("Gemini's list");
    println!("models: {:?}", listed.iter().map(|model| (&model.id, model.context_window, model.max_tokens)).collect::<Vec<_>>());
}
