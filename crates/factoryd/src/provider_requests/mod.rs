//! An admin agent asks the person about their model providers, on a card in
//! its conversation (`v1::ProviderRequest`) that does nothing until they
//! approve it (DecideProviderRequest):
//! - USE_RESET (models_use_reset): use one of a subscription's usage resets.
//! - CONTINUE_METERED (models_set, for an agent waiting on a usage limit,
//!   onto a provider that bills per use): continue it there, kept as a
//!   switch that goes back by itself once its own provider has room.
//! - SIGN_IN and RECONNECT (providers_sign_in): sign in to a provider, or
//!   again to an account it stopped taking. Approving starts nothing here:
//!   the approving device gets ProviderSignInStart and goes through the
//!   sign-in itself, so its address, code and questions stay there. For an
//!   API key the vault keeps, Claktory signs in with it instead.
//! - REMOVE (providers_remove): sign out of an account.
//!
//! Who may ask: admin agents (`may_ask`). `ask` is the one place an agent's
//! ask becomes a card, so whatever let one act without a card would decide
//! there. A card's digest binds the approval to what it shows and to what it
//! can't (`Bound`); at approval everything is worked out again, and if
//! anything differs, the card shows what it is now and the approval is
//! refused. The asker is told how it ended: for a sign-in, only that it
//! signed in, was cancelled or failed, never its details.

pub(crate) mod reads;

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use factory_agent::ToolResult;
use factory_protocol::v1::{self, ProviderRequestKind as Kind, ProviderRequestState as State};
use prost::Message as _;
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest as _, Sha256};

use crate::factory::{Factory, Inner, RequestError, host_event};
use crate::store::Store;
use crate::transcript::now_ms;

pub(crate) const SCHEMA: &str = "
-- Admin agents' requests about the person's model providers (usage
-- resets, continuing on a provider that bills per use, signing in and
-- removing accounts): the card in the asker's conversation.
CREATE TABLE provider_requests (
    id TEXT PRIMARY KEY,
    -- The agent that asked, whose conversation shows it.
    agent TEXT NOT NULL,
    -- v1.ProviderRequestKind's number.
    kind INTEGER NOT NULL,
    -- The provider it's about.
    provider TEXT NOT NULL,
    -- JSON: what was asked, enough to work the card out again (`Asked`).
    asked TEXT NOT NULL,
    -- The card as shown (v1.ProviderRequest, protobuf), pending.
    card BLOB NOT NULL,
    -- JSON: what binds it beyond the card (`Bound`).
    bound TEXT NOT NULL DEFAULT '{}',
    -- pending, approved (under way), done, declined, failed, replaced, or
    -- cleared (/clear closed it unseen; shown as declined)
    state TEXT NOT NULL,
    created INTEGER NOT NULL,
    decided INTEGER,
    comment TEXT NOT NULL DEFAULT '',
    error TEXT NOT NULL DEFAULT '',
    replied INTEGER NOT NULL DEFAULT 0,
    -- Approved: the device's name it was approved on.
    device TEXT NOT NULL DEFAULT '',
    -- Done: what came of it.
    outcome TEXT NOT NULL DEFAULT ''
);
CREATE INDEX provider_requests_by_agent ON provider_requests (agent, created);
";

pub(crate) const RESET_TOOL: &str = "models_use_reset";
pub(crate) const RESET: &str = "Ask the person to use one of a subscription's usage resets, in a request in your conversation: it shows the account, the reset, how many are left and whether the provider says it can be used now, with your reason. Nothing is used unless they approve it; you're told what the provider answered. provider: its id or name. account: as providers_list names it. reset: its name, such as \"5-hour reset\" (left out when the account has only one kind). reason: why now, in a sentence. Admin agents only.";
pub(crate) const SIGN_IN_TOOL: &str = "providers_sign_in";
pub(crate) const SIGN_IN: &str = "Ask the person to sign in to a model provider, in a request in your conversation, or to sign in again to an account that needs it (providers_list says which). Approving it starts the sign-in on the device they approve it on, where they go through it themselves; you're told only whether it signed in, was cancelled or failed. provider: its id or name. method: \"subscription\" or \"api_key\" (left out when the provider has one way, or for an account signed in again). account: the account to sign in to again, as providers_list names it; left out to add one. secret: with \"api_key\", a vault secret holding the key, by name, which Claktory signs in with once they approve (never a website's login, and never a key itself); variable: the secret's variable holding the key, when it has several. reason: why, in a sentence. Admin agents only.";
pub(crate) const REMOVE_TOOL: &str = "providers_remove";
pub(crate) const REMOVE: &str = "Ask the person to remove one of a provider's accounts (sign out of it), in a request in your conversation: it shows the account, the agents and chats on that provider and which account each goes on with. Nothing is removed unless they approve it; you're told how it went. provider: its id or name. account: as providers_list names it. reason: why, in a sentence. Admin agents only.";

/// The tools whose result can be such a card; models_set opens
/// CONTINUE_METERED.
const TOOLS: [&str; 5] = [RESET_TOOL, SIGN_IN_TOOL, REMOVE_TOOL, "models_set", "extension_call"];

/// The longest reason a card shows.
const MAX_REASON: usize = 500;

/// How long an approved sign-in waits to start on the approving device.
const START_WAIT: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// What an agent asked for, as kept: enough to work the card out again. The
/// provider and account are kept by id once the first card names them.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Asked {
    asker: String,
    kind: i32,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    provider: String,
    #[serde(default)]
    account: String,
    /// USE_RESET: the reset's id, or its label when it has none.
    #[serde(default)]
    reset: String,
    /// CONTINUE_METERED: the agent waiting, and the model and effort.
    #[serde(default)]
    agent: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    effort: String,
    /// SIGN_IN, RECONNECT: how, as asked.
    #[serde(default)]
    method: String,
    /// SIGN_IN: the vault secret holding the key, by name, and the
    /// variable whose value it is.
    #[serde(default)]
    secret: String,
    #[serde(default)]
    variable: String,
}

impl Asked {
    fn kind(&self) -> Kind {
        Kind::try_from(self.kind).unwrap_or(Kind::Unspecified)
    }
}

/// What binds an approval beyond what the card shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Bound {
    /// SIGN_IN with a vault secret: its id and version, so a secret renamed
    /// over it, or given a new value, isn't what was approved.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    secret_id: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    secret_version: u32,
    /// CONTINUE_METERED: the provider the agent waits on.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    waits_on: String,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

struct Row {
    asked: Asked,
    card: v1::ProviderRequest,
    bound: Bound,
    state: String,
    decided: Option<i64>,
    comment: String,
    error: String,
    replied: bool,
    device: String,
    outcome: String,
}

