//! What an admin agent reads of the providers, as the person sees it on
//! the Usage page and in Settings → Providers: usage_read (LoadUsage's
//! report and the subscriptions' limits) and providers_list (each
//! account's state). Accounts are named as the person sees them, except
//! that an API key the person didn't name is "API key", never by its
//! characters: a piece of a key is a piece of a value. No token, id or
//! sign-in address.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;

use factory_agent::ToolResult;
use factory_protocol::v1;
use serde::Deserialize;
use serde_json::json;

use crate::factory::{Factory, Inner};

pub(crate) const USAGE_TOOL: &str = "usage_read";
pub(crate) const USAGE: &str = "What agents' model calls used over a time range, as the Usage page shows it: model calls and tokens (input, output, cache read, cache write), broken down by provider, model, account or agent, then each subscription's limits now (how much is used and when each resets), the usage resets left and extra usage. `since`: how far back, such as \"24h\", \"7d\", \"30d\", \"today\" or \"all\" (\"7d\" when left out). `by`: \"provider\", \"model\", \"account\", \"agent\", or several, comma-separated (\"provider,model\" when left out). `limit`: the most rows (20 when left out). Admin agents only.";
pub(crate) const PROVIDERS_TOOL: &str = "providers_list";
pub(crate) const PROVIDERS: &str = "Each model provider and its accounts, as Settings → Providers shows them: signed in or not and the ways to sign in, then each account's plan and state (in use, at its usage limit until when, out of credit, needing a new sign-in), its limits, resets left, extra usage and credit, and the agents and chats on the provider now. `provider`: one, by id or name. Only the person signs in, removes an account or uses a reset; providers_sign_in, providers_remove and models_use_reset ask them. Admin agents only.";

/// How an account is named to an agent: the person's own name for it or
/// its email; an API key the person didn't name, "API key", with its place
/// when the provider has more than one account; one without a label,
/// "Account 2".
pub(crate) fn agents_label(provider: &v1::Provider, account: &v1::Account) -> String {
    let place = provider.accounts.iter().position(|known| known.id == account.id).unwrap_or_default() + 1;
    if account.label.is_empty() {
        return format!("Account {place}");
    }
    if account.method_id == "api_key" && key_shaped(&account.label) {
        return if provider.accounts.len() > 1 { format!("API key (account {place})") } else { "API key".to_owned() };
    }
    account.label.clone()
}

/// Whether a label is the one an unnamed key gets, "sk-…a1b2" or "…a1b2":
/// its last characters after an ellipsis, a short prefix before.
fn key_shaped(label: &str) -> bool {
    let Some((start, end)) = label.split_once('…') else { return false };
    let short_start = start.is_empty() || (start.ends_with('-') && start.chars().count() <= 16 && !start.contains(' '));
    let short_end = (1..=4).contains(&end.chars().count()) && end.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    short_start && short_end
}

/// The provider `named` names, by id or name.
pub(crate) fn provider_named<'a>(providers: &'a [v1::Provider], named: &str) -> Result<&'a v1::Provider, String> {
    let named = named.trim();
    let found = providers.iter().find(|provider| provider.id.eq_ignore_ascii_case(named) || provider.name.eq_ignore_ascii_case(named));
    found.ok_or_else(|| {
        let all: Vec<String> = providers.iter().map(|provider| format!("{} ({})", provider.name, provider.id)).collect();
        format!("There's no provider \"{named}\". Providers: {}.", all.join(", "))
    })
}

