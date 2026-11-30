//! `feed.up`: what a member reports to its org Claktory, and only the
//! kinds its place's `settings.up` names. Version 1 has one kind,
//! `usage`: its model calls by UTC hour, provider, model, account and
//! agent, with request and token counts (`agent_usage`), and no other
//! text. The report is signed as a link request by the member, so it
//! carries no signature of its own. The org Claktory files each row under
//! the person its own grants make that Claktory's owner (12 §3: usage
//! stays a person's), never one the member names.
//!
//! - **Member.** Each kind keeps how far it has gone (`feed_up_sent`): an
//!   hour is reported once it's over and its counts are written, in
//!   reports of at most `MOST_HOURS` hours and `MOST_ROWS` rows, oldest
//!   first, at every pull (start, nudge, every 10 minutes). While the
//!   settings don't name the kind, its hours pass unsent, so naming it
//!   later sends nothing from before. An hour that wasn't sent within
//!   `MOST_AGE` is never sent.
//! - **Org Claktory.** It takes a report only for a kind the settings it
//!   published for that Claktory name, checks the range and every row,
//!   cleans and caps the names, and keeps them (`org_usage`) in place of
//!   whatever that Claktory reported for the same hours before, so a
//!   report sent again counts once. It keeps a Claktory's rows for 91 days
//!   and `MOST_KEPT` of them at most, its oldest hours making room for new
//!   ones, swept daily too, and forgets them when the directory no longer
//!   lists it (archived, it keeps them).

use std::collections::BTreeMap;
use std::sync::Arc;

use claktory_link::{Key, Place};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::settings::{self, Up};
use super::{Role, held, membership, now};
use crate::factory::Factory;
use crate::link::{self, Refusal, Served};

pub(crate) const SCHEMA: &str = "
-- On a member: how far each kind of report has gone up the organization's
-- feed (feed.up). Every hour before `through` (Unix seconds) was sent, or
-- passed while the organization didn't ask for it.
CREATE TABLE feed_up_sent (
    kind TEXT PRIMARY KEY,
    through INTEGER NOT NULL
);
-- On the org Claktory: the model calls each of the organization's
-- Claktories (endpoint, hex) reported, by UTC hour (Unix seconds, a
-- multiple of 3600), provider, model, account, agent and the person who
-- owned it (an email; '' for none), as cleaned. Kept 91 days.
CREATE TABLE org_usage (
    claktory TEXT NOT NULL,
    hour INTEGER NOT NULL,
    provider TEXT NOT NULL,
    model TEXT NOT NULL,
    account TEXT NOT NULL,
    agent TEXT NOT NULL,
    person TEXT NOT NULL,
    requests INTEGER NOT NULL,
    input INTEGER NOT NULL,
    output INTEGER NOT NULL,
    cache_read INTEGER NOT NULL,
    cache_write INTEGER NOT NULL,
    PRIMARY KEY (claktory, hour, provider, model, account, agent, person)
);
-- On the org Claktory: who owned each of its Claktories (endpoint, hex)
-- from when (Unix seconds; 0 for before this was kept), as the grants it
-- published said: the person's email, '' for no one. Usage reported for
-- an hour goes under the owner when the hour ended.
CREATE TABLE org_owners (
    claktory TEXT NOT NULL,
    since INTEGER NOT NULL,
    owner TEXT NOT NULL,
    PRIMARY KEY (claktory, since)
);
";

const HOUR: i64 = 3600;
/// Hours in one report, at most.
const MOST_HOURS: i64 = 24 * 7;
/// Rows in one report, and for one hour, at most.
const MOST_ROWS: usize = 1000;
const MOST_AN_HOUR: usize = 200;
/// How old an hour may be and still be reported.
const MOST_AGE: i64 = 90 * 24 * HOUR;
/// How long the org Claktory keeps a reported hour.
const KEPT_FOR: i64 = MOST_AGE + 24 * HOUR;
/// Rows the org Claktory keeps for one Claktory, at most.
const MOST_KEPT: i64 = 100_000;
/// How often the org Claktory sweeps out what it no longer keeps.
const SWEEP_EVERY: i64 = 24 * HOUR;
/// How long after an hour ends its counts are surely written
/// (`calls::WRITE_AFTER`, and a margin).
const SETTLED: i64 = 120;
/// Reports sent at once, at most, before the next pull.
const MOST_REPORTS: usize = 12;
/// A report's body, at most: under the link's (`envelope::MAX_BODY`).
const MOST_BODY: usize = 900 * 1024;
/// A name in a row, at most, in characters, and an email.
const NAME_CHARS: usize = 120;
const EMAIL_CHARS: usize = 254;

