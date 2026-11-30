//! An admin agent asks to install the update that's ready (updates_install,
//! the Resources extension's tool): a card in its conversation
//! (`v1::UpdateRequest`) that does exactly what Update does on the device
//! that approves it (DecideUpdateRequest), and nothing before.
//!
//! - Who may ask: an admin agent (`may_ask`, the one check). Asking opens a
//!   card; nothing installs until the person approves it. One card waits per
//!   asker: asking again replaces it (REPLACED).
//! - It names the update by its exact version, which must be the release
//!   ready here (Workspace.latest_release), newer than this backend, with no
//!   update going in now. Otherwise the agent is told why, and no card opens.
//! - Its digest binds the approval to what it shows, with what it can't
//!   show: the SHA-256 of the backend the release would put in and of its
//!   app's programs. At approval everything is worked out again from disk:
//!   if anything differs, the card shows what it is now, with a new digest,
//!   and the approval is refused ("This changed since you read it"). The
//!   install then refuses a release that isn't that one, or a backend whose
//!   bytes aren't those (`super::Expected`).
//! - The asker is told how it ended once it has: after the restart, that
//!   Claktory restarted on the new version or went back (the update's
//!   record names the card, `super::Record::request`), at once otherwise.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use factory_agent::ToolResult;
use factory_protocol::v1::{self, UpdateRequestState as State};
use prost::Message as _;
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest as _, Sha256};

use crate::factory::{Factory, RequestError, host_event};
use crate::store::Store;
use crate::transcript::now_ms;

pub(crate) const SCHEMA: &str = "
-- Admin agents' requests to install the update that's ready
-- (updates_install): the card in the asker's conversation.
CREATE TABLE update_requests (
    id TEXT PRIMARY KEY,
    -- The agent that asked, whose conversation shows it.
    agent TEXT NOT NULL,
    -- The version it asked for, exactly as it named it.
    version TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    -- The card as shown (v1.UpdateRequest, protobuf), pending.
    card BLOB NOT NULL,
    -- JSON: what binds it beyond the card (`Bound`).
    bound TEXT NOT NULL DEFAULT '{}',
    -- pending, approved (going in), installed, declined, failed,
    -- replaced, or cleared (/clear closed it unseen; shown as declined)
    state TEXT NOT NULL,
    created INTEGER NOT NULL,
    decided INTEGER,
    comment TEXT NOT NULL DEFAULT '',
    error TEXT NOT NULL DEFAULT '',
    replied INTEGER NOT NULL DEFAULT 0,
    -- Approved: the device's name it was approved on.
    device TEXT NOT NULL DEFAULT ''
);
CREATE INDEX update_requests_by_agent ON update_requests (agent, created);
";

pub(crate) const TOOL: &str = "updates_install";
pub(crate) const ABOUT: &str = "Ask the person to install the update that's ready, in a request in your conversation: it shows the version running and the one it installs, whether Claktory restarts for it, and your reason. Nothing installs unless they approve it; approving does what their Update does on the device they approve it on, and you're told how it went once Claktory is back. `version`: the update's exact version, as updates_check reported it. `reason`: why now, in a sentence. Admin agents only.";

/// The longest reason a card shows.
const MAX_REASON: usize = 500;

/// updates_install's arguments.
#[derive(Deserialize)]
pub(crate) struct Args {
    version: String,
    #[serde(default)]
    reason: String,
}

/// What binds an approval beyond what the card shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Bound {
    /// The release's backend, unless it brings none (app only).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    backend_sha256: String,
    /// The release's app for this computer: its programs, together.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    app_sha256: String,
}

/// What an agent asked for, as kept: enough to work the card out again.
#[derive(Clone, Debug)]
struct Asked {
    asker: String,
    version: String,
    reason: String,
}

struct Row {
    asked: Asked,
    card: v1::UpdateRequest,
    bound: Bound,
    state: String,
    decided: Option<i64>,
    comment: String,
    error: String,
    replied: bool,
    device: String,
}

const COLUMNS: &str = "id, agent, version, reason, card, bound, state, decided, comment, error, replied, device";

