//! A member's side of extra seats (12 §3): the seats its organization
//! assigns it, taken from the org Claktory, used by its agents as provider
//! accounts, and handed back when the place's `seats` document no longer
//! lists them.
//!
//! - **Vault only** (M12-2). A seat is kept sealed in the vault
//!   (`vault::held_seats`, `seat:<id>`), never in the sign-ins' document:
//!   the vault's backing of the sign-ins (`vault::signins`) adds the seats
//!   in use to what it loads (`merge_in`) and takes them out again, with
//!   whatever refreshed them, before it keeps the rest (`split_out`), so a
//!   seat is never in `auth.json`, its copy for an older backend, a backup
//!   or a move (which leave `seat:` rows out). While the vault is locked
//!   its seats aren't loaded, so they're unused; a Claktory whose sign-ins
//!   aren't in its vault yet takes none.
//! - **Where each is** (`member_seats`): `taking` (asked for, kept, not yet
//!   said to have arrived), `held` (in use) and `returning` (out of use,
//!   being handed back). A seat out of the document stops being used at
//!   once, then goes back; the copy here goes only after the org Claktory
//!   took it (M12-5).
//! - **Assigned, not anyone's own**: kind `assigned` in
//!   `sign_in_origins`, by the organization. Nobody here signs it out or
//!   renames it (`login.rs`), an owner change leaves it, and
//!   `org_email_only` doesn't apply to it; `providers.kinds` does: a seat
//!   of a provider the settings don't allow isn't taken.
//! - What's taken keeps nothing but the account: any `factory…` field
//!   beside the credential is dropped (Diego's SB-1, the second line).
//! - **Marked** (Diego's SB-3): a seat's account id starts with `seat-`,
//!   which no sign-in made here has, so a seat is told from the account
//!   itself, never from rows read as the sign-ins are kept: whatever loaded
//!   them, a seat no longer here is dropped, never kept as anyone's own,
//!   and none ever reaches `auth.json`.
//! - **Going back under the sign-ins' lock** (Fugo's B2-1): a seat is
//!   switched to `returning` while nothing else changes the provider's
//!   sign-ins, so a refresh under way finishes first and the copy handed
//!   back is the latest; it's forgotten the same way.

use std::sync::Arc;

use claktory_account::protocol::{self as api, Ephemeral};
use claktory_link::document::Scope;
use claktory_link::envelope::Status;
use claktory_link::{Key, Place};
use factory_agent::credentials::Account;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use zeroize::Zeroizing;

use super::{Carried, Seat, Seats};
use crate::factory::Factory;
use crate::feed::{self, Role};

pub(crate) const SCHEMA: &str = "
-- Organizations, on a member: the seats its organization assigned it
-- (12 §3), by id: its provider, the account id it's used as here, and
-- where it is ('taking', 'held', 'returning'). The account itself is in
-- the vault.
CREATE TABLE member_seats (
    id TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    account TEXT NOT NULL,
    state TEXT NOT NULL,
    at INTEGER NOT NULL
);
";

/// How a seat's account id starts, and no other's (`Account::new` makes
/// hex alone).
pub(crate) const MARK: &str = "seat-";

const TAKING: &str = "taking";
const HELD: &str = "held";
const RETURNING: &str = "returning";

/// What the vault keeps of a seat on a member: the account, and what its
/// use here marked on it (never handed back). Not Debug: it holds tokens.
#[derive(Serialize, Deserialize)]
struct Kept {
    carried: Carried,
    #[serde(default)]
    marks: Marks,
}

/// An account's marks from its use here (`factory_agent::credentials::Account`).
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
struct Marks {
    exhausted_until: u64,
    fable_exhausted_until: u64,
    opus_exhausted_until: u64,
    sonnet_exhausted_until: u64,
    out_of_credit_since: u64,
    refused_since: u64,
}

/// A seat's row in `member_seats`.
struct Row {
    id: String,
    provider: String,
    account: String,
    state: String,
}

fn now() -> i64 {
    crate::transcript::now_ms() / 1000
}

fn rows(factory: &Factory) -> rusqlite::Result<Vec<Row>> {
    let db = factory.store.db();
    let mut statement = db.prepare("SELECT id, provider, account, state FROM member_seats ORDER BY at, id")?;
    statement.query_map([], |row| Ok(Row { id: row.get(0)?, provider: row.get(1)?, account: row.get(2)?, state: row.get(3)? }))?.collect()
}

