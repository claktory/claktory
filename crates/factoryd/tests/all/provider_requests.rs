//! An admin agent asks the person about their model providers on a card
//! (`ProviderRequest`): using a usage reset, continuing an agent waiting on
//! its limit on a provider that bills per use, signing in (on the approving
//! device, or with a key from the vault) and removing an account. Nothing
//! happens until the person approves the card as it reads now, and the
//! asker is told how it went. Against a mock Anthropic and OpenRouter, with
//! the asker on the scripted model.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use factory_agent::auth::AuthInteraction;
use factory_agent::clock::now_ms;
use factory_agent::credentials::CredentialBacking;
use factory_agent::providers::models::{Notes, Registry};
use factory_agent::{Error, Model, StreamFn};
use factory_protocol::v1::{self, ProviderRequestKind as Kind, ProviderRequestState as State, client_message::Body as Request, entry, server_message::Body};
use factoryd::factory::Factory;
use factoryd::models::Models;
use futures_util::future::BoxFuture;
use serde_json::json;

use crate::accounts::{account, anthropic_with, registry_over};
use crate::common::{Client, MODEL, Scripted, View, apply_request, create_agent, send_message, temp_dir};

/// The scripted provider, which the asker runs on, beside the real ones.
struct Both {
    scripted: Scripted,
    real: Registry,
}

impl Both {
    /// The real providers, as Claktory's models (not the registry's own
    /// methods of the same names).
    fn real(&self) -> &dyn Models {
        &self.real
    }
}

fn scripted(provider: &str) -> bool {
    provider == "scripted"
}

impl Models for Both {
    fn list(&self) -> BoxFuture<'_, Vec<v1::Model>> {
        Box::pin(async move {
            let mut all = self.scripted.list().await;
            all.extend(self.real().list().await);
            all
        })
    }
    fn providers(&self) -> BoxFuture<'_, Vec<v1::Provider>> {
        Box::pin(async move {
            let mut all = self.scripted.providers().await;
            all.extend(self.real().providers().await);
            all
        })
    }
    fn resolve(&self, id: &str) -> Option<Model> {
        if id.starts_with("scripted/") { self.scripted.resolve(id) } else { self.real().resolve(id) }
    }
    fn stream(&self) -> StreamFn {
        let (by_script, real) = (self.scripted.stream(), self.real().stream());
        Arc::new(move |model, context, options| {
            if scripted(&model.provider) { by_script(model, context, options) } else { real(model, context, options) }
        })
    }
    fn stream_noting(&self, notes: Notes) -> StreamFn {
        let (by_script, real) = (self.scripted.stream(), self.real().stream_noting(notes));
        Arc::new(move |model, context, options| {
            if scripted(&model.provider) { by_script(model, context, options) } else { real(model, context, options) }
        })
    }
    fn login<'a>(&'a self, provider: &'a str, method: &'a str, interaction: &'a dyn AuthInteraction, add: bool) -> BoxFuture<'a, Result<(), Error>> {
        if scripted(provider) { self.scripted.login(provider, method, interaction, add) } else { self.real().login(provider, method, interaction, add) }
    }
    fn logout<'a>(&'a self, provider: &'a str, account: &'a str) -> BoxFuture<'a, Result<(), Error>> {
        if scripted(provider) { self.scripted.logout(provider, account) } else { self.real().logout(provider, account) }
    }
    fn move_account<'a>(&'a self, provider: &'a str, account: &'a str, position: usize) -> BoxFuture<'a, Result<(), Error>> {
        self.real().move_account(provider, account, position)
    }
    fn update_account<'a>(&'a self, provider: &'a str, account: &'a str, label: Option<&'a str>, retry: bool) -> BoxFuture<'a, Result<(), Error>> {
        self.real().update_account(provider, account, label, retry)
    }
    fn usage<'a>(&'a self, provider: &'a str, account: &'a str) -> BoxFuture<'a, Result<Option<v1::ProviderUsage>, Error>> {
        if scripted(provider) { self.scripted.usage(provider, account) } else { self.real().usage(provider, account) }
    }
    fn use_reset<'a>(&'a self, provider: &'a str, account: &'a str, reset: v1::UsageReset) -> BoxFuture<'a, Result<Option<v1::UsageResetAnswer>, Error>> {
        self.real().use_reset(provider, account, reset)
    }
    fn plan<'a>(&'a self, provider: &'a str, account: &'a str) -> BoxFuture<'a, Result<String, Error>> {
        self.real().plan(provider, account)
    }
    fn reads_credit(&self, provider: &str) -> bool {
        self.real().reads_credit(provider)
    }
    fn account_credit<'a>(
        &'a self,
        provider: &'a str,
        account: &'a str,
    ) -> BoxFuture<'a, Result<Option<factory_agent::providers::keys::KeyCredit>, Error>> {
        self.real().account_credit(provider, account)
    }
    fn forget_spent<'a>(&'a self, provider: &'a str, account: &'a str) -> BoxFuture<'a, Result<bool, Error>> {
        self.real().forget_spent(provider, account)
    }
    fn room_for<'a>(&'a self, model: &'a str) -> BoxFuture<'a, bool> {
        self.real().room_for(model)
    }
    fn forget_spent_with_room<'a>(&'a self, provider: &'a str, account: &'a str, full: &'a [String]) -> BoxFuture<'a, Result<bool, Error>> {
        self.real().forget_spent_with_room(provider, account, full)
    }
    fn note_full(&self, provider: &str, account: &str, full: Vec<(String, u64)>) -> bool {
        self.real().note_full(provider, account, full)
    }
    fn auth_path(&self) -> Option<std::path::PathBuf> {
        self.real().auth_path()
    }
    fn keep_sign_ins_with(&self, backing: Arc<dyn CredentialBacking>) {
        self.real().keep_sign_ins_with(backing);
    }
    fn take_in_sign_ins(&self) -> BoxFuture<'_, Result<bool, Error>> {
        self.real().take_in_sign_ins()
    }
    fn sign_ins_locked<'a>(&'a self, provider: &'a str) -> BoxFuture<'a, bool> {
        self.real().sign_ins_locked(provider)
    }
    fn credit_retry_at<'a>(&'a self, provider: &'a str) -> BoxFuture<'a, Option<u64>> {
        self.real().credit_retry_at(provider)
    }
}

