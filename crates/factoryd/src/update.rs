//! Updates, and getting back from a bad one.
//!
//! `scripts/release.sh` publishes a build into `<home>/releases/<version>/`: the
//! app bundle, the backend, and `backend-version`, which names an older
//! backend when the release only changed the app. Then it names the release in
//! `<home>/releases/latest`. Factory notices, the app offers the update, and
//! installing it replaces the app, and the backend when it's newer.
//!
//! The backend runs under a supervisor (`factoryd supervise`, installed once
//! and never updated). To update, the backend keeps itself as
//! `bin/factoryd.previous`, puts the new one in `bin/factoryd`, writes
//! `bin/trial.json` and exits; the supervisor starts the new one. The new
//! backend passes its trial by serving the app (or, with no app around, by
//! staying up). If it dies first, however it dies, the supervisor puts the
//! previous backend back, and Factory says the update failed.

#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use factory_protocol::v1::{self, UpdateCheckState as CheckState};

use crate::factory::{Factory, RequestError};
use crate::home::Home;

pub(crate) mod requests;

/// This build's version, stamped by the build scripts; "dev" otherwise.
pub const VERSION: &str = match option_env!("FACTORY_VERSION") {
    Some(version) => version,
    None => "dev",
};

/// Set by the supervisor for the backend it runs.
pub const SUPERVISED: &str = "FACTORY_SUPERVISED";

/// What the supervisor (`factoryd supervise`) does, as a number: bump it
/// whenever that changes (`supervise_backend` in main.rs, and what it calls
/// here: `start_trial`, `on_trial`, `update_failed`, `roll_back`,
/// `fall_back`). An update moves the LaunchAgent to its release's
/// supervisor, which restarts the backend a second time, only when the
/// installed supervisor's number is lower (`factoryd supervisor-version`);
/// supervisors from before it don't answer, and count as 0.
pub const SUPERVISOR_VERSION: u32 = 2;

/// The backend's exit status when something else holds its port (another
/// backend still stopping, a second supervisor's): the supervisor waits and
/// starts it again, never counting it as the backend failing, so it never
/// goes back to an earlier backend for it.
pub const PORT_IN_USE: u8 = 75;

/// What holds `port`, for the supervisor's log: a program of this user's
/// with its pid, another account, or that it can't tell.
pub fn port_holder(port: u16) -> String {
    match crate::card_actions::heard(port) {
        crate::card_actions::Heard::Mine(listener) => format!("{} (pid {})", listener.command, listener.pid),
        crate::card_actions::Heard::Others(user) => format!("another account ({user})"),
        crate::card_actions::Heard::Unknown => "not a program of this user's, or it can't tell".to_owned(),
    }
}

/// An approved card's update isn't what's here now.
const CHANGED: &str = "The update changed since it was approved, so it wasn't installed. Ask for it again.";

/// Time for the ack to reach the app before the backend hands over.
const RESTART_DELAY: Duration = Duration::from_millis(300);

/// How long a new backend has to serve an app that's trying to connect.
const TRIAL: Duration = Duration::from_secs(30);

/// Waits for the app to quit (forcing it after 10s), swaps the bundle (the
/// old one moved aside until the new one is in place), and reopens it;
/// Factory Dev in the background, as always. A third argument is a folder
/// to remove once it's done (the staged copy, `STAGED_APP`).
#[cfg(unix)]
const SWAP_APP: &str = r#"app="$1"; new="$2"; staged="$3"
(
  [ -z "$staged" ] || trap 'rm -rf "$staged"' EXIT
  for _ in $(seq 100); do pgrep -f "$app/Contents/MacOS/" >/dev/null || break; sleep 0.1; done
  pkill -f "$app/Contents/MacOS/"
  rm -rf "$app.updating" "$app.previous" && ditto "$new" "$app.updating" || exit 1
  # Moved aside, not deleted first: there's always an app, but for the
  # instant between two renames.
  mv "$app" "$app.previous" && mv "$app.updating" "$app" || { [ -d "$app" ] || mv "$app.previous" "$app"; exit 1; }
  rm -rf "$app.previous"
  case "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Contents/Info.plist")" in
    *.dev) open -g "$app" ;;
    *) open "$app" ;;
  esac
) </dev/null >/dev/null 2>&1 &"#;

/// The newest complete release.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Release {
    /// "" when none is published.
    pub version: String,
    /// The backend in it; older than `version` when only the app changed.
    pub backend: String,
    /// Its changelog (`CHANGELOG.md`), newest first: every version up to
    /// this one. Empty for releases made before releases carried one.
    pub changelog: Vec<ChangelogVersion>,
}

/// What one version added and fixed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChangelogVersion {
    /// "" for the entries not yet released (only a dev Factory's releases have them).
    pub version: String,
    /// When it was released, in ms since 1970: from its "Released" line, or
    /// its date-stamped version; 0 if unknown.
    pub released: i64,
    pub items: Vec<ChangelogItem>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ItemKind {
    #[default]
    Other,
    Added,
    Changed,
    Fixed,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChangelogItem {
    pub kind: ItemKind,
    /// Without its "Added"/"Changed:"/"Fixed:" in front, capitalized.
    pub text: String,
    /// As written.
    pub raw: String,
}

impl ChangelogVersion {
    pub(crate) fn to_proto(&self) -> factory_protocol::v1::ChangelogVersion {
        use factory_protocol::v1::{ChangelogItem as Item, ChangelogKind as Kind};
        let items = self
            .items
            .iter()
            .map(|item| {
                let kind = match item.kind {
                    ItemKind::Other => Kind::Other,
                    ItemKind::Added => Kind::Added,
                    ItemKind::Changed => Kind::Changed,
                    ItemKind::Fixed => Kind::Fixed,
                };
                Item { kind: kind.into(), text: item.text.clone(), raw: item.raw.clone() }
            })
            .collect();
        factory_protocol::v1::ChangelogVersion {
            version: self.version.clone(),
            released: self.released,
            items,
            unreleased: self.version.is_empty(),
        }
    }
}

/// Reads docs/CHANGELOG.md's format: `## <version>` headings (`## Unreleased`
/// for what isn't released yet), each followed by `- ` items, newest first.
/// An item's indented lines continue it. Anything else is left out.
pub fn parse_changelog(text: &str) -> Vec<ChangelogVersion> {
    let mut versions: Vec<ChangelogVersion> = Vec::new();
    let mut in_version = false;
    for line in text.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            let heading = heading.trim();
            in_version = heading == "Unreleased" || plain(heading);
            if in_version {
                let version = if heading == "Unreleased" { String::new() } else { heading.to_owned() };
                versions.push(ChangelogVersion { released: version_time(&version), version, items: Vec::new() });
            }
            continue;
        }
        let Some(version) = versions.last_mut().filter(|_| in_version) else { continue };
        if let Some(when) = line.strip_prefix("Released ")
            && version.items.is_empty()
            && let Some(at) = released_at(when)
        {
            version.released = at;
        } else if let Some(item) = line.strip_prefix("- ") {
            version.items.push(ChangelogItem { raw: item.trim().to_owned(), ..ChangelogItem::default() });
        } else if line.starts_with("  ")
            && !line.trim().is_empty()
            && let Some(last) = version.items.last_mut()
        {
            last.raw.push(' ');
            last.raw.push_str(line.trim());
        }
    }
    for item in versions.iter_mut().flat_map(|version| version.items.iter_mut()) {
        let (kind, text) = item_kind(&item.raw);
        item.kind = kind;
        item.text = text;
    }
    // Unreleased without entries says nothing.
    versions.retain(|version| !version.version.is_empty() || !version.items.is_empty());
    versions
}

/// "2026-11-20 10:12 UTC." (the line `scripts/changelog.sh stamp` writes
/// under a numbered version's heading) in ms since 1970.
fn released_at(text: &str) -> Option<i64> {
    let text = text.trim().trim_end_matches('.').strip_suffix(" UTC")?;
    let at: jiff::civil::DateTime = text.parse().ok()?;
    Some(at.to_zoned_datetime(jiff::tz::TimeZone::UTC).ok()?.timestamp().as_millisecond())
}

/// "Added the Tasks panel." -> (Added, "The Tasks panel."); "Fixed: x" -> (Fixed, "X").
fn item_kind(raw: &str) -> (ItemKind, String) {
    for (prefix, kind) in [("Added", ItemKind::Added), ("Changed", ItemKind::Changed), ("Fixed", ItemKind::Fixed)] {
        if let Some(rest) = raw.strip_prefix(prefix)
            && (rest.starts_with(' ') || rest.starts_with(':'))
        {
            let rest = rest.trim_start_matches(':').trim();
            let mut characters = rest.chars();
            if let Some(first) = characters.next() {
                return (kind, first.to_uppercase().chain(characters).collect());
            }
        }
    }
    (ItemKind::Other, raw.to_owned())
}

/// Where a version stands, oldest kinds first: the date stamps Factory used
/// until v0.1.0, then numbered versions, then "dev" (an unstamped build,
/// never offered an update).
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Rank<'a> {
    /// "2026.11.19-1958", ordered as text; anything else unknown goes here too.
    Stamp(&'a str),
    /// "v0.1.12": its numbers, and whether it's a release (true) or a build
    /// before it ("v0.1.13-dev.20261120-1012", ordered by what follows "-").
    Numbered([u64; 3], bool, &'a str),
    Dev,
}

/// "v0.1.12" -> 0, 1, 12; "v0.2.0-dev.20261120-1012" -> 0, 2, 0 and its build.
pub fn numbers(version: &str) -> Option<([u64; 3], Option<&str>)> {
    let rest = version.strip_prefix('v')?;
    let (numbers, build) = match rest.split_once('-') {
        Some((numbers, build)) => (numbers, Some(build)),
        None => (rest, None),
    };
    let mut parts =
        numbers.split('.').map(|part| if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) { None } else { part.parse().ok() });
    let found = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some((found, build))
}

fn rank(version: &str) -> Rank<'_> {
    if version == "dev" {
        return Rank::Dev;
    }
    match numbers(version) {
        Some((numbers, None)) => Rank::Numbered(numbers, true, ""),
        Some((numbers, Some(build))) => Rank::Numbered(numbers, false, build),
        None => Rank::Stamp(version),
    }
}

/// Orders versions by when they were made: a date stamp before every
/// numbered version, numbers part by part (v0.1.100 after v0.1.99, v0.2.0
/// after v0.1.500), a dev build before the release it leads to.
///
/// Numbered versions start with "v" so that a backend or app from before them,
/// which compares versions as text, sees v0.1.0 as newer than any date stamp
/// ("v" sorts after digits) and offers the update to it.
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    rank(a).cmp(&rank(b))
}

/// Whether `candidate` is newer than `than`.
pub fn newer(candidate: &str, than: &str) -> bool {
    compare_versions(candidate, than).is_gt()
}

/// "2026.11.18-2123" (UTC, as `scripts/lib.sh` stamped them, maybe with `.SS`)
/// in ms since 1970; 0 when it isn't such a version.
pub fn version_time(version: &str) -> i64 {
    let parse = || -> Option<i64> {
        let (date, time) = version.split_once('-')?;
        let mut date = date.split('.');
        let (year, month, day) = (date.next()?.parse().ok()?, date.next()?.parse().ok()?, date.next()?.parse().ok()?);
        let (clock, seconds) = time.split_once('.').unwrap_or((time, "0"));
        if clock.len() != 4 || date.next().is_some() {
            return None;
        }
        let (hour, minute) = (clock[..2].parse().ok()?, clock[2..].parse().ok()?);
        let at = jiff::civil::DateTime::new(year, month, day, hour, minute, seconds.parse().ok()?, 0).ok()?;
        Some(at.to_zoned_datetime(jiff::tz::TimeZone::UTC).ok()?.timestamp().as_millisecond())
    };
    parse().unwrap_or(0)
}

pub async fn latest(home: &Home) -> Release {
    let Ok(text) = tokio::fs::read_to_string(home.releases().join("latest")).await else { return Release::default() };
    let version = text.trim();
    let dir = home.releases().join(version);
    if !plain(version) || !dir.join(crate::home::program("factoryd")).is_file() {
        return Release::default();
    }
    let backend = match tokio::fs::read_to_string(dir.join("backend-version")).await {
        Ok(backend) if plain(backend.trim()) => backend.trim().to_owned(),
        _ => version.to_owned(),
    };
    let changelog = tokio::fs::read_to_string(dir.join("CHANGELOG.md")).await.map(|text| parse_changelog(&text)).unwrap_or_default();
    Release { version: version.to_owned(), backend, changelog }
}

