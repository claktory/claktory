//! Vault halves over the feed (`vault.share`): on a member of an
//! organization, the vault's account protector takes its service share
//! from the org Claktory instead of claktory.com (`account.rs`), so the
//! member's disk alone opens nothing.
//!
//! - **The org Claktory** keeps `K_share` sealed in its vault's `kept`,
//!   never a secret anyone can be granted, and gives each of its Claktories
//!   its share as claktory.com does (`claktory_account::protocol`): `S =
//!   HMAC(K_share, "claktory share v1" 0 endpoint 0 epoch)`, sealed to the
//!   asker's one-time key with the same label as its associated data. Only
//!   a Claktory asking for its own (`link::Need::ItsOwn`), one a minute,
//!   for its current epoch or the one before it, until the Claktory
//!   confirms it holds the current one (`vault.confirm`): from then on the
//!   one before is refused, as only a copy of an older disk asks for it,
//!   and the admin is alerted.
//! - **Moving an epoch** (`move_epoch`) tells the Claktory (`vault.moved`),
//!   which seals its vault under the new share and confirms; until it does,
//!   the old share still opens it, so a crash between the two can't lock
//!   out a Claktory that has no recovery key. It also confirms every 10
//!   minutes, in case it wasn't told.
//! - **A member** protects its vault itself (`keep`, which the feed
//!   starts): once it's pinned and its organization's directory lists it,
//!   its vault (made if there's none) is sealed under its disk's share (L,
//!   the account's `share.key`) and the org Claktory's, in place of any
//!   other way it opened by itself. After a start, its vault stays locked
//!   until the org Claktory answers, asked again with a growing wait.

use std::sync::{Arc, Weak};
use std::time::Duration;

use claktory_account::protocol::{self as api, Ephemeral, Share, ShareRequest};
use claktory_link::envelope::Status;
use claktory_link::{Key, Place};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::{Vault, VaultError};
use crate::factory::Factory;
use crate::feed::{self, Role};
use crate::link::{self, Refusal, Served};

pub(crate) const SCHEMA: &str = "
-- Organizations, on the org Claktory: each of its Claktories' vault share,
-- by endpoint (hex): its current epoch, the highest epoch given to it, when
-- one was last given (unix seconds), and the highest epoch no longer given
-- (the Claktory confirmed it holds a later one).
CREATE TABLE org_shares (
    member TEXT PRIMARY KEY,
    epoch INTEGER NOT NULL,
    released INTEGER NOT NULL DEFAULT 0,
    released_at INTEGER NOT NULL DEFAULT 0,
    retired INTEGER NOT NULL DEFAULT 0,
    -- When a share no longer given was last asked for, and when the admin
    -- was last alerted of it (unix seconds).
    retired_asked_at INTEGER NOT NULL DEFAULT 0,
    retired_alerted_at INTEGER NOT NULL DEFAULT 0,
    -- Until when (unix seconds) an admin lets it open with the share
    -- before once more; 0 when no one does.
    once INTEGER NOT NULL DEFAULT 0
);
";

/// What `kept` names the org Claktory's `K_share`.
const NAME: &str = "organization-share-key";
/// A Claktory's share is given once a minute at most, as claktory.com
/// gives its own.
const GAP: i64 = 60;
/// How long an admin's letting a Claktory open with the share before
/// its current one lasts, if it doesn't ask meanwhile.
const ONCE_FOR: i64 = 3600;
/// The admin is alerted of a share no longer given asked for once an hour
/// per Claktory at most; History keeps every one.
const ALERT_GAP: i64 = 3600;
/// How long a member waits before asking again for its share while the
/// org Claktory doesn't answer: these, then the last one each time.
const RETRIES: [Duration; 5] =
    [Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(5), Duration::from_secs(10), Duration::from_secs(30)];
const RETRY_LAST: Duration = Duration::from_secs(60);
/// How often a member confirms its epoch with the org Claktory, when
/// nothing told it to sooner.
const CONFIRM_EVERY: Duration = Duration::from_secs(600);

/// What the organization's protector keeps to ask for its share again.
#[derive(Debug, Serialize, Deserialize)]
struct Params {
    /// The organization's key, base64url.
    org: String,
    epoch: u64,
}