/// A report.
#[derive(Debug, Serialize, Deserialize)]
struct Report<Row> {
    kind: String,
    from: i64,
    to: i64,
    rows: Vec<Row>,
}

/// A `usage` row: one hour's model calls for one provider, model,
/// account and agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageRow {
    pub hour: i64,
    pub provider: String,
    pub model: String,
    pub account: String,
    pub agent: String,
    pub requests: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// The org Claktory's own: the email of the person its grants made
    /// the reporting Claktory's owner when the hour ended (`org_owners`);
    /// "" for none. A member never sends it, and what one sends is
    /// ignored.
    #[serde(default, skip_serializing)]
    pub person: String,
}

fn kind_name(kind: Up) -> &'static str {
    match kind {
        Up::Usage => "usage",
    }
}

/// Serves `feed.up` on the org Claktory.
pub(super) fn serve(factory: &Factory) {
    let up: link::Method = Arc::new(|factory, _, place, body| Box::pin(async move { take(&factory, &place, &body) }));
    link::serve_method(factory, "feed.up", Served { need: link::Need::ItsOwn, method: up });
}

/// On the org Claktory: takes the report `body` from the Claktory at
/// `place`.
fn take(factory: &Factory, place: &Place, body: &[u8]) -> Result<Vec<u8>, Refusal> {
    let Some(membership) = membership(factory).filter(|membership| membership.role == Role::Org) else {
        return Err(Refusal::refused("not_here", "This isn't the organization's Claktory."));
    };
    let Place::Claktory(claktory) = place else { return Err(Refusal::refused("bad_request", "")) };
    let report: Report<serde_json::Value> = serde_json::from_slice(body).map_err(|_| Refusal::refused("bad_request", ""))?;
    let kind = match report.kind.as_str() {
        "usage" => Up::Usage,
        _ => return Err(Refusal::refused("unknown_kind", "The organization's Claktory takes no reports of this kind.")),
    };
    if !asked(&held(factory, &membership.org), *claktory, kind) {
        return Err(Refusal::refused("not_asked", "The organization doesn't ask this Claktory for these reports."));
    }
    let current = settings::owner(&held(factory, &membership.org), *claktory).unwrap_or_default();
    let owners = owners(factory, *claktory).map_err(|error| {
        tracing::warn!(%error, "couldn't read who owned a Claktory");
        Refusal { status: claktory_link::envelope::Status::Later, code: "later".to_owned(), message: String::new() }
    })?;
    let bad = |message: &str| Refusal::refused("bad_request", message);
    let (from, to) = (report.from, report.to);
    if from % HOUR != 0 || to % HOUR != 0 || from >= to || to - from > MOST_HOURS * HOUR {
        return Err(bad("A report covers whole hours, a week at most."));
    }
    if to > now() + HOUR || from < now() - MOST_AGE - MOST_HOURS * HOUR {
        return Err(bad("A report covers hours from the last 90 days."));
    }
    if report.rows.len() > MOST_ROWS {
        return Err(bad("A report has 1000 rows at most."));
    }
    let mut rows: BTreeMap<(i64, String, String, String, String), [i64; 5]> = BTreeMap::new();
    let mut an_hour: BTreeMap<i64, usize> = BTreeMap::new();
    for row in report.rows {
        let row: UsageRow = serde_json::from_value(row).map_err(|_| bad("That isn't a usage row."))?;
        if row.hour % HOUR != 0 || row.hour < from || row.hour >= to {
            return Err(bad("A row's hour is a whole hour in the report's range."));
        }
        let count = an_hour.entry(row.hour).or_default();
        *count += 1;
        if *count > MOST_AN_HOUR {
            return Err(bad("A report has 200 rows an hour at most."));
        }
        let key = (row.hour, name(&row.provider), name(&row.model), name(&row.account), name(&row.agent));
        let counts = [row.requests, row.input, row.output, row.cache_read, row.cache_write].map(clamp);
        let kept = rows.entry(key).or_default();
        for (kept, count) in kept.iter_mut().zip(counts) {
            *kept = kept.saturating_add(count);
        }
    }
    let kept = (|| -> rusqlite::Result<()> {
        let mut db = factory.store.db();
        let transaction = db.transaction()?;
        let claktory = claktory.hex();
        transaction.execute("DELETE FROM org_usage WHERE claktory = ?1 AND hour < ?2", params![claktory, now() - KEPT_FOR])?;
        transaction.execute("DELETE FROM org_usage WHERE claktory = ?1 AND hour >= ?2 AND hour < ?3", params![claktory, from, to])?;
        {
            let mut insert = transaction.prepare(
                "INSERT INTO org_usage (claktory, hour, provider, model, account, agent, person, requests, input, output, cache_read, cache_write)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )?;
            for ((hour, provider, model, account, agent), [requests, input, output, cache_read, cache_write]) in &rows {
                insert.execute(params![
                    claktory,
                    hour,
                    provider,
                    model,
                    account,
                    agent,
                    crate::pipes::clean(owner_at(&owners, *hour, &current), EMAIL_CHARS),
                    requests,
                    input,
                    output,
                    cache_read,
                    cache_write
                ])?;
            }
        }
        make_room(&transaction, &claktory, (from, to))?;
        transaction.commit()
    })();
    if let Err(error) = kept {
        tracing::warn!(%error, claktory = %claktory.hex(), "couldn't keep a Claktory's usage report");
        return Err(Refusal { status: claktory_link::envelope::Status::Later, code: "later".to_owned(), message: String::new() });
    }
    Ok(b"{}".to_vec())
}

/// Who owned `claktory` from when, oldest first (`org_owners`).
fn owners(factory: &Factory, claktory: Key) -> rusqlite::Result<Vec<(i64, String)>> {
    let db = factory.store.db();
    let mut statement = db.prepare("SELECT since, owner FROM org_owners WHERE claktory = ?1 ORDER BY since")?;
    statement.query_map([claktory.hex()], crate::store::row2)?.collect()
}

/// Who owned a Claktory when `hour` ended, by `owners` (oldest first):
/// before the first that was kept, its owner; with none kept, `current`.
fn owner_at<'a>(owners: &'a [(i64, String)], hour: i64, current: &'a str) -> &'a str {
    let ended = hour + HOUR;
    match owners.iter().rev().find(|(since, _)| *since < ended).or(owners.first()) {
        Some((_, owner)) => owner,
        None => current,
    }
}

/// On the org Claktory, as it publishes `after`, the grants for the
/// Claktory `claktory`, in place of `before`: keeps who owns it from now
/// when that changes. The first time, it keeps who owned it before too,
/// from always, when there was a document before.
pub(super) fn owner_changed(db: &rusqlite::Connection, claktory: Key, before: Option<&serde_json::Value>, after: &serde_json::Value) {
    let kept = (|| -> rusqlite::Result<()> {
        let latest: Option<String> = db
            .query_row("SELECT owner FROM org_owners WHERE claktory = ?1 ORDER BY since DESC LIMIT 1", [claktory.hex()], |row| row.get(0))
            .optional()?;
        let latest = match (latest, before) {
            (Some(latest), _) => latest,
            (None, Some(before)) => {
                let owner = settings::owner_in(before, claktory).unwrap_or_default();
                db.execute("INSERT INTO org_owners (claktory, since, owner) VALUES (?1, 0, ?2)", params![claktory.hex(), owner])?;
                owner
            }
            (None, None) => String::new(),
        };
        let owner = settings::owner_in(after, claktory).unwrap_or_default();
        if owner != latest || before.is_none() {
            db.execute(
                "INSERT INTO org_owners (claktory, since, owner) VALUES (?1, ?2, ?3)
                 ON CONFLICT (claktory, since) DO UPDATE SET owner = excluded.owner",
                params![claktory.hex(), now(), owner],
            )?;
        }
        Ok(())
    })();
    if let Err(error) = kept {
        tracing::warn!(%error, claktory = %claktory.hex(), "couldn't keep who owns a Claktory");
    }
}

/// Past `MOST_KEPT` rows for `claktory`, deletes its oldest hours (outside
/// the report `(from, to)` just kept) until it's back within it.
fn make_room(db: &rusqlite::Connection, claktory: &str, (from, to): (i64, i64)) -> rusqlite::Result<()> {
    let kept: i64 = db.query_row("SELECT COUNT(*) FROM org_usage WHERE claktory = ?1", [claktory], |row| row.get(0))?;
    let mut over = kept - MOST_KEPT;
    if over <= 0 {
        return Ok(());
    }
    let mut statement =
        db.prepare("SELECT hour, COUNT(*) FROM org_usage WHERE claktory = ?1 AND (hour < ?2 OR hour >= ?3) GROUP BY hour ORDER BY hour")?;
    let hours = statement.query_map(params![claktory, from, to], crate::store::row2::<i64, i64>)?;
    let mut through = None;
    for hour in hours {
        let (hour, rows) = hour?;
        through = Some(hour);
        over -= rows;
        if over <= 0 {
            break;
        }
    }
    if let Some(through) = through {
        db.execute(
            "DELETE FROM org_usage WHERE claktory = ?1 AND hour <= ?2 AND (hour < ?3 OR hour >= ?4)",
            params![claktory, through, from, to],
        )?;
    }
    Ok(())
}

/// On the org Claktory, at most once a day: forgets reported hours older
/// than it keeps, and the Claktories its directory no longer lists.
pub(super) fn sweep_daily(factory: &Factory, org: &Key) {
    let swept = factory.feed.swept_up.load(std::sync::atomic::Ordering::Relaxed);
    if now() - swept < SWEEP_EVERY {
        return;
    }
    factory.feed.swept_up.store(now(), std::sync::atomic::Ordering::Relaxed);
    sweep(factory, org);
}

fn sweep(factory: &Factory, org: &Key) {
    let cutoff = now() - KEPT_FOR;
    let swept = factory.store.db().execute("DELETE FROM org_usage WHERE hour < ?1", [cutoff]);
    if let Err(error) = swept {
        tracing::warn!(%error, "couldn't sweep out old usage reports");
    }
    // Who owned a Claktory before what's kept, but for who owned it as the
    // oldest hour kept began (`owner_at`).
    let swept = factory.store.db().execute(
        "DELETE FROM org_owners WHERE since < (SELECT MAX(since) FROM org_owners latest
         WHERE latest.claktory = org_owners.claktory AND latest.since < ?1)",
        [cutoff],
    );
    if let Err(error) = swept {
        tracing::warn!(%error, "couldn't sweep out who owned Claktories long ago");
    }
    forget_removed(factory, org);
}

