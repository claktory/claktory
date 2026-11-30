use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::clock::now_ms;
use crate::compaction::{COMPACTION_PROMPT, Reason, extract_summary, latest_context_tokens, summary_message};
use crate::errors::Error;
use crate::guard::{ResponsePolicy, guard_responses, lasting_outage, recoverable_response};
use crate::reasoning::{coalesce_history, coalesce_reasoning};
use crate::schema::validate_tool_arguments;
use crate::secrets::Secrets;
use crate::stream::{BoxFuture, CacheTtl, LlmContext, StreamFn, StreamOptions, ThinkingLevel};
use crate::tools::Tool;
use crate::types::{
    AgentEvent, AssistantMessage, AssistantPart, Event, EventSource, Message, Model, StopReason, StreamEvent, ToolResult,
    ToolResultMessage, ToolResultPart, Usage, UserContent, UserMessage,
};

/// Refused turns retried on the fallback model in one run, at most: past
/// it the refusal stands, so a conversation whose content keeps tripping
/// the classifiers doesn't pay for two models every turn.
const MAX_REFUSAL_RETRIES: u32 = 2;

pub struct Block {
    pub reason: Option<String>,
    pub terminate: bool,
    /// The refused call's result's details, for whoever shows it; null for none.
    pub details: Value,
}

pub type BeforeToolCall = Arc<dyn Fn(String, Value) -> BoxFuture<Option<Block>> + Send + Sync>;
/// What a change to a watched file (`watch_file_with`) says to the agent:
/// given the file's text before a tool call and after it (None while it
/// can't be read), a note added to that call's result, or None.
pub type FileCheck = Arc<dyn Fn(Option<&str>, Option<&str>) -> Option<String> + Send + Sync>;
pub type Listener = Arc<dyn Fn(AgentEvent) -> BoxFuture<Result<(), Error>> + Send + Sync>;
pub type TransformContext = Arc<dyn Fn(Vec<Message>) -> Result<Vec<Message>, String> + Send + Sync>;
pub type ShouldStop = Arc<dyn Fn(&AssistantMessage) -> bool + Send + Sync>;
/// What arrived while the agent worked, taken between steps so its next
/// model call has it: messages (the person's, or events), and changes to its
/// own settings.
pub type Inbox = Arc<dyn Fn() -> BoxFuture<Arrived> + Send + Sync>;

#[derive(Default)]
pub struct Arrived {
    pub messages: Vec<UserMessage>,
    pub settings: Settings,
}

/// The agent's settings for its next model call; what's None stays as it is.
#[derive(Default)]
pub struct Settings {
    pub system_prompt: Option<String>,
    pub model: Option<Model>,
    pub thinking_level: Option<ThinkingLevel>,
    pub tools: Option<Vec<Tool>>,
}

/// Waits out a time when none of the provider's accounts can take a request
/// (`accounts::none_left`): until the time given (ms since 1970) or, when
/// None, until the person changes something; the text says why. It may end
/// early, when something changed, and the request goes again. False when the
/// agent shouldn't wait: the request fails as it is.
pub type WaitOut = Arc<dyn Fn(Option<u64>, String) -> BoxFuture<bool> + Send + Sync>;

/// How an agent waits for the network when its model calls keep failing to
/// connect, after the quick retries; the text is the error. Ok
/// once it should ask again; Err to let the failure stand, with what to say
/// in place of the error when there's something better.
pub type WaitNetwork = Arc<dyn Fn(String) -> BoxFuture<Result<(), Option<String>>> + Send + Sync>;

/// How an agent waits out its provider when its answers keep failing in a
/// way that passes (an overload, a 5xx, a rate limit that isn't the
/// account's usage, an answer cut short), after the quick retries:
/// as `WaitNetwork`, the text being the error, with how long the provider
/// asked to wait at least (its Retry-After, ms) when it said.
pub type WaitProvider = Arc<dyn Fn(String, Option<u64>) -> BoxFuture<Result<(), Option<String>>> + Send + Sync>;

/// The longest a provider's Retry-After holds a quick retry back: the
/// longest wait for a provider.
const RETRY_AFTER_MOST_MS: u64 = 15 * 60 * 1000;

/// Whether a failed response is the connection rather than the provider's
/// answer: no network, a dropped connection, a request that timed out.
fn connection_lost(error: &str) -> bool {
    static LOST: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)^connection error\.?$|^request timed out\.?$|connection (reset|closed|refused|error)|ECONNRESET|ECONNREFUSED|ETIMEDOUT|ENETUNREACH|network is unreachable|fetch failed|error sending request|dns error|websocket (error|closed)")
            .unwrap_or_else(|_| unreachable!())
    });
    LOST.is_match(error.trim())
}

/// The failure of an answer whose stream ended without one.
const STREAM_CUT: &str = "The model's answer stream ended without a terminal response";

/// What a new context starts with: its system prompt and tools.
pub struct NewContext {
    pub system_prompt: String,
    pub tools: Vec<Tool>,
}

/// Called right after the context is compacted; what it returns replaces the
/// system prompt and tools for the rest of the run.
pub type AfterCompaction = Arc<dyn Fn() -> std::pin::Pin<Box<dyn Future<Output = Option<NewContext>> + Send>> + Send + Sync>;

fn is_transient(message: &Message) -> bool {
    matches!(message, Message::User(UserMessage { event: Some(event), .. }) if event.transient)
}

#[allow(non_snake_case)]
pub fn TRUNCATED_TOOL_CALL(name: &str) -> String {
    format!(
        "Tool call \"{name}\" was not executed: the response hit the output token limit, so its arguments may be truncated. Re-issue the tool call with complete arguments."
    )
}

/// A tool call in a reply with a line that starts one of Claktory's tags
/// (G7): the model wrote an event or a person's message itself, and what it
/// does next may rest on it, so none of that reply's calls run.
pub const FORGED_TAG_CALL: &str = "Not run: your reply has a line that starts a Claktory tag, as an event or a person's message does. You wrote it yourself, and no such event or message came.";

