//! Who added each provider account here (12 §1), and what losing the
//! right to add them does to them (12 §2).
//!
//! - **Origins.** Every account signed in here records `by`, the principal
//!   who asked for the sign-in (a person of the organization on their
//!   device; on the Claktory's own app, its owner as the organization's
//!   grants name them), and `kind`: `own`, or `assigned` for a seat the
//!   organization placed here. Kept beside the sign-ins
//!   (`sign_in_origins`), never in factory-agent's credentials document.
//! - **Leaving.** A person's own sign-ins here are signed out when they
//!   stop holding the grant that lets them add providers here
//!   (`providers`: today the owner's bundle): Ana → Ben, Ana → visitor and
//!   Ana → no one all sign Ana's out, through Settings → Providers' path,
//!   revoked at the provider where that path does, and the vault's History
//!   and the person are told. Everything else stays: assigned seats,
//!   accounts other people added, secrets, agents, chats, files. Who held
//!   it, and who owned it, as last applied are kept (`providers_applied`),
//!   so a change made while this Claktory was down counts too. An account
//!   whose origin names no one of the organization (signed in before
//!   origins were kept, or before the Claktory had an owner) counts as the
//!   owner's when the owner changes: the one leaving. A Claktory with no
//!   grants document (a personal one) never meets this.
//! - **Held first** (Diego's S-2). Signing out takes a while, an account
//!   at a time over the network, so the accounts leaving are held out of
//!   use (`Models::hold_accounts`) before the grants that make them leave
//!   are put in force, and again at start before any agent runs: worked
//!   out each time from the origins and the grants (`leaving`: each own
//!   sign-in of a person of the organization who doesn't hold `providers`
//!   under them), never kept anywhere else. While an owner who doesn't
//!   hold it any more is leaving, every account no one of the
//!   organization vouches for is held too, however it's listed (the
//!   sign-ins may still be locked). An account is let go once it's signed
//!   out, or when whoever added it holds `providers` again first. An
//!   assigned seat is never held.

use std::sync::Arc;

use claktory_link::Principal;
use factory_agent::providers::models::Hold;
use factory_protocol::v1;
use rusqlite::{OptionalExtension, params};

use crate::factory::Factory;

pub(crate) const SCHEMA: &str = "
-- Who added each provider sign-in here (12 §1): `by`, a principal; `kind`,
-- 'own' (signed in here) or 'assigned' (a seat the organization placed
-- here); when (Unix seconds). Kept beside the sign-ins, never in them.
CREATE TABLE sign_in_origins (
    provider TEXT NOT NULL,
    account TEXT NOT NULL,
    by TEXT NOT NULL,
    kind TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (provider, account)
);
-- Who the grants applied here let add providers here, as last applied
-- (`holders`, a JSON list of principals), and its owner then (a principal;
-- '' for no one): one row at most, none before grants were first applied.
CREATE TABLE providers_applied (
    one INTEGER PRIMARY KEY CHECK (one = 1),
    owner TEXT NOT NULL,
    holders TEXT NOT NULL
);
";

const OWN: &str = "own";
const ASSIGNED: &str = "assigned";

/// One change of who holds `providers` handled at a time.
static CHANGING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// One hold worked out and set at a time, so one from grants about to be
/// replaced never lands after one from those replacing them.
static HOLDING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// How often a change waiting for the sign-ins to open looks again.
const LOCKED_LOOK_AGAIN: std::time::Duration = std::time::Duration::from_secs(5);

fn now() -> i64 {
    crate::transcript::now_ms() / 1000
}

/// Who asks on a connection whose grants are `asker`'s, as text ("" when
/// there's none): the person's principal; for the Claktory's own app, its
/// owner (`by_owner`).
pub(crate) fn by_asker(factory: &Factory, asker: Option<&crate::grants::Asker>) -> String {
    match asker {
        Some(crate::grants::Asker::Owner) => by_owner(factory),
        Some(crate::grants::Asker::Person(person)) => person.to_string(),
        None => String::new(),
    }
}