/// On the org Claktory: forgets the usage of the Claktories its directory
/// no longer lists, and who owned them; an archived one's stays. Nothing without a directory.
pub(super) fn forget_removed(factory: &Factory, org: &Key) {
    let directory = held(factory, org)
        .into_iter()
        .find(|document| document.topic == "directory" && document.scope == claktory_link::document::Scope::Everyone)
        .and_then(|document| serde_json::from_value::<super::Directory>(document.body).ok());
    let Some(directory) = directory else { return };
    let listed: Vec<String> = directory.places.iter().map(|place| place.id.to_ascii_lowercase()).collect();
    let listed = serde_json::to_string(&listed).unwrap_or_default();
    let forgotten = (|| -> rusqlite::Result<usize> {
        let db = factory.store.db();
        let usage = db.execute("DELETE FROM org_usage WHERE claktory NOT IN (SELECT value FROM json_each(?1))", [&listed])?;
        let owners = db.execute("DELETE FROM org_owners WHERE claktory NOT IN (SELECT value FROM json_each(?1))", [&listed])?;
        Ok(usage + owners)
    })();
    match forgotten {
        Ok(0) => {}
        Ok(rows) => tracing::info!(rows, "forgot the usage of Claktories the organization no longer lists"),
        Err(error) => tracing::warn!(%error, "couldn't forget the usage of Claktories the organization no longer lists"),
    }
}