const COLUMNS: &str = "id, agent, asked, card, bound, state, decided, comment, error, replied, device, outcome";

impl Row {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
        let asked: String = row.get(2)?;
        let card: Vec<u8> = row.get(3)?;
        let bound: String = row.get(4)?;
        let mut asked: Asked = serde_json::from_str(&asked).unwrap_or_default();
        asked.asker = row.get(1)?;
        Ok(Row {
            asked,
            card: v1::ProviderRequest::decode(card.as_slice()).unwrap_or_default(),
            bound: serde_json::from_str(&bound).unwrap_or_default(),
            state: row.get(5)?,
            decided: row.get(6)?,
            comment: row.get(7)?,
            error: row.get(8)?,
            replied: row.get(9)?,
            device: row.get(10)?,
            outcome: row.get(11)?,
        })
    }

    fn state(&self) -> State {
        state_of(&self.state)
    }

    /// The card as it is now.
    fn to_proto(&self) -> v1::ProviderRequest {
        v1::ProviderRequest {
            state: self.state().into(),
            decided_ms: self.decided.unwrap_or_default(),
            comment: self.comment.clone(),
            error: self.error.clone(),
            replied: self.replied,
            device: self.device.clone(),
            outcome: self.outcome.clone(),
            ..self.card.clone()
        }
    }
}

/// A state as kept, as the card shows it.
pub(crate) fn state_of(word: &str) -> State {
    match word {
        "pending" => State::Pending,
        "approved" => State::Approved,
        "done" => State::Done,
        "failed" => State::Failed,
        "replaced" => State::Replaced,
        _ => State::Declined,
    }
}

fn row(store: &Store, id: &str) -> Option<Row> {
    store.db().query_row(&format!("SELECT {COLUMNS} FROM provider_requests WHERE id = ?1"), [id], Row::read).optional().ok().flatten()
}

/// What the card shows of the request: everything but how it went.
fn shown_part(card: &v1::ProviderRequest) -> v1::ProviderRequest {
    v1::ProviderRequest {
        state: 0,
        error: String::new(),
        created_ms: 0,
        decided_ms: 0,
        comment: String::new(),
        digest: String::new(),
        replied: false,
        device: String::new(),
        outcome: String::new(),
        ..card.clone()
    }
}

/// What an approval binds to: everything the card shows of the request,
/// and `bound`; hex SHA-256.
fn digest(card: &v1::ProviderRequest, bound: &Bound) -> String {
    let mut hash = Sha256::new();
    hash.update(shown_part(card).encode_to_vec());
    hash.update(serde_json::to_vec(bound).unwrap_or_default());
    crate::encoding::hex(&hash.finalize())
}

/// Whether `agent` may ask about the person's providers: admin agents only.
pub(crate) fn may_ask(factory: &Factory, agent: &str) -> Result<(), String> {
    let inner = factory.lock();
    let asking = inner.config.agent(agent).ok_or("You're no longer in this Claktory.")?;
    if !crate::proposals::is_admin(asking) {
        let person = inner.config.person();
        return Err(format!("Only an admin agent can do this. Ask an admin agent, or {person}, who does it in Settings → Providers."));
    }
    Ok(())
}

/// Whether `agent` is offered these tools and the reads.
pub(crate) fn offered(factory: &Factory, agent: &str) -> bool {
    may_ask(factory, agent).is_ok()
}

fn provider_of(model: &str) -> &str {
    model.split('/').next().unwrap_or_default()
}

/// The accounts of `provider` that could take an agent's requests and bill
/// per use (`reads::metered`), as shown; a provider signed in with no
/// account listed is a key Claktory can't see into, which counts.
fn metered_serving(inner: &Inner, provider: &v1::Provider) -> Vec<String> {
    if provider.accounts.is_empty() {
        return if provider.signed_in_with.is_empty() { Vec::new() } else { vec![format!("{}'s key from Claktory's environment", provider.name)] };
    }
    provider
        .accounts
        .iter()
        .filter(|account| !account.sign_in_again && !account.out_of_credit && reads::metered(inner, provider, account))
        .map(|account| reads::agents_label(provider, account))
        .collect()
}

/// Whether putting `agent` on `model` needs the person's approval on a card
/// (CONTINUE_METERED) rather than models_set's change: it waits on a usage
/// limit, and an account that would serve it there bills per use. The one
/// place models_set decides it.
pub(crate) fn continue_needs_card(inner: &Inner, agent: &str, model: &str) -> bool {
    let waiting = inner.agents.get(agent).is_some_and(|runtime| runtime.usage_wait.is_some());
    waiting && inner.providers.iter().find(|provider| provider.id == provider_of(model)).is_some_and(|provider| !metered_serving(inner, provider).is_empty())
}

/// How a sign-in method is named: "subscription" for the provider's own
/// sign-in, "api_key" for a key, or a method's id or label.
fn method_of(provider: &v1::Provider, named: &str) -> Result<String, String> {
    let named = named.trim().to_lowercase();
    let wanted = match named.as_str() {
        "subscription" | "account" | "oauth" | "sign in" => "oauth",
        "api_key" | "api key" | "key" => "api_key",
        other => other,
    };
    if wanted.is_empty() {
        return match provider.methods.as_slice() {
            [one] => Ok(one.id.clone()),
            _ => Err(format!("{} signs in by subscription or by API key: say which in method.", provider.name)),
        };
    }
    let found = provider.methods.iter().find(|method| method.id == wanted || method.label.eq_ignore_ascii_case(wanted));
    found.map(|method| method.id.clone()).ok_or_else(|| {
        let ways: Vec<&str> = provider.methods.iter().map(|method| method.label.as_str()).collect();
        format!("{} doesn't sign in that way: its ways are {}.", provider.name, ways.join(", "))
    })
}

/// A vault secret a provider's key may be taken from, as it is now.
struct KeySecret {
    id: String,
    name: String,
    version: u32,
    /// The variable whose value is the key.
    variable: String,
    /// The agents it's given to, by id.
    given_to: Vec<String>,
}

