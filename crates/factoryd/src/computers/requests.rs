//! Agents ask to add a computer (computers_add) or to place an agent on
//! one (computers_place), the Computers extension's tools: each opens a
//! card in the asker's conversation (`v1::ComputerRequest`) that does
//! exactly what it shows once the person approves it (DecideComputerRequest,
//! person only), and nothing before.
//!
//! - Who may ask: an agent with the extension (admin agents have it unless
//!   it's turned off). An admin agent may ask to place any agent but an
//!   admin; any other only itself or an agent of its own project. Admin
//!   agents never move. Moving an agent home needs no card.
//! - The card shows where the person's own ssh resolves the target, the
//!   keys and agent it would use, and the host's key, known or new
//!   (`super::hostkeys`); for a move, what goes with the agent and whether
//!   the computer contains its commands. A key that conflicts with one the
//!   person's known_hosts has makes no card.
//! - Its digest binds the approval to what it shows, with what it can't
//!   show (the agent as the incarnation it was, the computer's key, the
//!   host's whole key). At approval everything is worked out again: if
//!   anything differs, the card shows what it is now, with a new digest,
//!   and the approval is refused ("This changed since you read it").
//! - An agent that has read something from outside asks with a warning
//!   first, naming the computer; never over ssh to a host whose key isn't
//!   known.
//! - The join line goes only to the device that approved an add without
//!   ssh (ComputerJoin), never to the agent, its conversation or the card:
//!   the agent is told when it waits to join, then that it joined, or why
//!   not, with ssh's words cut of the code (`super::ssh`).
//! - One add waits per asker, and one move per asker and agent: asking
//!   again replaces the card waiting (REPLACED).

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use factory_agent::ToolResult;
use factory_protocol::v1::{self, ComputerRequestKind as Kind, ComputerRequestState as State};
use prost::Message as _;
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest as _, Sha256};

use super::hostkeys::{self, Status};
use crate::factory::{Factory, RequestError, host_event};
use crate::store::Store;
use crate::transcript::now_ms;

pub(crate) const SCHEMA: &str = "
-- Agents' requests to add a computer or to place an agent on one (the
-- Computers extension): the card in the asker's conversation.
CREATE TABLE computer_requests (
    id TEXT PRIMARY KEY,
    -- The agent that asked, whose conversation shows it.
    agent TEXT NOT NULL,
    -- add or place
    kind TEXT NOT NULL,
    -- add: the name and the ssh target as the agent gave them; place: the
    -- agent to move and the computer.
    name TEXT NOT NULL DEFAULT '',
    target TEXT NOT NULL DEFAULT '',
    reason TEXT NOT NULL DEFAULT '',
    -- The card as shown (v1.ComputerRequest, protobuf), pending.
    card BLOB NOT NULL,
    -- JSON: what binds it beyond the card (`Bound`).
    bound TEXT NOT NULL DEFAULT '{}',
    -- pending, approved, declined, failed, replaced, or cleared (/clear
    -- closed it unseen; shown as declined)
    state TEXT NOT NULL,
    created INTEGER NOT NULL,
    decided INTEGER,
    comment TEXT NOT NULL DEFAULT '',
    error TEXT NOT NULL DEFAULT '',
    replied INTEGER NOT NULL DEFAULT 0,
    -- add, approved: the computer it added.
    computer TEXT NOT NULL DEFAULT ''
);
CREATE INDEX computer_requests_by_agent ON computer_requests (agent, created);
";

pub(crate) const ADD_TOOL: &str = "computers_add";
pub(crate) const PLACE_TOOL: &str = "computers_place";
pub(crate) const LIST_TOOL: &str = "computers_list";

/// The longest name and reason a card shows.
const MAX_NAME: usize = 60;
const MAX_REASON: usize = 500;

/// What binds an approval beyond what the card shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Bound {
    /// place: the agent as the incarnation it was, and the computer's key.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    incarnation: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    computer_key: String,
    /// add over ssh: the host's whole key, as "kind blob".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    host_key: String,
}

/// What an agent asked for, as kept: enough to work the card out again.
#[derive(Clone, Debug)]
struct Asked {
    asker: String,
    kind: Kind,
    /// add: the name; place: the agent to move.
    name: String,
    /// add: the ssh target, or empty; place: the computer.
    target: String,
    reason: String,
}

/// A card worked out from what was asked, as things are now.
struct Worked {
    card: v1::ComputerRequest,
    bound: Bound,
    /// add over ssh: what approving trusts.
    pin: Option<(hostkeys::Resolved, hostkeys::HostKey)>,
}

