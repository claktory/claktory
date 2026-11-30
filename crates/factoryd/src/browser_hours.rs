//! Browser hours: when agents may act in their browsers. Outside them an
//! agent may only look at what's open (read it, take a screenshot, show it
//! live, hand it to the person, close it); opening a page, acting on one,
//! attaching or downloading a file and signing in are refused
//! (`may_act`, checked at each call by the Browser extension). The
//! default holds for every agent without hours of its own, in the
//! browser's time zone; until the person sets one, there are no hours and
//! agents act at any time. Kept in factory.db, not the
//! settings file, which admin agents edit: only the person sets them,
//! from a device (SetBrowserHours) or by approving an admin agent's card
//! (`crate::extensions::browsers`), never an agent.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use factory_protocol::v1;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use rusqlite::params;

use crate::config::{BrowserConfig, Config};
use crate::factory::{Factory, RequestError};

pub(crate) const SCHEMA: &str = "
-- When agents may act in their browsers (browser_hours.rs): the default
-- (agent '') and agents' own, in minutes after midnight in the browser's
-- time zone; both null: any time. With no row for it, the default is
-- any time.
CREATE TABLE browser_hours (
    agent TEXT PRIMARY KEY,
    from_minute INTEGER,
    until_minute INTEGER
);
";

const DAY: u32 = 24 * 60;

/// From `from` until `until`, minutes after midnight; `until` is 1 to
/// 1440 (midnight), and before `from` it runs past midnight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hours {
    from: u32,
    until: u32,
}

impl Hours {
    fn contains(self, minute: u32) -> bool {
        if self.from < self.until { (self.from..self.until).contains(&minute) } else { minute >= self.from || minute < self.until }
    }
}

/// When an agent may act in its browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rule {
    Any,
    Hours(Hours),
}

/// Every Claktory's until the person sets hours.
const DEFAULT: Rule = Rule::Any;

impl Rule {
    fn of(hours: Option<&v1::BrowserHours>) -> Result<Rule, String> {
        let Some(hours) = hours else { return Ok(Rule::Any) };
        let until = if hours.until_minute == 0 { DAY } else { hours.until_minute };
        if hours.from_minute >= DAY || until > DAY {
            return Err("Browser hours are minutes after midnight, 0 to 1440.".to_owned());
        }
        if hours.from_minute == until {
            return Err("Browser hours need an end that isn't their start: choose Any time for all day.".to_owned());
        }
        Ok(Rule::Hours(Hours { from: hours.from_minute, until }))
    }

    fn proto(self) -> Option<v1::BrowserHours> {
        match self {
            Rule::Any => None,
            Rule::Hours(hours) => Some(v1::BrowserHours { from_minute: hours.from, until_minute: hours.until }),
        }
    }

    /// Whether acting is refused at `now`, and when that next changes.
    fn at(self, now: &ZonedDateTime) -> (bool, Option<ZonedDateTime>) {
        let Rule::Hours(hours) = self else { return (false, None) };
        let minute = u32::try_from(i32::from(now.hour()) * 60 + i32::from(now.minute())).unwrap_or(0);
        let look_only = !hours.contains(minute);
        (look_only, next(now, if look_only { hours.from } else { hours.until }))
    }
}

/// The first moment after `now` at `minute` after midnight, in its zone.
fn next(now: &ZonedDateTime, minute: u32) -> Option<ZonedDateTime> {
    let hour = i8::try_from(minute / 60).ok()?;
    let minute = i8::try_from(minute % 60).ok()?;
    let mut day = now.date();
    for _ in 0..3 {
        let at = if hour == 24 { day.tomorrow().ok()?.at(0, 0, 0, 0) } else { day.at(hour, minute, 0, 0) };
        if let Ok(at) = at.to_zoned_datetime(now.time_zone().clone())
            && at > *now
        {
            return Some(at);
        }
        day = day.tomorrow().ok()?;
    }
    None
}

/// What factory.db has, read once, by agent ('' for the default).
#[derive(Default)]
pub(crate) struct BrowserHours {
    rules: Mutex<Option<BTreeMap<String, Rule>>>,
    changed: Arc<tokio::sync::Notify>,
}

impl BrowserHours {
    fn with<R>(&self, factory: &Factory, act: impl FnOnce(&mut BTreeMap<String, Rule>) -> R) -> R {
        let mut rules = self.rules.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        act(rules.get_or_insert_with(|| read(factory)))
    }