/// The vault secret `name` names, to sign in to a provider with: only a
/// plain secret, never a website's login, one filled into sites or a
/// connected service's, so a site's password is never sent to a provider
/// as a key; and its one variable, or the one `variable` names.
fn key_secret(factory: &Factory, name: &str, variable: &str) -> Result<KeySecret, String> {
    let state = factory.vault.state(|_, _| false);
    if !state.unlocked {
        return Err("The vault is locked, so its secrets can't be named now.".to_owned());
    }
    let name = name.trim();
    let secret = state.secrets.iter().find(|secret| secret.name == name).ok_or_else(|| format!("There's no secret named {name} in the vault."))?;
    if !secret.sites.is_empty() || secret.grants.iter().any(|grant| grant.fill_only) {
        return Err(format!("{name} is a login for websites: only a secret holding an API key can sign in to a provider."));
    }
    if secret.connection.is_some() {
        return Err(format!("{name} is a connected service's: only a secret holding an API key can sign in to a provider."));
    }
    let plain: Vec<&str> = secret.variables.iter().filter(|known| !known.file).map(|known| known.name.as_str()).collect();
    let variable = match (variable.trim(), plain.as_slice()) {
        ("", [one]) => (*one).to_owned(),
        ("", []) => return Err(format!("{name} holds no key to sign in with.")),
        ("", several) => return Err(format!("{name} holds several values ({}): name the key's in variable.", several.join(", "))),
        (wanted, plain) if plain.contains(&wanted) => wanted.to_owned(),
        (wanted, _) => return Err(format!("{name} has no variable {wanted} holding a key.")),
    };
    let given_to = secret.grants.iter().map(|grant| grant.agent_id.clone()).collect();
    Ok(KeySecret { id: secret.id.clone(), name: secret.name.clone(), version: secret.version, variable, given_to })
}

/// Works out the card for what was asked, as things are now; why it can't
/// be asked, for the agent, when it can't.
fn work_out(factory: &Factory, asked: &Asked) -> Result<(v1::ProviderRequest, Bound), String> {
    may_ask(factory, &asked.asker)?;
    let base = v1::ProviderRequest { kind: asked.kind, asker_id: asked.asker.clone(), reason: asked.reason.clone(), ..Default::default() };
    match asked.kind() {
        Kind::UseReset => {
            let inner = factory.lock();
            let provider = reads::provider_named(&inner.providers, &asked.provider)?;
            let account = reads::account_named(provider, &asked.account)?;
            let label = reads::agents_label(provider, account);
            let resets = inner.usage.get(&(provider.id.clone(), account.id.clone())).map(|usage| usage.resets.clone()).unwrap_or_default();
            let wanted = asked.reset.trim();
            let reset = match (wanted, resets.as_slice()) {
                (_, []) => return Err(format!("{label} on {} has no usage resets left, as its usage was last read.", provider.name)),
                ("", [one]) => one.clone(),
                ("", several) => {
                    let names: Vec<&str> = several.iter().map(|reset| reset.label.as_str()).collect();
                    return Err(format!("{label} has several kinds of reset: {}. Name one in reset.", names.join(", ")));
                }
                (wanted, all) => {
                    let found = all.iter().find(|reset| (!reset.id.is_empty() && reset.id == wanted) || reset.label.eq_ignore_ascii_case(wanted));
                    let names = || all.iter().map(|reset| reset.label.as_str()).collect::<Vec<_>>().join(", ");
                    found.cloned().ok_or_else(|| format!("{label} has no reset \"{wanted}\": its resets are {}.", names()))?
                }
            };
            let card = v1::ProviderRequest {
                provider_id: provider.id.clone(),
                provider_name: provider.name.clone(),
                account_id: account.id.clone(),
                account_label: label,
                reset: Some(reset),
                ..base
            };
            Ok((card, Bound::default()))
        }
        Kind::ContinueMetered => {
            let price = factory.models.resolve(&asked.model).map(|model| (model.cost.input, model.cost.output)).unwrap_or_default();
            let inner = factory.lock();
            let agent = inner.config.agent(&asked.agent).ok_or("That agent isn't in this Claktory any more.")?;
            let Some(wait) = inner.agents.get(&agent.id).and_then(|runtime| runtime.usage_wait.as_ref()) else {
                return Err(format!("{} isn't waiting on a usage limit any more.", agent.name));
            };
            let model = inner.models.iter().find(|model| model.id == asked.model).ok_or_else(|| format!("{} isn't available now.", asked.model))?;
            let provider = inner.providers.iter().find(|provider| provider.id == provider_of(&model.id)).ok_or("Its provider is gone.")?;
            let card = v1::ProviderRequest {
                provider_id: provider.id.clone(),
                provider_name: provider.name.clone(),
                agent_id: agent.id.clone(),
                agent_name: agent.name.clone(),
                model_from: agent.model.clone(),
                model_to: model.id.clone(),
                model_to_name: model.name.clone(),
                effort_to: asked.effort.clone(),
                metered_accounts: metered_serving(&inner, provider),
                price_input: price.0,
                price_output: price.1,
                ..base
            };
            Ok((card, Bound { waits_on: wait.provider.clone(), ..Bound::default() }))
        }
        Kind::SignIn | Kind::Reconnect => {
            let secret = match asked.secret.trim() {
                "" => None,
                name => Some(key_secret(factory, name, &asked.variable)?),
            };
            let inner = factory.lock();
            let provider = reads::provider_named(&inner.providers, &asked.provider)?;
            let mut card = v1::ProviderRequest { provider_id: provider.id.clone(), provider_name: provider.name.clone(), ..base };
            if asked.account.trim().is_empty() {
                card.kind = Kind::SignIn.into();
                card.method_id = method_of(provider, &asked.method)?;
                // Never in place of an account signed in: that would sign
                // out of it, which is providers_remove's to ask.
                card.add_account = !provider.accounts.is_empty();
            } else {
                let account = reads::account_named(provider, &asked.account)?;
                let label = reads::agents_label(provider, account);
                if !account.sign_in_again {
                    return Err(format!(
                        "{label} on {} doesn't need signing in again: providers_list shows each account's state. To add another account, leave account out.",
                        provider.name
                    ));
                }
                card.kind = Kind::Reconnect.into();
                card.method_id = match asked.method.trim() {
                    "" if !account.method_id.is_empty() => account.method_id.clone(),
                    named => method_of(provider, named)?,
                };
                card.add_account = true;
                card.account_id = account.id.clone();
                card.account_label = label;
            }
            let mut bound = Bound::default();
            if let Some(secret) = secret {
                if card.method_id != "api_key" {
                    return Err("A secret goes only with method \"api_key\": a subscription's sign-in is the person's, on their device.".to_owned());
                }
                let mut names: Vec<String> =
                    secret.given_to.iter().map(|id| inner.config.agent(id).map_or_else(|| id.clone(), |agent| agent.name.clone())).collect();
                names.sort();
                let given = match names.as_slice() {
                    [] => "It's given to no agent.".to_owned(),
                    [one] => format!("Given to {one}."),
                    [rest @ .., last] => format!("Given to {} and {last}.", rest.join(", ")),
                };
                card.secret_notice = format!(
                    "Claktory signs in to {} with {} ({}): its value is sent to {}. {given}",
                    provider.name, secret.name, secret.variable, provider.name
                );
                card.secret_name = secret.name;
                card.secret_variable = secret.variable;
                bound.secret_id = secret.id;
                bound.secret_version = secret.version;
            }
            Ok((card, bound))
        }
        Kind::Remove => {
            let inner = factory.lock();
            let provider = reads::provider_named(&inner.providers, &asked.provider)?;
            let on_it = |id: &String| factory.chats.model_and_effort(id).is_some_and(|(model, _)| provider_of(&model) == provider.id);
            let chats = factory.chats.ids().iter().filter(|id| on_it(id)).count();
            let account = reads::account_named(provider, &asked.account)?;
            let label = reads::agents_label(provider, account);
            if !account.can_sign_out {
                return Err(format!("{label} is a key from Claktory's environment: it can't be removed here."));
            }
            let next = provider
                .accounts
                .iter()
                .find(|other| other.id != account.id && !other.sign_in_again && !other.out_of_credit)
                .map(|other| reads::agents_label(provider, other))
                .unwrap_or_default();
            let mut fallbacks: Vec<v1::ProviderFallback> = inner
                .config
                .agents
                .iter()
                .filter(|agent| provider_of(&agent.model) == provider.id)
                .map(|agent| v1::ProviderFallback { agent_id: agent.id.clone(), agent_name: agent.name.clone(), falls_back_to: next.clone() })
                .collect();
            fallbacks.sort_by(|a, b| a.agent_name.cmp(&b.agent_name));
            if chats > 0 {
                let name = if chats == 1 { "1 chat".to_owned() } else { format!("{chats} chats") };
                fallbacks.push(v1::ProviderFallback { agent_id: String::new(), agent_name: name, falls_back_to: next });
            }
            let card = v1::ProviderRequest {
                provider_id: provider.id.clone(),
                provider_name: provider.name.clone(),
                account_id: account.id.clone(),
                account_label: label,
                fallbacks,
                ..base
            };
            Ok((card, Bound::default()))
        }
        Kind::Unspecified => Err("There's no such request.".to_owned()),
    }
}

