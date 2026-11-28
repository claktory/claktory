//! Computers' requests to join the account that stopped waiting, as the
//! account service tells this Claktory with the bell (`ended`), kept once
//! each for History (NEEDS_YOU_RECORD_KIND_SERVER_JOIN).

use claktory_account::protocol::{AuthorizationEnded, AuthorizationEnding};
use factory_protocol::v1::{self, ServerJoinEnded as Ended};
use rusqlite::{Connection, params};

pub(crate) const SCHEMA: &str = "
-- Computers' requests to join the account that stopped waiting
-- (crate::account::joins), once each, for History.
CREATE TABLE IF NOT EXISTS server_joins (
    -- The account service's request id.
    id TEXT PRIMARY KEY,
    -- What the computer called itself, and where the request came from,
    -- as the account service showed them.
    name TEXT NOT NULL,
    platform TEXT NOT NULL,
    ip TEXT NOT NULL,
    network TEXT NOT NULL,
    place TEXT NOT NULL,
    -- How it ended: v1::ServerJoinEnded.
    ended INTEGER NOT NULL,
    -- The device that approved or declined it, by its name.
    answered_by TEXT NOT NULL,
    asked_ms INTEGER NOT NULL,
    decided_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS server_joins_decided ON server_joins (decided_ms);
";

/// The longest of each text kept: the service cleans them, this bounds them.
const MOST: usize = 200;

/// A request to join that stopped, as kept.
pub(crate) struct Join {
    pub id: String,
    pub record: v1::ServerJoinRecord,
    pub asked_ms: i64,
    pub decided_ms: i64,
}

impl Join {
    /// Claktory's own sentence for it: never the computer's words.
    pub(crate) fn title(&self) -> &'static str {
        match self.record.ended() {
            Ended::Approved => "A computer joined your account",
            Ended::Declined => "A computer's request to join your account was declined",
            Ended::Expired => "A computer's request to join your account expired",
            Ended::TwoAtOnce => "Two computers asked to join your account at once, so neither was added",
            Ended::Stopped | Ended::Unspecified => "A computer's request to join your account stopped waiting",
        }
    }
}

fn cut(text: &str) -> String {
    text.chars().take(MOST).collect()
}

/// Keeps each of `ended` asked since `since_ms` (this Claktory's sign-in:
/// one from before it never showed here), once; how many were new or
/// learned how they ended.
pub(crate) fn keep(db: &Connection, ended: &[AuthorizationEnded], since_ms: i64) -> rusqlite::Result<usize> {
    let mut kept = 0;
    // The service counts whole seconds: one asked in the second it signed in counts.
    let since = since_ms.div_euclid(1000);
    for join in ended.iter().filter(|join| join.started >= since && !join.id.is_empty() && join.id.len() <= MOST) {
        let how = match join.how {
            AuthorizationEnding::Approved => Ended::Approved,
            AuthorizationEnding::Declined => Ended::Declined,
            AuthorizationEnding::Expired => Ended::Expired,
            AuthorizationEnding::TwoAtOnce => Ended::TwoAtOnce,
        };
        // One kept as having stopped, from a service that didn't say how,
        // learns how.
        kept += db.execute(
            "INSERT INTO server_joins (id, name, platform, ip, network, place, ended, answered_by, asked_ms, decided_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT (id) DO UPDATE SET name = ?2, platform = ?3, ip = ?4, network = ?5, place = ?6, ended = ?7,
                 answered_by = ?8, asked_ms = ?9, decided_ms = ?10
             WHERE server_joins.ended = ?11",
            params![
                join.id,
                cut(&join.says.name),
                cut(&join.says.platform),
                cut(&join.seen.ip),
                cut(&join.seen.network),
                cut(&join.seen.place),
                how as i32,
                cut(&join.answered_by),
                join.started.saturating_mul(1000),
                join.ended.saturating_mul(1000),
                Ended::Stopped as i32,
            ],
        )?;
    }
    Ok(kept)
}

