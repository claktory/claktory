//! Agents on another computer: the computers this
//! Claktory's agents can be placed on, each running a worker
//! (`factoryd worker`) that dials this Claktory on its own ALPN,
//! `claktory-worker/1`, never a device's.
//!
//! - **Adding one** (AddComputer, the person's alone) makes a join code: a
//!   256-bit token for that one computer, good once for 10 minutes, kept in
//!   memory only, never at rest, so after a restart it's gone and the
//!   computer shows that its join expired. The worker reads the code on its
//!   stdin, never its command line, makes its own key there, and presents
//!   the token with that key: the key is pinned, and the token spent.
//! - **Who gets in.** On the worker ALPN, pinned workers' keys, removed
//!   ones (to be told so), and, only while a join code is live, any key
//!   that comes to present it. A pinned worker's key is never let in on a
//!   device's ALPN. A wrong or spent code tried while one is live is
//!   refused, and the person gets one alert naming the computer: someone
//!   else may have the code.
//! - **What's kept** (factory.db, `SCHEMA`): each computer's name, its
//!   pinned key and role, what it reported (display only), and where its
//!   agents' folders are; never anything of its join code.
//! - **Removing one** forgets its key at once (a removed key is refused
//!   for good) and brings its agents home; its files there stay there.

pub(crate) mod calls;
pub(crate) mod cards;
pub(crate) mod checkouts;
mod checks;
pub mod deploy;
pub(crate) mod egress;
pub(crate) mod files;
pub(crate) mod held;
mod hostkeys;
pub mod host;
pub(crate) mod moves;
pub(crate) mod names;
mod owned;
pub(crate) mod ops;
pub(crate) mod org_create;
pub mod org_run;
pub(crate) mod repos;
pub(crate) mod requests;
pub(crate) mod resources;
pub(crate) mod route;
#[cfg(feature = "test-hooks")]
pub use resources::set_sample_for_test;
mod runs;
pub(crate) mod ssh;
mod update;
pub mod wire;
pub mod worker;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use factory_protocol::v1;
use iroh::endpoint::Connection;
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::factory::{Factory, RequestError};
use crate::locking::lock;
use crate::transcript::now_ms;

pub use ssh::expire_join_for_test;
pub use wire::ALPN;

pub(crate) const SCHEMA: &str = "
-- Agents on another computer: the computers this Claktory's agents can be
-- placed on, and which agent is placed where.
CREATE TABLE computers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    -- The worker's key there (its iroh endpoint id), pinned when it joined;
    -- '' until then.
    key TEXT NOT NULL DEFAULT '',
    -- What it joined as, pinned with its key.
    role TEXT NOT NULL DEFAULT '',
    -- The ssh target the person gave (user@host), if any.
    ssh TEXT NOT NULL DEFAULT '',
    -- As it reported them, for display only.
    os TEXT NOT NULL DEFAULT '',
    host_name TEXT NOT NULL DEFAULT '',
    -- Where its worker keeps its agents' folders there.
    root TEXT NOT NULL DEFAULT '',
    added INTEGER NOT NULL,
    last_seen INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE placements (
    agent TEXT PRIMARY KEY,
    computer TEXT NOT NULL
);
-- Background tasks that run on a computer, not here: their pid and log
-- are that computer's, so nothing here stops or watches them; its worker
-- does, and reports their end.
CREATE TABLE remote_tasks (
    agent TEXT NOT NULL,
    task TEXT NOT NULL,
    computer TEXT NOT NULL,
    PRIMARY KEY (agent, task)
);
-- Workers' keys of computers that were removed: refused for good.
CREATE TABLE removed_workers (
    key TEXT PRIMARY KEY,
    removed INTEGER NOT NULL
);
";

/// How long a join code works.
pub(crate) const JOIN_FOR: Duration = Duration::from_secs(10 * 60);
/// How long a worker may take to say hello.
const HELLO: Duration = Duration::from_secs(20);
/// How often a connected worker says how it is.
pub(crate) const STATUS_EVERY: Duration = Duration::from_secs(60);
/// At most this long, a computer's name, and what it reports of itself.
const NAME_MOST: usize = 60;

/// The computers, as kept and as they are now.
#[derive(Default)]
pub(crate) struct Computers {
    state: Mutex<State>,
    /// Join lines waiting to be run over ssh.
    ssh: ssh::Offers,
    /// Woken whenever a computer's worker is connected again (`came_back`).
    back: Arc<tokio::sync::Notify>,
    /// Tests: how long a held tool call waits, in ms, in place of
    /// `held::HOLD` (0).
    hold_ms: std::sync::atomic::AtomicU64,
    /// What each host runs, as it last said (`deploy::list_all`).
    pub(crate) known: deploy::Known,
}

#[derive(Default)]
struct State {
    /// What factory.db keeps, read once.
    rows: Option<Vec<Row>>,
    /// Which computer each placed agent is on, read with `rows`.
    placements: HashMap<String, String>,
    /// The join codes waiting, by computer.
    joins: HashMap<String, Waiting>,
    /// The workers connected now, by computer.
    live: HashMap<String, Live>,
    /// The computers a wrong or spent code was tried for: told once.
    told: HashSet<String>,
    /// The computers whose key connected from two places at once: told
    /// once.
    twice: HashSet<String>,
    /// Agents moving between computers, and those whose move failed.
    moving: HashMap<String, v1::Placement>,
    /// Why a computer's last update didn't take, as its worker said, until
    /// it's connected on this version.
    update_failed: HashMap<String, String>,
    /// What each computer's worker said of itself when it last connected
    /// since Claktory started.
    said: HashMap<String, Said>,
    /// The computers updating themselves now: the version, and since when.
    /// Kept through the moment they're offline starting again on it.
    updating: HashMap<String, (String, i64)>,
    /// The computers connected when Claktory last stopped, on this version
    /// or not updating themselves: since when they're awaited again.
    returning: HashMap<String, i64>,
    /// Tasks' ends workers reported before home heard the tasks start
    /// (`hold_early`).
    early: Vec<Early>,
}

/// A task's end a worker reported before home heard it start.
struct Early {
    computer: String,
    agent: String,
    finished: wire::Finished,
    at: i64,
}

/// How long a task's end reported early waits for its start, and how many
/// wait for each computer at most.
const EARLY_KEPT_MS: i64 = 60_000;
const EARLY_MOST: usize = 32;

/// What a worker says of itself in its hello.
struct Said {
    version: String,
    updates: bool,
    files: u32,
    git: u32,
}

/// How long a computer shows it's updating, at most: one that doesn't
/// come back by then is just offline.
const UPDATING_SHOWN_MS: i64 = 10 * 60 * 1000;

/// What each computer's worker said of itself when it last connected, kept
/// so a computer connected when Claktory stopped shows what it's doing as
/// Claktory starts again (`after_start`).
pub(crate) const SAID: &str = "
-- Whether its worker updates itself, and its version, as it last said.
ALTER TABLE computers ADD COLUMN updates INTEGER NOT NULL DEFAULT 0;
ALTER TABLE computers ADD COLUMN version TEXT NOT NULL DEFAULT '';
";

/// A computer seen this recently when Claktory starts was connected when
/// it stopped: a connected one is seen at each status, every
/// `STATUS_EVERY`.
const CONNECTED_AT_STOP_MS: i64 = 3 * 60 * 1000;
/// How long a computer connected when Claktory stopped shows Connected
/// while its worker connects again, before it's offline.
const RETURNING_MS: i64 = 60 * 1000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Row {
    id: String,
    name: String,
    key: String,
    role: String,
    ssh: String,
    os: String,
    host_name: String,
    root: String,
    added: i64,
    last_seen: i64,
    heavy_slots: u32,
    /// Whether its worker updates itself, as it last said.
    updates: bool,
    /// Its worker's version, as it last said.
    version: String,
}