fn set_state(factory: &Factory, id: &str, state: &str) {
    if let Err(error) = factory.store.db().execute("UPDATE member_seats SET state = ?2 WHERE id = ?1", params![id, state]) {
        tracing::warn!(%error, seat = id, "couldn't keep where a seat is");
    }
}

fn forget(factory: &Factory, row: &Row) {
    if let Err(error) = factory.vault.drop_seat(&row.id) {
        tracing::warn!(%error, seat = %row.id, "couldn't forget a seat in the vault");
    }
    if let Err(error) = factory.store.db().execute("DELETE FROM member_seats WHERE id = ?1", [&row.id]) {
        tracing::warn!(%error, seat = %row.id, "couldn't forget a seat");
    }
    crate::sign_in_origins::signed_out(factory, &row.provider, &row.account);
}

fn kept(factory: &Factory, id: &str) -> Option<Kept> {
    match factory.vault.held_seat(id) {
        Ok(Some(plain)) => serde_json::from_slice(&plain).ok(),
        Ok(None) => None,
        Err(error) => {
            tracing::debug!(%error, seat = id, "a seat can't be read now");
            None
        }
    }
}

fn keep(factory: &Factory, id: &str, kept: &Kept) -> Result<(), String> {
    let plain = Zeroizing::new(serde_json::to_vec(kept).map_err(|error| error.to_string())?);
    factory.vault.hold_seat(id, &plain).map_err(|error| error.to_string())
}

/// The account `kept` is used as here, as `account`.
fn as_account(account: &str, kept: Kept) -> Account {
    let Kept { carried, marks } = kept;
    Account {
        id: account.to_owned(),
        label: carried.label,
        email: carried.email,
        identity: carried.identity,
        exhausted_until: marks.exhausted_until,
        fable_exhausted_until: marks.fable_exhausted_until,
        opus_exhausted_until: marks.opus_exhausted_until,
        sonnet_exhausted_until: marks.sonnet_exhausted_until,
        out_of_credit_since: marks.out_of_credit_since,
        refused_since: marks.refused_since,
        credential: carried.credential,
    }
}

fn from_account(account: Account) -> Kept {
    Kept {
        marks: Marks {
            exhausted_until: account.exhausted_until,
            fable_exhausted_until: account.fable_exhausted_until,
            opus_exhausted_until: account.opus_exhausted_until,
            sonnet_exhausted_until: account.sonnet_exhausted_until,
            out_of_credit_since: account.out_of_credit_since,
            refused_since: account.refused_since,
        },
        carried: Carried { credential: account.credential, label: account.label, email: account.email, identity: account.identity },
    }
}

/// Adds the seats in use here (taking or held) to `all`, the sign-ins
/// loaded from the vault, after each provider's own accounts.
pub(crate) fn merge_in(factory: &Factory, all: &mut Map<String, Value>) {
    let rows = match rows(factory) {
        Ok(rows) => rows,
        Err(error) => {
            tracing::warn!(%error, "couldn't read the seats");
            return;
        }
    };
    for row in rows.into_iter().filter(|row| row.state != RETURNING) {
        // An account of that id there already isn't replaced (Fugo's B2-2).
        if factory_agent::credentials::has_account(all, &row.provider, &row.account) {
            tracing::warn!(seat = %row.id, "a seat's account id is taken here; it's left out");
            continue;
        }
        let Some(kept) = kept(factory, &row.id) else { continue };
        if let Err(error) = factory_agent::credentials::add_accounts(all, &row.provider, vec![as_account(&row.account, kept)]) {
            tracing::warn!(%error, seat = %row.id, "couldn't use a seat");
        }
    }
}

/// Takes every seat out of `all`, the sign-ins about to be kept, by its
/// mark, and keeps each still in use here (taking or held), as using it
/// left it, in the vault again; one no longer here is dropped.
pub(crate) fn split_out(factory: &Factory, all: &mut Map<String, Value>) -> Result<(), factory_agent::Error> {
    let marked = factory_agent::credentials::take_marked(all, MARK)?;
    #[cfg(feature = "test-hooks")]
    if let Some(id) = factory.seats.forget_at_write.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take()
        && let Some(row) = rows(factory).unwrap_or_default().into_iter().find(|row| row.id == id)
    {
        forget(factory, &row);
    }
    if marked.is_empty() {
        return Ok(());
    }
    let rows = rows(factory).map_err(|error| factory_agent::Error::Other(error.to_string()))?;
    for (provider, account) in marked {
        let in_use = rows.iter().find(|row| row.provider == provider && row.account == account.id && row.state != RETURNING);
        match in_use {
            Some(row) => keep(factory, &row.id, &from_account(account)).map_err(factory_agent::Error::Other)?,
            None => tracing::info!(%provider, "a seat no longer here was left out of the sign-ins kept"),
        }
    }
    Ok(())
}