impl Vault {
    /// The org Claktory's `K_share`, made the first time it's asked for.
    fn organization_share_key(&self) -> Result<Zeroizing<[u8; 32]>, VaultError> {
        self.kept_random(NAME)
    }

    /// Shows in the vault's History that a Claktory asked for a share in a
    /// way that's unusual.
    fn note_share(&self, detail: &str) -> Result<(), VaultError> {
        let inner = self.lock();
        Self::log(Self::db(&inner)?, "", "", "share", "", "", detail)
    }
}

fn now() -> i64 {
    crate::transcript::now_ms() / 1000
}

/// Serves `vault.share` and `vault.confirm` on the org Claktory, to a
/// Claktory for itself.
pub(crate) fn serve(factory: &Factory) {
    let share: link::Method = Arc::new(|factory, _, place, body| Box::pin(async move { release(&factory, &place, &body) }));
    link::serve_method(factory, "vault.share", Served { need: link::Need::ItsOwn, method: share });
    let confirm: link::Method = Arc::new(|factory, _, place, body| Box::pin(async move { confirmed(&factory, &place, &body) }));
    link::serve_method(factory, "vault.confirm", Served { need: link::Need::ItsOwn, method: confirm });
}

/// Serves `vault.moved` on a member, from the organization: its epoch
/// moved, so it confirms now.
pub(crate) fn serve_member(factory: &Factory) {
    let moved: link::Method = Arc::new(|factory, _, _, _| {
        Box::pin(async move {
            factory.feed.changed().notify_one();
            Ok(b"{}".to_vec())
        })
    });
    link::serve_method(factory, "vault.moved", Served { need: link::Need::Organization, method: moved });
}

/// `vault.confirm`'s body and answer: the epoch the Claktory holds, and its
/// current one.
#[derive(Debug, Serialize, Deserialize)]
struct Epoch {
    epoch: u64,
}

fn bad_request() -> Refusal {
    Refusal::refused("bad_request", "")
}

fn internal(error: impl std::fmt::Display) -> Refusal {
    tracing::error!(%error, "could not give a Claktory its vault share");
    Refusal { status: Status::Error, code: "internal".to_owned(), message: String::new() }
}

/// Why a share wasn't given, or how it was.
enum Given {
    Sealed { epoch: u64, sealed: String, unusual: bool, once: bool },
    /// An epoch the Claktory confirmed it no longer holds, and whether the
    /// admin is alerted of it.
    Retired { epoch: u64, alert: bool },
}