/// What was asked, pinned to what its first card named: the provider and
/// account by id, the reset by its id when it has one.
fn pinned(asked: Asked, card: &v1::ProviderRequest) -> Asked {
    let reset = card.reset.as_ref().map(|reset| if reset.id.is_empty() { reset.label.clone() } else { reset.id.clone() });
    Asked {
        kind: card.kind,
        provider: card.provider_id.clone(),
        account: card.account_id.clone(),
        reset: reset.unwrap_or(asked.reset.clone()),
        variable: if card.secret_variable.is_empty() { asked.variable.clone() } else { card.secret_variable.clone() },
        ..asked
    }
}

/// Keeps a new card for what was asked, replacing the asker's card of the
/// same kind that waits; the card, to show after the call, and the cards
/// it replaced.
fn keep(
    factory: &Factory,
    asked: &Asked,
    mut card: v1::ProviderRequest,
    bound: &Bound,
) -> Result<(v1::ProviderRequest, Vec<v1::ProviderRequest>), String> {
    card.id = format!("p{}", crate::encoding::hex(&crate::vault::crypto::random::<6>()));
    card.state = State::Pending.into();
    card.created_ms = now_ms();
    card.digest = digest(&card, bound);
    let replaced: Vec<String> = {
        let db = factory.store.db();
        let mut statement = db
            .prepare("SELECT id FROM provider_requests WHERE agent = ?1 AND kind = ?2 AND state = 'pending'")
            .map_err(|error| error.to_string())?;
        let ids = statement.query_map(params![asked.asker, card.kind], |row| row.get::<_, String>(0)).map_err(|error| error.to_string())?;
        ids.flatten().collect()
    };
    let replaced: Vec<v1::ProviderRequest> =
        replaced.into_iter().filter_map(|id| end(factory, &id, "replaced", "", "", false, "")).map(|row| row.card).collect();
    factory
        .store
        .db()
        .execute(
            "INSERT INTO provider_requests (id, agent, kind, provider, asked, card, bound, state, created)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending', ?8)",
            params![
                card.id,
                asked.asker,
                card.kind,
                card.provider_id,
                serde_json::to_string(asked).unwrap_or_default(),
                card.encode_to_vec(),
                serde_json::to_string(bound).unwrap_or_default(),
                card.created_ms,
            ],
        )
        .map_err(|error| format!("Couldn't keep the request: {error}"))?;
    Ok((card, replaced))
}

/// Words fit to show on the card: no control, format or bidi characters,
/// runs of spaces as one.
fn shown(text: &str) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control() && !crate::computers::shown_badly(*c)).collect();
    clean.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A model's price per million tokens, in words.
fn price(card: &v1::ProviderRequest) -> String {
    if card.price_input <= 0.0 && card.price_output <= 0.0 {
        return "Claktory doesn't know its price there".to_owned();
    }
    format!("${:.2} per million input tokens and ${:.2} per million output tokens", card.price_input, card.price_output)
}

/// The card's request in a few words, as the asker reads it.
fn about(card: &v1::ProviderRequest) -> String {
    match card.kind() {
        Kind::UseReset => {
            let reset = card.reset.as_ref().map_or("a reset", |reset| reset.label.as_str());
            format!("using the {reset} on {} ({})", card.account_label, card.provider_name)
        }
        Kind::ContinueMetered => format!("continuing {} on {}", card.agent_name, card.model_to),
        Kind::SignIn => format!("signing in to {}", card.provider_name),
        Kind::Reconnect => format!("signing in again to {} on {}", card.account_label, card.provider_name),
        Kind::Remove => format!("removing {} from {}", card.account_label, card.provider_name),
        Kind::Unspecified => "your request".to_owned(),
    }
}

