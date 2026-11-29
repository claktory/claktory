//! Since when each of Claktory's own Needs you items has waited, for their
//! heads ("Secrets · 10 min"): the Workspace's `*_since_ms` fields, in ms
//! since 1970, 0 when unknown. Each is when the Workspace first showed it
//! raised, and is forgotten once it isn't. An item whose state outlives a
//! restart (a question asked and not answered, a place refused) keeps its
//! time across restarts; one Claktory finds again after a restart (agents
//! waiting, the lid) starts again. One already raised when Claktory first
//! kept these says 0: its time was never known.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use factory_protocol::v1;
use rusqlite::params;

use crate::store::Store;

pub(crate) const SCHEMA: &str = "
-- When each of Claktory's own Needs you items that outlives a restart was
-- raised, by item; 0 when unknown. 'baseline' is there until the first
-- Workspace after it was made, whose raised items' times are unknown.
CREATE TABLE since_raised (key TEXT PRIMARY KEY, since_ms INTEGER NOT NULL);
INSERT INTO since_raised (key, since_ms) VALUES ('baseline', 0);
";

const BASELINE: &str = "baseline";

/// Whether an item's time outlives a restart.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kept {
    Restarts,
    Memory,
}

#[derive(Default)]
struct Times {
    raised: HashMap<String, (i64, Kept)>,
    /// The first Workspace since the table was made is still to come.
    baseline: bool,
}

#[derive(Default)]
pub(crate) struct Since(Mutex<Times>);

impl Since {
    pub(crate) fn load(store: &Store) -> Since {
        let db = store.db();
        let read = db.prepare("SELECT key, since_ms FROM since_raised").and_then(|mut statement| {
            statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?.collect::<Result<Vec<_>, _>>()
        });
        let mut times = Times::default();
        match read {
            Ok(rows) => {
                for (key, since) in rows {
                    if key == BASELINE {
                        times.baseline = true;
                    } else {
                        times.raised.insert(key, (since, Kept::Restarts));
                    }
                }
            }
            Err(error) => tracing::error!(%error, "could not read when Claktory's own requests were raised"),
        }
        Since(Mutex::new(times))
    }

    /// Fills in the Workspace's `*_since_ms` from what it shows raised.
    pub(crate) fn stamp(&self, store: &Store, workspace: &mut v1::Workspace, now: i64) {
        let mut pass = Pass { times: crate::locking::lock(&self.0), seen: HashSet::new(), now, store };
        for wait in &mut workspace.provider_waits {
            wait.since_ms = pass.raised(format!("provider_wait:{}", wait.provider_id), Kept::Memory);
        }
        if let Some(vault) = workspace.vault.as_mut() {
            vault.agents_waiting_since_ms = pass.raised_if(vault.agents_waiting, "vault:agents_waiting", Kept::Memory);
            vault.recovery_key_unconfirmed_since_ms = pass.raised_if(vault.recovery_key_unconfirmed, "vault:recovery_key", Kept::Restarts);
        }
        if let Some(keep) = workspace.keep_awake.as_mut() {
            keep.ask_since_ms = pass.raised_if(keep.ask, "keep_awake:ask", Kept::Restarts);
            let stuck = keep.lid_closed() == v1::LidClosedState::LidClosedStuck;
            keep.lid_closed_stuck_since_ms = pass.raised_if(stuck, "keep_awake:lid_stuck", Kept::Memory);
        }
        if let Some(service) = workspace.backend_service.as_mut() {
            let by_hand = service.state() == v1::BackendServiceState::ByHand;
            service.by_hand_since_ms = pass.raised_if(by_hand, "backend_service:by_hand", Kept::Restarts);
        }
        for place in &mut workspace.protected_places {
            place.needs_you_since_ms = pass.raised_if(place.needs_you, &format!("protected:{}", place.root), Kept::Restarts);
        }
        pass.end();
    }
}

/// One Workspace's look at what's raised: what it doesn't see raised is
/// forgotten at its end.
struct Pass<'a> {
    times: std::sync::MutexGuard<'a, Times>,
    seen: HashSet<String>,
    now: i64,
    store: &'a Store,
}