/// Requests that left the waiting list, from a service that doesn't say
/// how they ended: each kept once as having stopped waiting, at `now_ms`.
pub(crate) fn stopped(db: &Connection, ids: &[String], now_ms: i64) -> rusqlite::Result<usize> {
    let mut kept = 0;
    for id in ids.iter().filter(|id| !id.is_empty() && id.len() <= MOST) {
        kept += db.execute(
            "INSERT OR IGNORE INTO server_joins (id, name, platform, ip, network, place, ended, answered_by, asked_ms, decided_ms)
             VALUES (?1, '', '', '', '', '', ?2, '', ?3, ?3)",
            params![id, Ended::Stopped as i32, now_ms],
        )?;
    }
    Ok(kept)
}

/// The requests that stopped in `[since, before)`, latest first, at most
/// `limit`.
pub(crate) fn between(db: &Connection, since: i64, before: i64, limit: i64) -> rusqlite::Result<Vec<Join>> {
    crate::store::query(
        db,
        "SELECT id, name, platform, ip, network, place, ended, answered_by, asked_ms, decided_ms FROM server_joins
         WHERE decided_ms >= ?1 AND decided_ms < ?2 ORDER BY decided_ms DESC, id DESC LIMIT ?3",
        params![since, before, limit],
        |row| {
            Ok(Join {
                id: row.get(0)?,
                record: v1::ServerJoinRecord {
                    name: row.get(1)?,
                    platform: row.get(2)?,
                    ip: row.get(3)?,
                    network: row.get(4)?,
                    place: row.get(5)?,
                    ended: row.get(6)?,
                    answered_by: row.get(7)?,
                },
                asked_ms: row.get(8)?,
                decided_ms: row.get(9)?,
            })
        },
    )
}

#[cfg(test)]
mod tests {
    use claktory_account::protocol::{AuthorizationSays, AuthorizationSeen};

    use super::*;

    fn ended(id: &str, how: AuthorizationEnding, started: i64) -> AuthorizationEnded {
        AuthorizationEnded {
            id: id.to_owned(),
            how,
            seen: AuthorizationSeen { ip: "203.0.113.9".into(), network: "Hetzner".into(), place: "Falkenstein".into() },
            says: AuthorizationSays { name: "box".into(), platform: "linux-x86_64".into(), version: "v0.1.29".into() },
            started,
            ended: started + 60,
            answered_by: "Matt's iPhone".into(),
        }
    }

    fn kept(db: &Connection) -> Vec<(String, Ended, String)> {
        between(db, 0, i64::MAX, 10).unwrap().into_iter().map(|join| (join.id, join.record.ended(), join.record.name)).collect()
    }

    #[test]
    fn a_request_is_kept_once_and_one_that_only_stopped_learns_how_it_ended() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA).unwrap();
        // From before this Claktory signed in: never shown here.
        assert_eq!(keep(&db, &[ended("old", AuthorizationEnding::Approved, 199)], 200_000).unwrap(), 0);
        // Asked in the second it signed in, which the service counts whole.
        assert_eq!(keep(&db, &[ended("same", AuthorizationEnding::Expired, 200)], 200_500).unwrap(), 1);
        db.execute("DELETE FROM server_joins", []).unwrap();
        // A service too old to say how: stopped waiting.
        assert_eq!(stopped(&db, &["a".to_owned()], 300_000).unwrap(), 1);
        assert_eq!(kept(&db), [("a".to_owned(), Ended::Stopped, String::new())]);
        // Told later: how, and what the card showed.
        assert_eq!(keep(&db, &[ended("a", AuthorizationEnding::Declined, 250)], 200_000).unwrap(), 1);
        assert_eq!(kept(&db), [("a".to_owned(), Ended::Declined, "box".to_owned())]);
        // Heard again at every bell: kept once, and never changed.
        assert_eq!(keep(&db, &[ended("a", AuthorizationEnding::Approved, 250)], 200_000).unwrap(), 0);
        assert_eq!(stopped(&db, &["a".to_owned()], 400_000).unwrap(), 0);
        assert_eq!(kept(&db), [("a".to_owned(), Ended::Declined, "box".to_owned())]);
    }
}
