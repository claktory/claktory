//! A project's checklists as an app reads them, for a work board: the source
//! `checklist:<project>`, one per project, which an app whose manifest asks
//! for `[[data]] kind = "checklist"` reads only once the person gives it that
//! project (a private source: Rivet's giving goes on a card).
//!
//! - What a query sees is three tables Claktory makes for it alone, in the
//!   connection's temp database, from the checklists of the agents in that
//!   project now (`TABLES`): `items`, `goals` and `transitions`. Nothing
//!   else of factory.db can be read, so nothing joins out of the project.
//! - Anything outside the project shows as "not shared": an owner, an
//!   actor, what an item waits on (its key then unique to the item waiting,
//!   so no count of what waits on it shows). Every text is hidden as the
//!   vault hides it ([secret NAME]). Never a request's words, an answer,
//!   memory, a pipe or a conversation.
//! - Links are only to what's in the project, as the app's views open them
//!   (`item:<agent>:<n>`, `agent:<id>`), and checked again on every push.
//! - While a view of an app given a project is open, a change to that
//!   project's checklists (or to what the app is given) sends the view a
//!   notice that says nothing (`CHANGED`), coalesced, so it reads again
//!   through the same guard; nothing is watched while no such view is
//!   open, and nothing is polled: it waits on the Workspace's changes.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use factory_protocol::v1;
use rusqlite::hooks::{AuthContext, Authorization};
use rusqlite::{Connection, params};

use crate::config::Config;
use crate::factory::Factory;

/// A project's checklists' source id: this, then the project's id.
pub(crate) const PREFIX: &str = "checklist:";

/// The renderer message a view gets when what it reads changed: an action
/// no device can send (`$`), with nothing in it.
pub(crate) const CHANGED: &str = r#"{"action":{"name":"$changed","context":{}}}"#;

/// What a reference outside the project, or gone, reads as.
pub(crate) const NOT_SHARED: &str = "not shared";

/// The tables a query of the source sees, and their columns.
pub(crate) const TABLES: &[(&str, &[&str])] = &[
    (
        "items",
        &[
            "agent",
            "agent_name",
            "item",
            "ref",
            "text",
            "status",
            "board",
            "owner",
            "owner_name",
            "goal",
            "goal_text",
            "created",
            "changed",
            "blocked_kind",
            "blocked_ref",
            "blocked_text",
            "blocked_link",
            "blocked_on",
            "blocked_since",
            "link",
            "waits_on_person",
            "requests",
            "request_title",
            "asked",
            "landed",
            "landed_hash",
            "landed_message",
            "landed_at",
        ],
    ),
    ("goals", &["agent", "goal", "text", "status", "created", "updated"]),
    ("transitions", &["seq", "agent", "item", "time", "actor", "actor_name", "kind", "value"]),
    ("requests", &["agent", "item", "ref", "kind", "id", "asker", "asker_name", "title", "asked", "steps_done", "steps_total"]),
    ("landed", &["agent", "item", "ref", "hash", "message", "onto", "by", "by_name", "at"]),
];

/// The project in a source id, if it's one of these.
pub(crate) fn project_of(id: &str) -> Option<&str> {
    id.strip_prefix(PREFIX).filter(|project| !project.is_empty())
}

/// The agents in `project` now: id and name.
pub(crate) fn agents_in(config: &Config, project: &str) -> Vec<(String, String)> {
    config
        .agents
        .iter()
        .filter(|agent| agent.project.as_deref() == Some(project))
        .map(|agent| (agent.id.clone(), agent.name.clone()))
        .collect()
}

/// What the source's query is made from: the project's agents, how to hide
/// values, and the requests waiting for the person and the commits landed
/// for its items, read before the query runs, as the team's checklist reads
/// them (`checklist::team`), so a board and the checklist agree.
pub(crate) struct Scope {
    pub agents: Vec<(String, String)>,
    pub person: String,
    pub hide: Arc<factory_agent::Redactor>,
    /// By item ("agent#12"), oldest first.
    pub requests: HashMap<String, Vec<v1::ItemRequest>>,
    /// By item ("agent#12"), newest first.
    pub landed: HashMap<String, Vec<v1::Landed>>,
}

