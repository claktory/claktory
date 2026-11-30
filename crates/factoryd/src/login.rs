//! Signing in to model providers from the app.
//!
//! A provider's sign-in talks to an `AuthInteraction`: it publishes a URL or a
//! device code and asks questions. Here those become `Workspace.login`, which
//! every client shows, and `AnswerLogin` requests answer the questions. So one
//! flow covers browser sign-in with its redirect, a pasted code or redirect
//! address, device codes and API keys, for every provider.

use std::sync::Arc;

use factory_agent::Error;
use factory_agent::auth::{AuthEvent, AuthFuture, AuthInteraction, AuthPrompt};
use factory_protocol::v1::{self, LoginPromptKind};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::factory::{Factory, Inner, RequestError};

/// How long finishing a sign-in waits for the provider to say what a new
/// key has to spend.
const CREDIT_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

pub(crate) struct Flow {
    /// Tells a finished sign-in apart from a newer one that replaced it.
    generation: u64,
    pub(crate) view: v1::LoginFlow,
    answers: mpsc::UnboundedSender<String>,
    cancel: CancellationToken,
}

struct Interaction {
    factory: Arc<Factory>,
    generation: u64,
    answers: tokio::sync::Mutex<mpsc::UnboundedReceiver<String>>,
    cancel: CancellationToken,
    /// A key from the vault that answers the sign-in's question for one,
    /// once, without showing it (`Factory::start_login_with_key`).
    key: std::sync::Mutex<Option<zeroize::Zeroizing<String>>>,
}

impl Factory {
    /// Starts signing in, replacing any sign-in in progress: to another
    /// account of the provider with `add_account`, else in place of its
    /// first (unless it's one already signed in).
    pub async fn start_login(self: &Arc<Self>, provider_id: &str, method_id: &str, add_account: bool) -> Result<(), RequestError> {
        let by = crate::sign_in_origins::by_asker(self, Some(&crate::grants::Asker::Owner));
        self.begin_login(provider_id, method_id, add_account, None, by)
    }

    /// `start_login`, asked for by `by` (a principal, as text), whom the
    /// account it adds is kept as added by (`crate::sign_in_origins`).
    pub(crate) async fn start_login_by(
        self: &Arc<Self>,
        provider_id: &str,
        method_id: &str,
        add_account: bool,
        by: String,
    ) -> Result<(), RequestError> {
        self.begin_login(provider_id, method_id, add_account, None, by)
    }