pub(crate) fn plain(version: &str) -> bool {
    !version.is_empty() && version.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

/// A backend update that hasn't proven itself yet.
#[derive(Debug, Serialize, Deserialize)]
struct Trial {
    from: String,
    to: String,
    /// The new backend has started at least once.
    #[serde(default)]
    started: bool,
    /// Why it stopped, when it could say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

/// An update that didn't start, which Factory went back from.
#[derive(Debug, Serialize, Deserialize)]
struct Failed {
    version: String,
    back_to: String,
    reason: String,
}

fn read_trial(home: &Home) -> Option<Trial> {
    let bytes = std::fs::read(home.trial_path()).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_json(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    crate::factory::replace_file(path, &bytes, None)
}

fn remove(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Called by the supervisor before it starts the backend: if an update is on
/// trial, this start is its chance. Marked here rather than by the backend, so
/// even one that can't run at all is caught.
pub fn start_trial(home: &Home) -> std::io::Result<()> {
    let Some(mut trial) = read_trial(home) else { return Ok(()) };
    if trial.started {
        return Ok(());
    }
    trial.started = true;
    write_json(&home.trial_path(), &trial)
}

/// A backend on trial couldn't start; says why, for the supervisor.
pub fn trial_failed(home: &Home, reason: &dyn std::fmt::Display) {
    let Some(mut trial) = read_trial(home) else { return };
    trial.reason = Some(format!("{reason}"));
    if let Err(error) = write_json(&home.trial_path(), &trial) {
        tracing::error!(%error, "could not record why the update failed");
    }
}

/// An update is on trial: the backend started now is new, or the one
/// before it coming back.
pub fn on_trial(home: &Home) -> bool {
    read_trial(home).is_some()
}

/// The version an update to `version` on trial is from, while it's on
/// trial.
pub(crate) fn trial_from(home: &Home, version: &str) -> Option<String> {
    read_trial(home).filter(|trial| trial.to == version).map(|trial| trial.from)
}

/// The last update that failed and was gone back from: its version, and
/// the one it went back to.
pub(crate) fn went_back(home: &Home) -> Option<(String, String)> {
    let failed: Failed = serde_json::from_slice(&std::fs::read(home.update_failed_path()).ok()?).ok()?;
    Some((failed.version, failed.back_to))
}

/// Tests: an update from `from` to this build is on trial, started.
#[cfg(feature = "test-hooks")]
pub fn trial_for_test(home: &Home, from: &str) {
    let trial = Trial { from: from.to_owned(), to: VERSION.to_owned(), started: true, reason: None };
    if let Some(folder) = home.trial_path().parent() {
        std::fs::create_dir_all(folder).expect("the trial's folder");
    }
    write_json(&home.trial_path(), &trial).expect("trial.json");
}

/// The backend a rollback would go back to: the one before the update on
/// trial, if one is.
pub(crate) fn rollback_version(home: &Home) -> Option<String> {
    read_trial(home).map(|trial| trial.from).filter(|from| !from.is_empty())
}

/// For the supervisor, after the backend stopped or couldn't be started:
/// whether that was an update failing. A trial that hasn't started yet means
/// the backend stopped to hand over to the update.
pub fn update_failed(home: &Home) -> bool {
    read_trial(home).is_some_and(|trial| trial.started)
}

/// Puts the previous backend back after a failed update, and records why.
pub fn roll_back(home: &Home, how_it_ended: &str) -> std::io::Result<()> {
    let trial = read_trial(home);
    restore_previous(home)?;
    if let Some(trial) = trial {
        let reason = trial.reason.unwrap_or_else(|| how_it_ended.to_owned());
        tracing::warn!(version = %trial.to, back_to = %trial.from, %reason, "update failed; went back");
        write_json(&home.update_failed_path(), &Failed { version: trial.to, back_to: trial.from, reason })?;
    }
    remove(&home.trial_path())
}

/// Why the last update had to be undone, as " <reason>", to follow a
/// sentence; "" when it wasn't, or Claktory couldn't say.
pub(crate) fn failed_reason(home: &Home) -> String {
    let failed = std::fs::read(home.update_failed_path()).ok().and_then(|bytes| serde_json::from_slice::<Failed>(&bytes).ok());
    match failed {
        Some(failed) if !failed.reason.trim().is_empty() => format!(" {}", failed.reason.trim()),
        _ => String::new(),
    }
}

/// The version of the last update that had to be undone, if one was.
fn failed_version(home: &Home) -> Option<String> {
    let bytes = std::fs::read(home.update_failed_path()).ok()?;
    serde_json::from_slice::<Failed>(&bytes).ok().map(|failed| failed.version)
}

/// What the app shows when the last update had to be undone; "" otherwise.
pub fn failure_message(home: &Home) -> String {
    let Ok(bytes) = std::fs::read(home.update_failed_path()) else { return String::new() };
    match serde_json::from_slice::<Failed>(&bytes) {
        Ok(failed) if failed.version.is_empty() => {
            format!("Claktory on {} kept stopping, so it went back to the version before. {}", crate::remote::machine_name(), failed.reason)
        }
        Ok(failed) => {
            format!("{} didn't start, so {} went back to the version before. {}", failed.version, crate::remote::machine_name(), failed.reason)
        }
        Err(_) => String::new(),
    }
}

/// The last update installed here (Workspace.last_update), kept in the
/// home across restarts.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub(crate) struct Record {
    pub(crate) from: String,
    pub(crate) to: String,
    /// Who started it, and their device's id (`crate::activity::Actor`).
    pub(crate) by: String,
    pub(crate) by_device_id: String,
    pub(crate) started_ms: i64,
    /// When the new version first served an app; 0 until it has.
    #[serde(default)]
    pub(crate) done_ms: i64,
    /// The backend stops now for the update: the next start follows it.
    #[serde(default)]
    restarting: bool,
    /// An agent's request the person approved (`requests`): the agent,
    /// and the card, whose asker the next start tells how it went.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) asker: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) request: String,
}

/// The update an approved card shows (`requests`), which the install must
/// still be: its version and, unless it brings no backend, the backend's
/// SHA-256; and the card, for the update's record.
#[derive(Clone, Debug)]
pub(crate) struct Expected {
    pub(crate) version: String,
    pub(crate) backend_sha256: String,
    pub(crate) asker: String,
    pub(crate) request: String,
}

impl Record {
    pub(crate) fn view(&self) -> v1::UpdateRecord {
        v1::UpdateRecord {
            from: self.from.clone(),
            to: self.to.clone(),
            by: self.by.clone(),
            by_device_id: self.by_device_id.clone(),
            started_ms: self.started_ms,
            done_ms: self.done_ms,
            asker_id: self.asker.clone(),
        }
    }

    fn restart(&self) -> v1::UpdateRestart {
        v1::UpdateRestart { from: self.from.clone(), to: self.to.clone(), by: self.by.clone(), at_ms: crate::transcript::now_ms() }
    }
}

/// This start follows a restart for an update (`Record::restarting`).
static AFTER_UPDATE: AtomicBool = AtomicBool::new(false);

/// Whether this backend started after it, or the one before it, stopped to
/// restart for an update: what that stop cut off, the update did.
pub(crate) fn after_update() -> bool {
    AFTER_UPDATE.load(Ordering::Relaxed)
}

/// The last update installed here, read as the backend starts, which
/// takes in whether its own start follows that update's restart
/// (`after_update`).
pub(crate) fn last_update(home: &Home) -> Option<Record> {
    let (record, after) = took_restart(home);
    if after {
        AFTER_UPDATE.store(true, Ordering::Relaxed);
    }
    record
}

/// The last update installed here, and whether this start follows its
/// restart: true only once, at the first start after it.
fn took_restart(home: &Home) -> (Option<Record>, bool) {
    let read = std::fs::read(home.update_record_path()).ok().and_then(|data| serde_json::from_slice::<Record>(&data).ok());
    let Some(mut record) = read else {
        return (None, false);
    };
    if !record.restarting {
        return (Some(record), false);
    }
    record.restarting = false;
    if let Err(error) = write_json(&home.update_record_path(), &record) {
        tracing::warn!(%error, "could not note the update's restart as done");
    }
    (Some(record), true)
}

/// Where this Claktory's updates come from (Workspace.update_source).
pub(crate) fn source(factory: &Factory) -> v1::UpdateSource {
    let organization = factory.feed.org_here().is_some_and(|here| here.managed.iter().any(|key| key == "updates"));
    source_of(crate::channel::url().is_some(), crate::channel::turned_off(), organization)
}

/// `source`, from whether this Claktory has a channel, whether the
/// environment turned it off, and whether its organization holds its
/// updates. The organization only chooses which version, and when: the
/// release still comes from Claktory's channel, signed with its release
/// keys, so a Claktory with no channel isn't updated by it either.
fn source_of(channel: bool, turned_off: bool, organization: bool) -> v1::UpdateSource {
    if channel && organization {
        v1::UpdateSource::Organization
    } else if channel {
        v1::UpdateSource::Channel
    } else if turned_off {
        v1::UpdateSource::Environment
    } else {
        v1::UpdateSource::ThisComputer
    }
}

/// Whether the backend is serving: an app tried to connect, and one got its
/// state. A new backend passes its trial on that.
#[derive(Debug)]
pub struct Health {
    tried: AtomicBool,
    served: watch::Sender<bool>,
}

impl Default for Health {
    fn default() -> Health {
        Health { tried: AtomicBool::new(false), served: watch::Sender::new(false) }
    }
}

impl Health {
    pub(crate) fn connecting(&self) {
        self.tried.store(true, Ordering::Relaxed);
    }

    pub(crate) fn served(&self) {
        self.served.send_replace(true);
    }
}

/// Asking again within this of the last check gives its answer again.
const CHECK_AGAIN_AFTER: Duration = Duration::from_secs(10);

/// The release channel, shared by its schedule and Check for updates so
/// only one of them reads or downloads at a time, and the person's checks.
#[derive(Default)]
pub struct Updates {
    channel: std::sync::OnceLock<Arc<tokio::sync::Mutex<crate::channel::Channel>>>,
    /// A check the person asked for is running.
    asked: AtomicBool,
    /// When the person's last check finished.
    last: std::sync::Mutex<Option<std::time::Instant>>,
    /// When the last check of any kind started, in ms since 1970 by the
    /// clock (0: none yet), for `check_if_stale`.
    started_ms: AtomicI64,
}

/// What a finished check says: `failed`, unless a newer release than this
/// backend is here to offer.
fn answer(latest: &Release, failed: Option<String>) -> v1::UpdateCheck {
    answer_for(VERSION, latest, failed)
}

/// As `answer`, for a backend of version `running`. An unstamped one ("dev")
/// is older than any release, as the channel takes it.
fn answer_for(running: &str, latest: &Release, failed: Option<String>) -> v1::UpdateCheck {
    let checked_ms = crate::transcript::now_ms();
    let offered = !latest.version.is_empty() && (running == "dev" || newer(&latest.version, running));
    if offered {
        return v1::UpdateCheck { state: CheckState::Ready.into(), version: latest.version.clone(), checked_ms, ..Default::default() };
    }
    if let Some(error) = failed {
        return v1::UpdateCheck { state: CheckState::Failed.into(), error, checked_ms, ..Default::default() };
    }
    v1::UpdateCheck { state: CheckState::UpToDate.into(), version: running.to_owned(), checked_ms, ..Default::default() }
}

impl Factory {
    /// Judges a backend on trial: it passes once it serves an app, or when no
    /// app tried to connect within the trial. An app that tried and wasn't
    /// served fails it: the backend exits and the supervisor goes back.
    pub(crate) fn watch_trial(self: &Arc<Self>) {
        if read_trial(&self.home).is_none() {
            return;
        }
        let factory = self.clone();
        tokio::spawn(async move {
            let mut served = factory.health.served.subscribe();
            let passed = tokio::time::timeout(TRIAL, served.wait_for(|served| *served)).await.is_ok();
            if passed || !factory.health.tried.load(Ordering::Relaxed) {
                factory.pass_trial();
                requests::restarted(&factory);
            } else {
                trial_failed(&factory.home, &"It couldn't serve the app.");
                crate::account::analytics::backend_stopped(&factory.home);
                std::process::exit(1);
            }
        });
    }

    fn pass_trial(&self) {
        for path in [self.home.trial_path(), self.home.update_failed_path()] {
            if let Err(error) = remove(&path) {
                tracing::error!(%error, path = %path.display(), "could not finish the update");
            }
        }
        tracing::info!(version = VERSION, "update passed its trial");
        // No rollback now: conversations are saved as JSON Lines.
        self.old_segments.store(false, std::sync::atomic::Ordering::Relaxed);
        // No rollback now: the supervisor forgets the vault's key.
        crate::vault::handoff::release();
        let mut inner = self.lock();
        inner.update_error.clear();
        self.broadcast_workspace(&inner);
    }

    pub(crate) async fn refresh_release(&self) {
        let latest = crate::feed::settings::offered(self, latest(&self.home).await);
        let mut inner = self.lock();
        if inner.latest_release != latest {
            tracing::info!(version = %latest.version, backend = %latest.backend, "release published");
            // A new release is a new chance: forget the last one that failed.
            // Not the same one offered again, nor none (an organization's
            // rules arriving after a start take a version away, then give it
            // back).
            let new = !latest.version.is_empty() && failed_version(&self.home).is_none_or(|failed| failed != latest.version);
            if new && !inner.update_error.is_empty() {
                if let Err(error) = remove(&self.home.update_failed_path()) {
                    tracing::error!(%error, "could not clear the failed update");
                }
                inner.update_error.clear();
            }
            inner.latest_release = latest;
            // A release that turned up after a check, from anywhere, is
            // what that check's answer says now.
            if matches!(inner.update_check.state(), CheckState::UpToDate | CheckState::Ready | CheckState::Failed) {
                inner.update_check = answer(&inner.latest_release, None);
            }
            self.broadcast_workspace(&inner);
        }
    }

    /// Settings' Check for updates: checks the channel and the releases
    /// here now, in the background; Workspace.update_check says what it
    /// found. While a check runs, or within `CHECK_AGAIN_AFTER` of the last,
    /// asking again changes nothing.
    pub fn check_for_updates(self: &Arc<Self>) -> Result<(), RequestError> {
        {
            let mut last = self.updates.last.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if self.updates.asked.load(Ordering::Relaxed) || last.is_some_and(|at| at.elapsed() < CHECK_AGAIN_AFTER) {
                return Ok(());
            }
            self.updates.asked.store(true, Ordering::Relaxed);
            self.updates.started_ms.store(crate::transcript::now_ms(), Ordering::Relaxed);
            *last = None;
        }
        self.show_check(v1::UpdateCheck { state: CheckState::Checking.into(), checked_ms: crate::transcript::now_ms(), ..Default::default() });
        let factory = self.clone();
        tokio::spawn(async move {
            let failed = match factory.updates.channel.get().cloned() {
                // Waits for a check of the schedule's that's running.
                Some(channel) => factory.check_channel(&mut *channel.lock().await, true).await.err(),
                None => None,
            };
            factory.refresh_release().await;
            {
                let mut inner = factory.lock();
                inner.update_check = answer(&inner.latest_release, failed);
                factory.broadcast_workspace(&inner);
            }
            *factory.updates.last.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(std::time::Instant::now());
            factory.updates.asked.store(false, Ordering::Relaxed);
        });
        Ok(())
    }

    /// Checks the release channel at `url` from now on (`channel::poll`
    /// checks it on a schedule); once, at start.
    pub fn use_channel(&self, url: &str) {
        let _ = self.updates.channel.set(Arc::new(tokio::sync::Mutex::new(crate::channel::Channel::new(self.home.clone(), url))));
    }

    /// Checks on the schedule's behalf when 15 minutes or more by the clock
    /// have passed since the last check started (`channel::poll` each
    /// minute, and CheckForUpdates.if_stale when an app comes back to the
    /// front); otherwise, or while a check runs, nothing.
    pub fn check_if_stale(self: &Arc<Self>) {
        let now = crate::transcript::now_ms();
        let started = self.updates.started_ms.load(Ordering::Relaxed);
        let every = i64::try_from(crate::channel::EVERY.as_millis()).unwrap_or(i64::MAX);
        // A clock set back counts as due, rather than waiting for it to catch up.
        let due = now < started || now - started >= every;
        if !due || self.updates.asked.load(Ordering::Relaxed) || self.updates.channel.get().is_none() {
            return;
        }
        if self.updates.started_ms.compare_exchange(started, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
            return;
        }
        let factory = self.clone();
        tokio::spawn(async move { factory.check_on_schedule().await });
    }

    /// Tests: the last check started `minutes` ago by the clock.
    #[doc(hidden)]
    pub fn checked_minutes_ago_for_test(&self, minutes: i64) {
        self.updates.started_ms.store(crate::transcript::now_ms() - minutes * 60_000, Ordering::Relaxed);
    }

    /// The scheduled check of the channel. A check that found what's there
    /// is the answer shown, with when (UpdateCheck.checked_ms, "Checked 4
    /// min ago"); a failure shows only of a download it showed, and any
    /// other failure leaves the answer as it was.
    pub async fn check_on_schedule(self: &Arc<Self>) {
        let Some(channel) = self.updates.channel.get().cloned() else { return };
        // As `check_if_stale` took it, or now for the first check.
        let _ = self.updates.started_ms.compare_exchange(0, crate::transcript::now_ms(), Ordering::Relaxed, Ordering::Relaxed);
        let result = self.check_channel(&mut *channel.lock().await, false).await;
        self.refresh_release().await;
        if self.updates.asked.load(Ordering::Relaxed) {
            return;
        }
        let mut inner = self.lock();
        let shown = inner.update_check.state();
        let now = match result {
            Ok(()) => answer(&inner.latest_release, None),
            // The download it showed failed.
            Err(why) if shown == CheckState::Downloading => answer(&inner.latest_release, Some(why)),
            // A failure nobody asked about leaves the answer as it was: it
            // never turns into "up to date".
            Err(_) => return,
        };
        inner.update_check = now;
        self.broadcast_workspace(&inner);
    }

    /// Reads the channel and downloads a newer release, showing it as
    /// downloading when the person asked or saw an answer already. Err says
    /// why it couldn't, for the person.
    async fn check_channel(&self, channel: &mut crate::channel::Channel, asked: bool) -> Result<(), String> {
        use crate::channel::{ChannelError, Checked, Found};
        let words = |error: ChannelError| {
            tracing::warn!(%error, "could not check for releases");
            match error {
                ChannelError::Fetch(_) => "Claktory couldn't reach the update server. Check your internet connection, then try again.".to_owned(),
                ChannelError::Manifest(_) => "The update server's answer couldn't be read. Try again later.".to_owned(),
                ChannelError::Unsigned(_) => "The update offered isn't signed by Claktory, so it wasn't downloaded.".to_owned(),
                ChannelError::Rejected { version, .. } => format!("{version} didn't download correctly, so Claktory didn't keep it."),
                ChannelError::Stale(_) => "Couldn't check for updates: the answer was older than the last one. Try again later.".to_owned(),
                ChannelError::Io(error) => format!("Claktory couldn't save the update: {error}."),
            }
        };
        match channel.find().await {
            Ok(Found::UpToDate) => Ok(()),
            Ok(Found::Skipped { version, why }) => Err(format!("{version} is out, but it can't run here: {why}.")),
            Ok(Found::Newer(manifest, tarball)) => {
                if asked || self.lock().update_check.state() != CheckState::None {
                    self.show_check(v1::UpdateCheck {
                        state: CheckState::Downloading.into(),
                        version: manifest.version.clone(),
                        checked_ms: crate::transcript::now_ms(),
                        ..Default::default()
                    });
                }
                match channel.fetch(&manifest, &tarball).await {
                    Ok(Checked::Downloaded(version)) => {
                        tracing::info!(%version, "release ready to install");
                        Ok(())
                    }
                    Ok(_) => Ok(()),
                    Err(error) => Err(words(error)),
                }
            }
            Err(error) => Err(words(error)),
        }
    }

    /// Tells every connected app this backend stops now to restart for the
    /// update `record`, and keeps it, so the next start knows.
    fn restarting_for(&self, mut record: Record) {
        record.restarting = true;
        if let Err(error) = write_json(&self.home.update_record_path(), &record) {
            tracing::warn!(%error, "could not keep the update's record");
        }
        record.restarting = false;
        let mut inner = self.lock();
        inner.update_restart = Some(record.restart());
        inner.last_update = Some(record);
        self.broadcast_workspace(&inner);
    }

    /// Before the second restart an update makes (Claktory's background
    /// service brought up to date): said as the update's restart, when this
    /// backend is the update's.
    pub fn restarting_again(&self) {
        let record = self.lock().last_update.clone().filter(|record| record.to == VERSION);
        if let Some(record) = record {
            self.restarting_for(record);
        }
    }

    /// The update this backend is (on trial, or the version it brought),
    /// once it has served an app: done.
    pub(crate) fn note_update_done(self: &Arc<Self>) {
        let on_trial = read_trial(&self.home).is_some();
        if !self.lock().last_update.as_ref().is_some_and(|record| record.done_ms == 0 && (on_trial || record.to == VERSION)) {
            return;
        }
        let factory = self.clone();
        tokio::spawn(async move {
            let mut served = factory.health.served.subscribe();
            if served.wait_for(|served| *served).await.is_err() {
                return;
            }
            let mut inner = factory.lock();
            let Some(record) = inner.last_update.as_mut() else { return };
            record.done_ms = crate::transcript::now_ms();
            if let Err(error) = write_json(&factory.home.update_record_path(), record) {
                tracing::warn!(%error, "could not note the update as done");
            }
            factory.broadcast_workspace(&inner);
        });
    }

    fn show_check(&self, check: v1::UpdateCheck) {
        let mut inner = self.lock();
        inner.update_check = check;
        self.broadcast_workspace(&inner);
    }

    /// Installs the update `by` (a device's name and id) asked for.
    pub async fn install_update(self: &Arc<Self>, app_path: &str, by: (&str, &str)) -> Result<(), RequestError> {
        self.install_update_expected(app_path, by, None).await
    }

    /// `install_update`, refused unless the update is still the one an
    /// approved card showed (`expected`).
    pub(crate) async fn install_update_expected(
        self: &Arc<Self>,
        app_path: &str,
        by: (&str, &str),
        expected: Option<Expected>,
    ) -> Result<(), RequestError> {
        // Never while Claktory stops, and no stop while it
        // goes in: the backend's going away would read as a failed update.
        self.service.begin_update()?;
        let installed = self.put_update_in(app_path, by, expected.as_ref()).await;
        if !matches!(installed, Ok(true)) {
            self.service.update_failed();
        }
        installed.map(drop)
    }

    /// Installs the update; Ok(true) when this backend stops for the new one.
    async fn put_update_in(self: &Arc<Self>, app_path: &str, by: (&str, &str), expected: Option<&Expected>) -> Result<bool, RequestError> {
        let latest = self.lock().latest_release.clone();
        let refused = |version: &str| {
            crate::feed::settings::update_refused(&crate::feed::settings::rules(self), version, VERSION, crate::transcript::now_ms())
        };
        if latest.version.is_empty() {
            // One the organization doesn't allow isn't offered: it says why.
            let here = crate::update::latest(&self.home).await.version;
            return Err(if here.is_empty() { None } else { refused(&here) }.map_or(RequestError::NoRelease, RequestError::Organization));
        }
        if let Some(why) = refused(&latest.version) {
            return Err(RequestError::Organization(why));
        }
        if expected.is_some_and(|expected| expected.version != latest.version) {
            return Err(RequestError::Usage(CHANGED.to_owned()));
        }
        let release = self.home.releases().join(&latest.version);
        // Before anything moves, so an app isn't swapped for an update
        // refused; and again below, on the very bytes put in.
        if let Some(expected) = expected.filter(|expected| !expected.backend_sha256.is_empty()) {
            let backend = release.join(crate::home::program("factoryd"));
            let sha = tokio::task::spawn_blocking(move || requests::sha256_of(&backend)).await.map_err(std::io::Error::other)??;
            if sha != expected.backend_sha256 {
                return Err(RequestError::Usage(CHANGED.to_owned()));
            }
        }
        // On Windows the app names the folder it's installed in, which must
        // be Claktory's own: the new version goes in beside the one running,
        // and the launcher starts it once the app restarts.
        #[cfg(windows)]
        if !app_path.is_empty() {
            let root = crate::windows::dirs::programs()?;
            let same = |path: &Path| crate::windows::fs::canonical(path).ok().map(|path| path.to_string_lossy().to_lowercase());
            if same(Path::new(app_path)).is_none() || same(Path::new(app_path)) != same(&root) {
                return Err(RequestError::NotAnApp(app_path.to_owned()));
            }
            let (from, version) = (release.clone(), latest.version.clone());
            tokio::task::spawn_blocking(move || {
                crate::windows::app_install::install(
                    &root,
                    &from,
                    &version,
                    crate::windows::authenticode::check_release,
                    crate::windows::authenticode::check_program,
                )
            })
            .await
            .map_err(std::io::Error::other)?
            .map_err(|why| std::io::Error::other(format!("Claktory couldn't put the new app in: {why}")))?;
        }
        #[cfg_attr(windows, allow(unused_mut))]
        let mut swap: Option<(std::path::PathBuf, std::path::PathBuf)> = None;
        #[cfg(unix)]
        if !app_path.is_empty() {
            let app = Path::new(app_path);
            if !app.extension().is_some_and(|extension| extension == "app") || !app.is_dir() {
                return Err(RequestError::NotAnApp(app_path.to_owned()));
            }
            let Some(new_app) = release_app(&release, app) else { return Err(RequestError::NotAnApp(app_path.to_owned())) };
            // Checked before anything moves, so an app it can't replace stays as it is.
            let folder = app.parent().unwrap_or(Path::new("/"));
            if !writable(folder) {
                return Err(RequestError::AppNotWritable(folder.display().to_string()));
            }
            swap = Some((app.to_path_buf(), new_app));
        }
        // An app-only release leaves the backend, and the agents it's running, alone.
        let backend_too = latest.backend != VERSION;
        // What goes in is copied where agents' commands can't write, and
        // checked there, before anything moves (`stage_release`).
        let signed = self.own_team().await.map(|team| Signed {
            team,
            backend: latest.backend.clone(),
            version: latest.version.clone(),
            installed_app: swap.as_ref().and_then(|(app, _)| app_version(app)),
            running: VERSION.to_owned(),
            codesign: for_test(&self.home).codesign.unwrap_or_else(|| "/usr/bin/codesign".into()),
        });
        let home = self.home.clone();
        let from = release.clone();
        let new_app = swap.as_ref().map(|(_, new_app)| new_app.clone());
        // On Linux, while agents' commands are contained: only files just as
        // a channel gave them, there being no signature to check.
        #[cfg(target_os = "linux")]
        let verified = crate::sandbox::on(self).then(|| crate::channel::verified(&self.home, &latest.version));
        let staged = tokio::task::spawn_blocking(move || {
            let staged = stage_release(&home, &from, new_app.as_deref(), backend_too, signed.as_ref());
            #[cfg(target_os = "linux")]
            let staged = staged.and_then(|staged| match &verified {
                Some(files) => check_verified(&staged, files.as_ref()).map(|()| staged).inspect_err(|_| remove_staged(&home)),
                None => Ok(staged),
            });
            staged
        })
        .await
        .map_err(std::io::Error::other)?;
        let staged = match staged {
            Ok(staged) => staged,
            Err(error @ RequestError::BadRelease(_)) => {
                // Gone, so the channel downloads the real one afresh rather
                // than counting this one as what's here; never the release
                // this backend runs from.
                if latest.version != VERSION {
                    if let Err(error) = std::fs::remove_dir_all(&release) {
                        tracing::warn!(%error, release = %release.display(), "couldn't remove a release that wasn't installed");
                    }
                    self.refresh_release().await;
                }
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        #[cfg(unix)]
        if let Some((app, _)) = &swap {
            let staged_app = staged.app.as_deref().expect("the app was staged");
            let status = tokio::process::Command::new("/bin/sh")
                .args(["-c", SWAP_APP, "sh"])
                .arg(app)
                .arg(staged_app)
                .arg(staged_app_dir(&self.home))
                // ditto, mv, pkill and open from the system, never a folder of the user's.
                .env("PATH", crate::programs::SYSTEM_PATH)
                // Its own process group, so nothing that stops the backend stops it.
                .process_group(0)
                .status()
                .await?;
            if !status.success() {
                remove_staged(&self.home);
                return Err(RequestError::Io(std::io::Error::other("couldn't start replacing the app")));
            }
        }
        if !backend_too {
            return Ok(false);
        }
        let installed = self.put_backend_in(&latest, &staged.release, by, expected).await;
        let _ = std::fs::remove_dir_all(&staged.release);
        installed
    }

    /// The team that signed this backend, whose signature an update's code
    /// must carry; None when none did (ad hoc: a dev Claktory, a test), and
    /// on Linux, which checks no signatures.
    async fn own_team(&self) -> Option<String> {
        if let Some(team) = for_test(&self.home).team {
            return team;
        }
        crate::channel::own_team().await
    }

    /// Puts the backend staged in `staged` (and its helpers and tools) in
    /// place of this one, for `by` (who asked, and from which device);
    /// Ok(true), as this backend stops for it.
    async fn put_backend_in(
        self: &Arc<Self>,
        latest: &Release,
        staged: &Path,
        by: (&str, &str),
        expected: Option<&Expected>,
    ) -> Result<bool, RequestError> {
        let backend = self.home.backend();
        let new_backend = tokio::fs::read(staged.join(crate::home::program("factoryd"))).await?;
        if let Some(expected) = expected
            && !expected.backend_sha256.is_empty()
            && crate::encoding::hex(&<sha2::Sha256 as sha2::Digest>::digest(&new_backend)) != expected.backend_sha256
        {
            return Err(RequestError::Usage(CHANGED.to_owned()));
        }
        let supervised = std::env::var_os(SUPERVISED).is_some();
        // The helpers first: the backend going in is what makes it count.
        let home = self.home.clone();
        let from = staged.to_path_buf();
        tokio::task::spawn_blocking(move || {
            #[cfg(target_os = "macos")]
            put_browser_app(&home, &from)?;
            stage_helpers(&home, &from)
        })
        .await
        .map_err(std::io::Error::other)??;
        let replaced = async {
            if supervised {
                let running = tokio::fs::read(std::env::current_exe()?).await?;
                // The next backend needn't keep a copy of the sign-ins for this one.
                crate::vault::signins::note_backend(&self.home, &running);
                write_durably(self.home.previous_backend(), running).await?;
                let trial = Trial { from: VERSION.to_owned(), to: latest.backend.clone(), started: false, reason: None };
                write_json(&self.home.trial_path(), &trial)?;
            }
            write_durably(backend.clone(), new_backend).await
        };
        if let Err(error) = replaced.await {
            // The backend stays as it was, so its helpers go back too.
            if let Err(error) = restore_helpers(&self.home) {
                tracing::error!(%error, "could not put the helpers back");
            }
            return Err(error.into());
        }
        tracing::info!(from = VERSION, to = %latest.backend, supervised, "updating");
        let record = Record {
            from: VERSION.to_owned(),
            to: latest.backend.clone(),
            by: by.0.to_owned(),
            by_device_id: by.1.to_owned(),
            started_ms: crate::transcript::now_ms(),
            asker: expected.map(|expected| expected.asker.clone()).unwrap_or_default(),
            request: expected.map(|expected| expected.request.clone()).unwrap_or_default(),
            ..Record::default()
        };
        self.restarting_for(record);
        let factory = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(RESTART_DELAY).await;
            if supervised {
                // The supervisor starts the new backend and watches it,
                // handing it the open vault's key.
                #[cfg(unix)]
                factory.vault.hand_over(false);
                #[cfg(windows)]
                factory.vault.hand_over();
                factory.store.write_calls();
                crate::account::analytics::backend_stopped(&factory.home);
                std::process::exit(0);
            }
            // Nobody to watch over it, on Windows, where nothing replaces a
            // process in place: the new backend is started, and this one
            // exits once it has. The vault opens again by itself, or asks.
            #[cfg(windows)]
            {
                factory.vault.hand_over();
                factory.store.write_calls();
                crate::account::analytics::backend_stopped(&factory.home);
                match std::process::Command::new(&backend).args(std::env::args_os().skip(1)).spawn() {
                    Ok(_) => std::process::exit(0),
                    Err(error) => {
                        crate::account::analytics::backend_started(&factory);
                        tracing::error!(%error, backend = %backend.display(), "couldn't start the update");
                    }
                }
            }
            // Nobody to watch over it: become the new backend in place, the
            // open vault's key handed over through an fd it keeps.
            #[cfg(unix)]
            {
                let mut command = std::process::Command::new(&backend);
                command.args(std::env::args_os().skip(1));
                let handed = factory.vault.hand_over(true);
                if let Some(fd) = &handed {
                    command.env(crate::vault::handoff::FD_ENV, std::os::fd::AsRawFd::as_raw_fd(fd).to_string());
                }
                crate::account::analytics::backend_stopped(&factory.home);
                let error = command.exec();
                drop(handed);
                crate::account::analytics::backend_started(&factory);
                tracing::error!(%error, backend = %backend.display(), "couldn't start the update");
            }
        });
        Ok(true)
    }
}

/// The release's app that replaces `installed`: the one with its name, or
/// else the one with its bundle id, so an app renamed where it's installed
/// (Claktory.app from the disk image, where releases have Factory.app)
/// still updates.
#[cfg(unix)]
fn release_app(release: &Path, installed: &Path) -> Option<std::path::PathBuf> {
    let same_name = release.join(installed.file_name()?);
    if same_name.is_dir() {
        return Some(same_name);
    }
    let id = bundle_id(installed)?;
    let apps = std::fs::read_dir(release).ok()?.filter_map(Result::ok).map(|entry| entry.path());
    apps.filter(|path| path.extension().is_some_and(|extension| extension == "app") && path.is_dir())
        .find(|app| bundle_id(app).as_deref() == Some(id.as_str()))
}

/// The app's CFBundleIdentifier.
#[cfg(unix)]
fn bundle_id(app: &Path) -> Option<String> {
    let output = std::process::Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleIdentifier", "raw", "-o", "-"])
        .arg(app.join("Contents/Info.plist"))
        .output()
        .ok()?;
    let id = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (output.status.success() && !id.is_empty()).then_some(id)
}

/// Whether this user may change what's in `folder` (/Applications isn't
/// for one who isn't an administrator).
#[cfg(unix)]
fn writable(folder: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(folder.as_os_str().as_bytes()) else { return false };
    // SAFETY: a valid C string, for the duration of the call.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}

/// In `bin` (which agents' commands can't write to while they're
/// contained): the copy of a release's backend, helpers and tools that an
/// update checks and installs from (`stage_release`).
const STAGED_RELEASE: &str = ".staged-release";

/// In `bin`: the copy of a release's app that an update checks and swaps in.
/// Apart from the rest, since the swap (`SWAP_APP`) copies it in after the
/// app quits, and removes it then.
const STAGED_APP: &str = ".staged-app";

fn staged_release_dir(home: &Home) -> std::path::PathBuf {
    home.root().join(crate::sandbox::PROGRAMS).join(STAGED_RELEASE)
}

fn staged_app_dir(home: &Home) -> std::path::PathBuf {
    home.root().join(crate::sandbox::PROGRAMS).join(STAGED_APP)
}

fn remove_staged(home: &Home) {
    let _ = std::fs::remove_dir_all(staged_release_dir(home));
    let _ = std::fs::remove_dir_all(staged_app_dir(home));
}

/// What an update installs from.
struct Staged {
    /// Laid out as the release is: `factoryd`, the helpers it has, `tools/`.
    release: std::path::PathBuf,
    /// The app, when the update swaps one.
    app: Option<std::path::PathBuf>,
}

/// Tests' stand-ins, by Claktory (its home): the team that signed the
/// backend (`Some(None)` for none) and the program that checks signatures.
#[derive(Clone, Default)]
struct ForTest {
    team: Option<Option<String>>,
    codesign: Option<std::path::PathBuf>,
}

static FOR_TEST: std::sync::Mutex<Option<std::collections::HashMap<std::path::PathBuf, ForTest>>> = std::sync::Mutex::new(None);

fn for_test(home: &Home) -> ForTest {
    crate::locking::lock(&FOR_TEST).as_ref().and_then(|all| all.get(home.root()).cloned()).unwrap_or_default()
}

#[cfg(feature = "test-hooks")]
fn set_for_test(factory: &Factory, change: impl FnOnce(&mut ForTest)) {
    let mut all = crate::locking::lock(&FOR_TEST);
    change(all.get_or_insert_with(std::collections::HashMap::new).entry(factory.home.root().to_path_buf()).or_default());
}

/// Tests: `factory`'s backend counts as signed by `team` (None: ad hoc),
/// so an update has to carry that team's signature.
#[cfg(feature = "test-hooks")]
pub fn set_own_team_for_test(factory: &Factory, team: Option<&str>) {
    set_for_test(factory, |test| test.team = Some(team.map(str::to_owned)));
}

/// Tests: `program` checks an update's signatures for `factory` (/usr/bin/true
/// passes everything, as a release its team signed would).
#[cfg(feature = "test-hooks")]
pub fn set_codesign_for_test(factory: &Factory, program: &Path) {
    set_for_test(factory, |test| test.codesign = Some(program.to_path_buf()));
}

/// What an update's code must be, when a Developer ID signed this backend.
struct Signed {
    team: String,
    /// The release's backend version, which the staged factoryd must say it is.
    backend: String,
    /// The release's version, which the staged app must be.
    version: String,
    /// The installed app's version ("v0.1.24"), which the staged app mustn't be older than.
    installed_app: Option<String>,
    /// This backend's version (`VERSION`), which the staged one must be newer than.
    running: String,
    codesign: std::path::PathBuf,
}

/// The identifier each piece of a release is signed with (`scripts/sign-release.sh`).
fn identifier(name: &str) -> &'static str {
    match name {
        "factoryd" => "dev.factory.factoryd",
        APPS_HOST => "dev.factory.claktory-apps",
        SPEECH_HOST => "dev.factory.claktory-speech",
        VIDEO_PREVIEW => "dev.factory.claktory-video-preview",
        // Mac releases carry none; one that did would fail its check, as it should.
        WSL_HELPER => "dev.factory.claktory-wsl",
        "tools/rg" => "dev.factory.rg",
        "tools/jq" => "dev.factory.jq",
        crate::browser_host::MAC_BROWSER_APP => "dev.factory.browser",
        _ => APP_IDENTIFIER,
    }
}

/// The identifier of Claktory's app, as the release build signs it.
const APP_IDENTIFIER: &str = "dev.factory.app";

/// The identifier of the supervisor's app (`scripts/lib.sh`).
pub(crate) const SUPERVISOR_IDENTIFIER: &str = "dev.factory.supervisor";

/// What `program arg` prints, trimmed, if it ends well within 5 s: a
/// program a release carries, saying what it is (`factoryd version`).
pub(crate) fn program_says(program: &Path, arg: &str) -> Option<String> {
    let mut child = std::process::Command::new(program)
        .arg(arg)
        .env("PATH", crate::programs::SYSTEM_PATH)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut said = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut said).ok()?;
    Some(said.trim().to_owned())
}

/// The app's CFBundleShortVersionString as a Claktory version ("0.1.24" is
/// "v0.1.24").
fn app_version(app: &Path) -> Option<String> {
    let output = std::process::Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
        .arg(app.join("Contents/Info.plist"))
        .output()
        .ok()?;
    let version = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (output.status.success() && !version.is_empty()).then(|| format!("v{version}"))
}

/// Why an update wasn't installed, for the Update banner.
fn refused(what: &str, why: &str) -> RequestError {
    RequestError::BadRelease(format!(
        "Claktory didn't install this update: its {what} {why}. Claktory removed it, and downloads it again when it next checks for updates."
    ))
}

/// Copies what an update puts in from `release` (its backend, helpers,
/// tools and their licenses when `backend` says the backend changes; the
/// app `app`, if one is swapped) into `bin`, where agents' commands can't
/// write while they're contained, and checks the copies there. With `expected` (a Developer ID signed this backend), each
/// program must carry its team's signature with its own identifier, and
/// the copies must say they're the versions offered, newer than what runs:
/// so neither a release an agent planted in `releases` (which its commands
/// can write to), nor an older genuine one under a newer number, goes in.
/// The update then installs only from the copies. Nothing moves when
/// anything is wrong; the copies go again.
fn stage_release(home: &Home, release: &Path, app: Option<&Path>, backend: bool, expected: Option<&Signed>) -> Result<Staged, RequestError> {
    remove_staged(home);
    let staged = stage_copies(home, release, app, backend).and_then(|staged| {
        if let Some(expected) = expected {
            check_staged(&staged, expected)?;
        }
        Ok(staged)
    });
    if staged.is_err() {
        remove_staged(home);
    }
    staged
}

fn stage_copies(home: &Home, release: &Path, app: Option<&Path>, backend: bool) -> Result<Staged, RequestError> {
    let dir = staged_release_dir(home);
    std::fs::create_dir_all(&dir)?;
    if backend {
        let programs = std::iter::once(release.join("factoryd")).chain(carried(home, release).into_iter().map(|carried| carried.new));
        for from in programs {
            let Ok(relative) = from.strip_prefix(release) else { continue };
            match copy_program(&from, &dir.join(relative)) {
                Ok(()) => {}
                // A release may lack any helper (`HELPERS`); never factoryd.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound && relative != Path::new("factoryd") => {}
                Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {
                    return Err(refused(&relative.display().to_string(), "isn't a program"));
                }
                Err(error) => return Err(error.into()),
            }
        }
        let licenses = release.join("tools/LICENSES");
        if licenses.is_dir() {
            copy_tree(&licenses, &dir.join("tools/LICENSES"))?;
        }
        #[cfg(target_os = "macos")]
        if release.join(BROWSER_APP).is_dir() {
            let copied = std::process::Command::new("/usr/bin/ditto").arg(release.join(BROWSER_APP)).arg(dir.join(BROWSER_APP)).output()?;
            if !copied.status.success() {
                let why = String::from_utf8_lossy(&copied.stderr);
                return Err(std::io::Error::other(format!("couldn't copy the release's {BROWSER_APP}: {}", why.trim())).into());
            }
        }
    }
    let app = match app {
        Some(app) => {
            let to = staged_app_dir(home).join(app.file_name().unwrap_or_default());
            std::fs::create_dir_all(staged_app_dir(home))?;
            // ditto keeps the bundle as it is: links, modes and the signature's extended attributes.
            let copied = std::process::Command::new("/usr/bin/ditto").arg(app).arg(&to).output()?;
            if !copied.status.success() {
                let why = String::from_utf8_lossy(&copied.stderr);
                return Err(std::io::Error::other(format!("couldn't copy the release's app: {}", why.trim())).into());
            }
            Some(to)
        }
        None => None,
    };
    Ok(Staged { release: dir, app })
}

/// Copies the program at `from` to a new file at `to` (mode 755). NotFound
/// only when there's nothing at `from`; InvalidInput when there's something
/// that isn't a plain file (a link to one is followed), such as a pipe,
/// whose reading would wait for ever, or a link to nothing.
fn copy_program(from: &Path, to: &Path) -> std::io::Result<()> {
    let not_a_file = || std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("{} isn't a file", from.display()));
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut open, libc::O_NONBLOCK);
    let mut source = match open.open(from) {
        Ok(source) => source,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && std::fs::symlink_metadata(from).is_ok() => return Err(not_a_file()),
        Err(error) => return Err(error),
    };
    if !source.metadata()?.is_file() {
        return Err(not_a_file());
    }
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut made = std::fs::OpenOptions::new();
    made.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut made, 0o755);
    let mut copy = made.open(to)?;
    std::io::copy(&mut source, &mut copy)?;
    copy.sync_all()
}

