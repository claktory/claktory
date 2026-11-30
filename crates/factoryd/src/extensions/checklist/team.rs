//! Team status (card 666, ux/team-status.md): where a lead's whole team's
//! work stands, read from the checklists themselves. A team is the agents a
//! lead leads, directly or through others, and itself. What its items show
//! besides their own fields: the requests about them waiting for the
//! person, with a procedure's steps done, and the commits that landed for
//! them. The team's checklist comes in bands (waiting on the person, in
//! progress, blocked grouped by what each waits on, open, parked, done),
//! each paged, for checklist_list's `agent: "team"` and GetTeamChecklist.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use factory_agent::ToolResult;
use factory_protocol::v1;
use rusqlite::{OptionalExtension, params};
use serde_json::json;

use super::{Card, Item, Query, Status, Wait, item_key, line, name_of, owning, query, seq_of, text_of};
use crate::config::Config;
use crate::factory::{Factory, Inner, RequestError};
use crate::transcript::now_ms;

/// The migration that kept the commits that landed for checklist items
/// (tree_land's item, checklist_update's landed): by item, each once.
pub(crate) const LANDED: &str = "
CREATE TABLE checklist_landed (
    agent TEXT NOT NULL,
    item INTEGER NOT NULL,
    -- The commit's full hash, its subject line, the branch it landed on
    -- ('' when not said) and the main checkout it landed in.
    hash TEXT NOT NULL,
    message TEXT NOT NULL,
    onto TEXT NOT NULL,
    repo TEXT NOT NULL,
    -- The agent that landed it.
    by_agent TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (agent, item, hash)
);
";

/// A band's first page in the app, and in checklist_list.
const PAGE: usize = 20;
const GROUP_PAGE: usize = 10;
const TOOL_PAGE: usize = 10;
/// The items a blocker group shows before it's paged.
const GROUP_ITEMS: usize = 5;
/// The most a page holds.
const PAGE_MOST: usize = 500;
/// The open items checklist_list names on its one line.
const OPEN_NAMED: usize = 5;

/// `lead`'s team: itself first, then the agents it leads, directly or
/// through others, in the sidebar's order. None when it leads no one.
pub(crate) fn of(config: &Config, lead: &str) -> Option<Vec<String>> {
    let lead_config = config.agent(lead)?;
    let led: Vec<String> = config.agents.iter().filter(|agent| config.leads(lead_config, agent)).map(|agent| agent.id.clone()).collect();
    if led.is_empty() {
        return None;
    }
    Some(std::iter::once(lead.to_owned()).chain(led).collect())
}

/// The requests waiting for the person, by the item each is about
/// ("agent#12"), and those about none.
#[derive(Default)]
pub(crate) struct Requests {
    pub by_item: HashMap<String, Vec<v1::ItemRequest>>,
    pub unlinked: Vec<v1::ItemRequest>,
}

impl Requests {
    pub(crate) fn of(&self, key: &str) -> &[v1::ItemRequest] {
        self.by_item.get(key).map_or(&[], Vec::as_slice)
    }
}