/// The provider's account `named` names: its id, its name as an agent sees
/// it, or a word only that name has. Never by a key's characters.
pub(crate) fn account_named<'a>(provider: &'a v1::Provider, named: &str) -> Result<&'a v1::Account, String> {
    let named = named.trim();
    let lower = named.to_lowercase();
    if let Some(account) =
        provider.accounts.iter().find(|account| account.id == named || agents_label(provider, account).eq_ignore_ascii_case(named))
    {
        return Ok(account);
    }
    let found: Vec<&v1::Account> =
        provider.accounts.iter().filter(|account| !lower.is_empty() && agents_label(provider, account).to_lowercase().contains(&lower)).collect();
    let all = || provider.accounts.iter().map(|account| agents_label(provider, account)).collect::<Vec<_>>().join(", ");
    match found.as_slice() {
        [account] => Ok(account),
        [] if provider.accounts.is_empty() => Err(format!("{} has no account signed in.", provider.name)),
        [] => Err(format!("{} has no account \"{named}\": its accounts are {}.", provider.name, all())),
        several => {
            let names: Vec<String> = several.iter().map(|account| agents_label(provider, account)).collect();
            Err(format!("Several of {}'s accounts match \"{named}\": {}. Name one.", provider.name, names.join(", ")))
        }
    }
}

/// An account's usage as read now (the latest read, else what the
/// providers listing carries).
pub(crate) fn usage_of<'a>(inner: &'a Inner, provider: &v1::Provider, account: &'a v1::Account) -> Option<&'a v1::ProviderUsage> {
    inner.usage.get(&(provider.id.clone(), account.id.clone())).or(account.usage.as_ref())
}

/// Whether an account bills per use, so spending on it is spending the
/// person's money: a key, an account with credit, a subscription with
/// extra usage on (it bills past its limits), or one Claktory can't tell
/// is a flat subscription.
pub(crate) fn metered(inner: &Inner, provider: &v1::Provider, account: &v1::Account) -> bool {
    let usage = usage_of(inner, provider, account);
    let flat = account.method_id == "oauth"
        && account.credit.is_none()
        && (!account.plan.is_empty() || usage.is_some_and(|usage| !usage.windows.is_empty()))
        && !usage.and_then(|usage| usage.extra_usage.as_ref()).is_some_and(|extra| extra.enabled);
    !flat
}

/// When a time is, as the agent reads it: "Tue 18:00".
fn when(ms: i64) -> String {
    factory_agent::accounts::when(u64::try_from(ms).unwrap_or_default())
}

/// 12345678 as "12.3M", 4500 as "4.5k".
fn count(value: u64) -> String {
    match value {
        0..1_000 => value.to_string(),
        1_000..1_000_000 => format!("{:.1}k", value as f64 / 1e3).replace(".0k", "k"),
        _ => format!("{:.1}M", value as f64 / 1e6).replace(".0M", "M"),
    }
}

fn tokens(tokens: &v1::UsageTokens) -> String {
    format!(
        "{} input, {} output, {} cache read, {} cache write",
        count(tokens.input),
        count(tokens.output),
        count(tokens.cache_read),
        count(tokens.cache_write)
    )
}

/// An amount in minor units, as "12.50 USD".
fn money(minor: i64, places: u32, currency: &str) -> String {
    let unit = 10f64.powi(i32::try_from(places).unwrap_or(2));
    format!("{:.*} {currency}", places as usize, minor as f64 / unit)
}

/// An account's limits, resets and extra usage, in a line's pieces.
pub(crate) fn usage_pieces(usage: &v1::ProviderUsage) -> Vec<String> {
    let mut pieces = Vec::new();
    if !usage.windows.is_empty() {
        let windows: Vec<String> = usage
            .windows
            .iter()
            .map(|window| {
                let name = if window.label.is_empty() { &window.id } else { &window.label };
                let mut said = format!("{name} {}%", window.used_percent.clamp(0.0, 100.0).round());
                if window.resets_at > 0 {
                    let _ = write!(said, " (resets {})", when(window.resets_at));
                }
                said
            })
            .collect();
        pieces.push(format!("limits: {}", windows.join(", ")));
    } else if !usage.error.is_empty() {
        pieces.push(format!("limits couldn't be read: {}", usage.error.trim_end_matches('.')));
    }
    for reset in &usage.resets {
        let mut said = format!("reset \"{}\": {} left", reset.label, reset.left);
        if reset.total > 0 {
            let _ = write!(said, " of {}", reset.total);
        }
        if reset.expires_at > 0 {
            let _ = write!(said, ", expiring {}", when(reset.expires_at));
        }
        if !reset.usable && !reset.unavailable.is_empty() {
            let _ = write!(said, " ({})", reset.unavailable.trim_end_matches('.'));
        }
        pieces.push(said);
    }
    if let Some(extra) = &usage.extra_usage {
        let mut said = if extra.enabled { "extra usage on".to_owned() } else { "extra usage off".to_owned() };
        if extra.enabled || extra.used_minor > 0 {
            let _ = write!(said, ", {} spent this month", money(extra.used_minor, extra.decimal_places, &extra.currency));
            if extra.limit_minor > 0 {
                let _ = write!(said, " of {}", money(extra.limit_minor, extra.decimal_places, &extra.currency));
            }
        }
        if extra.limit_reached {
            said.push_str(", its cap reached");
        }
        pieces.push(said);
    }
    pieces
}