    /// Tests: `start_login`, asked for by `by`.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub async fn start_login_as_for_tests(
        self: &Arc<Self>,
        provider_id: &str,
        method_id: &str,
        add_account: bool,
        by: &claktory_link::Principal,
    ) -> Result<(), RequestError> {
        self.begin_login(provider_id, method_id, add_account, None, by.to_string())
    }

    /// Starts signing in as `start_login` does, with a key the person
    /// approved from the vault answering its question for one
    /// (`crate::provider_requests`).
    pub(crate) async fn start_login_with_key(
        self: &Arc<Self>,
        provider_id: &str,
        method_id: &str,
        add_account: bool,
        key: zeroize::Zeroizing<String>,
    ) -> Result<(), RequestError> {
        let by = crate::sign_in_origins::by_owner(self);
        self.begin_login(provider_id, method_id, add_account, Some(key), by)
    }

    fn begin_login(
        self: &Arc<Self>,
        provider_id: &str,
        method_id: &str,
        add_account: bool,
        key: Option<zeroize::Zeroizing<String>>,
        by: String,
    ) -> Result<(), RequestError> {
        let providers = self.lock().providers.clone();
        let Some(provider) = providers.iter().find(|provider| provider.id == provider_id) else {
            return Err(RequestError::UnknownProvider(provider_id.to_owned()));
        };
        if !provider.methods.iter().any(|method| method.id == method_id) {
            return Err(RequestError::UnknownLoginMethod { provider: provider.name.clone(), method: method_id.to_owned() });
        }
        if let Some(why) = crate::feed::settings::sign_in_refused(&crate::feed::settings::rules(self), provider, method_id) {
            return Err(RequestError::Organization(why));
        }
        let before: Vec<(String, String)> = provider.accounts.iter().map(|account| (account.id.clone(), account.label.clone())).collect();
        let (answers, receiver) = mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        let generation = {
            let mut inner = self.lock();
            if let Some(previous) = inner.login.take() {
                previous.cancel.cancel();
            }
            inner.login_generation += 1;
            let generation = inner.login_generation;
            let view = v1::LoginFlow { provider_id: provider_id.to_owned(), method_id: method_id.to_owned(), ..Default::default() };
            inner.login = Some(Flow { generation, view, answers, cancel: cancel.clone() });
            self.broadcast_workspace(&inner);
            generation
        };
        let key = std::sync::Mutex::new(key);
        let interaction = Interaction { factory: self.clone(), generation, answers: tokio::sync::Mutex::new(receiver), cancel, key };
        let factory = self.clone();
        let (provider_id, method_id) = (provider_id.to_owned(), method_id.to_owned());
        let started = crate::transcript::now_ms();
        tokio::spawn(async move {
            let outcome = factory.models.login(&provider_id, &method_id, &interaction, add_account).await;
            let how = crate::provider_requests::SignedIn::of(&outcome);
            factory.finish_login(generation, &provider_id, &before, outcome, &by).await;
            // An agent's request it was for ends with it.
            crate::provider_requests::sign_in_ended(&factory, &provider_id, started, &how);
        });
        Ok(())
    }

    pub fn answer_login(&self, text: &str) -> Result<(), RequestError> {
        let inner = self.lock();
        let Some(flow) = inner.login.as_ref().filter(|flow| flow.view.prompt.is_some()) else {
            return Err(RequestError::NoLoginQuestion);
        };
        // The receiver lives as long as the sign-in; a closed one means it just ended.
        flow.answers.send(text.trim().to_owned()).map_err(|_| RequestError::NoLoginQuestion)
    }

    /// Cancels the sign-in in progress, or dismisses a failed one.
    pub fn cancel_login(&self) {
        let mut inner = self.lock();
        if let Some(flow) = inner.login.take() {
            flow.cancel.cancel();
            self.broadcast_workspace(&inner);
        }
    }

    /// Signs out of one of a provider's accounts; an empty `account_id`, all.
    pub async fn sign_out(&self, provider_id: &str, account_id: &str) -> Result<(), RequestError> {
        self.known_account(provider_id, account_id)?;
        self.not_a_seat(provider_id, account_id)?;
        let seats: Vec<String> = crate::seats::member::seats(self)
            .into_iter()
            .filter(|(_, provider, _, _)| provider == provider_id)
            .map(|(_, _, account, _)| account)
            .collect();
        if account_id.is_empty() && !seats.is_empty() {
            // All of the provider's accounts but the seats the organization
            // assigned, which stay.
            let theirs: Vec<String> = {
                let inner = self.lock();
                let provider = inner.providers.iter().find(|provider| provider.id == provider_id);
                provider
                    .map(|provider| provider.accounts.iter().map(|account| account.id.clone()).filter(|id| !seats.contains(id)).collect())
            }
            .unwrap_or_default();
            for account in theirs {
                self.models.logout(provider_id, &account).await?;
                crate::sign_in_origins::signed_out(self, provider_id, &account);
            }
            self.refresh_models().await;
            self.accounts_changed(provider_id, false);
            return Ok(());
        }
        self.models.logout(provider_id, account_id).await?;
        crate::sign_in_origins::signed_out(self, provider_id, account_id);
        self.refresh_models().await;
        self.accounts_changed(provider_id, false);
        Ok(())
    }

    /// Moves one of a provider's accounts to `position` (0 is first) in the
    /// order requests try them.
    pub async fn move_account(&self, provider_id: &str, account_id: &str, position: u32) -> Result<(), RequestError> {
        self.known_account(provider_id, account_id)?;
        if account_id.is_empty() {
            return Err(RequestError::Empty("account_id"));
        }
        self.models.move_account(provider_id, account_id, usize::try_from(position).unwrap_or(usize::MAX)).await?;
        self.refresh_models().await;
        self.accounts_changed(provider_id, false);
        Ok(())
    }

    /// Renames one of a provider's accounts and, with `retry`, tries a key
    /// out of credit again.
    pub async fn update_account(&self, provider_id: &str, account_id: &str, label: Option<&str>, retry: bool) -> Result<(), RequestError> {
        self.known_account(provider_id, account_id)?;
        if account_id.is_empty() {
            return Err(RequestError::Empty("account_id"));
        }
        if label.is_some() {
            self.not_a_seat(provider_id, account_id)?;
        }
        self.models.update_account(provider_id, account_id, label, retry).await?;
        self.refresh_models().await;
        self.accounts_changed(provider_id, false);
        Ok(())
    }

    /// Fails for a seat the organization assigned (`crate::seats::member`):
    /// nobody here signs it out or renames it.
    fn not_a_seat(&self, provider_id: &str, account_id: &str) -> Result<(), RequestError> {
        if account_id.is_empty() || !crate::seats::member::is_seat(self, provider_id, account_id) {
            return Ok(());
        }
        let org = self.feed.in_force().map(|in_force| in_force.here.org_name.trim().to_owned()).filter(|name| !name.is_empty());
        let org = org.unwrap_or_else(|| "Your organization".to_owned());
        let message = format!("{org} assigned this account to this Claktory, so you can't sign it out or rename it here.");
        Err(RequestError::Provider(factory_agent::Error::Models { code: "assigned", message }))
    }

    /// Fails unless the provider exists and, when `account_id` isn't empty,
    /// has that account.
    pub(crate) fn known_account(&self, provider_id: &str, account_id: &str) -> Result<(), RequestError> {
        let inner = self.lock();
        let Some(provider) = inner.providers.iter().find(|provider| provider.id == provider_id) else {
            return Err(RequestError::UnknownProvider(provider_id.to_owned()));
        };
        if !account_id.is_empty() && !provider.accounts.iter().any(|account| account.id == account_id) {
            return Err(RequestError::UnknownAccount { provider: provider.name.clone(), account: account_id.to_owned() });
        }
        Ok(())
    }

    /// A provider's accounts changed (signed in or out of, moved, renamed,
    /// a key tried again): agents waiting out its usage ask again now,
    /// whatever the providers listing shows. Signing in to an account again
    /// forgets its limits, Fable's too, which the listing doesn't carry, so
    /// it can look the same. An agent whose accounts are
    /// still all spent asks nothing and waits on. With `read`, its usage and
    /// plan are read again now (a plan upgraded before signing in again).
    pub(crate) fn accounts_changed(&self, provider_id: &str, read: bool) {
        if read {
            self.usage_reread.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(provider_id.to_owned());
            self.usage_wake.notify_one();
        }
        self.capacity_changed();
    }

    async fn finish_login(&self, generation: u64, provider_id: &str, before: &[(String, String)], outcome: Result<(), Error>, by: &str) {
        match outcome {
            Ok(()) => {
                // The new credential changes which providers and models are available.
                self.refresh_models().await;
                // Who added the accounts it added.
                let added: Vec<String> = {
                    let inner = self.lock();
                    let accounts =
                        inner.providers.iter().find(|provider| provider.id == provider_id).map(|provider| provider.accounts.clone());
                    accounts
                        .unwrap_or_default()
                        .into_iter()
                        .map(|account| account.id)
                        .filter(|id| !before.iter().any(|(known, _)| known == id))
                        .collect()
                };
                for account in &added {
                    crate::sign_in_origins::signed_in(self, provider_id, account, by);
                }
                if !added.is_empty() {
                    self.refresh_models().await;
                }
                if let Some(why) = crate::feed::settings::undo_refused(self, provider_id, before).await {
                    self.update_flow(generation, |view| {
                        view.prompt = None;
                        view.error = why;
                    });
                    return;
                }
                // What a new key has to spend, before the sign-in shows as
                // done, so the step can say when it has none; a provider slow
                // to say keeps the person waiting no longer than `CREDIT_WAIT`,
                // and it's read again later.
                if self.models.reads_credit(provider_id) {
                    let name = self.lock().providers.iter().find(|known| known.id == provider_id).map(|known| known.name.clone());
                    let name = name.unwrap_or_else(|| provider_id.to_owned());
                    self.update_flow(generation, |view| view.progress = format!("Asking {name} what this key can spend…"));
                }
                let credit = self.read_provider_credit(provider_id);
                if tokio::time::timeout(CREDIT_WAIT, credit).await.is_err() {
                    tracing::info!(provider = provider_id, "a new key's credit took too long to read; the sign-in finishes without it");
                }
                self.accounts_changed(provider_id, true);
                let mut inner = self.lock();
                if inner.login.as_ref().is_some_and(|flow| flow.generation == generation) {
                    inner.login = None;
                    self.broadcast_workspace(&inner);
                }
            }
            // Cancelled or replaced: whoever did that already updated the flow.
            Err(Error::Aborted) => {}
            Err(error) => {
                tracing::warn!(%error, "sign-in failed");
                self.update_flow(generation, |view| {
                    view.prompt = None;
                    view.error = error.to_string();
                });
            }
        }
    }

    fn update_flow(&self, generation: u64, change: impl FnOnce(&mut v1::LoginFlow)) {
        let mut inner = self.lock();
        let Inner { login: Some(flow), .. } = &mut *inner else { return };
        if flow.generation != generation {
            return;
        }
        change(&mut flow.view);
        self.broadcast_workspace(&inner);
    }
}