/// Takes every seat out of `all` by its mark, without keeping it: sign-ins
/// about to be kept where a seat never goes (`auth.json`), or read from
/// there, where none can be.
pub(crate) fn strip(all: &mut Map<String, Value>) -> Result<(), factory_agent::Error> {
    factory_agent::credentials::take_marked(all, MARK).map(drop)
}

/// The seats' keys and tokens on this Claktory, member or org, to hide.
pub(crate) fn hidden(factory: &Factory) -> Vec<factory_agent::SecretVariable> {
    let mut all = Map::new();
    if let Ok(rows) = rows(factory) {
        for row in rows {
            if let Some(kept) = kept(factory, &row.id) {
                let _ = factory_agent::credentials::add_accounts(&mut all, &row.provider, vec![as_account(&row.account, kept)]);
            }
        }
    }
    for (provider, credential) in super::org::held_credentials(factory) {
        let account = Account::new(credential);
        let _ = factory_agent::credentials::add_accounts(&mut all, &provider, vec![account]);
    }
    factory_agent::credentials::secret_values(&all)
        .into_iter()
        .map(|(provider, what, value)| factory_agent::SecretVariable {
            secret: format!("{} seat", factory_agent::providers::listing::name(&provider)),
            variable: what.to_owned(),
            value,
            file: false,
            public: false,
            binary: false,
        })
        .collect()
}

/// The seats the `seats` document in force for this Claktory lists, of the
/// providers its settings allow; None until the organization's documents
/// are in force here.
fn assigned(factory: &Factory, here: Key) -> Option<Vec<Seat>> {
    let in_force = factory.feed.in_force()?;
    let kinds = in_force.settings.providers.as_ref().and_then(|providers| providers.kinds.clone());
    let scope = Scope::Place(Place::Claktory(here));
    let seats = feed::documents(factory)
        .into_iter()
        .filter(|document| document.topic == "seats" && document.scope == scope)
        .find_map(|document| serde_json::from_value::<Seats>(document.body).ok())
        .unwrap_or_default();
    Some(seats.seats.into_iter().filter(|seat| kinds.as_ref().is_none_or(|kinds| kinds.contains(&seat.provider))).collect())
}

/// Takes the seats this Claktory is assigned and hands back those it no
/// longer is, in the background, on a member.
pub(crate) fn sync_soon(factory: &Arc<Factory>) {
    if !feed::membership(factory).is_some_and(|membership| membership.role == Role::Member) {
        return;
    }
    let factory = factory.clone();
    tokio::spawn(async move { sync(&factory).await });
}

/// One pass over the seats: each assigned one not here is taken, each one
/// here no longer assigned goes back, and what a pass before left half
/// done is finished.
async fn sync(factory: &Arc<Factory>) {
    let _one_at_a_time = factory.seats.syncing.lock().await;
    let Some(membership) = feed::membership(factory).filter(|membership| membership.role == Role::Member) else { return };
    let Some(here) = crate::link::here(factory) else { return };
    if !crate::vault::signins::in_vault(factory) {
        tracing::debug!("seats wait for the sign-ins to be kept in the vault, open");
        return;
    }
    let Some(listed) = assigned(factory, here) else { return };
    let rows = match rows(factory) {
        Ok(rows) => rows,
        Err(error) => {
            tracing::warn!(%error, "couldn't read the seats");
            return;
        }
    };
    let mut changed = false;
    for seat in listed.iter().filter(|seat| !rows.iter().any(|row| row.id == seat.id)) {
        changed |= take(factory, here, seat, None).await;
    }
    for row in rows {
        let still = listed.iter().find(|seat| seat.id == row.id);
        changed |= match (row.state.as_str(), still) {
            (TAKING, Some(_)) if kept(factory, &row.id).is_some() => confirm(factory, &row).await,
            (TAKING, Some(seat)) => take(factory, here, seat, Some(&row.account)).await,
            (TAKING | HELD, None) | (RETURNING, _) => give_back(factory, &membership, row).await,
            _ => false,
        };
    }
    if changed {
        factory.refresh_models().await;
        factory.hidden_changed();
    }
}

