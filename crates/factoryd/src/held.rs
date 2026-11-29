//! Answers held for Undo: the person's final answer to a
//! request waits a few seconds (`DEFAULT_HOLD`, or what their app asked
//! for, up to `MOST_HOLD`) before it's delivered, so a misclick can be taken
//! back (UndoAnswer). Nothing the answer does happens before delivery: it's
//! handled then exactly as it would have been at once (`answer_now`). Held
//! answers are kept in factory.db, so a restart delivers them; one that
//! carries a secret's value or a vault proof is never held, so no value
//! waits on disk.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use factory_protocol::v1::{self, client_message::Body as Request};
use prost::Message as _;
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::factory::{Factory, RequestError};
use crate::transcript::now_ms;

pub(crate) const SCHEMA: &str = "
-- Answers held for Undo (held.rs): the request as the app sent it
-- (ClientMessage, encoded), who sent it (JSON), and when it goes (ms).
CREATE TABLE held_answers (
    id TEXT PRIMARY KEY,
    request BLOB NOT NULL,
    who TEXT NOT NULL,
    held INTEGER NOT NULL,
    deliver_at INTEGER NOT NULL
);
";

/// How long an answer is held when the app doesn't say.
const DEFAULT_HOLD: u32 = 6_000;
/// The longest an app may ask for.
const MOST_HOLD: u32 = 30_000;
/// How long an answer whose delivery failed stays listed, with why.
const FAILED_SHOWN: Duration = Duration::from_secs(10);

/// Who answered, as the request is handled at delivery.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Who {
    pub sent_from: factory_agent::SentFrom,
    /// The paired device's id, "local" for this computer's app.
    pub device_id: String,
    pub authority: Authority,
}

/// The connection's authority, as kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Authority {
    Person,
    TestPerson,
    Tool,
    LocalUncontained,
    Member,
}

impl From<crate::authority::Authority> for Authority {
    fn from(authority: crate::authority::Authority) -> Authority {
        match authority {
            crate::authority::Authority::Person => Authority::Person,
            crate::authority::Authority::TestPerson => Authority::TestPerson,
            crate::authority::Authority::Tool => Authority::Tool,
            crate::authority::Authority::LocalUncontained => Authority::LocalUncontained,
            crate::authority::Authority::Member => Authority::Member,
        }
    }
}

/// A Device activity row recorded at delivery: who, what, and whether it's
/// a row only when it fails (`Described::Attempt`).
pub(crate) type Activity = (crate::activity::Actor, crate::activity::Entry, bool);

struct Held {
    request: Request,
    who: Who,
    shown: v1::HeldAnswer,
    /// Not kept across a restart: delivered then, it has no row.
    activity: Option<Activity>,
}

/// The answers held now, and those whose delivery failed, for a while.
#[derive(Default)]
pub struct HeldAnswers {
    list: Mutex<Vec<Held>>,
}