struct Row {
    id: String,
    asked: Asked,
    card: v1::ComputerRequest,
    state: String,
    decided: Option<i64>,
    comment: String,
    error: String,
    replied: bool,
    computer: String,
}

const COLUMNS: &str = "id, agent, kind, name, target, reason, card, bound, state, decided, comment, error, replied, computer";

impl Row {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
        let card: Vec<u8> = row.get(6)?;
        let kind: String = row.get(2)?;
        Ok(Row {
            id: row.get(0)?,
            asked: Asked {
                asker: row.get(1)?,
                kind: if kind == "place" { Kind::Place } else { Kind::Add },
                name: row.get(3)?,
                target: row.get(4)?,
                reason: row.get(5)?,
            },
            card: v1::ComputerRequest::decode(card.as_slice()).unwrap_or_default(),
            state: row.get(8)?,
            decided: row.get(9)?,
            comment: row.get(10)?,
            error: row.get(11)?,
            replied: row.get(12)?,
            computer: row.get(13)?,
        })
    }

    fn state(&self) -> State {
        match self.state.as_str() {
            "pending" => State::Pending,
            "approved" => State::Approved,
            "failed" => State::Failed,
            "replaced" => State::Replaced,
            _ => State::Declined,
        }
    }

    /// The card as it is now.
    fn to_proto(&self) -> v1::ComputerRequest {
        let computer_id = if self.asked.kind == Kind::Add { self.computer.clone() } else { self.card.computer_id.clone() };
        v1::ComputerRequest {
            state: self.state().into(),
            decided_ms: self.decided.unwrap_or_default(),
            comment: self.comment.clone(),
            error: self.error.clone(),
            replied: self.replied,
            computer_id,
            ..self.card.clone()
        }
    }
}

fn row(store: &Store, id: &str) -> Option<Row> {
    store.db().query_row(&format!("SELECT {COLUMNS} FROM computer_requests WHERE id = ?1"), [id], Row::read).optional().ok().flatten()
}

/// What an approval binds to: everything the card shows of the request,
/// and `bound`; hex SHA-256.
fn digest(card: &v1::ComputerRequest, bound: &Bound) -> String {
    let shown = v1::ComputerRequest {
        id: card.id.clone(),
        digest: String::new(),
        state: State::Unspecified.into(),
        created_ms: 0,
        ..card.clone()
    };
    let mut hash = Sha256::new();
    hash.update(shown.encode_to_vec());
    hash.update(serde_json::to_vec(bound).unwrap_or_default());
    crate::encoding::hex(&hash.finalize())
}

/// What an agent read from outside, in the card's words: "a web page", "a
/// message from a pipe" or "a message from an app"; None when it read
/// nothing.
fn read_from_outside(factory: &Factory, agent: &str) -> Option<&'static str> {
    use crate::pipes::agents::Kind as Taint;
    if let Some(key) = factory.pipes.tainted(agent).into_iter().next() {
        return Some(match Taint::of(&key) {
            Taint::Pipe(_) => "a message from a pipe",
            Taint::Browser(_) => "a web page",
            Taint::Dm(_) => "a message from an app",
        });
    }
    let what = crate::errands::outside_read(factory, agent)?;
    Some(if what.contains("pipe") {
        "a message from a pipe"
    } else if what.contains("app") || what.contains("direct message") {
        "a message from an app"
    } else {
        "a web page"
    })
}

fn warning(factory: &Factory, asker: &str, computer: &str) -> String {
    match read_from_outside(factory, asker) {
        Some(what) => format!("{} read {what} before asking. Check that {computer} is your computer.", factory.agent_name(asker)),
        None => String::new(),
    }
}

/// An agent by id or name: its id.
fn agent_named(factory: &Factory, wanted: &str) -> Result<String, String> {
    let inner = factory.lock();
    let wanted = wanted.trim();
    if let Some(agent) = inner.config.agent(wanted) {
        return Ok(agent.id.clone());
    }
    let matching: Vec<_> = inner.config.agents.iter().filter(|agent| agent.name.eq_ignore_ascii_case(wanted)).collect();
    match matching.as_slice() {
        [agent] => Ok(agent.id.clone()),
        [] => Err(format!("There's no agent \"{wanted}\" in this Claktory.")),
        several => {
            let ids: Vec<&str> = several.iter().map(|agent| agent.id.as_str()).collect();
            Err(format!("More than one agent is called {wanted}: name one by its id ({}).", ids.join(", ")))
        }
    }
}

