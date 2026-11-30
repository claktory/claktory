//! Deploying the organization's Claktories (interface 10 §3), on the org
//! Claktory: the org app's `deploy` checks what it can at once, makes the
//! deploy token as whoever drives it, writes the new Claktory's bootstrap
//! file (05) and answers a deploy's id; then the host is asked to make it.
//! The token and the file go to the host alone: never into an answer, a
//! record or History, since whoever holds the token could take the
//! Claktory's place in the directory with a key of their own.
//!
//! Each deploy is a row (`deploys`), kept across restarts: asking, then
//! started once the host made it, joined once its first pull took the
//! token, or failed with the host's words. A refusal forgets the token, so
//! a chat Claktory that wasn't made doesn't hold the organization's one
//! chat place for a day; an answer that never came keeps it, since the
//! Claktory may be starting all the same.

use std::sync::Arc;

use claktory_link::Principal;
use claktory_link::deploy::Deploys;
use claktory_link::document::Scope;

use crate::computers::deploy::{self as host, Done, Failed, Op};
use crate::factory::Factory;
use crate::feed::{self, Role};

pub(crate) const SCHEMA: &str = "
-- On the org Claktory: each Claktory deployed from here, by the id its
-- deploy answered: its name, the host asked (a computer id), what it's to
-- be (member or chat), its deploy token's random part (never the token),
-- where it is (asking, started, failed; joined is its token taken), the
-- host's words when it failed, its id on the host once made, and when it
-- was asked (Unix seconds).
CREATE TABLE org_deploys (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    host TEXT NOT NULL,
    role TEXT NOT NULL,
    token TEXT NOT NULL,
    state TEXT NOT NULL,
    why TEXT NOT NULL DEFAULT '',
    member TEXT,
    at INTEGER NOT NULL
);
";

/// Why a deploy isn't started.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    NotHere,
    Locked,
    Invalid(String),
}

/// Where a deploy is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Asking,
    Started,
    Joined,
    Failed,
}

/// A deploy, as `deploys` lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Deploying {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) host: String,
    pub(crate) role: Deploys,
    pub(crate) state: State,
    pub(crate) why: String,
    pub(crate) at: i64,
}

const RESTARTED: &str = "Claktory restarted before the host answered.";

fn now() -> i64 {
    crate::transcript::now_ms() / 1000
}

