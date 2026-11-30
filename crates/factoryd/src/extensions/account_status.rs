//! account_status: an admin agent reads what Settings → Account shows of
//! this Claktory's account at claktory.com and of its vault, as states.
//! It reads only what Claktory holds now: it never asks the account
//! service, so it can't set off a check-in or time one. Nothing secret goes
//! into it: no token, code, key, share, passphrase hint or count of tries.
//! The one piece of text from outside, the account's problem as the person
//! sees it, comes hidden (the reader's redaction), cut short and fenced as
//! claktory.com's own words, and only beside `trouble`.

use factory_agent::ToolResult;
use factory_protocol::v1::{self, ClaktoryAccountState as State};
use serde::Serialize;
use serde_json::json;

use crate::factory::Factory;

pub(crate) const TOOL: &str = "account_status";

pub(crate) const DESCRIPTION: &str = "Whether this Claktory is signed in to its Claktory account (claktory.com), and whether its vault is locked and why, as Settings → Account shows them. Read only: signing in and out, codes, the recovery key, the passphrase and unlocking the vault are the person's, in Settings → Account.";

/// The most of the account's problem text an agent reads.
const PROBLEM_MOST: usize = 500;

/// Where the account stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Account {
    /// Signing in to claktory.com is off in this Claktory.
    Off,
    SignedOut,
    AwaitingCode,
    AwaitingApproval,
    SignedIn,
    /// claktory.com removed this Claktory from the account.
    Revoked,
}

/// Why the vault is locked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum LockReason {
    /// Locked mode: it opens only with the passphrase or the recovery key.
    LockedMode,
    /// The account has a problem, so claktory.com can't open it now.
    AccountProblem,
    /// Claktory is opening it with claktory.com.
    UnlockingWithAccount,
    /// Only the recovery key opens it.
    NeedsRecoveryKey,
}

fn account_state(view: Option<&v1::ClaktoryAccount>) -> Account {
    match view.map(v1::ClaktoryAccount::state) {
        None => Account::Off,
        Some(State::SignedIn) => Account::SignedIn,
        Some(State::AwaitingCode) => Account::AwaitingCode,
        Some(State::AwaitingApproval) => Account::AwaitingApproval,
        Some(State::Revoked) => Account::Revoked,
        Some(_) => Account::SignedOut,
    }
}

/// Why a vault that isn't open is locked, in the order
/// `crate::vault::signins::locked_why` words it.
fn locked_because(problem: bool, locked_mode: bool, with_account: bool) -> LockReason {
    if problem {
        LockReason::AccountProblem
    } else if locked_mode {
        LockReason::LockedMode
    } else if with_account {
        LockReason::UnlockingWithAccount
    } else {
        LockReason::NeedsRecoveryKey
    }
}

/// "m…@example.com", as a code's answer shows where it went.
fn masked(email: &str) -> String {
    match email.split_once('@') {
        Some((user, domain)) => format!("{}…@{domain}", user.chars().next().map(String::from).unwrap_or_default()),
        None => email.to_owned(),
    }
}