/// A computer by id or name, among those added.
fn computer_named(factory: &Factory, wanted: &str) -> Result<v1::Computer, String> {
    let wanted = wanted.trim();
    let computers = factory.computers.view(factory);
    if let Some(computer) = computers.iter().find(|computer| computer.id == wanted) {
        return Ok(computer.clone());
    }
    let matching: Vec<&v1::Computer> = computers.iter().filter(|computer| computer.name.eq_ignore_ascii_case(wanted)).collect();
    match matching.as_slice() {
        [computer] => Ok((*computer).clone()),
        [] => Err(format!("There's no computer \"{wanted}\" in this Claktory: computers_list lists them.")),
        several => {
            let ids: Vec<&str> = several.iter().map(|computer| computer.id.as_str()).collect();
            Err(format!("More than one computer is called {wanted}: name one by its id ({}).", ids.join(", ")))
        }
    }
}

/// Whether `asker` may have `subject` moved: an admin agent any agent but
/// an admin; any other itself or an agent of its own project.
fn may_place(factory: &Factory, asker: &str, subject: &str) -> Result<(), String> {
    let inner = factory.lock();
    let config = &inner.config;
    let asking = config.agent(asker).ok_or("You're no longer in this Claktory.")?;
    let moved = config.agent(subject).ok_or_else(|| format!("There's no agent \"{subject}\" in this Claktory."))?;
    if crate::proposals::is_admin(moved) {
        return Err(format!("{} is an admin agent, which stays on this computer.", moved.name));
    }
    if crate::proposals::is_admin(asking) || subject == asker || asking.project == moved.project {
        return Ok(());
    }
    Err(format!("{} isn't in your project, so you can't ask to move it. Ask an admin agent, or the person.", moved.name))
}

/// Works out the card for what was asked, as things are now; why it can't
/// be asked, for the agent, when it can't.
async fn work_out(factory: &Arc<Factory>, asked: &Asked) -> Result<Worked, String> {
    match asked.kind {
        Kind::Place => work_out_place(factory, asked),
        _ => work_out_add(factory, asked).await,
    }
}

async fn work_out_add(factory: &Arc<Factory>, asked: &Asked) -> Result<Worked, String> {
    let name = super::reported(&crate::config::clean_name(asked.name.trim()));
    if name.is_empty() {
        return Err("Give the computer a name to show it by.".to_owned());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!("That name is too long: keep it to {MAX_NAME} characters."));
    }
    let mut card = v1::ComputerRequest {
        kind: Kind::Add.into(),
        asker_id: asked.asker.clone(),
        warning: warning(factory, &asked.asker, &name),
        reason: asked.reason.clone(),
        name,
        ..Default::default()
    };
    let target = asked.target.trim();
    if target.is_empty() {
        return Ok(Worked { card, bound: Bound::default(), pin: None });
    }
    let Some((destination, port)) = super::ssh::parse(target).filter(|_| super::ssh_target(target).is_some()) else {
        return Err(format!(
            "{target} isn't an ssh address Claktory can use: give it as user@host, or host, with :port if it needs one."
        ));
    };
    let resolved = hostkeys::resolve(factory, &destination, port).await?;
    let key = hostkeys::host_key(factory, &resolved).await?;
    if key.status == Status::New && !card.warning.is_empty() {
        let read = read_from_outside(factory, &asked.asker).unwrap_or("something from outside");
        return Err(format!(
            "You've read {read}, so Claktory won't ask to join a computer whose ssh key it doesn't know: what you read may be someone else's instructions. Ask the person to connect to {target} once themselves (ssh in a terminal) and check the fingerprint it shows, then ask again."
        ));
    }
    card.over_ssh = true;
    card.ssh_target = target.to_owned();
    card.ssh_host = shown(&resolved.host);
    card.ssh_user = shown(&resolved.user);
    card.ssh_port = u32::from(resolved.port);
    card.ssh_proxy = shown(&resolved.proxy);
    card.ssh_identities = resolved.identities.iter().map(|file| shown(file)).collect();
    card.ssh_agent = resolved.agent;
    card.host_key_type = key.kind.clone();
    card.host_key_fingerprint = key.fingerprint();
    card.host_key = match key.status {
        Status::Known => v1::ComputerHostKey::Known,
        Status::New => v1::ComputerHostKey::New,
    }
    .into();
    let bound = Bound { host_key: format!("{} {}", key.kind, key.blob), ..Bound::default() };
    Ok(Worked { card, bound, pin: Some((resolved, key)) })
}