impl Scope {
    pub(crate) fn of(factory: &Factory, project: &str) -> Scope {
        let config = factory.lock().config.clone();
        let agents = agents_in(&config, project);
        let (requests, landed) = about_items(factory, &agents);
        Scope { agents, person: config.person_capitalized().to_owned(), hide: factory.redaction.current(), requests, landed }
    }
}

/// The requests waiting for the person about `agents`' items, whoever asked,
/// and the commits landed for them, by item ("agent#12").
type AboutItems = (HashMap<String, Vec<v1::ItemRequest>>, HashMap<String, Vec<v1::Landed>>);

fn about_items(factory: &Factory, agents: &[(String, String)]) -> AboutItems {
    if agents.is_empty() {
        return (HashMap::new(), HashMap::new());
    }
    let ours = |key: &str| key.rsplit_once('#').is_some_and(|(agent, _)| agents.iter().any(|(id, _)| id == agent));
    let mut requests = crate::extensions::checklist::team::requests(factory, None, None).by_item;
    requests.retain(|key, _| ours(key));
    let mut landed = HashMap::new();
    for (agent, _) in agents {
        landed.extend(crate::extensions::checklist::team::landed(factory, Some(agent)));
    }
    (requests, landed)
}

struct Item {
    agent: String,
    id: i64,
    text: String,
    status: String,
    owner: String,
    goal: i64,
    created: i64,
    updated: i64,
    blocked_kind: String,
    blocked_ref: String,
    blocked_on: String,
    blocked_since: Option<i64>,
}

/// Makes the source's tables (`TABLES`) in `db`'s temp database, for this
/// connection alone, from `scope`'s agents' checklists: copied, never a
/// view over factory.db, so no statement can reach anything else. `db` is
/// read only again after.
pub(crate) fn tables(db: &mut Connection, scope: &Scope) -> rusqlite::Result<()> {
    db.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)?;
    db.pragma_update(None, "query_only", false)?;
    let made = make(db, scope);
    db.pragma_update(None, "query_only", true)?;
    made
}