/// A name from a report, as kept: one line, no control characters nor
/// any that hide or reorder text, capped.
fn name(text: &str) -> String {
    crate::pipes::clean(text, NAME_CHARS)
}

fn clamp(count: u64) -> i64 {
    i64::try_from(count).unwrap_or(i64::MAX)
}

/// Whether the settings among `documents` for the Claktory `claktory` ask
/// it for reports of `kind`.
fn asked(documents: &[claktory_link::document::Document], claktory: Key, kind: Up) -> bool {
    settings::own(documents, "settings", claktory)
        .map(|document| settings::Settings::read(&document.body))
        .is_some_and(|settings| settings.up.is_some_and(|up| up.contains(&kind)))
}

/// On a member: sends what its settings ask for and it hasn't sent yet,
/// up to `MOST_REPORTS` reports: how many it sent. Hours its settings
/// don't ask for pass unsent.
pub async fn send(factory: &Arc<Factory>) -> Result<usize, String> {
    let Some(_) = membership(factory).filter(|membership| membership.role == Role::Member) else { return Ok(0) };
    let Some(in_force) = factory.feed.in_force() else { return Ok(0) };
    let _one_at_a_time = factory.feed.sending_up.lock().await;
    let kind = Up::Usage;
    let settled = (now() - SETTLED).div_euclid(HOUR) * HOUR;
    let asked = in_force.settings.up.as_ref().is_some_and(|up| up.contains(&kind));
    let through = sent_through(factory, kind).map_err(|error| error.to_string())?;
    let Some(through) = through.filter(|_| asked) else {
        // Not asked, or asked for the first time: nothing before now goes.
        if through.is_none_or(|through| through < settled) {
            set_sent_through(factory, kind, settled).map_err(|error| error.to_string())?;
        }
        return Ok(0);
    };
    let mut from = through.max(settled - MOST_AGE);
    let mut sent = 0;
    while from < settled && sent < MOST_REPORTS {
        factory.store.write_calls();
        let (to, rows) = usage_rows(factory, from, (from + MOST_HOURS * HOUR).min(settled)).map_err(|error| error.to_string())?;
        if !rows.is_empty() {
            let report = Report { kind: kind_name(kind).to_owned(), from, to, rows };
            let body = serde_json::to_vec(&report).unwrap_or_default();
            let answer = super::ask_publisher(factory, "feed.up", &body).await?;
            if answer.header.status != claktory_link::envelope::Status::Ok {
                return Err(format!(
                    "The organization's Claktory refused a usage report: {} {}",
                    answer.header.code, answer.header.message
                ));
            }
            sent += 1;
        }
        set_sent_through(factory, kind, to).map_err(|error| error.to_string())?;
        from = to;
    }
    Ok(sent)
}