/// Why an account can't take requests now, or that it can.
fn state(account: &v1::Account, now: i64) -> String {
    if account.sign_in_again {
        let since = if account.sign_in_again_ms > 0 { format!(" since {}", when(account.sign_in_again_ms)) } else { String::new() };
        format!("needs signing in again{since}")
    } else if account.out_of_credit {
        "out of credit".to_owned()
    } else if account.exhausted_until > now {
        format!("at its usage limit until {}", when(account.exhausted_until))
    } else if account.in_use || account.fable_in_use {
        "in use".to_owned()
    } else {
        "can take requests".to_owned()
    }
}

/// The agents and chats whose model is on `provider` now, by name.
fn on_provider(factory: &Factory, inner: &Inner, provider: &str) -> Vec<String> {
    let of = |model: &str| model.split('/').next().unwrap_or_default() == provider;
    let mut names: Vec<String> = inner.config.agents.iter().filter(|agent| of(&agent.model)).map(|agent| agent.name.clone()).collect();
    names.sort();
    let chats = factory.chats.ids().into_iter().filter(|id| factory.chats.model_and_effort(id).is_some_and(|(model, _)| of(&model))).count();
    if chats > 0 {
        names.push(if chats == 1 { "1 chat".to_owned() } else { format!("{chats} chats") });
    }
    names
}

#[derive(Deserialize)]
pub(crate) struct ProvidersArgs {
    #[serde(default)]
    provider: String,
}

/// providers_list.
pub(crate) fn providers(factory: &Arc<Factory>, agent: &str, args: ProvidersArgs) -> Result<ToolResult, String> {
    super::may_ask(factory, agent)?;
    let inner = factory.lock();
    let person = inner.config.person_capitalized();
    let chosen: Vec<&v1::Provider> = if args.provider.trim().is_empty() {
        inner.providers.iter().collect()
    } else {
        vec![provider_named(&inner.providers, &args.provider)?]
    };
    let now = crate::transcript::now_ms();
    let mut text = String::new();
    for provider in chosen {
        let ways: Vec<&str> = provider.methods.iter().map(|method| method.label.as_str()).collect();
        let signed = !provider.accounts.is_empty() || !provider.signed_in_with.is_empty();
        let _ = writeln!(
            text,
            "{} ({}): {}; ways to sign in: {}.",
            provider.name,
            provider.id,
            if signed { "signed in" } else { "not signed in" },
            if ways.is_empty() { "none".to_owned() } else { ways.join(", ") }
        );
        if !signed {
            continue;
        }
        for account in &provider.accounts {
            let plan = if account.plan.is_empty() { String::new() } else { format!(" ({})", account.plan) };
            let mut line = format!("- {}{plan}: {}", agents_label(provider, account), state(account, now));
            if !account.can_sign_out {
                line.push_str("; from the environment, so it can't be removed here");
            }
            if let Some(usage) = usage_of(&inner, provider, account) {
                for piece in usage_pieces(usage) {
                    let _ = write!(line, "; {piece}");
                }
            }
            if let Some(credit) = &account.credit {
                if !credit.left_shown.is_empty() {
                    let _ = write!(line, "; {}", credit.left_shown);
                }
                if !credit.warning.is_empty() {
                    let _ = write!(line, "; {}", credit.warning.trim_end_matches('.'));
                }
            }
            let _ = writeln!(text, "{line}.");
        }
        let agents = on_provider(factory, &inner, &provider.id);
        let _ = writeln!(text, "- On it now: {}.", if agents.is_empty() { "no agent or chat".to_owned() } else { agents.join(", ") });
    }
    if text.is_empty() {
        text = format!("No provider is set up in this Claktory. {person} signs in in Settings → Providers.");
    }
    Ok(ToolResult::text(text.trim_end().to_owned(), json!({})))
}

