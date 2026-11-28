//! Gemini with an API key from Google AI Studio: Google's Gemini API
//! (`generativelanguage.googleapis.com`), its stateless `generateContent`
//! stream. Claktory keeps the conversation and sends it whole each time;
//! Google's own conversation store (its Interactions API) isn't used.
//!
//! - The key goes only in the `x-goog-api-key` header, never in an address,
//!   and Gemini's requests follow no redirect: a redirect keeps a custom
//!   header such as this one, even to another host.
//! - Thought signatures (Google's opaque record of the model's reasoning)
//!   are kept on the parts they came with and sent back only to the same
//!   model. A tool call made on another model goes with Google's stand-in
//!   signature, as Gemini 3 and later refuse a turn's first call without one.
//! - Caching is Google's implicit cache: nothing to ask for, its hits come
//!   back as `cachedContentTokenCount`.
//! - Images go inline (`inlineData`), never to Google's Files API.

use hashbrown::HashSet;
use std::sync::LazyLock;

use futures_util::StreamExt;
use serde_json::{Map, Value, json};

use crate::auth::EnvApiKeyAuth;
use crate::errors::Error;
use crate::providers::openai_responses::transform_messages;
use crate::providers::sdk::{send_request, stream_error, transport_error};
use crate::providers::{Provider, api_key, check_cancelled, clamp_max_tokens, client_api_key, count, model_headers, stream_effort};
use crate::sse::SseDecoder;
use crate::stream::{EventSink, EventStream, LlmContext, StreamOptions, ThinkingLevel, pending_message};
use crate::tools::ToolSpec;
use crate::types::{
    AssistantMessage, AssistantPart, IMAGE_GONE, ImageData, Message, Model, ModelCost, StopReason, StreamEvent, ToolResultPart,
    UserContent, UserPart,
};
use crate::usage::calculate_cost;

pub const ID: &str = "gemini";
/// Gemini's API, version v1beta: the one that takes thinking levels and
/// thought signatures.
pub const BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";
/// Where `GEMINI_BASE_URL` in factoryd's environment points it instead (a
/// test's stand-in).
pub const BASE_URL_VAR: &str = "GEMINI_BASE_URL";
/// The header the key goes in.
pub const KEY_HEADER: &str = "x-goog-api-key";
pub const API: &str = "google-generative-ai";
const ERROR_PREFIX: &str = "Gemini API error";
/// What Google takes in place of a thought signature on a tool call the
/// model didn't make (another model's, earlier in the turn).
pub const STAND_IN_SIGNATURE: &str = "skip_thought_signature_validator";
/// The most one streamed answer gives: Gemini 4 stops a stream there and
/// would ask to be continued past it.
pub const STREAM_OUTPUT_MOST: u64 = 65_536;
/// The most one event of a stream may be: a tool call's arguments come
/// whole, in one event (a file written, say).
const EVENT_MOST: usize = 32 * 1024 * 1024;
/// The most a whole answer may be.
const STREAM_MOST: usize = 256 * 1024 * 1024;
/// The most of a failed answer's body read.
const ERROR_BODY_MOST: usize = 64 * 1024;
/// Begins the ids Claktory gives tool calls Gemini gave none: never sent
/// back as Gemini's own.
const OWN_ID: &str = "claktory-call-";

pub fn provider() -> Provider {
    let mut provider = Provider::new(
        ID,
        "Gemini",
        BASE_URL,
        api_key(EnvApiKeyAuth { name: "Gemini API key", env_vars: &["GEMINI_API_KEY"], base_url_var: Some(BASE_URL_VAR) }),
        None,
        stream_simple,
    );
    provider.check_key = Some(crate::providers::keys::gemini);
    provider
}

/// Whether a Gemini key may go to `url`: any https address, or http only to
/// this computer (a loopback address, as tests' stand-ins are), and never
/// one with a user or password in it.
pub fn allowed(url: &str) -> bool {
    let Ok(url) = url::Url::parse(url) else { return false };
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    match (url.scheme(), url.host()) {
        ("https", Some(_)) => true,
        ("http", Some(url::Host::Ipv4(ip))) => ip.is_loopback(),
        ("http", Some(url::Host::Ipv6(ip))) => ip.is_loopback(),
        _ => false,
    }
}

