//! The org Claktory's side of extra seats (12 §3): the seats it holds for
//! the organization, and the link methods that move them.
//!
//! - **Held.** A seat is a provider account taken out of the org
//!   Claktory's own sign-ins (`hold`) into its vault (`vault::held_seats`),
//!   so its agents never use it, nothing here refreshes it, and it's in no
//!   command's environment, grant, backup or move (Fugo 6, M12-3).
//!   `org_seats` keeps what isn't secret: provider, label, kind, and where
//!   it is.
//! - **In or out** (Fugo 3, M12-4). `seat.take` is answered while the seat
//!   is in and the asker's `seats` document lists it, or again to the
//!   Claktory it's out to until that one says it arrived (`seat.taken`,
//!   after which the copy here is forgotten). Only that Claktory gets a
//!   key to hand it back to (`seat.return_key`, a one-time key kept in
//!   memory for that seat alone: Fugo 1) and hands it back
//!   (`seat.return`); a return whose answer was lost, sent again by the
//!   Claktory it came back from, is answered as done and changes nothing.
//! - **The same account** (M12-1). What comes back must be the seat's
//!   account: an API key byte for byte, a subscription by what the provider
//!   names it after it's refreshed here at once (Fugo 4: a copy kept back
//!   stops working wherever the provider retires rotated tokens). Another
//!   account is refused, the seat stays out and is marked not returned, and
//!   the admin is told.
//! - **Refusals don't tell** (Fugo 7): an unknown seat and another
//!   Claktory's both get `not_granted`; a Claktory asks a few times a
//!   minute at most (`rate_limited`).

use std::sync::Arc;

use claktory_account::protocol::{self as api, Ephemeral};
use claktory_link::document::Scope;
use claktory_link::envelope::Status;
use claktory_link::{Key, Place};
use factory_agent::credentials::Credential;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{API_KEY, Carried, SUBSCRIPTION, Seats};
use crate::factory::Factory;
use crate::feed::{self, Role};
use crate::link::{self, Refusal, Served};
use crate::locking::lock;

pub(crate) const SCHEMA: &str = "
-- Organizations, on the org Claktory: the provider seats it holds for the
-- organization (12 §3), by id. Nothing secret: the account is in the
-- vault. `out_to`: the Claktory it's out to (hex), '' while it's here;
-- `taken`: that Claktory said it arrived; `back_from`: the Claktory it
-- last came back from; `unreturned`: what was handed back was another
-- account.
CREATE TABLE org_seats (
    id TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    label TEXT NOT NULL,
    kind TEXT NOT NULL,
    out_to TEXT NOT NULL DEFAULT '',
    taken INTEGER NOT NULL DEFAULT 0,
    back_from TEXT NOT NULL DEFAULT '',
    unreturned INTEGER NOT NULL DEFAULT 0,
    at INTEGER NOT NULL
);
";

/// The calls a Claktory makes about seats in a minute, at most.
const CALLS_A_MINUTE: usize = 10;

/// What the vault keeps of a seat here. Not Debug: it holds tokens.
#[derive(Serialize, Deserialize)]
struct Held {
    /// What a seat handed back must match (M12-1): the provider's key for a
    /// subscription's account, the hash of an API key.
    identity: String,
    /// The account's label, email and identity as it was taken in: what it
    /// comes back with, whatever the Claktory handing it back says.
    #[serde(default)]
    label: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    account_identity: String,
    /// The account, while it's here; None once the Claktory it's out to
    /// said it arrived.
    #[serde(default)]
    account: Option<Carried>,
    /// `account` is one handed back and refreshed whose account couldn't be
    /// read yet: the next return checks it instead of what's sent.
    #[serde(default)]
    pending: bool,
}

/// A seat's row in `org_seats`.
struct Row {
    provider: String,
    label: String,
    kind: String,
    out_to: String,
    taken: bool,
    back_from: String,
}

fn now() -> i64 {
    crate::transcript::now_ms() / 1000
}

fn not_granted() -> Refusal {
    Refusal::refused("not_granted", "")
}