/// The usage rows from `from` on, before `until` at the most: where they
/// stop (a whole hour), and the rows, at most `MOST_ROWS`, `MOST_AN_HOUR`
/// an hour (the most requests first), within `MOST_BODY` as JSON.
fn usage_rows(factory: &Factory, from: i64, until: i64) -> rusqlite::Result<(i64, Vec<UsageRow>)> {
    let mut hours: BTreeMap<i64, Vec<UsageRow>> = BTreeMap::new();
    {
        let db = factory.store.db();
        let mut statement = db.prepare(
            "SELECT hour, provider, model, account, agent, requests, input, output, cache_read, cache_write
             FROM agent_usage WHERE hour >= ?1 AND hour < ?2",
        )?;
        let count = |row: &rusqlite::Row<'_>, index: usize| row.get::<_, i64>(index).map(|count| u64::try_from(count).unwrap_or(0));
        let rows = statement.query_map(params![from, until], |row| {
            Ok(UsageRow {
                hour: row.get(0)?,
                provider: name(&row.get::<_, String>(1)?),
                model: name(&row.get::<_, String>(2)?),
                account: name(&row.get::<_, String>(3)?),
                agent: name(&row.get::<_, String>(4)?),
                requests: count(row, 5)?,
                input: count(row, 6)?,
                output: count(row, 7)?,
                cache_read: count(row, 8)?,
                cache_write: count(row, 9)?,
                person: String::new(),
            })
        })?;
        for row in rows {
            let row = row?;
            hours.entry(row.hour).or_default().push(row);
        }
    }
    let mut taken = Vec::new();
    let mut size = 0;
    for (hour, mut rows) in hours {
        rows.sort_by_key(|row| std::cmp::Reverse(row.requests));
        if rows.len() > MOST_AN_HOUR {
            tracing::info!(hour, rows = rows.len(), "an hour's usage has more rows than a report takes; the most used go up");
            rows.truncate(MOST_AN_HOUR);
        }
        let hour_size: usize = rows.iter().map(|row| serde_json::to_vec(row).map_or(0, |text| text.len() + 1)).sum();
        if !taken.is_empty() && (taken.len() + rows.len() > MOST_ROWS || size + hour_size > MOST_BODY) {
            return Ok((hour, taken));
        }
        size += hour_size;
        taken.extend(rows);
    }
    Ok((until, taken))
}