fn make(db: &Connection, scope: &Scope) -> rusqlite::Result<()> {
    let names: HashMap<&str, &str> = scope.agents.iter().map(|(id, name)| (id.as_str(), name.as_str())).collect();
    let hide = |text: &str| scope.hide.redact(text).into_owned();
    db.execute_batch(
        "CREATE TEMP TABLE items (agent TEXT NOT NULL, agent_name TEXT NOT NULL, item INTEGER NOT NULL, ref TEXT NOT NULL,
            text TEXT NOT NULL, status TEXT NOT NULL, board TEXT NOT NULL, owner TEXT NOT NULL, owner_name TEXT NOT NULL,
            goal INTEGER NOT NULL, goal_text TEXT, created INTEGER NOT NULL, changed INTEGER NOT NULL, blocked_kind TEXT NOT NULL,
            blocked_ref TEXT NOT NULL, blocked_text TEXT NOT NULL, blocked_link TEXT, blocked_on TEXT NOT NULL,
            blocked_since INTEGER, link TEXT NOT NULL, waits_on_person INTEGER NOT NULL, requests INTEGER NOT NULL,
            request_title TEXT, asked INTEGER, landed INTEGER NOT NULL, landed_hash TEXT, landed_message TEXT, landed_at INTEGER);
         CREATE TEMP TABLE goals (agent TEXT NOT NULL, goal INTEGER NOT NULL, text TEXT NOT NULL, status TEXT NOT NULL,
            created INTEGER NOT NULL, updated INTEGER NOT NULL);
         CREATE TEMP TABLE transitions (seq INTEGER NOT NULL, agent TEXT NOT NULL, item INTEGER NOT NULL, time INTEGER NOT NULL,
            actor TEXT NOT NULL, actor_name TEXT NOT NULL, kind TEXT NOT NULL, value TEXT NOT NULL);
         CREATE TEMP TABLE requests (agent TEXT NOT NULL, item INTEGER NOT NULL, ref TEXT NOT NULL, kind TEXT NOT NULL, id TEXT NOT NULL,
            asker TEXT NOT NULL, asker_name TEXT NOT NULL, title TEXT NOT NULL, asked INTEGER NOT NULL, steps_done INTEGER NOT NULL,
            steps_total INTEGER NOT NULL);
         CREATE TEMP TABLE landed (agent TEXT NOT NULL, item INTEGER NOT NULL, ref TEXT NOT NULL, hash TEXT NOT NULL,
            message TEXT NOT NULL, onto TEXT NOT NULL, by TEXT NOT NULL, by_name TEXT NOT NULL, at INTEGER NOT NULL);",
    )?;
    if scope.agents.is_empty() {
        return Ok(());
    }
    // Every item of the project's agents, by (agent, id), for what waits on
    // what.
    let mut items: Vec<Item> = Vec::new();
    let mut goals: BTreeMap<(String, i64), (String, String, i64, i64)> = BTreeMap::new();
    for (agent, _) in &scope.agents {
        let mut read = db.prepare(
            "SELECT id, text, status, owner, goal, created, updated, blocked_kind, blocked_ref, blocked_on, blocked_since
             FROM main.checklist_items WHERE agent = ?1 ORDER BY id",
        )?;
        let found = read.query_map(params![agent], |row| {
            Ok(Item {
                agent: agent.clone(),
                id: row.get(0)?,
                text: row.get(1)?,
                status: row.get(2)?,
                owner: row.get(3)?,
                goal: row.get(4)?,
                created: row.get(5)?,
                updated: row.get(6)?,
                blocked_kind: row.get(7)?,
                blocked_ref: row.get(8)?,
                blocked_on: row.get(9)?,
                blocked_since: row.get(10)?,
            })
        })?;
        for item in found {
            items.push(item?);
        }
        let mut read = db.prepare("SELECT id, text, status, created, updated FROM main.checklist_goals WHERE agent = ?1 ORDER BY id")?;
        let found = read.query_map(params![agent], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, i64>(3)?, row.get::<_, i64>(4)?))
        })?;
        for goal in found {
            let (id, text, status, created, updated) = goal?;
            goals.insert((agent.clone(), id), (text, status, created, updated));
        }
    }
    let texts: HashMap<(String, i64), String> = items.iter().map(|item| ((item.agent.clone(), item.id), item.text.clone())).collect();
    let mut insert = db.prepare(
        "INSERT INTO temp.items VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20,
            ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28)",
    )?;
    for item in &items {
        let me = format!("{}#{}", item.agent, item.id);
        let board = match item.status.as_str() {
            "open" => "ready",
            "in_progress" | "blocked" | "parked" | "done" => item.status.as_str(),
            _ => "",
        };
        let (owner, owner_name) = match names.get(item.owner.as_str()) {
            _ if item.owner.is_empty() => (String::new(), String::new()),
            Some(name) => (item.owner.clone(), (*name).to_owned()),
            None => (String::new(), NOT_SHARED.to_owned()),
        };
        let goal_text = (item.goal != 0).then(|| goals.get(&(item.agent.clone(), item.goal)).map(|goal| hide(&goal.0))).flatten();
        let waits = waits_on(item, &me, &names, &texts, &hide);
        let asked = scope.requests.get(&me).map_or(&[][..], Vec::as_slice);
        let landed = scope.landed.get(&me).map_or(&[][..], Vec::as_slice);
        let waits_on_person = item.status == "blocked" && item.blocked_kind.starts_with("person");
        insert.execute(params![
            item.agent,
            names.get(item.agent.as_str()).copied().unwrap_or_default(),
            item.id,
            me,
            hide(&item.text),
            item.status,
            board,
            owner,
            owner_name,
            item.goal,
            goal_text,
            item.created,
            item.updated,
            waits.kind,
            waits.key,
            waits.text,
            waits.link,
            if item.status == "blocked" { hide(&item.blocked_on) } else { String::new() },
            if item.status == "blocked" { item.blocked_since } else { None },
            format!("item:{}:{}", item.agent, item.id),
            waits_on_person,
            i64::try_from(asked.len()).unwrap_or(i64::MAX),
            asked.first().map(|request| hide(&request.title)),
            asked.first().map(|request| request.asked_ms),
            i64::try_from(landed.len()).unwrap_or(i64::MAX),
            landed.first().map(|commit| commit.hash.clone()),
            landed.first().map(|commit| hide(&commit.message)),
            landed.first().map(|commit| commit.at_ms),
        ])?;
    }
    // Who asked or landed outside the project isn't named; what they asked
    // or landed for the project's item is the project's, as its history is.
    let named = |agent: &str| match names.get(agent) {
        Some(name) => (agent.to_owned(), (*name).to_owned()),
        None => (String::new(), NOT_SHARED.to_owned()),
    };
    let mut insert = db.prepare("INSERT INTO temp.requests VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)")?;
    for item in &items {
        let me = format!("{}#{}", item.agent, item.id);
        for request in scope.requests.get(&me).into_iter().flatten() {
            let (asker, asker_name) = named(&request.asker);
            insert.execute(params![
                item.agent,
                item.id,
                me,
                request.kind,
                request.id,
                asker,
                asker_name,
                hide(&request.title),
                request.asked_ms,
                request.steps_done,
                request.steps_total,
            ])?;
        }
    }
    let mut insert = db.prepare("INSERT INTO temp.landed VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)")?;
    for item in &items {
        let me = format!("{}#{}", item.agent, item.id);
        for commit in scope.landed.get(&me).into_iter().flatten() {
            let (by, by_name) = named(&commit.by);
            insert.execute(params![item.agent, item.id, me, commit.hash, hide(&commit.message), commit.onto, by, by_name, commit.at_ms])?;
        }
    }
    let mut insert = db.prepare("INSERT INTO temp.goals VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
    for ((agent, id), (text, status, created, updated)) in &goals {
        insert.execute(params![agent, id, hide(text), status, created, updated])?;
    }
    let mut insert = db.prepare("INSERT INTO temp.transitions VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)")?;
    for (agent, _) in &scope.agents {
        let mut read = db.prepare("SELECT seq, item, time, actor, kind, value FROM main.checklist_events WHERE agent = ?1 ORDER BY seq")?;
        let found = read.query_map(params![agent], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })?;
        for event in found {
            let (seq, item, time, actor, kind, value) = event?;
            let (actor, actor_name) = match names.get(actor.as_str()) {
                _ if actor.is_empty() => (String::new(), scope.person.clone()),
                Some(name) => (actor.clone(), (*name).to_owned()),
                None => (String::new(), NOT_SHARED.to_owned()),
            };
            // An owner outside the project isn't named.
            let value = match kind.as_str() {
                "owner" if !value.is_empty() && !names.contains_key(value.as_str()) => NOT_SHARED.to_owned(),
                _ => hide(&value),
            };
            insert.execute(params![seq, agent, item, time, actor, actor_name, kind, value])?;
        }
    }
    Ok(())
}

