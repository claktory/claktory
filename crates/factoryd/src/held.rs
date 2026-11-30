//! Answers held for Undo: the person's final answer to a
//! request waits a few seconds (`DEFAULT_HOLD`, or what their app asked
//! for, up to `MOST_HOLD`) before it's delivered, so a misclick can be taken
//! back (UndoAnswer). Nothing the answer does happens before delivery: it's
//! handled then exactly as it would have been at once (`answer_now`). Held
//! answers are kept in factory.db, so a restart delivers them; one that
//! carries a secret's value or a vault proof is never held, so no value
//! waits on disk.

use std::collections::{BTreeMap, BTreeSet};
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
    /// With `Authority::Member`: the device of the organization's person it
    /// was, checked again at delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<Member>,
}

/// A device let in by its organization's pass (`crate::org::members`), as
/// kept with its answer.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Member {
    /// The person it asked as.
    pub person: String,
    /// The key it connected with (hex).
    pub endpoint: String,
    /// The pass it showed.
    pub pass: String,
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

impl From<Authority> for crate::authority::Authority {
    fn from(authority: Authority) -> crate::authority::Authority {
        match authority {
            Authority::Person => crate::authority::Authority::Person,
            Authority::TestPerson => crate::authority::Authority::TestPerson,
            Authority::Tool => crate::authority::Authority::Tool,
            Authority::LocalUncontained => crate::authority::Authority::LocalUncontained,
            Authority::Member => crate::authority::Authority::Member,
        }
    }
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
    /// Other cards it answers, beside `shown`'s: an admin agent's copy of
    /// a secret request's card (an agent's or a chat's id, and its seq).
    also: Vec<(String, u64)>,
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

/// What the request answers, for every device to hide it, when it's held
/// for Undo now; None when it goes at once. A procedure's Done on a step
/// before its last goes at once, as a reply does, so the next step shows
/// straight away: only the answer that finishes the card (the last step's
/// Done, or Can't do this, which stops it) waits.
pub(crate) fn holds_now(factory: &Factory, request: &Request) -> Option<v1::HeldAnswer> {
    if let Request::AnswerAsk(answer) = request
        && let Some(step) = answer.step
        && !answer.dismiss
        && !answer.reply
        && steps_after(factory, answer, step)
    {
        return None;
    }
    holds(factory, request)
}

/// Whether the procedure `answer` is about has steps after `step`. Not
/// known (its conversation isn't loaded, or the card is gone): no, so the
/// answer waits as before.
fn steps_after(factory: &Factory, answer: &v1::AnswerAsk, step: u32) -> bool {
    let inner = factory.lock();
    let entry = inner.agents.get(&answer.agent_id).and_then(|runtime| runtime.transcript.as_ref()).and_then(|transcript| transcript.entry(answer.seq));
    match entry.and_then(|entry| entry.kind.as_ref()) {
        Some(v1::entry::Kind::AskPerson(ask)) => (step as usize) + 1 < ask.steps.len(),
        _ => false,
    }
}

/// What the request answers, for every device to hide it, when it's one
/// that's held; None when it goes at once.
pub(crate) fn holds(factory: &Factory, request: &Request) -> Option<v1::HeldAnswer> {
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
        // Its card's seq in the asker's conversation, which the answer
        // doesn't say: with it, the card leaves Needs you and offers Undo
        // as any other answered card does.
        Request::DecideSecretRequest(decide) if !decide.reply && decide.entries.is_empty() && decide.proof.is_none() => v1::HeldAnswer {
            agent_id: decide.agent_id.clone(),
            target_id: decide.request_id.clone(),
            seq: secret_request_cards(factory, &decide.agent_id, &decide.request_id).first().map_or(0, |(_, seq)| *seq),
            ..shown("DecideSecretRequest")
        },
        Request::ApproveDevice(approve) => v1::HeldAnswer { target_id: approve.device_id.clone(), ..shown("ApproveDevice") },
        Request::DenyDevice(deny) => v1::HeldAnswer { target_id: deny.device_id.clone(), ..shown("DenyDevice") },
        _ => return None,
    };
    Some(held)
}