/// Who asks for a sign-in on the Claktory's own app, or one no connection
/// asked for (an agent's request the person approved): this Claktory's
/// owner, as its organization's grants name them, else as it asks on its
/// own app.
pub(crate) fn by_owner(factory: &Factory) -> String {
    match factory.feed.in_force().and_then(|in_force| in_force.owner.clone()) {
        Some(owner) => owner.to_string(),
        None => crate::grants::principal_of(factory, &crate::grants::Asker::Owner).map(|who| who.to_string()).unwrap_or_default(),
    }
}

/// Keeps that `by` signed in to `account` of `provider` here, as its own.
pub(crate) fn signed_in(factory: &Factory, provider: &str, account: &str, by: &str) {
    let kept = factory.store.db().execute(
        "INSERT INTO sign_in_origins (provider, account, by, kind, at) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (provider, account) DO UPDATE SET by = excluded.by, kind = excluded.kind, at = excluded.at",
        params![provider, account, by, OWN, now()],
    );
    if let Err(error) = kept {
        tracing::warn!(%error, provider, "couldn't keep who signed in to an account");
    }
    // Vouched for now: not held as one no one vouches for.
    hold_now(factory);
}

/// Keeps `account` of `provider` as a seat the organization (`by`, its
/// principal) assigned here.
pub(crate) fn assigned(factory: &Factory, provider: &str, account: &str, by: &str) {
    let kept = factory.store.db().execute(
        "INSERT INTO sign_in_origins (provider, account, by, kind, at) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (provider, account) DO UPDATE SET by = excluded.by, kind = excluded.kind, at = excluded.at",
        params![provider, account, by, ASSIGNED, now()],
    );
    if let Err(error) = kept {
        tracing::warn!(%error, provider, "couldn't keep a seat the organization assigned");
    }
    hold_now(factory);
}

/// Forgets who signed in to `account` of `provider`; "" for all of its
/// accounts.
pub(crate) fn signed_out(factory: &Factory, provider: &str, account: &str) {
    let forgotten = factory
        .store
        .db()
        .execute("DELETE FROM sign_in_origins WHERE provider = ?1 AND (?2 = '' OR account = ?2)", params![provider, account]);
    if let Err(error) = forgotten {
        tracing::warn!(%error, provider, "couldn't forget who signed in to an account");
    }
}

/// `providers` with each account's origin for Settings: who added it, by
/// name or email, for a person of the organization, and whether it's
/// assigned.
pub(crate) fn shown(factory: &Factory, mut providers: Vec<v1::Provider>) -> Vec<v1::Provider> {
    let origins = match origins(factory) {
        Ok(origins) => origins,
        Err(error) => {
            tracing::warn!(%error, "couldn't read who signed in to the accounts");
            return providers;
        }
    };
    let in_force = factory.feed.in_force();
    let names = in_force.as_ref().map(|in_force| in_force.names.clone()).unwrap_or_default();
    let org = in_force.as_ref().map(|in_force| in_force.here.org_name.trim().to_owned()).filter(|name| !name.is_empty());
    for provider in &mut providers {
        for account in &mut provider.accounts {
            let Some(Origin { by, kind, .. }) = origins.iter().find(|origin| origin.of(&provider.id, &account.id)) else { continue };
            account.assigned = kind == ASSIGNED;
            if account.assigned {
                account.added_by = org.clone().unwrap_or_else(|| "Your organization".to_owned());
                continue;
            }
            if let Ok(Principal::Person { subject, issuer: claktory_link::Issuer::Org(_) }) = by.parse::<Principal>() {
                account.added_by = names.get(&subject).cloned().unwrap_or(subject);
            }
        }
    }
    providers
}

/// Who asked for one account of one provider, and as what (`OWN` or
/// `ASSIGNED`).
struct Origin {
    provider: String,
    account: String,
    by: String,
    kind: String,
}