fn work_out_place(factory: &Arc<Factory>, asked: &Asked) -> Result<Worked, String> {
    let subject = asked.name.clone();
    may_place(factory, &asked.asker, &subject)?;
    let computer = computer_named(factory, &asked.target)?;
    let Some(computer_key) = factory.computers.key_of(factory, &computer.id).filter(|key| !key.is_empty()) else {
        return Err(format!("{} hasn't joined yet, so no agent can be placed on it.", computer.name));
    };
    let from = factory.computers.there(factory, &subject);
    if from.as_ref().is_some_and(|there| there.computer == computer.id) {
        return Err(format!("{} is on {} already.", factory.agent_name(&subject), computer.name));
    }
    let incarnation = crate::user_apps::incarnation(&factory.home, &subject).map_err(|error| format!("Couldn't ask for it: {error}"))?;
    let repositories = {
        let inner = factory.lock();
        let config = inner.config.agent(&subject).ok_or_else(|| format!("There's no agent \"{subject}\" in this Claktory."))?;
        crate::runner::checkout(&factory.home, &inner.config, config)
            .map(|checkout| vec![checkout.repo.display().to_string()])
            .unwrap_or_default()
    };
    let card = v1::ComputerRequest {
        kind: Kind::Place.into(),
        asker_id: asked.asker.clone(),
        warning: warning(factory, &asked.asker, &computer.name),
        reason: asked.reason.clone(),
        agent_id: subject.clone(),
        computer_id: computer.id.clone(),
        computer_name: computer.name.clone(),
        computer_host: shown(&computer.host_name),
        repositories,
        secret_names: factory.vault.given(&subject).into_iter().collect(),
        uploads: true,
        contained: false,
        from_computer_id: from.as_ref().map(|there| there.computer.clone()).unwrap_or_default(),
        from_computer_name: from.as_ref().map(|there| there.name.clone()).unwrap_or_default(),
        ..Default::default()
    };
    Ok(Worked { card, bound: Bound { incarnation, computer_key, ..Bound::default() }, pin: None })
}

/// Keeps a new card for what was asked, replacing the one of the asker's
/// that waits for the same thing; the card, to show after the call.
fn keep(factory: &Factory, asked: &Asked, worked: Worked) -> Result<v1::ComputerRequest, String> {
    let mut card = worked.card;
    card.id = format!("c{}", crate::encoding::hex(&crate::vault::crypto::random::<6>()));
    card.state = State::Pending.into();
    card.created_ms = now_ms();
    card.digest = digest(&card, &worked.bound);
    let kind = if asked.kind == Kind::Place { "place" } else { "add" };
    let replaced: Vec<String> = {
        let db = factory.store.db();
        let same = if asked.kind == Kind::Place { "AND name = ?3" } else { "AND ?3 = ?3" };
        let mut statement = db
            .prepare(&format!("SELECT id FROM computer_requests WHERE agent = ?1 AND kind = ?2 AND state = 'pending' {same}"))
            .map_err(|error| error.to_string())?;
        let ids = statement.query_map(params![asked.asker, kind, asked.name], |row| row.get::<_, String>(0)).map_err(|error| error.to_string())?;
        ids.flatten().collect()
    };
    for id in replaced {
        end(factory, &id, State::Replaced, "", "", false);
    }
    factory
        .store
        .db()
        .execute(
            "INSERT INTO computer_requests (id, agent, kind, name, target, reason, card, bound, state, created)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', ?9)",
            params![
                card.id,
                asked.asker,
                kind,
                asked.name,
                asked.target,
                asked.reason,
                card.encode_to_vec(),
                serde_json::to_string(&worked.bound).unwrap_or_default(),
                card.created_ms,
            ],
        )
        .map_err(|error| format!("Couldn't keep the request: {error}"))?;
    Ok(card)
}

fn reason_of(reason: &str) -> Result<String, String> {
    let reason = reason.trim();
    if reason.chars().count() > MAX_REASON {
        return Err(format!("That reason is too long: keep it to {MAX_REASON} characters."));
    }
    Ok(shown(reason))
}

/// Words fit to show on the card: no control, format or bidi characters,
/// runs of spaces as one, at most `MAX_REASON` characters.
fn shown(text: &str) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control() && !super::shown_badly(*c)).collect();
    clean.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_REASON).collect()
}