/// Deploys a Claktory named `name`, of `size`, on the host `computer`, as
/// `role`, for `by`, whose grants were checked: its deploy's id, once the
/// host is being asked.
pub(crate) fn deploy(
    factory: &Arc<Factory>,
    by: &Principal,
    name: &str,
    size: &str,
    computer: &str,
    role: Deploys,
) -> Result<String, Refused> {
    let Some(membership) = feed::membership(factory).filter(|membership| membership.role == Role::Org) else {
        return Err(Refused::NotHere);
    };
    if !factory.vault.is_open() {
        return Err(Refused::Locked);
    }
    let name = host::named(name).map_err(Refused::Invalid)?;
    let name = name.as_str();
    if crate::computers::host::Size::named(size).is_none() {
        return Err(Refused::Invalid(format!("\"{size}\" isn't a size: light, standard or large.")));
    }
    let Some(there) = factory.computers.computer(factory, computer) else {
        return Err(Refused::Invalid("There's no such computer.".to_owned()));
    };
    if factory.computers.role(factory, computer) != Some(factory_protocol::v1::ComputerRole::Host) {
        return Err(Refused::Invalid(format!("{} isn't a host, so it runs no Claktories.", there.name)));
    }
    if factory.computers.link_for_person(factory, computer).is_err() {
        return Err(Refused::Invalid(format!("{} is offline, so it can't be asked now.", there.name)));
    }
    let Some(arch) = crate::computers::org_run::arch_of(&there.os).map(str::to_owned) else {
        return Err(Refused::Invalid(format!("{} didn't say which processor it has.", there.name)));
    };
    let directory = feed::documents(factory)
        .into_iter()
        .find(|document| document.topic == "directory" && document.scope == Scope::Everyone)
        .and_then(|document| serde_json::from_value::<feed::Directory>(document.body).ok())
        .unwrap_or_default();
    let org_addresses = directory
        .places
        .iter()
        .find(|place| place.id == membership.publisher.hex())
        .map(|place| place.addresses.clone())
        .unwrap_or_default();
    let minted = super::bootstrap::mint(factory, name, role, &[], by).map_err(Refused::Invalid)?;
    let file = serde_json::json!({
        "v": 1,
        "role": super::bootstrap::role_name(role),
        "org": membership.org.b64(),
        "org_claktory": membership.publisher.hex(),
        "addresses": org_addresses,
        "relays": directory.relays,
        "deploy_token": minted.signed.as_str(),
    });
    let file = zeroize::Zeroizing::new(file.to_string());
    let id = new_id();
    let kept = factory.store.db().execute(
        "INSERT INTO org_deploys (id, name, host, role, token, state, at) VALUES (?1, ?2, ?3, ?4, ?5, 'asking', ?6)",
        rusqlite::params![id, name, computer, super::bootstrap::role_name(role), minted.id, now()],
    );
    if let Err(error) = kept {
        super::bootstrap::forget(factory, &minted.id);
        return Err(Refused::Invalid(format!("Couldn't keep the deploy: {error}.")));
    }
    tracing::info!(deploy = %id, host = computer, role = super::bootstrap::role_name(role), "deploying a Claktory");
    let (factory, deploy, computer, name, size, token) =
        (factory.clone(), id.clone(), computer.to_owned(), name.to_owned(), size.to_owned(), minted.id);
    tokio::spawn(async move {
        let asked = match host::image_for(factory.home.root(), &arch).await {
            Ok(image) => host::ask_telling(&factory, &computer, &Op::Create { name, image, size, bootstrap: file.to_string() }).await,
            Err(why) => Err(Failed::Refused(why)),
        };
        settle(&factory, &deploy, &token, asked);
    });
    Ok(id)
}

/// A new deploy's id: 16 random bytes, hex.
fn new_id() -> String {
    let random: [u8; 16] = crate::vault::crypto::random();
    random.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What the host answered for the deploy `id` of the token `token`.
fn settle(factory: &Factory, id: &str, token: &str, asked: Result<Done, Failed>) {
    let failed = |why: &str| {
        factory.store.db().execute("UPDATE org_deploys SET state = 'failed', why = ?2 WHERE id = ?1", rusqlite::params![id, why])
    };
    let kept = match asked {
        Ok(Done::Created { id: member, address }) => {
            super::bootstrap::reached_at(factory, token, &[address.to_string()]);
            factory.store.db().execute("UPDATE org_deploys SET state = 'started', member = ?2 WHERE id = ?1", rusqlite::params![id, member])
        }
        Ok(_) => failed("The host answered something else."),
        Err(Failed::Refused(why)) => {
            super::bootstrap::forget(factory, token);
            failed(&host_words(&why))
        }
        Err(Failed::Lost(why)) => failed(&host_words(&why)),
    };
    if let Err(error) = kept {
        tracing::error!(%error, deploy = id, "could not keep where a deploy is");
    }
}

/// A host's words as `deploys` shows them to whoever reads it, agents
/// included: one line of at most `WHY_MOST` characters.
fn host_words(why: &str) -> String {
    let line: String = why.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let line = line.trim();
    match line.char_indices().nth(WHY_MOST) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_owned(),
    }
}

const WHY_MOST: usize = 300;