/// Every request waiting for the person, of `agents` (all with None): its
/// questions, requests for secrets and proposals, each with the item it's
/// about, oldest first. `inner`, when given, finds each card's seq in its
/// asker's conversation.
pub(crate) fn requests(factory: &Factory, inner: Option<&Inner>, agents: Option<&HashSet<String>>) -> Requests {
    let hide = factory.redaction.current();
    let hide = |text: &str| hide.redact(text).into_owned();
    let asked_by = |agent: &str| agents.is_none_or(|agents| agents.contains(agent));
    let seq = |asker: &str, card: &Card| {
        let transcript = inner.and_then(|inner| inner.agents.get(asker)).and_then(|runtime| runtime.transcript.as_ref());
        transcript.and_then(|transcript| seq_of(transcript, card)).unwrap_or_default()
    };
    let mut found: Vec<(String, v1::ItemRequest)> = Vec::new();
    let db = factory.store.db();
    // Questions and procedures: the item is the ask's own.
    let asks: Vec<(i64, String, String, i64, String, Option<String>)> = crate::store::query(
        &db,
        "SELECT id, agent, title, created, item, steps FROM asks WHERE state = 'pending' ORDER BY created, id",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)),
    )
    .unwrap_or_else(|error| {
        tracing::error!(%error, "could not read the questions waiting");
        Vec::new()
    });
    for (id, asker, title, created, item, steps) in asks {
        if !asked_by(&asker) {
            continue;
        }
        let steps: Vec<serde_json::Value> = steps.and_then(|steps| serde_json::from_str(&steps).ok()).unwrap_or_default();
        let done = steps.iter().filter(|step| step["state"] == "done").count();
        let request = v1::ItemRequest {
            kind: if steps.is_empty() { "question" } else { "steps" }.to_owned(),
            id: id.to_string(),
            title: hide(&title),
            asked_ms: created,
            steps_done: u32::try_from(done).unwrap_or(u32::MAX),
            steps_total: u32::try_from(steps.len()).unwrap_or(u32::MAX),
            seq: seq(&asker, &Card::Ask(id)),
            asker,
        };
        found.push((item, request));
    }
    // Secrets and proposals: their item is in card_items.
    let links: HashMap<(String, String), String> =
        crate::store::query(&db, "SELECT kind, card, item FROM card_items", [], crate::store::row3)
            .unwrap_or_default()
            .into_iter()
            .map(|(kind, card, item)| ((kind, card), item))
            .collect();
    let linked = |kind: &str, card: &str| links.get(&(kind.to_owned(), card.to_owned())).cloned().unwrap_or_default();
    let proposals: Vec<(i64, String, String, String, i64)> = crate::store::query(
        &db,
        "SELECT id, agent, title, text, created FROM proposals WHERE state = 'pending' ORDER BY created, id",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
    )
    .unwrap_or_default();
    drop(db);
    for (id, asker, title, text, created) in proposals {
        if !asked_by(&asker) {
            continue;
        }
        let title = if title.trim().is_empty() { text.lines().next().unwrap_or_default().to_owned() } else { title };
        let request = v1::ItemRequest {
            kind: "proposal".to_owned(),
            id: id.to_string(),
            title: hide(&title),
            asked_ms: created,
            seq: seq(&asker, &Card::Proposal(id)),
            asker,
            ..Default::default()
        };
        found.push((linked("proposal", &id.to_string()), request));
    }
    for (request, made, _) in factory.vault.waiting_since().unwrap_or_default() {
        if !asked_by(&request.agent_id) {
            continue;
        }
        let name = request.new_secret.as_ref().map(|secret| secret.name.clone()).filter(|name| !name.is_empty());
        let name = name.unwrap_or_else(|| request.secret_name.clone());
        let item = linked("secret", &request.id);
        found.push((
            item,
            v1::ItemRequest {
                kind: "secret".to_owned(),
                title: hide(&name),
                asked_ms: made,
                seq: seq(&request.agent_id, &Card::Secret(request.id.clone())),
                id: request.id,
                asker: request.agent_id,
                ..Default::default()
            },
        ));
    }
    found.sort_by_key(|(_, request)| request.asked_ms);
    let mut requests = Requests::default();
    for (item, request) in found {
        if item.is_empty() {
            requests.unlinked.push(request);
        } else {
            requests.by_item.entry(item).or_default().push(request);
        }
    }
    requests
}

/// The commits that landed for items, by item ("agent#12"), newest first:
/// `agent`'s items, or every agent's with None.
pub(crate) fn landed(factory: &Factory, agent: Option<&str>) -> HashMap<String, Vec<v1::Landed>> {
    let db = factory.store.db();
    let rows: Vec<(String, u32, v1::Landed)> = crate::store::query(
        &db,
        "SELECT agent, item, hash, message, onto, by_agent, at FROM checklist_landed WHERE ?1 IS NULL OR agent = ?1 ORDER BY at DESC, rowid DESC",
        [agent],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                v1::Landed { hash: row.get(2)?, message: row.get(3)?, onto: row.get(4)?, by: row.get(5)?, at_ms: row.get(6)? },
            ))
        },
    )
    .unwrap_or_else(|error| {
        tracing::error!(%error, "could not read what landed for checklist items");
        Vec::new()
    });
    let mut landed: HashMap<String, Vec<v1::Landed>> = HashMap::new();
    for (agent, item, commit) in rows {
        landed.entry(item_key(&agent, item)).or_default().push(commit);
    }
    landed
}

/// A commit that landed, for an item (`record_landed`).
pub(crate) struct Landed {
    /// The full hash (7 to 64 hexadecimal characters).
    pub hash: String,
    /// Its subject line.
    pub message: String,
    /// The branch it landed on; empty when not said.
    pub onto: String,
    /// The main checkout it landed in; empty when not said.
    pub repo: String,
    pub at_ms: i64,
}

/// How `viewer` refers to item `key`: "#12" on its own checklist,
/// "Ana#12" on another's.
pub(crate) fn reference(factory: &Factory, viewer: &str, key: &str) -> String {
    match key.rsplit_once('#') {
        Some((list, id)) if list == viewer => format!("#{id}"),
        Some((list, id)) => format!("{}#{id}", name_of(factory, list)),
        None => key.to_owned(),
    }
}