impl AuthInteraction for Interaction {
    fn prompt<'a>(&'a self, prompt: AuthPrompt) -> AuthFuture<'a, Result<String, Error>> {
        Box::pin(async move {
            if matches!(prompt, AuthPrompt::Secret { .. }) {
                let key = self.key.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
                if let Some(key) = key {
                    return Ok(key.as_str().to_owned());
                }
            }
            let question = question(prompt);
            self.factory.update_flow(self.generation, |view| view.prompt = Some(question));
            let mut answers = self.answers.lock().await;
            let answer = tokio::select! {
                answer = answers.recv() => answer,
                () = self.cancel.cancelled() => None,
            };
            self.factory.update_flow(self.generation, |view| view.prompt = None);
            answer.ok_or(Error::Aborted)
        })
    }

    fn notify(&self, event: AuthEvent) {
        self.factory.update_flow(self.generation, |view| match event {
            AuthEvent::AuthUrl { url, instructions } => {
                view.url = url;
                view.instructions = instructions.unwrap_or_default();
            }
            AuthEvent::DeviceCode { user_code, verification_uri, .. } => {
                view.user_code = user_code;
                view.verification_url = verification_uri;
            }
            AuthEvent::Info { message, links } => {
                let mut text = message;
                for link in links {
                    text.push('\n');
                    text.push_str(&link.url);
                }
                view.progress = text;
            }
            AuthEvent::Progress { message } => view.progress = message,
        });
    }

    fn cancel(&self) -> CancellationToken {
        self.cancel.clone()
    }
}

fn question(prompt: AuthPrompt) -> v1::LoginPrompt {
    let (kind, message, placeholder, choices) = match prompt {
        AuthPrompt::Text { message, placeholder } => (LoginPromptKind::Text, message, placeholder, Vec::new()),
        AuthPrompt::Secret { message, placeholder } => (LoginPromptKind::Secret, message, placeholder, Vec::new()),
        AuthPrompt::ManualCode { message, placeholder } => (LoginPromptKind::Code, message, placeholder, Vec::new()),
        AuthPrompt::Select { message, options } => (LoginPromptKind::Select, message, None, options),
    };
    let mut options = Vec::new();
    for choice in choices {
        options.push(v1::LoginOption { id: choice.id, label: choice.label });
    }
    v1::LoginPrompt { kind: kind.into(), message, placeholder: placeholder.unwrap_or_default(), options }
}