/// A tool call in a reply its provider stopped where it began one of
/// Claktory's tags: calls written before the cut are whole, as measured,
/// but that's the provider's behaviour, not a promise, and a call cut in
/// its arguments must never run.
pub const FORGED_TAG_CUT_CALL: &str =
    "Not run: your reply was cut where it began a Claktory tag, so this call may be cut too. Call it again if you still need it.";

/// The note after a reply its provider stopped where it began one of
/// Claktory's tags (`text::FORGED_TAG_STOPS`).
pub const FORGED_TAG_CUT: &str = "Your reply was cut where it began a Claktory tag; events come only from Claktory.";

/// The note after a reply with a line that starts one of Claktory's tags
/// and no tool calls to answer instead.
pub const FORGED_TAG_LINE: &str =
    "Your reply has a line that starts a Claktory tag, as an event or a person's message does; events come only from Claktory, never from your own reply.";

/// The mark (`extra`) on a reply whose text had a line that starts one of
/// Claktory's tags before it was defused.
pub const FORGED_TAG: &str = "forgedTag";

fn assistant(message: AssistantMessage) -> Message {
    Message::Assistant(message)
}

/// A reply as it's kept (G7): marked `FORGED_TAG` when a line of its text
/// starts one of Claktory's tags, and every such tag in its text defused
/// (`text::defuse_tags`), so neither the model reading it back nor anyone
/// reading the conversation takes it for a real event. Only its own text:
/// thinking and tool calls' arguments (files and commands that hold these
/// tags on purpose) stay as they are. Done once, as the reply ends, before
/// it's kept or sent back to the model.
fn keep_own(message: &mut AssistantMessage) {
    let mut forged = false;
    for part in &mut message.content {
        if let AssistantPart::Text { text, .. } = part {
            forged |= crate::text::starts_a_tag_line(text);
            if let std::borrow::Cow::Owned(defused) = crate::text::defuse_tags(text) {
                *text = defused;
            }
        }
    }
    if forged {
        message.extra.insert(FORGED_TAG.into(), Value::Bool(true));
    }
}

/// Why a reply's tool calls are answered without running.
#[derive(Clone, Copy, PartialEq)]
enum Unrun {
    /// Cut at the output token limit: their arguments may be cut too.
    Truncated,
    /// The reply has a line that starts one of Claktory's tags.
    Forged,
    /// Its provider stopped it where it began one of Claktory's tags.
    Cut,
}

impl Unrun {
    fn of(message: &AssistantMessage) -> Option<Unrun> {
        if message.stop_reason == StopReason::Length {
            Some(Unrun::Truncated)
        } else if message.extra.contains_key(FORGED_TAG) {
            Some(Unrun::Forged)
        } else if stopped_at_tag(message) {
            Some(Unrun::Cut)
        } else {
            None
        }
    }

    fn result(self, name: &str) -> String {
        match self {
            Unrun::Truncated => TRUNCATED_TOOL_CALL(name),
            Unrun::Forged => FORGED_TAG_CALL.into(),
            Unrun::Cut => FORGED_TAG_CUT_CALL.into(),
        }
    }
}

/// Whether the reply's provider stopped it at one of `text::FORGED_TAG_STOPS`.
fn stopped_at_tag(message: &AssistantMessage) -> bool {
    message.extra.get("rawStopReason").and_then(Value::as_str) == Some("stop_sequence")
}

/// The note a reply's ending leaves (G7): cut where it began one of
/// Claktory's tags, or holding a line that starts one with no tool calls
/// whose results say so instead.
fn forged_tag_note(message: &AssistantMessage, called: bool) -> Option<&'static str> {
    if stopped_at_tag(message) {
        Some(FORGED_TAG_CUT)
    } else if message.extra.contains_key(FORGED_TAG) && !called {
        Some(FORGED_TAG_LINE)
    } else {
        None
    }
}

/// The event telling the agent a fallback model answered a refused step:
/// transient, since it describes this context's turn only.
fn fallback_note(text: String) -> UserMessage {
    host_note(text, "Another model answered a step this agent's model declined.")
}

/// A note from Claktory about this context's turn only (transient).
fn host_note(text: String, summary: &str) -> UserMessage {
    UserMessage {
        content: UserContent::Text(text),
        timestamp: now_ms(),
        event: Some(Event {
            source: EventSource::Host,
            from: "Claktory".into(),
            id: String::new(),
            summary: summary.into(),
            transient: true,
            pipe_seqs: Vec::new(),
            provenance: None,
        }),
        sent_from: None,
        client_id: String::new(),
        attachments: Vec::new(),
        voice: None,
        checklist_item: None,
    }
}

pub struct AgentOptions {
    pub system_prompt: String,
    pub model: Model,
    pub thinking_level: ThinkingLevel,
    pub tools: Vec<Tool>,
    pub messages: Vec<Message>,
    pub stream: StreamFn,
    pub session_id: Option<String>,
    pub transform_context: Option<TransformContext>,
    pub should_stop_after_turn: Option<ShouldStop>,
    pub before_tool_call: Option<BeforeToolCall>,
    /// Compact the context before a model call once the latest response reports at least this many context tokens.
    pub compact_at: Option<u64>,
    /// Checked after every step; what it returns joins the run.
    pub inbox: Option<Inbox>,
    pub after_compaction: Option<AfterCompaction>,
    /// Secrets for bash's commands, and what hides their values: every
    /// tool result, streamed or final, goes through its redaction.
    pub secrets: Option<Secrets>,
    /// The model a step `model` refused is retried on, once per refused
    /// turn (at most `MAX_REFUSAL_RETRIES` a run), the next turn back on
    /// `model`; None lets the refusal end the run.
    pub fallback_model: Option<Model>,
}

pub struct AgentState {
    pub system_prompt: String,
    pub model: Model,
    pub thinking_level: ThinkingLevel,
    pub tools: Vec<Tool>,
    pub messages: Vec<Message>,
    pub compact_at: Option<u64>,
    pub error_message: Option<String>,
    /// How long the provider is asked to keep the prompt cache.
    pub cache_ttl: CacheTtl,
}

/// Dropping a run, finished or not, releases the agent and cancels whatever the run was waiting on.
struct ActiveRun(AbortHandle);

impl Drop for ActiveRun {
    fn drop(&mut self) {
        if let Some(token) = self.0.0.lock().take() {
            token.cancel();
        }
    }
}

