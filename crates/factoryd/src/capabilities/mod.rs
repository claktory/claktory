//! What the person lets an agent have Claktory do for it outside its
//! containment: so far, Homebrew (`homebrew`). Each is the person's choice
//! alone, kept in factory.db, which no agent's command can write, never in
//! config.json, which admin agents edit. An agent's command proves whose it
//! is with the agent's key (`Keys`), which only that agent's commands get.

pub(crate) mod asking;
pub mod homebrew;

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::factory::Factory;
use crate::locking::lock;

pub(crate) const SCHEMA: &str = "
-- What the person let each agent have Claktory do for it outside its
-- containment (capabilities): when, and with which options (JSON).
CREATE TABLE capabilities (
    agent TEXT NOT NULL,
    capability TEXT NOT NULL,
    options TEXT NOT NULL DEFAULT '{}',
    granted INTEGER NOT NULL,
    PRIMARY KEY (agent, capability)
);
-- What Homebrew installed for an agent that wasn't there before: all it may
-- upgrade or uninstall.
CREATE TABLE homebrew_installs (
    agent TEXT NOT NULL,
    name TEXT NOT NULL,
    cask INTEGER NOT NULL,
    installed INTEGER NOT NULL,
    PRIMARY KEY (agent, name, cask)
);
";

/// The variable an agent's commands find its key in.
pub const KEY_VARIABLE: &str = "CLAKTORY_AGENT_KEY";

/// A capability's options, as the person chose them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Options {
    /// Homebrew: apps (`--cask`) too.
    #[serde(default)]
    pub casks: bool,
}

/// Whether the person let `agent` have `capability`, and with what.
pub(crate) fn granted(factory: &Factory, agent: &str, capability: &str) -> Option<Options> {
    let db = factory.store.db();
    let options: Option<String> = rusqlite::OptionalExtension::optional(db.query_row(
        "SELECT options FROM capabilities WHERE agent = ?1 AND capability = ?2",
        [agent, capability],
        |row| row.get(0),
    ))
    .unwrap_or_else(|error| {
        tracing::error!(%agent, %capability, %error, "could not read what the person let an agent have");
        None
    });
    options.map(|options| serde_json::from_str(&options).unwrap_or_default())
}

/// Lets `agent` have `capability` with `options`: the person's choice.
pub(crate) fn grant(factory: &Factory, agent: &str, capability: &str, options: Options) -> rusqlite::Result<()> {
    let options = serde_json::to_string(&options).unwrap_or_else(|_| "{}".to_owned());
    factory.store.db().execute(
        "INSERT INTO capabilities (agent, capability, options, granted) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (agent, capability) DO UPDATE SET options = excluded.options",
        rusqlite::params![agent, capability, options, crate::transcript::now_ms()],
    )?;
    Ok(())
}

/// Takes `capability` back from `agent`. What it installed stays recorded,
/// so a later grant can still uninstall it.
pub(crate) fn revoke(factory: &Factory, agent: &str, capability: &str) -> rusqlite::Result<()> {
    factory.store.db().execute("DELETE FROM capabilities WHERE agent = ?1 AND capability = ?2", [agent, capability])?;
    Ok(())
}

/// `agent` is gone: nothing of its stays for an agent given its id later.
pub(crate) fn forget(factory: &Factory, agent: &str) {
    let db = factory.store.db();
    for table in ["capabilities", "homebrew_installs"] {
        if let Err(error) = db.execute(&format!("DELETE FROM {table} WHERE agent = ?1"), [agent]) {
            tracing::error!(%agent, %error, "could not forget what an agent was let have");
        }
    }
    lock(&factory.agent_keys.0).remove(agent);
}

/// Each agent's key, made when its commands first need it and never
/// written anywhere: a restart makes new ones.
#[derive(Default)]
pub(crate) struct Keys(Mutex<HashMap<String, Zeroizing<String>>>);

/// `agent`'s key, for its own commands' environment.
pub(crate) fn key_for(factory: &Factory, agent: &str) -> Zeroizing<String> {
    let (key, made) = {
        let mut keys = lock(&factory.agent_keys.0);
        match keys.get(agent) {
            Some(key) => (key.clone(), false),
            None => {
                let mut bytes = Zeroizing::new([0_u8; 32]);
                if let Err(error) = getrandom::fill(bytes.as_mut()) {
                    tracing::error!(%error, "could not make an agent's key");
                    return Zeroizing::new(String::new());
                }
                let key = Zeroizing::new(crate::encoding::hex(bytes.as_ref()));
                keys.insert(agent.to_owned(), key.clone());
                (key, true)
            }
        }
    };
    if made {
        factory.hidden_changed();
    }
    key
}

/// The agent whose key `key` is, compared in full.
pub(crate) fn agent_of(factory: &Factory, key: &str) -> Option<String> {
    if key.is_empty() {
        return None;
    }
    let asked = Sha256::digest(key.as_bytes());
    let keys = lock(&factory.agent_keys.0);
    let mut found = None;
    for (agent, kept) in keys.iter() {
        let kept = Sha256::digest(kept.as_bytes());
        if asked.iter().zip(kept.iter()).fold(0, |diff, (a, b)| diff | (a ^ b)) == 0 {
            found = Some(agent.clone());
        }
    }
    found
}