/// Whether `agent` may update item `key`: one on its own checklist, or one
/// on another's assigned to it. Err says why not, in checklist_update's
/// words; Ok gives the item's owner.
pub(crate) fn may_update(factory: &Factory, agent: &str, key: &str) -> Result<String, String> {
    let (list, id) = key.rsplit_once('#').ok_or_else(|| format!("\"{key}\" isn't an item"))?;
    let id: u32 = id.parse().map_err(|_| format!("\"{key}\" isn't an item"))?;
    let owner: Option<String> = factory
        .store
        .db()
        .query_row("SELECT owner FROM checklist_items WHERE agent = ?1 AND id = ?2", params![list, id], |row| row.get(0))
        .optional()
        .map_err(super::failed)?;
    let Some(owner) = owner else { return Err(format!("No item #{id} on {}'s checklist.", name_of(factory, list))) };
    if list != agent && owner != agent {
        return Err(format!(
            "{} is on {}'s checklist and isn't assigned to you, so you can't update it.",
            reference(factory, agent, key),
            name_of(factory, list)
        ));
    }
    Ok(owner)
}

/// Records that `landed` landed for item `key` ("agent#12"), as `by` did
/// it: in the item's log too ("Landed a71c0e2 on main: …"). The same
/// commit again is kept once. Ok is the item as `by` refers to it; Err,
/// why not, in checklist_update's words.
pub(crate) fn record_landed(factory: &Arc<Factory>, by: &str, key: &str, landed: Landed) -> Result<String, String> {
    may_update(factory, by, key)?;
    let hash = landed.hash.trim().to_ascii_lowercase();
    if !(7..=64).contains(&hash.len()) || !hash.chars().all(|character| character.is_ascii_hexdigit()) {
        return Err(format!("landed: \"{}\" isn't a commit's hash (7 to 64 hexadecimal characters)", landed.hash.trim()));
    }
    let message = factory.redaction_for(by).redact(landed.message.lines().next().unwrap_or_default().trim());
    let onto = landed.onto.trim().to_owned();
    let (list, id) = key.rsplit_once('#').unwrap_or_default();
    let id: u32 = id.parse().unwrap_or_default();
    let mut db = factory.store.db();
    let transaction = db.transaction().map_err(super::failed)?;
    let added = transaction
        .execute(
            "INSERT OR IGNORE INTO checklist_landed (agent, item, hash, message, onto, repo, by_agent, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![list, id, hash, message, onto, landed.repo, by, landed.at_ms],
        )
        .map_err(super::failed)?;
    if added > 0 {
        let short = &hash[..7];
        let on = if onto.is_empty() { String::new() } else { format!(" on {onto}") };
        let said = if message.is_empty() { format!("Landed {short}{on}") } else { format!("Landed {short}{on}: {message}") };
        super::record(&transaction, list, id, now_ms(), by, "landed", &said).map_err(super::failed)?;
        transaction
            .execute("UPDATE checklist_items SET updated = ?3 WHERE agent = ?1 AND id = ?2", params![list, id, now_ms()])
            .map_err(super::failed)?;
    }
    transaction.commit().map_err(super::failed)?;
    drop(db);
    if added > 0 {
        factory.refresh_view(list);
    }
    Ok(reference(factory, by, key))
}

/// The items `agent` works on now: its own in progress (unassigned or its
/// own) and those on others' checklists assigned to it, oldest first.
/// Each item's key and words.
pub(crate) fn in_progress(factory: &Factory, agent: &str) -> Vec<(String, String)> {
    crate::store::query(
        &factory.store.db(),
        "SELECT agent, id, text FROM checklist_items WHERE status = 'in_progress' AND ((agent = ?1 AND owner IN ('', ?1)) OR owner = ?1)
         ORDER BY created, agent, id",
        [agent],
        crate::store::row3,
    )
    .unwrap_or_default()
    .into_iter()
    .map(|(list, id, text): (String, u32, String)| (item_key(&list, id), text))
    .collect()
}

/// What an agent is on now (agents_status).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Current {
    /// Its first item in progress (`in_progress`), and how many more.
    Item { key: String, words: String, more: usize },
    /// None in progress: its oldest blocked item, what it waits on (the
    /// person's name, an agent's, an item as it refers to it, or the words),
    /// the first request about it waiting for the person ("request #285"),
    /// and since when.
    Waits { key: String, words: String, on: String, request: Option<String>, since_ms: i64 },
    /// Neither.
    None,
}