impl Pass<'_> {
    fn raised_if(&mut self, on: bool, key: &str, kept: Kept) -> i64 {
        if on { self.raised(key.to_owned(), kept) } else { 0 }
    }

    /// Since when `key` has been raised: now if it's new, 0 if it was
    /// raised before Claktory kept these.
    fn raised(&mut self, key: String, kept: Kept) -> i64 {
        self.seen.insert(key.clone());
        if let Some((since, _)) = self.times.raised.get(&key) {
            return *since;
        }
        let since = if self.times.baseline && kept == Kept::Restarts { 0 } else { self.now };
        if kept == Kept::Restarts {
            let kept = self.store.db().execute("INSERT OR REPLACE INTO since_raised (key, since_ms) VALUES (?1, ?2)", params![key, since]);
            if let Err(error) = kept {
                tracing::warn!(%error, "could not keep when a request was raised");
            }
        }
        self.times.raised.insert(key, (since, kept));
        since
    }

    fn end(mut self) {
        let gone: Vec<(String, Kept)> =
            self.times.raised.iter().filter(|(key, _)| !self.seen.contains(*key)).map(|(key, (_, kept))| (key.clone(), *kept)).collect();
        for (key, kept) in gone {
            self.times.raised.remove(&key);
            if kept == Kept::Restarts
                && let Err(error) = self.store.db().execute("DELETE FROM since_raised WHERE key = ?1", [&key])
            {
                tracing::warn!(%error, "could not forget when a request was raised");
            }
        }
        if self.times.baseline {
            self.times.baseline = false;
            if let Err(error) = self.store.db().execute("DELETE FROM since_raised WHERE key = ?1", [BASELINE]) {
                tracing::warn!(%error, "could not record that request times are kept");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        let path = std::env::temp_dir().join(format!("since-test-{}-{}.db", std::process::id(), crate::transcript::now_ms()));
        let _ = std::fs::remove_file(&path);
        Store::open(&path).expect("store")
    }

    fn raised(asking: bool, waiting: bool, place: bool) -> v1::Workspace {
        v1::Workspace {
            keep_awake: Some(v1::KeepAwake { ask: asking, ..Default::default() }),
            provider_waits: if waiting { vec![v1::ProviderWait { provider_id: "anthropic".into(), ..Default::default() }] } else { Vec::new() },
            protected_places: vec![v1::ProtectedPlace { root: "/Users/ana/Documents".into(), needs_you: place, ..Default::default() }],
            ..Default::default()
        }
    }

    fn times(workspace: &v1::Workspace) -> (i64, i64, i64) {
        (
            workspace.keep_awake.as_ref().map_or(-1, |keep| keep.ask_since_ms),
            workspace.provider_waits.first().map_or(-1, |wait| wait.since_ms),
            workspace.protected_places[0].needs_you_since_ms,
        )
    }

    #[test]
    fn a_request_s_time_is_when_it_was_first_shown_and_kept_across_restarts_while_its_state_is() {
        let store = store();
        // Raised before Claktory kept these: unknown.
        let since = Since::load(&store);
        let mut workspace = raised(true, false, false);
        since.stamp(&store, &mut workspace, 1_000);
        assert_eq!(times(&workspace), (0, -1, 0));

        let mut workspace = raised(true, true, true);
        since.stamp(&store, &mut workspace, 2_000);
        assert_eq!(times(&workspace), (0, 2_000, 2_000), "new ones from now on");
        let mut workspace = raised(true, true, true);
        since.stamp(&store, &mut workspace, 9_000);
        assert_eq!(times(&workspace), (0, 2_000, 2_000), "kept while raised");

        // A restart keeps what outlives it; a wait starts again.
        let since = Since::load(&store);
        let mut workspace = raised(true, true, true);
        since.stamp(&store, &mut workspace, 10_000);
        assert_eq!(times(&workspace), (0, 10_000, 2_000));

        // Answered, then raised again: a new time.
        let mut workspace = raised(false, false, false);
        since.stamp(&store, &mut workspace, 11_000);
        assert_eq!(times(&workspace), (0, -1, 0));
        let since = Since::load(&store);
        let mut workspace = raised(true, true, true);
        since.stamp(&store, &mut workspace, 12_000);
        assert_eq!(times(&workspace), (12_000, 12_000, 12_000));
    }
}