/// The keys, hidden wherever a secret's value is.
pub(crate) fn hidden(factory: &Factory) -> Vec<factory_agent::SecretVariable> {
    lock(&factory.agent_keys.0)
        .values()
        .map(|key| factory_agent::SecretVariable {
            secret: "Claktory".to_owned(),
            variable: KEY_VARIABLE.to_owned(),
            value: key.clone(),
            file: false,
            public: false,
            binary: false,
        })
        .collect()
}

/// Whether `update` changes a capability (`change`): the person's alone,
/// turning it off too, so no agent takes another's away.
pub(crate) fn is_change(update: &factory_protocol::v1::UpdateAgent) -> bool {
    update.extension.as_ref().is_some_and(|change| change.id == homebrew::CAPABILITY)
}

/// The option of Homebrew's that lets it install apps too.
pub(crate) const CASKS: &str = "casks";

/// The person turns a capability on or off for an agent, or one of its
/// options, from its Agent settings (UpdateAgent's `extension`).
pub(crate) fn change(factory: &Factory, update: &factory_protocol::v1::UpdateAgent) -> Result<(), crate::factory::RequestError> {
    use crate::factory::RequestError;
    let Some(change) = &update.extension else { return Ok(()) };
    let agent = update.agent_id.as_str();
    if factory.lock().config.agent(agent).is_none() {
        return Err(RequestError::UnknownAgent(agent.to_owned()));
    }
    let capability = change.id.as_str();
    let now = granted(factory, agent, capability);
    let stored = match (change.option_id.as_str(), change.enabled) {
        ("", Some(true)) => grant(factory, agent, capability, now.unwrap_or_default()),
        ("", Some(false)) => revoke(factory, agent, capability),
        ("", None) => Ok(()),
        (CASKS, _) => {
            if now.is_none() {
                return Err(RequestError::Command("Turn Homebrew on first.".to_owned()));
            }
            let casks = change.value.as_ref().is_some_and(|value| value.on);
            grant(factory, agent, capability, Options { casks })
        }
        (option, _) => return Err(RequestError::UnknownOption { extension: capability.to_owned(), option: option.to_owned() }),
    };
    stored?;
    factory.broadcast_workspace(&factory.lock());
    Ok(())
}

/// Every grant: agent, capability and options.
pub(crate) fn all(factory: &Factory) -> HashMap<(String, String), Options> {
    let db = factory.store.db();
    let read = crate::store::query(&db, "SELECT agent, capability, options FROM capabilities", [], |row| {
        Ok(((row.get::<_, String>(0)?, row.get::<_, String>(1)?), row.get::<_, String>(2)?))
    });
    match read {
        Ok(rows) => rows.into_iter().map(|(key, options)| (key, serde_json::from_str(&options).unwrap_or_default())).collect(),
        Err(error) => {
            tracing::error!(%error, "could not read what the person let agents have");
            HashMap::new()
        }
    }
}

/// Homebrew in the extensions' catalog, where this computer can have it:
/// a switch only the person turns, with apps as its option.
pub(crate) fn catalog() -> Vec<factory_protocol::v1::Extension> {
    use factory_protocol::v1;
    if !cfg!(unix) {
        return Vec::new();
    }
    vec![v1::Extension {
        id: homebrew::CAPABILITY.to_owned(),
        name: "Homebrew".to_owned(),
        description: "Claktory installs, upgrades and uninstalls Homebrew packages for this agent, outside its containment, with Homebrew's own folders kept from its commands. Only you can turn this on.".to_owned(),
        default_enabled: false,
        options: vec![v1::ExtensionOption {
            id: CASKS.to_owned(),
            label: "Apps too".to_owned(),
            description: "Also install apps (casks), such as a browser or an editor.".to_owned(),
            default_value: false,
            kind: v1::ExtensionOptionKind::Switch.into(),
            ..Default::default()
        }],
        icon: "shippingbox".to_owned(),
        base: String::new(),
        admin_default: false,
    }]
}

/// `agent`'s capabilities as its extensions show them, from `grants`.
pub(crate) fn of_agent(grants: &HashMap<(String, String), Options>, agent: &str) -> Vec<factory_protocol::v1::AgentExtension> {
    use factory_protocol::v1;
    if !cfg!(unix) {
        return Vec::new();
    }
    let granted = grants.get(&(agent.to_owned(), homebrew::CAPABILITY.to_owned()));
    let casks = v1::OptionValue { on: granted.is_some_and(|options| options.casks), ..Default::default() };
    vec![v1::AgentExtension {
        id: homebrew::CAPABILITY.to_owned(),
        enabled: granted.is_some(),
        options: std::iter::once((CASKS.to_owned(), casks)).collect(),
    }]
}

/// Tests: `agent`'s key, as its commands get it.
#[cfg(feature = "test-hooks")]
pub fn key_for_test(factory: &Factory, agent: &str) -> String {
    key_for(factory, agent).to_string()
}