/// This is where an agent's ask becomes a card, and so where anything that
/// let it act without one would decide.
async fn ask(factory: Arc<Factory>, asked: Asked) -> Result<ToolResult, String> {
    may_ask(&factory, &asked.asker)?;
    // Shown and kept: hidden as its writer reads it.
    let reason = shown(&factory.redaction_for(&asked.asker).redact(asked.reason.trim()));
    if reason.chars().count() > MAX_REASON {
        return Err(format!("That reason is too long: keep it to {MAX_REASON} characters."));
    }
    let asked = Asked { reason, ..asked };
    let (card, bound) = work_out(&factory, &asked)?;
    let asked = pinned(asked, &card);
    let (card, replaced) = keep(&factory, &asked, card, &bound)?;
    // Never at a sentence's start here: "Asked the person…".
    let person = factory.lock().config.person().to_owned();
    let mut text = match card.kind() {
        Kind::UseReset => {
            let left = card.reset.as_ref().map_or(0, |reset| reset.left);
            format!(
                "Asked {person} in a request in your conversation about {} ({left} left). Nothing is used unless {person} approves it; you're told what the provider answered.",
                about(&card)
            )
        }
        Kind::ContinueMetered => format!(
            "{} is waiting on a usage limit, and {} bills per use ({}), so this needs {person}'s approval: asked in a request in your conversation to continue it on {} ({}). Nothing changes unless {person} approves it; once its own provider has room again it goes back by itself. You're told how it went.",
            card.agent_name,
            card.provider_name,
            card.metered_accounts.join(", "),
            card.model_to,
            price(&card)
        ),
        Kind::SignIn | Kind::Reconnect => format!(
            "Asked {person} in a request in your conversation about {}. Only {person} signs in, on the device they approve it on; you're told whether it signed in, was cancelled or failed.",
            about(&card)
        ),
        Kind::Remove => format!(
            "Asked {person} in a request in your conversation about {}. Nothing is removed unless {person} approves it; you're told how it went.",
            about(&card)
        ),
        Kind::Unspecified => String::new(),
    };
    // One request of each kind waits at a time: the one this replaced won't
    // be answered, so say so here, where its promise was made.
    for old in &replaced {
        text.push_str(&format!(" It replaces your earlier request about {}, which no longer waits and won't be answered.", about(old)));
    }
    Ok(ToolResult::text(text, json!({ "provider_request": STANDARD.encode(card.encode_to_vec()) })))
}

/// models_use_reset's arguments.
#[derive(Deserialize)]
pub(crate) struct ResetArgs {
    provider: String,
    account: String,
    #[serde(default)]
    reset: String,
    #[serde(default)]
    reason: String,
}

/// models_use_reset.
pub(crate) async fn use_reset(factory: Arc<Factory>, asker: String, args: ResetArgs) -> Result<ToolResult, String> {
    let asked = Asked {
        asker,
        kind: Kind::UseReset.into(),
        reason: args.reason,
        provider: args.provider,
        account: args.account,
        reset: args.reset,
        ..Asked::default()
    };
    ask(factory, asked).await
}

/// providers_sign_in's arguments.
#[derive(Deserialize)]
pub(crate) struct SignInArgs {
    provider: String,
    #[serde(default)]
    method: String,
    #[serde(default)]
    account: String,
    #[serde(default)]
    secret: String,
    #[serde(default)]
    variable: String,
    #[serde(default)]
    reason: String,
}

/// providers_sign_in.
pub(crate) async fn sign_in(factory: Arc<Factory>, asker: String, args: SignInArgs) -> Result<ToolResult, String> {
    let kind = if args.account.trim().is_empty() { Kind::SignIn } else { Kind::Reconnect };
    let asked = Asked {
        asker,
        kind: kind.into(),
        reason: args.reason,
        provider: args.provider,
        account: args.account,
        method: args.method,
        secret: args.secret,
        variable: args.variable,
        ..Asked::default()
    };
    ask(factory, asked).await
}

/// providers_remove's arguments.
#[derive(Deserialize)]
pub(crate) struct RemoveArgs {
    provider: String,
    account: String,
    #[serde(default)]
    reason: String,
}

/// providers_remove.
pub(crate) async fn remove(factory: Arc<Factory>, asker: String, args: RemoveArgs) -> Result<ToolResult, String> {
    let asked =
        Asked { asker, kind: Kind::Remove.into(), reason: args.reason, provider: args.provider, account: args.account, ..Asked::default() };
    ask(factory, asked).await
}

/// models_set for an agent waiting on a usage limit onto a provider that
/// bills per use (`continue_needs_card`): a card instead of the change.
pub(crate) async fn ask_continue(
    factory: Arc<Factory>,
    asker: String,
    agent: String,
    model: String,
    effort: String,
    reason: String,
) -> Result<ToolResult, String> {
    if may_ask(&factory, &asker).is_err() {
        let (name, provider, person) = {
            let inner = factory.lock();
            let name = inner.config.agent(&agent).map(|agent| agent.name.clone()).unwrap_or_default();
            let id = provider_of(&model);
            let provider = inner.providers.iter().find(|provider| provider.id == id).map_or(id, |provider| provider.name.as_str()).to_owned();
            (name, provider, inner.config.person().to_owned())
        };
        return Err(format!(
            "{name} is waiting on a usage limit, and {provider} bills per use, so continuing it there needs {person}'s approval, which only an admin agent can ask for. Nothing was changed."
        ));
    }
    let asked = Asked { asker, kind: Kind::ContinueMetered.into(), reason, agent, model, effort, ..Asked::default() };
    ask(factory, asked).await
}

/// The card one of these tools' results shows (called directly, or
/// through extension_call), waiting; None for any other.
pub(crate) fn proposed(tool: &str, is_error: bool, details: &serde_json::Value) -> Option<v1::ProviderRequest> {
    if !TOOLS.contains(&tool) || is_error {
        return None;
    }
    let bytes = STANDARD.decode(details.get("provider_request")?.as_str()?).ok()?;
    v1::ProviderRequest::decode(bytes.as_slice()).ok()
}

/// Shows the agent's cards as they are in its just-loaded conversation.
pub(crate) fn restore(store: &Store, agent: &str, transcript: &mut crate::transcript::Transcript) -> rusqlite::Result<()> {
    let db = store.db();
    let mut statement = db.prepare(&format!("SELECT {COLUMNS} FROM provider_requests WHERE agent = ?1 ORDER BY created"))?;
    for row in statement.query_map([agent], Row::read)? {
        transcript.set_provider_request(row?.to_proto());
    }
    Ok(())
}

/// Whether a card of the agent's waits for the person.
pub(crate) fn pending_of(store: &Store, agent: &str) -> bool {
    store
        .db()
        .query_row("SELECT EXISTS (SELECT 1 FROM provider_requests WHERE agent = ?1 AND state = 'pending')", [agent], |row| row.get(0))
        .unwrap_or(false)
}

/// The agent's conversation was cleared: its waiting cards can't be seen
/// any more, so they close as 'cleared' (shown as declined; Needs
/// you's history lists them withdrawn, saying why from `closed`), without
/// telling it.
pub(crate) fn cleared(store: &Store, agent: &str) -> rusqlite::Result<()> {
    store.db().execute(
        "UPDATE provider_requests SET state = 'cleared', decided = ?2, closed = 'cleared' WHERE agent = ?1 AND state = 'pending'",
        params![agent, now_ms()],
    )?;
    Ok(())
}

/// The agent's conversation went back to before `since` (`crate::fork`):
/// its cards made since then close as /clear's do.
pub(crate) fn cleared_since(store: &Store, agent: &str, since: i64) -> rusqlite::Result<()> {
    store.db().execute(
        "UPDATE provider_requests SET state = 'cleared', decided = ?3, closed = 'went_back' WHERE agent = ?1 AND state = 'pending' AND created >= ?2",
        params![agent, since, now_ms()],
    )?;
    Ok(())
}