fn bad_request() -> Refusal {
    Refusal::refused("bad_request", "")
}

fn later() -> Refusal {
    Refusal { status: Status::Later, code: "later".to_owned(), message: "Try again in a few minutes.".to_owned() }
}

fn locked() -> Refusal {
    Refusal::refused("unavailable", "The organization's secrets are locked. Try again in a moment.")
}

fn internal(error: impl std::fmt::Display) -> Refusal {
    tracing::error!(%error, "could not answer about a seat");
    Refusal { status: Status::Error, code: "internal".to_owned(), message: String::new() }
}

/// Serves the seats' link methods on the org Claktory, each to a Claktory
/// for itself.
pub(crate) fn serve(factory: &Factory) {
    let take: link::Method = Arc::new(|factory, _, place, body| Box::pin(async move { take(&factory, &place, &body).await }));
    link::serve_method(factory, "seat.take", Served { need: link::Need::ItsOwn, method: take });
    let taken: link::Method = Arc::new(|factory, _, place, body| Box::pin(async move { taken(&factory, &place, &body).await }));
    link::serve_method(factory, "seat.taken", Served { need: link::Need::ItsOwn, method: taken });
    let key: link::Method = Arc::new(|factory, _, place, body| Box::pin(async move { return_key(&factory, &place, &body).await }));
    link::serve_method(factory, "seat.return_key", Served { need: link::Need::ItsOwn, method: key });
    let back: link::Method = Arc::new(|factory, _, place, body| Box::pin(async move { returned(&factory, &place, &body).await }));
    link::serve_method(factory, "seat.return", Served { need: link::Need::ItsOwn, method: back });
}

/// The Claktory asking at `place`, here on the org Claktory, within its
/// calls a minute.
fn asker(factory: &Factory, place: &Place) -> Result<Key, Refusal> {
    if !feed::membership(factory).is_some_and(|membership| membership.role == Role::Org) {
        return Err(Refusal::refused("not_here", "This isn't the organization's Claktory."));
    }
    let Place::Claktory(member) = place else { return Err(bad_request()) };
    let now = now();
    let mut calls = lock(&factory.seats.calls);
    let made = calls.entry(*member).or_default();
    made.retain(|at| (now - at).abs() < 60);
    if made.len() >= CALLS_A_MINUTE {
        return Err(Refusal::refused("rate_limited", "A Claktory asks about seats a few times a minute. Try again in a minute."));
    }
    made.push(now);
    Ok(*member)
}

/// A request's seat id.
#[derive(Deserialize)]
struct Named {
    id: String,
}

fn read<'a, T: Deserialize<'a>>(body: &'a [u8]) -> Result<T, Refusal> {
    serde_json::from_slice(body).map_err(|_| bad_request())
}

fn row(factory: &Factory, id: &str) -> Result<Option<Row>, Refusal> {
    factory
        .store
        .db()
        .query_row("SELECT provider, label, kind, out_to, taken, back_from FROM org_seats WHERE id = ?1", [id], |row| {
            Ok(Row {
                provider: row.get(0)?,
                label: row.get(1)?,
                kind: row.get(2)?,
                out_to: row.get(3)?,
                taken: row.get(4)?,
                back_from: row.get(5)?,
            })
        })
        .optional()
        .map_err(internal)
}

fn held(factory: &Factory, id: &str) -> Result<Option<Held>, Refusal> {
    let Some(plain) = factory.vault.held_seat(id).map_err(|_| locked())? else { return Ok(None) };
    serde_json::from_slice(&plain).map(Some).map_err(internal)
}

fn keep(factory: &Factory, id: &str, held: &Held) -> Result<(), Refusal> {
    let plain = Zeroizing::new(serde_json::to_vec(held).map_err(internal)?);
    factory.vault.hold_seat(id, &plain).map_err(|_| locked())?;
    // What it holds now is hidden from agents' output, as a sign-in is.
    factory.hidden_changed();
    Ok(())
}