struct Waiting {
    token: [u8; 32],
    expires: i64,
}

struct Live {
    connection: Connection,
    disk_free: u64,
    /// Its version's problem, if any.
    problem: v1::ComputerProblem,
    /// Whether it can contain its agents' commands, as it last said.
    containing: wire::Containing,
    /// A host's runtime and disk mode, as it said in its hello.
    runtime: String,
}

impl Live {
    /// Its problem now, with home containing agents' commands (`contain`)
    /// or not: one that can't contain them can't run them then.
    fn problem(&self, contain: bool) -> v1::ComputerProblem {
        match self.problem {
            v1::ComputerProblem::None if contain && !self.containing.able => v1::ComputerProblem::NoContainment,
            problem => problem,
        }
    }
}

impl Row {
    /// What it was added as: a row from before roles were is a worker's.
    fn role(&self) -> &str {
        if self.role.is_empty() { wire::ROLE_WORKER } else { &self.role }
    }

    fn is_host(&self) -> bool {
        self.role() == wire::ROLE_HOST
    }
}

/// The role a computer is added as, from AddComputer: a worker unless it
/// says host.
fn role_named(role: v1::ComputerRole) -> &'static str {
    match role {
        v1::ComputerRole::Host => wire::ROLE_HOST,
        v1::ComputerRole::Worker | v1::ComputerRole::Unspecified => wire::ROLE_WORKER,
    }
}

/// What a join code holds: where home is, which computer joins, and the
/// token that lets it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Code {
    /// Home's endpoint id.
    pub e: String,
    /// The computer.
    pub c: String,
    /// The token, base64url.
    pub t: String,
    /// Home's relays.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub r: Vec<String>,
    /// Home's direct addresses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub a: Vec<String>,
    /// What it joins as, when it's a host, so the installer starts it so:
    /// home goes by the computer's own role, never this.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub o: String,
}

const CODE_PREFIX: &str = "claktory-worker:";

impl Code {
    pub(crate) fn encode(&self) -> String {
        format!("{CODE_PREFIX}{}", B64.encode(serde_json::to_vec(self).expect("a code serializes")))
    }

    pub(crate) fn decode(text: &str) -> Option<Code> {
        let body = text.trim().strip_prefix(CODE_PREFIX)?;
        serde_json::from_slice(&B64.decode(body).ok()?).ok()
    }
}

/// The line the person runs on the computer: the installer, with the code
/// on its stdin (a here-document), never in its arguments.
fn join_command(code: &str) -> String {
    let version = crate::update::VERSION;
    format!("bash -c \"$(curl -fsSL https://claktory.com/install.sh)\" -- --worker {version} <<'CLAKTORY'\n{code}\nCLAKTORY")
}

/// What a worker hears when its join code was spent, ran out or is wrong.
pub(crate) const CODE_DOESNT_WORK: &str = "That join code doesn't work: it was used already, or it ran out. In Claktory, open the computer and choose Show the command… for a new one.";

/// What a worker hears when its computer's key is connected from
/// somewhere else already.
const IN_USE: &str = "This computer's Claktory key is connected from somewhere else already, so Claktory turned this one away. Remove the computer in Claktory and add it again.";

/// What a computer reports of itself, made safe to show: no control,
/// format or bidi characters, at most `NAME_MOST` characters.
pub(crate) fn reported(text: &str) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control() && !shown_badly(*c)).collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    clean.chars().take(NAME_MOST).collect()
}

/// A format or bidi character, which changes how text around it shows.
pub(crate) fn shown_badly(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

/// An ssh target as the person may give it: `[user@]host[:port]`, nothing
/// a shell or ssh would read as an option.
fn ssh_target(target: &str) -> Option<String> {
    let target = target.trim();
    if target.is_empty() {
        return Some(String::new());
    }
    let (user, rest) = match target.split_once('@') {
        Some((user, rest)) => (Some(user), rest),
        None => (None, target),
    };
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (rest, None),
    };
    let word = |text: &str| {
        !text.is_empty() && !text.starts_with('-') && text.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    };
    let fits = user.is_none_or(word) && word(host) && port.is_none_or(|port| port.parse::<u16>().is_ok_and(|port| port > 0));
    fits.then(|| target.to_owned())
}

impl Computers {
    fn with<T>(&self, factory: &Factory, f: impl FnOnce(&mut State, &mut Vec<Row>) -> T) -> T {
        let mut state = lock(&self.state);
        if state.rows.is_none() {
            let (rows, placements) = load(factory).unwrap_or_else(|error| {
                tracing::error!(%error, "could not read the computers");
                Default::default()
            });
            state.rows = Some(rows);
            state.placements = placements;
        }
        let mut rows = state.rows.take().expect("loaded above");
        let out = f(&mut state, &mut rows);
        state.rows = Some(rows);
        out
    }

    /// The computers for the Workspace.
    pub(crate) fn view(&self, factory: &Factory) -> Vec<v1::Computer> {
        let now = now_ms();
        let contain = crate::sandbox::on(factory);
        self.with(factory, |state, rows| {
            rows.iter()
                .map(|row| {
                    let waiting = state.joins.get(&row.id).filter(|join| join.expires > now);
                    let live = state.live.get(&row.id);
                    let said = state.said.get(&row.id);
                    let (machine, sampled_ms) = if live.is_some() { resources::last(factory, &row.id) } else { (None, 0) };
                    let (ssh_joining, ssh_error) = if row.key.is_empty() { ssh::shown(factory, &row.id) } else { (false, String::new()) };
                    let role = if row.is_host() { v1::ComputerRole::Host } else { v1::ComputerRole::Worker };
                    let (computer_state, problem) = match (row.key.is_empty(), waiting, live) {
                        (true, Some(_), _) => (v1::ComputerState::Joining, v1::ComputerProblem::None),
                        (true, None, _) => (v1::ComputerState::Joining, v1::ComputerProblem::JoinExpired),
                        (false, _, Some(live)) => (v1::ComputerState::Connected, live.problem(contain && !row.is_host())),
                        (false, _, None) if returning(state, &row.id, now) => (v1::ComputerState::Connected, v1::ComputerProblem::None),
                        (false, _, None) => (v1::ComputerState::Offline, v1::ComputerProblem::Unreachable),
                    };
                    v1::Computer {
                        id: row.id.clone(),
                        name: row.name.clone(),
                        os: row.os.clone(),
                        state: computer_state.into(),
                        last_seen_ms: if live.is_some() || returning(state, &row.id, now) { now } else { row.last_seen },
                        disk_free_bytes: live.map_or(0, |live| live.disk_free),
                        join_expires_ms: waiting.map_or(0, |join| join.expires),
                        problem: problem.into(),
                        host_name: row.host_name.clone(),
                        ssh: row.ssh.clone(),
                        machine,
                        sampled_ms,
                        ssh_joining,
                        ssh_error,
                        updating_to: state
                            .updating
                            .get(&row.id)
                            .filter(|(_, since)| now - since < UPDATING_SHOWN_MS)
                            .map(|(version, _)| version.clone())
                            .unwrap_or_default(),
                        update_failed: state.update_failed.get(&row.id).cloned().unwrap_or_default(),
                        update_command: live
                            .filter(|live| {
                                live.problem == v1::ComputerProblem::OlderVersion
                                    && (!said.is_some_and(|said| said.updates) || state.update_failed.contains_key(&row.id))
                            })
                            .map(|_| update_command())
                            .unwrap_or_default(),
                        version: said.map(|said| said.version.clone()).unwrap_or_default(),
                        updates_itself: said.is_some_and(|said| said.updates),
                        role: role.into(),
                        runtime: live.filter(|_| row.is_host()).map(|live| live.runtime.clone()).unwrap_or_default(),
                        claktories: if row.is_host() { deploy::shown(factory, &row.id) } else { Vec::new() },
                        heavy_slots: row.heavy_slots,
                    }
                })
                .collect()
        })
    }