/// Copies the files and folders in `from` into `to` (made first); links
/// and anything else are left out.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), to.join(entry.file_name()))?;
        }
    }
    Ok(())
}

/// Each staged program, and the app, must verify with the team's Developer
/// ID signature and its own identifier (as the channel checks a download,
/// `channel::unpack`); then the staged backend must say it's the version
/// offered, newer than this one, and the app must be the release's version,
/// no older than the one installed.
/// Linux: each file staged is the one a channel gave as this release
/// (`files`, as `crate::channel::verified` recorded them), or none goes in.
#[cfg(any(test, target_os = "linux"))]
fn check_verified(staged: &Staged, files: Option<&std::collections::BTreeMap<String, String>>) -> Result<(), RequestError> {
    let damaged = |path: &str| {
        tracing::warn!(path, "an update's file isn't what Claktory downloaded: not installed");
        RequestError::BadRelease(DAMAGED.to_owned())
    };
    let Some(files) = files else { return Err(damaged("(no record of its download)")) };
    let mut staged_files = std::collections::BTreeMap::new();
    crate::channel::hash_files(&staged.release, &staged.release, &mut staged_files)?;
    for (path, hash) in &staged_files {
        if files.get(path) != Some(hash) {
            return Err(damaged(path));
        }
    }
    Ok(())
}