/// Whether the `seats` document in force for `member` lists seat `id`.
fn listed(factory: &Factory, member: &Key, id: &str) -> bool {
    let scope = Scope::Place(Place::Claktory(*member));
    feed::documents(factory)
        .into_iter()
        .filter(|document| document.topic == "seats" && document.scope == scope)
        .filter_map(|document| serde_json::from_value::<Seats>(document.body).ok())
        .any(|seats| seats.seats.iter().any(|seat| seat.id == id))
}

/// What an API key is checked by when it comes back: its hash, whole.
fn key_identity(key: &str) -> String {
    let digest = Sha256::digest(key.as_bytes());
    format!("key:{}", digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>())
}

/// `seat.take`: `{"id", "eph_pub"}` → `{"sealed"}`, the seat sealed to the
/// asker's one-time key.
async fn take(factory: &Arc<Factory>, place: &Place, body: &[u8]) -> Result<Vec<u8>, Refusal> {
    #[derive(Deserialize)]
    struct Asked {
        id: String,
        eph_pub: String,
    }
    let member = asker(factory, place)?;
    let asked: Asked = read(body)?;
    let eph_pub = api::unb64_32(&asked.eph_pub).ok_or_else(bad_request)?;
    let _one_at_a_time = factory.seats.changing.lock().await;
    let Some(row) = row(factory, &asked.id)? else { return Err(not_granted()) };
    let again = row.out_to == member.hex() && !row.taken;
    let fresh = row.out_to.is_empty() && listed(factory, &member, &asked.id);
    if !again && !fresh {
        return Err(not_granted());
    }
    let Some(account) = held(factory, &asked.id)?.and_then(|held| held.account) else {
        return Err(Refusal::refused("unavailable", "This seat isn't held here any more: an admin signs it in again."));
    };
    let plain = Zeroizing::new(serde_json::to_vec(&account).map_err(internal)?);
    let sealed = api::seal_to(&plain, &eph_pub, &super::take_label(&member, &asked.id)).ok_or_else(bad_request)?;
    if fresh {
        factory
            .store
            .db()
            .execute("UPDATE org_seats SET out_to = ?2, taken = 0 WHERE id = ?1", params![asked.id, member.hex()])
            .map_err(internal)?;
        tracing::info!(seat = %asked.id, claktory = %member.hex(), "a seat was handed to a Claktory");
        note(factory, &format!("The seat {} ({}) was given to {}.", row.label, row.provider, named(factory, &member)));
    }
    serde_json::to_vec(&serde_json::json!({ "sealed": sealed })).map_err(internal)
}

/// `seat.taken`: `{"id"}` → `{}`. The copy here is forgotten.
async fn taken(factory: &Arc<Factory>, place: &Place, body: &[u8]) -> Result<Vec<u8>, Refusal> {
    let member = asker(factory, place)?;
    let asked: Named = read(body)?;
    let _one_at_a_time = factory.seats.changing.lock().await;
    let Some(row) = row(factory, &asked.id)? else { return Err(not_granted()) };
    if row.out_to != member.hex() {
        return Err(not_granted());
    }
    if !row.taken {
        let kept = held(factory, &asked.id)?.ok_or_else(|| internal("a seat out has no record"))?;
        keep(factory, &asked.id, &Held { account: None, pending: false, ..kept })?;
        factory.store.db().execute("UPDATE org_seats SET taken = 1 WHERE id = ?1", [&asked.id]).map_err(internal)?;
    }
    Ok(b"{}".to_vec())
}

/// `seat.return_key`: `{"id"}` → `{"eph_pub"}`, a new one-time key to hand
/// the seat back to, for the Claktory it's out to (or came back from, to
/// send a return again whose answer was lost).
async fn return_key(factory: &Arc<Factory>, place: &Place, body: &[u8]) -> Result<Vec<u8>, Refusal> {
    let member = asker(factory, place)?;
    let asked: Named = read(body)?;
    let _one_at_a_time = factory.seats.changing.lock().await;
    let Some(row) = row(factory, &asked.id)? else { return Err(not_granted()) };
    let theirs = row.out_to == member.hex() || (row.out_to.is_empty() && row.back_from == member.hex());
    if !theirs {
        return Err(not_granted());
    }
    let key = Arc::new(Ephemeral::new());
    let eph_pub = key.public_b64();
    lock(&factory.seats.keys).insert(asked.id, (member, key));
    serde_json::to_vec(&serde_json::json!({ "eph_pub": eph_pub })).map_err(internal)
}