/// Refused before anything is sent: an address a key may not go to.
pub fn not_allowed(url: &str) -> Error {
    let host = url::Url::parse(url).ok().and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_default();
    Error::Other(format!("A Gemini API key goes only over https, or to this computer; not to {host}."))
}

/// The client Gemini's requests go with: one that follows no redirect.
pub fn client() -> &'static reqwest::Client {
    static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
        reqwest::Client::builder()
            .use_preconfigured_tls((*crate::providers::tls_config()).clone())
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default()
    });
    &CLIENT
}

pub fn stream_simple(model: &Model, context: LlmContext, options: StreamOptions) -> Result<EventStream, Error> {
    if !allowed(&model.base_url) {
        return Err(not_allowed(&model.base_url));
    }
    client_api_key(model, &options, &[KEY_HEADER])?;
    let max_tokens = clamp_max_tokens(model, &context, model.max_tokens.min(STREAM_OUTPUT_MOST));
    let effort = stream_effort(model, &options);
    spawn_stream!(
        model,
        options,
        parser = Parser::new(pending_message(&model), &model),
        parser.output,
        request(&context, &options, max_tokens, effort)
    )
}

/// The request's body: the conversation, the system prompt, the tools and
/// how much to think.
pub fn build_body(model: &Model, context: &LlmContext, max_tokens: u64, effort: Option<ThinkingLevel>) -> Value {
    let mut body = Map::new();
    body.insert("contents".into(), Value::Array(contents(model, context)));
    if let Some(system) = context.system_prompt.as_deref().filter(|system| !system.is_empty()) {
        body.insert("systemInstruction".into(), json!({"parts": [{"text": system}]}));
    }
    if !context.tools.is_empty() {
        body.insert("tools".into(), json!([{"functionDeclarations": declarations(&context.tools)}]));
    }
    let mut generation = Map::new();
    generation.insert("maxOutputTokens".into(), json!(max_tokens));
    if model.reasoning {
        let mut thinking = Map::new();
        thinking.insert("includeThoughts".into(), json!(true));
        if let Some(effort) = effort {
            let mapped = model.thinking_level_map.as_ref().and_then(|map| map.get(effort.as_str())).and_then(Value::as_str);
            thinking.insert("thinkingLevel".into(), json!(mapped.unwrap_or(effort.as_str())));
        }
        generation.insert("thinkingConfig".into(), Value::Object(thinking));
    }
    body.insert("generationConfig".into(), Value::Object(generation));
    Value::Object(body)
}

fn declarations(tools: &[ToolSpec]) -> Vec<Value> {
    tools.iter().map(|tool| json!({"name": tool.name, "description": tool.description, "parametersJsonSchema": tool.parameters})).collect()
}

fn same_model(assistant: &AssistantMessage, model: &Model) -> bool {
    assistant.provider == model.provider && assistant.api == model.api && assistant.model == model.id
}

fn inline(data: &ImageData, mime_type: &str) -> Value {
    match data.base64() {
        Some(data) => json!({"inlineData": {"mimeType": mime_type, "data": &*data}}),
        None => json!({"text": IMAGE_GONE}),
    }
}