impl Row {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
        let card: Vec<u8> = row.get(4)?;
        let bound: String = row.get(5)?;
        Ok(Row {
            asked: Asked { asker: row.get(1)?, version: row.get(2)?, reason: row.get(3)? },
            card: v1::UpdateRequest::decode(card.as_slice()).unwrap_or_default(),
            bound: serde_json::from_str(&bound).unwrap_or_default(),
            state: row.get(6)?,
            decided: row.get(7)?,
            comment: row.get(8)?,
            error: row.get(9)?,
            replied: row.get(10)?,
            device: row.get(11)?,
        })
    }

    fn state(&self) -> State {
        state_of(&self.state)
    }

    /// The card as it is now.
    fn to_proto(&self) -> v1::UpdateRequest {
        v1::UpdateRequest {
            state: self.state().into(),
            decided_ms: self.decided.unwrap_or_default(),
            comment: self.comment.clone(),
            error: self.error.clone(),
            replied: self.replied,
            device: self.device.clone(),
            ..self.card.clone()
        }
    }
}

/// A state as kept, as the card shows it.
pub(crate) fn state_of(word: &str) -> State {
    match word {
        "pending" => State::Pending,
        "approved" => State::Approved,
        "installed" => State::Installed,
        "failed" => State::Failed,
        "replaced" => State::Replaced,
        _ => State::Declined,
    }
}

fn row(store: &Store, id: &str) -> Option<Row> {
    store.db().query_row(&format!("SELECT {COLUMNS} FROM update_requests WHERE id = ?1"), [id], Row::read).optional().ok().flatten()
}

/// What an approval binds to: everything the card shows of the request,
/// and `bound`; hex SHA-256.
fn digest(card: &v1::UpdateRequest, bound: &Bound) -> String {
    let shown = v1::UpdateRequest { id: card.id.clone(), asker_id: card.asker_id.clone(), reason: card.reason.clone(), ..shape(card) };
    let mut hash = Sha256::new();
    hash.update(shown.encode_to_vec());
    hash.update(serde_json::to_vec(bound).unwrap_or_default());
    crate::encoding::hex(&hash.finalize())
}

/// What the card says of the update, without who asked or how it went.
fn shape(card: &v1::UpdateRequest) -> v1::UpdateRequest {
    v1::UpdateRequest {
        from: card.from.clone(),
        to: card.to.clone(),
        backend: card.backend.clone(),
        app_only: card.app_only,
        app: card.app,
        ..Default::default()
    }
}

/// Whether `agent` may ask to install an update: admin agents only.
fn may_ask(factory: &Factory, agent: &str) -> Result<(), String> {
    let inner = factory.lock();
    let asking = inner.config.agent(agent).ok_or("You're no longer in this Claktory.")?;
    if !crate::proposals::is_admin(asking) {
        return Err("Only an admin agent can ask to install an update. Ask an admin agent, or the person.".to_owned());
    }
    Ok(())
}

/// Whether `agent` is offered updates_install.
pub(crate) fn offered(factory: &Factory, agent: &str) -> bool {
    may_ask(factory, agent).is_ok()
}

/// Works out the card for what was asked, as things are now; why it can't
/// be asked, for the agent, when it can't.
async fn work_out(factory: &Arc<Factory>, asked: &Asked) -> Result<(v1::UpdateRequest, Bound), String> {
    may_ask(factory, &asked.asker)?;
    let (latest, restarting) = {
        let inner = factory.lock();
        (inner.latest_release.clone(), inner.update_restart.is_some())
    };
    let running = super::VERSION;
    let wanted = asked.version.trim();
    if latest.version.is_empty() || !(running == "dev" || super::newer(&latest.version, running)) {
        return Err(format!("No update is ready to install: this Claktory is {running}, the latest here. updates_check checks for a newer one."));
    }
    if wanted != latest.version {
        return Err(format!("The update ready to install is {}, not {wanted}. Name it exactly.", latest.version));
    }
    if restarting || super::on_trial(&factory.home) {
        return Err("Claktory is finishing an update now. Ask again once it's done.".to_owned());
    }
    let release = factory.home.releases().join(&latest.version);
    let app_only = latest.backend == running;
    let (backend, app) = {
        let release = release.clone();
        tokio::task::spawn_blocking(move || {
            let backend = if app_only { Ok(String::new()) } else { sha256_of(&release.join(crate::home::program("factoryd"))) };
            (backend, app_sha256(&release))
        })
        .await
        .map_err(|error| format!("Couldn't read the update: {error}"))?
    };
    let backend = backend.map_err(|error| format!("The update's backend can't be read, so it can't be installed: {error}"))?;
    let card = v1::UpdateRequest {
        asker_id: asked.asker.clone(),
        reason: asked.reason.clone(),
        from: running.to_owned(),
        to: latest.version.clone(),
        backend: latest.backend.clone(),
        app_only,
        app: app.is_some(),
        ..Default::default()
    };
    Ok((card, Bound { backend_sha256: backend, app_sha256: app.unwrap_or_default() }))
}