/// The share of the Claktory at `place` (the asker's own), sealed to the
/// one-time key its request names.
fn release(factory: &Factory, place: &Place, body: &[u8]) -> Result<Vec<u8>, Refusal> {
    if !feed::membership(factory).is_some_and(|membership| membership.role == Role::Org) {
        return Err(Refusal::refused("not_here", "This isn't the organization's Claktory."));
    }
    let Place::Claktory(member) = place else { return Err(bad_request()) };
    let asked: ShareRequest = serde_json::from_slice(body).map_err(|_| bad_request())?;
    let eph_pub = api::unb64_32(&asked.eph_pub).ok_or_else(bad_request)?;
    let k_share = factory
        .vault
        .organization_share_key()
        .map_err(|_| Refusal::refused("unavailable", "The organization's secrets are locked. Try again in a moment."))?;
    let id = member.hex();
    let now = now();
    let given = {
        let db = factory.store.db();
        db.execute("INSERT OR IGNORE INTO org_shares (member, epoch) VALUES (?1, 1)", [&id]).map_err(internal)?;
        let (current, released, released_at, retired): (i64, i64, i64, i64) = db
            .query_row("SELECT epoch, released, released_at, retired FROM org_shares WHERE member = ?1", [&id], crate::store::row4)
            .map_err(internal)?;
        let (asked_at, alerted_at, once_until): (i64, i64, i64) = db
            .query_row("SELECT retired_asked_at, retired_alerted_at, once FROM org_shares WHERE member = ?1", [&id], crate::store::row3)
            .map_err(internal)?;
        let (current, released, retired) = (current as u64, released as u64, retired as u64);
        let epoch = asked.epoch.unwrap_or(current);
        let previous = current.checked_sub(1).filter(|previous| *previous > 0);
        if epoch == 0 || epoch > current {
            return Err(Refusal::refused("invalid_request", "Only the current epoch's share or the one before it is given."));
        }
        // The share before, let through once by an admin.
        let once = once_until > now && Some(epoch) == previous && epoch <= retired;
        if epoch <= retired && !once {
            if (now - asked_at).abs() < GAP {
                return Err(Refusal::refused("rate_limited", "A Claktory's share is given once a minute. Try again in a minute."));
            }
            let alert = (now - alerted_at).abs() >= ALERT_GAP;
            db.execute(
                "UPDATE org_shares SET retired_asked_at = ?2, retired_alerted_at = CASE WHEN ?3 THEN ?2 ELSE retired_alerted_at END WHERE member = ?1",
                rusqlite::params![id, now, alert],
            )
            .map_err(internal)?;
            Given::Retired { epoch, alert }
        } else {
            if epoch != current && Some(epoch) != previous {
                return Err(Refusal::refused("invalid_request", "Only the current epoch's share or the one before it is given."));
            }
            if (now - released_at).abs() < GAP {
                return Err(Refusal::refused("rate_limited", "A Claktory's share is given once a minute. Try again in a minute."));
            }
            let share = api::derive_share(&k_share, &id, epoch);
            let sealed = api::seal_share(&share, &eph_pub, &id, epoch).ok_or_else(bad_request)?;
            db.execute(
                "UPDATE org_shares SET released = MAX(released, ?2), released_at = ?3, once = CASE WHEN ?4 THEN 0 ELSE once END
                 WHERE member = ?1",
                rusqlite::params![id, epoch as i64, now, once],
            )
            .map_err(internal)?;
            Given::Sealed { epoch, sealed, unusual: Some(epoch) == previous && released >= current && !once, once }
        }
    };
    let name = || named(factory, member);
    match given {
        Given::Sealed { epoch, sealed, unusual, once } => {
            if once {
                tracing::warn!(claktory = %id, epoch, "a Claktory was given the vault share before its current one, once, as an admin allowed");
                note(factory, &format!("{} opened with the share of its secrets it replaced, once, as an admin allowed.", name()));
            }
            if unusual {
                tracing::warn!(claktory = %id, epoch, "a Claktory asked for its earlier vault share after its current one was given");
                note(factory, &format!("{} asked for its secrets' earlier share after it was given its current one, before it confirmed it.", name()));
            }
            serde_json::to_vec(&Share { epoch, sealed_share: sealed }).map_err(internal)
        }
        Given::Retired { epoch, alert } => {
            let name = name();
            tracing::warn!(claktory = %id, epoch, "a Claktory asked for a vault share it no longer holds; refused");
            note(factory, &format!("{name} asked for a share of its secrets it replaced, and was refused. A copy of an older disk of it asks this way."));
            if alert {
                let config = factory.lock().config.clone();
                let alert = format!(
                    "{name} asked for an old share of its secrets. It was refused: {name} replaced that share, and only a copy of an older disk of it asks for it. Secrets → History keeps it."
                );
                crate::notify::host_alert(factory, &config, &alert);
            }
            Err(Refusal::refused("retired", "That share was replaced."))
        }
    }
}

/// Shows `detail` in the vault's History.
fn note(factory: &Factory, detail: &str) {
    if let Err(error) = factory.vault.note_share(detail) {
        tracing::error!(%error, "could not show an unusual share in the vault's History");
    }
}