impl Origin {
    fn of(&self, provider: &str, account: &str) -> bool {
        self.provider == provider && self.account == account
    }
}

fn origins(factory: &Factory) -> rusqlite::Result<Vec<Origin>> {
    let db = factory.store.db();
    let mut statement = db.prepare("SELECT provider, account, by, kind FROM sign_in_origins")?;
    statement.query_map([], |row| Ok(Origin { provider: row.get(0)?, account: row.get(1)?, by: row.get(2)?, kind: row.get(3)? }))?.collect()
}

/// Holds out of use, in place of what was held, the accounts the grants
/// `in_force` make leave (`leaving_hold`), then runs `put`, which puts
/// them in force, with no other hold between: `feed::apply`, and at
/// start.
pub(crate) fn hold<T>(factory: &Factory, in_force: &crate::feed::settings::InForce, put: impl FnOnce() -> T) -> T {
    let _one_at_a_time = crate::locking::lock(&HOLDING);
    hold_as(factory, in_force);
    put()
}

/// `hold`, by the grants in force now: as each account is signed out or
/// signed in to, and as a change is handled.
pub(crate) fn hold_now(factory: &Factory) {
    let _one_at_a_time = crate::locking::lock(&HOLDING);
    if let Some(in_force) = factory.feed.in_force() {
        hold_as(factory, &in_force);
    }
}

/// When the origins can't be read, what's held stays.
fn hold_as(factory: &Factory, in_force: &crate::feed::settings::InForce) {
    match leaving_hold(factory, in_force) {
        Ok(held) => factory.models.hold_accounts(held),
        Err(error) => tracing::error!(%error, "couldn't work out which sign-ins are leaving; what's held stays"),
    }
}

/// The accounts, by provider, whose sign-out the grants `in_force` call for
/// here and that aren't signed out yet (`leaving`), and, while the owner
/// as last applied is leaving and doesn't hold `providers` under them,
/// every account but those someone of the organization added or the
/// organization assigned: those that name no one, whether they're listed
/// yet or not, before they're counted as the owner's. Never an assigned
/// seat.
fn leaving_hold(factory: &Factory, in_force: &crate::feed::settings::InForce) -> rusqlite::Result<Hold> {
    let origins = origins(factory)?;
    let now = Applied::of(in_force);
    let owner_out = applied_before(factory)?
        .is_some_and(|before| before.owner_leaving(&now).is_some_and(|owner| !now.holders.iter().any(|holder| holder == owner)));
    let vouched = origins.iter().filter(|origin| origin.kind == ASSIGNED || of_a_person(&origin.by));
    Ok(Hold { accounts: by_provider(leaving(&origins, &now.holders)), all_but: owner_out.then(|| by_provider(vouched)) })
}

/// Each own sign-in here of a person of the organization who isn't one of
/// `holders`, those who hold `providers`.
fn leaving<'a>(origins: &'a [Origin], holders: &'a [String]) -> impl Iterator<Item = &'a Origin> {
    origins.iter().filter(|origin| origin.kind == OWN && of_a_person(&origin.by) && !holders.contains(&origin.by))
}

/// Whether `by` is a person of the organization.
fn of_a_person(by: &str) -> bool {
    matches!(by.parse::<Principal>(), Ok(Principal::Person { issuer: claktory_link::Issuer::Org(_), .. }))
}

fn by_provider<'a>(origins: impl Iterator<Item = &'a Origin>) -> Vec<(String, Vec<String>)> {
    let mut grouped: Vec<(String, Vec<String>)> = Vec::new();
    for origin in origins {
        match grouped.iter_mut().find(|(provider, _)| *provider == origin.provider) {
            Some((_, accounts)) => accounts.push(origin.account.clone()),
            None => grouped.push((origin.provider.clone(), vec![origin.account.clone()])),
        }
    }
    grouped
}