/// The cards showing the secret request `id` that `asker` made: its own,
/// then its admin agent's copy, which waits for the person too; each
/// conversation's id and the card's seq. Only conversations held in memory,
/// as every one with a card waiting is.
fn secret_request_cards(factory: &Factory, asker: &str, id: &str) -> Vec<(String, u64)> {
    let inner = factory.lock();
    let card = |agent: &str| {
        inner.agents.get(agent)?.transcript.as_ref()?.in_memory().rev().find_map(|entry| match &entry.kind {
            Some(v1::entry::Kind::SecretRequest(shown)) if shown.id == id => Some((entry.seq, shown.admin_agent_id.clone())),
            _ => None,
        })
    };
    let Some((seq, admin)) = card(asker) else { return Vec::new() };
    let mut cards = vec![(asker.to_owned(), seq)];
    if !admin.is_empty()
        && admin != asker
        && let Some((seq, _)) = card(&admin)
    {
        cards.push((admin, seq));
    }
    cards
}

/// The cards `request` answers beside the one `holds` names.
fn also_answers(factory: &Factory, request: &Request) -> Vec<(String, u64)> {
    match request {
        Request::DecideSecretRequest(decide) => {
            secret_request_cards(factory, &decide.agent_id, &decide.request_id).into_iter().skip(1).collect()
        }
        _ => Vec::new(),
    }
}

/// Holds `request`, which `holds` named, for `hold_ms` (0 for the default),
/// and delivers it then unless it's taken back.
pub(crate) async fn hold(
    factory: &Arc<Factory>,
    request: Request,
    shown: v1::HeldAnswer,
    who: Who,
    activity: Option<Activity>,
    hold_ms: u32,
) -> Result<v1::AnswerHeld, RequestError> {
    // A wrong number is refused at once, as it would be unheld, and
    // counts as a try: only an Allow that would let the device in waits.
    if let Request::ApproveDevice(approve) = &request
        && !held_already(&factory.held.list(), &shown)
        && let Err(refused) = factory.check_device_number(&approve.device_id, &approve.number).await
    {
        record(factory, activity.as_ref(), Some(&refused));
        return Err(refused);
    }
    let hold = if hold_ms == 0 { DEFAULT_HOLD } else { hold_ms.min(MOST_HOLD) };
    let now = now_ms();
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).expect("the system's random source");
    let id = crate::encoding::hex(&random);
    let shown = v1::HeldAnswer { id: id.clone(), held_ms: now, deliver_at_ms: now + i64::from(hold), ..shown };
    let encoded = v1::ClientMessage { body: Some(request.clone()), ..Default::default() }.encode_to_vec();
    let answerer = serde_json::to_string(&who).unwrap_or_default();
    let answer = v1::AnswerHeld { id: id.clone(), deliver_at_ms: shown.deliver_at_ms };
    {
        let mut list = factory.held.list();
        if held_already(&list, &shown) {
            return Err(RequestError::Account(v1::ErrorCode::InvalidRequest, ANSWERED_ALREADY.to_owned()));
        }
        let also = also_answers(factory, &request);
        list.push(Held { request, who, shown, activity, also });
    }
    let kept = factory.store.db().execute(
        "INSERT INTO held_answers (id, request, who, held, deliver_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, encoded, answerer, now, answer.deliver_at_ms],
    );
    if let Err(error) = kept {
        // Still held, for this run: a restart meanwhile loses it, as a
        // request lost in transit would be.
        tracing::error!(%error, "could not keep a held answer");
    }
    factory.broadcast_workspace(&factory.lock());
    deliver_at(factory, id, answer.deliver_at_ms);
    Ok(answer)
}

/// Why a second answer to a request whose answer is held is refused: the
/// first goes unless it's taken back.
const ANSWERED_ALREADY: &str = "You answered this already. Undo that answer to change it.";

