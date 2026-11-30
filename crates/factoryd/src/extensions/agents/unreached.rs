//! Agents a message couldn't reach because their computer was offline.
//!
//! An agent placed on another computer runs only while that computer is
//! connected. While it isn't, a message from another agent is refused at
//! once, saying so, rather than waiting where the sender can't see it; the
//! sender is told again, once, when the computer is back, so it can try
//! then, even after Claktory restarted meanwhile. Only who tried to reach
//! whom is kept, in factory.db (`SCHEMA`): agent and computer ids, never
//! what they wrote. A removed computer's record goes with it.

use std::sync::Arc;

use rusqlite::params;

use crate::computers::Offline;
use crate::factory::Factory;

pub(crate) const SCHEMA: &str = "
-- Who tried to message an agent whose computer was offline
-- (extensions/agents/unreached.rs), to be told once when it's back: ids
-- only, never what they wrote.
CREATE TABLE unreached (
    computer TEXT NOT NULL,
    sender TEXT NOT NULL,
    agent TEXT NOT NULL,
    PRIMARY KEY (computer, sender, agent)
);
";

/// Why an agent can't be reached now: the computer it's placed on, as the
/// person named it, isn't connected.
pub(crate) struct Down {
    pub(crate) computer: String,
    pub(crate) name: String,
    why: Offline,
}

impl Down {
    /// "its computer, Build box, is offline": for a sentence about the agent.
    pub(crate) fn said(&self) -> String {
        match &self.why {
            Offline::OtherVersion => format!("its computer, {}, runs another version of Claktory until it updates", self.name),
            Offline::Away | Offline::Removed => format!("its computer, {}, is offline", self.name),
            Offline::NoContainment(_) => format!("its computer, {}, can't contain agents' commands", self.name),
        }
    }
}

/// The computer `agent` is placed on, when it isn't connected now.
pub(crate) fn down(factory: &Factory, agent: &str) -> Option<Down> {
    let (there, why) = factory.computers.unreachable(factory, agent)?;
    Some(Down { computer: there.computer, name: there.name, why })
}

/// What `sender` is told when `label` ("Mei (mei)") can't be reached, and
/// kept so it's told again when the computer is back.
pub(crate) fn refuse(factory: &Factory, sender: &str, agent: &str, label: &str, down: &Down) -> String {
    let kept = factory.store.db().execute(
        "INSERT OR IGNORE INTO unreached (computer, sender, agent) VALUES (?1, ?2, ?3)",
        params![down.computer, sender, agent],
    );
    if let Err(error) = kept {
        tracing::warn!(%error, "could not keep who tried to message an agent on an offline computer");
    }
    format!(
        "{label} can't be reached now: {}, so nothing was sent. You'll get an event when it's back, so you can try again then.",
        down.said()
    )
}

/// The computer `computer` is connected again: each agent that tried to
/// message an agent there meanwhile is told, once.
pub(crate) fn back_online(factory: &Arc<Factory>, computer: &str) {
    let tried = match taken(factory, computer) {
        Ok(tried) if !tried.is_empty() => tried,
        Ok(_) => return,
        Err(error) => {
            tracing::warn!(%error, "could not read who tried to message an agent on a computer that's back");
            return;
        }
    };
    let told: Vec<(String, String)> = {
        let inner = factory.lock();
        let config = &inner.config;
        tried
            .into_iter()
            .filter_map(|(sender, agent)| {
                let to = config.agent(&agent)?;
                config.agent(&sender)?;
                let text = format!(
                    "You tried to message {} ({}) while its computer was offline. It's back, so you can try now.",
                    to.name, to.id
                );
                Some((sender, text))
            })
            .collect()
    };
    for (sender, text) in told {
        factory.deliver_event(&sender, text, crate::factory::host_event(String::new()));
    }
}

/// Who tried to reach an agent on `computer`, as (sender, agent), taken so
/// each is told once.
fn taken(factory: &Factory, computer: &str) -> rusqlite::Result<Vec<(String, String)>> {
    let mut db = factory.store.db();
    let transaction = db.transaction()?;
    let tried = crate::store::query(
        &transaction,
        "SELECT sender, agent FROM unreached WHERE computer = ?1 ORDER BY sender, agent",
        params![computer],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    transaction.execute("DELETE FROM unreached WHERE computer = ?1", params![computer])?;
    transaction.commit()?;
    Ok(tried)
}

/// `computer` was removed: nobody is told it's back.
pub(crate) fn forget(factory: &Factory, computer: &str) {
    if let Err(error) = factory.store.db().execute("DELETE FROM unreached WHERE computer = ?1", params![computer]) {
        tracing::warn!(%error, "could not forget who tried to message agents on a removed computer");
    }
}