/// A Claktory on a mock Anthropic signed in as `accounts` ("a" over its
/// limit until in three hours, with a full reset to use; "b" with room),
/// and with `openrouter`, to OpenRouter with a key; Rivet answers on the
/// scripted model.
async fn claktory(accounts: &[&str], openrouter: bool) -> (std::net::SocketAddr, Arc<Factory>, Client, View) {
    let dir = temp_dir();
    let (base_url, _seen) = anthropic_with(now_ms() / 1000 + 3 * 3600, Arc::new(AtomicBool::new(true))).await;
    let file = dir.join("auth.json");
    let mut first = account(accounts[0]);
    first["factoryAccounts"] = json!(accounts[1..].iter().map(|id| account(id)).collect::<Vec<_>>());
    let mut auth = json!({"anthropic": first});
    if openrouter {
        auth["openrouter"] = json!({"type": "api_key", "key": "sk-or-test"});
    }
    std::fs::write(&file, auth.to_string()).expect("credentials");
    let models = Both { scripted: Scripted::signed_in(), real: registry_over(file, &base_url) };
    factoryd::set_filter_executable(env!("CARGO_BIN_EXE_factoryd").into());
    let factory = Factory::open(crate::common::home(&dir), Arc::new(models)).await.expect("open");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    crate::common::serves(addr, crate::common::home(&dir));
    tokio::spawn(factoryd::serve(listener, factory.clone()));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let rivet = v1::UpdateAgent { agent_id: "rivet".into(), model: Some(MODEL.into()), effort: Some("off".into()), ..Default::default() };
    apply_request(&mut client, &mut view, Request::UpdateAgent(rivet)).await;
    (addr, factory, client, view)
}

fn idle(view: &View, agent: &str) -> bool {
    let agent = view.agent(agent);
    agent.status() == v1::AgentStatus::Idle && agent.queued_messages == 0
}

/// What `agent`'s call of `tool` with `args` answered.
async fn call(client: &mut Client, view: &mut View, agent: &str, tool: &str, args: serde_json::Value) -> String {
    apply_request(client, view, Request::SelectAgent(v1::SelectAgent { agent_id: agent.into() })).await;
    let before = view.entries.len();
    apply_request(client, view, send_message(agent, &format!("call {tool} {args}"))).await;
    let answered = |view: &View| {
        let entries = &view.entries[before.min(view.entries.len())..];
        let (at, output) = entries.iter().enumerate().find_map(|(at, entry)| match &entry.kind {
            Some(entry::Kind::ToolCall(call)) if call.name == tool => Some((at, call.output.clone())),
            _ => None,
        })?;
        entries[at + 1..].iter().any(|entry| matches!(entry.kind, Some(entry::Kind::Assistant(_)))).then_some(output)
    };
    view.follow(client, |view| answered(view).is_some() && idle(view, agent)).await;
    answered(view).expect("a tool call")
}