/// Asks the org Claktory `method` with `body`: the answer's body, or None
/// when it refused (said, with `what`, in the log) or didn't answer.
async fn ask(factory: &Arc<Factory>, method: &str, body: &Value, what: &str) -> Option<Vec<u8>> {
    let body = serde_json::to_vec(body).ok()?;
    match feed::ask_publisher(factory, method, &body).await {
        Ok(answer) if answer.header.status == Status::Ok => Some(answer.body),
        Ok(answer) => {
            tracing::info!(code = %answer.header.code, "the organization's Claktory refused {what}");
            None
        }
        Err(error) => {
            tracing::info!(%error, "couldn't ask the organization's Claktory {what}");
            None
        }
    }
}

/// Takes `seat` from the org Claktory, as `account` (a new id when None):
/// kept in the vault and used from the next load, then said to have
/// arrived. Whether anything changed.
async fn take(factory: &Arc<Factory>, here: Key, seat: &Seat, account: Option<&str>) -> bool {
    let key = Ephemeral::new();
    let asked = serde_json::json!({ "id": seat.id, "eph_pub": key.public_b64() });
    let Some(answer) = ask(factory, "seat.take", &asked, "a seat").await else { return false };
    #[derive(Deserialize)]
    struct Given {
        sealed: String,
    }
    let Some(opened) =
        serde_json::from_slice::<Given>(&answer).ok().and_then(|given| key.open_sealed(&given.sealed, &super::take_label(&here, &seat.id)))
    else {
        tracing::warn!(seat = %seat.id, "a seat from the organization's Claktory didn't open");
        return false;
    };
    let Ok(carried) = serde_json::from_slice::<Carried>(&opened) else {
        tracing::warn!(seat = %seat.id, "a seat from the organization's Claktory isn't one");
        return false;
    };
    if carried.kind() != seat.kind {
        tracing::warn!(seat = %seat.id, "a seat from the organization's Claktory isn't of the kind its document says");
        return false;
    }
    let carried = Carried { credential: super::without_own_fields(carried.credential), ..carried };
    let account = account.map_or_else(|| format!("{MARK}{}", crate::encoding::hex(&crate::vault::crypto::random::<8>())), str::to_owned);
    let inserted = factory.store.db().execute(
        "INSERT OR REPLACE INTO member_seats (id, provider, account, state, at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![seat.id, seat.provider, account, TAKING, now()],
    );
    if let Err(error) = inserted {
        tracing::warn!(%error, seat = %seat.id, "couldn't keep a seat taken");
        return false;
    }
    if let Err(error) = keep(factory, &seat.id, &Kept { carried, marks: Marks::default() }) {
        tracing::warn!(%error, seat = %seat.id, "couldn't keep a seat in the vault; it's taken again later");
        return false;
    }
    let by = feed::membership(factory).map(|membership| claktory_link::Principal::Organization(membership.org).to_string());
    crate::sign_in_origins::assigned(factory, &seat.provider, &account, &by.unwrap_or_default());
    tracing::info!(seat = %seat.id, provider = %seat.provider, "took a seat the organization assigned");
    let row = Row { id: seat.id.clone(), provider: seat.provider.clone(), account, state: TAKING.to_owned() };
    confirm(factory, &row).await;
    factory.accounts_changed(&row.provider, false);
    true
}

/// Tells the org Claktory a seat arrived: it forgets its copy. Whether it
/// was told.
async fn confirm(factory: &Arc<Factory>, row: &Row) -> bool {
    if ask(factory, "seat.taken", &serde_json::json!({ "id": row.id }), "that a seat arrived").await.is_none() {
        return false;
    }
    set_state(factory, &row.id, HELD);
    true
}