impl HeldAnswers {
    fn list(&self) -> MutexGuard<'_, Vec<Held>> {
        self.list.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the request answers, for every device to hide it, when it's one
/// that's held; None when it goes at once.
pub(crate) fn holds(request: &Request) -> Option<v1::HeldAnswer> {
    let shown = |name: &str| v1::HeldAnswer { request: name.to_owned(), ..Default::default() };
    let held = match request {
        Request::AnswerAsk(answer) if !answer.reply => {
            v1::HeldAnswer { agent_id: answer.agent_id.clone(), seq: answer.seq, ..shown("AnswerAsk") }
        }
        Request::DecideSecretApproval(decide) if !decide.reply => {
            v1::HeldAnswer { agent_id: decide.agent_id.clone(), seq: decide.seq, ..shown("DecideSecretApproval") }
        }
        Request::DecidePipeMessage(decide) if !decide.reply => {
            v1::HeldAnswer { pipe_id: decide.pipe_id.clone(), seq: decide.seq, ..shown("DecidePipeMessage") }
        }
        Request::ApprovePipe(approve) if !approve.reply => {
            v1::HeldAnswer { pipe_id: approve.pipe_id.clone(), target_id: approve.card_id.clone(), ..shown("ApprovePipe") }
        }
        Request::AcceptPipeIdentity(accept) => {
            v1::HeldAnswer { pipe_id: accept.pipe_id.clone(), target_id: accept.card_id.clone(), ..shown("AcceptPipeIdentity") }
        }
        Request::DecidePipeReports(decide) => v1::HeldAnswer { pipe_id: decide.pipe_id.clone(), ..shown("DecidePipeReports") },
        Request::DismissPipeStart(dismiss) => {
            v1::HeldAnswer { agent_id: dismiss.agent_id.clone(), target_id: dismiss.start_id.clone(), ..shown("DismissPipeStart") }
        }
        Request::DecideProposal(decide) if !decide.reply => v1::HeldAnswer {
            agent_id: decide.agent_id.clone(),
            chat_id: decide.chat_id.clone(),
            target_id: decide.proposal_id.clone(),
            ..shown("DecideProposal")
        },
        Request::DecideSuggestion(decide) if !decide.reply => {
            v1::HeldAnswer { target_id: decide.thread_id.clone(), ..shown("DecideSuggestion") }
        }
        Request::DecideAppAccess(decide) if !decide.reply => {
            v1::HeldAnswer { agent_id: decide.agent_id.clone(), seq: decide.seq, ..shown("DecideAppAccess") }
        }
        Request::DecideAppGrant(decide) if !decide.reply => {
            v1::HeldAnswer { agent_id: decide.agent_id.clone(), seq: decide.seq, ..shown("DecideAppGrant") }
        }
        // A value or a vault proof never waits on disk.
        Request::DecideSecretRequest(decide) if !decide.reply && decide.entries.is_empty() && decide.proof.is_none() => {
            v1::HeldAnswer { agent_id: decide.agent_id.clone(), target_id: decide.request_id.clone(), ..shown("DecideSecretRequest") }
        }
        Request::ApproveDevice(approve) => v1::HeldAnswer { target_id: approve.device_id.clone(), ..shown("ApproveDevice") },
        Request::DenyDevice(deny) => v1::HeldAnswer { target_id: deny.device_id.clone(), ..shown("DenyDevice") },
        _ => return None,
    };
    Some(held)
}

/// Holds `request`, which `holds` named, for `hold_ms` (0 for the default),
/// and delivers it then unless it's taken back.
pub(crate) fn hold(
    factory: &Arc<Factory>,
    request: Request,
    shown: v1::HeldAnswer,
    who: Who,
    activity: Option<Activity>,
    hold_ms: u32,
) -> v1::AnswerHeld {
    let hold = if hold_ms == 0 { DEFAULT_HOLD } else { hold_ms.min(MOST_HOLD) };
    let now = now_ms();
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).expect("the system's random source");
    let id = crate::encoding::hex(&random);
    let shown = v1::HeldAnswer { id: id.clone(), held_ms: now, deliver_at_ms: now + i64::from(hold), ..shown };
    let encoded = v1::ClientMessage { body: Some(request.clone()), ..Default::default() }.encode_to_vec();
    let kept = factory.store.db().execute(
        "INSERT INTO held_answers (id, request, who, held, deliver_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, encoded, serde_json::to_string(&who).unwrap_or_default(), now, shown.deliver_at_ms],
    );
    if let Err(error) = kept {
        // Still held, for this run: a restart meanwhile loses it, as a
        // request lost in transit would be.
        tracing::error!(%error, "could not keep a held answer");
    }
    let answer = v1::AnswerHeld { id: id.clone(), deliver_at_ms: shown.deliver_at_ms };
    factory.held.list().push(Held { request, who, shown, activity });
    factory.broadcast_workspace(&factory.lock());
    deliver_at(factory, id, answer.deliver_at_ms);
    answer
}

fn deliver_at(factory: &Arc<Factory>, id: String, at_ms: i64) {
    let factory = factory.clone();
    tokio::spawn(async move {
        let wait = u64::try_from(at_ms - now_ms()).unwrap_or(0);
        tokio::time::sleep(Duration::from_millis(wait)).await;
        deliver(&factory, &id).await;
    });
}

