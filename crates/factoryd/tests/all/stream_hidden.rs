//! A vault value a model writes is hidden while its reply streams, not
//! only once it's done: in each piece of its text, thinking and tool
//! call's arguments the app is sent, even when the value comes split
//! across pieces.

use std::sync::Arc;

use factory_agent::auth::AuthInteraction;
use factory_agent::stream::event_stream;
use factory_agent::{AssistantMessage, AssistantPart, Error, Model, StopReason, StreamEvent, StreamFn, Usage};
use factory_protocol::v1::{self, client_message, entry::Kind, server_message::Body};
use factoryd::models::Models;
use futures_util::future::BoxFuture;

use crate::common::{Client, Scripted, View, apply_request, create_agent, send_message, start_with_models, temp_dir};
use crate::pipes::{idle, select};

/// The value, too strong to guess, and the three pieces it streams in.
const VALUE: &str = "Rz5Kq8WmT2xLp7VbN4cHs9Dj";
const PIECES: [&str; 3] = ["Rz5Kq8Wm", "T2xLp7Vb", "N4cHs9Dj"];

/// The scripted model, which answers "tell the key" by writing the value in
/// its thinking, its text and a tool call's arguments, each in three pieces.
struct Telling(Scripted);

impl Models for Telling {
    fn list(&self) -> BoxFuture<'_, Vec<v1::Model>> {
        self.0.list()
    }

    fn providers(&self) -> BoxFuture<'_, Vec<v1::Provider>> {
        self.0.providers()
    }

    fn resolve(&self, id: &str) -> Option<Model> {
        self.0.resolve(id)
    }

    fn stream(&self) -> StreamFn {
        let scripted = self.0.stream();
        Arc::new(move |model, context, options| {
            if !format!("{:?}", context.messages.last()).contains("tell the key") {
                return scripted(model, context, options);
            }
            let mut partial = AssistantMessage {
                content: Vec::new(),
                api: model.api.clone(),
                provider: model.provider.clone(),
                model: model.id.clone(),
                usage: Usage { input: 1_000, output: 200, ..Usage::default() },
                stop_reason: StopReason::ToolUse,
                error_message: None,
                timestamp: 1,
                extra: Default::default(),
            };
            let (sink, stream) = event_stream();
            sink.push(StreamEvent::Start { partial: partial.clone() });
            let texts = [
                ["I'll say ", PIECES[0], &format!("{}{}", PIECES[1], PIECES[2])].map(str::to_owned),
                [format!("The key is {}", PIECES[0]), PIECES[1].to_owned(), format!("{}.", PIECES[2])],
            ];
            for (index, pieces) in texts.iter().enumerate() {
                let thinking = index == 0;
                partial.content.push(match thinking {
                    true => AssistantPart::Thinking { thinking: String::new(), thinking_signature: None, redacted: None },
                    false => AssistantPart::Text { text: String::new(), text_signature: None },
                });
                sink.push(match thinking {
                    true => StreamEvent::ThinkingStart { content_index: index, partial: partial.clone() },
                    false => StreamEvent::TextStart { content_index: index, partial: partial.clone() },
                });
                for piece in pieces {
                    match &mut partial.content[index] {
                        AssistantPart::Thinking { thinking: text, .. } | AssistantPart::Text { text, .. } => text.push_str(piece),
                        AssistantPart::ToolCall { .. } => {}
                    }
                    let delta = piece.clone();
                    sink.push(match thinking {
                        true => StreamEvent::ThinkingDelta { content_index: index, delta, partial: partial.clone() },
                        false => StreamEvent::TextDelta { content_index: index, delta, partial: partial.clone() },
                    });
                }
                let content = pieces.concat();
                sink.push(match thinking {
                    true => StreamEvent::ThinkingEnd { content_index: index, content, partial: partial.clone() },
                    false => StreamEvent::TextEnd { content_index: index, content, partial: partial.clone() },
                });
            }
            let call = |arguments| AssistantPart::ToolCall { id: "call-1".into(), name: "no_such_tool".into(), arguments, thought_signature: None };
            partial.content.push(call(serde_json::json!({})));
            sink.push(StreamEvent::ToolcallStart { content_index: 2, partial: partial.clone() });
            for delta in [format!("{{\"key\": \"{}", PIECES[0]), PIECES[1].to_owned(), format!("{}\"}}", PIECES[2])] {
                sink.push(StreamEvent::ToolcallDelta { content_index: 2, delta, partial: partial.clone() });
            }
            partial.content[2] = call(serde_json::json!({"key": VALUE}));
            sink.push(StreamEvent::ToolcallEnd { content_index: 2, tool_call: partial.content[2].clone(), partial: partial.clone() });
            sink.push(StreamEvent::Done { reason: StopReason::ToolUse, message: partial });
            Ok(stream)
        })
    }

    fn login<'a>(
        &'a self,
        provider: &'a str,
        method: &'a str,
        interaction: &'a dyn AuthInteraction,
        add: bool,
    ) -> BoxFuture<'a, Result<(), Error>> {
        self.0.login(provider, method, interaction, add)
    }

    fn logout<'a>(&'a self, provider: &'a str, account: &'a str) -> BoxFuture<'a, Result<(), Error>> {
        self.0.logout(provider, account)
    }
}