    /// `agent`'s rule, and whether it's its own.
    fn rule(&self, factory: &Factory, agent: &str) -> (Rule, bool) {
        self.with(factory, |rules| match rules.get(agent).filter(|_| !agent.is_empty()) {
            Some(rule) => (*rule, true),
            None => (rules.get("").copied().unwrap_or(DEFAULT), false),
        })
    }
}

fn read(factory: &Factory) -> BTreeMap<String, Rule> {
    let db = factory.store.db();
    let rows = crate::store::query(&db, "SELECT agent, from_minute, until_minute FROM browser_hours", [], |row| {
        let (from, until): (Option<u32>, Option<u32>) = (row.get(1)?, row.get(2)?);
        let rule = match (from, until) {
            (Some(from), Some(until)) => Rule::Hours(Hours { from, until }),
            _ => Rule::Any,
        };
        Ok((row.get::<_, String>(0)?, rule))
    });
    rows.map(|rows| rows.into_iter().collect()).unwrap_or_else(|error| {
        tracing::error!(%error, "could not read the browser hours");
        BTreeMap::new()
    })
}

/// A moment for tests, in ms since 1970, standing in for now.
static CLOCK: Mutex<Option<i64>> = Mutex::new(None);

fn now() -> Timestamp {
    let clock = *CLOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    clock.and_then(|ms| Timestamp::from_millisecond(ms).ok()).unwrap_or_else(Timestamp::now)
}

/// Tests: it's `ms` (since 1970) for browser hours, or the real time again.
#[doc(hidden)]
pub fn clock_for_test(ms: Option<i64>) {
    *CLOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = ms;
}

/// The browser's time zone (Settings → Claktory's browser), else this
/// computer's; and its name, empty when it has none.
fn zone(browser: &BrowserConfig) -> (TimeZone, String) {
    let set = Some(browser.time_zone.as_str()).filter(|zone| crate::browser_host::locale::zone_known(zone));
    match set.and_then(|name| jiff::tz::db().get(name).ok()) {
        Some(zone) => (zone, browser.time_zone.clone()),
        None => {
            let system = TimeZone::system();
            let name = system.iana_name().unwrap_or_default().to_owned();
            (system, name)
        }
    }
}

fn clock(at: &ZonedDateTime) -> String {
    format!("{}:{:02}", at.hour(), at.minute())
}

/// `agent`'s hours now ('' for the default): from and until, in minutes
/// after midnight, or None for any time; and whether they're its own
/// rather than the default's.
pub(crate) fn of(factory: &Factory, agent: &str) -> (Option<(u32, u32)>, bool) {
    let (rule, own) = factory.browser_hours.rule(factory, agent);
    let hours = match rule {
        Rule::Any => None,
        Rule::Hours(hours) => Some((hours.from, hours.until)),
    };
    (hours, own)
}

/// Hours in words: "from 9:00 until 18:00", "from 22:00 until 6:00",
/// "from 7:00 until midnight", "any time".
pub(crate) fn words(hours: Option<(u32, u32)>) -> String {
    let clock = |minute: u32| format!("{}:{:02}", minute / 60, minute % 60);
    match hours {
        None => "any time".to_owned(),
        Some((from, DAY)) => format!("from {} until midnight", clock(from)),
        Some((from, until)) => format!("from {} until {}", clock(from), clock(until)),
    }
}

/// Hours an admin agent asks for, checked as SetBrowserHours checks them:
/// from and until, minutes after midnight (until 1440 is midnight).
pub(crate) fn checked(from: u32, until: u32) -> Result<(u32, u32), String> {
    match Rule::of(Some(&v1::BrowserHours { from_minute: from, until_minute: until }))? {
        Rule::Hours(hours) => Ok((hours.from, hours.until)),
        Rule::Any => Ok((from, until)),
    }
}

/// The clock hours are on, in words: "Europe/Rome time", or "this
/// computer's time" when it has no name.
pub(crate) fn zone_words(browser: &BrowserConfig) -> String {
    let (_, name) = zone(browser);
    if name.is_empty() { "this computer's time".to_owned() } else { format!("{name} time") }
}