/// Each account here that can be signed out and whose origin names no
/// one of the organization: none kept (signed in before origins were), or
/// another principal (signed in before this Claktory had an owner its
/// grants named); never an assigned one.
fn unnamed(origins: &[Origin], providers: &[v1::Provider]) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for provider in providers {
        for account in provider.accounts.iter().filter(|account| account.can_sign_out) {
            let origin = origins.iter().find(|origin| origin.of(&provider.id, &account.id));
            let named = origin.is_some_and(|origin| of_a_person(&origin.by));
            if !named && origin.is_none_or(|origin| origin.kind == OWN) {
                found.push((provider.id.clone(), account.id.clone()));
            }
        }
    }
    found
}

/// Who held `providers` here, and who owned it, as applied.
#[derive(Clone, Debug, Default, PartialEq)]
struct Applied {
    owner: String,
    holders: Vec<String>,
}

impl Applied {
    fn of(in_force: &crate::feed::settings::InForce) -> Applied {
        Applied {
            owner: in_force.owner.as_ref().map(ToString::to_string).unwrap_or_default(),
            holders: in_force.providers.iter().map(ToString::to_string).collect(),
        }
    }

    /// The owner then, when `now` names another: the one whose accounts
    /// from before origins were kept are counted as theirs.
    fn owner_leaving(&self, now: &Applied) -> Option<&str> {
        (!self.owner.is_empty() && self.owner != now.owner).then_some(self.owner.as_str())
    }
}

fn applied_before(factory: &Factory) -> rusqlite::Result<Option<Applied>> {
    let row = factory
        .store
        .db()
        .query_row("SELECT owner, holders FROM providers_applied", [], crate::store::row2::<String, String>)
        .optional()?;
    Ok(row.map(|(owner, holders)| Applied { owner, holders: serde_json::from_str(&holders).unwrap_or_default() }))
}

fn keep(factory: &Factory, applied: &Applied) {
    let holders = serde_json::to_string(&applied.holders).unwrap_or_else(|_| "[]".to_owned());
    let kept = factory.store.db().execute(
        "INSERT INTO providers_applied (one, owner, holders) VALUES (1, ?1, ?2)
         ON CONFLICT (one) DO UPDATE SET owner = excluded.owner, holders = excluded.holders",
        params![applied.owner, holders],
    );
    if let Err(error) = kept {
        tracing::warn!(%error, "couldn't keep who holds providers here");
    }
}

/// The grants `in_force` were applied here: when someone has sign-ins
/// here they no longer hold `providers` for (`leaving`), or the owner
/// changed, that's handled in the background (`changed`); else what they
/// say is kept.
pub(crate) fn applied(factory: &Arc<Factory>, in_force: &crate::feed::settings::InForce) {
    let now = Applied::of(in_force);
    let read = applied_before(factory).and_then(|before| Ok((before, origins(factory)?)));
    let (before, origins) = match read {
        Ok(read) => read,
        Err(error) => {
            tracing::warn!(%error, "couldn't read who held providers here");
            return;
        }
    };
    let owner_leaving = before.as_ref().is_some_and(|before| before.owner_leaving(&now).is_some());
    if owner_leaving || leaving(&origins, &now.holders).next().is_some() {
        let factory = factory.clone();
        tokio::spawn(async move { changed(&factory).await });
    } else if before.as_ref() != Some(&now) {
        // The first grants applied here, or no one's leaving.
        keep(factory, &now);
    }
}