/// The agent is deleted: its cards go with its conversation.
pub(crate) fn forget(store: &Store, agent: &str) -> rusqlite::Result<()> {
    store.db().execute("DELETE FROM provider_requests WHERE agent = ?1", [agent])?;
    Ok(())
}

/// Shows a card as it is now in its asker's conversation.
fn reshow(factory: &Factory, row: &Row) {
    let mut inner = factory.lock();
    let entry = inner
        .agents
        .get_mut(&row.asked.asker)
        .and_then(|runtime| runtime.transcript.as_mut())
        .and_then(|transcript| transcript.set_provider_request(row.to_proto()));
    if let Some(entry) = entry {
        factory.send_change(&inner, &row.asked.asker, crate::transcript::Change::Entry(entry));
        // Whether it waits shows with the agent.
        factory.broadcast_workspace(&inner);
    }
}

/// Moves a card from `from` to `to` (a state as kept) with why it failed or
/// what came of it, shows it as it is now, and returns it; None if it
/// wasn't in `from`.
fn change(factory: &Factory, id: &str, from: &str, to: &str, error: &str, outcome: &str) -> Option<Row> {
    let changed = factory
        .store
        .db()
        .execute(
            "UPDATE provider_requests SET state = ?3, error = CASE WHEN ?4 = '' THEN error ELSE ?4 END,
             outcome = CASE WHEN ?5 = '' THEN outcome ELSE ?5 END WHERE id = ?1 AND state = ?2",
            params![id, from, to, error, outcome],
        )
        .unwrap_or(0);
    if changed == 0 {
        return None;
    }
    let row = row(&factory.store, id)?;
    reshow(factory, &row);
    Some(row)
}

/// Decides a waiting card (`state` as kept), shows it as it is now, and
/// returns it; None if it wasn't waiting.
fn end(factory: &Factory, id: &str, state: &str, comment: &str, error: &str, replied: bool, device: &str) -> Option<Row> {
    let changed = factory
        .store
        .db()
        .execute(
            "UPDATE provider_requests SET state = ?2, decided = ?3, comment = ?4, error = ?5, replied = ?6, device = ?7
             WHERE id = ?1 AND state = 'pending'",
            params![id, state, now_ms(), comment, error, replied, device],
        )
        .unwrap_or(0);
    if changed == 0 {
        return None;
    }
    let row = row(&factory.store, id)?;
    reshow(factory, &row);
    Some(row)
}

/// Claktory's sentence for History: "Rivet asked to sign in to OpenRouter".
pub(crate) fn title(card: &v1::ProviderRequest, names: &std::collections::HashMap<String, String>) -> String {
    let asker = names.get(&card.asker_id).cloned().unwrap_or_else(|| card.asker_id.clone());
    match card.kind() {
        Kind::UseReset => {
            let reset = card.reset.as_ref().map_or("a reset", |reset| reset.label.as_str());
            format!("{asker} asked to use the {reset} on {} ({})", card.account_label, card.provider_name)
        }
        Kind::ContinueMetered => {
            let agent = names.get(&card.agent_id).cloned().unwrap_or_else(|| card.agent_name.clone());
            format!("{asker} asked to continue {agent} on {}, which bills per use", card.provider_name)
        }
        Kind::SignIn => format!("{asker} asked to sign in to {}", card.provider_name),
        Kind::Reconnect => format!("{asker} asked to sign in again to {} on {}", card.account_label, card.provider_name),
        Kind::Remove => format!("{asker} asked to remove {} from {}", card.account_label, card.provider_name),
        Kind::Unspecified => format!("{asker} asked about a provider"),
    }
}

/// Tells the asker how it ended, in Claktory's words: declined, replied
/// to, done or failed.
fn tell(factory: &Arc<Factory>, row: &Row) {
    let person = factory.person_capitalized();
    let about = about(&row.card);
    let note = crate::decisions::note(&person, &row.comment);
    let (summary, text) = match row.state() {
        State::Declined if row.replied => {
            let summary = format!("{person} replied to your request about {about}");
            let text = format!("{summary}; nothing was done. They say:\n\n{}\n\nIf it still fits, ask again with that in mind.", row.comment);
            (summary, text)
        }
        State::Declined => {
            let summary = format!("{person} declined {about}");
            (summary.clone(), format!("{summary}. Nothing was done.{note}"))
        }
        State::Done => {
            let summary = format!("{person} approved {about}");
            let outcome = if row.outcome.is_empty() { "It's done.".to_owned() } else { row.outcome.clone() };
            (summary.clone(), format!("{summary}: {outcome}{note}"))
        }
        _ => {
            let summary = format!("{person} approved {about}, but it didn't go through");
            (summary.clone(), format!("{summary}: {}{note}", row.error))
        }
    };
    factory.deliver_event(&row.asked.asker, text, host_event(summary));
}

/// Moves an approved card on to how it ended, and tells the asker.
fn ended(factory: &Arc<Factory>, id: &str, result: Result<String, String>) {
    let row = match result {
        Ok(outcome) => change(factory, id, "approved", "done", "", &outcome),
        Err(why) => change(factory, id, "approved", "failed", &why, ""),
    };
    if let Some(row) = row {
        tell(factory, &row);
    }
}