/// A file's SHA-256, hex, read a piece at a time.
pub(crate) fn sha256_of(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok(crate::encoding::hex(&hash.finalize()))
}

/// The programs of the release's app for this computer: the Windows app's,
/// or the programs in the Mac bundle at the top of the release (never
/// Claktory's browser beside it); none for a release without one.
fn app_programs(release: &Path) -> Vec<PathBuf> {
    if cfg!(windows) {
        let program = release.join("app").join("Claktory.exe");
        return if program.is_file() { vec![program] } else { Vec::new() };
    }
    let Ok(entries) = std::fs::read_dir(release) else { return Vec::new() };
    let mut bundles: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
            name.ends_with(".app") && name != crate::browser_host::MAC_BROWSER_APP && path.is_dir()
        })
        .collect();
    bundles.sort();
    let Some(macos) = bundles.first().map(|bundle| bundle.join("Contents").join("MacOS")) else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(macos) else { return Vec::new() };
    let mut programs: Vec<PathBuf> = entries.filter_map(Result::ok).map(|entry| entry.path()).filter(|path| path.is_file()).collect();
    programs.sort();
    programs
}

/// The release's app programs' SHA-256 together, each name with its own;
/// None when the release has no app for this computer.
fn app_sha256(release: &Path) -> Option<String> {
    let programs = app_programs(release);
    if programs.is_empty() {
        return None;
    }
    let mut hash = Sha256::new();
    for program in &programs {
        let name = program.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        // One that can't be read binds as such, and differs from any read.
        let sha = sha256_of(program).unwrap_or_else(|error| format!("unreadable: {error}"));
        hash.update(format!("{name} {sha}\n").as_bytes());
    }
    Some(crate::encoding::hex(&hash.finalize()))
}

/// Keeps a new card for what was asked, replacing the asker's card that
/// waits; the card, to show after the call.
fn keep(factory: &Factory, asked: &Asked, mut card: v1::UpdateRequest, bound: &Bound) -> Result<v1::UpdateRequest, String> {
    card.id = format!("u{}", crate::encoding::hex(&crate::vault::crypto::random::<6>()));
    card.state = State::Pending.into();
    card.created_ms = now_ms();
    card.digest = digest(&card, bound);
    let replaced: Vec<String> = {
        let db = factory.store.db();
        let mut statement =
            db.prepare("SELECT id FROM update_requests WHERE agent = ?1 AND state = 'pending'").map_err(|error| error.to_string())?;
        let ids = statement.query_map([&asked.asker], |row| row.get::<_, String>(0)).map_err(|error| error.to_string())?;
        ids.flatten().collect()
    };
    for id in replaced {
        end(factory, &id, "replaced", "", "", false, "");
    }
    factory
        .store
        .db()
        .execute(
            "INSERT INTO update_requests (id, agent, version, reason, card, bound, state, created)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7)",
            params![
                card.id,
                asked.asker,
                asked.version,
                asked.reason,
                card.encode_to_vec(),
                serde_json::to_string(bound).unwrap_or_default(),
                card.created_ms,
            ],
        )
        .map_err(|error| format!("Couldn't keep the request: {error}"))?;
    Ok(card)
}

/// Words fit to show on the card: no control, format or bidi characters,
/// runs of spaces as one.
fn shown(text: &str) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control() && !crate::computers::shown_badly(*c)).collect();
    clean.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// updates_install: a card asking the person to install the update that's
/// ready. This is where an agent's ask becomes a card, and so where
/// anything that let it act without one would decide.
pub(crate) async fn ask(factory: Arc<Factory>, asker: String, args: Args) -> Result<ToolResult, String> {
    let reason = shown(args.reason.trim());
    if reason.chars().count() > MAX_REASON {
        return Err(format!("That reason is too long: keep it to {MAX_REASON} characters."));
    }
    let asked = Asked { asker, version: args.version.trim().to_owned(), reason };
    let (card, bound) = work_out(&factory, &asked).await?;
    let card = keep(&factory, &asked, card, &bound)?;
    let person = factory.person_capitalized();
    let restart = if card.app_only { "it changes only the app, so agents keep working" } else { "Claktory restarts for it" };
    let text = format!(
        "Asked {person} in a request in your conversation to update Claktory from {} to {} ({restart}). Nothing happens unless {person} approves it; you're told how it went.",
        card.from, card.to
    );
    Ok(ToolResult::text(text, json!({ "update_request": STANDARD.encode(card.encode_to_vec()) })))
}