/// "12 Nov 2026", here; None when it can't be read.
fn day(ms: i64) -> Option<String> {
    let at = jiff::Timestamp::from_millisecond(ms).ok()?;
    Some(at.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%-d %b %Y").to_string())
}

pub(crate) fn run(factory: &Factory, asker: &str, _args: serde_json::Value) -> Result<ToolResult, String> {
    let (view, person, agents_waiting, config) = {
        let inner = factory.lock();
        if !inner.config.agent(asker).is_some_and(crate::proposals::is_admin) {
            return Err("Only an admin agent reads the account's status.".to_owned());
        }
        let view = factory.account.view(&inner.config.account);
        (view, inner.config.person().to_owned(), factory.agents_waiting_for_vault(&inner), inner.config.clone())
    };
    let state = account_state(view.as_ref());
    let view = view.unwrap_or_default();
    let problem = view.problem.trim();
    let mut lines = Vec::new();
    lines.push(match state {
        Account::Off => "Claktory account: signing in to claktory.com is off in this Claktory.".to_owned(),
        Account::SignedOut => "Claktory account: not signed in.".to_owned(),
        Account::AwaitingCode => format!("Claktory account: signing in, waiting for the code sent to {}.", masked(&view.email)),
        Account::AwaitingApproval => {
            format!("Claktory account: signing in as {}, waiting for approval on one of the account's devices.", view.email)
        }
        Account::SignedIn => format!("Claktory account: signed in as {}.", view.email),
        Account::Revoked => {
            format!("Claktory account: {} was removed from the account at claktory.com, so it isn't signed in any more.", view.email)
        }
    });
    if !problem.is_empty() {
        let hidden = factory.redaction_for(asker).redact(problem);
        let cut: String = hidden.chars().take(PROBLEM_MOST).collect();
        lines.push(format!(
            "It has trouble with claktory.com. What {person} sees about it in Settings → Account:\n{}",
            crate::extensions::web::fence::fenced_service("claktory.com", &person, &cut)
        ));
    }

    let vault = &factory.vault;
    let exists = vault.exists();
    let unlocked = exists && vault.is_open();
    let locked_mode = exists && vault.locked_mode();
    let locked = (exists && !unlocked).then(|| locked_because(!problem.is_empty(), locked_mode, vault.account_params().is_some()));
    let mut whole = vault.state(|_, _| false);
    crate::account::recovery::fill(factory, &config, &mut whole);
    let made = (whole.recovery_key_covered && whole.recovery_key_made_ms > 0).then(|| day(whole.recovery_key_made_ms)).flatten();
    lines.push(match (exists, locked) {
        (false, _) => "Vault: there's none: Claktory couldn't make one.".to_owned(),
        (true, None) => "Vault: open.".to_owned(),
        (true, Some(LockReason::LockedMode)) => {
            "Vault: locked. Locked mode is on, so it opens only with the passphrase or the recovery key.".to_owned()
        }
        (true, Some(LockReason::AccountProblem)) => "Vault: locked, because of the account's trouble above.".to_owned(),
        (true, Some(LockReason::UnlockingWithAccount)) => {
            "Vault: locked. Claktory is opening it with claktory.com; if that doesn't work, the recovery key opens it.".to_owned()
        }
        (true, Some(LockReason::NeedsRecoveryKey)) => "Vault: locked. The recovery key opens it.".to_owned(),
    });
    if locked.is_some() && agents_waiting {
        lines.push("Agents are waiting for it to open, to use sign-ins kept in it.".to_owned());
    }
    if unlocked && whole.recovery_key_unconfirmed {
        lines.push(format!("{} hasn't confirmed saving its recovery key yet.", config.person_capitalized()));
    }
    if whole.recovery_key_covered {
        lines.push(match &made {
            Some(day) => format!("The account's recovery key covers it (made {day})."),
            None => "The account's recovery key covers it.".to_owned(),
        });
    }
    lines.push(format!(
        "Only {person} signs in or out, unlocks the vault and uses the recovery key, in Settings → Account; point them there if one of these needs them."
    ));

    let mut account = json!({"state": state, "trouble": !problem.is_empty()});
    match state {
        Account::SignedIn | Account::Revoked | Account::AwaitingApproval => account["email"] = json!(view.email),
        Account::AwaitingCode => account["email"] = json!(masked(&view.email)),
        Account::Off | Account::SignedOut => {}
    }
    let mut details = json!({
        "account": account,
        "vault": {
            "exists": exists,
            "unlocked": unlocked,
            "locked_mode": locked_mode,
            "agents_waiting": locked.is_some() && agents_waiting,
            "recovery_key_unconfirmed": unlocked && whole.recovery_key_unconfirmed,
            "recovery_key_covered": whole.recovery_key_covered,
        },
    });
    if let Some(locked) = locked {
        details["vault"]["locked_because"] = json!(locked);
    }
    if let Some(made) = made {
        details["vault"]["recovery_key_made"] = json!(made);
    }
    Ok(ToolResult::text(lines.join("\n"), details))
}
