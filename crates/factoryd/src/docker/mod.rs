//! Docker for agents whose commands are contained: a proxy of the Docker
//! Engine API on a socket in each agent's own temporary folder, which lets
//! through only what keeps containers to the agent's own (`rules`), and
//! names everything it makes as the agent's. Only the person gives an
//! agent Docker (the `docker` extension); an agent given it by a file is
//! refused, and when it's taken away, or the agent deleted, its containers
//! are stopped and removed (its volumes and images stay).

pub(crate) mod answers;
pub(crate) mod engine;
#[cfg(any(test, feature = "test-hooks"))]
pub mod fake;
pub(crate) mod load;
pub(crate) mod proxy;
pub(crate) mod rules;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use factory_agent::own_files::OwnFolder;
use tokio_util::sync::CancellationToken;

use crate::config::{AgentConfig, Config};
use crate::extensions::docker::{CommandDocker, ID};
use crate::factory::Factory;

/// How long an engine found is used before it's looked for again.
const ENGINE_KEPT: Duration = Duration::from_secs(30);

/// The engine as last found, and where to look.
pub(crate) struct Engines {
    places: Vec<PathBuf>,
    found: tokio::sync::Mutex<Option<(engine::Engine, Instant)>>,
}

impl Engines {
    pub(crate) fn new(places: Vec<PathBuf>) -> Self {
        Engines { places, found: tokio::sync::Mutex::new(None) }
    }

    /// The engine to use now: the one found in the last half minute, or
    /// the first of the places that is one.
    pub(crate) async fn current(&self) -> Result<engine::Engine, String> {
        let mut found = self.found.lock().await;
        if let Some((engine, at)) = found.as_ref()
            && at.elapsed() < ENGINE_KEPT
        {
            return Ok(engine.clone());
        }
        let engine = engine::find(&self.places).await;
        *found = engine.as_ref().ok().map(|engine| (engine.clone(), Instant::now()));
        engine
    }
}

/// An agent's proxy, serving.
struct Serving {
    socket: PathBuf,
    /// The socket file's device and inode as bound: another at its path
    /// (the agent's own, put there by its commands) is replaced.
    identity: (u64, u64),
    folders: Vec<PathBuf>,
    cancel: CancellationToken,
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Every agent's proxy, by agent.
#[derive(Default)]
pub(crate) struct Docker {
    serving: Mutex<HashMap<String, Serving>>,
    engines: Mutex<Option<Arc<Engines>>>,
}

/// Places tests put a fake engine at, by Claktory (its home).
#[cfg(feature = "test-hooks")]
static ENGINES_FOR_TEST: Mutex<Option<HashMap<PathBuf, Vec<PathBuf>>>> = Mutex::new(None);

/// Tests: `factory`'s agents find their engine only at `places`.
#[cfg(feature = "test-hooks")]
pub fn set_engine_places_for_test(factory: &Factory, places: Vec<PathBuf>) {
    crate::locking::lock(&ENGINES_FOR_TEST).get_or_insert_with(HashMap::new).insert(factory.home.root().to_path_buf(), places);
    *crate::locking::lock(&factory.docker.engines) = None;
}

impl Docker {
    fn engines(&self, factory: &Factory, user: &Path, temp: Option<&Path>) -> Arc<Engines> {
        let mut engines = crate::locking::lock(&self.engines);
        engines
            .get_or_insert_with(|| {
                #[cfg(feature = "test-hooks")]
                if let Some(places) = crate::locking::lock(&ENGINES_FOR_TEST).as_ref().and_then(|all| all.get(factory.home.root()).cloned()) {
                    return Arc::new(Engines::new(places));
                }
                let _ = factory;
                Arc::new(Engines::new(engine::places(user, temp)))
            })
            .clone()
    }