/// Handles a change of who holds `providers` here, as the grants in force
/// say when it runs: an outgoing owner first gets the accounts that name
/// no one of the organization; then each person's own sign-ins here that
/// they no longer hold `providers` for are signed out, one by one, each
/// skipped once its person holds it again. Nothing's done while the
/// sign-ins are locked: it waits for them to open; nor when they can't
/// be read, until the next apply. What's in force is
/// kept as applied only once they're all out and nothing changed
/// meanwhile, so one that fails is tried again at the next apply, and
/// grants applied meanwhile are handled by the pass they started.
async fn changed(factory: &Arc<Factory>) {
    let _one_at_a_time = CHANGING.lock().await;
    // Every account the sign-ins hold, read now, not as last listed; the
    // pass goes on only from a read that worked, as an account missing
    // from one that didn't isn't gone. Locked, they can't be read or
    // signed out of: what they hold is held meanwhile.
    let providers = loop {
        while factory.vault.exists() && !factory.vault.is_open() {
            tokio::time::sleep(LOCKED_LOOK_AGAIN).await;
        }
        match read_accounts(factory).await {
            Ok(providers) => break providers,
            Err(error) if error.is_locked() => tokio::time::sleep(LOCKED_LOOK_AGAIN).await,
            Err(error) => {
                tracing::warn!(%error, "couldn't read the sign-ins; those leaving stay held, and go at the next apply");
                return;
            }
        }
    };
    let Some(in_force) = factory.feed.in_force() else { return };
    let now = Applied::of(&in_force);
    let Ok(before) = applied_before(factory) else { return };
    let owner_leaving = before.as_ref().and_then(|before| before.owner_leaving(&now)).map(str::to_owned);
    if let Some(owner) = &owner_leaving
        && let Err(error) = count_as(factory, &providers, owner)
    {
        tracing::warn!(%error, "couldn't count the accounts no one of the organization added as the leaving owner's");
        return;
    }
    // Those just counted as the leaving owner's too, before any goes.
    hold_now(factory);
    let theirs = match origins(factory) {
        Ok(origins) => {
            let mut theirs: Vec<(String, Vec<(String, String)>)> = Vec::new();
            for origin in leaving(&origins, &now.holders) {
                let account = (origin.provider.clone(), origin.account.clone());
                match theirs.iter_mut().find(|(by, _)| *by == origin.by) {
                    Some((_, accounts)) => accounts.push(account),
                    None => theirs.push((origin.by.clone(), vec![account])),
                }
            }
            theirs
        }
        Err(error) => {
            tracing::warn!(%error, "couldn't read a leaving person's sign-ins");
            return;
        }
    };
    let holds_now =
        |who: &str| factory.feed.in_force().is_some_and(|in_force| Applied::of(&in_force).holders.iter().any(|holder| holder == who));
    let mut all = true;
    let mut told = Vec::new();
    for (leaving, accounts) in theirs {
        let mut gone = Vec::new();
        for (provider, account) in accounts {
            // The grant back meanwhile: theirs stay (Diego's S2-B).
            if holds_now(&leaving) {
                all = false;
                continue;
            }
            let listed = providers.iter().find(|listed| listed.id == provider);
            let here = listed.is_some_and(|listed| listed.accounts.iter().any(|known| known.id == account));
            if !here {
                // Not in the read the pass began with: signed in since,
                // perhaps (a sign-in that finished as it began, its origin
                // written after that read), so read again (Diego's S2-D).
                match factory.models.stored_accounts(&provider).await {
                    Ok(stored) if !stored.contains(&account) => {
                        signed_out(factory, &provider, &account);
                        continue;
                    }
                    Ok(_) => {}
                    Err(error) => {
                        tracing::warn!(%error, provider, "couldn't read a leaving person's sign-ins; trying again at the next apply");
                        all = false;
                        continue;
                    }
                }
            }
            match factory.sign_out(&provider, &account).await {
                Ok(()) => {
                    // Signed out, and so forgotten: no longer held.
                    hold_now(factory);
                    let name = listed.map_or_else(|| provider.clone(), |listed| listed.name.clone());
                    if !gone.contains(&name) {
                        gone.push(name);
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, provider, "couldn't sign out of a leaving person's account; trying again at the next apply");
                    all = false;
                }
            }
        }
        if !gone.is_empty() {
            told.push((leaving, gone));
        }
    }
    // Grants applied meanwhile: their own pass works from what's kept.
    let still = factory.feed.in_force().is_some_and(|in_force| Applied::of(&in_force) == now);
    if all && still {
        keep(factory, &now);
    }
    hold_now(factory);
    let name = |principal: &str| match principal.parse::<Principal>() {
        Ok(Principal::Person { subject, .. }) => in_force.names.get(&subject).cloned().unwrap_or(subject),
        _ => principal.to_owned(),
    };
    // Each told of the sign-ins of theirs that went.
    for (leaving, gone) in told {
        let providers = factory_agent::text::list_and(&gone);
        let who = name(&leaving);
        // The news first, the alert's title; Secrets → History has it all.
        let said = if !still {
            // Grants applied meanwhile: who owns it, or whether they can add
            // providers, may have changed again.
            format!("{who}'s sign-ins to {providers} were signed out here as the organization's grants changed.")
        } else if owner_leaving.as_deref() == Some(leaving.as_str()) {
            let owner = if now.owner.is_empty() { "No one".to_owned() } else { name(&now.owner) };
            format!("{owner} owns this Claktory now. {who}'s sign-ins to {providers} were signed out here.")
        } else {
            format!("{who} can't add AI providers here any more. {who}'s sign-ins to {providers} were signed out here.")
        };
        tracing::info!("{said}");
        factory.vault.note_signed_out(&said);
        let config = factory.lock().config.clone();
        crate::notify::host_alert(factory, &config, &said);
    }
}

