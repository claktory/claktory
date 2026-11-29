//! A placed agent waits for its computer while that computer is offline,
//! rather than failing: a run held before it starts waits for as long as
//! the computer is away, and a tool call held mid-run waits up to `HOLD`,
//! then fails saying so. Both carry on by themselves once the computer is
//! back (`came_back`); neither ever runs anywhere else meanwhile. While it
//! waits, its run stays open (`status` WORKING), messages and events queue,
//! its character sleeps, and Stop ends the wait.

use std::sync::{Arc, Weak};
use std::time::Duration;

use factory_protocol::v1::NoticeLevel;

use crate::factory::Factory;

/// How long a tool call held mid-run waits for its computer.
pub(crate) const HOLD: Duration = Duration::from_secs(10 * 60);

/// How often a wait looks again whether it's over, besides being woken
/// when a computer comes back: for a Stop, or the agent moved or removed.
const LOOK: Duration = Duration::from_secs(1);

/// The agent shows waiting for its computer while this lives: until
/// `until_ms` (a held call), or 0 (a held run). Cleared however the wait
/// ends.
pub(crate) struct Waiting {
    factory: Weak<Factory>,
    agent: String,
    epoch: u64,
}

impl Waiting {
    /// Starts showing the agent's wait, saying so in its conversation.
    pub(crate) fn start(factory: &Arc<Factory>, agent: &str, until_ms: i64, notice: String) -> Option<Waiting> {
        let mut inner = factory.lock();
        let runtime = inner.agents.get_mut(agent)?;
        runtime.computer_wait = Some(until_ms);
        let epoch = runtime.epoch;
        if let Some(transcript) = runtime.transcript.as_mut() {
            let entry = transcript.notice(notice, NoticeLevel::Info);
            factory.send_change(&inner, agent, crate::transcript::Change::Entry(entry));
        }
        factory.broadcast_workspace(&inner);
        Some(Waiting { factory: Arc::downgrade(factory), agent: agent.to_owned(), epoch })
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let Some(factory) = self.factory.upgrade() else { return };
        let mut inner = factory.lock();
        let Some(runtime) = inner.agents.get_mut(&self.agent).filter(|runtime| runtime.epoch == self.epoch) else { return };
        if runtime.computer_wait.take().is_some() {
            factory.broadcast_workspace(&inner);
        }
    }
}

/// Before a placed agent's run takes what's queued: while its computer is
/// offline, it waits for it. True to go on (the computer is back, the agent
/// isn't on another computer any more, or there's nothing to run there);
/// false when the person stopped it meanwhile: it's idle then, what's
/// queued kept for its next run.
pub(crate) async fn before_run(factory: &Arc<Factory>, agent: &str) -> bool {
    let back = factory.computers.back();
    let mut waiting: Option<Waiting> = None;
    loop {
        let came = back.notified();
        tokio::pin!(came);
        came.as_mut().enable();
        let Some((there, _)) = factory.computers.unreachable(factory, agent) else { return true };
        let name = {
            let mut inner = factory.lock();
            let name = inner.config.agent(agent).map(|agent| agent.name.clone()).unwrap_or_default();
            let Some(runtime) = inner.agents.get_mut(agent) else { return true };
            // Compacting while idle needs no computer, and with nothing
            // queued the run ends anyway.
            let compacts = runtime.compact.is_some_and(|reason| reason != factory_agent::compaction::Reason::Idle);
            if !runtime.has_ready() && !compacts {
                return true;
            }
            if runtime.stopped {
                runtime.running = false;
                drop(inner);
                drop(waiting);
                factory.broadcast_workspace(&factory.lock());
                tracing::info!(agent, "stopped while it waited for its computer");
                return false;
            }
            name
        };
        if waiting.is_none() {
            tracing::info!(agent, computer = %there.computer, "waiting for its computer to come back");
            let notice = format!("{} is offline, so {name} waits for it and carries on by itself once it's back.", there.name);
            waiting = Waiting::start(factory, agent, 0, notice);
        }
        tokio::select! {
            () = came => {}
            () = tokio::time::sleep(LOOK) => {}
        }
    }
}

/// A tool call's wait for its computer, until `until_ms`: woken when a
/// computer comes back, or after a moment to look again.
pub(crate) async fn a_moment(factory: &Weak<Factory>, until_ms: i64) {
    let Some(back) = factory.upgrade().map(|factory| factory.computers.back()) else { return };
    let left = until_ms.saturating_sub(crate::transcript::now_ms()).max(0);
    let look = LOOK.min(Duration::from_millis(u64::try_from(left).unwrap_or(0)));
    tokio::select! {
        () = back.notified() => {}
        () = tokio::time::sleep(look) => {}
    }
}