    fn stop(&self, agent: &str) -> bool {
        crate::locking::lock(&self.serving).remove(agent).is_some()
    }
}

/// Whether `agent` may have Docker: the person turned it on for it, in
/// Claktory, since it was last turned off.
pub(crate) fn granted(db: &rusqlite::Connection, agent: &str) -> bool {
    db.query_row("SELECT 1 FROM docker_grants WHERE agent = ?1", [agent], |_| Ok(())).is_ok()
}

/// Records the person turning Docker on for `agent`.
pub(crate) fn grant(db: &rusqlite::Connection, agent: &str) {
    if let Err(error) = db.execute("INSERT OR IGNORE INTO docker_grants (agent) VALUES (?1)", [agent]) {
        tracing::error!(%error, agent, "couldn't record Docker given to an agent");
    }
}

fn ungrant(db: &rusqlite::Connection, agent: &str) {
    if let Err(error) = db.execute("DELETE FROM docker_grants WHERE agent = ?1", [agent]) {
        tracing::error!(%error, agent, "couldn't record Docker taken from an agent");
    }
}

/// `config` as read from the file, with Docker off for every agent the
/// person didn't give it to (an admin agent's edit can't), and the grant
/// of every agent it's off for forgotten, so turning it on again is the
/// person's again. The agents it was turned off for.
pub(crate) fn hold(db: &rusqlite::Connection, config: &mut Config) -> Vec<String> {
    let grants: std::collections::HashSet<String> = match db.prepare("SELECT agent FROM docker_grants") {
        Ok(mut statement) => statement.query_map([], |row| row.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default(),
        Err(_) => Default::default(),
    };
    let mut off = Vec::new();
    for agent in &mut config.agents {
        let on = crate::extensions::enabled(agent, ID);
        if on && !grants.contains(&agent.id) {
            crate::extensions::docker::turn_off(agent);
            off.push(agent.id.clone());
        } else if !on && grants.contains(&agent.id) {
            ungrant(db, &agent.id);
        }
    }
    off
}

/// For a contained command of `me`: its agent's Docker, serving, when the
/// person gave it Docker and its commands have a temporary folder of
/// their own to hold the socket; None otherwise.
pub(crate) fn for_command(factory: &Factory, me: &AgentConfig, user: &Path, temp: Option<&Path>, own_temp: Option<&Path>, folders: &[PathBuf]) -> Option<CommandDocker> {
    if !crate::extensions::docker::available() || !crate::extensions::enabled(me, ID) || !granted(&factory.store.db(), &me.id) {
        factory.docker.stop(&me.id);
        return None;
    }
    let own_temp = own_temp?;
    let socket = own_temp.join("docker.sock");
    let folders = folders.to_vec();
    {
        let serving = crate::locking::lock(&factory.docker.serving);
        if let Some(running) = serving.get(&me.id)
            && running.socket == socket
            && running.folders == folders
            && identity(&socket) == Some(running.identity)
        {
            return Some(CommandDocker { socket, agent: me.id.clone() });
        }
    }
    let engines = factory.docker.engines(factory, user, temp);
    match bind(own_temp, &socket, user) {
        Ok((listener, identity)) => {
            let cancel = CancellationToken::new();
            let agent = Arc::new(proxy::Agent {
                names: rules::Names::new(&me.id),
                folders: folders.clone(),
                engines,
                spool: factory.home.root().join("docker"),
                record: Arc::new(|done: proxy::Done| match &done.refused {
                    None => tracing::info!(agent = %done.agent, call = %done.call, "an agent's Docker call went to the engine"),
                    Some(why) => tracing::info!(agent = %done.agent, call = %done.call, %why, "an agent's Docker call was refused"),
                }),
            });
            let serving = Serving { socket: socket.clone(), identity, folders, cancel: cancel.clone() };
            tokio::spawn(proxy::serve(listener, agent, cancel));
            crate::locking::lock(&factory.docker.serving).insert(me.id.clone(), serving);
            Some(CommandDocker { socket, agent: me.id.clone() })
        }
        Err(error) => {
            tracing::warn!(agent = %me.id, %error, "couldn't give an agent's commands Docker");
            None
        }
    }
}

/// The device and inode of what's at `path`, without following a link.
fn identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt as _;
    let meta = std::fs::symlink_metadata(path).ok()?;
    Some((meta.dev(), meta.ino()))
}

/// Binds the socket in the agent's own temporary folder, from that
/// folder, so whatever the agent's commands put at the path, or in place
/// of the folder, is replaced or refused, never followed.
fn bind(own_temp: &Path, socket: &Path, user: &Path) -> std::io::Result<(tokio::net::UnixListener, (u64, u64))> {
    crate::sandbox::own_temp_made(own_temp, user).map_err(std::io::Error::other)?;
    let (listener, made) = OwnFolder::new(own_temp).bind(socket)?;
    listener.set_nonblocking(true)?;
    Ok((tokio::net::UnixListener::from_std(listener)?, made))
}

/// After a settings change: an agent that no longer has Docker, or is
/// gone, has its proxy stopped and its containers stopped and removed.
pub(crate) fn config_changed(factory: &Factory, before: &Config, after: &Config) {
    for agent in &before.agents {
        let had = crate::extensions::enabled(agent, ID);
        let has = after.agent(&agent.id).is_some_and(|now| crate::extensions::enabled(now, ID));
        if had && !has {
            factory.docker.stop(&agent.id);
            ungrant(&factory.store.db(), &agent.id);
            let engines = crate::locking::lock(&factory.docker.engines).clone();
            if let Some(engines) = engines {
                tokio::spawn(remove_containers(engines, agent.id.clone()));
            }
        }
    }
}

/// Stops and removes every container labelled `agent`'s.
async fn remove_containers(engines: Arc<Engines>, agent: String) {
    let Ok(engine) = engines.current().await else { return };
    let filters = serde_json::json!({"label": [format!("{}={agent}", rules::LABEL)]}).to_string();
    let path = format!("/containers/json?all=1&filters={}", url::form_urlencoded::byte_serialize(filters.as_bytes()).collect::<String>());
    let Ok(serde_json::Value::Array(containers)) = engine::json(&engine.socket, &path).await else { return };
    for container in containers {
        let Some(id) = container["Id"].as_str() else { continue };
        if container["Labels"][rules::LABEL].as_str() != Some(agent.as_str()) {
            continue;
        }
        let removed = engine::ask_raw(&engine.socket, hyper::Method::DELETE, &format!("/containers/{id}?force=1"), None).await;
        match removed {
            Ok((status, _, _)) if status.is_success() => tracing::info!(%agent, container = id, "removed a container of an agent that no longer has Docker"),
            Ok((status, _, _)) => tracing::warn!(%agent, container = id, %status, "couldn't remove a container of an agent that no longer has Docker"),
            Err(error) => tracing::warn!(%agent, container = id, %error, "couldn't remove a container of an agent that no longer has Docker"),
        }
    }
}