/// An item blocked: whose list, its id and words, what it waits on (kind,
/// key and words) and since when.
type Blocked = (String, u32, String, String, String, String, Option<i64>);

pub(crate) fn current(factory: &Factory, agent: &str) -> Current {
    let working = in_progress(factory, agent);
    if let Some((key, words)) = working.first() {
        return Current::Item { key: key.clone(), words: words.clone(), more: working.len() - 1 };
    }
    let blocked: Option<Blocked> = factory
        .store
        .db()
        .query_row(
            "SELECT agent, id, text, blocked_kind, blocked_ref, blocked_on, blocked_since FROM checklist_items
             WHERE status = 'blocked' AND ((agent = ?1 AND owner IN ('', ?1)) OR owner = ?1) ORDER BY blocked_since, created LIMIT 1",
            [agent],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((list, id, words, kind, wait_ref, blocked_on, since)) = blocked else { return Current::None };
    let key = item_key(&list, id);
    let on = match Wait::read(&kind) {
        Wait::PersonDecision | Wait::PersonAction => factory.lock().config.person().to_owned(),
        Wait::Agent => name_of(factory, &wait_ref),
        Wait::Item => reference(factory, agent, &wait_ref),
        Wait::External | Wait::Untyped => blocked_on,
    };
    let request = requests(factory, None, Some(&HashSet::from([agent.to_owned()])))
        .by_item
        .remove(&key)
        .and_then(|found| found.into_iter().next())
        .map(|request| format!("request #{}", request.id));
    Current::Waits { key, words, on, request, since_ms: since.unwrap_or_default() }
}

/// Puts `agent`'s request `card` on item `key` ("agent#12"), after the
/// fact (ask_update's item). The caller checks the item first
/// (`item_for`).
pub(crate) fn tie_card(factory: &Factory, agent: &str, card: &Card, key: &str) -> Result<(), String> {
    match card {
        Card::Ask(id) => {
            let changed = factory
                .store
                .db()
                .execute("UPDATE asks SET item = ?3 WHERE id = ?1 AND agent = ?2", params![id, agent, key])
                .map_err(super::failed)?;
            if changed == 0 {
                return Err(format!("You have no question {id}."));
            }
        }
        Card::Secret(_) | Card::Proposal(_) => super::link(&factory.store, card, agent, key),
    }
    // Its checklist shows it, and Needs you shows the item.
    factory.refresh_view(key.rsplit_once('#').map_or(agent, |(list, _)| list));
    Ok(())
}

/// An item of the team's, with whose checklist it's on.
struct Entry {
    list: String,
    item: Item,
}

impl Entry {
    fn key(&self) -> String {
        item_key(&self.list, self.item.id)
    }
}

/// The team's bands, each in its order.
#[derive(Default)]
struct Bands {
    waiting: Vec<Entry>,
    in_progress: Vec<Entry>,
    /// By what they wait on, the group holding up the most first.
    blocked: Vec<(GroupKey, Vec<Entry>)>,
    open: Vec<Entry>,
    parked: Vec<Entry>,
    done: Vec<Entry>,
    done_today: usize,
    done_week: usize,
}

/// What a group of blocked items waits on: its kind, and its key (an
/// item's "agent#12", an agent's id, or the exact words: `words`).
#[derive(Clone, PartialEq, Eq, Hash)]
struct GroupKey {
    wait: Wait,
    key: String,
    words: bool,
}

/// What words groups' keys are made with, this run.
static WORDS_KEY: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();

impl GroupKey {
    /// The key as devices get it, and send back to page the group: an
    /// item's or an agent's as it is; for words, "words:" and the first 16
    /// hex digits of their HMAC-SHA-256 under a key made at each start
    /// ([WORDS_KEY]), which tells groups apart and holds none of the words,
    /// so no value from the vault in them reaches a device, not even a
    /// short one guessed against a known hash. A page asked for with a key
    /// from before a restart finds nothing, and the app asks again.
    fn shown(&self) -> String {
        use hmac::{Hmac, KeyInit, Mac};
        use sha2::Sha256;
        if !self.words {
            return self.key.clone();
        }
        let key = WORDS_KEY.get_or_init(|| {
            let mut key = [0_u8; 32];
            getrandom::fill(&mut key).expect("the system's random source");
            key
        });
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("any key length");
        mac.update(self.key.as_bytes());
        let digest = crate::encoding::hex(&mac.finalize().into_bytes());
        format!("words:{}", &digest[..16])
    }
}

fn group_of(item: &Item) -> GroupKey {
    match item.wait {
        Wait::Item | Wait::Agent if !item.wait_ref.is_empty() => GroupKey { wait: item.wait, key: item.wait_ref.clone(), words: false },
        wait => GroupKey { wait, key: item.blocked_on.clone(), words: true },
    }
}

/// The team's items, in bands: those narrowed by `q` (words in the text)
/// and `owner` (an agent id).
fn bands(factory: &Factory, team: &[String], requests: &Requests, q: Option<&str>, owner: Option<&str>) -> Result<Bands, String> {
    let mut entries = Vec::new();
    for list in team {
        let (items, _) =
            query(&factory.store, &Query { agent: list, statuses: None, owner, text: q, ..Query::default() }).map_err(super::failed)?;
        entries.extend(items.into_iter().filter(|item| item.status != Status::Dropped).map(|item| Entry { list: list.clone(), item }));
    }
    let (midnight, now) = {
        let db = factory.store.db();
        let midnight: i64 = db
            .query_row("SELECT CAST(strftime('%s', 'now', 'localtime', 'start of day', 'utc') AS INTEGER) * 1000", [], |row| row.get(0))
            .map_err(super::failed)?;
        (midnight, now_ms())
    };
    let week = now - 7 * 24 * 3_600_000;
    let mut bands = Bands::default();
    let mut groups: HashMap<GroupKey, Vec<Entry>> = HashMap::new();
    for entry in entries {
        match entry.item.status {
            Status::Blocked if entry.item.wait.is_person() => bands.waiting.push(entry),
            Status::Blocked => groups.entry(group_of(&entry.item)).or_default().push(entry),
            Status::InProgress => bands.in_progress.push(entry),
            Status::Open => bands.open.push(entry),
            Status::Parked => bands.parked.push(entry),
            Status::Done => {
                bands.done_today += usize::from(entry.item.updated >= midnight);
                bands.done_week += usize::from(entry.item.updated >= week);
                bands.done.push(entry);
            }
            Status::Dropped => {}
        }
    }
    // Asked about first, the oldest asked first; then the oldest blocked.
    let asked = |entry: &Entry| requests.of(&entry.key()).iter().map(|request| request.asked_ms).min();
    bands
        .waiting
        .sort_by_key(|entry| (asked(entry).is_none(), asked(entry).unwrap_or_default(), entry.item.blocked_since.unwrap_or_default()));
    bands.in_progress.sort_by_key(|entry| std::cmp::Reverse(entry.item.updated));
    bands.open.sort_by_key(|entry| entry.item.created);
    bands.parked.sort_by_key(|entry| entry.item.created);
    bands.done.sort_by_key(|entry| std::cmp::Reverse(entry.item.updated));
    let mut blocked: Vec<(GroupKey, Vec<Entry>)> = groups
        .into_iter()
        .map(|(key, mut entries)| {
            entries.sort_by_key(|entry| (entry.item.blocked_since.unwrap_or_default(), entry.item.created));
            (key, entries)
        })
        .collect();
    let oldest = |entries: &[Entry]| entries.first().and_then(|entry| entry.item.blocked_since).unwrap_or_default();
    blocked.sort_by(|(a_key, a), (b_key, b)| b.len().cmp(&a.len()).then(oldest(a).cmp(&oldest(b))).then(a_key.key.cmp(&b_key.key)));
    bands.blocked = blocked;
    Ok(bands)
}

/// GetTeamChecklist: a page of the lead's team's checklist.
pub(crate) fn get(factory: &Factory, request: &v1::GetTeamChecklist) -> Result<v1::TeamChecklist, RequestError> {
    let lead = request.agent_id.trim();
    factory.known_agent(lead)?;
    // The lock goes before the name is read, which takes it again.
    let team = of(&factory.lock().config, lead);
    let team =
        team.ok_or_else(|| RequestError::Checklist(format!("{} leads no one, so its checklist has no team.", name_of(factory, lead))))?;
    let owner = Some(request.owner.trim()).filter(|owner| !owner.is_empty());
    let q = Some(request.q.trim()).filter(|q| !q.is_empty());
    let members: HashSet<String> = team.iter().cloned().collect();
    let landed = landed(factory, None);
    let (requests, bands) = {
        let inner = factory.lock();
        let requests = requests(factory, Some(&inner), Some(&members));
        drop(inner);
        let bands = bands(factory, &team, &requests, q, owner).map_err(RequestError::Checklist)?;
        (requests, bands)
    };
    let hide = factory.redaction.current();
    let hide = |text: &str| hide.redact(text).into_owned();
    let names: std::collections::HashMap<String, String> =
        factory.lock().config.agents.iter().map(|agent| (agent.id.clone(), agent.name.clone())).collect();
    let name = |id: &str| names.get(id).cloned().unwrap_or_else(|| id.to_owned());
    let shown = |entry: &Entry| {
        super::shown_item(factory, &entry.list, &entry.item, &hide, &name, requests.of(&entry.key()), landed.get(&entry.key()))
    };
    let offset = request.offset as usize;
    let band = request.band.trim();
    let page = |default: usize| match request.limit {
        0 => default,
        limit => (limit as usize).min(PAGE_MOST),
    };
    // A band asked for alone starts at `offset`.
    let rows = |entries: &[Entry], alone: bool| -> Vec<v1::ChecklistItem> {
        entries.iter().skip(if alone { offset } else { 0 }).take(page(PAGE)).map(&shown).collect()
    };
    let group = |key: &GroupKey, entries: &[Entry], from: usize, most: usize| -> v1::BlockerGroup {
        let mut group = v1::BlockerGroup {
            kind: key.wait.proto().into(),
            key: key.shown(),
            holding: u32::try_from(entries.len()).unwrap_or(u32::MAX),
            items: entries.iter().skip(from).take(most).map(&shown).collect(),
            retry_at_ms: entries.iter().filter_map(|entry| entry.item.retry_at).min().unwrap_or_default(),
            ..Default::default()
        };
        match key.wait {
            _ if key.words => group.text = hide(&key.key),
            Wait::Item => {
                let (text, owner, status) = blocker(factory, &key.key);
                group.text = hide(&text);
                group.owner = owner;
                group.status = status.into();
            }
            Wait::Agent => group.text = name_of(factory, &key.key),
            _ => group.text = hide(&key.key),
        }
        group
    };
    let mut answer = v1::TeamChecklist {
        agent_id: lead.to_owned(),
        agents: u32::try_from(team.len()).unwrap_or(u32::MAX),
        counts: Some(v1::TeamCounts {
            waiting: count(bands.waiting.len()),
            in_progress: count(bands.in_progress.len()),
            blocked: count(bands.blocked.iter().map(|(_, entries)| entries.len()).sum()),
            open: count(bands.open.len()),
            parked: count(bands.parked.len()),
            done_today: count(bands.done_today),
            done_week: count(bands.done_week),
            blocker_groups: count(bands.blocked.len()),
            unlinked: count(requests.unlinked.len()),
        }),
        unlinked: requests.unlinked.clone(),
        band: band.to_owned(),
        offset: request.offset,
        ..Default::default()
    };
    let every = band.is_empty();
    if every || band == "waiting" {
        answer.waiting = rows(&bands.waiting, !every);
    }
    if every || band == "in_progress" {
        answer.in_progress = rows(&bands.in_progress, !every);
    }
    if every || band == "open" {
        answer.open = rows(&bands.open, !every);
    }
    if every || band == "parked" {
        answer.parked = rows(&bands.parked, !every);
    }
    if every || band == "done" {
        answer.done = rows(&bands.done, !every);
    }
    if every || band == "blocked" {
        let wanted = request.group.trim();
        if band == "blocked" && !wanted.is_empty() {
            let found = bands.blocked.iter().find(|(key, _)| key.shown() == wanted);
            let Some((key, entries)) = found else {
                return Err(RequestError::Checklist("Nothing in Blocked waits on that any more.".to_owned()));
            };
            answer.blocked = vec![group(key, entries, offset, page(PAGE))];
        } else {
            let from = if every { 0 } else { offset };
            answer.blocked =
                bands.blocked.iter().skip(from).take(page(GROUP_PAGE)).map(|(key, entries)| group(key, entries, 0, GROUP_ITEMS)).collect();
        }
    }
    if !every && !["waiting", "in_progress", "blocked", "open", "parked", "done"].contains(&band) {
        return Err(RequestError::Checklist(format!("There's no band \"{band}\": waiting, in_progress, blocked, open, parked or done.")));
    }
    Ok(answer)
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// An item waited on: its words, owner and status; its key's words when
/// it's gone.
fn blocker(factory: &Factory, key: &str) -> (String, String, v1::ChecklistStatus) {
    let (list, id) = key.rsplit_once('#').unwrap_or_default();
    let found: Option<(String, String, String)> = factory
        .store
        .db()
        .query_row("SELECT text, owner, status FROM checklist_items WHERE agent = ?1 AND id = ?2", params![list, id], crate::store::row3)
        .optional()
        .ok()
        .flatten();
    match found {
        Some((text, owner, status)) => (text, owner, Status::parse(&status).map_or(v1::ChecklistStatus::Unspecified, Status::proto)),
        None => (text_of(&factory.store, key).unwrap_or_else(|| key.to_owned()), String::new(), v1::ChecklistStatus::Unspecified),
    }
}

/// "4 d", "3 h", "12 min", "now": how long ago `since` was.
fn ago(since: i64, now: i64) -> String {
    let minutes = (now - since).max(0) / 60_000;
    match minutes {
        0 => "now".to_owned(),
        1..60 => format!("{minutes} min"),
        60..1440 => format!("{} h", minutes / 60),
        _ => format!("{} d", minutes / 1440),
    }
}

/// One request, as a line under its item.
fn request_line(factory: &Factory, request: &v1::ItemRequest, now: i64) -> String {
    let mut said = format!("request #{} by {}", request.id, name_of(factory, &request.asker));
    match request.kind.as_str() {
        "steps" => {
            let _ = write!(said, ", {} of {} steps done", request.steps_done, request.steps_total);
        }
        "secret" => said.push_str(", a secret"),
        "proposal" => said.push_str(", a proposal to Rivet"),
        _ => {}
    }
    let _ = write!(said, ", asked {} ago: {}", ago(request.asked_ms, now), request.title);
    said
}

/// The status checklist_list's `status` names, for the team's bands.
fn band_named(status: &str) -> Option<&'static str> {
    match status {
        "open" => Some("open"),
        "in_progress" => Some("in_progress"),
        "blocked" => Some("blocked"),
        "parked" => Some("parked"),
        "done" => Some("done"),
        _ => None,
    }
}

/// checklist_list with `agent: "team"`, from `caller`, the lead.
pub(super) fn list(
    factory: &Factory,
    caller: &str,
    status: Option<&str>,
    owner: Option<&str>,
    q: Option<&str>,
    limit: Option<usize>,
) -> Result<ToolResult, String> {
    let team = of(&factory.lock().config, caller).ok_or(
        "You lead no one, so you have no team: agent \"team\" reads the checklists of the agents you lead, directly or through others. Read your own without agent.",
    )?;
    let only = match status {
        None => None,
        Some(name) => Some(band_named(name).ok_or("With agent \"team\", status is open, in_progress, blocked, parked or done.")?),
    };
    let members: HashSet<String> = team.iter().cloned().collect();
    let requests = requests(factory, None, Some(&members));
    let landed = landed(factory, None);
    let bands = bands(factory, &team, &requests, q, owner)?;
    let person = factory.lock().config.person().to_owned();
    let now = now_ms();
    let most = limit.unwrap_or(TOOL_PAGE);
    let named = |entry: &Entry| {
        let prefix = if entry.list == caller { String::new() } else { name_of(factory, &entry.list) };
        format!("{prefix}{}", line(&entry.item))
    };
    let more = |left: usize, status: &str| format!("… {left} more (status {status} lists them all)");
    let blocked_count: usize = bands.blocked.iter().map(|(_, entries)| entries.len()).sum();
    let not_done = bands.waiting.len() + bands.in_progress.len() + blocked_count + bands.open.len();
    let mut lines = Vec::new();
    if only.is_none() {
        lines.push(format!(
            "{} agents, {not_done} items not done: {} wait on {person}, {} in progress, {blocked_count} blocked, {} open. Not listed: {} parked and {} done this week (status parked or done lists them).",
            team.len(),
            bands.waiting.len(),
            bands.in_progress.len(),
            bands.open.len(),
            bands.parked.len(),
            bands.done_week,
        ));
    }
    let show = |band: &str| only.is_none_or(|only| only == band);
    // An explicit status lists its band whole, up to `limit`.
    let cap = |len: usize| if only.is_some() { limit.unwrap_or(super::MAX_LIMIT) } else { most.min(len) };
    if only.is_none_or(|only| only == "blocked") {
        // Waiting on the person comes first: blocked, but never grouped.
        if !bands.waiting.is_empty() || !requests.unlinked.is_empty() {
            lines.push(format!("Waits on {person}:"));
            for entry in bands.waiting.iter().take(cap(bands.waiting.len())) {
                lines.push(named(entry));
                let asked = requests.of(&entry.key());
                if asked.is_empty() {
                    let asker = owning(&entry.list, &entry.item.owner);
                    lines.push(format!(
                        "  no request: {} hasn't asked, so it isn't in {person}'s Needs you. ask_person with item {} puts it there.",
                        name_of(factory, asker),
                        reference(factory, asker, &entry.key())
                    ));
                }
                for request in asked {
                    lines.push(format!("  {}", request_line(factory, request, now)));
                }
            }
            if bands.waiting.len() > most {
                lines.push(format!("… {} more waiting on {person}", bands.waiting.len() - most));
            }
            for request in &requests.unlinked {
                lines.push(format!("  on no item: {}", request_line(factory, request, now)));
            }
        }
    }
    if show("in_progress") && !bands.in_progress.is_empty() {
        lines.push("In progress, latest change first:".to_owned());
        let shown = cap(bands.in_progress.len());
        for entry in bands.in_progress.iter().take(shown) {
            lines.push(named(entry));
            if let Some(last) = landed.get(&entry.key()).and_then(|landed| landed.first()) {
                let on = if last.onto.is_empty() { String::new() } else { format!(" on {}", last.onto) };
                lines.push(format!("  landed {}{on} {} ago: {}", &last.hash[..7.min(last.hash.len())], ago(last.at_ms, now), last.message));
            }
        }
        if bands.in_progress.len() > shown {
            lines.push(more(bands.in_progress.len() - shown, "in_progress"));
        }
    }
    if show("blocked") && !bands.blocked.is_empty() {
        lines.push("Blocked, by what it waits on:".to_owned());
        let shown = cap(bands.blocked.len());
        for (key, entries) in bands.blocked.iter().take(shown) {
            let what = match key.wait {
                Wait::Item => {
                    let (text, owner, _) = blocker(factory, &key.key);
                    let owner = if owner.is_empty() { String::new() } else { format!(" ({owner})") };
                    format!("{} {text}{owner}", reference(factory, caller, &key.key))
                }
                Wait::Agent => format!("agent {}", name_of(factory, &key.key)),
                Wait::External => format!("outside: {}", key.key),
                _ if key.key.is_empty() => "nothing said".to_owned(),
                _ => key.key.clone(),
            };
            let soonest = entries.iter().filter_map(|entry| entry.item.retry_at).min();
            let again =
                soonest.map(|at| format!(", checked again {}", crate::extensions::monitors::when::local(at, now))).unwrap_or_default();
            let held: Vec<String> = entries.iter().map(|entry| reference(factory, caller, &entry.key())).collect();
            lines.push(format!("{what} holds up {}{again}: {}", entries.len(), held.join(", ")));
        }
        if bands.blocked.len() > shown {
            lines.push(format!("… {} more groups (status blocked lists them all)", bands.blocked.len() - shown));
        }
    }
    if show("open") && !bands.open.is_empty() {
        if only.is_some() {
            lines.extend(bands.open.iter().take(cap(bands.open.len())).map(named));
        } else {
            let first: Vec<String> = bands
                .open
                .iter()
                .take(OPEN_NAMED)
                .map(|entry| format!("{} {}", reference(factory, caller, &entry.key()), entry.item.text))
                .collect();
            let left = bands.open.len().saturating_sub(OPEN_NAMED);
            let tail = if left > 0 { format!("; {}", more(left, "open")) } else { String::new() };
            lines.push(format!("Open ({}): {}{tail}", bands.open.len(), first.join("; ")));
        }
    }
    if only == Some("parked") {
        lines.extend(bands.parked.iter().take(cap(bands.parked.len())).map(named));
    }
    if only == Some("done") {
        lines.extend(bands.done.iter().take(cap(bands.done.len())).map(named));
    }
    if lines.is_empty() {
        lines.push("No items match.".to_owned());
    }
    let details = json!({
        "agent": "team",
        "agents": team.len(),
        "waiting": bands.waiting.len(),
        "in_progress": bands.in_progress.len(),
        "blocked": blocked_count,
        "open": bands.open.len(),
        "unlinked": requests.unlinked.len(),
    });
    Ok(ToolResult::text(lines.join("\n"), details))
}

/// The items on other agents' checklists assigned to `agent` and not
/// done, one line each, as its own checklist_list begins.
pub(super) fn assigned(factory: &Factory, agent: &str) -> Vec<String> {
    let rows: Vec<(String, u32)> = crate::store::query(
        &factory.store.db(),
        "SELECT agent, id FROM checklist_items WHERE owner = ?1 AND agent != ?1 AND status IN ('open', 'in_progress', 'blocked', 'parked')
         ORDER BY agent, id",
        [agent],
        crate::store::row2,
    )
    .unwrap_or_default();
    let mut lines = Vec::new();
    let mut lists: Vec<String> = rows.iter().map(|(list, _)| list.clone()).collect();
    lists.dedup();
    for list in lists {
        let (items, _) = query(
            &factory.store,
            &Query { agent: &list, owner: Some(agent), statuses: Some(super::OUTSTANDING.to_vec()), ..Query::default() },
        )
        .unwrap_or_default();
        for item in items {
            lines.push(format!("Assigned to you on {}'s checklist: {}", name_of(factory, &list), line(&item)));
        }
    }
    lines
}
