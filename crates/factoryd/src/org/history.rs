//! What agents changed in the organization, kept for good: each write an
//! agent made through the org app (a document published, a waiting device
//! decided, the door given a grant), with the person or people whose
//! grants let it. A person's own writes go in their Device activity.
//! Claktory never changes or deletes a row: the table refuses it. It's a
//! log, not proof: until agents run as a user of their own, one with a
//! shell on the org Claktory could edit factory.db itself.

use rusqlite::params;

use crate::factory::Factory;
use crate::grants::Permission;
use claktory_link::{Place, Principal};

/// The table, and the triggers that keep it as written.
pub(crate) const SCHEMA: &str = "
-- One row per write an agent made through the org app: when (ms), the
-- agent (its principal), the app, what it did ('publish', 'decide-device',
-- 'set-door-grant'), what it did it to, and who gave the grants it used (a
-- JSON list of principals; 'organization' for a grant the organization
-- itself published, 'unknown' when no one grant allowed it).
CREATE TABLE org_agent_writes (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    agent TEXT NOT NULL,
    app TEXT NOT NULL,
    what TEXT NOT NULL,
    subject TEXT NOT NULL,
    granted_by TEXT NOT NULL
);
CREATE TRIGGER org_agent_writes_never_changed BEFORE UPDATE ON org_agent_writes
BEGIN SELECT RAISE(ABORT, 'org_agent_writes is kept as written'); END;
CREATE TRIGGER org_agent_writes_never_deleted BEFORE DELETE ON org_agent_writes
BEGIN SELECT RAISE(ABORT, 'org_agent_writes is kept as written'); END;
";

/// What `granted_by` names for a grant no person gave: one the
/// organization published itself.
const ORGANIZATION: &str = "organization";
/// What `granted_by` says when no one grant record allowed the write.
const UNKNOWN: &str = "unknown";

/// Keeps a row for `agent`'s write through `app`: `what` it did, to
/// `subject`, using `permissions` at `place`. Only agents' writes are kept;
/// anyone else's is passed over.
pub(crate) fn record(factory: &Factory, agent: &Principal, app: &str, what: &str, subject: &str, permissions: &[Permission], place: &Place) {
    if !matches!(agent, Principal::Agent { .. }) {
        return;
    }
    let mut givers: Vec<String> = permissions
        .iter()
        .flat_map(|permission| crate::feed::grantors(factory, agent, *permission, place))
        .map(|by| if by.is_empty() { ORGANIZATION.to_owned() } else { by })
        .collect();
    givers.sort();
    givers.dedup();
    if givers.is_empty() {
        givers.push(UNKNOWN.to_owned());
    }
    let givers = serde_json::to_string(&givers).unwrap_or_default();
    let kept = factory.store.db().execute(
        "INSERT INTO org_agent_writes (at, agent, app, what, subject, granted_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![crate::transcript::now_ms(), agent.to_string(), app, what, subject, givers],
    );
    // The write stands either way, so its record going missing is told,
    // never silent.
    if let Err(error) = kept {
        tracing::error!(%error, %agent, what, subject, "couldn't keep an agent's write to the organization");
        let config = factory.lock().config.clone();
        let settings = crate::notify::settings(factory);
        let note = crate::notify::Note::new(factory_protocol::v1::NotifyKind::Alert, "host".to_owned(), config.claktory_name());
        let what = format!("An agent's change to your organization wasn't recorded. {agent} made it ({what} {subject}); Claktory's log has why.");
        let (_, delivered) = crate::notify::alert(factory, &config, &settings, note, &what, "");
        tracing::info!(?delivered, "told the organization's admins an agent's change wasn't recorded");
    }
}

/// Tests: the rows kept, oldest first: (agent, what, subject, granted_by).
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn agent_writes_for_tests(factory: &Factory) -> Vec<(String, String, String, Vec<String>)> {
    let db = factory.store.db();
    let Ok(mut statement) = db.prepare("SELECT agent, what, subject, granted_by FROM org_agent_writes ORDER BY id") else { return Vec::new() };
    statement
        .query_map([], |row| {
            let givers: String = row.get(3)?;
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, serde_json::from_str(&givers).unwrap_or_default()))
        })
        .and_then(Iterator::collect)
        .unwrap_or_default()
}

/// Tests: from now on no row can be kept, as if the database refused it.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn refuse_agent_writes_for_tests(factory: &Factory) {
    let made = factory.store.db().execute_batch(
        "CREATE TRIGGER org_agent_writes_refused BEFORE INSERT ON org_agent_writes BEGIN SELECT RAISE(ABORT, 'refused for a test'); END;",
    );
    made.expect("the trigger");
}

/// Tests: tries to change and to delete the rows kept: whether either
/// went through.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn agent_writes_changed_for_tests(factory: &Factory) -> bool {
    let db = factory.store.db();
    let changed = db.execute("UPDATE org_agent_writes SET granted_by = '[]'", []).is_ok();
    let deleted = db.execute("DELETE FROM org_agent_writes", []).is_ok();
    changed || deleted
}