/// One decision at a time.
static BUSY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// DecideProviderRequest: the person approves the card at `seq` on the
/// device `by` (its name and id), or declines or replies to it. An approved
/// sign-in without a vault secret answers with what that device starts.
pub(crate) async fn decide(
    factory: &Arc<Factory>,
    request: &v1::DecideProviderRequest,
    by: (&str, &str),
) -> Result<Option<v1::ProviderSignInStart>, RequestError> {
    let agent = request.agent_id.as_str();
    let comment = crate::decisions::comment(&request.comment)?;
    if request.reply && comment.is_empty() {
        return Err(RequestError::Proposal("Write a reply, or approve or decline it.".to_owned()));
    }
    factory.known_agent(agent)?;
    factory.ensure_loaded(agent).await?;
    let id = {
        let inner = factory.lock();
        let entry = inner
            .agents
            .get(agent)
            .and_then(|runtime| runtime.transcript.as_ref())
            .and_then(|transcript| transcript.entry(request.seq).cloned());
        match entry.and_then(|entry| entry.kind) {
            Some(v1::entry::Kind::ProviderRequest(card)) => card.id,
            _ => return Err(RequestError::Proposal("There's no such request in this conversation.".to_owned())),
        }
    };
    let _busy = BUSY.lock().await;
    let Some(found) = row(&factory.store, &id).filter(|row| row.asked.asker == agent) else {
        return Err(RequestError::Proposal("There's no such request.".to_owned()));
    };
    if found.state() != State::Pending {
        // Decided meanwhile: the card catches up.
        reshow(factory, &found);
        return Ok(None);
    }
    if !request.approve || request.reply {
        if let Some(row) = end(factory, &id, "declined", comment, "", request.reply, "") {
            tell(factory, &row);
        }
        return Ok(None);
    }
    if request.digest != found.card.digest {
        reshow(factory, &found);
        return Err(RequestError::Proposal("This changed since you read it. Look at it again.".to_owned()));
    }
    let (card, bound) = match work_out(factory, &found.asked) {
        Ok(worked) => worked,
        Err(why) => {
            if let Some(row) = end(factory, &id, "failed", comment, &why, false, by.0) {
                tell(factory, &row);
            }
            return Ok(None);
        }
    };
    let mut now = card;
    now.id = found.card.id.clone();
    now.state = State::Pending.into();
    now.created_ms = found.card.created_ms;
    now.digest = digest(&now, &bound);
    if now.digest != found.card.digest {
        factory.store.db().execute(
            "UPDATE provider_requests SET card = ?2, bound = ?3 WHERE id = ?1 AND state = 'pending'",
            params![id, now.encode_to_vec(), serde_json::to_string(&bound).unwrap_or_default()],
        )?;
        if let Some(row) = row(&factory.store, &id) {
            reshow(factory, &row);
        }
        return Err(RequestError::Proposal("This changed since you read it. Look at it again.".to_owned()));
    }
    let Some(approved) = end(factory, &id, "approved", comment, "", false, by.0) else { return Ok(None) };
    let card = approved.card.clone();
    tracing::info!(request = %id, agent, kind = ?card.kind(), provider = %card.provider_id, device = %by.0, "the person approved an agent's provider request");
    match card.kind() {
        Kind::UseReset => {
            let reset = card.reset.as_ref().map(|reset| reset.id.clone()).unwrap_or_default();
            let result = match factory.use_usage_reset(&card.provider_id, &card.account_id, &reset).await {
                Ok(answer) if answer.reset => Ok(answer.message),
                Ok(answer) if answer.fallback_url.is_empty() => Err(answer.message),
                Ok(answer) => Err(format!("{} It can also be used on the provider's site: {}", answer.message, answer.fallback_url)),
                Err(error) => Err(error.to_string()),
            };
            ended(factory, &id, result);
            Ok(None)
        }
        Kind::ContinueMetered => {
            let (person, asker, noun) = {
                let inner = factory.lock();
                let asker = inner.config.agent(agent).map_or_else(|| agent.to_owned(), |asker| asker.name.clone());
                let from = provider_of(&card.model_from);
                let name = inner.providers.iter().find(|provider| provider.id == from).map_or(from, |provider| provider.name.as_str());
                (inner.config.person_capitalized().to_owned(), asker, factory_agent::accounts::account_noun(from, name))
            };
            let why = format!(
                "{person} approved {asker}'s request on {}: you continue on {} while your {noun} usage is at its limit, and go back once it has room",
                by.0, card.provider_name
            );
            let result = crate::usage_switch::continue_with(factory, &card.agent_id, &card.model_to, &card.effort_to, &why)
                .await
                .map(|()| {
                    format!(
                        "{} continues on {} from its next step, and goes back by itself once its {noun} usage has room.",
                        card.agent_name, card.model_to
                    )
                })
                .map_err(|error| error.to_string());
            ended(factory, &id, result);
            Ok(None)
        }
        Kind::Remove => {
            let result = factory
                .sign_out(&card.provider_id, &card.account_id)
                .await
                .map(|()| format!("{} is removed from {}.", card.account_label, card.provider_name))
                .map_err(|error| error.to_string());
            ended(factory, &id, result);
            Ok(None)
        }
        Kind::SignIn | Kind::Reconnect if !approved.bound.secret_id.is_empty() => {
            let detail = format!("signed in to {} with it, approved on {}", card.provider_name, by.0);
            let key = factory.vault.sign_in_value(&approved.bound.secret_id, &card.secret_variable, agent, &detail).map_err(|error| error.to_string());
            let started = match key {
                Ok(key) => factory.start_login_with_key(&card.provider_id, &card.method_id, card.add_account, key).await.map_err(|error| error.to_string()),
                Err(why) => Err(why),
            };
            // Under way: it ends with the sign-in (`sign_in_ended`).
            if let Err(why) = started {
                ended(factory, &id, Err(why));
            }
            Ok(None)
        }
        Kind::SignIn | Kind::Reconnect => {
            watch_start(factory, id.clone(), card.provider_id.clone(), by.0.to_owned());
            Ok(Some(v1::ProviderSignInStart {
                provider_id: card.provider_id.clone(),
                method_id: card.method_id.clone(),
                add_account: card.add_account,
                request_id: id,
            }))
        }
        Kind::Unspecified => {
            ended(factory, &id, Err("There's no such request.".to_owned()));
            Ok(None)
        }
    }
}

/// An approved sign-in the approving device never started, or left, fails
/// after a while (`START_WAIT`): one under way to its provider waits on.
fn watch_start(factory: &Arc<Factory>, id: String, provider: String, device: String) {
    let factory = Arc::downgrade(factory);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(START_WAIT).await;
            let Some(factory) = factory.upgrade() else { return };
            if row(&factory.store, &id).is_none_or(|row| row.state() != State::Approved) {
                return;
            }
            let under_way = factory.lock().login.as_ref().is_some_and(|flow| flow.view.provider_id == provider);
            if !under_way {
                ended(&factory, &id, Err(format!("The sign-in didn't finish on {device}, so nothing was signed in.")));
                return;
            }
        }
    });
}

/// How a sign-in ended (`crate::login`).
pub(crate) enum SignedIn {
    Done,
    Cancelled,
    Failed(String),
}

impl SignedIn {
    pub(crate) fn of(outcome: &Result<(), factory_agent::Error>) -> SignedIn {
        match outcome {
            Ok(()) => SignedIn::Done,
            Err(factory_agent::Error::Aborted) => SignedIn::Cancelled,
            Err(error) => SignedIn::Failed(error.to_string()),
        }
    }
}