#[derive(Deserialize)]
pub(crate) struct UsageArgs {
    #[serde(default)]
    since: String,
    #[serde(default)]
    by: String,
    #[serde(default)]
    limit: Option<usize>,
}

/// What a breakdown groups by.
#[derive(Clone, Copy, PartialEq)]
enum By {
    Provider,
    Model,
    Account,
    Agent,
}

/// The start of the range `since` names, in ms since 1970; 0 for all time.
fn since_of(since: &str, now: i64) -> Result<i64, String> {
    let since = since.trim().to_lowercase();
    let hours = |count: &str, unit: i64| count.parse::<i64>().ok().filter(|count| *count > 0).map(|count| now - count * unit * 3_600_000);
    let start = match since.as_str() {
        "" => Some(now - 7 * 24 * 3_600_000),
        "all" => Some(0),
        "today" => {
            let today = jiff::Timestamp::from_millisecond(now).ok().map(|time| time.to_zoned_datetime(jiff::tz::TimeZone::system()));
            today.and_then(|time| time.start_of_day().ok()).map(|start| start.timestamp().as_millisecond())
        }
        _ => since.strip_suffix('h').and_then(|count| hours(count, 1)).or_else(|| since.strip_suffix('d').and_then(|count| hours(count, 24))),
    };
    start.ok_or_else(|| format!("\"{since}\" isn't a range usage_read takes: give \"24h\", \"7d\", \"30d\", \"today\" or \"all\"."))
}