/// Nothing the app is sent holds the value or a piece of it, while the
/// reply streams or after; what shows has the label in its place.
#[tokio::test]
async fn a_value_streamed_in_pieces_never_reaches_the_app() {
    let dir = temp_dir();
    let (addr, _factory) = start_with_models(&dir, Arc::new(Telling(Scripted::signed_in()))).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_agent("", "Ana", "")).await;
    let secret = v1::CreateSecret {
        name: "Deploy".into(),
        entries: vec![v1::SecretEntry { variable: "DEPLOY_KEY".into(), value: VALUE.into(), file: false }],
        ..Default::default()
    };
    assert!(!matches!(apply_request(&mut client, &mut view, client_message::Body::CreateSecret(secret)).await, Body::Error(_)));
    apply_request(&mut client, &mut view, select("ana")).await;

    let mut sent = Vec::new();
    let before = view.entries.len();
    let reply = client.request(send_message("ana", "tell the key")).await;
    for message in reply.events {
        sent.push(format!("{:?}", message.body));
        view.take(message);
    }
    let answered = |view: &View| {
        view.entries[before..].iter().any(|entry| matches!(&entry.kind, Some(Kind::Assistant(text)) if text.text.starts_with("done: ")))
    };
    while !(answered(&view) && idle(&view, "ana")) {
        let message = client.receive().await;
        sent.push(format!("{:?}", message.body));
        view.take(message);
    }

    let leaked: Vec<&String> = sent.iter().filter(|body| PIECES.iter().any(|piece| body.contains(piece))).collect();
    assert!(leaked.is_empty(), "the app was sent the value, or a piece of it: {leaked:#?}");
    let deltas = sent.iter().filter(|body| body.starts_with("Some(Delta(")).count();
    assert!(deltas >= 2, "the reply streamed, so this proves something: {sent:#?}");
    let shown = |kind: fn(&Kind) -> Option<&str>| {
        view.entries[before..].iter().filter_map(|entry| entry.kind.as_ref().and_then(kind)).collect::<Vec<_>>().join("\n")
    };
    let thinking = shown(|kind| match kind {
        Kind::Thinking(thinking) => Some(&thinking.text),
        _ => None,
    });
    let text = shown(|kind| match kind {
        Kind::Assistant(text) => Some(&text.text),
        _ => None,
    });
    let input = shown(|kind| match kind {
        Kind::ToolCall(call) => Some(&call.input),
        _ => None,
    });
    assert!(thinking.starts_with("I'll say [secret"), "{thinking}");
    assert!(text.starts_with("The key is [secret"), "{text}");
    assert!(input.contains("[secret"), "{input}");
}