    /// Whether `key` may come onto the worker ALPN, to say hello: a pinned
    /// or removed worker's (told it's removed), or any while a join code
    /// is live, to present it. Strangers get no further the rest of the
    /// time.
    pub(crate) fn admits(&self, factory: &Factory, key: &str) -> bool {
        let now = now_ms();
        let known =
            self.with(factory, |state, rows| rows.iter().any(|row| row.key == key) || state.joins.values().any(|join| join.expires > now));
        known || was_removed(factory, key) || named_waiting(factory, key)
    }

    /// Whether the tunnel should run for them: while there's any computer.
    pub(crate) fn wants_tunnel(&self, factory: &Factory) -> bool {
        self.with(factory, |_, rows| !rows.is_empty())
    }

    /// The keys (hex) of the hosts this Claktory holds.
    pub(crate) fn host_keys(&self, factory: &Factory) -> Vec<String> {
        self.with(factory, |_, rows| {
            rows.iter().filter(|row| row.role() == wire::ROLE_HOST && !row.key.is_empty()).map(|row| row.key.clone()).collect()
        })
    }

    /// Whether `key` is a pinned worker's: never let in as a device.
    pub(crate) fn is_worker(&self, factory: &Factory, key: &str) -> bool {
        self.with(factory, |_, rows| rows.iter().any(|row| row.key == key))
    }

    /// The computer each agent is placed on, for the Workspace.
    pub(crate) fn placements(&self, factory: &Factory) -> HashMap<String, String> {
        self.with(factory, |state, _| state.placements.clone())
    }

    pub(crate) fn routing_roots(&self, factory: &Factory) -> Vec<(String, PathBuf)> {
        self.with(factory, |_, rows| {
            rows.iter()
                .filter(|row| !row.key.is_empty())
                .filter_map(|row| usable_root(&row.root).map(|root| (row.id.clone(), root)))
                .collect()
        })
    }

    /// The file operations `computer`'s worker takes (`ops::FILES`), as it
    /// said when it last connected; 0 until then.
    pub(crate) fn files_there(&self, factory: &Factory, computer: &str) -> u32 {
        self.with(factory, |state, _| state.said.get(computer).map_or(0, |said| said.files))
    }

    /// Keeps a task's end that `computer`'s worker reported before home heard
    /// the task start, and None; else gives it back. The start comes on its
    /// call's stream and the end on a stream of its own, each handled as it
    /// comes, so a task that ends at once can be told first. Checked and
    /// kept in one hold of the computers' lock, which `take_early` takes
    /// after the start is recorded, so an end is never kept after its
    /// start looked for it.
    pub(crate) fn hold_early(&self, factory: &Factory, computer: &str, agent: &str, finished: wire::Finished) -> Option<wire::Finished> {
        let now = now_ms();
        self.with(factory, |state, _| {
            let started = factory.store.tasks(Some(agent), 0).map_or(true, |rows| rows.iter().any(|row| row.task == finished.id));
            if started {
                return Some(finished);
            }
            state.early.retain(|early| now - early.at < EARLY_KEPT_MS);
            if state.early.iter().filter(|early| early.computer == computer).count() >= EARLY_MOST
                && let Some(oldest) = state.early.iter().position(|early| early.computer == computer)
            {
                state.early.remove(oldest);
            }
            state.early.push(Early { computer: computer.to_owned(), agent: agent.to_owned(), finished, at: now });
            None
        })
    }

    /// The end of `agent`'s task `task` on `computer`, if it came before
    /// its start was recorded (`hold_early`).
    pub(crate) fn take_early(&self, factory: &Factory, computer: &str, agent: &str, task: &str) -> Option<wire::Finished> {
        let now = now_ms();
        self.with(factory, |state, _| {
            state.early.retain(|early| now - early.at < EARLY_KEPT_MS);
            let found =
                state.early.iter().position(|early| early.computer == computer && early.agent == agent && early.finished.id == task)?;
            Some(state.early.remove(found).finished)
        })
    }

    /// What `computer`'s worker does with branches besides main
    /// (`repos::BRANCHES`), as it said when it last connected; 0 until then.
    pub(crate) fn git_there(&self, factory: &Factory, computer: &str) -> u32 {
        self.with(factory, |state, _| state.said.get(computer).map_or(0, |said| said.git))
    }

    /// What `id` was added as; None when there's no such computer.
    pub(crate) fn role(&self, factory: &Factory, id: &str) -> Option<v1::ComputerRole> {
        self.with(factory, |_, rows| {
            let row = rows.iter().find(|row| row.id == id)?;
            Some(if row.is_host() { v1::ComputerRole::Host } else { v1::ComputerRole::Worker })
        })
    }

    /// The computer `id`, as agents placed there see it.
    pub(crate) fn computer(&self, factory: &Factory, id: &str) -> Option<There> {
        self.with(factory, |_, rows| {
            let row = rows.iter().find(|row| row.id == id && !row.key.is_empty())?;
            Some(There { computer: row.id.clone(), name: row.name.clone(), os: row.os.clone(), root: PathBuf::from(&row.root) })
        })
    }

    /// The agents moving now, and those whose move failed, for the
    /// Workspace.
    pub(crate) fn moving(&self, factory: &Factory) -> HashMap<String, v1::Placement> {
        self.with(factory, |state, _| state.moving.clone())
    }

    fn set_moving(&self, factory: &Factory, agent: &str, placement: Option<v1::Placement>) {
        self.with(factory, |state, _| match placement {
            Some(placement) => state.moving.insert(agent.to_owned(), placement),
            None => state.moving.remove(agent),
        });
    }

    fn place(&self, factory: &Factory, agent: &str, computer: Option<&str>) {
        self.with(factory, |state, _| match computer {
            Some(computer) => state.placements.insert(agent.to_owned(), computer.to_owned()),
            None => state.placements.remove(agent),
        });
    }

    /// The computer `agent` is placed on, if it's on one.
    pub(crate) fn there(&self, factory: &Factory, agent: &str) -> Option<There> {
        self.with(factory, |state, rows| {
            let computer = state.placements.get(agent)?;
            let row = rows.iter().find(|row| &row.id == computer)?;
            Some(There { computer: row.id.clone(), name: row.name.clone(), os: row.os.clone(), root: PathBuf::from(&row.root) })
        })
    }

    /// The link to `computer`'s worker, while it's connected, runs this
    /// Claktory's version and, while home contains agents' commands, can
    /// contain them too; why not otherwise. Each request it sends says
    /// whether home contains them now (`wire::Link`).
    pub(crate) fn link(&self, factory: &Factory, computer: &str) -> Result<wire::Link, Offline> {
        self.link_as(factory, computer, true)
    }

    /// `link` for what starts no agent's command there: the person's own
    /// command cards (which run uncontained there as here), files read for
    /// them, attachments copied, the computer's numbers. Whether the worker
    /// can contain agents' commands doesn't matter to those.
    pub(crate) fn link_for_person(&self, factory: &Factory, computer: &str) -> Result<wire::Link, Offline> {
        self.link_as(factory, computer, false)
    }

    fn link_as(&self, factory: &Factory, computer: &str, agents: bool) -> Result<wire::Link, Offline> {
        let contain = crate::sandbox::on(factory);
        self.with(factory, |state, rows| {
            if !rows.iter().any(|row| row.id == computer) {
                return Err(Offline::Removed);
            }
            let Some(live) = state.live.get(computer) else { return Err(Offline::Away) };
            let refused = || Offline::NoContainment(live.containing.why.clone().unwrap_or_else(|| "it can't contain agents' commands".to_owned()));
            match live.problem(contain && agents) {
                v1::ComputerProblem::NoContainment => Err(refused()),
                // An older worker runs calls until it updates, but never
                // uncontained ones while home contains them.
                _ if contain && agents && !live.containing.able => Err(refused()),
                problem if usable(problem) => Ok(wire::Link::new(live.connection.clone(), contain)),
                _ => Err(Offline::OtherVersion),
            }
        })
    }