/// Delivers a held answer, unless it was taken back.
async fn deliver(factory: &Arc<Factory>, id: &str) {
    let held = {
        let mut list = factory.held.list();
        let Some(at) = list.iter().position(|held| held.shown.id == id && held.shown.error.is_empty()) else { return };
        list.remove(at)
    };
    forget(factory, id);
    let deciding = crate::answered_on::before(factory, Some(&held.request));
    let result = if still_paired(factory, &held.who.device_id) {
        answer_now(factory, held.request.clone(), &held.who).await
    } else {
        Err(RequestError::Account(v1::ErrorCode::InvalidRequest, REMOVED.to_owned()))
    };
    crate::answered_on::after(factory, deciding, &held.who.device_id, &held.who.sent_from.device);
    if let Some((actor, entry, attempt)) = &held.activity {
        let outcome = match &result {
            Ok(()) => v1::ActivityOutcome::Done,
            Err(error) => crate::activity::outcome(&v1::server_message::Body::Error(v1::Error { code: error.code().into(), message: error.to_string(), ..Default::default() }), false),
        };
        if !(*attempt && outcome == v1::ActivityOutcome::Done) {
            crate::activity::record(factory, actor, entry, outcome);
        }
    }
    match result {
        Ok(()) => factory.broadcast_workspace(&factory.lock()),
        Err(error) => {
            tracing::info!(request = %held.shown.request, %error, "a held answer couldn't be delivered");
            let shown = v1::HeldAnswer { error: error.to_string(), ..held.shown };
            factory.held.list().push(Held { shown, ..held });
            factory.broadcast_workspace(&factory.lock());
            let factory = factory.clone();
            let id = id.to_owned();
            tokio::spawn(async move {
                tokio::time::sleep(FAILED_SHOWN).await;
                factory.held.list().retain(|held| held.shown.id != id);
                factory.broadcast_workspace(&factory.lock());
            });
        }
    }
}

/// Why an answer from a device removed while it was held never goes.
const REMOVED: &str = "The device it was answered on was removed, so it wasn't sent.";

/// Whether the device an answer came from may still act as the person:
/// this computer's app, or a device still paired (a removed phone's last
/// answer, a pairing approved say, never goes).
fn still_paired(factory: &Factory, device_id: &str) -> bool {
    device_id == crate::remote::LOCAL_DEVICE
        || crate::remote::devices(&factory.home).is_ok_and(|devices| devices.iter().any(|device| device.id == device_id))
}

fn forget(factory: &Factory, id: &str) {
    if let Err(error) = factory.store.db().execute("DELETE FROM held_answers WHERE id = ?1", [id]) {
        tracing::error!(%error, "could not forget a held answer");
    }
}

/// UndoAnswer: takes a held answer back before it's delivered; only the
/// device that answered (`device_id`, its connection's) can.
pub(crate) fn undo(factory: &Factory, request: &v1::UndoAnswer, device_id: &str) -> Result<(), RequestError> {
    {
        let mut list = factory.held.list();
        let Some(at) = list.iter().position(|held| held.shown.id == request.id && held.shown.error.is_empty()) else {
            return Err(RequestError::Account(v1::ErrorCode::AlreadySent, "Already sent.".to_owned()));
        };
        if list[at].who.device_id != device_id {
            return Err(RequestError::Account(v1::ErrorCode::PersonOnly, "Only the device it was answered on can take it back.".to_owned()));
        }
        list.remove(at);
    }
    forget(factory, &request.id);
    factory.broadcast_workspace(&factory.lock());
    Ok(())
}

/// What every person's device is shown: the answers held now.
pub(crate) fn view(factory: &Factory) -> Vec<v1::HeldAnswer> {
    factory.held.list().iter().map(|held| held.shown.clone()).collect()
}

/// Tests: delivers every answer held now, without waiting.
#[doc(hidden)]
pub async fn deliver_all_for_test(factory: &Arc<Factory>) {
    let ids: Vec<String> = factory.held.list().iter().map(|held| held.shown.id.clone()).collect();
    for id in ids {
        deliver(factory, &id).await;
    }
}

/// A held answer as kept: id, the request encoded, who (JSON), when it was
/// held and when it goes.
type Kept = (String, Vec<u8>, String, i64, i64);