/// The deploys from here, newest first.
pub(crate) fn deploys(factory: &Factory) -> Vec<Deploying> {
    let db = factory.store.db();
    let Ok(mut statement) = db.prepare(
        "SELECT d.id, d.name, d.host, d.role, d.state, d.why, d.at, t.taken_by IS NOT NULL
         FROM org_deploys d LEFT JOIN org_deploy_tokens t ON t.token = d.token ORDER BY d.at DESC, d.rowid DESC",
    ) else {
        return Vec::new();
    };
    let rows = statement.query_map([], |row| {
        let role: String = row.get(3)?;
        let state: String = row.get(4)?;
        let joined: bool = row.get(7)?;
        Ok(Deploying {
            id: row.get(0)?,
            name: row.get(1)?,
            host: row.get(2)?,
            role: if role == "chat" { Deploys::Chat } else { Deploys::Member },
            state: match state.as_str() {
                _ if joined => State::Joined,
                "started" => State::Started,
                "asking" => State::Asking,
                _ => State::Failed,
            },
            why: row.get(5)?,
            at: row.get(6)?,
        })
    });
    rows.map(|rows| rows.flatten().collect()).unwrap_or_default()
}

/// As the org Claktory starts serving: a deploy still asking was cut off
/// by a restart. One its host runs now, by its name, started; any other
/// failed, saying so.
pub(crate) fn resume(factory: &Arc<Factory>) {
    let asking: Vec<(String, String, String)> = {
        let db = factory.store.db();
        let Ok(mut statement) = db.prepare("SELECT id, host, name FROM org_deploys WHERE state = 'asking'") else { return };
        statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).map(|rows| rows.flatten().collect()).unwrap_or_default()
    };
    if asking.is_empty() {
        return;
    }
    let factory = factory.clone();
    tokio::spawn(async move {
        for (id, computer, name) in asking {
            let found =
                host::listed(&factory, &computer).await.ok().and_then(|listed| listed.into_iter().find(|member| member.name == name));
            let kept = match found {
                Some(member) => factory.store.db().execute(
                    "UPDATE org_deploys SET state = 'started', member = ?2 WHERE id = ?1 AND state = 'asking'",
                    rusqlite::params![id, member.id],
                ),
                None => factory.store.db().execute(
                    "UPDATE org_deploys SET state = 'failed', why = ?2 WHERE id = ?1 AND state = 'asking'",
                    rusqlite::params![id, RESTARTED],
                ),
            };
            if let Err(error) = kept {
                tracing::error!(%error, deploy = id, "could not keep where a deploy is");
            }
        }
    });
}

/// Tests: the deploy `id`'s token's random part, which never leaves the
/// org Claktory's records.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn token_of_for_tests(factory: &Factory, id: &str) -> Option<String> {
    use rusqlite::OptionalExtension;
    factory.store.db().query_row("SELECT token FROM org_deploys WHERE id = ?1", [id], |row| row.get(0)).optional().ok().flatten()
}

/// Tests: a deploy of `name` on `computer` still asking, as one is when
/// Claktory restarts before its host answered; its id.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn asking_for_tests(factory: &Factory, name: &str, computer: &str) -> String {
    let id = new_id();
    factory
        .store
        .db()
        .execute(
            "INSERT INTO org_deploys (id, name, host, role, token, state, at) VALUES (?1, ?2, ?3, 'member', '', 'asking', ?4)",
            rusqlite::params![id, name, computer, now()],
        )
        .expect("kept");
    id
}

/// Tests: what the org Claktory does with deploys still asking as it starts
/// serving (`resume`).
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn resume_for_tests(factory: &Arc<Factory>) {
    resume(factory);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hosts_words_show_as_one_line_of_at_most_300_characters() {
        assert_eq!(host_words("podman: no space\nleft\u{1b}[31m on device "), "podman: no space left [31m on device");
        let long = "é".repeat(400);
        let shown = host_words(&long);
        assert_eq!(shown.chars().count(), WHY_MOST + 1);
        assert!(shown.ends_with('…'));
        assert_eq!(host_words(&"x".repeat(WHY_MOST)), "x".repeat(WHY_MOST));
    }
}