    /// Tells every connected worker that home contains its agents'
    /// commands now, or not (`wire::Request::Contain`); each reports
    /// whether it can then.
    pub(crate) fn contain_changed(&self, factory: &Factory) {
        let on = crate::sandbox::on(factory);
        let links: Vec<(String, Connection)> =
            self.with(factory, |state, _| state.live.iter().map(|(id, live)| (id.clone(), live.connection.clone())).collect());
        let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
        for (computer, connection) in links {
            runtime.spawn(async move {
                let (link, request) = (wire::Link::new(connection, on), wire::Request::Contain { on });
                let asked = link.ask::<serde_json::Value>(&request, wire::SMALL);
                if !matches!(tokio::time::timeout(Duration::from_secs(30), asked).await, Ok(Ok(_))) {
                    tracing::warn!(computer, "a worker didn't answer that containment changed: it hears at its next link");
                }
            });
        }
    }

    /// What `computer`'s worker on `connection` says of whether it can
    /// contain commands now.
    fn containing(&self, factory: &Factory, computer: &str, connection: &Connection, containing: wire::Containing) {
        let changed = self.with(factory, |state, _| match state.live.get_mut(computer) {
            Some(live) if live.connection.stable_id() == connection.stable_id() && live.containing != containing => {
                live.containing = containing;
                true
            }
            _ => false,
        });
        if changed {
            factory.broadcast_workspace(&factory.lock());
        }
    }

    /// The computer `agent` is placed on, and why it can't run its calls
    /// now: offline (a link that ended counts, before it's let go), or on
    /// another version. None for an agent on this computer, or one whose
    /// computer is connected.
    pub(crate) fn unreachable(&self, factory: &Factory, agent: &str) -> Option<(There, Offline)> {
        self.with(factory, |state, rows| {
            let computer = state.placements.get(agent)?;
            let row = rows.iter().find(|row| &row.id == computer)?;
            let why = match state.live.get(computer) {
                Some(live) if live.connection.close_reason().is_some() => Offline::Away,
                Some(live) if usable(live.problem) => return None,
                Some(_) => Offline::OtherVersion,
                None => Offline::Away,
            };
            Some((There { computer: row.id.clone(), name: row.name.clone(), os: row.os.clone(), root: PathBuf::from(&row.root) }, why))
        })
    }

    /// The key `computer` joined with; None once it's removed.
    pub(crate) fn key_of(&self, factory: &Factory, computer: &str) -> Option<String> {
        self.with(factory, |_, rows| rows.iter().find(|row| row.id == computer && !row.key.is_empty()).map(|row| row.key.clone()))
    }

    /// The heavy jobs the person set for `computer`: 0 for automatic.
    pub(crate) fn heavy_slots(&self, factory: &Factory, computer: &str) -> u32 {
        self.with(factory, |_, rows| rows.iter().find(|row| row.id == computer).map_or(0, |row| row.heavy_slots))
    }

    /// Woken whenever a computer's worker is connected again.
    pub(crate) fn back(&self) -> Arc<tokio::sync::Notify> {
        self.back.clone()
    }

    /// How long a tool call held mid-run waits for its computer.
    pub(crate) fn hold(&self) -> Duration {
        match self.hold_ms.load(std::sync::atomic::Ordering::Relaxed) {
            0 => held::HOLD,
            ms => Duration::from_millis(ms),
        }
    }
}

/// Whether a worker with `problem` runs calls: on this version, or an
/// older one until it's updated (what's newer than it is refused by name,
/// at its request). One newer than this Claktory waits for it to update.
fn usable(problem: v1::ComputerProblem) -> bool {
    problem != v1::ComputerProblem::NewerVersion
}

/// `computer`'s worker is connected again, authenticated with its pinned
/// key and on a version that runs calls (`usable`): the agents waiting for
/// it carry on. Called with
/// no lock held.
pub(crate) fn came_back(factory: &Arc<Factory>, computer: &str) {
    tracing::info!(computer, "a computer is back: its agents waiting for it carry on");
    factory.computers.back.notify_waiters();
    crate::extensions::agents::unreached::back_online(factory, computer);
}

/// Where a placed agent is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct There {
    pub(crate) computer: String,
    pub(crate) name: String,
    pub(crate) os: String,
    /// The worker's folder there.
    pub(crate) root: PathBuf,
}

/// Why a computer can't run a call now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Offline {
    /// Not connected now: it may come back.
    Away,
    /// Connected, but on a newer version than this Claktory, until this
    /// one is updated too.
    OtherVersion,
    /// Removed meanwhile.
    Removed,
    /// Home contains agents' commands, and it can't: why, in its words.
    NoContainment(String),
}

/// The worker's folder as its hello says, if it's one home can name paths
/// in: absolute, plain (no `.` or `..`), no space, control or format
/// characters.
fn usable_root(root: &str) -> Option<PathBuf> {
    let path = Path::new(root);
    let plain = path.is_absolute()
        && path.components().all(|part| matches!(part, std::path::Component::RootDir | std::path::Component::Normal(_)))
        && path.components().collect::<PathBuf>().as_os_str() == path.as_os_str()
        && !root.chars().any(|c| c.is_whitespace() || c.is_control() || shown_badly(c));
    (plain && root.len() <= 1024).then(|| path.to_path_buf())
}