/// The conversation as Gemini's `contents`: the person's turns and
/// Claktory's notes as "user", the model's as "model", a run of tool
/// results as one "user" turn of function responses.
fn contents(model: &Model, context: &LlmContext) -> Vec<Value> {
    let messages = transform_messages(&context.messages, model, None);
    let mut contents = Vec::new();
    // Tool calls whose ids are Gemini's own, sent back with them.
    let mut own: HashSet<String> = HashSet::new();
    let mut index = 0;
    while index < messages.len() {
        match &messages[index] {
            Message::User(user) => {
                let parts: Vec<Value> = match &user.content {
                    UserContent::Text(text) => vec![json!({"text": text})],
                    UserContent::Parts(parts) => parts
                        .iter()
                        .map(|part| match part {
                            UserPart::Text { text } => json!({"text": text}),
                            UserPart::Image { data, mime_type } => inline(data, mime_type),
                        })
                        .collect(),
                };
                if !parts.is_empty() {
                    contents.push(json!({"role": "user", "parts": parts}));
                }
            }
            Message::System(note) => contents.push(json!({"role": "user", "parts": [{"text": note.text}]})),
            Message::Assistant(assistant) => {
                let parts = model_parts(&assistant.content, same_model(assistant, model), &mut own);
                if !parts.is_empty() {
                    contents.push(json!({"role": "model", "parts": parts}));
                }
            }
            Message::ToolResult(_) => {
                let mut parts = Vec::new();
                while let Some(Message::ToolResult(result)) = messages.get(index) {
                    let text: Vec<&str> = result
                        .content
                        .iter()
                        .filter_map(|part| match part {
                            ToolResultPart::Text { text } => Some(text.as_str()),
                            ToolResultPart::Image { .. } => None,
                        })
                        .collect();
                    let images: Vec<Value> = result
                        .content
                        .iter()
                        .filter_map(|part| match part {
                            ToolResultPart::Image { data, mime_type, .. } => Some(inline(data, mime_type)),
                            ToolResultPart::Text { .. } => None,
                        })
                        .collect();
                    let mut text = text.join("\n");
                    if text.is_empty() && !images.is_empty() {
                        text = "(see attached image)".into();
                    }
                    let mut response = Map::new();
                    response.insert("name".into(), json!(result.tool_name));
                    if own.contains(&result.tool_call_id) {
                        response.insert("id".into(), json!(result.tool_call_id));
                    }
                    response.insert("response".into(), if result.is_error { json!({"error": text}) } else { json!({"output": text}) });
                    // An image that couldn't be read goes as its words, beside the result.
                    let (inline, words): (Vec<Value>, Vec<Value>) = images.into_iter().partition(|image| image.get("inlineData").is_some());
                    if !inline.is_empty() {
                        response.insert("parts".into(), Value::Array(inline));
                    }
                    parts.push(json!({"functionResponse": response}));
                    parts.extend(words);
                    index += 1;
                }
                contents.push(json!({"role": "user", "parts": parts}));
                continue;
            }
        }
        index += 1;
    }
    contents
}

/// The model's parts of one answer. Its own (`same`) go back as they came,
/// thoughts and signatures included; another model's arrive here as text
/// and tool calls, the first call with the stand-in signature.
fn model_parts(content: &[AssistantPart], same: bool, own: &mut HashSet<String>) -> Vec<Value> {
    let mut parts = Vec::new();
    let mut first_call = true;
    for part in content {
        match part {
            AssistantPart::Thinking { thinking, thinking_signature, .. } => {
                if !same || (thinking.is_empty() && thinking_signature.is_none()) {
                    continue;
                }
                let mut value = json!({"thought": true, "text": thinking});
                if let Some(signature) = thinking_signature {
                    value["thoughtSignature"] = json!(signature);
                }
                parts.push(value);
            }
            AssistantPart::Text { text, text_signature } => {
                let signature = text_signature.as_ref().filter(|_| same);
                if text.is_empty() && signature.is_none() {
                    continue;
                }
                let mut value = json!({"text": text});
                if let Some(signature) = signature {
                    value["thoughtSignature"] = json!(signature);
                }
                parts.push(value);
            }
            AssistantPart::ToolCall { id, name, arguments, thought_signature } => {
                let mut call = Map::new();
                call.insert("name".into(), json!(name));
                call.insert("args".into(), if arguments.is_object() { arguments.clone() } else { json!({}) });
                if same && !id.starts_with(OWN_ID) && !id.is_empty() {
                    call.insert("id".into(), json!(id));
                    own.insert(id.clone());
                }
                let mut value = json!({"functionCall": call});
                match thought_signature.as_ref().filter(|_| same) {
                    Some(signature) => value["thoughtSignature"] = json!(signature),
                    None if first_call => value["thoughtSignature"] = json!(STAND_IN_SIGNATURE),
                    None => {}
                }
                first_call = false;
                parts.push(value);
            }
        }
    }
    parts
}