/// A Claktory confirms the epoch it holds: once that's its current one,
/// given to it, the ones before are no longer given. Its current epoch.
fn confirmed(factory: &Factory, place: &Place, body: &[u8]) -> Result<Vec<u8>, Refusal> {
    if !feed::membership(factory).is_some_and(|membership| membership.role == Role::Org) {
        return Err(Refusal::refused("not_here", "This isn't the organization's Claktory."));
    }
    let Place::Claktory(member) = place else { return Err(bad_request()) };
    let held: Epoch = serde_json::from_slice(body).map_err(|_| bad_request())?;
    let id = member.hex();
    let db = factory.store.db();
    db.execute("INSERT OR IGNORE INTO org_shares (member, epoch) VALUES (?1, 1)", [&id]).map_err(internal)?;
    let (current, released): (i64, i64) =
        db.query_row("SELECT epoch, released FROM org_shares WHERE member = ?1", [&id], crate::store::row2).map_err(internal)?;
    let current = current as u64;
    if held.epoch == current && released as u64 >= current {
        let retired = current.saturating_sub(1) as i64;
        let changed = db
            .execute("UPDATE org_shares SET retired = ?2 WHERE member = ?1 AND retired < ?2", rusqlite::params![id, retired])
            .map_err(internal)?;
        if changed > 0 {
            tracing::info!(claktory = %id, retired, "a Claktory holds its current vault share; the ones before are no longer given");
        }
    }
    serde_json::to_vec(&Epoch { epoch: current }).map_err(internal)
}

/// The Claktory at `key` as the directory names it, else its endpoint.
pub(crate) fn named(factory: &Factory, key: &Key) -> String {
    let id = key.hex();
    let listed = feed::documents(factory)
        .into_iter()
        .filter(|document| document.topic == "directory")
        .filter_map(|document| serde_json::from_value::<feed::Directory>(document.body).ok())
        .flat_map(|directory| directory.places)
        .find(|place| place.id == id && !place.name.is_empty());
    match listed {
        Some(place) => format!("{} ({})", place.name, &id[..12]),
        None => format!("Claktory {}", &id[..12]),
    }
}

/// On the org Claktory: moves the Claktory at `member` to a new epoch and
/// tells it, so it seals its vault under the new share and confirms; the
/// one before is given until it does, then never again (a copy of its
/// disk from before opens nothing). Its new epoch.
pub async fn move_epoch(factory: &Arc<Factory>, member: &Key) -> Result<u64, String> {
    let epoch = next_epoch(factory, member)?;
    tell_moved(factory, member).await;
    Ok(epoch)
}

/// Tells `member` its epoch moved; it confirms within 10 minutes anyway.
async fn tell_moved(factory: &Arc<Factory>, member: &Key) {
    if let Err(error) = feed::call_as_organization(factory, *member, "vault.moved", b"{}").await {
        tracing::info!(%error, claktory = %member.hex(), "couldn't tell a Claktory its vault share moved; it confirms on its own");
    }
}

/// On the org Claktory: lets the Claktory at `member` open with the share
/// before its current one once more, for one that's refused it though it
/// still holds it (someone with a copy of its disk confirmed the current
/// one first). Shown in the vault's History, naming `by`. Whoever calls it
/// checks that `by` may.
pub fn allow_previous_once(factory: &Factory, member: &Key, by: &str) -> Result<(), String> {
    let id = member.hex();
    let changed = factory
        .store
        .db()
        .execute(
            "UPDATE org_shares SET once = ?2 WHERE member = ?1 AND epoch > 1",
            rusqlite::params![id, now() + ONCE_FOR],
        )
        .map_err(|error| error.to_string())?;
    if changed == 0 {
        return Err("That Claktory has no share before its current one.".to_owned());
    }
    tracing::warn!(claktory = %id, %by, "an admin let a Claktory open with its previous vault share once");
    note(factory, &format!("{by} let {} open with the share of its secrets it replaced, once.", named(factory, member)));
    Ok(())
}

/// `move_epoch`'s new epoch, without telling the Claktory. Refused while
/// the last move isn't confirmed: only the current share and the one
/// before are given, so a Claktory sealed two moves back would never open.
fn next_epoch(factory: &Factory, member: &Key) -> Result<u64, String> {
    let db = factory.store.db();
    let moved = db
        .query_row(
            "INSERT INTO org_shares (member, epoch) VALUES (?1, 1) ON CONFLICT (member) DO UPDATE SET epoch = epoch + 1
                 WHERE retired >= epoch - 1
             RETURNING epoch",
            [member.hex()],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let epoch = moved.ok_or("This Claktory hasn't confirmed its last move yet: it can move again once it has.")?;
    Ok(epoch as u64)
}

/// Why a member didn't get its share.
#[derive(Debug)]
enum Asked {
    /// The org Claktory didn't answer, or can't give it now.
    Unreachable(String),
    /// Asked again too soon.
    TooSoon,
    /// The org Claktory refused it, with this code.
    Refused(String),
    /// What came back isn't this Claktory's share.
    BadAnswer,
}

impl std::fmt::Display for Asked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Asked::Unreachable(why) => f.write_str(why),
            Asked::TooSoon => f.write_str("asked again too soon"),
            Asked::Refused(code) => write!(f, "the organization's Claktory refused: {code}"),
            Asked::BadAnswer => f.write_str("the organization's Claktory answered with something else"),
        }
    }
}

