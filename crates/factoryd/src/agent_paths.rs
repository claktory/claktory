//! Which paths an agent wrote are there, files or folders
//! (ResolveAgentPaths), each resolved as its own file tools resolve it, so
//! the app links only what's there: a name in a reply or a card opens what
//! the agent meant.

use std::path::{Path, PathBuf};

use factory_protocol::v1;

use crate::factory::{Factory, RequestError};

/// The most paths looked at in one request.
const MOST: usize = 200;
/// A longer one is no path anyone wrote.
const LONGEST: usize = 4096;

pub(crate) async fn resolve(factory: &Factory, request: v1::ResolveAgentPaths) -> Result<v1::AgentPaths, RequestError> {
    let folder = {
        let inner = factory.lock();
        let agent = inner.config.agent(&request.agent_id).ok_or_else(|| RequestError::UnknownAgent(request.agent_id.clone()))?;
        crate::runner::placed(factory, &inner.config, agent).folder
    };
    let written: Vec<String> = request.paths.into_iter().take(MOST).collect();
    if let Some(there) = factory.computers.there(factory, &request.agent_id) {
        let agent = &request.agent_id;
        let missing = |written: &String| v1::AgentPath { written: written.clone(), ..v1::AgentPath::default() };
        let paths = crate::computers::files::resolve_there(factory, &there.computer, agent, &folder, written.clone()).await;
        let paths = paths.unwrap_or_else(|| written.iter().map(missing).collect());
        return Ok(v1::AgentPaths { agent_id: request.agent_id, paths });
    }
    let home = std::env::home_dir();
    let paths = tokio::task::spawn_blocking(move || {
        written
            .into_iter()
            .map(|written| {
                let (path, kind) = found(&folder, home.as_deref(), &written);
                v1::AgentPath { path, written, kind: kind.into() }
            })
            .collect()
    })
    .await
    .map_err(|problem| RequestError::Command(problem.to_string()))?;
    Ok(v1::AgentPaths { agent_id: request.agent_id, paths })
}

/// Where `written` is, from `folder`, and what's there; nothing when
/// nothing is.
pub(crate) fn found(folder: &Path, home: Option<&Path>, written: &str) -> (String, v1::AgentPathKind) {
    let nothing = (String::new(), v1::AgentPathKind::Missing);
    let written = written.trim();
    if written.is_empty() || written.len() > LONGEST {
        return nothing;
    }
    let path: PathBuf = match (written.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => factory_agent::tools::fs::resolve(home, rest),
        (Some(_), None) => return nothing,
        (None, _) => factory_agent::tools::fs::resolve(folder, written),
    };
    match std::fs::metadata(&path) {
        Ok(metadata) if metadata.is_file() => (path.display().to_string(), v1::AgentPathKind::File),
        Ok(metadata) if metadata.is_dir() => (path.display().to_string(), v1::AgentPathKind::Folder),
        _ => nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_found_where_the_agent_s_tools_would_find_it() {
        let dir = std::env::temp_dir().join(format!("agent-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (folder, home) = (dir.join("work"), dir.join("home"));
        std::fs::create_dir_all(folder.join("docs")).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(folder.join("docs/guide.md"), "a page").unwrap();
        std::fs::write(home.join("notes.md"), "notes").unwrap();
        let at = |written: &str| found(&folder, Some(&home), written);
        let file = |path: PathBuf| (path.display().to_string(), v1::AgentPathKind::File);
        let guide = folder.join("docs/guide.md");
        assert_eq!(at("docs/guide.md"), file(guide.clone()));
        assert_eq!(at("./docs/../docs/guide.md"), file(guide.clone()));
        assert_eq!(at(&guide.display().to_string()), file(guide));
        assert_eq!(at("~/notes.md"), file(home.join("notes.md")));
        assert_eq!(at("docs"), (folder.join("docs").display().to_string(), v1::AgentPathKind::Folder));
        assert_eq!(at("~/"), (home.display().to_string(), v1::AgentPathKind::Folder));
        for nothing in ["missing.md", "", "notes.md"] {
            assert_eq!(at(nothing), (String::new(), v1::AgentPathKind::Missing), "{nothing:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