fn load(factory: &Factory) -> rusqlite::Result<(Vec<Row>, HashMap<String, String>)> {
    let db = factory.store.db();
    let mut statement = db.prepare("SELECT agent, computer FROM placements")?;
    let placements =
        statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<rusqlite::Result<HashMap<String, String>>>()?;
    let mut statement =
        db.prepare("SELECT id, name, key, role, ssh, os, host_name, root, added, last_seen, heavy_slots, updates, version FROM computers ORDER BY added, id")?;
    let rows = statement
        .query_map([], |row| {
            Ok(Row {
                id: row.get(0)?,
                name: row.get(1)?,
                key: row.get(2)?,
                role: row.get(3)?,
                ssh: row.get(4)?,
                os: row.get(5)?,
                host_name: row.get(6)?,
                root: row.get(7)?,
                added: row.get(8)?,
                last_seen: row.get(9)?,
                heavy_slots: row.get(10)?,
                updates: row.get(11)?,
                version: row.get(12)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<Row>>>()?;
    Ok((rows, placements))
}

/// What names this computer, Claktory's own, where a computer's id would
/// (`home:` before a path).
pub(crate) const HOME: &str = "home";

/// An id for a computer named `name`, unlike every one in `rows`.
fn new_id(name: &str, rows: &[Row]) -> String {
    let mut slug: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    slug.truncate(30);
    let slug = slug.trim_end_matches('-').to_owned();
    let base = if slug.is_empty() { "computer".to_owned() } else { slug };
    // `home:` names this computer's files, and `c:` is a drive's: neither is
    // ever a computer's id.
    let taken = |id: &str| id == HOME || id.len() < 2 || rows.iter().any(|row| row.id == id);
    if !taken(&base) {
        return base;
    }
    (2..).map(|n| format!("{base}-{n}")).find(|id| !taken(id)).expect("some number is free")
}

/// AddComputer: the computer, and the line to run there to join it.
pub(crate) async fn add(factory: &Arc<Factory>, request: &v1::AddComputer) -> Result<v1::ComputerJoin, RequestError> {
    let again = !request.computer_id.is_empty();
    let name = reported(&crate::config::clean_name(request.name.trim()));
    if name.is_empty() && !again {
        return Err(RequestError::Empty("name"));
    }
    let ssh = ssh_target(&request.ssh).filter(|_| !again).unwrap_or_default();
    if !again && ssh_target(&request.ssh).is_none() {
        return Err(RequestError::Computer(
            "That isn't an ssh address Claktory can use: give it as user@host, or host, with :port if it needs one.".to_owned(),
        ));
    }
    let now = now_ms();
    let computers = &factory.computers;
    // Kept first: the tunnel runs while there's a computer.
    let (id, role) = computers.with(factory, |_, rows| {
        if again {
            return match rows.iter().find(|row| row.id == request.computer_id) {
                Some(row) if row.key.is_empty() => Ok((row.id.clone(), row.role().to_owned())),
                Some(_) => Err(RequestError::Computer("That computer has joined already.".to_owned())),
                None => Err(RequestError::Computer(format!("There's no computer \"{}\".", request.computer_id))),
            };
        }
        let id = new_id(&name, rows);
        let role = role_named(request.role());
        let kept = factory.store.db().execute(
            "INSERT INTO computers (id, name, role, ssh, added) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, name, role, ssh, now],
        );
        kept.map_err(|error| RequestError::Computer(format!("Claktory couldn't keep the computer: {error}")))?;
        rows.push(Row { id: id.clone(), name: name.clone(), role: role.to_owned(), ssh: ssh.clone(), added: now, ..Row::default() });
        Ok::<_, RequestError>((id, role.to_owned()))
    })?;
    let _making = ssh::making(factory, &id);
    let (endpoint, relays, addresses) = match factory.reachable().await {
        Ok(reached) => reached,
        Err(error) => {
            if !again {
                forget(factory, &id);
            }
            return Err(error);
        }
    };
    let token = crate::vault::crypto::random::<32>();
    let expires = now_ms() + JOIN_FOR.as_millis() as i64;
    let code = Code {
        e: endpoint.id().to_string(),
        c: id.clone(),
        t: B64.encode(token),
        r: relays,
        a: addresses.iter().map(ToString::to_string).collect(),
        o: if role == wire::ROLE_HOST { role } else { String::new() },
    };
    let encoded = code.encode();
    let command = join_command(&encoded);
    ssh::offer(factory, &id, &command, &encoded, expires);
    computers.with(factory, |state, _| {
        state.told.remove(&id);
        state.joins.insert(id.clone(), Waiting { token, expires })
    });
    tracing::info!(computer = %id, "a computer was added: its join code waits");
    factory.broadcast_workspace(&factory.lock());
    Ok(v1::ComputerJoin { computer_id: id, command, expires_ms: expires })
}

/// Why no agent is placed on the host `name`.
pub(crate) fn host_takes_no_agents(name: &str) -> String {
    format!("{name} is a host, which runs whole Claktories, not agents: choose a computer added as a worker.")
}

/// CreateAgent with a computer: the agent, placed there from the start. Its
/// folder there starts empty.
pub(crate) async fn create_there(factory: &Arc<Factory>, request: &v1::CreateAgent) -> Result<(), RequestError> {
    let computer = &request.computer_id;
    let joined = factory.computers.with(factory, |_, rows| {
        rows.iter().find(|row| &row.id == computer).map(|row| (!row.key.is_empty(), row.is_host().then(|| row.name.clone())))
    });
    match joined {
        None => return Err(RequestError::Computer(format!("There's no computer \"{computer}\"."))),
        Some((_, Some(name))) => return Err(RequestError::Computer(host_takes_no_agents(&name))),
        Some((false, None)) => {
            return Err(RequestError::Computer(
                "That computer hasn't joined yet: run the line Claktory showed when you added it.".to_owned(),
            ));
        }
        Some((true, None)) => {}
    }
    let agent = factory.new_agent(request).await?;
    let now = now_ms();
    let kept = factory.store.db().execute("INSERT OR REPLACE INTO placements (agent, computer) VALUES (?1, ?2)", params![agent, computer]);
    if let Err(error) = kept {
        tracing::error!(%error, agent, "could not keep where an agent is placed");
        return Err(RequestError::Computer(format!("The agent was made, but Claktory couldn't place it on the computer: {error}")));
    }
    factory.computers.with(factory, |state, _| state.placements.insert(agent.clone(), computer.clone()));
    tracing::info!(agent, computer, at = now, "an agent was placed on a computer");
    factory.broadcast_workspace(&factory.lock());
    Ok(())
}

/// Tests: a worker that lies says a call of `agent`'s started a task: taken
/// or not.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn forge_task_started_for_test(factory: &Arc<Factory>, computer: &str, agent: &str, id: &str, command: &str, log: &str) -> bool {
    calls::forge_task_started(factory, computer, agent, id, command, log)
}

/// Tests: `computer`'s worker reports that `agent`'s task `id` ended.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn report_task_finished_for_test(factory: &Arc<Factory>, computer: &str, agent: &str, id: &str) {
    let finished = wire::Finished {
        id: id.to_owned(),
        command: String::new(),
        log: PathBuf::new(),
        status: "exit 0".to_owned(),
        tail: "done".to_owned(),
        seconds: Some(0.1),
    };
    calls::task_finished(factory, computer, agent, finished);
}

/// Tests: which link `computer` has now, if any.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn link_for_test(factory: &Arc<Factory>, computer: &str) -> Option<usize> {
    factory.computers.with(factory, |state, _| state.live.get(computer).map(|live| live.connection.stable_id()))
}

/// Tests: a file operation (`ops::FilesCall`, as JSON) run on `computer`
/// for `asker`, and its answer (`ops::FilesReply`, as JSON).
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub async fn files_for_test(factory: &Arc<Factory>, computer: &str, call: serde_json::Value) -> serde_json::Value {
    let call: ops::FilesCall = serde_json::from_value(call).expect("a file operation");
    serde_json::to_value(ops::ask(factory, computer, &call).await).expect("an answer")
}

/// Tests: `computer`'s worker says it's updating to `version`, or why that
/// didn't take.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn worker_updating_for_test(factory: &Arc<Factory>, computer: &str, version: &str, failed: Option<&str>) {
    updating(factory, computer, version, failed);
}

/// Tests: how long a tool call held mid-run waits for its computer.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn set_hold_for_test(factory: &Arc<Factory>, hold: Duration) {
    factory.computers.hold_ms.store(u64::try_from(hold.as_millis()).unwrap_or(u64::MAX).max(1), std::sync::atomic::Ordering::Relaxed);
}

/// Tests: home drops `computer`'s link, as when the computer goes away
/// without a word.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn drop_link_for_test(factory: &Arc<Factory>, computer: &str) {
    let live = factory.computers.with(factory, |state, _| state.live.get(computer).map(|live| live.connection.clone()));
    if let Some(connection) = live {
        connection.close(0u32.into(), b"dropped");
    }
}

/// An agent was deleted: where it was placed goes. Which of its tasks ran
/// there stays known, as its tasks do, so none is ever taken for one here.
pub(crate) fn forget_agent(factory: &Factory, agent: &str) {
    factory.computers.with(factory, |state, _| state.placements.remove(agent));
    if let Err(error) = factory.store.db().execute("DELETE FROM placements WHERE agent = ?1", [agent]) {
        tracing::error!(%error, agent, "could not forget where a deleted agent was placed");
    }
    checkouts::forget(factory, agent);
}

/// RemoveComputer: its key is refused from now on, its agents come home,
/// and it's forgotten. Its files there stay there.
pub(crate) fn remove(factory: &Arc<Factory>, id: &str) -> Result<(), RequestError> {
    remove_closing(factory, id, wire::REMOVED, b"this computer was removed")
}

/// Lets go of a host handed over to the organization's Claktory: it's
/// removed here, its key refused from now on, and its link, if still open,
/// closes without telling it it was removed, so it keeps its new home.
pub(crate) fn let_go(factory: &Arc<Factory>, id: &str) -> Result<(), RequestError> {
    remove_closing(factory, id, wire::HANDED_OVER, b"handed over")
}