async fn request(
    model: &Model,
    context: &LlmContext,
    options: &StreamOptions,
    max_tokens: u64,
    effort: Option<ThinkingLevel>,
    parser: &mut Parser,
    sink: &EventSink,
) -> Result<(), String> {
    let key = client_api_key(model, options, &[KEY_HEADER]).map_err(|error| error.to_string())?;
    let body = build_body(model, context, max_tokens, effort);
    let url = format!("{}/models/{}:streamGenerateContent?alt=sse", model.base_url.trim_end_matches('/'), model.id);
    let mut builder = client().post(url);
    let mut headers = vec![crate::providers::user_agent_header()];
    headers = crate::providers::merge_headers(&headers, &model_headers(model));
    headers = crate::providers::merge_headers(&headers, &options.headers);
    for (name, value) in headers {
        builder = builder.header(name, value);
    }
    if !crate::providers::has_header(&options.headers, KEY_HEADER) {
        builder = builder.header(KEY_HEADER, &key);
    }
    builder = builder.header("Content-Type", "application/json").header("Accept", "text/event-stream").body(body.to_string());
    let response = send_request(builder, options).await?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        crate::accounts::mark_retry_after(&mut parser.output, response.headers());
        let body = bounded_body(response).await;
        return Err(failed(status, &body, &key, &mut parser.output));
    }
    sink.push(StreamEvent::Start { partial: parser.output.clone() });
    let outcome = read_stream(response, options, &key, |event| parser.handle(&event, sink)).await;
    parser.end_block(sink);
    outcome?;
    check_cancelled(options)?;
    parser.finish()
}

/// A failed answer's body, at most `ERROR_BODY_MOST` bytes of it.
async fn bounded_body(mut response: reqwest::Response) -> String {
    let mut body = Vec::new();
    while let Ok(Some(chunk)) = response.chunk().await {
        let room = ERROR_BODY_MOST - body.len();
        body.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if body.len() >= ERROR_BODY_MOST {
            break;
        }
    }
    String::from_utf8_lossy(&body).into_owned()
}

/// What Google's error body says: its message, status and the reasons,
/// quotas and wait in its details.
#[derive(Debug, Default, PartialEq)]
pub struct Said {
    pub message: String,
    pub status: String,
    pub reasons: Vec<String>,
    pub quotas: Vec<String>,
    /// How long `RetryInfo` asks to wait, ms.
    pub retry_after: Option<u64>,
}

pub fn said(body: &str) -> Said {
    let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let error = if parsed.get("error").is_some() { &parsed["error"] } else { &parsed[0]["error"] };
    let details = error["details"].as_array().map(Vec::as_slice).unwrap_or_default();
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    Said {
        message: text(&error["message"]),
        status: text(&error["status"]),
        reasons: details.iter().filter_map(|detail| detail["reason"].as_str().map(str::to_owned)).collect(),
        quotas: details
            .iter()
            .flat_map(|detail| detail["violations"].as_array().into_iter().flatten())
            .filter_map(|violation| violation["quotaId"].as_str().map(str::to_owned))
            .collect(),
        retry_after: details.iter().find_map(|detail| detail["retryDelay"].as_str()).and_then(seconds_ms),
    }
}

/// "37s" or "1.5s" in ms.
fn seconds_ms(delay: &str) -> Option<u64> {
    let seconds: f64 = delay.trim().strip_suffix('s')?.parse().ok()?;
    (seconds.is_finite() && seconds >= 0.0).then(|| (seconds * 1000.0).round() as u64)
}

/// Whether Google turned the key itself away: not valid, expired or
/// revoked.
pub fn refused(status: u16, said: &Said) -> bool {
    let message = said.message.to_ascii_lowercase();
    status == 401
        || (matches!(status, 400 | 403)
            && (said.reasons.iter().any(|reason| reason.starts_with("API_KEY_"))
                || message.contains("api key not valid")
                || message.contains("api key expired")))
}