/// What a blocked item waits on, as the board shows it.
struct Waits {
    kind: String,
    /// The exact key to group by: one item or agent in the project, shared
    /// by all that wait on it; anything else unique to the item waiting.
    key: String,
    text: String,
    link: Option<String>,
}

fn waits_on(
    item: &Item,
    me: &str,
    names: &HashMap<&str, &str>,
    texts: &HashMap<(String, i64), String>,
    hide: &dyn Fn(&str) -> String,
) -> Waits {
    let unique = |prefix: &str, text: String| Waits { kind: item.blocked_kind.clone(), key: format!("{prefix}:{me}"), text, link: None };
    if item.status != "blocked" {
        return Waits { kind: String::new(), key: String::new(), text: String::new(), link: None };
    }
    let hidden = || unique("hidden", NOT_SHARED.to_owned());
    match item.blocked_kind.as_str() {
        "item" => {
            let Some((agent, id)) = item.blocked_ref.split_once('#') else { return hidden() };
            let Ok(id) = id.parse::<i64>() else { return hidden() };
            match texts.get(&(agent.to_owned(), id)) {
                Some(text) if names.contains_key(agent) => Waits {
                    kind: item.blocked_kind.clone(),
                    key: format!("{agent}#{id}"),
                    text: hide(text),
                    link: Some(format!("item:{agent}:{id}")),
                },
                _ => hidden(),
            }
        }
        "agent" => match names.get(item.blocked_ref.as_str()) {
            Some(name) => Waits {
                kind: item.blocked_kind.clone(),
                key: format!("agent:{}", item.blocked_ref),
                text: (*name).to_owned(),
                link: Some(format!("agent:{}", item.blocked_ref)),
            },
            None => hidden(),
        },
        "person_decision" | "person_action" => unique("person", hide(&item.blocked_on)),
        "external" => unique("external", hide(&item.blocked_on)),
        _ => unique("other", hide(&item.blocked_on)),
    }
}