fn remove_closing(factory: &Arc<Factory>, id: &str, code: u32, reason: &[u8]) -> Result<(), RequestError> {
    let computers = &factory.computers;
    let removed = computers.with(factory, |state, rows| {
        let Some(at) = rows.iter().position(|row| row.id == id) else {
            return Err(RequestError::Computer(format!("There's no computer \"{id}\".")));
        };
        let db = factory.store.db();
        let now = now_ms();
        let row = &rows[at];
        let gone = (|| {
            if !row.key.is_empty() {
                db.execute("INSERT OR REPLACE INTO removed_workers (key, removed) VALUES (?1, ?2)", params![row.key, now])?;
            }
            db.execute("DELETE FROM placements WHERE computer = ?1", [id])?;
            checkouts::forget_computer(&db, id)?;
            db.execute("DELETE FROM computers WHERE id = ?1", [id])
        })();
        gone.map_err(|error| RequestError::Computer(format!("Claktory couldn't remove the computer: {error}")))?;
        let row = rows.remove(at);
        let placed: Vec<String> = state.placements.iter().filter(|(_, computer)| *computer == id).map(|(agent, _)| agent.clone()).collect();
        state.placements.retain(|_, computer| computer != id);
        state.joins.remove(id);
        state.told.remove(id);
        state.said.remove(id);
        state.updating.remove(id);
        state.returning.remove(id);
        state.update_failed.remove(id);
        Ok((row, state.live.remove(id), placed))
    })?;
    let (row, live, placed) = removed;
    if let Some(live) = live {
        live.connection.close(code.into(), reason);
    }
    if row.role() == wire::ROLE_HOST {
        // The door lets it through the organization's relays no more.
        crate::org::door::changed(factory);
    }
    calls::computer_gone(factory, &row.id);
    ssh::forget(factory, &row.id);
    crate::extensions::agents::unreached::forget(factory, &row.id);
    // Its agents waiting for it carry on at home.
    factory.computers.back.notify_waiters();
    for agent in placed {
        if let Err(error) = crate::extensions::monitors::moved(factory, &agent) {
            tracing::error!(agent, %error, "could not bring an agent's monitors home");
        }
    }
    tracing::info!(computer = %row.id, "a computer was removed: its key is refused from now on");
    factory.broadcast_workspace(&factory.lock());
    Ok(())
}

/// SetComputerHeavySlots: how many heavy jobs the agents placed on a
/// computer run there at once, 0 for its own automatic count. Its worker
/// hears it now when it's connected, and with every tool call.
pub(crate) fn set_heavy_slots(factory: &Factory, id: &str, slots: u32) -> Result<(), RequestError> {
    if slots > crate::heavy::MOST_SLOTS {
        return Err(RequestError::Computer(format!("Builds at once is a whole number from 1 to {}, or 0 for automatic.", crate::heavy::MOST_SLOTS)));
    }
    factory.computers.with(factory, |_, rows| {
        let Some(row) = rows.iter_mut().find(|row| row.id == id) else {
            return Err(RequestError::Computer(format!("There's no computer \"{id}\".")));
        };
        let kept = factory.store.db().execute("UPDATE computers SET heavy_slots = ?2 WHERE id = ?1", params![id, slots]);
        kept.map_err(|error| RequestError::Computer(format!("Claktory couldn't keep the computer's heavy jobs: {error}")))?;
        row.heavy_slots = slots;
        Ok(())
    })?;
    if let Ok(connection) = factory.computers.link_for_person(factory, id) {
        let computer = id.to_owned();
        tokio::spawn(async move {
            let told = connection.ask::<serde_json::Value>(&wire::Request::HeavySlots { slots }, 1024).await;
            if let Err(why) = told {
                tracing::info!(computer, why, "a computer's worker didn't take its heavy jobs now: it hears them with its next tool call");
            }
        });
    }
    tracing::info!(computer = id, slots, "a computer's heavy jobs were set");
    factory.broadcast_workspace(&factory.lock());
    Ok(())
}

/// Forgets a computer that never joined, when adding it failed.
fn forget(factory: &Factory, id: &str) {
    factory.computers.with(factory, |_, rows| rows.retain(|row| row.id != id));
    if let Err(error) = factory.store.db().execute("DELETE FROM computers WHERE id = ?1", [id]) {
        tracing::error!(%error, "could not forget a computer that couldn't be added");
    }
}

/// Whether `key` was a removed computer's.
fn was_removed(factory: &Factory, key: &str) -> bool {
    factory.store.db().query_row("SELECT EXISTS (SELECT 1 FROM removed_workers WHERE key = ?1)", [key], |row| row.get(0)).unwrap_or(true)
}

/// A worker's connection on `ALPN`: its hello first, then what it tells
/// home, until it ends.
pub(crate) async fn serve(connection: Connection, factory: Weak<Factory>) {
    let key = connection.remote_id().to_string();
    let Ok(Ok((mut send, mut receive))) = tokio::time::timeout(HELLO, connection.accept_bi()).await else { return };
    let Ok(Ok(hello)) = tokio::time::timeout(HELLO, wire::read::<wire::Hello>(&mut receive, 16 * 1024)).await else {
        connection.close(crate::remote::REFUSED.into(), b"no hello");
        return;
    };
    let Some(strong) = factory.upgrade() else { return };
    // A key is one computer: while its link answers, another connection
    // with it is someone else's copy, turned away.
    let before = strong.computers.with(&strong, |state, rows| {
        let row = rows.iter().find(|row| row.key == key)?;
        let live = state.live.get(&row.id).filter(|live| live.connection.stable_id() != connection.stable_id())?;
        Some((row.clone(), live.connection.clone()))
    });
    let welcome = match before {
        Some((row, before)) if answers(&before, Duration::from_secs(5)).await => {
            tracing::warn!(computer = %row.id, "a computer's key connected from a second place while its link answers: refused");
            tell_twice(&strong, &row);
            wire::Welcome::Refused { why: IN_USE.to_owned(), removed: false }
        }
        _ => welcome(&strong, &key, &hello, &connection),
    };
    drop(strong);
    let _ = wire::write(&mut send, &welcome).await;
    let _ = send.finish();
    let computer = match welcome {
        wire::Welcome::Joined { computer, .. } => computer,
        wire::Welcome::Refused { .. } => {
            let _ = tokio::time::timeout(Duration::from_secs(2), connection.closed()).await;
            connection.close(crate::remote::REFUSED.into(), b"refused");
            return;
        }
    };
    // What it tells home: anything that doesn't read ends the link.
    while let Ok((mut send, mut receive)) = connection.accept_bi().await {
        let Ok(report) = wire::read::<wire::Report>(&mut receive, wire::SMALL).await else { break };
        let Some(strong) = factory.upgrade() else { break };
        let still = strong
            .computers
            .with(&strong, |state, _| state.live.get(&computer).is_some_and(|live| live.connection.stable_id() == connection.stable_id()));
        if !still {
            break;
        }
        match report {
            wire::Report::Status { disk_free, containing } => {
                let now = now_ms();
                strong.computers.with(&strong, |state, rows| {
                    if let Some(live) = state.live.get_mut(&computer) {
                        live.disk_free = disk_free;
                    }
                    if let Some(row) = rows.iter_mut().find(|row| row.id == computer) {
                        row.last_seen = now;
                    }
                });
                // Seen now, so a restart of Claktory knows it was connected.
                if let Err(error) = strong.store.db().execute("UPDATE computers SET last_seen = ?2 WHERE id = ?1", params![computer, now]) {
                    tracing::warn!(%error, "could not keep when a computer was last seen");
                }
                strong.computers.containing(&strong, &computer, &connection, containing);
            }
            wire::Report::TaskFinished { agent, finished } => calls::task_finished(&strong, &computer, &agent, finished),
            wire::Report::Updating { version } => updating(&strong, &computer, &version, None),
            wire::Report::UpdateFailed { version, why } => updating(&strong, &computer, &version, Some(&why)),
        }
        let _ = wire::write(&mut send, &serde_json::json!({})).await;
        let _ = send.finish();
    }
    let Some(strong) = factory.upgrade() else { return };
    let now = now_ms();
    let ended = strong.computers.with(&strong, |state, rows| {
        let ours = state.live.get(&computer).is_some_and(|live| live.connection.stable_id() == connection.stable_id());
        if ours {
            state.live.remove(&computer);
            if let Some(row) = rows.iter_mut().find(|row| row.id == computer) {
                row.last_seen = now;
            }
        }
        ours
    });
    if ended {
        if let Err(error) = strong.store.db().execute("UPDATE computers SET last_seen = ?2 WHERE id = ?1", params![computer, now]) {
            tracing::warn!(%error, "could not keep when a computer was last seen");
        }
        tracing::info!(%computer, "a computer's worker went offline");
        strong.broadcast_workspace(&strong.lock());
    }
}