/// Whether the key's prepaid credit is used up.
pub fn out_of_credit(status: u16, said: &Said) -> bool {
    status == 429 && said.message.to_ascii_lowercase().contains("credits are depleted")
}

/// Whether a 429 is the key's quota for the day, which no short wait
/// changes, rather than its rate per minute.
fn daily_quota(said: &Said) -> bool {
    said.quotas.iter().any(|quota| quota.contains("PerDay"))
}

/// What a failed answer means, said as the error, with the response marked
/// as it needs: a key Google refused, credit used up, or how long to wait.
/// A rate limit is said without Google's word "quota", which would mark
/// it as one no wait changes.
fn failed(status: u16, body: &str, key: &str, output: &mut AssistantMessage) -> String {
    let said = said(body);
    if let Some(ms) = said.retry_after {
        output.extra.insert(crate::accounts::RETRY_AFTER.into(), json!(ms));
    }
    let message = if refused(status, &said) {
        crate::accounts::mark_refused(output, &crate::accounts::Refused::default());
        said.message.clone()
    } else if out_of_credit(status, &said) {
        crate::accounts::mark_out_of_credit(output);
        said.message.clone()
    } else if status == 429 && !daily_quota(&said) {
        "Gemini is limiting how often this key can send requests. Trying again shortly.".to_owned()
    } else if said.message.is_empty() {
        body.chars().filter(|c| !c.is_control()).take(400).collect()
    } else {
        said.message.clone()
    };
    without_key(&format!("{ERROR_PREFIX} ({status}): {}", message.trim()), key)
}

fn without_key(text: &str, key: &str) -> String {
    if key.trim().is_empty() { text.to_owned() } else { text.replace(key.trim(), "[key]") }
}