/// The card an updates_install result shows (called directly, or through
/// extension_call), waiting; None for any other.
pub(crate) fn proposed(tool: &str, is_error: bool, details: &serde_json::Value) -> Option<v1::UpdateRequest> {
    if !matches!(tool, TOOL | "extension_call") || is_error {
        return None;
    }
    let bytes = STANDARD.decode(details.get("update_request")?.as_str()?).ok()?;
    v1::UpdateRequest::decode(bytes.as_slice()).ok()
}

/// Shows the agent's cards as they are in its just-loaded conversation.
pub(crate) fn restore(store: &Store, agent: &str, transcript: &mut crate::transcript::Transcript) -> rusqlite::Result<()> {
    let db = store.db();
    let mut statement = db.prepare(&format!("SELECT {COLUMNS} FROM update_requests WHERE agent = ?1 ORDER BY created"))?;
    for row in statement.query_map([agent], Row::read)? {
        transcript.set_update_request(row?.to_proto());
    }
    Ok(())
}

/// Whether a card of the agent's waits for the person.
pub(crate) fn pending_of(store: &Store, agent: &str) -> bool {
    store
        .db()
        .query_row("SELECT EXISTS (SELECT 1 FROM update_requests WHERE agent = ?1 AND state = 'pending')", [agent], |row| row.get(0))
        .unwrap_or(false)
}

/// The agent's conversation was cleared: its waiting cards can't be seen
/// any more, so they close as 'cleared' (shown as declined; Needs
/// you's history lists them withdrawn, saying why from `closed`), without
/// telling it.
pub(crate) fn cleared(store: &Store, agent: &str) -> rusqlite::Result<()> {
    store.db().execute(
        "UPDATE update_requests SET state = 'cleared', decided = ?2, closed = 'cleared' WHERE agent = ?1 AND state = 'pending'",
        params![agent, now_ms()],
    )?;
    Ok(())
}

/// The agent's conversation went back to before `since` (`crate::fork`):
/// its cards made since then close as /clear's do.
pub(crate) fn cleared_since(store: &Store, agent: &str, since: i64) -> rusqlite::Result<()> {
    store.db().execute(
        "UPDATE update_requests SET state = 'cleared', decided = ?3, closed = 'went_back' WHERE agent = ?1 AND state = 'pending' AND created >= ?2",
        params![agent, since, now_ms()],
    )?;
    Ok(())
}

/// The agent is deleted: its cards go with its conversation.
pub(crate) fn forget(store: &Store, agent: &str) -> rusqlite::Result<()> {
    store.db().execute("DELETE FROM update_requests WHERE agent = ?1", [agent])?;
    Ok(())
}

/// Shows a card as it is now in its asker's conversation.
fn reshow(factory: &Factory, row: &Row) {
    let mut inner = factory.lock();
    let entry = inner
        .agents
        .get_mut(&row.asked.asker)
        .and_then(|runtime| runtime.transcript.as_mut())
        .and_then(|transcript| transcript.set_update_request(row.to_proto()));
    if let Some(entry) = entry {
        factory.send_change(&inner, &row.asked.asker, crate::transcript::Change::Entry(entry));
        // Whether it waits shows with the agent.
        factory.broadcast_workspace(&inner);
    }
}

/// Moves a card from `from` to `to` (a state as kept), shows it as it is
/// now, and returns it; None if it wasn't in `from`.
fn change(factory: &Factory, id: &str, from: &str, to: &str, error: &str) -> Option<Row> {
    let changed = factory
        .store
        .db()
        .execute(
            "UPDATE update_requests SET state = ?3, error = CASE WHEN ?4 = '' THEN error ELSE ?4 END WHERE id = ?1 AND state = ?2",
            params![id, from, to, error],
        )
        .unwrap_or(0);
    if changed == 0 {
        return None;
    }
    let row = row(&factory.store, id)?;
    reshow(factory, &row);
    Some(row)
}