/// Whether `computer` was connected when Claktory last stopped and is
/// still awaited again (`after_start`).
fn returning(state: &State, computer: &str, now: i64) -> bool {
    state.returning.get(computer).is_some_and(|since| now - since < RETURNING_MS)
}

/// As Claktory starts: each computer whose worker was connected when it
/// stopped shows it's updating, when it updates itself and is on an older
/// version than this one, as it will once it's back; else it shows
/// Connected for a moment while it connects again. Past either, it's
/// offline, and every device is told.
pub(crate) fn after_start(factory: &Arc<Factory>) {
    let now = now_ms();
    let version = crate::update::VERSION;
    let (updating, returning) = factory.computers.with(factory, |state, rows| {
        let (mut updating, mut returning) = (false, false);
        for row in rows.iter().filter(|row| !row.key.is_empty() && now - row.last_seen < CONNECTED_AT_STOP_MS) {
            if state.live.contains_key(&row.id) {
                continue;
            }
            if row.updates && crate::update::plain(&row.version) && crate::update::newer(version, &row.version) {
                state.updating.insert(row.id.clone(), (version.to_owned(), now));
                updating = true;
            } else {
                state.returning.insert(row.id.clone(), now);
                returning = true;
            }
        }
        (updating, returning)
    });
    let mut ends = Vec::new();
    if returning {
        ends.push(RETURNING_MS);
    }
    if updating {
        ends.push(UPDATING_SHOWN_MS);
    }
    let factory = Arc::downgrade(factory);
    tokio::spawn(async move {
        let mut waited = 0;
        for end in ends {
            tokio::time::sleep(Duration::from_millis(u64::try_from(end - waited).unwrap_or(0) + 100)).await;
            waited = end;
            let Some(factory) = factory.upgrade() else { return };
            factory.broadcast_workspace(&factory.lock());
        }
    });
}

/// `computer`'s worker said it's updating to `version`, or why that
/// didn't take: shown on the computer.
fn updating(factory: &Arc<Factory>, computer: &str, version: &str, failed: Option<&str>) {
    let version = crate::update::plain(version).then(|| version.to_owned());
    factory.computers.with(factory, |state, _| {
        match (&version, failed) {
            (Some(version), None) => state.updating.insert(computer.to_owned(), (version.clone(), now_ms())),
            _ => state.updating.remove(computer),
        };
        if let Some(why) = failed {
            let why: String = why.chars().filter(|c| !c.is_control() && !shown_badly(*c)).take(300).collect();
            state.update_failed.insert(computer.to_owned(), why);
        }
    });
    match failed {
        Some(why) => tracing::warn!(computer, ?version, why, "a computer's update didn't take"),
        None => tracing::info!(computer, ?version, "a computer is updating itself"),
    }
    factory.broadcast_workspace(&factory.lock());
}

/// The line the person runs on a computer whose worker doesn't update
/// itself, to update it to this Claktory's version.
fn update_command() -> String {
    let version = crate::update::VERSION;
    format!("bash -c \"$(curl -fsSL https://claktory.com/install.sh)\" -- --worker-update {version}")
}

/// Home's answer to a worker's hello on `connection`, from `key`: in as its
/// pinned computer, or by its join code; refused otherwise.
fn welcome(factory: &Arc<Factory>, key: &str, hello: &wire::Hello, connection: &Connection) -> wire::Welcome {
    let refused = |why: &str, removed: bool| wire::Welcome::Refused { why: why.to_owned(), removed };
    if was_removed(factory, key) {
        tracing::warn!(key, "a removed computer's worker tried to connect: refused");
        return refused("This computer was removed from that Claktory.", true);
    }
    if hello.role != wire::ROLE_WORKER && hello.role != wire::ROLE_HOST {
        return refused("This Claktory takes only workers and hosts on this link.", false);
    }
    if usable_root(&hello.root).is_none() {
        return refused(
            "The worker's folder there has to be a plain absolute path, without spaces: set CLAKTORY_WORKER_HOME to one.",
            false,
        );
    }
    let now = now_ms();
    let contain = crate::sandbox::on(factory);
    let reported_now = (reported(&hello.os), reported(&hello.host_name), hello.root.chars().take(1024).collect::<String>());
    let runtime: String = reported(&hello.runtime).chars().take(NAME_MOST).collect();
    let joined = factory.computers.with(factory, |state, rows| {
        let at = match (&hello.join, rows.iter().position(|row| row.key == key)) {
            (_, Some(at)) => at,
            (Some(join), None) => {
                let Some(at) = rows.iter().position(|row| row.id == join.computer) else { return Err(Turned::Code(None)) };
                let given = B64.decode(&join.token).unwrap_or_default();
                let waiting = state.joins.get(&join.computer).filter(|waiting| waiting.expires > now);
                let fits = waiting.is_some_and(|waiting| constant_eq(&waiting.token, &given)) && rows[at].key.is_empty();
                if !fits {
                    return Err(Turned::Code(Some(Box::new(rows[at].clone()))));
                }
                if rows[at].role() != hello.role {
                    return Err(Turned::OtherRole(rows[at].role().to_owned()));
                }
                state.joins.remove(&join.computer);
                rows[at].key = key.to_owned();
                rows[at].role = rows[at].role().to_owned();
                at
            }
            // A host the organization's bootstrap named by this key, taken on
            // once, within its time.
            (None, None) if hello.role == wire::ROLE_HOST && named_host(factory, key) => {
                let name = match reported(&hello.host_name) {
                    name if name.is_empty() => "Host".to_owned(),
                    name => name,
                };
                let id = new_id(&name, rows);
                let kept = factory.store.db().execute(
                    "INSERT INTO computers (id, name, role, key, added) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![id, name, wire::ROLE_HOST, key, now],
                );
                if let Err(error) = kept {
                    tracing::error!(%error, "could not keep a host the bootstrap named");
                    // Not taken on after all: its next hello may be, within its time.
                    let _ = factory.store.db().execute("UPDATE org_hosts_named SET joined = NULL WHERE key = ?1", [key]);
                    return Err(Turned::Code(None));
                }
                tracing::info!(computer = %id, "a host the organization's bootstrap named joined");
                crate::org::door::changed(factory);
                rows.push(Row { id, name, key: key.to_owned(), role: wire::ROLE_HOST.to_owned(), added: now, ..Row::default() });
                rows.len() - 1
            }
            (None, None) => return Err(Turned::Code(None)),
        };
        // Pinned with its key: never another role without joining again.
        if rows[at].role() != hello.role {
            return Err(Turned::OtherRole(rows[at].role().to_owned()));
        }
        // Where its agents' folders are is fixed when it joins: paths there
        // are named by it, so a hello can't move it.
        if hello.join.is_none() && !rows[at].root.is_empty() && rows[at].root != reported_now.2 {
            return Err(Turned::Moved(rows[at].name.clone()));
        }
        if hello.trial && hello.join.is_none() {
            return Ok((rows[at].clone(), false));
        }
        let row = &mut rows[at];
        (row.os, row.host_name, row.root) = reported_now.clone();
        row.last_seen = now;
        let problem = match hello.version.as_str() {
            version if version == crate::update::VERSION => v1::ComputerProblem::None,
            version if crate::update::newer(crate::update::VERSION, version) => v1::ComputerProblem::OlderVersion,
            _ => v1::ComputerProblem::NewerVersion,
        };
        let live = Live {
            connection: connection.clone(),
            disk_free: hello.disk_free,
            problem,
            containing: hello.containing.clone(),
            runtime: runtime.clone(),
        };
        if let Some(before) = state.live.insert(row.id.clone(), live) {
            before.connection.close(0u32.into(), b"connected again");
        }
        if problem == v1::ComputerProblem::None {
            state.update_failed.remove(&row.id);
        }
        state.updating.remove(&row.id);
        state.returning.remove(&row.id);
        let version: String = if crate::update::plain(&hello.version) { hello.version.chars().take(64).collect() } else { String::new() };
        (row.updates, row.version) = (hello.updates, version.clone());
        state.said.insert(row.id.clone(), Said { version, updates: hello.updates, files: hello.files, git: hello.git });
        Ok((row.clone(), usable(problem)))
    });
    match joined {
        Ok((row, live_now)) => {
            let kept = factory.store.db().execute(
                "UPDATE computers SET key = ?2, role = ?3, os = ?4, host_name = ?5, root = ?6, last_seen = ?7, updates = ?8, version = ?9 WHERE id = ?1",
                params![row.id, row.key, row.role, row.os, row.host_name, row.root, row.last_seen, row.updates, row.version],
            );
            if let Err(error) = kept {
                tracing::error!(%error, computer = %row.id, "could not keep a computer's worker");
            }
            match hello.trial {
                true => tracing::info!(computer = %row.id, "a computer's new worker connected for its trial"),
                false => tracing::info!(computer = %row.id, "a computer's worker connected"),
            }
            factory.broadcast_workspace(&factory.lock());
            if live_now {
                calls::stop_taken_back(factory, &row.id);
                came_back(factory, &row.id);
            }
            let update_to = (hello.version != crate::update::VERSION).then(|| crate::update::VERSION.to_owned());
            wire::Welcome::Joined { computer: row.id, name: row.name, version: crate::update::VERSION.to_owned(), update_to, contain }
        }
        Err(Turned::Code(tried)) => {
            if let Some(row) = tried {
                tracing::warn!(computer = %row.id, "a worker tried to join with a code that's wrong, spent or expired: refused");
                tell_tried(factory, &row);
            }
            refused(CODE_DOESNT_WORK, false)
        }
        Err(Turned::OtherRole(pinned)) => {
            tracing::warn!(key, pinned, said = hello.role, "a computer said another role than it was added as: refused");
            refused(
                &format!("This computer joined as a {pinned}: remove it and add it again to use it as a {}.", hello.role),
                false,
            )
        }
        Err(Turned::Moved(name)) => {
            tracing::warn!(computer = %name, "a computer's worker said its folder is somewhere else now: refused");
            refused(
                &format!("This worker's folder isn't where it was when {name} joined. Remove {name} in Claktory, then add it again."),
                false,
            )
        }
    }
}