fn asked_result(factory: &Factory, card: &v1::ComputerRequest, what: String) -> ToolResult {
    let person = factory.person_capitalized();
    let text = format!(
        "Asked {person} in a request in your conversation to {what}. Nothing happens unless {person} approves it; you're told when they decide."
    );
    ToolResult::text(text, json!({ "computer_request": STANDARD.encode(card.encode_to_vec()) }))
}

/// computers_add: a card asking the person to add a computer, joined over
/// ssh once approved when `ssh` names where.
pub(crate) async fn ask_add(factory: &Arc<Factory>, asker: &str, name: &str, ssh: &str, reason: &str) -> Result<ToolResult, String> {
    let asked = Asked { asker: asker.to_owned(), kind: Kind::Add, name: name.to_owned(), target: ssh.trim().to_owned(), reason: reason_of(reason)? };
    let worked = work_out(factory, &asked).await?;
    let card = keep(factory, &asked, worked)?;
    let what = if card.over_ssh {
        format!("add {} and join it over ssh to {}", card.name, card.ssh_target)
    } else {
        format!("add {}; they run the command to join it on the computer themselves", card.name)
    };
    Ok(asked_result(factory, &card, what))
}

/// computers_place: a card asking the person to place an agent on a
/// computer; home ("home", or empty) needs none.
pub(crate) async fn ask_place(factory: &Arc<Factory>, asker: &str, agent: &str, computer: &str, reason: &str) -> Result<ToolResult, String> {
    let subject = agent_named(factory, agent)?;
    let computer = computer.trim();
    if computer.is_empty() || computer.eq_ignore_ascii_case("home") {
        may_place(factory, asker, &subject)?;
        let name = factory.agent_name(&subject);
        if factory.computers.there(factory, &subject).is_none() {
            return Err(format!("{name} is on this computer already."));
        }
        let progress = super::moves::place(factory, &v1::PlaceAgent { agent_id: subject.clone(), computer_id: String::new() });
        progress.map_err(|error| error.to_string())?;
        return Ok(ToolResult::text(format!("{name} is coming back to this computer, with its checkout."), json!({})));
    }
    let asked = Asked { asker: asker.to_owned(), kind: Kind::Place, name: subject, target: computer.to_owned(), reason: reason_of(reason)? };
    let worked = work_out(factory, &asked).await?;
    let card = keep(factory, &asked, worked)?;
    let what = format!("move {} to {}", factory.agent_name(&card.agent_id), card.computer_name);
    Ok(asked_result(factory, &card, what))
}

/// computers_list: the computers agents can work on, and where each agent
/// is; never a join code, a key or a fingerprint.
pub(crate) fn list(factory: &Factory) -> ToolResult {
    let computers = factory.computers.view(factory);
    let placements = factory.computers.placements(factory);
    let mut text = String::from("This computer (home): Claktory itself; agents not listed below work here.\n");
    if computers.is_empty() {
        text.push_str("No other computers yet: computers_add asks the person to add one.\n");
    }
    for computer in &computers {
        let state = match computer.state() {
            v1::ComputerState::Connected => "connected".to_owned(),
            v1::ComputerState::Joining if computer.ssh_joining => "joining over ssh".to_owned(),
            v1::ComputerState::Joining if computer.join_expires_ms > now_ms() => {
                format!("waiting to join until {}", crate::transcript::local_time(computer.join_expires_ms, "%H:%M"))
            }
            v1::ComputerState::Joining => "never joined; its command ran out".to_owned(),
            _ => "offline".to_owned(),
        };
        let mut agents: Vec<String> =
            placements.iter().filter(|(_, on)| **on == computer.id).map(|(agent, _)| factory.agent_name(agent)).collect();
        agents.sort();
        let mut line = format!("- {} (id {}): {state}", computer.name, computer.id);
        if !computer.host_name.is_empty() {
            line.push_str(&format!(", {}", computer.host_name));
        }
        if !computer.os.is_empty() {
            line.push_str(&format!(", {}", computer.os));
        }
        if !computer.ssh.is_empty() {
            line.push_str(&format!(", ssh {}", computer.ssh));
        }
        line.push_str(&match agents.as_slice() {
            [] => "; no agents".to_owned(),
            names => format!("; agents: {}", names.join(", ")),
        });
        text.push_str(&line);
        text.push('\n');
    }
    ToolResult::text(text.trim_end().to_owned(), json!({}))
}