/// Whether `agent` may act in its browser now; if not, why, in words for
/// it: when it can again, and what it can do meanwhile.
pub(crate) fn may_act(factory: &Factory, agent: &str) -> Result<(), String> {
    let (rule, _) = factory.browser_hours.rule(factory, agent);
    if rule == Rule::Any {
        return Ok(());
    }
    let (browser, person) = {
        let inner = factory.lock();
        (inner.config.browser.clone(), inner.config.person().to_owned())
    };
    let (zone, name) = zone(&browser);
    let now = now().to_zoned_datetime(zone);
    let (look_only, until) = rule.at(&now);
    if !look_only {
        return Ok(());
    }
    let place = if name.is_empty() { "this computer's time".to_owned() } else { format!("{name} time") };
    let again = until.as_ref().map_or_else(String::new, |at| format!(", and you can act in it again at {} ({place})", clock(at)));
    let monitor = until.map_or_else(String::new, |at| {
        let here = at.timestamp().to_zoned_datetime(TimeZone::system()).strftime("%Y-%m-%d %H:%M").to_string();
        format!(" If your task needs it, set a monitor for then: {{\"at\": \"{here}\"}} on this computer's clock.")
    });
    Err(format!(
        "It's outside {person}'s browser hours: it's {} where your browser is{again}. Until then you can only look at what's open: browser_read, browser_screenshot, browser_watch, browser_handoff and browser_close still work.{monitor} Nothing was done.",
        clock(&now)
    ))
}

/// The hours on the Workspace's browsers: the default on the machine-wide
/// one, and each agent's in effect on its own.
pub(crate) fn dress(factory: &Factory, config: &Config, machine: Option<&mut v1::AgentBrowser>, agents: &mut [v1::AgentBrowser]) {
    let (zone, _) = zone(&config.browser);
    let now = now().to_zoned_datetime(zone);
    let shown = |browser: &mut v1::AgentBrowser, rule: Rule| {
        let (look_only, until) = rule.at(&now);
        browser.hours = rule.proto();
        browser.look_only = look_only;
        browser.hours_change_ms = until.map_or(0, |at| at.timestamp().as_millisecond());
    };
    if let Some(machine) = machine {
        shown(machine, factory.browser_hours.rule(factory, "").0);
    }
    for browser in agents {
        let (rule, own) = factory.browser_hours.rule(factory, &browser.agent_id);
        shown(browser, rule);
        browser.own_hours = own;
    }
}

/// SetBrowserHours, the person's: the default, an agent's own, or an
/// agent following the default again.
pub(crate) fn set(factory: &Factory, request: &v1::SetBrowserHours) -> Result<(), RequestError> {
    let agent = request.agent_id.trim();
    if !agent.is_empty() && factory.lock().config.agent(agent).is_none() {
        return Err(RequestError::UnknownAgent(agent.to_owned()));
    }
    let rule = match (agent.is_empty(), request.use_default) {
        (true, true) => return Err(RequestError::Command("Only an agent can follow the default hours.".to_owned())),
        (false, true) => None,
        (_, false) => Some(Rule::of(request.hours.as_ref()).map_err(RequestError::Command)?),
    };
    factory.browser_hours.with(factory, |rules| {
        let db = factory.store.db();
        match rule {
            None => {
                db.execute("DELETE FROM browser_hours WHERE agent = ?1", [agent])?;
                rules.remove(agent);
            }
            Some(rule) => {
                let (from, until) = match rule {
                    Rule::Any => (None, None),
                    Rule::Hours(hours) => (Some(hours.from), Some(hours.until)),
                };
                db.execute(
                    "INSERT INTO browser_hours (agent, from_minute, until_minute) VALUES (?1, ?2, ?3)
                     ON CONFLICT (agent) DO UPDATE SET from_minute = ?2, until_minute = ?3",
                    params![agent, from, until],
                )?;
                rules.insert(agent.to_owned(), rule);
            }
        }
        Ok::<_, rusqlite::Error>(())
    })?;
    factory.browser_hours.changed.notify_one();
    factory.broadcast_workspace(&factory.lock());
    Ok(())
}

/// An agent deleted: its own hours go, so one given its id later starts
/// with the default.
pub(crate) fn forget(factory: &Factory, agent: &str) -> Result<(), rusqlite::Error> {
    if agent.is_empty() {
        return Ok(());
    }
    factory.browser_hours.with(factory, |rules| {
        factory.store.db().execute("DELETE FROM browser_hours WHERE agent = ?1", [agent])?;
        rules.remove(agent);
        Ok(())
    })
}

/// The longest it waits before looking again: a time zone changed in
/// Settings moves the hours' ends.
const AT_MOST: Duration = Duration::from_secs(60 * 60);