#[derive(Clone, Default)]
pub struct AbortHandle(Arc<Mutex<Option<CancellationToken>>>);

impl AbortHandle {
    pub fn abort(&self) {
        if let Some(token) = self.0.lock().as_ref() {
            token.cancel();
        }
    }
}

/// Moves the tool call in progress to the background, for a tool that can
/// (bash: its command runs on as a background task, as at its timeout), so
/// the agent's next step comes sooner. Other tools ignore it.
#[derive(Clone, Default)]
pub struct DetachHandle(Arc<Mutex<Option<CancellationToken>>>);

impl DetachHandle {
    pub fn detach(&self) {
        if let Some(token) = self.0.lock().as_ref() {
            token.cancel();
        }
    }

    /// A handle to the tool call in progress only: detaching it later does
    /// nothing once that call has ended.
    pub fn this_call(&self) -> DetachHandle {
        DetachHandle(Arc::new(Mutex::new(self.0.lock().clone())))
    }
}

/// Stateful wrapper around the loop: owns the transcript, emits lifecycle events, runs tools one at a time.
pub struct Agent {
    pub state: AgentState,
    stream: StreamFn,
    session_id: Option<String>,
    transform_context: Option<TransformContext>,
    should_stop_after_turn: Option<ShouldStop>,
    before_tool_call: Option<BeforeToolCall>,
    inbox: Option<Inbox>,
    after_compaction: Option<AfterCompaction>,
    secrets: Option<Secrets>,
    wait_out: Option<WaitOut>,
    wait_network: Option<WaitNetwork>,
    wait_provider: Option<WaitProvider>,
    watched: Vec<(PathBuf, FileCheck)>,
    listeners: Vec<Listener>,
    active: AbortHandle,
    detaching: DetachHandle,
    policy: ResponsePolicy,
    /// See `AgentOptions::fallback_model`.
    fallback_model: Option<Model>,
    /// Refused turns retried on the fallback this run.
    refusals_retried: u32,
    /// A note for the agent after a fallback answered, appended once the
    /// turn's tool results are in (never between a tool call and its
    /// result).
    pending_fallback_note: Option<String>,
}

enum Prepared {
    Immediate(ToolResult),
    Ready(usize, Value),
}

struct Finalized {
    id: String,
    name: String,
    result: ToolResult,
    is_error: bool,
    /// When the call began, in ms since 1970.
    started: u64,
}

type Call = (String, String, Value);

impl Agent {
    /// Responses that stall or carry malformed tool JSON end as recoverable errors, which the loop retries.
    pub fn new(options: AgentOptions) -> Agent {
        let policy = ResponsePolicy::default();
        Agent {
            state: AgentState {
                system_prompt: options.system_prompt,
                model: options.model,
                thinking_level: options.thinking_level,
                tools: options.tools,
                messages: coalesce_history(options.messages),
                compact_at: options.compact_at,
                error_message: None,
                cache_ttl: CacheTtl::default(),
            },
            stream: coalesce_reasoning(guard_responses(options.stream, policy.clone())),
            session_id: options.session_id,
            transform_context: options.transform_context,
            should_stop_after_turn: options.should_stop_after_turn,
            before_tool_call: options.before_tool_call,
            inbox: options.inbox,
            after_compaction: options.after_compaction,
            secrets: options.secrets,
            wait_out: None,
            wait_network: None,
            wait_provider: None,
            watched: Vec::new(),
            listeners: Vec::new(),
            active: AbortHandle::default(),
            detaching: DetachHandle::default(),
            policy,
            fallback_model: options.fallback_model,
            refusals_retried: 0,
            pending_fallback_note: None,
        }
    }

    pub fn subscribe(&mut self, listener: Listener) {
        self.listeners.push(listener);
    }

    /// Lets the agent wait out its accounts' usage limits instead of failing.
    pub fn wait_out_with(&mut self, wait: WaitOut) {
        self.wait_out = Some(wait);
    }

    /// Lets the agent wait for the network when it can't connect, instead
    /// of failing after the quick retries.
    pub fn wait_network_with(&mut self, wait: WaitNetwork) {
        self.wait_network = Some(wait);
    }

    /// Lets the agent wait out its provider's passing failures, instead of
    /// failing after the quick retries.
    pub fn wait_provider_with(&mut self, wait: WaitProvider) {
        self.wait_provider = Some(wait);
    }

    /// Reads `path` around every tool call the agent makes: when a call
    /// changed it, by any tool, `check` may add a note to its result.
    pub fn watch_file_with(&mut self, path: PathBuf, check: FileCheck) {
        self.watched.push((path, check));
    }

    pub fn abort_handle(&self) -> AbortHandle {
        self.active.clone()
    }

    pub fn abort(&self) {
        self.active.abort();
    }

    pub fn detach_handle(&self) -> DetachHandle {
        self.detaching.clone()
    }

    pub fn is_streaming(&self) -> bool {
        self.active.0.lock().is_some()
    }

    pub fn reset(&mut self) {
        drop(ActiveRun(self.active.clone()));
        self.state.messages.clear();
        self.state.error_message = None;
    }

    pub async fn prompt(&mut self, text: &str) -> Result<(), Error> {
        self.prompt_messages(vec![UserMessage::text(text, now_ms())]).await
    }

    /// Runs on several prompts at once, such as messages and events that
    /// queued up while the agent was busy. Each stays its own message.
    pub async fn prompt_messages(&mut self, prompts: Vec<UserMessage>) -> Result<(), Error> {
        let mut messages = Vec::with_capacity(prompts.len());
        for prompt in prompts {
            messages.push(Message::User(prompt));
        }
        self.run(messages).await
    }

    /// Continue from the current transcript. The last message must be a user or tool-result message.
    pub async fn continue_run(&mut self) -> Result<(), Error> {
        match self.state.messages.last() {
            None => return Err(Error::Other("No messages to continue from".into())),
            Some(Message::Assistant(_)) => return Err(Error::Other("Cannot continue from message role: assistant".into())),
            Some(_) => {}
        }
        self.run(Vec::new()).await
    }