/// A sign-in to `provider` that started at `started` (ms since 1970)
/// ended: the cards approved before it that wait on a sign-in there end
/// with it. A cancelled one that another sign-in to the provider replaced
/// leaves them waiting on that one.
pub(crate) fn sign_in_ended(factory: &Arc<Factory>, provider: &str, started: i64, how: &SignedIn) {
    if matches!(how, SignedIn::Cancelled) && factory.lock().login.as_ref().is_some_and(|flow| flow.view.provider_id == provider) {
        return;
    }
    let ids: Vec<String> = {
        let db = factory.store.db();
        let read = || -> rusqlite::Result<Vec<String>> {
            let mut statement = db.prepare(
                "SELECT id FROM provider_requests WHERE provider = ?1 AND kind IN (?2, ?3) AND state = 'approved' AND decided <= ?4",
            )?;
            let ids = statement.query_map(params![provider, i32::from(Kind::SignIn), i32::from(Kind::Reconnect), started], |row| row.get(0))?;
            ids.collect()
        };
        read().unwrap_or_default()
    };
    for id in ids {
        let name = row(&factory.store, &id).map(|row| row.card.provider_name).unwrap_or_else(|| provider.to_owned());
        let result = match how {
            SignedIn::Done => Ok(format!("Signed in to {name}.")),
            SignedIn::Cancelled => Err("The sign-in was cancelled, so nothing was signed in.".to_owned()),
            SignedIn::Failed(why) => Err(format!("The sign-in failed: {}", why.trim_end_matches('.').to_owned() + ".")),
        };
        ended(factory, &id, result);
    }
}

/// At start: a card approved when Claktory stopped didn't finish here, and
/// its asker is told so, once.
pub(crate) fn after_start(factory: &Arc<Factory>) {
    let ids: Vec<(String, i32)> = {
        let db = factory.store.db();
        let read = || -> rusqlite::Result<Vec<(String, i32)>> {
            let mut statement = db.prepare("SELECT id, kind FROM provider_requests WHERE state = 'approved'")?;
            let ids = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            ids.collect()
        };
        read().unwrap_or_default()
    };
    for (id, kind) in ids {
        let why = match Kind::try_from(kind).unwrap_or(Kind::Unspecified) {
            Kind::SignIn | Kind::Reconnect => "Claktory restarted before the sign-in ended, so nothing was signed in.",
            Kind::UseReset => "Claktory restarted while the reset was being used: usage_read shows whether it went through.",
            _ => "Claktory restarted before it was done: look at whether it went through.",
        };
        ended(factory, &id, Err(why.to_owned()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_digest_binds_what_the_card_shows_and_the_secret_not_how_it_went() {
        let card = v1::ProviderRequest {
            id: "p1".into(),
            kind: Kind::SignIn.into(),
            asker_id: "rivet".into(),
            reason: "a key for OpenRouter".into(),
            provider_id: "openrouter".into(),
            provider_name: "OpenRouter".into(),
            method_id: "api_key".into(),
            secret_name: "OpenRouter key".into(),
            ..Default::default()
        };
        let bound = Bound { secret_id: "s1".into(), secret_version: 2, ..Bound::default() };
        let first = digest(&card, &bound);
        let decided = v1::ProviderRequest {
            state: State::Done.into(),
            device: "Mac".into(),
            comment: "ok".into(),
            outcome: "Signed in.".into(),
            created_ms: 9,
            ..card.clone()
        };
        assert_eq!(digest(&decided, &bound), first, "how it went isn't bound");
        for changed in [
            v1::ProviderRequest { provider_id: "anthropic".into(), ..card.clone() },
            v1::ProviderRequest { method_id: "oauth".into(), ..card.clone() },
            v1::ProviderRequest { add_account: true, ..card.clone() },
            v1::ProviderRequest { reason: "another".into(), ..card.clone() },
            v1::ProviderRequest { metered_accounts: vec!["API key".into()], ..card.clone() },
        ] {
            assert_ne!(digest(&changed, &bound), first, "{changed:?}");
        }
        assert_ne!(digest(&card, &Bound { secret_version: 3, ..bound.clone() }), first, "the secret's value changed");
        assert_ne!(digest(&card, &Bound { secret_id: "s2".into(), ..bound }), first, "another secret by that name");
    }

    /// Whether approving one request of a kind could ever stand for later
    /// ones, should standing approvals come: none that spends money or
    /// hands a provider a key or an account.
    #[derive(Debug)]
    enum Standing {
        /// Approved one at a time, always: it spends money or hands a
        /// key or an account to a provider.
        Never,
        /// May stand under the erasure rule, its log naming the provider
        /// and the account.
        UnderErasure,
    }

    /// What approving each kind does, as the app's own requests, and
    /// whether it may stand. Approving is refused to exactly whom those
    /// requests are: the Windows app's token may do each, an agent's
    /// command none.
    #[test]
    fn approving_takes_the_class_of_what_it_does() {
        use crate::authority::{Class, class};
        use v1::client_message::Body;
        let approve = class(&Body::DecideProviderRequest(v1::DecideProviderRequest { approve: true, ..Default::default() }));
        let kinds = [
            (Kind::UseReset, vec![Body::UseUsageReset(v1::UseUsageReset::default())], Standing::Never),
            (Kind::ContinueMetered, vec![Body::ContinueOnAlternative(v1::ContinueOnAlternative::default())], Standing::Never),
            // Signing in on a device, or with a vault secret's key, which
            // hands its value on.
            (
                Kind::SignIn,
                vec![Body::StartLogin(v1::StartLogin::default()), Body::GrantSecret(v1::GrantSecret::default())],
                Standing::Never,
            ),
            (
                Kind::Reconnect,
                vec![Body::StartLogin(v1::StartLogin::default()), Body::GrantSecret(v1::GrantSecret::default())],
                Standing::Never,
            ),
            (Kind::Remove, vec![Body::SignOut(v1::SignOut::default())], Standing::UnderErasure),
        ];
        for (kind, underlying, standing) in &kinds {
            for request in underlying {
                assert_eq!(approve, class(request), "{kind:?} ({standing:?}): {request:?}");
            }
        }
        assert_eq!(approve, Class::Local, "the Windows app's token may approve, an agent's command may not");
    }

    #[test]
    fn a_sign_in_method_is_named_in_plain_words() {
        let method = |id: &str, label: &str| v1::LoginMethod { id: id.into(), label: label.into() };
        let both = v1::Provider { name: "Anthropic".into(), methods: vec![method("oauth", "Claude Pro or Max"), method("api_key", "API key")], ..Default::default() };
        assert_eq!(method_of(&both, "subscription").as_deref(), Ok("oauth"));
        assert_eq!(method_of(&both, "API key").as_deref(), Ok("api_key"));
        assert!(method_of(&both, "").is_err(), "two ways: say which");
        assert!(method_of(&both, "password").is_err());
        let key = v1::Provider { name: "OpenRouter".into(), methods: vec![method("api_key", "API key")], ..Default::default() };
        assert_eq!(method_of(&key, "").as_deref(), Ok("api_key"));
    }
}