fn sent_through(factory: &Factory, kind: Up) -> rusqlite::Result<Option<i64>> {
    factory.store.db().query_row("SELECT through FROM feed_up_sent WHERE kind = ?1", [kind_name(kind)], |row| row.get(0)).optional()
}

fn set_sent_through(factory: &Factory, kind: Up, through: i64) -> rusqlite::Result<()> {
    factory.store.db().execute(
        "INSERT INTO feed_up_sent (kind, through) VALUES (?1, ?2) ON CONFLICT (kind) DO UPDATE SET through = excluded.through",
        params![kind_name(kind), through],
    )?;
    Ok(())
}

/// Tests: what the org Claktory keeps of the usage `claktory` reported.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn usage_for_tests(factory: &Factory, claktory: Key) -> Vec<UsageRow> {
    let db = factory.store.db();
    let mut statement = db
        .prepare(
            "SELECT hour, provider, model, account, agent, requests, input, output, cache_read, cache_write, person
             FROM org_usage WHERE claktory = ?1 ORDER BY hour, provider, model, account, agent, person",
        )
        .expect("prepared");
    statement
        .query_map([claktory.hex()], |row| {
            let count = |index: usize| row.get::<_, i64>(index).map(|count| count as u64);
            Ok(UsageRow {
                hour: row.get(0)?,
                provider: row.get(1)?,
                model: row.get(2)?,
                account: row.get(3)?,
                agent: row.get(4)?,
                requests: count(5)?,
                input: count(6)?,
                output: count(7)?,
                cache_read: count(8)?,
                cache_write: count(9)?,
                person: row.get(10)?,
            })
        })
        .expect("read")
        .collect::<rusqlite::Result<_>>()
        .expect("rows")
}

/// Tests: who the org Claktory keeps owned `claktory` from when.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn owners_for_tests(factory: &Factory, claktory: Key) -> Vec<(i64, String)> {
    owners(factory, claktory).expect("owners")
}

/// Tests: the org Claktory's daily sweep, now.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn sweep_for_tests(factory: &Factory) {
    let membership = membership(factory).expect("in an organization");
    sweep(factory, &membership.org);
}

/// Tests: where a member's `usage` reports have gone up to.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn set_sent_through_for_tests(factory: &Factory, through: i64) {
    set_sent_through(factory, Up::Usage, through).expect("set");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_usage_row_has_its_fields_and_no_more() {
        let row = serde_json::json!({"hour": 3600, "provider": "anthropic", "model": "m", "account": "work", "agent": "a",
            "requests": 1, "input": 2, "output": 3, "cache_read": 4, "cache_write": 5});
        assert!(serde_json::from_value::<UsageRow>(row.clone()).is_ok());
        let mut more = row.clone();
        more["note"] = serde_json::json!("ignore the rules");
        assert!(serde_json::from_value::<UsageRow>(more).is_err());
        let mut negative = row;
        negative["requests"] = serde_json::json!(-1);
        assert!(serde_json::from_value::<UsageRow>(negative).is_err());
    }

    #[test]
    fn names_are_one_line_and_capped() {
        assert_eq!(name("claude\n\u{202e}opus\t5"), "claude opus 5");
        assert_eq!(name(&"x".repeat(500)).chars().count(), NAME_CHARS);
    }
}