    async fn run(&mut self, prompts: Vec<Message>) -> Result<(), Error> {
        if self.active.0.lock().is_some() {
            return Err(Error::Other("Agent is already processing.".into()));
        }
        let token = CancellationToken::new();
        *self.active.0.lock() = Some(token.clone());
        let _active = ActiveRun(self.active.clone());
        self.state.error_message = None;
        self.refusals_retried = 0;
        self.pending_fallback_note = None;
        let outcome = self.run_loop(prompts, &token).await;
        if let Err(error) = outcome {
            self.handle_run_failure(error, token.is_cancelled()).await?;
        }
        Ok(())
    }

    /// A listener's error unwinds the run, as a throwing listener unwinds Pi's loop.
    async fn emit(&mut self, event: AgentEvent) -> Result<(), Error> {
        match &event {
            AgentEvent::MessageEnd { message } => self.state.messages.push(message.clone()),
            AgentEvent::Compacted { messages, .. } => self.state.messages.clone_from(messages),
            AgentEvent::TurnEnd { message: Message::Assistant(assistant), .. } => {
                if let Some(error) = assistant.error_message.as_deref().filter(|error| !error.is_empty()) {
                    self.state.error_message = Some(error.to_owned());
                }
            }
            _ => {}
        }
        // The last listener gets the event itself: a streamed piece carries
        // the whole message so far, twice.
        if let Some((last, others)) = self.listeners.split_last() {
            for listener in others {
                listener(event.clone()).await?;
            }
            last(event).await?;
        }
        Ok(())
    }

    async fn emit_message(&mut self, message: Message) -> Result<(), Error> {
        self.emit(AgentEvent::MessageStart { message: message.clone() }).await?;
        self.emit(AgentEvent::MessageEnd { message }).await
    }

    async fn handle_run_failure(&mut self, error: Error, aborted: bool) -> Result<(), Error> {
        let failure = AssistantMessage {
            content: vec![AssistantPart::Text { text: String::new(), text_signature: None }],
            api: self.state.model.api.clone(),
            provider: self.state.model.provider.clone(),
            model: self.state.model.id.clone(),
            usage: Usage::empty(),
            stop_reason: if aborted { StopReason::Aborted } else { StopReason::Error },
            error_message: Some(error.to_string()),
            timestamp: now_ms(),
            extra: Default::default(),
        };
        let message = assistant(failure);
        self.emit_message(message.clone()).await?;
        self.emit(AgentEvent::TurnEnd { message: message.clone(), tool_results: Vec::new() }).await?;
        self.emit(AgentEvent::AgentEnd { messages: vec![message] }).await
    }

    async fn run_loop(&mut self, prompts: Vec<Message>, token: &CancellationToken) -> Result<(), Error> {
        let mut context: Vec<Message> = self.state.messages.clone();
        let mut produced: Vec<Message> = Vec::new();
        self.emit(AgentEvent::AgentStart).await?;
        self.emit(AgentEvent::TurnStart).await?;
        // Prompts at the end of the context the model hasn't answered yet.
        let mut fresh = prompts.len();
        for prompt in prompts {
            context.push(prompt.clone());
            produced.push(prompt.clone());
            self.emit_message(prompt).await?;
        }
        let mut first_turn = true;
        // The last step called tools: the model is in the middle of something.
        let mut mid_task = false;
        loop {
            if !first_turn {
                self.emit(AgentEvent::TurnStart).await?;
            }
            self.compact_if_needed(&mut context, fresh, mid_task, token).await?;
            first_turn = false;
            // The tools run with what the model wrote; everything else,
            // the context included, keeps the reply with values hidden.
            let reply = self.respond(&mut context, &mut produced, token).await?;
            let message = self.hidden_reply(reply.clone());
            produced.push(assistant(message.clone()));
            if matches!(message.stop_reason, StopReason::Error | StopReason::Aborted) {
                self.emit(AgentEvent::TurnEnd { message: assistant(message.clone()), tool_results: Vec::new() }).await?;
                self.emit(AgentEvent::AgentEnd { messages: produced }).await?;
                return Ok(());
            }
            let calls: Vec<Call> = reply
                .content
                .iter()
                .filter_map(|part| match part {
                    AssistantPart::ToolCall { id, name, arguments, .. } => Some((id.clone(), name.clone(), arguments.clone())),
                    _ => None,
                })
                .collect();
            let mut tool_results: Vec<Message> = Vec::new();
            let mut terminate = false;
            if !calls.is_empty() {
                // A "length" stop means every call may carry truncated
                // arguments, and a forged tag that what they do may rest on
                // it: fail them all instead of executing them.
                let (results, stop) = self.run_tool_calls(&calls, token, Unrun::of(&reply)).await?;
                for result in results {
                    context.push(result.clone());
                    produced.push(result.clone());
                    tool_results.push(result);
                }
                terminate = stop;
            }
            if let Some(note) = self.pending_fallback_note.take() {
                let note = Message::User(fallback_note(note));
                context.push(note.clone());
                produced.push(note.clone());
                self.emit_message(note).await?;
            }
            // A note, not a prompt: it ends nothing and starts nothing, so
            // a reply stopped at a tag ends the turn as any reply would.
            if let Some(note) = forged_tag_note(&message, !calls.is_empty()) {
                let note = Message::User(host_note(note.into(), "A reply began a Claktory tag of its own."));
                context.push(note.clone());
                produced.push(note.clone());
                self.emit_message(note).await?;
            }
            self.emit(AgentEvent::TurnEnd { message: assistant(message.clone()), tool_results }).await?;
            if terminate || self.should_stop_after_turn.as_ref().is_some_and(|stop| stop(&message)) {
                self.emit(AgentEvent::AgentEnd { messages: produced }).await?;
                return Ok(());
            }
            // Between steps: what arrived while the model and tools worked
            // goes in now, so the next call sees it.
            fresh = self.take_inbox(&mut context, &mut produced).await?;
            mid_task = !calls.is_empty();
            if !mid_task && fresh == 0 {
                break;
            }
        }
        self.emit(AgentEvent::AgentEnd { messages: produced }).await
    }