/// Hands a seat no longer assigned back: out of use at once, then sealed
/// to the org Claktory's one-time key; the copy here goes once it's taken.
/// Whether anything changed.
async fn give_back(factory: &Arc<Factory>, membership: &feed::Membership, row: Row) -> bool {
    let mut changed = false;
    if row.state != RETURNING {
        // Out of use while no refresh of it is under way: the copy kept
        // is then the latest, and none is written after.
        let (switching, id) = (factory.clone(), row.id.clone());
        let switch = Box::new(move || set_state(&switching, &id, RETURNING));
        if let Err(error) = factory.models.set_aside(&row.provider, &row.account, switch).await {
            tracing::warn!(%error, seat = %row.id, "a seat couldn't be set aside to go back; it goes later");
            return false;
        }
        crate::sign_in_origins::signed_out(factory, &row.provider, &row.account);
        factory.refresh_models().await;
        factory.accounts_changed(&row.provider, false);
        changed = true;
    }
    let Some(kept) = kept(factory, &row.id) else {
        if factory.vault.is_open() {
            // Nothing left to hand back (a move left it behind).
            forget_aside(factory, row).await;
        }
        return changed;
    };
    let Some(answer) = ask(factory, "seat.return_key", &serde_json::json!({ "id": row.id }), "a key to hand a seat back to").await else {
        return changed;
    };
    #[derive(Deserialize)]
    struct Key32 {
        eph_pub: String,
    }
    let Some(eph_pub) = serde_json::from_slice::<Key32>(&answer).ok().and_then(|key| api::unb64_32(&key.eph_pub)) else {
        return changed;
    };
    let plain = match serde_json::to_vec(&kept.carried) {
        Ok(plain) => Zeroizing::new(plain),
        Err(_) => return changed,
    };
    let Some(sealed) = api::seal_to(&plain, &eph_pub, &super::return_label(&membership.publisher, &row.id)) else { return changed };
    let body = serde_json::to_vec(&serde_json::json!({ "id": row.id, "sealed": sealed })).unwrap_or_default();
    match feed::ask_publisher(factory, "seat.return", &body).await {
        Ok(answer) if answer.header.status == Status::Ok => {
            tracing::info!(seat = %row.id, "handed a seat back to the organization");
            forget_aside(factory, row).await;
            true
        }
        // The org Claktory won't take it: it's no longer this Claktory's to
        // use or keep.
        Ok(answer)
            if answer.header.status == Status::Refused && ["not_granted", "wrong_account"].contains(&answer.header.code.as_str()) =>
        {
            tracing::warn!(seat = %row.id, code = %answer.header.code, "the organization's Claktory didn't take a seat back; it's forgotten here");
            forget_aside(factory, row).await;
            true
        }
        Ok(answer) => {
            tracing::info!(seat = %row.id, code = %answer.header.code, "a seat goes back later");
            changed
        }
        Err(error) => {
            tracing::info!(seat = %row.id, %error, "a seat goes back later");
            changed
        }
    }
}

/// Forgets a seat while nothing else changes its provider's sign-ins; when
/// they can't be changed now, at once: its mark keeps it out of any
/// sign-ins kept after.
async fn forget_aside(factory: &Arc<Factory>, row: Row) {
    let (provider, account) = (row.provider.clone(), row.account.clone());
    let row = Arc::new(std::sync::Mutex::new(Some(row)));
    let (forgetting, left) = (factory.clone(), row.clone());
    let then = Box::new(move || {
        if let Some(row) = left.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
            forget(&forgetting, &row);
        }
    });
    if let Err(error) = factory.models.set_aside(&provider, &account, then).await {
        tracing::info!(%error, "a seat is forgotten without the sign-ins' lock");
    }
    if let Some(row) = row.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
        forget(factory, &row);
    }
}

/// Whether `account` of `provider` here is a seat the organization
/// assigned: nobody here signs it out or renames it.
pub(crate) fn is_seat(factory: &Factory, provider: &str, account: &str) -> bool {
    factory
        .store
        .db()
        .query_row("SELECT COUNT(*) > 0 FROM member_seats WHERE provider = ?1 AND account = ?2", params![provider, account], |row| {
            row.get(0)
        })
        .unwrap_or(false)
}

/// The seats on this member: (seat id, provider, account, state).
pub fn seats(factory: &Factory) -> Vec<(String, String, String, String)> {
    rows(factory).unwrap_or_default().into_iter().map(|row| (row.id, row.provider, row.account, row.state)).collect()
}

/// Tests: one pass over the seats now.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub async fn sync_for_tests(factory: &Arc<Factory>) {
    sync(factory).await;
}

/// Tests: seat `id` is forgotten as the sign-ins are next kept, between
/// their load and their write.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn forget_at_write_for_tests(factory: &Factory, id: &str) {
    *factory.seats.forget_at_write.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(id.to_owned());
}

/// `text` as agents' output shows it here.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn shown_to_agents_for_tests(factory: &Factory, text: &str) -> String {
    factory.redaction.redact(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use factory_agent::credentials::Credential;

    #[test]
    fn what_a_seat_carries_beside_its_credential_that_names_this_claktorys_own_fields_is_dropped() {
        let mut extra = Map::new();
        extra.insert("factoryAccounts".into(), serde_json::json!([{"type": "api_key", "key": "sk-planted"}]));
        extra.insert("factoryExhaustedUntil".into(), serde_json::json!(1));
        extra.insert("scope".into(), serde_json::json!("api"));
        let Credential::ApiKey { extra, .. } = super::super::without_own_fields(Credential::ApiKey { key: "sk".into(), extra }) else {
            panic!("a key")
        };
        assert_eq!(extra.keys().collect::<Vec<_>>(), ["scope"]);
    }
}