/// `seat.return`: `{"id", "sealed"}` → `{}`, the seat handed back sealed
/// to the key `seat.return_key` gave.
async fn returned(factory: &Arc<Factory>, place: &Place, body: &[u8]) -> Result<Vec<u8>, Refusal> {
    #[derive(Deserialize)]
    struct Asked {
        id: String,
        sealed: String,
    }
    let member = asker(factory, place)?;
    let asked: Asked = read(body)?;
    let here = link::here(factory).ok_or_else(|| internal("no endpoint key"))?;
    let _one_at_a_time = factory.seats.changing.lock().await;
    let Some(row) = row(factory, &asked.id)? else { return Err(not_granted()) };
    // Back already, from it: an answer that was lost (M12-4).
    if row.out_to.is_empty() && row.back_from == member.hex() {
        lock(&factory.seats.keys).remove(&asked.id);
        return Ok(b"{}".to_vec());
    }
    if row.out_to != member.hex() {
        return Err(not_granted());
    }
    let mut kept = held(factory, &asked.id)?.ok_or_else(|| internal("a seat out has no record"))?;
    let pending = kept.pending.then(|| kept.account.take()).flatten();
    let refreshed_already = pending.is_some();
    let carried = match pending {
        Some(pending) => pending,
        None => {
            let key = lock(&factory.seats.keys).get(&asked.id).filter(|(to, _)| *to == member).map(|(_, key)| key.clone());
            let Some(key) = key else {
                return Err(Refusal::refused("no_key", "Ask for a key to hand the seat back to first."));
            };
            let opened = key.open_sealed(&asked.sealed, &super::return_label(&here, &asked.id)).ok_or_else(bad_request)?;
            serde_json::from_slice::<Carried>(&opened).map_err(|_| bad_request())?
        }
    };
    let (back, same) = match row.kind.as_str() {
        // A key, or a sign-in that doesn't rotate: the same secret byte for
        // byte, and only it comes back, nothing the Claktory put beside it.
        API_KEY => match &carried.credential {
            Credential::ApiKey { key, .. } => {
                let same = key_identity(key) == kept.identity;
                (Carried { credential: Credential::ApiKey { key: key.clone(), extra: Default::default() }, ..carried }, same)
            }
            Credential::Oauth { access, refresh, expires, .. } if refresh.is_empty() => {
                let same = key_identity(access) == kept.identity;
                let credential = Credential::Oauth {
                    access: access.clone(),
                    refresh: String::new(),
                    expires: *expires,
                    account_id: None,
                    extra: Default::default(),
                };
                (Carried { credential, ..carried }, same)
            }
            Credential::Oauth { .. } => (carried, false),
        },
        SUBSCRIPTION if matches!(carried.credential, Credential::Oauth { .. }) && super::key_like(&carried.credential).is_none() => {
            let refreshed = if refreshed_already {
                carried
            } else {
                match factory.models.refresh_held(&row.provider, carried.credential.clone()).await {
                    Ok(credential) => Carried { credential, ..carried },
                    Err(error) => {
                        tracing::warn!(seat = %asked.id, %error, "couldn't refresh a seat handed back; it stays out");
                        return Err(later());
                    }
                }
            };
            let identity = factory.models.identify_held(&row.provider, &refreshed.credential).await;
            if identity.is_empty() {
                // Refreshed already, so what was sent no longer works: kept,
                // and checked again at the next return.
                keep(factory, &asked.id, &Held { account: Some(refreshed), pending: true, ..kept })?;
                return Err(later());
            }
            let same = identity == kept.identity;
            (refreshed, same)
        }
        _ => (carried, false),
    };
    if !same {
        return Err(another_account(factory, &asked.id, &row, &member, kept));
    }
    // As it was taken in: its label, email and identity are the org's own,
    // and no Claktory's own fields ride along, whatever the provider's
    // refresh kept.
    let back = Carried {
        credential: super::without_own_fields(back.credential),
        label: kept.label.clone(),
        email: kept.email.clone(),
        identity: kept.account_identity.clone(),
    };
    keep(factory, &asked.id, &Held { account: Some(back), pending: false, ..kept })?;
    factory
        .store
        .db()
        .execute(
            "UPDATE org_seats SET out_to = '', taken = 0, back_from = ?2, unreturned = 0 WHERE id = ?1",
            params![asked.id, member.hex()],
        )
        .map_err(internal)?;
    lock(&factory.seats.keys).remove(&asked.id);
    tracing::info!(seat = %asked.id, claktory = %member.hex(), "a seat came back");
    note(factory, &format!("The seat {} ({}) came back from {}.", row.label, row.provider, named(factory, &member)));
    Ok(b"{}".to_vec())
}