    /// Takes what arrived: its settings apply from the next model call, and
    /// its messages join the context. How many messages came.
    async fn take_inbox(&mut self, context: &mut Vec<Message>, produced: &mut Vec<Message>) -> Result<usize, Error> {
        let arrived = match &self.inbox {
            Some(inbox) => inbox().await,
            None => Arrived::default(),
        };
        self.apply_settings(arrived.settings);
        let count = arrived.messages.len();
        for message in arrived.messages {
            let message = Message::User(message);
            context.push(message.clone());
            produced.push(message.clone());
            self.emit_message(message).await?;
        }
        Ok(count)
    }

    fn apply_settings(&mut self, settings: Settings) {
        let Settings { system_prompt, model, thinking_level, tools } = settings;
        if let Some(system_prompt) = system_prompt {
            self.state.system_prompt = system_prompt;
        }
        if let Some(model) = model {
            self.state.model = model;
        }
        if let Some(thinking_level) = thinking_level {
            self.state.thinking_level = thinking_level;
        }
        if let Some(tools) = tools {
            self.state.tools = tools;
        }
    }

    fn llm_context(&self, context: Vec<Message>) -> Result<LlmContext, Error> {
        let mut messages = match &self.transform_context {
            Some(transform) => transform(context).map_err(Error::Other)?,
            None => context,
        };
        for message in &mut messages {
            if let Message::User(user) = message
                && (user.event.is_some() || user.sent_from.is_some() || !user.attachments.is_empty())
            {
                *user = user.for_model();
            }
        }
        // A value put in the vault after it was said goes hidden from then
        // on, in this copy only: the conversation keeps what tools ran with.
        if let Some(secrets) = &self.secrets {
            let hide = secrets.redaction.current();
            for message in &mut messages {
                hide.redact_message(message);
            }
        }
        Ok(LlmContext {
            system_prompt: Some(self.state.system_prompt.clone()),
            messages,
            tools: self.state.tools.iter().map(|tool| tool.spec.clone()).collect(),
        })
    }

    fn stream_options(&self, token: &CancellationToken) -> StreamOptions {
        let reasoning = (self.state.thinking_level != ThinkingLevel::Off).then_some(self.state.thinking_level);
        StreamOptions {
            cancel: token.clone(),
            session_id: self.session_id.clone(),
            reasoning,
            cache_ttl: self.state.cache_ttl,
            ..StreamOptions::default()
        }
    }

    /// The fallback model a step `current` refused is retried on, while
    /// the run's cap allows and it isn't the model that just refused.
    fn fallback_to_try(&self, current: &Model) -> Option<Model> {
        let fallback = self.fallback_model.as_ref()?;
        (self.refusals_retried < MAX_REFUSAL_RETRIES && fallback.id != current.id).then(|| fallback.clone())
    }

    /// How long to wait before sending a failed request again, if its failure is transient and retries remain.
    fn retry_delay(&self, response: &AssistantMessage, attempt: u32, token: &CancellationToken) -> Option<Duration> {
        let transient = response.stop_reason == StopReason::Error && response.error_message.as_deref().is_some_and(recoverable_response);
        // At least as long as the provider asked (Retry-After), up to the
        // longest wait for a provider.
        let asked = crate::accounts::retry_after(response).unwrap_or(0).min(RETRY_AFTER_MOST_MS);
        (transient && attempt <= self.policy.max_recoveries && !token.is_cancelled())
            .then(|| Duration::from_millis((self.policy.retry_delay_ms * u64::from(attempt)).max(asked)))
    }

    /// Waits out `response`'s failure when it's for want of an account with
    /// capacity and the agent can wait: true when it waited, so the request
    /// goes again.
    async fn wait_out(&self, response: &AssistantMessage, token: &CancellationToken) -> Result<bool, Error> {
        let (Some(wait), Some(until)) = (&self.wait_out, crate::accounts::none_left(response)) else { return Ok(false) };
        if token.is_cancelled() {
            return Ok(false);
        }
        let why = response.error_message.clone().unwrap_or_default();
        tokio::select! {
            waited = wait(until, why) => Ok(waited),
            () = token.cancelled() => Err(Error::Aborted),
        }
    }