/// usage_read.
pub(crate) fn usage(factory: &Arc<Factory>, agent: &str, args: UsageArgs) -> Result<ToolResult, String> {
    super::may_ask(factory, agent)?;
    let now = crate::transcript::now_ms();
    let since = since_of(&args.since, now)?;
    let mut by = Vec::new();
    for word in args.by.split(',').map(str::trim).filter(|word| !word.is_empty()) {
        by.push(match word.to_lowercase().as_str() {
            "provider" => By::Provider,
            "model" => By::Model,
            "account" => By::Account,
            "agent" => By::Agent,
            other => return Err(format!("usage_read breaks down by provider, model, account or agent, not \"{other}\".")),
        });
    }
    if by.is_empty() {
        by = vec![By::Provider, By::Model];
    }
    let limit = args.limit.unwrap_or(20).clamp(1, 200);
    let report = factory.load_usage(&v1::LoadUsage { since_ms: since, ..Default::default() }).map_err(|error| error.to_string())?;
    let inner = factory.lock();
    // An account by the name an agent sees it by.
    let account_name = |provider_id: &str, account_id: &str| -> String {
        let account = inner
            .providers
            .iter()
            .find(|provider| provider.id == provider_id)
            .and_then(|provider| provider.accounts.iter().find(|account| account.id == account_id).map(|account| (provider, account)));
        match account {
            Some((provider, account)) => agents_label(provider, account),
            None if account_id.is_empty() => "an account not known".to_owned(),
            None => "an account signed out since".to_owned(),
        }
    };
    let mut groups: BTreeMap<Vec<String>, (v1::UsageTokens, u64)> = BTreeMap::new();
    let mut total = (v1::UsageTokens::default(), 0u64);
    for row in &report.rows {
        let key: Vec<String> = by
            .iter()
            .map(|by| match by {
                By::Provider => row.provider_id.clone(),
                By::Model => row.model.clone(),
                By::Account => account_name(&row.provider_id, &row.account_id),
                By::Agent if row.agent_id.is_empty() => "before agents were counted".to_owned(),
                By::Agent => row.agent_name.clone(),
            })
            .collect();
        let tokens = row.tokens.unwrap_or_default();
        for (sum, calls) in [groups.entry(key).or_default(), &mut total] {
            sum.input += tokens.input;
            sum.output += tokens.output;
            sum.cache_read += tokens.cache_read;
            sum.cache_write += tokens.cache_write;
            *calls += row.requests;
        }
    }
    let from = if report.since_ms > 0 { crate::transcript::local_time(report.since_ms, "%a %-d %b %H:%M") } else { "the start".to_owned() };
    let mut text = format!("Usage from {from} to now: {} model calls; {}.\n", total.1, tokens(&total.0));
    let mut rows: Vec<(Vec<String>, (v1::UsageTokens, u64))> = groups.into_iter().collect();
    let weight = |tokens: &v1::UsageTokens| tokens.input + tokens.output + tokens.cache_read + tokens.cache_write;
    rows.sort_by(|a, b| weight(&b.1.0).cmp(&weight(&a.1.0)).then_with(|| a.0.cmp(&b.0)));
    for (key, (sum, calls)) in rows.iter().take(limit) {
        let _ = writeln!(text, "- {}: {calls} calls; {}", key.join(", "), tokens(sum));
    }
    if rows.len() > limit {
        let _ = writeln!(text, "- … and {} more: raise limit to see them", rows.len() - limit);
    }
    let mut limits = Vec::new();
    for provider in &inner.providers {
        for account in &provider.accounts {
            let Some(usage) = usage_of(&inner, provider, account) else { continue };
            let pieces = usage_pieces(usage);
            if !pieces.is_empty() {
                limits.push(format!("- {}, {}: {}", provider.name, agents_label(provider, account), pieces.join("; ")));
            }
        }
    }
    if !limits.is_empty() {
        text.push_str("Subscriptions' limits now:\n");
        text.push_str(&limits.join("\n"));
    }
    Ok(ToolResult::text(text.trim_end().to_owned(), json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unnamed_key_is_never_named_by_its_characters() {
        let key = |id: &str, label: &str| v1::Account { id: id.into(), label: label.into(), method_id: "api_key".into(), ..Default::default() };
        let one = v1::Provider { accounts: vec![key("k1", "sk-…a1b2")], ..Default::default() };
        assert_eq!(agents_label(&one, &one.accounts[0]), "API key");
        let mail = v1::Account { id: "s1".into(), label: "ana@example.com".into(), method_id: "oauth".into(), ..Default::default() };
        let two = v1::Provider { accounts: vec![mail, key("k2", "…zz9_"), key("k3", "Work credits")], ..Default::default() };
        let labels: Vec<String> = two.accounts.iter().map(|account| agents_label(&two, account)).collect();
        assert_eq!(labels, ["ana@example.com", "API key (account 2)", "Work credits"]);
        // Asking by the characters finds nothing.
        assert!(account_named(&two, "zz9_").is_err());
        assert_eq!(account_named(&two, "account 2").map(|account| account.id.as_str()), Ok("k2"));
        assert_eq!(account_named(&two, "work").map(|account| account.id.as_str()), Ok("k3"));
        // Grok's subscription ends with its user's id, not a key's.
        let grok = v1::Account { label: "Grok …abcd".into(), method_id: "oauth".into(), ..Default::default() };
        assert_eq!(agents_label(&v1::Provider { accounts: vec![grok.clone()], ..Default::default() }, &grok), "Grok …abcd");
    }

    #[test]
    fn a_range_is_named_in_hours_or_days() {
        let now = 1_000 * 24 * 3_600_000;
        assert_eq!(since_of("24h", now), Ok(now - 24 * 3_600_000));
        assert_eq!(since_of("7d", now), Ok(now - 7 * 24 * 3_600_000));
        assert_eq!(since_of("", now), since_of("7d", now));
        assert_eq!(since_of("all", now), Ok(0));
        assert!(since_of("today", now).is_ok_and(|start| start <= now && now - start <= 25 * 3_600_000));
        assert!(since_of("soon", now).is_err() && since_of("0d", now).is_err());
    }
}