/// Why a release isn't installed on Linux while agents' commands are
/// contained, when one of its files isn't what Claktory downloaded.
#[cfg(any(test, target_os = "linux"))]
const DAMAGED: &str = "A file in this update was damaged, so Claktory didn't install it. Claktory downloads the update again at its next check.";

fn check_staged(staged: &Staged, expected: &Signed) -> Result<(), RequestError> {
    let mut checked: Vec<(String, std::path::PathBuf, bool)> = Vec::new();
    for name in std::iter::once("factoryd").chain(HELPERS) {
        checked.push((name.to_owned(), staged.release.join(name), false));
    }
    for name in TOOLS {
        checked.push((format!("tools/{name}"), staged.release.join("tools").join(name), false));
    }
    checked.retain(|(_, path, _)| path.is_file());
    if let Some(app) = &staged.app {
        checked.push(("app".to_owned(), app.clone(), true));
    }
    #[cfg(target_os = "macos")]
    if staged.release.join(BROWSER_APP).is_dir() {
        checked.push((BROWSER_APP.to_owned(), staged.release.join(BROWSER_APP), true));
    }
    for (name, path, deep) in &checked {
        let mut codesign = std::process::Command::new(&expected.codesign);
        codesign.args(["--verify", "--strict"]);
        if *deep {
            codesign.arg("--deep");
        }
        let verify = codesign.arg(crate::channel::identified_requirement(&expected.team, identifier(name))).arg(path).output()?;
        if !verify.status.success() {
            let why = String::from_utf8_lossy(&verify.stderr);
            tracing::warn!(program = %name, why = %why.trim(), "an update's code isn't signed as this Claktory's developer signs it");
            return Err(refused(name, "isn't signed by the developer who signed this Claktory, so it may not be Claktory's"));
        }
    }
    let backend = staged.release.join("factoryd");
    if backend.is_file() {
        let said = program_says(&backend, "version").unwrap_or_default();
        if said != expected.backend || !newer(&said, &expected.running) {
            tracing::warn!(said, offered = %expected.backend, running = %expected.running, "an update's backend isn't the newer version it was offered as");
            return Err(refused("backend", "isn't a newer Claktory"));
        }
    }
    if let Some(app) = &staged.app {
        let version = app_version(app).unwrap_or_default();
        let older = expected.installed_app.as_deref().is_some_and(|installed| newer(installed, &version));
        if version != expected.version || older {
            tracing::warn!(version, offered = %expected.version, installed = ?expected.installed_app, "an update's app isn't the version it was offered as");
            return Err(refused("app", "isn't a newer Claktory"));
        }
    }
    Ok(())
}

