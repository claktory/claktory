//! Members that only send: an admin agent such as Rivet asks the person,
//! on the same card as adding agents, to let an agent send to a pipe they
//! approved without reading it, or stops one at once, with pipes_sender
//! (`extensions::pipes`). The person chooses the same in the pipe's
//! settings (UpdatePipe.send_only); an admin agent only asks for an agent
//! that isn't one of the pipe's yet, or takes one that only sends out,
//! never touching members that read it. Each one it stops is kept in
//! `pipe_member_changes` for Needs you's history; one let send shows there
//! as the card the person approved.

use std::sync::Arc;

use rusqlite::params;

use super::handoff::label;
use super::{Record, State, change, checked_members_sending, line};
use crate::factory::{Factory, RequestError};
use crate::transcript::now_ms;

pub(crate) const SCHEMA: &str = "
-- Agents an admin agent let only send to a pipe, or stopped (#414), for
-- Needs you's history.
CREATE TABLE IF NOT EXISTS pipe_member_changes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    pipe TEXT NOT NULL,
    -- The agent let send or stopped, and the admin agent that did it.
    agent TEXT NOT NULL,
    by TEXT NOT NULL,
    -- 1: let it send; 0: stopped it.
    sends INTEGER NOT NULL,
    at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS pipe_member_changes_by_time ON pipe_member_changes (at);
";

/// A row of pipe_member_changes.
pub(crate) struct MemberChange {
    pub id: i64,
    pub pipe: String,
    pub agent: String,
    pub by: String,
    pub sends: bool,
    pub at: i64,
}

impl MemberChange {
    /// Claktory's sentence for it, with agents' names as they are now.
    pub(crate) fn title(&self, names: &std::collections::HashMap<String, String>) -> String {
        let name = |id: &str| names.get(id).cloned().unwrap_or_else(|| id.to_owned());
        sentence(&name(&self.by), &name(&self.agent), self.by == self.agent, self.sends)
    }
}

/// "Rivet let Mike send to this pipe without reading it", "Rivet stopped
/// sending to this pipe" (`itself`: `by` is the agent).
fn sentence(by: &str, agent: &str, itself: bool, sends: bool) -> String {
    match (sends, itself) {
        (true, true) => format!("{by} let itself send to this pipe without reading it"),
        (true, false) => format!("{by} let {agent} send to this pipe without reading it"),
        (false, true) => format!("{by} stopped sending to this pipe"),
        (false, false) => format!("{by} stopped {agent} sending to this pipe"),
    }
}

/// The changes made from `since` to before `before`, newest first, at most
/// `limit`.
pub(crate) fn between(db: &rusqlite::Connection, since: i64, before: i64, limit: i64) -> rusqlite::Result<Vec<MemberChange>> {
    let mut statement = db.prepare(
        "SELECT id, pipe, agent, by, sends, at FROM pipe_member_changes WHERE at >= ?1 AND at < ?2 ORDER BY at DESC, id DESC LIMIT ?3",
    )?;
    statement
        .query_map(params![since, before, limit], |row| {
            Ok(MemberChange {
                id: row.get(0)?,
                pipe: row.get(1)?,
                agent: row.get(2)?,
                by: row.get(3)?,
                sends: row.get(4)?,
                at: row.get(5)?,
            })
        })?
        .collect()
}

/// Whether `agent` can join the pipe only sending, as an admin agent asks
/// the person to let it (pipes_sender): the pipe must be one the person
/// approved and not closed, and the agent not one of its agents yet. The
/// pipe, and how it names the agent.
pub(crate) fn can_join(factory: &Arc<Factory>, pipe: &str, agent: &str) -> Result<(Record, String), String> {
    let record = open(factory, pipe)?;
    let name = factory.lock().config.agent(agent).map(|agent| agent.name.clone()).ok_or_else(|| format!("There's no agent \"{agent}\"."))?;
    let pipe_called = called(&record);
    if record.sends_only(agent) {
        return Err(format!("{name} already only sends to {pipe_called}."));
    }
    if record.members.iter().any(|id| id == agent) {
        return Err(format!("{name} is already one of the agents of {pipe_called}, reading it: only the person changes that, in the pipe's settings."));
    }
    // Any agent but a curator, in the pipe's project or not.
    checked_members_sending(factory, &record, &[agent.to_owned()], &[agent.to_owned()]).map_err(|error| refused(&error))?;
    // One that reads another pipe uses no other.
    let members = [agent.to_owned()];
    let roles = super::sealed::Roles { members: &members, lead: "", bound: "" };
    super::sealed::check(factory, pipe, &roles).map_err(|error| refused(&error))?;
    // Joining would lift a limit kept after a pipe, which only the person
    // does, in that pipe's settings.
    if factory.pipes.quarantined(agent) {
        return Err(format!("{name} is still limited after a pipe: only the person lets it go, in that pipe's settings."));
    }
    Ok((record, name))
}

/// The pipe, when it's one the person approved and not closed.
fn open(factory: &Factory, pipe: &str) -> Result<Record, String> {
    let record = factory.pipes.get(pipe).ok_or_else(|| "That pipe is gone.".to_owned())?;
    if !record.approved || record.state == State::Closed || !record.granted() {
        return Err(format!(
            "The pipe {} isn't one the person approved, or it's closed: agents use a pipe only once they approve it.",
            label(&record).trim_start_matches("pipe ")
        ));
    }
    Ok(record)
}

/// `by` (an admin agent, checked by its caller) stops `agent` sending to
/// the pipe, at once: a narrowing. Only an agent that only sends is taken
/// out. What it says it did.
pub(crate) fn stop(factory: &Arc<Factory>, by: &str, pipe: &str, agent: &str) -> Result<String, String> {
    let record = open(factory, pipe)?;
    let (name, by_name) = {
        let inner = factory.lock();
        let name = inner.config.agent(agent).map(|agent| agent.name.clone()).ok_or_else(|| format!("There's no agent \"{agent}\"."))?;
        let by_name = inner.config.agent(by).map_or_else(|| by.to_owned(), |agent| agent.name.clone());
        (name, by_name)
    };
    let pipe_called = called(&record);
    // Checked again as it changes, so nothing in between slips past.
    let changed = change(factory, pipe, |record| {
        let member = record.members.iter().any(|id| id == agent);
        match (member, record.sends_only(agent)) {
            (false, _) => Err(format!("{name} isn't one of the agents of {pipe_called}.")),
            (true, false) => {
                Err(format!("{name} reads {pipe_called}, so it doesn't only send: only the person takes it out, in the pipe's settings."))
            }
            (true, true) => {
                record.members.retain(|id| id != agent);
                record.send_only.retain(|id| id != agent);
                Ok(())
            }
        }
    });
    match changed {
        None => return Err("That pipe is gone.".to_owned()),
        Some(Err(error)) => return Err(error),
        Some(Ok(())) => {}
    }
    if let Err(error) = factory.store.db().execute(
        "INSERT INTO pipe_member_changes (pipe, agent, by, sends, at) VALUES (?1, ?2, ?3, 0, ?4)",
        params![pipe, agent, by, now_ms()],
    ) {
        tracing::error!(pipe, agent, %error, "could not keep a change of who sends to a pipe");
    }
    line(factory, pipe, format!("{}.", sentence(&by_name, &name, agent == by, false)));
    factory.broadcast_workspace(&factory.lock());
    Ok(if agent == by {
        format!("You no longer send to {pipe_called}. The person sees this in Needs you's history.")
    } else {
        format!("{name} no longer sends to {pipe_called}. The person sees this in Needs you's history.")
    })
}

/// The pipe as an admin agent reads it: the person's name for it, else its id.
fn called(record: &Record) -> String {
    format!("the pipe {}", label(record).trim_start_matches("pipe "))
}

/// A refusal of the member check, as the agent reads it.
fn refused(error: &RequestError) -> String {
    match error {
        RequestError::Pipe(text) => text.clone(),
        other => other.to_string(),
    }
}