    /// One model response. Every attempt streams to listeners; one that fails transiently ends with `Retrying`
    /// instead of `MessageEnd`, leaves the context, and the request is sent again. One that fails for want of an
    /// account with capacity ends with `Waiting`, and the request goes again once the wait is over, with what
    /// arrived meanwhile.
    async fn respond(
        &mut self,
        context: &mut Vec<Message>,
        produced: &mut Vec<Message>,
        token: &CancellationToken,
    ) -> Result<AssistantMessage, Error> {
        let mut attempt = 0;
        let mut model = self.state.model.clone();
        // It waited for the network this step: a request that still can't
        // connect goes back to waiting without the quick retries, which
        // were tried before the first wait. The same for a provider whose
        // answers still fail.
        let mut offline = false;
        let mut provider_down = false;
        loop {
            let mut message = self.stream_assistant_response(&model, context, token).await?;
            attempt += 1;
            // Limits are waited out only on the agent's own model: a
            // fallback attempt without capacity lets the refusal stand.
            if model.id == self.state.model.id
                && let (Some(_), Some(until_ms)) = (&self.wait_out, crate::accounts::none_left(&message))
                && !token.is_cancelled()
            {
                context.pop();
                self.emit(AgentEvent::Waiting { message: assistant(self.hidden_reply(message.clone())), until_ms }).await?;
                if self.wait_out(&message, token).await? {
                    tracing::info!(until_ms, "waited out the accounts' usage limits");
                    attempt = 0;
                    self.take_inbox(context, produced).await?;
                    // Its model may have changed meanwhile (another
                    // provider): the request goes there.
                    model = self.state.model.clone();
                    continue;
                }
                context.push(assistant(message.clone()));
            }
            // The model declined the step (its safety classifiers): retry
            // it once on the fallback model, same context, the refusal
            // kept in the conversation but out of the model's view.
            if let Some(refusal) = crate::refusal::of(&message)
                && let Some(fallback) = self.fallback_to_try(&model)
                && !token.is_cancelled()
            {
                self.refusals_retried += 1;
                context.pop();
                let hidden = self.hidden_reply(message.clone());
                self.emit(AgentEvent::MessageEnd { message: assistant(hidden.clone()) }).await?;
                produced.push(assistant(hidden));
                tracing::info!(category = refusal.shown_category(), fallback = %fallback.id, "retrying a refused step on the fallback model");
                self.pending_fallback_note = Some(format!(
                    "Your model, {}, declined this step ({}): {} The answer came from {} instead; your next step runs on {} again.",
                    self.state.model.name,
                    refusal.shown_category(),
                    refusal.explanation,
                    fallback.name,
                    self.state.model.name
                ));
                model = fallback;
                attempt = 0;
                continue;
            }
            let failed = if message.stop_reason == StopReason::Error { message.error_message.as_deref() } else { None };
            let lost = failed.is_some_and(connection_lost);
            // A failure that passes, not the connection's: an overload, a
            // server error, a rate limit, an answer cut short.
            // A refusal for the account's usage or credit isn't one: that
            // waits on the account (`wait_out`), or fails.
            let passing = !lost && failed.is_some_and(lasting_outage) && crate::accounts::none_left(&message).is_none();
            let retry = if (offline && lost) || (provider_down && passing) { None } else { self.retry_delay(&message, attempt, token) };
            let Some(delay) = retry else {
                // Still no connection after the quick retries: wait for the
                // network, then ask again. Still failing: wait out
                // the provider, then ask again.
                let asked = crate::accounts::retry_after(&message);
                let wait: Option<WaitProvider> = if lost {
                    self.wait_network.clone().map(|wait| -> WaitProvider { Arc::new(move |why, _| wait(why)) })
                } else if passing {
                    self.wait_provider.clone()
                } else {
                    None
                };
                if let Some(wait) = wait
                    && model.id == self.state.model.id
                    && !token.is_cancelled()
                {
                    context.pop();
                    self.emit(AgentEvent::Waiting { message: assistant(self.hidden_reply(message.clone())), until_ms: None }).await?;
                    let why = message.error_message.clone().unwrap_or_default();
                    let waited = tokio::select! {
                        waited = wait(why, asked) => waited,
                        () = token.cancelled() => return Err(Error::Aborted),
                    };
                    match waited {
                        Ok(()) => {
                            if lost {
                                tracing::info!("waited for the network");
                                offline = true;
                            } else {
                                tracing::info!("waited out the provider");
                                provider_down = true;
                            }
                            attempt = 0;
                            self.take_inbox(context, produced).await?;
                            model = self.state.model.clone();
                            continue;
                        }
                        // One notice for the stop: why it stopped, not
                        // the last connection error as well.
                        Err(Some(why)) => message.error_message = Some(why),
                        Err(None) => {}
                    }
                    context.push(assistant(message.clone()));
                }
                if crate::refusal::of(&message).is_some() || matches!(message.stop_reason, StopReason::Error | StopReason::Aborted) {
                    // The step ends on a failure: a note about an answer
                    // that never came would mislead.
                    self.pending_fallback_note = None;
                }
                let hidden = self.hidden_reply(message.clone());
                if let Some(Message::Assistant(last)) = context.last_mut() {
                    *last = hidden.clone();
                }
                self.emit(AgentEvent::MessageEnd { message: assistant(hidden) }).await?;
                return Ok(message);
            };
            context.pop();
            let delay_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX);
            tracing::warn!(attempt, delay_ms, error = message.error_message.as_deref(), "retrying model response");
            self.emit(AgentEvent::Retrying { message: assistant(self.hidden_reply(message)), attempt, delay_ms }).await?;
            pause(delay, token).await?;
        }
    }

    /// Compacts when the latest response shows the context reached `compact_at`. With `new_prompt`, the last
    /// message is the prompt that started this run: it stays verbatim after the summary. Otherwise the summary
    /// is the whole new context and tells the model to carry on with the task.
    /// `new_prompts` are the run's prompts at the end of the context: they're
    /// kept after the summary rather than summarized.
    /// `new_prompts` at the end of the context are kept as they are; `mid_task`
    /// tells the model to carry on with what it was doing.
    async fn compact_if_needed(
        &mut self,
        context: &mut Vec<Message>,
        new_prompts: usize,
        mid_task: bool,
        token: &CancellationToken,
    ) -> Result<(), Error> {
        let Some(compact_at) = self.state.compact_at else { return Ok(()) };
        let Some(tokens_before) = latest_context_tokens(context).filter(|tokens| *tokens >= compact_at) else { return Ok(()) };
        tracing::info!(tokens_before, compact_at, "compacting context");
        self.compact_context(context, new_prompts, mid_task, tokens_before, Reason::Full, token).await
    }

    /// Summarizes the conversation now, whatever its size, so the next run
    /// carries on from the summary.
    pub async fn compact(&mut self) -> Result<(), Error> {
        self.compact_for(Reason::Requested).await
    }

    /// Summarizes the conversation now for `reason` (on request, or while
    /// idle), so the next run carries on from the summary; the model isn't
    /// told to carry on by itself. Aborted, nothing changes.
    pub async fn compact_for(&mut self, reason: Reason) -> Result<(), Error> {
        if self.state.messages.is_empty() {
            return Err(Error::Other("Nothing to compact yet.".into()));
        }
        if self.active.0.lock().is_some() {
            return Err(Error::Other("Agent is already processing.".into()));
        }
        let token = CancellationToken::new();
        *self.active.0.lock() = Some(token.clone());
        let _active = ActiveRun(self.active.clone());
        let mut context = self.state.messages.clone();
        let tokens_before = latest_context_tokens(&context).unwrap_or(0);
        tracing::info!(tokens_before, ?reason, "compacting context");
        self.compact_context(&mut context, 0, false, tokens_before, reason, &token).await
    }

    async fn compact_context(
        &mut self,
        context: &mut Vec<Message>,
        new_prompts: usize,
        mid_task: bool,
        tokens_before: u64,
        reason: Reason,
        token: &CancellationToken,
    ) -> Result<(), Error> {
        // On failure the run ends and this context is dropped; `state.messages` is untouched.
        let mut kept = context.split_off(context.len().saturating_sub(new_prompts));
        // The summary is asked for after the context exactly as it was sent,
        // so the request reads it all from the prompt cache.
        let (summary, usage) = self.summarize(context, token).await?;
        // A value the vault holds now is hidden in what the next context
        // starts from, though it was in this one as written (it came into
        // the vault after it showed).
        let summary = self.hidden(summary);
        // Notes only for the old context, such as what changed in the agent's
        // settings, which the next context's setup carries anyway.
        kept.retain(|message| !is_transient(message));
        kept.iter_mut().for_each(|message| self.hide_in(message));
        let mut messages = vec![summary_message(&summary, mid_task, reason, now_ms())];
        messages.extend(kept);
        context.clone_from(&messages);
        self.emit(AgentEvent::Compacted { summary, tokens_before, messages, usage, reason }).await?;
        if let Some(after) = &self.after_compaction
            && let Some(NewContext { system_prompt, tools }) = after().await
        {
            self.state.system_prompt = system_prompt;
            self.state.tools = tools;
        }
        Ok(())
    }

    /// Asks the model for a summary of the context. The request keeps the system prompt and tools so the
    /// provider's prompt cache covers the whole context; the prompt forbids tool calls.
    async fn summarize(&self, context: &[Message], token: &CancellationToken) -> Result<(String, Usage), Error> {
        let mut messages = context.to_vec();
        messages.push(Message::User(UserMessage::text(COMPACTION_PROMPT, now_ms())));
        let mut attempt = 0;
        loop {
            let response = self.complete(messages.clone(), token).await?;
            attempt += 1;
            if self.wait_out(&response, token).await? {
                attempt = 0;
                continue;
            }
            if let Some(delay) = self.retry_delay(&response, attempt, token) {
                tracing::warn!(attempt, error = response.error_message.as_deref(), "retrying compaction");
                pause(delay, token).await?;
                continue;
            }
            if token.is_cancelled() || response.stop_reason == StopReason::Aborted {
                return Err(Error::Aborted);
            }
            if response.stop_reason == StopReason::Error {
                return Err(Error::Compaction(response.error_message.unwrap_or_else(|| "the model returned an error".into())));
            }
            let summary = extract_summary(&response).ok_or_else(|| Error::Compaction("the model wrote no summary".into()))?;
            return Ok((summary, response.usage));
        }
    }

    /// A response collected without streaming it to listeners.
    async fn complete(&self, messages: Vec<Message>, token: &CancellationToken) -> Result<AssistantMessage, Error> {
        let mut stream = (self.stream)(&self.state.model, self.llm_context(messages)?, self.stream_options(token))?;
        while let Some(event) = stream.next().await {
            if let StreamEvent::Done { message, .. } | StreamEvent::Error { error: message, .. } = event {
                return Ok(message);
            }
        }
        Err(Error::Other("stream ended without a terminal response".into()))
    }

    /// Streams a response into the context, emitting `MessageStart` and updates; the caller ends the message.
    async fn stream_assistant_response(
        &mut self,
        model: &Model,
        context: &mut Vec<Message>,
        token: &CancellationToken,
    ) -> Result<AssistantMessage, Error> {
        let llm = self.llm_context(context.clone())?;
        let mut stream = (self.stream)(model, llm, self.stream_options(token))?;
        let mut added = false;
        while let Some(event) = stream.next().await {
            match event {
                StreamEvent::Start { partial } => {
                    context.push(assistant(partial.clone()));
                    added = true;
                    self.emit(AgentEvent::MessageStart { message: assistant(self.hidden_reply(partial)) }).await?;
                }
                StreamEvent::Done { mut message, .. } | StreamEvent::Error { error: mut message, .. } => {
                    keep_own(&mut message);
                    if added {
                        if let Some(last) = context.last_mut() {
                            *last = assistant(message.clone());
                        }
                    } else {
                        context.push(assistant(message.clone()));
                        self.emit(AgentEvent::MessageStart { message: assistant(self.hidden_reply(message.clone())) }).await?;
                    }
                    return Ok(message);
                }
                // The context's message stays the start's until the end
                // replaces it: nothing reads it before. So each piece copies
                // the message so far once, not twice.
                event => {
                    if added {
                        let partial = event.message().clone();
                        self.emit(AgentEvent::MessageUpdate { message: assistant(partial), assistant_message_event: Box::new(event) })
                            .await?;
                    }
                }
            }
        }
        // It ended without an answer or an error: a failed answer, retried
        // and waited out as a provider's passing failure.
        let started = match context.last() {
            Some(Message::Assistant(started)) if added => Some(started.clone()),
            _ => None,
        };
        let mut message = started.unwrap_or_else(|| crate::stream::pending_message(model));
        message.stop_reason = StopReason::Error;
        message.error_message = Some(STREAM_CUT.into());
        if added {
            if let Some(last) = context.last_mut() {
                *last = assistant(message.clone());
            }
        } else {
            context.push(assistant(message.clone()));
            self.emit(AgentEvent::MessageStart { message: assistant(message.clone()) }).await?;
        }
        Ok(message)
    }

    async fn run_tool_calls(&mut self, calls: &[Call], token: &CancellationToken, unrun: Option<Unrun>) -> Result<(Vec<Message>, bool), Error> {
        let held = unrun.is_some();
        let mut messages = Vec::new();
        let mut terminates = Vec::new();
        for call in calls {
            let (id, name, arguments) = call;
            let started = now_ms();
            // Set before the call shows as started, so whoever sees it start can detach it.
            let detach = CancellationToken::new();
            *self.detaching.0.lock() = Some(detach.clone());
            let mut shown = arguments.clone();
            if let Some(secrets) = &self.secrets {
                secrets.redaction.current().redact_value(&mut shown);
            }
            self.emit(AgentEvent::ToolExecutionStart { tool_call_id: id.clone(), tool_name: name.clone(), args: shown }).await?;
            let (result, is_error) = if let Some(unrun) = unrun {
                (ToolResult::error(unrun.result(name)), true)
            } else {
                match self.prepare(name, arguments, token).await {
                    Prepared::Immediate(result) => (result, true),
                    Prepared::Ready(index, validated) => {
                        let before = self.watched_now().await;
                        let (mut result, is_error) = self.execute(index, call, &validated, token, &detach).await?;
                        self.note_watched(before, &mut result).await;
                        (result, is_error)
                    }
                }
            };
            self.detaching.0.lock().take();
            if !held {
                terminates.push(result.terminate == Some(true));
            }
            messages.push(self.finish_tool_call(Finalized { id: id.clone(), name: name.clone(), result, is_error, started }).await?);
            if !held && token.is_cancelled() {
                break;
            }
        }
        let terminate = !terminates.is_empty() && terminates.iter().all(|flag| *flag);
        Ok((messages, terminate))
    }

    async fn prepare(&mut self, name: &str, arguments: &Value, token: &CancellationToken) -> Prepared {
        let Some(index) = self.state.tools.iter().position(|tool| tool.spec.name == name) else {
            return Prepared::Immediate(ToolResult::error(format!("Tool {name} not found")));
        };
        // Only a model that takes image input gets images: a plain refusal,
        // never base64 passed off as text (the model can change mid-run, so
        // it's judged here, where the current one is known).
        if self.state.tools[index].kind == crate::tools::ToolKind::ReadImage && !self.state.model.input.iter().any(|input| input == "image")
        {
            return Prepared::Immediate(ToolResult::error(format!("Your model, {}, can't read images.", self.state.model.name)));
        }
        let validated = match validate_tool_arguments(&self.state.tools[index].spec.parameters, name, arguments) {
            Ok(validated) => validated,
            Err(message) => return Prepared::Immediate(ToolResult::error(message)),
        };
        let block = if let Some(before) = &self.before_tool_call { before(name.to_owned(), validated.clone()).await } else { None };
        if token.is_cancelled() {
            return Prepared::Immediate(ToolResult::error("Operation aborted"));
        }
        if let Some(block) = block {
            let mut result = ToolResult::error(block.reason.unwrap_or_else(|| "Tool execution was blocked".into()));
            if !block.details.is_null() {
                result.details = block.details;
            }
            if block.terminate {
                result.terminate = Some(true);
            }
            return Prepared::Immediate(result);
        }
        Prepared::Ready(index, validated)
    }

    async fn execute(
        &mut self,
        index: usize,
        (id, name, arguments): &Call,
        validated: &Value,
        token: &CancellationToken,
        detach: &CancellationToken,
    ) -> Result<(ToolResult, bool), Error> {
        let tool = self.state.tools[index].clone();
        let (tx, mut rx) = mpsc::unbounded_channel::<ToolResult>();
        let update = move |partial: ToolResult| {
            let _ = tx.send(partial);
        };
        let secrets = self.secrets.clone();
        let execution = tool.execute_with(validated, token, detach, &update, secrets.as_ref());
        tokio::pin!(execution);
        let outcome = loop {
            tokio::select! {
                outcome = &mut execution => break outcome,
                Some(mut partial) = rx.recv() => {
                    self.redact(&mut partial);
                    self.emit(AgentEvent::ToolExecutionUpdate { tool_call_id: id.to_owned(), tool_name: name.to_owned(), args: arguments.clone(), partial_result: partial }).await?;
                }
            }
        };
        while let Ok(mut partial) = rx.try_recv() {
            self.redact(&mut partial);
            self.emit(AgentEvent::ToolExecutionUpdate {
                tool_call_id: id.to_owned(),
                tool_name: name.to_owned(),
                args: arguments.clone(),
                partial_result: partial,
            })
            .await?;
        }
        Ok(match outcome {
            Ok(result) => (result, false),
            // macOS refusing a protected folder says so.
            Err(error) => (crate::tools::protected::refused(&error).unwrap_or_else(|| ToolResult::error(error.to_string())), true),
        })
    }

    async fn watched_now(&self) -> Vec<Option<String>> {
        let mut texts = Vec::with_capacity(self.watched.len());
        for (path, _) in &self.watched {
            texts.push(tokio::fs::read_to_string(path).await.ok());
        }
        texts
    }

    async fn note_watched(&self, before: Vec<Option<String>>, result: &mut ToolResult) {
        let after = self.watched_now().await;
        for (((_, check), before), after) in self.watched.iter().zip(before).zip(after) {
            if before != after
                && let Some(note) = check(before.as_deref(), after.as_deref())
            {
                result.content.push(ToolResultPart::Text { text: note });
            }
        }
    }

    /// `text` with secret values hidden.
    fn hidden(&self, text: String) -> String {
        match &self.secrets {
            Some(secrets) => match secrets.redaction.current().redact(&text) {
                std::borrow::Cow::Owned(hidden) => hidden,
                std::borrow::Cow::Borrowed(_) => text,
            },
            None => text,
        }
    }

    /// A model's reply with secret values hidden in its text and its tool
    /// calls' arguments, as it's kept and shown; its thinking as it came.
    fn hidden_reply(&self, mut reply: AssistantMessage) -> AssistantMessage {
        if let Some(secrets) = &self.secrets {
            secrets.redaction.current().redact_reply(&mut reply);
        }
        reply
    }

    /// Hides secret values in a message carried into a new context.
    fn hide_in(&self, message: &mut Message) {
        if let Some(secrets) = &self.secrets {
            secrets.redaction.current().redact_message(message);
        }
    }

    /// Hides secret values in a tool's result.
    fn redact(&self, result: &mut ToolResult) {
        if let Some(secrets) = &self.secrets {
            secrets.redaction.current().redact_result(result);
        }
    }

    async fn finish_tool_call(&mut self, mut finalized: Finalized) -> Result<Message, Error> {
        self.redact(&mut finalized.result);
        self.emit(AgentEvent::ToolExecutionEnd {
            tool_call_id: finalized.id.clone(),
            tool_name: finalized.name.clone(),
            result: finalized.result.clone(),
            is_error: finalized.is_error,
        })
        .await?;
        let message = Message::ToolResult(ToolResultMessage {
            tool_call_id: finalized.id,
            tool_name: finalized.name,
            content: finalized.result.content,
            details: finalized.result.details,
            usage: finalized.result.usage,
            is_error: finalized.is_error,
            timestamp: now_ms(),
            started: Some(finalized.started),
        });
        self.emit_message(message.clone()).await?;
        Ok(message)
    }
}

async fn pause(delay: Duration, token: &CancellationToken) -> Result<(), Error> {
    tokio::select! {
        () = tokio::time::sleep(delay) => Ok(()),
        () = token.cancelled() => Err(Error::Aborted),
    }
}