/// Asks the org Claktory for this Claktory's share at `epoch` (None: its
/// current one): the epoch and the share, opened.
async fn ask(factory: &Arc<Factory>, epoch: Option<u64>) -> Result<(u64, Zeroizing<[u8; 32]>), Asked> {
    let here = link::here(factory).ok_or_else(|| Asked::Unreachable("this Claktory has no endpoint yet".to_owned()))?;
    let ephemeral = Ephemeral::new();
    let body = serde_json::to_vec(&ShareRequest { eph_pub: ephemeral.public_b64(), epoch }).map_err(|_| Asked::BadAnswer)?;
    let answer = feed::ask_publisher(factory, "vault.share", &body).await.map_err(Asked::Unreachable)?;
    if answer.header.status != Status::Ok {
        return Err(match answer.header.code.as_str() {
            "rate_limited" => Asked::TooSoon,
            "unavailable" | "internal" => Asked::Unreachable(format!("the organization's Claktory can't give it now ({})", answer.header.code)),
            code => Asked::Refused(code.to_owned()),
        });
    }
    let share: Share = serde_json::from_slice(&answer.body).map_err(|_| Asked::BadAnswer)?;
    if epoch.is_some_and(|epoch| epoch != share.epoch) {
        return Err(Asked::BadAnswer);
    }
    let opened = ephemeral.open(&share.sealed_share, &here.hex(), share.epoch).ok_or(Asked::BadAnswer)?;
    Ok((share.epoch, opened))
}

/// Tells the org Claktory this Claktory holds `epoch`: its current epoch.
async fn confirm(factory: &Arc<Factory>, epoch: u64) -> Result<u64, Asked> {
    let body = serde_json::to_vec(&Epoch { epoch }).map_err(|_| Asked::BadAnswer)?;
    let answer = feed::ask_publisher(factory, "vault.confirm", &body).await.map_err(Asked::Unreachable)?;
    if answer.header.status != Status::Ok {
        return Err(Asked::Refused(answer.header.code));
    }
    serde_json::from_slice::<Epoch>(&answer.body).map(|current| current.epoch).map_err(|_| Asked::BadAnswer)
}

/// L ‖ S: this computer's share and the organization's.
fn shares(factory: &Factory, share: &[u8; 32]) -> Result<Zeroizing<Vec<u8>>, String> {
    let local = factory.account.local_share().map_err(|error| error.to_string())?;
    Ok(Zeroizing::new([local.as_slice(), share.as_slice()].concat()))
}

/// On a member: protects its vault with its organization, at its current
/// epoch, so from the next start it opens only with the org Claktory's
/// share; the vault is made if there's none, only once the share came, so
/// a member never keeps a vault its disk alone opens for want of an
/// answer. Its epoch.
pub(crate) async fn protect(factory: &Arc<Factory>) -> Result<u64, String> {
    let membership = feed::membership(factory).filter(|membership| membership.role == Role::Member);
    let Some(membership) = membership else { return Err("This isn't one of an organization's members.".to_owned()) };
    let (epoch, share) = ask(factory, None).await.map_err(|why| format!("Couldn't get the organization's share: {why}."))?;
    let shares = shares(factory, &share)?;
    if !factory.vault.exists() {
        factory.vault.create(None, false).map_err(|error| error.to_string())?;
    }
    let params = serde_json::to_string(&Params { org: membership.org.b64(), epoch }).map_err(|error| error.to_string())?;
    factory.vault.protect_with_organization(&membership.org.b64(), &params, &shares).map_err(|error| error.to_string())?;
    factory.vault_changed();
    tracing::info!(epoch, "the vault is protected by the organization's share");
    Ok(epoch)
}