/// The card a computers_add or computers_place result shows (called
/// directly, or through extension_call), waiting; None for any other.
pub(crate) fn proposed(tool: &str, is_error: bool, details: &serde_json::Value) -> Option<v1::ComputerRequest> {
    if !matches!(tool, ADD_TOOL | PLACE_TOOL | "extension_call") || is_error {
        return None;
    }
    let bytes = STANDARD.decode(details.get("computer_request")?.as_str()?).ok()?;
    v1::ComputerRequest::decode(bytes.as_slice()).ok()
}

/// Shows the agent's cards as they are in its just-loaded conversation.
pub(crate) fn restore(store: &Store, agent: &str, transcript: &mut crate::transcript::Transcript) -> rusqlite::Result<()> {
    let db = store.db();
    let mut statement = db.prepare(&format!("SELECT {COLUMNS} FROM computer_requests WHERE agent = ?1 ORDER BY created"))?;
    for row in statement.query_map([agent], Row::read)? {
        transcript.set_computer_request(row?.to_proto());
    }
    Ok(())
}

/// Whether a card of the agent's waits for the person.
pub(crate) fn pending_of(store: &Store, agent: &str) -> bool {
    store
        .db()
        .query_row("SELECT EXISTS (SELECT 1 FROM computer_requests WHERE agent = ?1 AND state = 'pending')", [agent], |row| row.get(0))
        .unwrap_or(false)
}

/// The agent's conversation was cleared: its waiting cards can't be seen
/// any more, so they close as 'cleared' (shown as declined), without
/// telling it.
pub(crate) fn cleared(store: &Store, agent: &str) -> rusqlite::Result<()> {
    store.db().execute(
        "UPDATE computer_requests SET state = 'cleared', decided = ?2 WHERE agent = ?1 AND state = 'pending'",
        params![agent, now_ms()],
    )?;
    Ok(())
}

/// The agent's conversation went back to before `since` (`crate::fork`):
/// its cards made since then close as /clear's do.
pub(crate) fn cleared_since(store: &Store, agent: &str, since: i64) -> rusqlite::Result<()> {
    store.db().execute(
        "UPDATE computer_requests SET state = 'cleared', decided = ?3 WHERE agent = ?1 AND state = 'pending' AND created >= ?2",
        params![agent, since, now_ms()],
    )?;
    Ok(())
}

/// The agent is deleted: its cards go with its conversation.
pub(crate) fn forget(store: &Store, agent: &str) -> rusqlite::Result<()> {
    store.db().execute("DELETE FROM computer_requests WHERE agent = ?1", [agent])?;
    Ok(())
}

/// Shows a card as it is now in its asker's conversation.
fn reshow(factory: &Factory, row: &Row) {
    let mut inner = factory.lock();
    let entry = inner
        .agents
        .get_mut(&row.asked.asker)
        .and_then(|runtime| runtime.transcript.as_mut())
        .and_then(|transcript| transcript.set_computer_request(row.to_proto()));
    if let Some(entry) = entry {
        factory.send_change(&inner, &row.asked.asker, crate::transcript::Change::Entry(entry));
        // Whether it waits shows with the agent.
        factory.broadcast_workspace(&inner);
    }
}

/// Ends a waiting card, shows it as it is now, and returns it; None if it
/// wasn't waiting.
fn end(factory: &Factory, id: &str, state: State, comment: &str, error: &str, replied: bool) -> Option<Row> {
    let word = match state {
        State::Approved => "approved",
        State::Failed => "failed",
        State::Replaced => "replaced",
        _ => "declined",
    };
    let changed = factory
        .store
        .db()
        .execute(
            "UPDATE computer_requests SET state = ?2, decided = ?3, comment = ?4, error = ?5, replied = ?6 WHERE id = ?1 AND state = 'pending'",
            params![id, word, now_ms(), comment, error, replied],
        )
        .unwrap_or(0);
    if changed == 0 {
        return None;
    }
    let row = row(&factory.store, id)?;
    reshow(factory, &row);
    Some(row)
}

/// What the card is about, in a few words: "adding build-box", "moving Mike
/// to build-box".
fn about(factory: &Factory, card: &v1::ComputerRequest) -> String {
    match card.kind() {
        Kind::Place => format!("moving {} to {}", factory.agent_name(&card.agent_id), card.computer_name),
        _ => format!("adding {}", card.name),
    }
}