/// Whether `key` (hex) is a host this organization's bootstrap named that
/// may still be taken on: let through to say its hello.
fn named_waiting(factory: &Factory, key: &str) -> bool {
    factory
        .store
        .db()
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM org_hosts_named WHERE key = ?1 AND joined IS NULL AND until >= ?2)",
            params![key, now_ms() / 1000],
            |row| row.get(0),
        )
        .unwrap_or(false)
}

/// Whether `key` (hex) is a host this organization's bootstrap named, not
/// taken on yet: taken on now if so.
fn named_host(factory: &Factory, key: &str) -> bool {
    claktory_link::Key::from_hex(key).is_some_and(|key| crate::org::bootstrap::take_named_host(factory, &key))
}

/// Why a worker's hello isn't let in.
enum Turned {
    /// Its join code doesn't work: the computer it named, if any.
    Code(Option<Box<Row>>),
    /// It says its folder moved since it joined (the computer's name).
    Moved(String),
    /// It says another role than the computer was added as.
    OtherRole(String),
}

/// Tells the person, once a computer, that a join code was tried for it
/// that doesn't work.
fn tell_tried(factory: &Factory, row: &Row) {
    let first = factory.computers.with(factory, |state, _| state.told.insert(row.id.clone()));
    if !first {
        return;
    }
    let name = factory.lock().config.claktory_name();
    let alert = v1::Alert {
        from_name: name,
        title: format!("A join code for {} was tried and refused.", row.name),
        text: "It was used already or had run out. If you didn't just try to join that computer, remove it in Settings → Computers."
            .to_owned(),
        urgent: true,
        ..Default::default()
    };
    crate::notify::alerts::keep(factory, alert);
}

/// Whether a worker's link answers within `within`.
pub(crate) async fn answers(connection: &Connection, within: Duration) -> bool {
    matches!(tokio::time::timeout(within, wire::ping(connection)).await, Ok(Ok(())))
}

/// Tells the person, once a computer, that its key connected from two
/// places at once.
fn tell_twice(factory: &Factory, row: &Row) {
    let first = factory.computers.with(factory, |state, _| state.twice.insert(row.id.clone()));
    if !first {
        return;
    }
    let alert = v1::Alert {
        from_name: factory.lock().config.claktory_name(),
        title: format!("{} connected from two places at once.", row.name),
        text: "If you didn't expect this, remove it in Settings → Computers and add it again.".to_owned(),
        urgent: true,
        ..Default::default()
    };
    crate::notify::alerts::keep(factory, alert);
}

fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ssh_target_takes_only_user_host_and_port() {
        for good in ["", "box", "matt@box.local", "matt@10.0.0.2:2222", "ci_user@build-1"] {
            assert_eq!(ssh_target(good).as_deref(), Some(good), "{good}");
        }
        for bad in ["-oProxyCommand=x", "matt@-box", "box:0", "box:99999", "matt@box;rm", "a b", "matt@", "@box", "box:"] {
            assert_eq!(ssh_target(bad), None, "{bad}");
        }
    }

    #[test]
    fn home_names_paths_only_under_a_plain_absolute_worker_folder() {
        let long = format!("/private/var/folders/{}/T/claktory-worker", "x".repeat(80));
        for good in ["/home/matt/.claktory-worker", long.as_str()] {
            assert_eq!(usable_root(good), Some(PathBuf::from(good)), "{good}");
        }
        for bad in ["", "claktory-worker", "/home/matt/../root", "/home/./matt", "/home/my box", "/home/matt\n/x", "/home/\u{202e}x"] {
            assert_eq!(usable_root(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn what_a_computer_reports_shows_without_control_or_bidi_characters() {
        assert_eq!(reported("build\u{202e}box\n\u{7}  one"), "buildbox one");
        assert_eq!(reported(&"x".repeat(200)).chars().count(), NAME_MOST);
    }

    #[test]
    fn a_computers_id_comes_from_its_name_and_is_never_taken_twice() {
        let rows = vec![Row { id: "build-box".into(), ..Row::default() }, Row { id: "build-box-2".into(), ..Row::default() }];
        assert_eq!(new_id("Pericolo's box", &rows), "pericolo-s-box");
        assert_eq!(new_id("Build box", &rows), "build-box-3");
        assert_eq!(new_id("☃", &rows), "computer");
        assert_eq!((new_id("Home", &rows), new_id("P", &rows)), ("home-2".to_owned(), "p-2".to_owned()));
    }
}