/// The latest card in the conversation shown, with its seq.
fn card(view: &View) -> Option<(u64, v1::ProviderRequest)> {
    view.entries.iter().rev().find_map(|entry| match &entry.kind {
        Some(entry::Kind::ProviderRequest(card)) => Some((entry.seq, card.clone())),
        _ => None,
    })
}

fn decide(seq: u64, approve: bool, digest: &str) -> Request {
    Request::DecideProviderRequest(v1::DecideProviderRequest { agent_id: "rivet".into(), seq, approve, digest: digest.into(), ..Default::default() })
}

/// What the conversation shown was told by Claktory, every event's text.
fn told(view: &View) -> String {
    view.entries
        .iter()
        .filter_map(|entry| match &entry.kind {
            Some(entry::Kind::Event(event)) => Some(event.text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn provider(view: &View, id: &str) -> v1::Provider {
    view.workspace.providers.iter().find(|provider| provider.id == id).cloned().unwrap_or_default()
}

async fn history(client: &mut Client, view: &mut View) -> Vec<v1::NeedsYouRecord> {
    let list = v1::ListNeedsYouHistory { query: String::new(), before_ms: 0, limit: 0 };
    let Body::NeedsYouHistory(history) = apply_request(client, view, Request::ListNeedsYouHistory(list)).await else { panic!("history") };
    history.records.into_iter().filter(|record| record.kind() == v1::NeedsYouRecordKind::ProviderRequest).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reset_a_removal_and_sign_ins_happen_only_when_the_person_approves_the_card() {
    let (addr, factory, mut client, mut view) = claktory(&["a", "b"], false).await;
    let usage = |view: &View| provider(view, "anthropic").accounts.first().and_then(|account| account.usage.clone());
    view.follow(&mut client, |view| {
        usage(view).is_some_and(|usage| !usage.resets.is_empty())
            && provider(view, "anthropic").accounts.iter().all(|account| !account.label.is_empty())
    })
    .await;

    // What Rivet reads, as the person sees it.
    let providers = call(&mut client, &mut view, "rivet", "providers_list", json!({"provider": "anthropic"})).await;
    assert!(providers.contains("a@x.com") && providers.contains("reset \"Full reset\": 1 left"), "{providers}");
    assert!(!providers.contains("sk-ant"), "{providers}");
    let used = call(&mut client, &mut view, "rivet", "usage_read", json!({"since": "24h", "by": "provider"})).await;
    assert!(used.starts_with("Usage from") && used.contains("Subscriptions' limits now"), "{used}");

    // An agent that isn't an admin can't ask, even with the extension on.
    apply_request(&mut client, &mut view, create_agent("", "Lea", "")).await;
    let on = v1::ExtensionChange { id: "models".into(), enabled: Some(true), ..Default::default() };
    let on = Request::UpdateAgent(v1::UpdateAgent { agent_id: "lea".into(), extension: Some(on), ..Default::default() });
    assert!(matches!(apply_request(&mut client, &mut view, on).await, Body::Ack(_)));
    let reset = json!({"provider": "anthropic", "account": "a@x.com", "reason": "Mike is stuck on it"});
    let lea = call(&mut client, &mut view, "lea", "extension_call", json!({"tool": "models_use_reset", "args": reset})).await;
    assert!(!lea.starts_with("Asked"), "{lea}");
    assert!(card(&view).is_none());

    // A reset: a card, and nothing used until it's approved.
    let asked = call(&mut client, &mut view, "rivet", "models_use_reset", reset.clone()).await;
    assert!(asked.starts_with("Asked"), "{asked}");
    let (seq, shown) = card(&view).expect("the card");
    assert_eq!((shown.kind(), shown.state()), (Kind::UseReset, State::Pending));
    assert_eq!((shown.account_label.as_str(), shown.reason.as_str()), ("a@x.com", "Mike is stuck on it"));
    assert_eq!(shown.reset.as_ref().map(|reset| (reset.label.as_str(), reset.left)), Some(("Full reset", 1)));
    assert!(usage(&view).is_some_and(|usage| !usage.resets.is_empty()), "nothing used");

    // Neither an agent's command nor the test person can approve it.
    let mut tool = Client::open(addr).await;
    let hello = v1::Hello {
        protocol_version: factory_protocol::PROTOCOL_VERSION,
        client_version: "factoryd-cli test".into(),
        token: crate::common::tool_token(addr),
        ..Default::default()
    };
    tool.send(v1::ClientMessage { id: 1, body: Some(Request::Hello(hello)) }).await;
    tool.welcomed().await;
    assert!(matches!(tool.request(decide(seq, true, &shown.digest)).await.body, Body::Error(_)));
    assert!(factoryd::authority::test_person_may_for_tests(&factory, &decide(seq, true, &shown.digest)).await.is_err());

    // Approved: the reset is used, and Rivet hears the provider's answer.
    assert!(matches!(apply_request(&mut client, &mut view, decide(seq, true, &shown.digest)).await, Body::Ack(_)));
    view.follow(&mut client, |view| card(view).is_some_and(|(_, card)| card.state() == State::Done)).await;
    assert_eq!(card(&view).expect("the card").1.outcome, "Your limits are reset. No full resets left.");
    view.follow(&mut client, |view| told(view).contains("approved using the Full reset on a@x.com (Anthropic): Your limits are reset")).await;
    let again = call(&mut client, &mut view, "rivet", "models_use_reset", reset).await;
    assert!(again.contains("has no usage resets left"), "{again}");

    // Removing b: shown, bound, and done only when approved as it reads.
    let remove = json!({"provider": "anthropic", "account": "b@x.com", "reason": "it's Julie's"});
    call(&mut client, &mut view, "rivet", "providers_remove", remove).await;
    let (seq, shown) = card(&view).expect("the card");
    assert_eq!((shown.kind(), shown.account_label.as_str()), (Kind::Remove, "b@x.com"));
    let stale = apply_request(&mut client, &mut view, decide(seq, true, "not what it showed")).await;
    assert!(matches!(&stale, Body::Error(error) if error.message.contains("This changed since you read it")), "{stale:?}");
    assert_eq!(provider(&view, "anthropic").accounts.len(), 2);
    assert!(matches!(apply_request(&mut client, &mut view, decide(seq, true, &shown.digest)).await, Body::Ack(_)));
    view.follow(&mut client, |view| provider(view, "anthropic").accounts.len() == 1).await;
    view.follow(&mut client, |view| told(view).contains("approved removing b@x.com from Anthropic: b@x.com is removed")).await;

    // Only an account that needs it is signed in to again.
    let reconnect = call(&mut client, &mut view, "rivet", "providers_sign_in", json!({"provider": "anthropic", "account": "a@x.com", "reason": "again"})).await;
    assert!(reconnect.contains("doesn't need signing in again"), "{reconnect}");

    // Asking again replaces the card that waits, and the answer says so
    // (QA 2713): the first one's promise won't be kept.
    let first = call(&mut client, &mut view, "rivet", "providers_sign_in", json!({"provider": "openrouter", "method": "api_key", "reason": "first"})).await;
    assert!(!first.contains("replaces"), "{first}");
    assert!(!first.contains(" The person"), "the person's name mid-sentence, in lower case when there's none: {first}");
    let second = call(&mut client, &mut view, "rivet", "providers_sign_in", json!({"provider": "openrouter", "method": "api_key", "reason": "second"})).await;
    assert!(second.contains("It replaces your earlier request about signing in to OpenRouter, which no longer waits and won't be answered."), "{second}");

    // Signing in: approving answers with what this device starts, and the
    // card ends with that sign-in.
    let sign_in = json!({"provider": "openrouter", "method": "api_key", "reason": "for the long runs"});
    call(&mut client, &mut view, "rivet", "providers_sign_in", sign_in).await;
    let (seq, shown) = card(&view).expect("the card");
    assert_eq!((shown.kind(), shown.method_id.as_str(), shown.add_account), (Kind::SignIn, "api_key", false));
    let start = apply_request(&mut client, &mut view, decide(seq, true, &shown.digest)).await;
    let Body::ProviderSignInStart(start) = start else { panic!("expected what to start, got {start:?}") };
    assert_eq!((start.provider_id.as_str(), start.method_id.as_str(), start.request_id.as_str()), ("openrouter", "api_key", shown.id.as_str()));
    view.follow(&mut client, |view| card(view).is_some_and(|(_, card)| card.state() == State::Approved)).await;
    let begin = v1::StartLogin { provider_id: start.provider_id, method_id: start.method_id, add_account: start.add_account };
    assert!(matches!(apply_request(&mut client, &mut view, Request::StartLogin(begin)).await, Body::Ack(_)));
    view.follow(&mut client, |view| view.workspace.login.as_ref().is_some_and(|login| login.prompt.is_some())).await;
    let key = Request::AnswerLogin(v1::AnswerLogin { text: "sk-or-v1-typed".into() });
    assert!(matches!(apply_request(&mut client, &mut view, key).await, Body::Ack(_)));
    view.follow(&mut client, |view| card(view).is_some_and(|(_, card)| card.state() == State::Done)).await;
    view.follow(&mut client, |view| told(view).contains("approved signing in to OpenRouter: Signed in to OpenRouter.")).await;
    assert!(!told(&view).contains("sk-or-v1-typed"));

    // With a key from the vault: Claktory signs in with it, as another
    // account, and the vault logs it.
    let secret = v1::CreateSecret {
        name: "OpenRouter work".into(),
        description: "The work key.".into(),
        entries: vec![v1::SecretEntry { variable: "OPENROUTER_API_KEY".into(), value: "sk-or-v1-from-the-vault".into(), file: false }],
        ask_each_time: false,
        sites: Vec::new(),
    };
    apply_request(&mut client, &mut view, Request::CreateSecret(secret)).await;
    // Never a website's login, and a secret of several values names which.
    let login = v1::CreateSecret {
        name: "Shop".into(),
        description: "A shop's login.".into(),
        entries: vec![
            v1::SecretEntry { variable: "USERNAME".into(), value: "ana".into(), file: false },
            v1::SecretEntry { variable: "PASSWORD".into(), value: "correct-horse-battery".into(), file: false },
        ],
        ask_each_time: false,
        sites: vec!["https://shop.example".into()],
    };
    apply_request(&mut client, &mut view, Request::CreateSecret(login)).await;
    let two = v1::CreateSecret {
        name: "Two keys".into(),
        description: "Two keys.".into(),
        entries: vec![
            v1::SecretEntry { variable: "FIRST_KEY".into(), value: "sk-or-v1-first".into(), file: false },
            v1::SecretEntry { variable: "SECOND_KEY".into(), value: "sk-or-v1-second".into(), file: false },
        ],
        ask_each_time: false,
        sites: Vec::new(),
    };
    apply_request(&mut client, &mut view, Request::CreateSecret(two)).await;
    let ask_with = |secret: &str| json!({"provider": "openrouter", "method": "api_key", "secret": secret, "reason": "a key"});
    let shop = call(&mut client, &mut view, "rivet", "providers_sign_in", ask_with("Shop")).await;
    assert!(shop.contains("Shop is a login for websites"), "{shop}");
    let several = call(&mut client, &mut view, "rivet", "providers_sign_in", ask_with("Two keys")).await;
    assert!(several.contains("holds several values (FIRST_KEY, SECOND_KEY)"), "{several}");
    assert!(card(&view).is_some_and(|(_, card)| card.secret_name.is_empty()), "no card for either");
    let with_secret = json!({"provider": "openrouter", "method": "api_key", "secret": "OpenRouter work", "reason": "the work key"});
    call(&mut client, &mut view, "rivet", "providers_sign_in", with_secret).await;
    let (seq, shown) = card(&view).expect("the card");
    assert_eq!((shown.secret_name.as_str(), shown.secret_variable.as_str(), shown.add_account), ("OpenRouter work", "OPENROUTER_API_KEY", true));
    assert_eq!(
        shown.secret_notice,
        "Claktory signs in to OpenRouter with OpenRouter work (OPENROUTER_API_KEY): its value is sent to OpenRouter. It's given to no agent."
    );
    let reply = apply_request(&mut client, &mut view, decide(seq, true, &shown.digest)).await;
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
    view.follow(&mut client, |view| card(view).is_some_and(|(_, card)| card.state() == State::Done)).await;
    view.follow(&mut client, |view| provider(view, "openrouter").accounts.len() == 2).await;
    let vault = view.workspace.vault.clone().expect("vault");
    let id = vault.secrets.iter().find(|secret| secret.name == "OpenRouter work").expect("the secret").id.clone();
    let Body::SecretUses(uses) = apply_request(&mut client, &mut view, Request::ListSecretUses(v1::ListSecretUses { id, limit: 0 })).await
    else {
        panic!("uses")
    };
    assert!(uses.uses.iter().any(|used| used.kind == "sign_in" && used.agent_id == "rivet"), "{:?}", uses.uses);

    let records = history(&mut client, &mut view).await;
    let titles: Vec<&str> = records.iter().map(|record| record.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "Rivet asked to sign in to OpenRouter",
            "Rivet asked to sign in to OpenRouter",
            "Rivet asked to remove b@x.com from Anthropic",
            "Rivet asked to use the Full reset on a@x.com (Anthropic)",
        ]
    );
    assert!(records.iter().all(|record| record.outcome() == v1::NeedsYouOutcome::Approved), "{records:?}");
    assert_eq!(records[3].agent_reason, "Mike is stuck on it");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_waiting_on_its_limit_continues_on_a_key_only_on_the_persons_approval() {
    let (_addr, _factory, mut client, mut view) = claktory(&["a"], true).await;
    let model = factory_agent::providers::catalog::models("anthropic")
        .into_iter()
        .find(|model| model.id == "claude-opus-4-8")
        .expect("Claude Opus 4.8")
        .id;
    let create = Request::CreateAgent(v1::CreateAgent { name: "Builder".into(), model: format!("anthropic/{model}"), effort: "high".into(), ..Default::default() });
    assert!(matches!(apply_request(&mut client, &mut view, create).await, Body::Ack(_)));
    apply_request(&mut client, &mut view, create_agent("", "Helper", "")).await;
    apply_request(&mut client, &mut view, send_message("builder", "hello")).await;
    view.follow(&mut client, |view| !view.agent("builder").usage_wait.is_empty()).await;

    // Waiting: models_set onto OpenRouter's key opens a card, and changes
    // nothing.
    let onto = "openrouter/anthropic/claude-opus-4.8";
    let asked = call(&mut client, &mut view, "rivet", "models_set", json!({"agent": "builder", "model": onto, "reason": "it's stuck"})).await;
    assert!(asked.contains("is waiting on a usage limit, and OpenRouter bills per use"), "{asked}");
    assert_eq!(view.agent("builder").model, format!("anthropic/{model}"));
    let (seq, shown) = card(&view).expect("the card");
    assert_eq!((shown.kind(), shown.agent_id.as_str(), shown.model_to.as_str()), (Kind::ContinueMetered, "builder", onto));
    assert_eq!(shown.metered_accounts, ["API key"]);
    assert_eq!(shown.model_from, format!("anthropic/{model}"));

    // Another agent with models_set can't move it there at all.
    apply_request(&mut client, &mut view, create_agent("", "Lea", "")).await;
    let on = v1::ExtensionChange { id: "models".into(), enabled: Some(true), ..Default::default() };
    let on = Request::UpdateAgent(v1::UpdateAgent { agent_id: "lea".into(), extension: Some(on), ..Default::default() });
    assert!(matches!(apply_request(&mut client, &mut view, on).await, Body::Ack(_)));
    let set = json!({"tool": "models_set", "args": {"agent": "builder", "model": onto}});
    let lea = call(&mut client, &mut view, "lea", "extension_call", set).await;
    assert!(lea.contains("which only an admin agent can ask for"), "{lea}");
    assert!(view.workspace.agents.iter().all(|agent| agent.id != "builder" || agent.model != onto));

    // An agent that isn't waiting changes at once, as before.
    let direct = call(&mut client, &mut view, "rivet", "models_set", json!({"agent": "helper", "model": onto})).await;
    assert!(direct.contains("now runs on"), "{direct}");
    view.follow(&mut client, |view| view.agent("helper").model == onto).await;
    assert!(card(&view).is_some_and(|(_, card)| card.id == shown.id), "no other card");

    // Approved: Builder continues there, as a switch that goes back by itself.
    assert!(matches!(apply_request(&mut client, &mut view, decide(seq, true, &shown.digest)).await, Body::Ack(_)));
    view.follow(&mut client, |view| view.agent("builder").model == onto).await;
    view.follow(&mut client, |view| card(view).is_some_and(|(_, card)| card.state() == State::Done)).await;
    let switch = view.agent("builder").usage_switch.clone().expect("where it came from");
    assert_eq!(switch.model, format!("anthropic/{model}"));
    view.follow(&mut client, |view| told(view).contains("approved continuing Builder on openrouter/anthropic/claude-opus-4.8")).await;
}