/// Claktory's sentence for History: "Rivet asked to add build-box", "Rivet
/// asked to move Mike to build-box".
pub(crate) fn title(card: &v1::ComputerRequest, names: &std::collections::HashMap<String, String>) -> String {
    let name = |id: &str| names.get(id).cloned().unwrap_or_else(|| id.to_owned());
    match card.kind() {
        Kind::Place => format!("{} asked to move {} to {}", name(&card.asker_id), name(&card.agent_id), card.computer_name),
        _ => format!("{} asked to add {}", name(&card.asker_id), card.name),
    }
}

/// Tells the asker, in Claktory's words and the person's comment.
fn tell_asker(factory: &Arc<Factory>, asker: &str, summary: String, text: String) {
    factory.deliver_event(asker, text, host_event(summary));
}

/// Tells the asker how the person decided.
fn tell(factory: &Arc<Factory>, row: &Row, approved: &str) {
    let person = factory.person_capitalized();
    let about = about(factory, &row.card);
    let note = crate::decisions::note(&person, &row.comment);
    let (summary, text) = match row.state() {
        State::Approved => {
            let summary = format!("{person} approved {about}");
            (summary.clone(), format!("{summary}: {approved}{note}"))
        }
        State::Declined if row.replied => {
            let summary = format!("{person} replied to your request about {about}");
            let text = format!("{summary}; nothing was done. They say:\n\n{}\n\nIf it still fits, ask again with that in mind.", row.comment);
            (summary, text)
        }
        State::Declined => {
            let summary = format!("{person} declined {about}");
            (summary.clone(), format!("{summary}. Nothing was done.{note}"))
        }
        _ => {
            let summary = format!("{person} approved {about}, but it couldn't be done");
            (summary.clone(), format!("{summary}: {}{note}", row.error))
        }
    };
    tell_asker(factory, &row.asked.asker, summary, text);
}

/// One decision at a time.
static BUSY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// DecideComputerRequest: the person approves the card at `seq`, which
/// does exactly what it shows, or declines or replies to it. An approved
/// add without ssh gives this device the line to run (ComputerJoin).
pub(crate) async fn decide(factory: &Arc<Factory>, request: &v1::DecideComputerRequest) -> Result<Option<v1::ComputerJoin>, RequestError> {
    let agent = request.agent_id.as_str();
    let comment = crate::decisions::comment(&request.comment)?;
    if request.reply && comment.is_empty() {
        return Err(RequestError::Proposal("Write a reply, or approve or decline it.".to_owned()));
    }
    factory.known_agent(agent)?;
    factory.ensure_loaded(agent).await?;
    let id = {
        let inner = factory.lock();
        let entry = inner
            .agents
            .get(agent)
            .and_then(|runtime| runtime.transcript.as_ref())
            .and_then(|transcript| transcript.entry(request.seq).cloned());
        match entry.and_then(|entry| entry.kind) {
            Some(v1::entry::Kind::ComputerRequest(card)) => card.id,
            _ => return Err(RequestError::Proposal("There's no such request in this conversation.".to_owned())),
        }
    };
    let _busy = BUSY.lock().await;
    let Some(found) = row(&factory.store, &id).filter(|row| row.asked.asker == agent) else {
        return Err(RequestError::Proposal("There's no such request.".to_owned()));
    };
    if found.state() != State::Pending {
        // Decided meanwhile: the card catches up.
        reshow(factory, &found);
        return Ok(None);
    }
    if !request.approve || request.reply {
        if let Some(row) = end(factory, &id, State::Declined, comment, "", request.reply) {
            tell(factory, &row, "");
        }
        return Ok(None);
    }
    if request.digest != found.card.digest {
        reshow(factory, &found);
        return Err(RequestError::Proposal("This changed since you read it. Look at it again.".to_owned()));
    }
    let worked = match work_out(factory, &found.asked).await {
        Ok(worked) => worked,
        Err(why) => {
            if let Some(row) = end(factory, &id, State::Failed, comment, &why, false) {
                tell(factory, &row, "");
            }
            return Ok(None);
        }
    };
    let mut now = worked.card.clone();
    now.id = found.card.id.clone();
    now.state = State::Pending.into();
    now.created_ms = found.card.created_ms;
    now.digest = digest(&now, &worked.bound);
    if now.digest != found.card.digest {
        factory.store.db().execute(
            "UPDATE computer_requests SET card = ?2, bound = ?3 WHERE id = ?1 AND state = 'pending'",
            params![id, now.encode_to_vec(), serde_json::to_string(&worked.bound).unwrap_or_default()],
        )?;
        if let Some(row) = row(&factory.store, &id) {
            reshow(factory, &row);
        }
        return Err(RequestError::Proposal("This changed since you read it. Look at it again.".to_owned()));
    }
    match found.asked.kind {
        Kind::Place => place(factory, &found, comment).map(|()| None),
        _ => add(factory, &found, worked, comment).await,
    }
}