// ---- The notice ----

/// What the open views of apps given a project's checklists last read:
/// each surface's app, the projects it was given, and their checklists'
/// last change (the highest event's seq), when it was last told.
#[derive(Default)]
pub(crate) struct Watch {
    state: Mutex<WatchState>,
}

#[derive(Default)]
struct WatchState {
    running: bool,
    /// By surface: what it was last told of.
    told: HashMap<String, Seen>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Seen {
    app: String,
    given: BTreeSet<String>,
    revisions: BTreeMap<String, Revision>,
}

/// A project's checklists as of a look: their items' and their goals'
/// highest event's seq (each counts on its own), the agents in it (one
/// moved in or out changes what it reads too), and the requests and commits
/// about its items (each request's kind, id and steps done; each commit's
/// hash).
type Revision = (i64, i64, Vec<String>, Vec<String>);

impl Watch {
    fn state(&self) -> std::sync::MutexGuard<'_, WatchState> {
        crate::locking::lock(&self.state)
    }
}

/// How long changes close together wait, to be one notice.
const COALESCE: Duration = Duration::from_millis(250);

/// The surfaces open now of apps that ask for checklists: (surface, app).
fn open_surfaces(factory: &Factory) -> Vec<(String, String)> {
    let asking: BTreeSet<String> = factory
        .lock()
        .config
        .apps
        .iter()
        .filter(|app| {
            factory.apps.manifest(&app.id).is_some_and(|manifest| manifest.data.iter().any(|data| data.kind == super::bundle::CHECKLIST))
        })
        .map(|app| app.id.clone())
        .collect();
    if asking.is_empty() {
        return Vec::new();
    }
    super::surfaces::open_of(factory).into_iter().filter(|(_, app)| asking.contains(app)).collect()
}