/// Decides a waiting card (`state` as kept), shows it as it is now, and
/// returns it; None if it wasn't waiting.
fn end(factory: &Factory, id: &str, state: &str, comment: &str, error: &str, replied: bool, device: &str) -> Option<Row> {
    let changed = factory
        .store
        .db()
        .execute(
            "UPDATE update_requests SET state = ?2, decided = ?3, comment = ?4, error = ?5, replied = ?6, device = ?7
             WHERE id = ?1 AND state = 'pending'",
            params![id, state, now_ms(), comment, error, replied, device],
        )
        .unwrap_or(0);
    if changed == 0 {
        return None;
    }
    let row = row(&factory.store, id)?;
    reshow(factory, &row);
    Some(row)
}

/// Claktory's sentence for History: "Rivet asked to update Claktory to
/// v0.1.33".
pub(crate) fn title(card: &v1::UpdateRequest, names: &std::collections::HashMap<String, String>) -> String {
    let asker = names.get(&card.asker_id).cloned().unwrap_or_else(|| card.asker_id.clone());
    format!("{asker} asked to update Claktory to {}", card.to)
}

/// Tells the asker, in Claktory's words.
fn tell_asker(factory: &Arc<Factory>, asker: &str, summary: String, text: String) {
    factory.deliver_event(asker, text, host_event(summary));
}

/// Tells the asker how the person decided, when nothing more will come of
/// it: declined, replied to, or failed.
fn tell(factory: &Arc<Factory>, row: &Row) {
    let person = factory.person_capitalized();
    let about = format!("updating Claktory to {}", row.card.to);
    let note = crate::decisions::note(&person, &row.comment);
    let (summary, text) = match row.state() {
        State::Declined if row.replied => {
            let summary = format!("{person} replied to your request about {about}");
            let text = format!("{summary}; nothing was done. They say:\n\n{}\n\nIf it still fits, ask again with that in mind.", row.comment);
            (summary, text)
        }
        State::Declined => {
            let summary = format!("{person} declined {about}");
            (summary.clone(), format!("{summary}. Nothing was installed.{note}"))
        }
        State::Installed => {
            let summary = format!("{person} approved {about}");
            (summary.clone(), format!("{summary}: it went in. It changed only the app, so agents kept working.{note}"))
        }
        _ => {
            let summary = format!("{person} approved {about}, but it couldn't be installed");
            (summary.clone(), format!("{summary}: {}{note}", row.error))
        }
    };
    tell_asker(factory, &row.asked.asker, summary, text);
}

/// One decision at a time.
static BUSY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// DecideUpdateRequest: the person approves the card at `seq`, which then
/// does what Update does on the device that approved it (`by`, its name
/// and id; `app_path` as InstallUpdate's, "" from another machine), or
/// declines or replies to it.
pub(crate) async fn decide(
    factory: &Arc<Factory>,
    request: &v1::DecideUpdateRequest,
    app_path: &str,
    by: (&str, &str),
) -> Result<(), RequestError> {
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
            Some(v1::entry::Kind::UpdateRequest(card)) => card.id,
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
        return Ok(());
    }
    if !request.approve || request.reply {
        if let Some(row) = end(factory, &id, "declined", comment, "", request.reply, "") {
            tell(factory, &row);
        }
        return Ok(());
    }
    if request.digest != found.card.digest {
        reshow(factory, &found);
        return Err(RequestError::Proposal("This changed since you read it. Look at it again.".to_owned()));
    }
    let (card, bound) = match work_out(factory, &found.asked).await {
        Ok(worked) => worked,
        Err(why) => {
            if let Some(row) = end(factory, &id, "failed", comment, &why, false, by.0) {
                tell(factory, &row);
            }
            return Ok(());
        }
    };
    let mut now = card;
    now.id = found.card.id.clone();
    now.state = State::Pending.into();
    now.created_ms = found.card.created_ms;
    now.digest = digest(&now, &bound);
    if now.digest != found.card.digest {
        factory.store.db().execute(
            "UPDATE update_requests SET card = ?2, bound = ?3 WHERE id = ?1 AND state = 'pending'",
            params![id, now.encode_to_vec(), serde_json::to_string(&bound).unwrap_or_default()],
        )?;
        if let Some(row) = row(&factory.store, &id) {
            reshow(factory, &row);
        }
        return Err(RequestError::Proposal("This changed since you read it. Look at it again.".to_owned()));
    }
    // Approved before it goes in: a backend update stops this one soon
    // after, and the next start tells the asker how it went.
    let Some(approved) = end(factory, &id, "approved", comment, "", false, by.0) else { return Ok(()) };
    tracing::info!(request = %id, agent, to = %approved.card.to, device = %by.0, "the person approved an agent's update request");
    let expected = super::Expected {
        version: approved.card.to.clone(),
        backend_sha256: approved.bound.backend_sha256.clone(),
        asker: agent.to_owned(),
        request: id.clone(),
    };
    match factory.install_update_expected(app_path, by, Some(expected)).await {
        Ok(()) if approved.card.app_only => {
            if let Some(row) = change(factory, &id, "approved", "installed", "") {
                tell(factory, &row);
            }
            Ok(())
        }
        Ok(()) => Ok(()),
        Err(error) => {
            if let Some(row) = change(factory, &id, "approved", "failed", &error.to_string()) {
                tell(factory, &row);
            }
            Err(error)
        }
    }
}