/// What was handed back for seat `id` is another account (M12-1): the seat
/// stays out, marked not returned, and the admin is told.
fn another_account(factory: &Arc<Factory>, id: &str, row: &Row, member: &Key, kept: Held) -> Refusal {
    if let Err(refusal) = keep(factory, id, &Held { account: None, pending: false, ..kept }) {
        return refusal;
    }
    if let Err(error) = factory.store.db().execute("UPDATE org_seats SET unreturned = 1 WHERE id = ?1", [id]) {
        return internal(error);
    }
    lock(&factory.seats.keys).remove(id);
    let claktory = named(factory, member);
    tracing::warn!(seat = %id, claktory = %member.hex(), "a Claktory handed back another account for a seat; refused");
    let said = format!(
        "{claktory} returned a different account for the seat {} ({}), so Claktory refused it. The seat is marked not returned: sign it in again on this Claktory, and end the old one at the provider.",
        row.label, row.provider
    );
    note(factory, &said);
    let config = factory.lock().config.clone();
    crate::notify::host_alert(factory, &config, &said);
    Refusal::refused("wrong_account", "That isn't this seat's account.")
}

/// Takes `account` of `provider`, signed in on this org Claktory, out of
/// its sign-ins and holds it as a seat for the organization: its agents no
/// longer use it, and an admin can assign it to one of its Claktories in
/// that place's `seats` document. The seat's id.
pub async fn hold(factory: &Arc<Factory>, provider: &str, account: &str) -> Result<String, String> {
    if !feed::membership(factory).is_some_and(|membership| membership.role == Role::Org) {
        return Err("Only the organization's Claktory holds seats.".to_owned());
    }
    if !factory.vault.is_open() {
        return Err("Seats are kept with the organization's secrets, which are locked. Unlock them, then try again.".to_owned());
    }
    let _one_at_a_time = factory.seats.changing.lock().await;
    let taken = factory.models.take_account(provider, account).await.map_err(|error| error.to_string())?;
    let Some(taken) = taken else { return Err("There's no such account here.".to_owned()) };
    let as_taken = taken.clone();
    let carried = Carried { credential: taken.credential, label: taken.label, email: taken.email, identity: taken.identity };
    let identity = match super::key_like(&carried.credential) {
        Some(secret) => key_identity(secret),
        None if !carried.identity.is_empty() => carried.identity.clone(),
        None => factory.models.identify_held(provider, &carried.credential).await,
    };
    // A subscription comes back only as the account the provider names, so
    // one it doesn't name stays where it was.
    if identity.is_empty() {
        if let Err(error) = factory.models.put_account(provider, as_taken).await {
            tracing::error!(provider, %error, "an account the provider didn't name couldn't be put back in the sign-ins");
            return Err("The provider didn't say who this account is, and it couldn't be put back: sign it in again.".to_owned());
        }
        return Err("The provider didn't say who this account is, so it can't be a seat now. Try again in a moment.".to_owned());
    }
    let id = super::new_id();
    let label = if carried.label.is_empty() { carried.email.clone() } else { carried.label.clone() };
    let kind = carried.kind();
    let held = Held {
        identity,
        label: carried.label.clone(),
        email: carried.email.clone(),
        account_identity: carried.identity.clone(),
        account: Some(carried),
        pending: false,
    };
    if let Err(refusal) = keep(factory, &id, &held) {
        tracing::error!(provider, code = %refusal.code, "a seat taken out of the sign-ins couldn't be kept in the vault");
        return Err("The seat couldn't be kept with the organization's secrets. Sign it in again.".to_owned());
    }
    factory
        .store
        .db()
        .execute(
            "INSERT INTO org_seats (id, provider, label, kind, at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, provider, label, kind, now()],
        )
        .map_err(|error| error.to_string())?;
    factory.hidden_changed();
    crate::sign_in_origins::signed_out(factory, provider, account);
    factory.refresh_models().await;
    factory.accounts_changed(provider, false);
    note(factory, &format!("{label} ({provider}) is one of the organization's seats now. Agents here no longer use it."));
    Ok(id)
}