/// The highest checklist or goal event's seq of each project's agents, who
/// they are, and the requests and commits about their items.
fn revisions(factory: &Factory, projects: &BTreeSet<String>) -> BTreeMap<String, Revision> {
    let config = factory.lock().config.clone();
    let mut out = BTreeMap::new();
    for project in projects {
        let agents = agents_in(&config, project);
        let (mut items, mut goals) = (0i64, 0i64);
        {
            let db = factory.store.db();
            let highest = |sql: &str, agent: &str| db.query_row(sql, params![agent], |row| row.get::<_, i64>(0)).unwrap_or(0);
            for (agent, _) in &agents {
                items = items.max(highest("SELECT coalesce(max(seq), 0) FROM checklist_events WHERE agent = ?1", agent));
                goals = goals.max(highest("SELECT coalesce(max(seq), 0) FROM checklist_goal_events WHERE agent = ?1", agent));
            }
        }
        // Read with factory.db free: the team's requests take it again.
        let (requests, landed) = about_items(factory, &agents);
        let mut about: Vec<String> = requests
            .iter()
            .flat_map(|(key, asked)| {
                asked.iter().map(move |request| format!("{key} {} {} {}", request.kind, request.id, request.steps_done))
            })
            .chain(landed.iter().flat_map(|(key, commits)| commits.iter().map(move |commit| format!("{key} landed {}", commit.hash))))
            .collect();
        about.sort();
        out.insert(project.clone(), (items, goals, agents.into_iter().map(|(id, _)| id).collect(), about));
    }
    out
}

/// Looks once: each open surface whose app's projects or their checklists
/// changed since it was last told is told now; surfaces gone are forgotten.
fn look(factory: &Arc<Factory>) {
    let open = open_surfaces(factory);
    let given_of = |app: &str| -> BTreeSet<String> {
        factory
            .lock()
            .config
            .apps
            .iter()
            .find(|installed| installed.id == app)
            .map(|installed| installed.sources.iter().filter(|id| project_of(id).is_some()).cloned().collect())
            .unwrap_or_default()
    };
    let mut now: Vec<(String, Seen)> = Vec::new();
    let mut projects = BTreeSet::new();
    for (surface, app) in &open {
        let given = given_of(app);
        projects.extend(given.iter().filter_map(|id| project_of(id)).map(str::to_owned));
        now.push((surface.clone(), Seen { app: app.clone(), given, revisions: BTreeMap::new() }));
    }
    let revisions = if projects.is_empty() { BTreeMap::new() } else { revisions(factory, &projects) };
    let mut tell = Vec::new();
    {
        let mut state = factory.apps.board.state();
        let mut told = HashMap::new();
        for (surface, mut seen) in now {
            seen.revisions = seen
                .given
                .iter()
                .filter_map(|id| project_of(id))
                .filter_map(|project| revisions.get(project).map(|revision| (project.to_owned(), revision.clone())))
                .collect();
            match state.told.get(&surface) {
                // Opened since the last look: it reads afresh by itself.
                None => {}
                Some(before) if *before == seen => {}
                Some(_) => tell.push((surface.clone(), seen.app.clone())),
            }
            told.insert(surface, seen);
        }
        state.told = told;
    }
    for (surface, app) in tell {
        super::surfaces::notify(factory, &app, &surface, CHANGED);
    }
}

/// Watches while it's needed: started by a view opening, it waits on the
/// Workspace's changes (no timer), looks at most every `COALESCE`, and ends
/// once no view of an app that asks for checklists is open.
pub(crate) fn watch(factory: &Arc<Factory>) {
    // A view just opened is measured now, so a change after it opened is
    // told even when it's the watcher's first wake.
    look(factory);
    {
        let mut state = factory.apps.board.state();
        if state.running {
            return;
        }
        state.running = true;
    }
    let weak: Weak<Factory> = Arc::downgrade(factory);
    let mut changes = factory.activity();
    tokio::spawn(async move {
        loop {
            let Some(factory) = weak.upgrade() else { return };
            look(&factory);
            drop(factory);
            if changes.changed().await.is_err() {
                return;
            }
            tokio::time::sleep(COALESCE).await;
            changes.borrow_and_update();
            let Some(factory) = weak.upgrade() else { return };
            // Checked under the watch's lock, so a view opening meanwhile
            // either finds this still running or starts a new one.
            let mut state = factory.apps.board.state();
            if open_surfaces(&factory).is_empty() {
                state.told.clear();
                state.running = false;
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_names_one_project() {
        assert_eq!(project_of("checklist:web"), Some("web"));
        assert_eq!(project_of("checklist:"), None);
        assert_eq!(project_of("activity"), None);
    }
}