/// What a try came to.
enum Tried {
    /// Nothing to do: the vault is open and the organization's, or isn't
    /// this Claktory's to open or protect now.
    Nothing,
    Done,
    /// Try again after this long.
    Again(Duration),
    /// The share doesn't open the vault: asking again won't.
    Stop,
}

/// What a member's vault needs now.
enum Needs {
    Nothing,
    /// To be protected by the organization: it opens otherwise (or there's
    /// none), and the directory lists this Claktory.
    Protecting,
    /// To be opened with the organization's share.
    Opening(Params),
}

fn needs(factory: &Factory) -> Needs {
    let member = feed::membership(factory).filter(|membership| membership.role == Role::Member);
    let Some(membership) = member else { return Needs::Nothing };
    // Locked mode: only the person opens it, with what they keep.
    if factory.vault.locked_mode() {
        return Needs::Nothing;
    }
    let params = factory.vault.organization_params().and_then(|params| serde_json::from_str::<Params>(&params).ok());
    match params {
        Some(params) if params.org == membership.org.b64() => {
            if factory.vault.is_open() {
                Needs::Nothing
            } else {
                Needs::Opening(params)
            }
        }
        // A vault that's locked and not the organization's opens only by the
        // person's hand; once it's open it's protected.
        _ if factory.vault.exists() && !factory.vault.is_open() => Needs::Nothing,
        _ if feed::lists_here(factory) => Needs::Protecting,
        _ => Needs::Nothing,
    }
}

/// One try at what a member's vault needs.
async fn try_keep(factory: &Arc<Factory>, tries: usize) -> Tried {
    let later = || RETRIES.get(tries).copied().unwrap_or(RETRY_LAST);
    let params = match needs(factory) {
        Needs::Nothing => return Tried::Nothing,
        Needs::Protecting => {
            return match protect(factory).await {
                Ok(_) => Tried::Done,
                Err(error) => {
                    tracing::info!(%error, "couldn't protect the vault with the organization's share yet; trying again");
                    Tried::Again(later())
                }
            };
        }
        Needs::Opening(params) => params,
    };
    match ask(factory, Some(params.epoch)).await {
        Ok((_, share)) => match shares(factory, &share).and_then(|shares| {
            factory.vault.open_with_organization(&shares).map_err(|error| error.to_string())
        }) {
            Ok(true) => {
                tracing::info!("the vault is open: the organization's Claktory gave its share");
                factory.vault_changed();
                Tried::Done
            }
            Ok(false) => {
                tracing::error!("the organization's share doesn't open the vault");
                Tried::Stop
            }
            Err(error) => {
                tracing::error!(error, "could not open the vault with the organization's share");
                Tried::Stop
            }
        },
        Err(Asked::TooSoon) => Tried::Again(Duration::from_secs(GAP as u64 + 1)),
        Err(Asked::Refused(code)) if code == "retired" => {
            tracing::error!("the organization's Claktory no longer gives the share this vault was sealed under: this is a copy of an older disk");
            Tried::Stop
        }
        Err(why) => {
            tracing::info!(%why, "couldn't get the vault's share from the organization's Claktory; trying again");
            Tried::Again(later())
        }
    }
}

/// The organization's protector's params, while it protects this member's
/// open vault.
fn held_open(factory: &Factory) -> Option<Params> {
    let membership = feed::membership(factory).filter(|membership| membership.role == Role::Member)?;
    if !factory.vault.is_open() {
        return None;
    }
    let params = serde_json::from_str::<Params>(&factory.vault.organization_params()?).ok()?;
    (params.org == membership.org.b64()).then_some(params)
}

/// Confirms the epoch this member holds, sealing its vault under a new one
/// first if its epoch moved. Err: try again after this long.
async fn settle(factory: &Arc<Factory>, held: u64, tries: usize) -> Result<(), Duration> {
    let later = || RETRIES.get(tries).copied().unwrap_or(RETRY_LAST);
    let current = confirm(factory, held).await.map_err(|why| {
        tracing::info!(%why, "couldn't confirm the vault's share with the organization's Claktory; trying again");
        later()
    })?;
    if current <= held {
        return Ok(());
    }
    let epoch = protect(factory).await.map_err(|error| {
        tracing::info!(%error, "couldn't seal the vault under its new share yet; trying again");
        later()
    })?;
    match confirm(factory, epoch).await {
        Ok(_) => Ok(()),
        Err(why) => {
            tracing::info!(%why, "couldn't confirm the vault's new share; trying again");
            Err(later())
        }
    }
}

