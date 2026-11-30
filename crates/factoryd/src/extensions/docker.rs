//! The Docker extension: an agent whose commands are contained uses the
//! person's Docker (or podman) through Claktory (`crate::docker`), which
//! keeps its containers to its own folders, names and network. Off by
//! default; only the person turns it on, in the app or by approving the
//! request an agent opens with ask_for_docker (`asking`).

use std::path::PathBuf;
use std::sync::Arc;

use factory_agent::Tool;
use factory_protocol::v1;
use serde::{Deserialize, Serialize};

use super::{Extension, Manifest, PromptSection};
use crate::config::AgentConfig;
use crate::factory::{Factory, Inner};

pub(crate) mod asking;

pub(crate) const ID: &str = "docker";

/// The agents the person gave Docker, since it was last turned off for
/// them (`crate::docker::hold`).
pub(crate) const GRANTS: &str = "
CREATE TABLE docker_grants (agent TEXT PRIMARY KEY);
";

static MANIFEST: Manifest = Manifest {
    id: ID,
    name: "Docker",
    icon: "container",
    description: "Lets its commands use Docker on this computer, with containers kept to its own folders. Turning it off stops and removes its containers.",
    default_enabled: false,
    options: &[],
};

pub(crate) struct Docker;

impl Extension for Docker {
    fn manifest(&self) -> &'static Manifest {
        &MANIFEST
    }

    /// Only where agents' commands can be contained and their folders kept
    /// in place: on a Mac and on Linux.
    fn hidden(&self) -> bool {
        !available()
    }

    fn prompt(&self, _factory: &Factory, _inner: &Inner, agent: &AgentConfig) -> Vec<PromptSection> {
        let id = &agent.id;
        vec![PromptSection::static_text(format!(
            "## Docker\n\n\
             Your commands use Docker on this computer through Claktory, which keeps your containers to what's yours: \
             `docker` and `docker compose` work as usual while your commands are contained (DOCKER_HOST is set for them). \
             What Claktory refuses comes back as the command's error, saying why.\n\n\
             - Names: your containers, volumes and networks are named `claktory-{id}_…`, and the images you build, tag, commit or load `claktory-{id}/…` (a registry in front is fine, such as `ghcr.io/claktory-{id}/app`). Pull any image. `docker compose` names its project `claktory-{id}_<folder>` for you; give `-p claktory-{id}_<name>` for another.\n\
             - Folders: a container may have only your own folders bound, each whole, as your settings name them; a volume for anything else. Where Docker runs as root on Linux, no folder is bound at all.\n\
             - Ports are published on this computer alone (127.0.0.1); name each one.\n\
             - Builds use the classic builder (DOCKER_BUILDKIT=0 is set): no --ssh, --secret or BuildKit's own options.\n\
             - No privileged containers, added capabilities, devices, the host's network or namespaces, or restart policies that outlive you (`always`, `unless-stopped`): use `on-failure`.\n\
             - You see and change only your own containers, volumes and networks; others' look as if they aren't there.\n\n\
             When Docker is taken from you, your containers are stopped and removed; your volumes and images stay. Only the person turns Docker on or off for you, in your settings."
        ))]
    }

    fn tools(&self, _factory: &Arc<Factory>, _agent: &str) -> Vec<Tool> {
        Vec::new()
    }
}

/// Whether Docker for agents is part of this Claktory.
pub(crate) fn available() -> bool {
    available_on(std::env::consts::OS)
}

/// Whether a release for `os` has Docker for agents.
fn available_on(os: &str) -> bool {
    matches!(os, "macos" | "linux")
}

/// Whether `update` turns an agent's Docker on: the person's alone.
pub(crate) fn turns_on(update: &v1::UpdateAgent) -> bool {
    update.extension.as_ref().is_some_and(|change| change.id == ID && change.enabled == Some(true))
}

/// Turns `agent`'s Docker off in its settings.
#[cfg(unix)]
pub(crate) fn turn_off(agent: &mut AgentConfig) {
    agent.extensions.entry(ID.to_owned()).or_default().insert("enabled".to_owned(), serde_json::Value::Bool(false));
}

/// What a contained command gets of Docker: its agent's socket
/// (`crate::docker::for_command`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CommandDocker {
    pub(crate) socket: PathBuf,
    pub(crate) agent: String,
}

impl CommandDocker {
    /// Its environment, for a command started in `folder`: the socket as
    /// `DOCKER_HOST`, the classic builder (BuildKit's requests aren't
    /// checked yet), and a compose project named as the agent's.
    #[cfg(unix)]
    pub(crate) fn environment(&self, folder: &std::path::Path) -> [(&'static str, String); 3] {
        let folder = folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        [
            ("DOCKER_HOST", format!("unix://{}", self.socket.display())),
            ("DOCKER_BUILDKIT", "0".to_owned()),
            ("COMPOSE_PROJECT_NAME", compose_project(&self.agent, &folder)),
        ]
    }
}

/// The compose project `agent`'s commands start in `folder` with: named
/// as its containers, volumes and networks are, `claktory-<id>_…`.
#[cfg(unix)]
pub(crate) fn compose_project(agent: &str, folder: &str) -> String {
    let folder: String = folder.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c.to_ascii_lowercase() } else { '-' }).collect();
    format!("claktory-{agent}_{}", if folder.is_empty() { "default" } else { &folder })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_release_has_docker_for_agents_on_a_mac_and_on_linux_alone() {
        assert!(super::available_on("macos") && super::available_on("linux"));
        for os in ["windows", "freebsd"] {
            assert!(!super::available_on(os), "{os}");
        }
    }
}