/// The update an approved card started is in: this backend is its version
/// and passed its trial (or had none). Tells the asker, once.
pub(crate) fn restarted(factory: &Arc<Factory>) {
    let Some(record) = factory.lock().last_update.clone().filter(|record| !record.request.is_empty()) else { return };
    if record.to != super::VERSION {
        return;
    }
    if let Some(row) = change(factory, &record.request, "approved", "installed", "") {
        let summary = format!("Claktory restarted on {}", row.card.to);
        let text = format!("{summary}: the update you asked for is in, approved on {}.", row.device);
        tell_asker(factory, &row.asked.asker, summary, text);
    }
}

/// At start, after agents took up their work: an approved card's update
/// that went in and needs no trial is done, and one this backend went back
/// from failed. Either way the asker is told, once (the card leaves
/// APPROVED). One on trial is told when it passes (`restarted`).
pub(crate) fn after_start(factory: &Arc<Factory>) {
    let Some(record) = factory.lock().last_update.clone().filter(|record| !record.request.is_empty()) else { return };
    if record.to == super::VERSION {
        if !super::on_trial(&factory.home) {
            restarted(factory);
        }
        return;
    }
    let why = super::failed_reason(&factory.home);
    let error = format!("Claktory tried {} but it didn't start, so it went back to {}.{why}", record.to, super::VERSION);
    if let Some(row) = change(factory, &record.request, "approved", "failed", &error) {
        let summary = format!("Claktory went back to {}", super::VERSION);
        tell_asker(factory, &row.asked.asker, summary, error);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_digest_binds_what_the_card_shows_and_the_programs_not_how_it_went() {
        let card = v1::UpdateRequest {
            id: "u1".into(),
            asker_id: "rivet".into(),
            reason: "a fix".into(),
            from: "v0.1.32".into(),
            to: "v0.1.33".into(),
            backend: "v0.1.33".into(),
            app: true,
            ..Default::default()
        };
        let bound = Bound { backend_sha256: "aa".into(), app_sha256: "bb".into() };
        let first = digest(&card, &bound);
        let decided = v1::UpdateRequest { state: State::Approved.into(), device: "Mac".into(), comment: "ok".into(), created_ms: 9, ..card.clone() };
        assert_eq!(digest(&decided, &bound), first, "how it went isn't bound");
        for changed in [
            v1::UpdateRequest { to: "v0.1.34".into(), ..card.clone() },
            v1::UpdateRequest { app_only: true, ..card.clone() },
            v1::UpdateRequest { reason: "another".into(), ..card.clone() },
        ] {
            assert_ne!(digest(&changed, &bound), first, "{changed:?}");
        }
        assert_ne!(digest(&card, &Bound { backend_sha256: "ab".into(), ..bound.clone() }), first, "the backend's bytes");
        assert_ne!(digest(&card, &Bound { app_sha256: String::new(), ..bound }), first, "the app's");
    }

    /// Approving the card is refused to exactly whom InstallUpdate is: the
    /// Windows app's token may do both, an agent's command neither.
    #[test]
    fn approving_takes_the_class_of_installing() {
        use v1::client_message::Body;
        let approve = Body::DecideUpdateRequest(v1::DecideUpdateRequest { approve: true, ..Default::default() });
        let install = Body::InstallUpdate(v1::InstallUpdate::default());
        assert_eq!(crate::authority::class(&approve), crate::authority::class(&install));
    }
}