/// At start: what was held when Claktory stopped goes when it was due, or
/// now.
pub fn resume(factory: &Arc<Factory>) {
    let read = || -> rusqlite::Result<Vec<Kept>> {
        let db = factory.store.db();
        let mut statement = db.prepare("SELECT id, request, who, held, deliver_at FROM held_answers ORDER BY held")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)))?;
        rows.collect()
    };
    let rows = read().unwrap_or_else(|error| {
        tracing::error!(%error, "could not read the held answers");
        Vec::new()
    });
    for (id, encoded, who, held_ms, deliver_at_ms) in rows {
        let request = v1::ClientMessage::decode(encoded.as_slice()).ok().and_then(|message| message.body);
        let who: Option<Who> = serde_json::from_str(&who).ok();
        let (Some(request), Some(who)) = (request, who) else {
            tracing::error!(%id, "dropping a held answer that can't be read");
            forget(factory, &id);
            continue;
        };
        let Some(shown) = holds(&request) else {
            forget(factory, &id);
            continue;
        };
        let shown = v1::HeldAnswer { id: id.clone(), held_ms, deliver_at_ms, ..shown };
        factory.held.list().push(Held { request, who, shown, activity: None });
        deliver_at(factory, id, deliver_at_ms);
    }
}

/// What handling an answer comes to, boxed (`answer_now`).
pub(crate) type Answering<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), RequestError>> + Send + 'a>>;

/// Handles an answer now: what the request does, at once or at the end of
/// its hold. Not itself async: each kind's own future is boxed, so the
/// stack of whatever awaits it holds only that one's (a debug build gives
/// every arm of an async match its own room).
pub(crate) fn answer_now<'a>(factory: &'a Arc<Factory>, request: Request, who: &'a Who) -> Answering<'a> {
    let now = |result: Result<(), RequestError>| -> Answering<'a> { Box::pin(std::future::ready(result)) };
    match request {
        Request::AnswerAsk(request) => {
            Box::pin(async move { crate::extensions::ask::answer(factory, &request, &who.sent_from.device).await })
        }
        Request::DecideSecretApproval(request) => Box::pin(async move { crate::pipes::agents::decide(factory, &request).await }),
        Request::DecidePipeMessage(request) => now(crate::pipes::decide_message(factory, &request)),
        Request::ApprovePipe(request) => Box::pin(async move { crate::pipes::approve(factory, &request).await }),
        Request::AcceptPipeIdentity(request) => now(crate::pipes::identity::accept_request(factory, &request)),
        Request::DecidePipeReports(request) => {
            now(crate::pipes::handoff::decide_waiting(factory, &request.pipe_id, request.send).map_err(RequestError::Remote))
        }
        Request::DismissPipeStart(request) => now(crate::pipes::start::dismiss(factory, &request)),
        Request::DecideProposal(request) => {
            // A chat's proposal names the chat instead of an agent.
            let from = if request.chat_id.is_empty() { &request.agent_id } else { &request.chat_id };
            // The test person's decision reaches Rivet as its own, never as the person's.
            let by = (who.authority == Authority::TestPerson).then_some(&who.sent_from);
            now(crate::proposals::decide(
                factory,
                from,
                &request.proposal_id,
                request.approve,
                request.reply,
                &request.comment,
                request.revision,
                &request.reviewed_digest,
                by,
            ))
        }
        Request::DecideSuggestion(request) => now(factory.decide_suggestion(&request)),
        Request::DecideAppAccess(request) => Box::pin(async move { crate::apps::access::decide(factory, &request).await }),
        Request::DecideAppGrant(request) => Box::pin(async move { crate::user_apps::decide(factory, &request).await }),
        Request::DecideSecretRequest(request) => now(crate::vault::requests::decide_request(factory, &request)),
        Request::ApproveDevice(request) => Box::pin(async move {
            let tool = who.authority == Authority::Tool;
            let asker = crate::remote::Asker { device: who.device_id.clone(), tool, from_terminal: tool && request.from_terminal };
            factory.approve_device(&asker, &request.device_id, &request.number).await
        }),
        Request::DenyDevice(request) => Box::pin(async move { factory.deny_device(&request.device_id).await }),
        other => now(Err(RequestError::Account(v1::ErrorCode::InvalidRequest, format!("{other:?} isn't an answer.")))),
    }
}