/// Writes an executable that has to survive a power cut: the bytes and
/// the rename reach the disk (`sync_all` is F_FULLFSYNC on macOS) before
/// it counts as written, so `bin/factoryd` is never left empty.
#[cfg(unix)]
pub fn write_executable(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o755).open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)?;
    if let Some(dir) = path.parent() {
        std::fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// On Windows, where a running program's file can't be written over but can
/// be renamed: the new one is written beside it and flushed, the one there
/// is moved aside (`<name>.replaced-<random>`), and the new one renamed into
/// its place, written through to the disk. What's moved aside is deleted
/// when nothing runs it, now or by `sweep_replaced` later.
#[cfg(windows)]
pub fn write_executable(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    let aside = crate::windows::fs::replace(&tmp, path)?;
    if let Some(aside) = aside {
        let _ = std::fs::remove_file(aside);
    }
    Ok(())
}

async fn write_durably(path: std::path::PathBuf, bytes: Vec<u8>) -> std::io::Result<()> {
    tokio::task::spawn_blocking(move || write_executable(&path, &bytes)).await.map_err(std::io::Error::other)?
}

/// Puts `bin/factoryd.previous` back as `bin/factoryd`, durably, and the
/// helpers that went with it.
fn restore_previous(home: &Home) -> std::io::Result<()> {
    let previous = std::fs::read(home.previous_backend())?;
    write_executable(&home.backend(), &previous)?;
    restore_helpers(home)
}

/// This backend's program, links resolved: macOS gives the path it was
/// started by, so `factoryd` run through the installer's link on PATH
/// (`~/.local/bin/factoryd`) would look for its helpers beside the link.
/// The path as given when it can't be resolved.
pub fn running_exe() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.canonicalize().unwrap_or(exe))
}

/// `name` (one of `HELPERS`) beside this backend's program, if it's there.
pub(crate) fn beside_backend(name: &str) -> Option<std::path::PathBuf> {
    let beside = running_exe()?.parent()?.join(crate::home::program(name));
    beside.is_file().then_some(beside)
}

/// The host that runs apps, in a release and in `<home>/bin`, beside
/// factoryd (where the backend looks for it).
pub const APPS_HOST: &str = "claktory-apps";

/// Speech recognition for voice messages, beside factoryd like the apps host.
pub const SPEECH_HOST: &str = "claktory-speech";

/// Phone-sized video previews (`previews/video.rs`), on a Mac,
/// beside factoryd like the apps host.
pub const VIDEO_PREVIEW: &str = "claktory-video-preview";

/// The WSL helper (`scripts/claktory-wsl.sh`), in Linux releases from
/// v0.1.23 on, beside factoryd like the apps host. Mac releases have none.
pub const WSL_HELPER: &str = "claktory-wsl";

/// The programs a release carries beside factoryd, which updates put in
/// `<home>/bin` and roll back with it. A release may lack any of them (one
/// from before it, or for another system): what's installed then stays as
/// it is, and nothing is said.
pub const HELPERS: [&str; 4] = [APPS_HOST, SPEECH_HOST, VIDEO_PREVIEW, WSL_HELPER];

fn helper(home: &Home, name: &str) -> std::path::PathBuf {
    home.root().join("bin").join(crate::home::program(name))
}

fn previous_helper(home: &Home, name: &str) -> std::path::PathBuf {
    home.root().join("bin").join(format!("{name}.previous"))
}

/// The programs a release carries for every agent, in its `tools/`, which
/// updates put in `<home>/tools` (first on agents' PATH, `tools_dir`) and
/// roll back with the backend, as they do the helpers.
pub const TOOLS: [&str; 2] = ["rg", "jq"];

/// `<home>/tools`: the programs Claktory gives every agent (`TOOLS`),
/// first on their PATH. Only these: the backend and its helpers stay in
/// `bin`, off it.
pub fn tools_dir(home: &Home) -> std::path::PathBuf {
    home.root().join("tools")
}