/// The Claktory at `key` as the directory names it.
fn named(factory: &Factory, key: &Key) -> String {
    crate::vault::org_share::named(factory, key)
}

/// Shows `detail` in the vault's History.
fn note(factory: &Factory, detail: &str) {
    factory.vault.note_seat(detail);
}

/// The credentials of the seats held here now, by provider, to hide.
pub(crate) fn held_credentials(factory: &Factory) -> Vec<(String, Credential)> {
    let ids: Vec<(String, String)> = {
        let db = factory.store.db();
        let read = db
            .prepare("SELECT id, provider FROM org_seats")
            .and_then(|mut statement| statement.query_map([], crate::store::row2)?.collect());
        read.unwrap_or_default()
    };
    ids.into_iter().filter_map(|(id, provider)| Some((provider, held(factory, &id).ok()??.account?.credential))).collect()
}

/// Where a seat is: (id, provider, label, kind, out_to, taken, unreturned).
pub type Shown = (String, String, String, String, String, bool, bool);

/// The seats held for the organization, as `org_seats` has them.
pub fn seats(factory: &Factory) -> Result<Vec<Shown>, String> {
    let db = factory.store.db();
    let mut statement = db
        .prepare("SELECT id, provider, label, kind, out_to, taken, unreturned FROM org_seats ORDER BY at, id")
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?)))
        .and_then(Iterator::collect)
        .map_err(|error| error.to_string())?;
    Ok(rows)
}

/// The org Claktory's check of a `seats` document it publishes for
/// `scope`: each seat one it holds, as it holds it, and in no other
/// place's `seats` document in force (a seat is in one place's at most).
pub(crate) fn publishable(factory: &Factory, scope: &Scope, body: &serde_json::Value) -> Result<(), String> {
    let seats: Seats = serde_json::from_value(body.clone()).map_err(|_| "That isn't a list of seats.".to_owned())?;
    let elsewhere: Vec<String> = feed::documents(factory)
        .into_iter()
        .filter(|document| document.topic == "seats" && document.scope != *scope)
        .filter_map(|document| serde_json::from_value::<Seats>(document.body).ok())
        .flat_map(|seats| seats.seats.into_iter().map(|seat| seat.id))
        .collect();
    for seat in &seats.seats {
        let row = row(factory, &seat.id).map_err(|_| "The seats can't be read now.".to_owned())?;
        let Some(row) = row else { return Err(format!("{} isn't one of this Claktory's seats.", seat.label)) };
        if row.provider != seat.provider || row.kind != seat.kind {
            return Err(format!("{} is a {} seat for {}, as this Claktory holds it.", row.label, row.kind, row.provider));
        }
        if elsewhere.contains(&seat.id) {
            return Err(format!("{} is in use on another Claktory. Take it back there first.", row.label));
        }
    }
    Ok(())
}

/// Tests: forgets the calls each Claktory made about seats, so a test
/// can make more than a minute's.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn forget_calls_for_tests(factory: &Factory) {
    lock(&factory.seats.calls).clear();
}