/// Why `request`, an answer that goes at once, is refused: another
/// answer to the same request is held now.
pub(crate) fn answered_already(factory: &Factory, request: &Request) -> Result<(), RequestError> {
    match holds(factory, request) {
        Some(shown) if held_already(&factory.held.list(), &shown) => {
            Err(RequestError::Account(v1::ErrorCode::InvalidRequest, ANSWERED_ALREADY.to_owned()))
        }
        _ => Ok(()),
    }
}

/// Whether an answer to the request `shown` answers is held now.
fn held_already(list: &[Held], shown: &v1::HeldAnswer) -> bool {
    list.iter().any(|held| held.shown.error.is_empty() && same_request(&held.shown, shown))
}

/// Whether two held answers answer the same request: the same kind, about
/// the same thing.
fn same_request(one: &v1::HeldAnswer, other: &v1::HeldAnswer) -> bool {
    (one.request.as_str(), one.agent_id.as_str(), one.chat_id.as_str(), one.pipe_id.as_str(), one.target_id.as_str(), one.seq)
        == (
            other.request.as_str(),
            other.agent_id.as_str(),
            other.chat_id.as_str(),
            other.pipe_id.as_str(),
            other.target_id.as_str(),
            other.seq,
        )
}

/// The cards an answer held now answers, which wait for the person no
/// longer while it's held: shown so on every device, and waiting again if
/// it's taken back or can't go.
pub(crate) struct Answered {
    /// An agent's or a chat's id, and the card's seq.
    conversations: std::collections::HashSet<(String, u64)>,
    /// A pipe's id, and its message's seq.
    pipes: std::collections::HashSet<(String, u64)>,
}

impl Answered {
    pub(crate) fn now(factory: &Factory) -> Answered {
        let mut answered = Answered { conversations: Default::default(), pipes: Default::default() };
        for held in factory.held.list().iter().filter(|held| held.shown.error.is_empty() && held.shown.seq != 0) {
            match &held.request {
                Request::DecidePipeMessage(_) => answered.pipes.insert((held.shown.pipe_id.clone(), held.shown.seq)),
                _ => answered.conversations.insert((held.shown.agent_id.clone(), held.shown.seq)),
            };
            answered.conversations.extend(held.also.iter().cloned());
        }
        answered
    }

    /// `seqs`, an agent's or a chat's waiting cards, without those answered.
    pub(crate) fn waiting(&self, conversation: &str, mut seqs: Vec<u64>) -> Vec<u64> {
        seqs.retain(|&seq| !self.conversations.contains(&(conversation.to_owned(), seq)));
        seqs
    }

    /// `versions`, by the waiting cards' seqs, without those answered.
    pub(crate) fn versions(&self, conversation: &str, mut versions: BTreeMap<u64, u64>) -> BTreeMap<u64, u64> {
        versions.retain(|&seq, _| !self.conversations.contains(&(conversation.to_owned(), seq)));
        versions
    }

    /// Whether the card at `seq` in `conversation` is answered.
    pub(crate) fn answers(&self, conversation: &str, seq: u64) -> bool {
        self.conversations.contains(&(conversation.to_owned(), seq))
    }

    /// What was seen waiting in `conversation` (`seen`) that still counts as
    /// seen: what waits now, and what an answer held now answers, so a card
    /// that comes back with Undo isn't new to notify of.
    pub(crate) fn seen(&self, conversation: &str, seen: &BTreeSet<u64>, waiting: &BTreeSet<u64>) -> BTreeSet<u64> {
        seen.iter().copied().filter(|&seq| self.answers(conversation, seq)).chain(waiting.iter().copied()).collect()
    }

    /// The same for a pipe's messages.
    pub(crate) fn pipe_seen(&self, pipe: &str, seen: &BTreeSet<u64>, waiting: &BTreeSet<u64>) -> BTreeSet<u64> {
        seen.iter().copied().filter(|&seq| self.pipes.contains(&(pipe.to_owned(), seq))).chain(waiting.iter().copied()).collect()
    }