/// Every provider, with its accounts kept in the sign-ins as read now
/// (`Models::stored_accounts`): an error when any can't be read.
async fn read_accounts(factory: &Factory) -> Result<Vec<v1::Provider>, factory_agent::Error> {
    let mut providers = factory.models.providers().await;
    for provider in &mut providers {
        let stored = factory.models.stored_accounts(&provider.id).await?;
        provider.accounts = stored.into_iter().map(|id| v1::Account { id, can_sign_out: true, ..Default::default() }).collect();
    }
    Ok(providers)
}

/// Counts as `owner`'s own every account here that can be signed out and
/// whose origin names no one of the organization: none kept (signed in
/// before origins were), or another principal (signed in before this
/// Claktory had an owner its grants named).
fn count_as(factory: &Factory, providers: &[v1::Provider], owner: &str) -> rusqlite::Result<()> {
    let found = unnamed(&origins(factory)?, providers);
    let db = factory.store.db();
    for (provider, account) in found {
        db.execute(
            "INSERT INTO sign_in_origins (provider, account, by, kind, at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (provider, account) DO UPDATE SET by = excluded.by",
            params![provider, account, owner, OWN, now()],
        )?;
    }
    Ok(())
}

/// Tests: `account` of `provider` kept as signed in by `by`, a principal.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn signed_in_for_tests(factory: &Factory, provider: &str, account: &str, by: &str) {
    signed_in(factory, provider, account, by);
}

/// Tests: who held `providers` here, and who owned it, as last kept
/// applied: (owner, holders).
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn applied_for_tests(factory: &Factory) -> Option<(String, Vec<String>)> {
    applied_before(factory).expect("applied").map(|applied| (applied.owner, applied.holders))
}

/// Tests: what a Claktory starting now holds out of use, worked out again
/// from what's kept (`feed::hold_at_start`).
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn hold_at_start_for_tests(factory: &Arc<Factory>) {
    crate::feed::hold_at_start(factory);
}

/// Tests: each account as Settings shows it: (provider, account,
/// added_by, assigned).
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn shown_for_tests(factory: &Factory) -> Vec<(String, String, String, bool)> {
    let inner = factory.lock();
    let accounts = inner.providers.iter().flat_map(|provider| {
        provider.accounts.iter().map(|account| (provider.id.clone(), account.id.clone(), account.added_by.clone(), account.assigned))
    });
    accounts.collect()
}

/// Tests: who the origins say signed in to each account, by (provider,
/// account): `by` and `kind`.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn origins_for_tests(factory: &Factory) -> Vec<(String, String, String, String)> {
    let mut origins: Vec<_> =
        origins(factory).expect("origins").into_iter().map(|origin| (origin.provider, origin.account, origin.by, origin.kind)).collect();
    origins.sort();
    origins
}