/// On a member: protects its vault with the organization once its
/// directory lists it, opens it with the org Claktory's share after a
/// start, asking again with a growing wait until it answers, and confirms
/// its epoch (sealing it under a new one when it moved) when told and every
/// 10 minutes. Work that needs no secret goes on meanwhile. Looked at
/// again whenever the feed changes or the organization says its epoch
/// moved.
pub(crate) async fn keep(factory: Weak<Factory>) {
    let mut tries = 0;
    let mut confirmed: Option<std::time::Instant> = None;
    let mut woken = false;
    loop {
        let Some(strong) = factory.upgrade() else { return };
        let changed = strong.feed.changed();
        let wait = match try_keep(&strong, tries).await {
            Tried::Nothing => match held_open(&strong) {
                Some(params) if woken || confirmed.is_none_or(|at| at.elapsed() >= CONFIRM_EVERY) => {
                    match settle(&strong, params.epoch, tries).await {
                        Ok(()) => {
                            tries = 0;
                            confirmed = Some(std::time::Instant::now());
                            RETRY_LAST
                        }
                        Err(wait) => {
                            tries += 1;
                            wait
                        }
                    }
                }
                _ => {
                    tries = 0;
                    RETRY_LAST
                }
            },
            Tried::Done => {
                tries = 0;
                confirmed = None;
                Duration::ZERO
            }
            Tried::Again(wait) => {
                tries += 1;
                wait
            }
            Tried::Stop => return,
        };
        drop(strong);
        woken = tokio::time::timeout(wait, changed.notified()).await.is_ok();
    }
}

/// Tests: the epoch the organization protects this Claktory's vault at,
/// if it does.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn protected_for_tests(factory: &Factory) -> Option<u64> {
    factory.vault.organization_params().and_then(|params| serde_json::from_str::<Params>(&params).ok()).map(|params| params.epoch)
}

/// Tests: `protect`.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub async fn protect_for_tests(factory: &Arc<Factory>) -> Result<u64, String> {
    protect(factory).await
}

/// Tests: whether this Claktory's vault is open.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn vault_open_for_tests(factory: &Factory) -> bool {
    factory.vault.is_open()
}

/// Tests: `move_epoch`'s new epoch, the Claktory not told.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn next_epoch_for_tests(factory: &Factory, member: &Key) -> Result<u64, String> {
    next_epoch(factory, member)
}

/// Tests: `move_epoch`'s telling the Claktory.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub async fn tell_moved_for_tests(factory: &Arc<Factory>, member: &Key) {
    tell_moved(factory, member).await
}

/// Tests: the highest epoch the org Claktory no longer gives `member`.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn retired_for_tests(factory: &Factory, member: &Key) -> u64 {
    let db = factory.store.db();
    db.query_row("SELECT retired FROM org_shares WHERE member = ?1", [member.hex()], |row| row.get::<_, i64>(0)).unwrap_or(0) as u64
}

/// Tests: asks the org Claktory for this Claktory's share at `epoch`, as
/// a member would; the epoch given, or the refusal's code.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub async fn ask_for_tests(factory: &Arc<Factory>, epoch: Option<u64>) -> Result<u64, String> {
    match ask(factory, epoch).await {
        Ok((epoch, _)) => Ok(epoch),
        Err(Asked::TooSoon) => Err("rate_limited".to_owned()),
        Err(Asked::Refused(code)) => Err(code),
        Err(why) => Err(why.to_string()),
    }
}

/// Tests: the titles of the alerts kept in Needs you here.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn alerts_for_tests(factory: &Factory) -> Vec<String> {
    let db = factory.store.db();
    let read = db.prepare("SELECT title FROM alerts").and_then(|mut statement| statement.query_map([], |row| row.get(0))?.collect());
    read.unwrap_or_default()
}