    /// `seqs`, a pipe's messages waiting for the person, without those
    /// answered.
    pub(crate) fn pipe_waiting(&self, pipe: &str, mut seqs: Vec<u64>) -> Vec<u64> {
        seqs.retain(|&seq| !self.pipes.contains(&(pipe.to_owned(), seq)));
        seqs
    }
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
    let result = match still_allowed(factory, &held.who, &held.request) {
        Ok(()) => answer_now(factory, held.request.clone(), &held.who).await,
        Err(refused) => Err(refused),
    };
    crate::answered_on::after(factory, deciding, &held.who.device_id, &held.who.sent_from.device);
    record(factory, held.activity.as_ref(), result.as_ref().err());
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

/// The answer's Device activity row, with how it went: done, or refused
/// for `error`.
fn record(factory: &Factory, activity: Option<&Activity>, error: Option<&RequestError>) {
    let Some((actor, entry, attempt)) = activity else { return };
    let outcome = match error {
        None => v1::ActivityOutcome::Done,
        Some(error) => crate::activity::outcome(
            &v1::server_message::Body::Error(v1::Error { code: error.code().into(), message: error.to_string(), ..Default::default() }),
            false,
        ),
    };
    if !(*attempt && outcome == v1::ActivityOutcome::Done) {
        crate::activity::record(factory, actor, entry, outcome);
    }
}

/// Why an answer from a device removed while it was held never goes.
const REMOVED: &str = "The device it was answered on was removed, so it wasn't sent.";

/// Whether the answer may still go as it came, asked again at delivery so
/// nothing taken away while it was held acts after: the device that sent
/// it is still let in (this computer's app, a device still paired, or one
/// its organization still lists under the same person: a removed phone's
/// last answer, a pairing approved say, never goes), and who it asks as
/// still holds the grant.
fn still_allowed(factory: &Factory, who: &Who, request: &Request) -> Result<(), RequestError> {
    let refusal = |(code, reason): (v1::ErrorCode, String)| RequestError::Account(code, reason);
    let person = match (who.authority, &who.member) {
        (Authority::Member, Some(member)) => {
            let device = crate::org::members::check(factory, &member.endpoint, &member.pass).map_err(|refused| {
                let error = refused.error();
                refusal((error.code(), error.message))
            })?;
            if device.person.to_string() != member.person {
                return Err(refusal((v1::ErrorCode::Unauthorized, REMOVED.to_owned())));
            }
            Some(device.person)
        }
        (Authority::Member, None) => return Err(refusal(not_granted())),
        (_, _) if !still_paired(factory, &who.device_id) => {
            return Err(refusal((v1::ErrorCode::InvalidRequest, REMOVED.to_owned())));
        }
        (_, _) => None,
    };
    let Some(asker) = crate::connection::asker_of(who.authority.into(), person) else { return Err(refusal(not_granted())) };
    match crate::grants::refused(factory, &asker, request) {
        Some((code, reason)) => Err(refusal((code, reason.to_owned()))),
        None => Ok(()),
    }
}

fn not_granted() -> (v1::ErrorCode, String) {
    let (code, reason) = crate::grants::not_granted();
    (code, reason.to_owned())
}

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
            return Err(RequestError::Account(
                v1::ErrorCode::PersonOnly,
                "Only the device it was answered on can take it back.".to_owned(),
            ));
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

/// Tests: the answers held now, and those whose delivery failed, as every
/// device that may see them is shown them.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn view_for_tests(factory: &Factory) -> Vec<v1::HeldAnswer> {
    view(factory)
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
        let Some(shown) = holds(factory, &request) else {
            forget(factory, &id);
            continue;
        };
        let shown = v1::HeldAnswer { id: id.clone(), held_ms, deliver_at_ms, ..shown };
        let also = also_answers(factory, &request);
        factory.held.list().push(Held { request, who, shown, activity: None, also });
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
