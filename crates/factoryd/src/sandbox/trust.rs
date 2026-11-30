//! The settings Claktory's trust rests on: the account
//! service (`account.service`), whether the account is on
//! (`account.enabled`) and the tunnel's relays (`remote.relays`). An admin
//! agent may write config.json while containment is on, so a steered
//! one could repoint the account or the relays by editing the file. While
//! containment is on, factoryd keeps those three as the person last set
//! them, in factory.db (which no contained command can write), and applies
//! the file's only when they match: a Person request (signing in at another
//! service, Settings' relays) records the new ones. Its other edits apply.

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::config::{Config, RemoteConfig};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Trusted {
    service: String,
    enabled: bool,
    relays: Vec<String>,
}

impl Trusted {
    fn of(config: &Config) -> Self {
        Trusted {
            service: config.account.service.clone(),
            enabled: config.account.enabled,
            relays: config.remote.as_ref().map(|remote| remote.relays.clone()).unwrap_or_default(),
        }
    }
}

fn read(db: &Connection) -> Option<Trusted> {
    let text: Option<String> =
        db.query_row("SELECT settings FROM sandbox_trusted WHERE id = 1", [], |row| row.get(0)).optional().ok().flatten();
    text.and_then(|text| serde_json::from_str(&text).ok())
}

/// Records `config`'s as the person's: it came from them (a request) or
/// from memory, which holds only theirs. Only while containment is on.
pub(crate) fn record(db: &Connection, config: &Config) {
    if !super::on_in(db) {
        return;
    }
    record_now(db, config);
}

/// Records `config`'s whether or not containment is on yet (turning it on).
pub(crate) fn record_now(db: &Connection, config: &Config) {
    let Ok(text) = serde_json::to_string(&Trusted::of(config)) else { return };
    if read(db).is_some_and(|kept| kept == Trusted::of(config)) {
        return;
    }
    if let Err(error) = db.execute(
        "INSERT INTO sandbox_trusted (id, settings) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET settings = excluded.settings",
        [text],
    ) {
        tracing::error!(%error, "couldn't record the account and relay settings");
    }
}

/// `config` read from the file, with the person's account and relay
/// settings put back over any it changed; which it changed, as the file's
/// keys. While containment is off, nothing's held. When nothing was
/// recorded yet (a home from before), the file's are taken as the person's.
pub(crate) fn hold(db: &Connection, config: &mut Config) -> Vec<&'static str> {
    if !super::on_in(db) {
        return Vec::new();
    }
    let Some(kept) = read(db) else {
        record_now(db, config);
        return Vec::new();
    };
    let mut held = Vec::new();
    if config.account.service != kept.service {
        config.account.service = kept.service.clone();
        held.push("account.service");
    }
    if config.account.enabled != kept.enabled {
        config.account.enabled = kept.enabled;
        held.push("account.enabled");
    }
    let relays = config.remote.as_ref().map(|remote| remote.relays.clone()).unwrap_or_default();
    if relays != kept.relays {
        config.remote.get_or_insert_with(RemoteConfig::default).relays = kept.relays;
        held.push("remote.relays");
    }
    held
}