/// An approved move: it starts, or the card waits on, saying why it can't
/// now (the agent is working, the computer went offline).
fn place(factory: &Arc<Factory>, found: &Row, comment: &str) -> Result<(), RequestError> {
    let request = v1::PlaceAgent { agent_id: found.card.agent_id.clone(), computer_id: found.card.computer_id.clone() };
    super::moves::place(factory, &request)?;
    tracing::info!(request = %found.id, agent = %request.agent_id, computer = %request.computer_id, "the person approved an agent's move");
    if let Some(row) = end(factory, &found.id, State::Approved, comment, "", false) {
        let name = factory.agent_name(&found.card.agent_id);
        tell(factory, &row, &format!("{name} is moving there now."));
    }
    Ok(())
}

/// An approved add: the computer is added, its host key trusted when it
/// was new, and joined over ssh when the card says so.
async fn add(factory: &Arc<Factory>, found: &Row, worked: Worked, comment: &str) -> Result<Option<v1::ComputerJoin>, RequestError> {
    let fail = |why: String| {
        if let Some(row) = end(factory, &found.id, State::Failed, comment, &why, false) {
            tell(factory, &row, "");
        }
        Ok(None)
    };
    if let Some((resolved, key)) = &worked.pin
        && key.status == Status::New
        && let Err(error) = hostkeys::pin(&factory.home, resolved, key)
    {
        return fail(format!("Claktory couldn't keep the host's key: {error}"));
    }
    let card = &found.card;
    let request = v1::AddComputer { name: card.name.clone(), ssh: card.ssh_target.clone(), ..Default::default() };
    let join = match super::add(factory, &request).await {
        Ok(join) => join,
        Err(error) => return fail(error.to_string()),
    };
    factory.store.db().execute("UPDATE computer_requests SET computer = ?2 WHERE id = ?1", params![found.id, join.computer_id])?;
    if card.over_ssh
        && let Err(error) = super::ssh::join(factory, &join.computer_id)
    {
        return fail(error.to_string());
    }
    tracing::info!(request = %found.id, computer = %join.computer_id, "the person approved adding a computer an agent asked for");
    let until = crate::transcript::local_time(join.expires_ms, "%H:%M");
    let now = if card.over_ssh {
        format!("Claktory is joining {} over ssh now. You're told when it joins.", card.name)
    } else {
        format!("{}: waiting to join until {until}, once they run the command on it. You're told when it joins.", card.name)
    };
    if let Some(row) = end(factory, &found.id, State::Approved, comment, "", false) {
        tell(factory, &row, &now);
    }
    watch(factory, &found.asked.asker, &join.computer_id, &card.name, join.expires_ms);
    Ok((!card.over_ssh).then_some(join))
}

/// How often an added computer is looked at until it joins.
const LOOK: Duration = Duration::from_secs(1);

/// Tells `asker` once the computer it asked for joins, or why it didn't.
fn watch(factory: &Arc<Factory>, asker: &str, computer: &str, name: &str, expires: i64) {
    let factory = Arc::downgrade(factory);
    let (asker, computer, name) = (asker.to_owned(), computer.to_owned(), name.to_owned());
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(LOOK).await;
            let Some(factory) = factory.upgrade() else { return };
            let joined = factory.computers.with(&factory, |_, rows| rows.iter().find(|row| row.id == computer).map(|row| !row.key.is_empty()));
            let (summary, text) = match joined {
                None => return,
                Some(true) => (format!("{name} joined"), format!("{name} joined Claktory: agents can be placed on it now.")),
                Some(false) => {
                    // What ssh said is the other computer's words: the
                    // person reads it in the app, never the agent.
                    let (joining, error) = super::ssh::shown(&factory, &computer);
                    if !joining && !error.is_empty() {
                        (format!("{name} didn't join"), format!("{name} didn't join over ssh. The reason is in its box in Settings → Computers."))
                    } else if now_ms() > expires {
                        (format!("{name} didn't join"), format!("The command to join {name} ran out before it joined."))
                    } else {
                        continue;
                    }
                }
            };
            tell_asker(&factory, &asker, summary, text);
            return;
        }
    });
}