/// The PATH agents' commands run with: `<home>/tools` first, so its `rg`
/// is the one they get, then the PATH Claktory runs with. It's there even
/// before `<home>/tools` is (a test, a Claktory not installed from a
/// release, one an update is about to heal): a folder that isn't there is
/// passed over, and an agent's tools are set when its context starts.
pub fn agents_path(home: &Home) -> String {
    let tools = tools_dir(home);
    let inherited = std::env::var_os("PATH");
    let rest: Vec<std::path::PathBuf> = match &inherited {
        // An empty entry would mean the current folder.
        Some(path) => std::env::split_paths(path).filter(|dir| !dir.as_os_str().is_empty() && *dir != tools).collect(),
        // bash's own default, which setting PATH would otherwise lose.
        None => ["/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(std::path::PathBuf::from).to_vec(),
    };
    let joined = std::env::join_paths(std::iter::once(tools).chain(rest)).unwrap_or_default();
    joined.to_string_lossy().into_owned()
}

/// A program a release carries beside the backend: its name, where it is in
/// the release, where it goes, and where the one it replaced is kept for a
/// roll-back (for a tool, in `tools/.previous`, off agents' PATH).
struct Carried {
    name: &'static str,
    new: std::path::PathBuf,
    current: std::path::PathBuf,
    previous: std::path::PathBuf,
}

/// The helpers (`HELPERS`, in `bin`) and the tools (`TOOLS`, in `<home>/tools`).
fn carried(home: &Home, release: &Path) -> Vec<Carried> {
    let helpers = HELPERS.into_iter().map(|name| Carried {
        name,
        new: release.join(crate::home::program(name)),
        current: helper(home, name),
        previous: previous_helper(home, name),
    });
    // On Windows in `tools\bin`, beside the Git folders.
    let tool = |name: &str| {
        if cfg!(windows) { Path::new("bin").join(crate::home::program(name)) } else { std::path::PathBuf::from(name) }
    };
    let tools = TOOLS.into_iter().map(|name| Carried {
        name,
        new: release.join("tools").join(tool(name)),
        current: tools_dir(home).join(tool(name)),
        previous: tools_dir(home).join(".previous").join(tool(name)),
    });
    helpers.chain(tools).collect()
}

/// Puts the tools' licenses (`LICENSES`, ripgrep's among them) from a
/// release or the app beside them in `<home>/tools/LICENSES`, as they came,
/// replacing those there. Text, not programs: nothing to roll back.
pub fn put_tool_licenses(from: &Path, home: &Home) -> std::io::Result<()> {
    if !from.is_dir() {
        return Ok(());
    }
    let to = tools_dir(home).join("LICENSES");
    let staged = tools_dir(home).join(".LICENSES.new");
    let _ = std::fs::remove_dir_all(&staged);
    copy_tree(from, &staged)?;
    let _ = std::fs::remove_dir_all(&to);
    std::fs::rename(&staged, &to)
}

/// Writes an executable, making its folder first (`<home>/tools` may not be
/// there yet).
fn put_executable(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    write_executable(path, bytes)
}

/// Before an update's backend goes in: each helper and tool the release
/// carries (`claktory-apps`, `claktory-speech`, `claktory-video-preview`,
/// `claktory-wsl`; `tools/rg`, `tools/jq`) replaces the installed one, which is kept (`bin/<name>.previous`,
/// `tools/.previous/<name>`) for a roll-back. A release without one leaves
/// what's there alone, and forgets an older previous copy so a roll-back
/// doesn't put back one from before.
fn stage_helpers(home: &Home, release: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    crate::windows::tools::stage(home, release)?;
    for carried in carried(home, release) {
        stage_helper(&carried)?;
    }
    if let Err(error) = put_tool_licenses(&release.join("tools/LICENSES"), home) {
        tracing::warn!(%error, "could not put in the tools' licenses");
    }
    Ok(())
}

fn stage_helper(carried: &Carried) -> std::io::Result<()> {
    let Carried { new, current, previous, .. } = carried;
    if !new.is_file() {
        return remove(previous);
    }
    match std::fs::read(current) {
        Ok(bytes) => put_executable(previous, &bytes)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => remove(previous)?,
        Err(error) => return Err(error),
    }
    put_executable(current, &std::fs::read(new)?)
}

#[cfg(target_os = "macos")]
const BROWSER_APP: &str = crate::browser_host::MAC_BROWSER_APP;

/// Before an update's backend goes in, on a Mac: the release's Claktory
/// Browser.app replaces the one in `bin` whole, copied in beside it and
/// renamed into place, the old one moved aside until then; on any failure
/// the old one stays. None is kept for a roll-back: its daemon never runs
/// older than it has run, so a roll-back leaves the newer one, which still
/// answers the backend before it.
#[cfg(target_os = "macos")]
fn put_browser_app(home: &Home, release: &Path) -> std::io::Result<()> {
    let new = release.join(BROWSER_APP);
    if !new.is_dir() {
        return Ok(());
    }
    let bin = home.root().join("bin");
    let current = bin.join(BROWSER_APP);
    let updating = bin.join(format!("{BROWSER_APP}.updating"));
    let aside = bin.join(format!("{BROWSER_APP}.previous"));
    remove_tree(&updating)?;
    remove_tree(&aside)?;
    std::fs::create_dir_all(&bin)?;
    let copied = std::process::Command::new("/usr/bin/ditto").arg(&new).arg(&updating).status()?;
    if !copied.success() {
        let _ = remove_tree(&updating);
        return Err(std::io::Error::other(format!("couldn't copy {BROWSER_APP} ({copied})")));
    }
    let had = current.exists();
    if had {
        std::fs::rename(&current, &aside)?;
    }
    if let Err(error) = std::fs::rename(&updating, &current) {
        if had {
            let _ = std::fs::rename(&aside, &current);
        }
        let _ = remove_tree(&updating);
        return Err(error);
    }
    remove_tree(&aside)
}

#[cfg(target_os = "macos")]
fn remove_tree(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

/// Puts each previous copy back, if the update kept one; tries them all
/// before reporting the first failure.
fn restore_helpers(home: &Home) -> std::io::Result<()> {
    #[cfg(windows)]
    let mut failed = crate::windows::tools::restore(home);
    #[cfg(unix)]
    let mut failed = Ok(());
    for Carried { current, previous, .. } in carried(home, Path::new("")) {
        let restored = match std::fs::read(&previous) {
            Ok(bytes) => write_executable(&current, &bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        };
        if failed.is_ok() {
            failed = restored;
        }
    }
    failed
}

/// At start: each helper the running version's release carries that
/// `bin` lacks is copied in beside this backend, and each tool `<home>/tools`
/// lacks into it. An update is made by the backend before it, which puts in
/// only the helpers it knows: v0.1.13, which knew no speech host, updated to
/// v0.1.14 without one, and v0.1.20 knew no tools. Only when
/// this backend runs from `bin`, as installed; one already there is left
/// alone (the update put it there, with its `.previous` for a roll-back).
pub fn heal_helpers(home: &Home) {
    let bin = home.root().join("bin");
    let running = running_exe().and_then(|exe| exe.parent()?.canonicalize().ok());
    if running.is_none() || running != bin.canonicalize().ok() {
        return;
    }
    for name in heal(home, &home.releases().join(VERSION)) {
        tracing::warn!(helper = name, version = VERSION, "put in a helper the update to this version left out");
    }
    #[cfg(windows)]
    crate::windows::tools::heal_and_sweep(home, &home.releases().join(VERSION));
}

/// The helpers and tools `release` carries that aren't installed, and on a
/// Mac Claktory Browser.app, copied in; their names.
fn heal(home: &Home, release: &Path) -> Vec<&'static str> {
    let mut healed = Vec::new();
    for Carried { name, new, current, .. } in carried(home, release) {
        if !new.is_file() || current.exists() {
            continue;
        }
        match std::fs::read(&new).and_then(|bytes| put_executable(&current, &bytes)) {
            Ok(()) => healed.push(name),
            Err(error) => tracing::error!(%error, helper = name, "could not put in a helper the update left out"),
        }
    }
    #[cfg(target_os = "macos")]
    if release.join(BROWSER_APP).is_dir() && !home.root().join("bin").join(BROWSER_APP).exists() {
        match put_browser_app(home, release) {
            Ok(()) => healed.push(BROWSER_APP),
            Err(error) => tracing::error!(%error, "could not put in Claktory Browser the update left out"),
        }
    }
    // With a tool put in (jq, after an update from a backend that knew
    // only rg), its license comes too.
    let tool_healed = healed.iter().any(|name| TOOLS.contains(name));
    if (tool_healed || !tools_dir(home).join("LICENSES").exists())
        && let Err(error) = put_tool_licenses(&release.join("tools/LICENSES"), home)
    {
        tracing::warn!(%error, "could not put in the tools' licenses");
    }
    healed
}

/// For the supervisor, when the backend keeps failing to start outside an
/// update's trial (a backend a power cut left broken, say): puts the
/// previous one back, once, when there is one that differs. True if it did.
pub fn fall_back(home: &Home, how_it_ended: &str) -> bool {
    let (Ok(current), Ok(previous)) = (std::fs::read(home.backend()), std::fs::read(home.previous_backend())) else { return false };
    if previous.is_empty() || current == previous {
        return false;
    }
    if let Err(error) = restore_previous(home) {
        tracing::error!(%error, "could not go back to the previous backend");
        return false;
    }
    tracing::warn!(reason = %how_it_ended, "the backend kept stopping; went back to the previous one");
    // Which version broke, the supervisor can't tell: it isn't the backend.
    let failed = Failed { version: String::new(), back_to: String::new(), reason: how_it_ended.to_owned() };
    if let Err(error) = write_json(&home.update_failed_path(), &failed) {
        tracing::error!(%error, "could not record why it went back");
    }
    true
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn a_check_offers_a_newer_release_even_when_the_channel_failed() {
        let release = |version: &str| Release { version: version.into(), backend: version.into(), changelog: Vec::new() };
        let failed = || Some("no network".to_owned());
        let ready = answer_for("v0.1.16", &release("v0.1.17"), failed());
        assert_eq!((ready.state(), ready.version.as_str(), ready.error.as_str()), (CheckState::Ready, "v0.1.17", ""));
        let current = answer_for("v0.1.16", &release("v0.1.16"), None);
        assert_eq!((current.state(), current.version.as_str()), (CheckState::UpToDate, "v0.1.16"));
        let older = answer_for("v0.1.16", &release("v0.1.15"), failed());
        assert_eq!((older.state(), older.error.as_str()), (CheckState::Failed, "no network"));
        assert_eq!(answer_for("v0.1.16", &release(""), None).state(), CheckState::UpToDate);
        assert_eq!(answer_for("dev", &release("v0.1.3-dev.4"), None).state(), CheckState::Ready);
    }

    /// The start after an update's restart knows it followed one, so what
    /// the restart cut off says the update did; the start after that
    /// doesn't, and both keep the record.
    #[test]
    fn a_start_after_an_updates_restart_knows_it_once() {
        let dir = std::env::temp_dir().join(format!("factoryd-update-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("home");
        let home = Home::new(dir.clone());
        assert_eq!(took_restart(&home), (None, false));

        let record = Record {
            from: "v0.1.30".into(),
            to: "v0.1.31".into(),
            by: "Ana's iPhone".into(),
            by_device_id: "d1".into(),
            started_ms: 5,
            done_ms: 0,
            restarting: true,
            asker: String::new(),
            request: String::new(),
        };
        write_json(&home.update_record_path(), &record).expect("record");
        let done = Record { restarting: false, ..record };
        assert_eq!(took_restart(&home), (Some(done.clone()), true));
        assert_eq!(took_restart(&home), (Some(done), false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn bundle(at: &Path, marker: &str) {
        std::fs::create_dir_all(at.join("Contents")).expect("dir");
        let info = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>test.swap.dev</string></dict></plist>"#;
        std::fs::write(at.join("Contents/Info.plist"), info).expect("plist");
        std::fs::write(at.join("Contents/which"), marker).expect("marker");
    }

    #[test]
    fn the_app_is_swapped_with_the_old_one_moved_aside_until_the_new_one_is_in() {
        let dir = std::env::temp_dir().join(format!("factoryd-swap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (app, new) = (dir.join("Applications/Fake.app"), dir.join("release/Fake.app"));
        bundle(&app, "old");
        bundle(&new, "new");
        // `open` stands in, so nothing is launched. It's the swap's last
        // step, and what it says appears all at once (written aside, then
        // renamed), so its file there means the swap is done, whatever the
        // machine's load.
        std::fs::create_dir_all(dir.join("stub")).expect("stub");
        let opened = dir.join("opened");
        let stub = format!("#!/bin/sh\necho \"$@\" > \"{0}.part\" && mv \"{0}.part\" \"{0}\"\n", opened.display());
        std::fs::write(dir.join("stub/open"), stub).expect("open");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("stub/open"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let path = format!("{}:{}", dir.join("stub").display(), std::env::var("PATH").unwrap_or_default());
        let status = std::process::Command::new("/bin/sh").args(["-c", SWAP_APP, "sh"]).arg(&app).arg(&new).arg(dir.join("release")).env("PATH", path).status();
        assert!(status.expect("sh").success());
        // A failsafe only, so a broken swap fails rather than hangs.
        let deadline = std::time::Instant::now() + Duration::from_secs(120);
        while !opened.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(std::fs::read_to_string(&opened).expect("reopened"), format!("-g {}\n", app.display()));
        assert_eq!(std::fs::read_to_string(app.join("Contents/which")).expect("swapped"), "new");
        let left: Vec<_> =
            std::fs::read_dir(dir.join("Applications")).expect("dir").map(|entry| entry.expect("entry").file_name()).collect();
        assert_eq!(left, ["Fake.app"], "nothing left beside it");
        // The staged copy goes once it's in (as the swap ends, just after it opens the app).
        while dir.join("release").exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!dir.join("release").exists(), "the staged copy was left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn app_with_id(at: &Path, id: &str) {
        std::fs::create_dir_all(at.join("Contents")).expect("dir");
        let info = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>{id}</string></dict></plist>"#
        );
        std::fs::write(at.join("Contents/Info.plist"), info).expect("plist");
    }

    #[test]
    fn an_app_renamed_where_it_is_installed_is_updated_by_the_release_app_with_its_bundle_id() {
        let dir = std::env::temp_dir().join(format!("factoryd-release-app-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (installed, release) = (dir.join("Applications/Claktory.app"), dir.join("release"));
        app_with_id(&installed, "dev.factory.app");
        app_with_id(&release.join("Other.app"), "dev.other");
        app_with_id(&release.join("Factory.app"), "dev.factory.app");
        std::fs::create_dir_all(release.join("supervisor/Claktory Agents.app")).expect("supervisor");
        assert_eq!(release_app(&release, &installed), Some(release.join("Factory.app")));
        // The same name, as before, first.
        app_with_id(&release.join("Claktory.app"), "dev.factory.app");
        assert_eq!(release_app(&release, &installed), Some(release.join("Claktory.app")));
        // Nothing of its own in the release.
        let stranger = dir.join("Applications/Stranger.app");
        app_with_id(&stranger, "dev.stranger");
        assert_eq!(release_app(&release, &stranger), None);

        // A folder this user can't change is found out before anything moves.
        let applications = dir.join("Applications");
        assert!(writable(&applications));
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&applications, std::fs::Permissions::from_mode(0o555)).expect("chmod");
        let locked = writable(&applications);
        std::fs::set_permissions(&applications, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(!locked);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod helpers_tests {
    use super::*;

    #[test]
    fn an_organization_chooses_the_version_and_claktorys_keys_still_sign_it() {
        assert_eq!(source_of(true, false, true), v1::UpdateSource::Organization);
        assert_eq!(source_of(true, false, false), v1::UpdateSource::Channel);
        // With no channel, there's nothing for the organization to choose from.
        assert_eq!(source_of(false, true, true), v1::UpdateSource::Environment);
        assert_eq!(source_of(false, false, true), v1::UpdateSource::ThisComputer);
        // The channel an organization's choice is installed from is still
        // Claktory's, checked against its release keys.
        assert!(crate::channel::needs_release_keys("https://github.com/claktor/claktory/releases/latest/download/latest.json"));
    }

    /// A release's or home's file as this system names it: `.exe` on
    /// Windows, and the tools in `tools\bin` there.
    fn file(path: &str) -> std::path::PathBuf {
        if !cfg!(windows) {
            return path.into();
        }
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let tool = TOOLS.contains(&name);
        let mut file = Path::new(folder).to_path_buf();
        if tool {
            file.push("bin");
        }
        file.push(if tool || HELPERS.contains(&name) || name == "factoryd" { crate::home::program(name) } else { name.to_owned() });
        file
    }

    fn home(name: &str) -> (Home, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("factoryd-helpers-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home/bin")).expect("bin");
        std::fs::create_dir_all(dir.join("release")).expect("release");
        (Home::new(dir.join("home")), dir)
    }

    fn read(path: &Path) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }

    /// A Linux release from v0.1.23 on carries the WSL helper, which an
    /// update by v0.1.22, knowing none, leaves out: the next start puts it
    /// in. A Mac release has none: nothing is put in or said.
    #[test]
    fn the_wsl_helper_goes_in_where_a_release_carries_it_and_nothing_happens_where_it_doesnt() {
        let (home, dir) = home("wsl");
        std::fs::write(dir.join(file("release/factoryd")), "backend 2").expect("release backend");
        std::fs::write(dir.join(file("release/claktory-apps")), "host 2").expect("release host");
        std::fs::write(helper(&home, APPS_HOST), "host 2").expect("host");
        assert!(heal(&home, &dir.join("release")).is_empty(), "a Mac release, with no WSL helper");
        assert!(!helper(&home, WSL_HELPER).exists());
        stage_helpers(&home, &dir.join("release")).expect("staged");
        assert!(!helper(&home, WSL_HELPER).exists() && !previous_helper(&home, WSL_HELPER).exists());

        std::fs::write(dir.join(file("release/claktory-wsl")), "wsl 1").expect("release wsl");
        assert_eq!(heal(&home, &dir.join("release")), [WSL_HELPER]);
        assert_eq!(read(&helper(&home, WSL_HELPER)).as_deref(), Some("wsl 1"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(helper(&home, WSL_HELPER)).expect("meta").permissions().mode() & 0o777, 0o755);
        }

        // The next update replaces it, keeping this one for a roll-back.
        std::fs::write(home.previous_backend(), "backend 1").expect("previous");
        std::fs::write(dir.join(file("release/claktory-wsl")), "wsl 2").expect("release wsl");
        stage_helpers(&home, &dir.join("release")).expect("staged");
        assert_eq!(read(&helper(&home, WSL_HELPER)).as_deref(), Some("wsl 2"));
        assert_eq!(read(&previous_helper(&home, WSL_HELPER)).as_deref(), Some("wsl 1"));
        restore_helpers(&home).expect("restored");
        assert_eq!(read(&helper(&home, WSL_HELPER)).as_deref(), Some("wsl 1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An update made by v0.1.13's backend, which knew no speech host: the
    /// release has one, `bin` doesn't. The next start puts it in, and leaves
    /// the helpers that are there alone.
    #[test]
    fn a_helper_an_older_backends_update_left_out_goes_in_at_the_next_start() {
        let (home, dir) = home("heal");
        std::fs::write(home.backend(), "backend 2").expect("backend");
        std::fs::write(helper(&home, APPS_HOST), "host 1").expect("host");
        std::fs::write(dir.join(file("release/factoryd")), "backend 2").expect("release backend");
        std::fs::write(dir.join(file("release/claktory-apps")), "host 2").expect("release host");
        std::fs::write(dir.join(file("release/claktory-speech")), "speech 2").expect("release speech");
        assert_eq!(heal(&home, &dir.join("release")), [SPEECH_HOST]);
        assert_eq!(read(&helper(&home, SPEECH_HOST)).as_deref(), Some("speech 2"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(helper(&home, SPEECH_HOST)).expect("meta").permissions().mode() & 0o777, 0o755);
        }
        assert_eq!(read(&helper(&home, APPS_HOST)).as_deref(), Some("host 1"), "left alone");
        assert!(!previous_helper(&home, SPEECH_HOST).exists(), "nothing to roll back to");
        // Once in, the next start has nothing to do; no release, nothing either.
        assert!(heal(&home, &dir.join("release")).is_empty());
        assert!(heal(&home, &dir.join("nowhere")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Claktory Browser.app an older backend's update left out goes in at
    /// the next start; an update replaces it whole; a roll-back leaves the
    /// newer one, since its daemon never runs older than it has run.
    #[cfg(target_os = "macos")]
    #[test]
    fn an_update_replaces_claktory_browser_whole_and_a_roll_back_leaves_it() {
        let (home, dir) = home("browser-app");
        let release = dir.join("release");
        let build = |marker: &str| {
            let program = release.join(BROWSER_APP).join("Contents/MacOS");
            std::fs::create_dir_all(&program).expect("bundle");
            std::fs::write(program.join("claktory-browser"), marker).expect("program");
        };
        let installed = home.root().join("bin").join(BROWSER_APP);
        let program = || read(&installed.join("Contents/MacOS/claktory-browser"));

        build("browser 1");
        assert_eq!(heal(&home, &release), [BROWSER_APP]);
        assert_eq!(program().as_deref(), Some("browser 1"));
        assert!(heal(&home, &release).is_empty(), "once in, left alone");

        std::fs::write(installed.join("Contents/only-in-the-old-one"), "old").expect("old file");
        std::fs::write(home.backend(), "backend 2").expect("backend");
        std::fs::write(home.previous_backend(), "backend 1").expect("previous");
        build("browser 2");
        put_browser_app(&home, &release).expect("put in");
        assert_eq!(program().as_deref(), Some("browser 2"));
        assert!(!installed.join("Contents/only-in-the-old-one").exists(), "replaced whole");
        let browsers: Vec<_> = std::fs::read_dir(home.root().join("bin")).expect("bin").filter_map(Result::ok).map(|entry| entry.file_name()).filter(|name| name.to_string_lossy().starts_with(BROWSER_APP)).collect();
        assert_eq!(browsers, [std::ffi::OsString::from(BROWSER_APP)], "nothing beside it");

        roll_back(&home, "It stopped.").expect("rolled back");
        assert_eq!(read(&home.backend()).as_deref(), Some("backend 1"));
        assert_eq!(program().as_deref(), Some("browser 2"), "the newer one stays");
        put_browser_app(&home, &dir.join("nowhere")).expect("a release without one");
        assert_eq!(program().as_deref(), Some("browser 2"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_update_replaces_the_helpers_and_a_roll_back_puts_them_back_with_the_backend() {
        let (home, dir) = home("replace");
        std::fs::write(helper(&home, APPS_HOST), "host 1").expect("host");
        std::fs::write(helper(&home, SPEECH_HOST), "speech 1").expect("speech");
        std::fs::write(home.backend(), "backend 2").expect("backend");
        std::fs::write(home.previous_backend(), "backend 1").expect("previous");
        std::fs::write(dir.join(file("release/claktory-apps")), "host 2").expect("new host");
        std::fs::write(dir.join(file("release/claktory-speech")), "speech 2").expect("new speech");

        stage_helpers(&home, &dir.join("release")).expect("staged");
        assert_eq!(read(&helper(&home, APPS_HOST)).as_deref(), Some("host 2"));
        assert_eq!(read(&helper(&home, SPEECH_HOST)).as_deref(), Some("speech 2"));
        assert_eq!(read(&previous_helper(&home, APPS_HOST)).as_deref(), Some("host 1"));
        assert_eq!(read(&previous_helper(&home, SPEECH_HOST)).as_deref(), Some("speech 1"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(helper(&home, APPS_HOST)).expect("meta").permissions().mode() & 0o777, 0o755);
            assert_eq!(std::fs::metadata(helper(&home, SPEECH_HOST)).expect("meta").permissions().mode() & 0o777, 0o755);
        }

        roll_back(&home, "It stopped.").expect("rolled back");
        assert_eq!(read(&home.backend()).as_deref(), Some("backend 1"));
        assert_eq!(read(&helper(&home, APPS_HOST)).as_deref(), Some("host 1"), "the host that went with it");
        assert_eq!(read(&helper(&home, SPEECH_HOST)).as_deref(), Some("speech 1"), "the speech host that went with it");

        // The supervisor's fall-back does the same.
        std::fs::write(home.backend(), "backend 2").expect("backend");
        std::fs::write(helper(&home, APPS_HOST), "host 2").expect("host");
        std::fs::write(helper(&home, SPEECH_HOST), "speech 2").expect("speech");
        assert!(fall_back(&home, "It stopped by itself."));
        assert_eq!(read(&helper(&home, APPS_HOST)).as_deref(), Some("host 1"));
        assert_eq!(read(&helper(&home, SPEECH_HOST)).as_deref(), Some("speech 1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_first_helper_has_nothing_to_go_back_to_and_a_release_without_one_leaves_it_alone() {
        let (home, dir) = home("first");
        std::fs::write(home.previous_backend(), "backend 1").expect("previous");
        std::fs::write(dir.join(file("release/claktory-apps")), "host 1").expect("new host");
        // This release carries no claktory-speech, like ones from before it.
        stage_helpers(&home, &dir.join("release")).expect("staged");
        assert_eq!(read(&helper(&home, APPS_HOST)).as_deref(), Some("host 1"));
        assert!(!previous_helper(&home, APPS_HOST).exists());
        assert!(!helper(&home, SPEECH_HOST).exists());
        restore_previous(&home).expect("restored");
        assert_eq!(read(&helper(&home, APPS_HOST)).as_deref(), Some("host 1"), "nothing kept to put back");

        // A release without a helper: the installed one stays, and an old
        // `.previous` is forgotten so a roll-back can't bring it back.
        std::fs::write(helper(&home, SPEECH_HOST), "speech 1").expect("speech");
        std::fs::write(previous_helper(&home, APPS_HOST), "host 0").expect("stale");
        std::fs::write(previous_helper(&home, SPEECH_HOST), "speech 0").expect("stale");
        std::fs::remove_file(dir.join(file("release/claktory-apps"))).expect("removed");
        stage_helpers(&home, &dir.join("release")).expect("staged");
        assert_eq!(read(&helper(&home, APPS_HOST)).as_deref(), Some("host 1"));
        assert_eq!(read(&helper(&home, SPEECH_HOST)).as_deref(), Some("speech 1"));
        assert!(!previous_helper(&home, APPS_HOST).exists());
        assert!(!previous_helper(&home, SPEECH_HOST).exists());
        restore_previous(&home).expect("restored");
        assert_eq!(read(&helper(&home, APPS_HOST)).as_deref(), Some("host 1"));
        assert_eq!(read(&helper(&home, SPEECH_HOST)).as_deref(), Some("speech 1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ripgrep and jq, for every agent: an update puts the release's tools in
    /// `<home>/tools` (made if need be), keeping the one it replaced off the
    /// agents' PATH; a roll-back puts that back; a start after an update
    /// from a backend that knew no tools heals it in.
    #[test]
    fn an_update_puts_the_agents_tools_in_and_a_roll_back_takes_them_back() {
        let (home, dir) = home("tools");
        let rg = tools_dir(&home).join(file("rg"));
        std::fs::write(home.backend(), "backend 2").expect("backend");
        std::fs::write(home.previous_backend(), "backend 1").expect("previous");
        std::fs::create_dir_all(dir.join("release/tools/bin")).expect("release tools");
        std::fs::write(dir.join(file("release/tools/rg")), "rg 15").expect("release rg");
        std::fs::write(dir.join(file("release/tools/jq")), "jq 1.8.1").expect("release jq");
        std::fs::create_dir_all(dir.join("release/tools/LICENSES/ripgrep")).expect("licenses");
        std::fs::write(dir.join("release/tools/LICENSES/ripgrep/LICENSE-MIT"), "MIT").expect("license");
        assert_eq!(heal(&home, &dir.join("release")), ["rg", "jq"], "a start after v0.1.20's update");
        assert_eq!(read(&tools_dir(&home).join("LICENSES/ripgrep/LICENSE-MIT")).as_deref(), Some("MIT"), "its license beside it");
        assert_eq!(read(&rg).as_deref(), Some("rg 15"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&rg).expect("meta").permissions().mode() & 0o777, 0o755);
        }

        std::fs::write(dir.join(file("release/tools/rg")), "rg 16").expect("newer rg");
        std::fs::write(dir.join(file("release/tools/jq")), "jq 1.8.2").expect("newer jq");
        stage_helpers(&home, &dir.join("release")).expect("staged");
        assert_eq!(read(&rg).as_deref(), Some("rg 16"));
        // On Windows the tools are in `tools\bin`, beside the Git folders.
        let on_path = if cfg!(windows) { tools_dir(&home).join("bin") } else { tools_dir(&home) };
        let kept: Vec<String> =
            std::fs::read_dir(on_path).expect("tools").filter_map(|entry| entry.ok()?.file_name().into_string().ok()).collect();
        let mut programs: Vec<&String> = kept.iter().filter(|name| !name.starts_with('.') && *name != "LICENSES").collect();
        programs.sort();
        let names: Vec<String> = ["jq", "rg"].map(crate::home::program).to_vec();
        assert_eq!(programs, names.iter().collect::<Vec<_>>(), "only the tools are on the PATH: {kept:?}");
        roll_back(&home, "It stopped.").expect("rolled back");
        assert_eq!(read(&rg).as_deref(), Some("rg 15"), "the rg that went with the backend");
        assert_eq!(read(&tools_dir(&home).join(file("jq"))).as_deref(), Some("jq 1.8.1"), "and its jq");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// jq after rg: a release without tools/jq (v0.1.21, or
    /// an older one) is passed over, nothing failing; one with it, started
    /// after an update by a backend that knew only rg, heals jq in with its
    /// license beside ripgrep's.
    #[test]
    fn a_tool_a_release_lacks_is_passed_over_and_a_new_one_comes_with_its_license() {
        let (home, dir) = home("jq");
        let release = dir.join("release");
        std::fs::create_dir_all(release.join("tools/LICENSES/ripgrep")).expect("release tools");
        std::fs::create_dir_all(release.join("tools/bin")).expect("release tools");
        std::fs::write(release.join(file("tools/rg")), "rg 15").expect("release rg");
        std::fs::write(release.join("tools/LICENSES/ripgrep/UNLICENSE"), "ripgrep's").expect("license");
        assert_eq!(heal(&home, &release), ["rg"], "no jq in v0.1.21: passed over");
        stage_helpers(&home, &release).expect("an update without jq stages");
        assert!(!tools_dir(&home).join(file("jq")).exists());

        std::fs::create_dir_all(release.join("tools/LICENSES/jq")).expect("jq licenses");
        std::fs::write(release.join(file("tools/jq")), "jq 1.8.2").expect("release jq");
        std::fs::write(release.join("tools/LICENSES/jq/COPYING"), "jq's").expect("license");
        assert_eq!(heal(&home, &release), ["jq"]);
        assert_eq!(read(&tools_dir(&home).join(file("jq"))).as_deref(), Some("jq 1.8.2"));
        assert_eq!(read(&tools_dir(&home).join("LICENSES/jq/COPYING")).as_deref(), Some("jq's"), "its license");
        assert_eq!(read(&tools_dir(&home).join("LICENSES/ripgrep/UNLICENSE")).as_deref(), Some("ripgrep's"), "ripgrep's kept");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Linux, while agents' commands are contained: a release goes in only
    /// as a channel gave it, each file as recorded then, its copies checked.
    #[test]
    fn only_the_files_a_channel_gave_go_in() {
        let (home, dir) = home("verified");
        let release = home.releases().join("v99.0.0");
        std::fs::create_dir_all(release.join("tools")).expect("release");
        std::fs::write(release.join("factoryd"), "backend 2").expect("release backend");
        std::fs::write(release.join("tools/rg"), "rg 2").expect("release rg");
        let staged = stage_release(&home, &release, None, true, None).expect("staged");
        assert!(check_verified(&staged, None).is_err(), "never recorded: none goes in");
        crate::channel::record_verified_for_test(&home, "v99.0.0", &release);
        let files = crate::channel::verified(&home, "v99.0.0");
        check_verified(&staged, files.as_ref()).expect("as the channel gave it");
        std::fs::write(staged.release.join("factoryd"), "planted").expect("a swapped copy");
        match check_verified(&staged, files.as_ref()) {
            Err(RequestError::BadRelease(why)) => assert_eq!(why, DAMAGED),
            other => panic!("a changed copy went in: {:?}", other.map(|()| "staged")),
        }
        assert!(crate::channel::verified(&home, "v98.0.0").is_none(), "another version");
        crate::channel::forget_verified(&home);
        if cfg!(target_os = "linux") {
            assert!(crate::channel::verified(&home, "v99.0.0").is_none(), "forgotten as containment turns on");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An update installs from copies in `bin`, laid out as
    /// the release is, so what goes in is what was checked, whatever the
    /// release folder becomes meanwhile.
    #[test]
    fn an_update_installs_from_its_checked_copies() {
        let (home, dir) = home("staged");
        let release = dir.join("release");
        std::fs::write(release.join("factoryd"), "backend 2").expect("release backend");
        std::fs::write(release.join(APPS_HOST), "host 2").expect("release host");
        std::fs::create_dir_all(release.join("tools/LICENSES/ripgrep")).expect("licenses");
        std::fs::write(release.join("tools/rg"), "rg 2").expect("release rg");
        std::fs::write(release.join("tools/LICENSES/ripgrep/UNLICENSE"), "ripgrep's").expect("license");
        let staged = stage_release(&home, &release, None, true, None).expect("staged");
        assert_eq!(staged.release, home.root().join("bin/.staged-release"));
        assert!(staged.app.is_none());
        // What an agent changes in the release now changes nothing.
        std::fs::write(release.join(APPS_HOST), "planted").expect("planted");
        std::fs::write(release.join("tools/rg"), "planted").expect("planted");
        assert_eq!(read(&staged.release.join("factoryd")).as_deref(), Some("backend 2"));
        assert!(!staged.release.join(SPEECH_HOST).exists(), "a helper the release lacks is passed over");
        stage_helpers(&home, &staged.release).expect("helpers in");
        assert_eq!(read(&helper(&home, APPS_HOST)).as_deref(), Some("host 2"));
        assert_eq!(read(&tools_dir(&home).join("rg")).as_deref(), Some("rg 2"));
        assert_eq!(read(&tools_dir(&home).join("LICENSES/ripgrep/UNLICENSE")).as_deref(), Some("ripgrep's"));

        // An app-only update copies no backend, and the last copies go.
        let staged = stage_release(&home, &release, None, false, None).expect("staged");
        assert!(!staged.release.join("factoryd").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A helper that's there but isn't a program (a pipe, whose reading
    /// would wait for ever; a link to nothing) fails the update, rather than
    /// leaving the old helper beside the new backend. No factoryd fails it too.
    #[cfg(unix)]
    #[test]
    fn a_helper_that_isnt_a_file_fails_the_update() {
        let (home, dir) = home("not-a-file");
        let release = dir.join("release");
        std::fs::write(release.join("factoryd"), "backend 2").expect("release backend");
        let fifo = std::ffi::CString::new(release.join(SPEECH_HOST).as_os_str().as_encoded_bytes()).expect("path");
        // SAFETY: a valid C string, for the duration of the call.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o644) }, 0, "a pipe");
        match stage_release(&home, &release, None, true, None) {
            Err(RequestError::BadRelease(why)) => assert!(why.contains("its claktory-speech isn't a program"), "{why}"),
            Err(other) => panic!("another error: {other}"),
            Ok(_) => panic!("staged"),
        }
        std::fs::remove_file(release.join(SPEECH_HOST)).expect("unpipe");
        std::os::unix::fs::symlink(dir.join("nowhere"), release.join(VIDEO_PREVIEW)).expect("a link to nothing");
        assert!(matches!(stage_release(&home, &release, None, true, None), Err(RequestError::BadRelease(_))));
        assert!(!staged_release_dir(&home).exists(), "its copies went");
        std::fs::remove_file(release.join(VIDEO_PREVIEW)).expect("unlink");
        std::fs::remove_file(release.join("factoryd")).expect("no backend");
        assert!(stage_release(&home, &release, None, true, None).is_err(), "a release without factoryd");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn expected(codesign: &Path, backend: &str) -> Signed {
        Signed {
            team: "AB12CD34EF".into(),
            backend: backend.into(),
            version: backend.into(),
            installed_app: None,
            running: "v0.2.0".into(),
            codesign: codesign.to_path_buf(),
        }
    }

    /// With a team, code that isn't its Developer ID's (this test's
    /// program, signed ad hoc by the linker) is turned away, and its
    /// copies go.
    #[cfg(target_os = "macos")]
    #[test]
    fn code_another_team_signed_isnt_staged() {
        let (home, dir) = home("unsigned");
        let release = dir.join("release");
        std::fs::copy(std::env::current_exe().expect("this test"), release.join("factoryd")).expect("an ad hoc program");
        match stage_release(&home, &release, None, true, Some(&expected(Path::new("/usr/bin/codesign"), "v99.0.0"))) {
            Err(RequestError::BadRelease(why)) => assert!(why.contains("its factoryd isn't signed"), "{why}"),
            Err(other) => panic!("another error: {other}"),
            Ok(_) => panic!("staged"),
        }
        assert!(!staged_release_dir(&home).exists() && !staged_app_dir(&home).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each piece is checked against its own identifier, so the
    /// team's other programs can't stand in for it; and the staged backend
    /// must say it's the version offered, newer than this one, so an older
    /// genuine backend under a newer number is turned away.
    #[cfg(unix)]
    #[test]
    fn each_piece_is_checked_as_itself_and_the_backend_must_be_the_newer_version_offered() {
        let (home, dir) = home("identified");
        let release = dir.join("release");
        let said = dir.join("codesign-calls");
        let codesign = dir.join("codesign");
        std::fs::write(&codesign, format!("#!/bin/sh\necho \"$*\" >> '{}'\n", said.display())).expect("codesign");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&codesign, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        // A backend that says it's v0.1.9, a genuine older one.
        std::fs::write(release.join("factoryd"), "#!/bin/sh\n[ \"$1\" = version ] && echo v0.1.9\n").expect("backend");
        std::fs::write(release.join(APPS_HOST), "host").expect("host");
        std::fs::create_dir_all(release.join("tools")).expect("tools");
        std::fs::write(release.join("tools/jq"), "jq").expect("jq");
        for offered in ["v99.0.0", "v0.1.9"] {
            match stage_release(&home, &release, None, true, Some(&expected(&codesign, offered))) {
                Err(RequestError::BadRelease(why)) => assert!(why.contains("its backend isn't a newer Claktory"), "{offered}: {why}"),
                Err(other) => panic!("another error: {other}"),
                Ok(_) => panic!("an older backend offered as {offered} was staged"),
            }
            assert!(!staged_release_dir(&home).exists());
        }
        let calls = std::fs::read_to_string(&said).expect("codesign ran");
        for (piece, identifier) in
            [("factoryd", "dev.factory.factoryd"), (APPS_HOST, "dev.factory.claktory-apps"), ("tools/jq", "dev.factory.jq")]
        {
            let wanted = crate::channel::identified_requirement("AB12CD34EF", identifier);
            assert!(
                calls.lines().any(|call| call.contains(&wanted) && call.ends_with(&format!("/{piece}"))),
                "{piece} wasn't checked as {identifier}: {calls}"
            );
        }
        // The same backend saying it's the version offered, newer than this one, goes in.
        std::fs::write(release.join("factoryd"), "#!/bin/sh\n[ \"$1\" = version ] && echo v99.0.0\n").expect("backend");
        std::fs::set_permissions(release.join("factoryd"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        stage_release(&home, &release, None, true, Some(&expected(&codesign, "v99.0.0"))).expect("staged");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The app must be the release's version and no older than the one
    /// installed, read from its own (sealed) Info.plist.
    #[test]
    fn the_app_must_be_the_version_offered_and_no_older_than_the_installed_one() {
        let (home, dir) = home("app-version");
        let codesign = Path::new("/usr/bin/true");
        let app = |version: &str| {
            let app = dir.join("release").join(format!("Factory-{version}.app"));
            std::fs::create_dir_all(app.join("Contents")).expect("app");
            let plist = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>"#
            );
            std::fs::write(app.join("Contents/Info.plist"), plist).expect("plist");
            app
        };
        let old = app("0.1.9");
        let release = dir.join("release");
        let refused = stage_release(&home, &release, Some(&old), false, Some(&expected(codesign, "v99.0.0")));
        assert!(matches!(&refused, Err(RequestError::BadRelease(why)) if why.contains("its app isn't a newer Claktory")), "offered as v99.0.0");
        assert!(!staged_app_dir(&home).exists(), "its copy went");
        let mut older = expected(codesign, "v0.1.9");
        older.installed_app = Some("v0.1.24".into());
        assert!(matches!(stage_release(&home, &release, Some(&old), false, Some(&older)), Err(RequestError::BadRelease(_))), "older than installed");
        let new = app("0.1.25");
        let mut newer = expected(codesign, "v0.1.25");
        newer.installed_app = Some("v0.1.24".into());
        let staged = stage_release(&home, &release, Some(&new), false, Some(&newer)).expect("staged");
        assert_eq!(app_version(staged.app.as_deref().expect("the app")).as_deref(), Some("v0.1.25"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