/// Reads Gemini's stream: each event one `GenerateContentResponse`, an
/// `error` in one raising it. An event or a whole answer past its limit
/// ends it.
async fn read_stream(
    response: reqwest::Response,
    options: &StreamOptions,
    key: &str,
    mut handle: impl FnMut(Value) -> Result<(), String>,
) -> Result<(), String> {
    let mut body = response.bytes_stream();
    let mut decoder = SseDecoder::new();
    let mut total = 0usize;
    let mut pending = 0usize;
    let dispatch = |messages: Vec<crate::sse::SseMessage>, handle: &mut dyn FnMut(Value) -> Result<(), String>| -> Result<(), String> {
        for message in messages {
            let event: Value = serde_json::from_str(&message.data).map_err(|error| format!("Gemini's answer couldn't be read: {error}"))?;
            if let Some(error) = event.get("error").filter(|error| !error.is_null()) {
                return Err(without_key(&stream_error(error).format(Some(ERROR_PREFIX)), key));
            }
            handle(event)?;
        }
        Ok(())
    };
    loop {
        let chunk = tokio::select! {
            chunk = body.next() => chunk,
            () = options.cancel.cancelled() => break,
        };
        let Some(chunk) = chunk else { break };
        let chunk = chunk.map_err(|error| transport_error(&error))?;
        total += chunk.len();
        pending += chunk.len();
        if total > STREAM_MOST {
            return Err(format!("Gemini's answer was longer than Claktory reads ({} MB).", STREAM_MOST / 1024 / 1024));
        }
        let messages = decoder.push(&chunk);
        if !messages.is_empty() {
            pending = 0;
        } else if pending > EVENT_MOST {
            return Err(format!("A part of Gemini's answer was longer than Claktory reads ({} MB).", EVENT_MOST / 1024 / 1024));
        }
        dispatch(messages, &mut handle)?;
    }
    dispatch(decoder.finish(), &mut handle)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Block {
    Text,
    Thinking,
}

/// Builds the answer from Gemini's events: text and thoughts as they
/// stream, each tool call whole.
pub struct Parser {
    pub output: AssistantMessage,
    open: Option<(usize, Block)>,
    cost: ModelCost,
}

impl Parser {
    pub fn new(output: AssistantMessage, model: &Model) -> Parser {
        Parser { output, open: None, cost: model.cost.clone() }
    }

    pub fn end_block(&mut self, sink: &EventSink) {
        let Some((index, _)) = self.open.take() else { return };
        let partial = self.output.clone();
        match &self.output.content[index] {
            AssistantPart::Text { text, .. } => sink.push(StreamEvent::TextEnd { content_index: index, content: text.clone(), partial }),
            AssistantPart::Thinking { thinking, .. } => {
                sink.push(StreamEvent::ThinkingEnd { content_index: index, content: thinking.clone(), partial })
            }
            AssistantPart::ToolCall { .. } => {}
        }
    }

    /// A streamed piece of text or thought: added to the open block of its
    /// kind, else to a new one. A part with a signature closes its block,
    /// so no two signed parts become one.
    fn text(&mut self, kind: Block, piece: &str, signature: Option<&str>, sink: &EventSink) {
        let signed = |part: &AssistantPart| match part {
            AssistantPart::Text { text_signature, .. } => text_signature.is_some(),
            AssistantPart::Thinking { thinking_signature, .. } => thinking_signature.is_some(),
            AssistantPart::ToolCall { .. } => true,
        };
        let continues = self.open.is_some_and(|(index, open)| open == kind && !signed(&self.output.content[index]));
        if !continues {
            self.end_block(sink);
            let index = self.output.content.len();
            self.output.content.push(match kind {
                Block::Text => AssistantPart::Text { text: String::new(), text_signature: None },
                Block::Thinking => AssistantPart::Thinking { thinking: String::new(), thinking_signature: None, redacted: None },
            });
            self.open = Some((index, kind));
            let partial = self.output.clone();
            sink.push(match kind {
                Block::Text => StreamEvent::TextStart { content_index: index, partial },
                Block::Thinking => StreamEvent::ThinkingStart { content_index: index, partial },
            });
        }
        let Some((index, _)) = self.open else { return };
        match &mut self.output.content[index] {
            AssistantPart::Text { text, text_signature } => {
                text.push_str(piece);
                if let Some(signature) = signature {
                    *text_signature = Some(signature.to_owned());
                }
            }
            AssistantPart::Thinking { thinking, thinking_signature, .. } => {
                thinking.push_str(piece);
                if let Some(signature) = signature {
                    *thinking_signature = Some(signature.to_owned());
                }
            }
            AssistantPart::ToolCall { .. } => {}
        }
        if !piece.is_empty() {
            let partial = self.output.clone();
            sink.push(match kind {
                Block::Text => StreamEvent::TextDelta { content_index: index, delta: piece.to_owned(), partial },
                Block::Thinking => StreamEvent::ThinkingDelta { content_index: index, delta: piece.to_owned(), partial },
            });
        }
    }

    fn call(&mut self, call: &Value, signature: Option<&str>, sink: &EventSink) {
        self.end_block(sink);
        let id = call["id"]
            .as_str()
            .filter(|id| !id.is_empty() && !id.starts_with(OWN_ID))
            .map_or_else(|| format!("{OWN_ID}{}", uuid::Uuid::new_v4().simple()), str::to_owned);
        let arguments = if call["args"].is_object() { call["args"].clone() } else { json!({}) };
        let delta = arguments.to_string();
        let index = self.output.content.len();
        self.output.content.push(AssistantPart::ToolCall {
            id,
            name: call["name"].as_str().unwrap_or_default().to_owned(),
            arguments,
            thought_signature: signature.map(str::to_owned),
        });
        sink.push(StreamEvent::ToolcallStart { content_index: index, partial: self.output.clone() });
        crate::providers::toolcall_delta(&self.output, sink, index, &delta);
        let tool_call = self.output.content[index].clone();
        sink.push(StreamEvent::ToolcallEnd { content_index: index, tool_call, partial: self.output.clone() });
    }

    pub fn handle(&mut self, event: &Value, sink: &EventSink) -> Result<(), String> {
        crate::providers::set_response_id(&mut self.output, event["responseId"].as_str());
        if let Some(reason) = event["promptFeedback"]["blockReason"].as_str().filter(|reason| !reason.is_empty()) {
            return Err(format!("Gemini wouldn't answer this conversation: it was blocked ({reason})."));
        }
        let candidate = &event["candidates"][0];
        for part in candidate["content"]["parts"].as_array().into_iter().flatten() {
            let signature = part["thoughtSignature"].as_str().filter(|signature| !signature.is_empty());
            if let Some(text) = part["text"].as_str() {
                let kind = if part["thought"].as_bool() == Some(true) { Block::Thinking } else { Block::Text };
                self.text(kind, text, signature, sink);
            } else if part["functionCall"].is_object() {
                self.call(&part["functionCall"], signature, sink);
            }
        }
        if event["usageMetadata"].is_object() {
            self.usage(&event["usageMetadata"]);
        }
        if let Some(reason) = candidate["finishReason"].as_str().filter(|reason| !reason.is_empty()) {
            crate::providers::set_stop_reason(&mut self.output, Some(reason), Ok(stop_reason(reason)), false)?;
        }
        Ok(())
    }

    /// Gemini counts the cached part within the prompt, and thoughts apart
    /// from the answer; both are billed as output.
    fn usage(&mut self, metadata: &Value) {
        let usage = &mut self.output.usage;
        let prompt = count(&metadata["promptTokenCount"]) + count(&metadata["toolUsePromptTokenCount"]);
        let cached = count(&metadata["cachedContentTokenCount"]);
        let thoughts = count(&metadata["thoughtsTokenCount"]);
        usage.cache_read = cached;
        usage.input = prompt.saturating_sub(cached);
        usage.output = count(&metadata["candidatesTokenCount"]) + thoughts;
        usage.reasoning = Some(thoughts);
        usage.total_tokens = match count(&metadata["totalTokenCount"]) {
            0 => usage.input + usage.output + usage.cache_read,
            total => total,
        };
        calculate_cost(&self.cost, usage);
    }

    pub fn finish(&mut self) -> Result<(), String> {
        let calls = self.output.content.iter().any(|part| matches!(part, AssistantPart::ToolCall { .. }));
        match self.output.stop_reason {
            StopReason::Pending => Err("Gemini's answer ended without saying why it stopped.".to_owned()),
            StopReason::Stop if calls => {
                self.output.stop_reason = StopReason::ToolUse;
                Ok(())
            }
            StopReason::Error | StopReason::Aborted => {
                Err(self.output.error_message.clone().unwrap_or_else(|| "Gemini stopped without an answer.".to_owned()))
            }
            _ => Ok(()),
        }
    }
}

/// Gemini's finish reasons: an answer that ended, one cut at its length,
/// or one Google stopped (for safety, a malformed call…), an error naming
/// the reason.
fn stop_reason(reason: &str) -> (StopReason, Option<String>) {
    match reason {
        "STOP" => (StopReason::Stop, None),
        "MAX_TOKENS" | "CONTINUATION" => (StopReason::Length, None),
        "MALFORMED_FUNCTION_CALL" => {
            (StopReason::Error, Some("Gemini wrote a tool call it couldn't finish (MALFORMED_FUNCTION_CALL).".into()))
        }
        other => (StopReason::Error, Some(format!("Gemini stopped its answer: {other}."))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_goes_over_https_or_only_to_this_computer() {
        for url in [
            "https://generativelanguage.googleapis.com/v1beta",
            "https://proxy.example.com/v1beta",
            "http://127.0.0.1:7600",
            "http://[::1]:80/v1beta",
        ] {
            assert!(allowed(url), "{url}");
        }
        for url in [
            "http://generativelanguage.googleapis.com/v1beta",
            "http://192.168.1.4:8080",
            "http://localhost:7600",
            "http://127.0.0.1.example.com",
            "https://user:pass@generativelanguage.googleapis.com",
            "ftp://127.0.0.1",
            "generativelanguage.googleapis.com",
        ] {
            assert!(!allowed(url), "{url}");
        }
    }
}