/// Sends the Workspace again whenever an agent's browser goes from acting
/// to looking only, or back.
pub(crate) async fn monitor(factory: Weak<Factory>) {
    let mut shown: Option<Vec<(String, bool)>> = None;
    loop {
        let Some(strong) = factory.upgrade() else { return };
        let browser = strong.lock().config.browser.clone();
        let (zone, _) = zone(&browser);
        let now = now().to_zoned_datetime(zone);
        let rules = strong.browser_hours.with(&strong, |rules| {
            let mut all = rules.clone();
            all.entry(String::new()).or_insert(DEFAULT);
            all
        });
        let mut states = Vec::new();
        let mut soonest: Option<ZonedDateTime> = None;
        for (agent, rule) in rules {
            let (look_only, until) = rule.at(&now);
            states.push((agent, look_only));
            if let Some(until) = until
                && soonest.as_ref().is_none_or(|soonest| until < *soonest)
            {
                soonest = Some(until);
            }
        }
        if shown.as_ref().is_some_and(|shown| *shown != states) {
            strong.broadcast_workspace(&strong.lock());
        }
        shown = Some(states);
        let changed = Arc::clone(&strong.browser_hours.changed);
        drop(strong);
        let wait = soonest
            .and_then(|at| at.timestamp().duration_since(now.timestamp()).try_into().ok())
            .map_or(AT_MOST, |wait: Duration| (wait + Duration::from_millis(50)).min(AT_MOST));
        let _ = tokio::time::timeout(wait, changed.notified()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(zone: &str, time: &str) -> ZonedDateTime {
        format!("2026-03-28T{time}:00[{zone}]").parse().expect("a time")
    }

    /// Hours from 7:00 until midnight hold between them; a range past
    /// midnight holds on both sides of it; each says when it next changes.
    #[test]
    fn hours_hold_from_their_start_until_their_end_past_midnight_too() {
        let zone = "Europe/Rome";
        let day = Rule::Hours(Hours { from: 7 * 60, until: DAY });
        assert!(day.at(&at(zone, "06:59")).0);
        let (look_only, until) = day.at(&at(zone, "07:00"));
        assert!(!look_only);
        assert_eq!(until.map(|until| until.to_string()), Some("2026-03-29T00:00:00+01:00[Europe/Rome]".to_owned()));
        let (look_only, until) = day.at(&at(zone, "23:59"));
        assert!(!look_only);
        assert_eq!(until.map(|until| until.datetime().to_string()), Some("2026-03-29T00:00:00".to_owned()));
        let (look_only, until) = day.at(&at(zone, "00:30"));
        assert!(look_only);
        assert_eq!(until.map(|until| until.datetime().to_string()), Some("2026-03-28T07:00:00".to_owned()));

        let night = Rule::Hours(Hours { from: 22 * 60, until: 6 * 60 });
        assert!(!night.at(&at(zone, "23:00")).0 && !night.at(&at(zone, "05:59")).0);
        assert!(night.at(&at(zone, "06:00")).0 && night.at(&at(zone, "21:59")).0);
        assert_eq!(night.at(&at(zone, "23:00")).1.map(|until| until.datetime().to_string()), Some("2026-03-29T06:00:00".to_owned()));
        assert_eq!(Rule::Any.at(&at(zone, "03:00")), (false, None));
    }

    /// A start the clocks skip, the night they go forward, comes as soon
    /// as the clock is past it.
    #[test]
    fn a_start_the_clocks_skip_comes_once_theyre_past_it() {
        let early = Rule::Hours(Hours { from: 2 * 60 + 30, until: DAY });
        let (look_only, until) = early.at(&"2026-03-29T01:00:00[Europe/Rome]".parse().expect("a time"));
        assert!(look_only);
        assert_eq!(until.map(|until| until.to_string()), Some("2026-03-29T03:30:00+02:00[Europe/Rome]".to_owned()));
    }

    #[test]
    fn hours_must_be_of_a_day_and_end_after_they_start() {
        let hours = |from_minute, until_minute| Rule::of(Some(&v1::BrowserHours { from_minute, until_minute }));
        assert_eq!(hours(420, 0), Ok(Rule::Hours(Hours { from: 420, until: DAY })));
        assert_eq!(hours(1320, 360), Ok(Rule::Hours(Hours { from: 1320, until: 360 })));
        assert!(hours(600, 600).is_err());
        assert!(hours(1440, 60).is_err());
        assert!(hours(60, 1441).is_err());
        assert_eq!(Rule::of(None), Ok(Rule::Any));
    }
}
