//! What an agent is told when one of its tool calls leaves Claktory's
//! settings file in a state Claktory can't follow: by file tool, bash or
//! jq alike, in that call's own result, since a reload only logs it.

use std::path::Path;
use std::sync::Arc;

use crate::config::Config;
use crate::home::Home;

/// Has `agent` told of what each of its tool calls does to the settings file.
pub(crate) fn watch(agent: &mut factory_agent::Agent, home: &Home) {
    let root = home.root().to_path_buf();
    agent.watch_file_with(home.config_path(), Arc::new(move |before, after| note(&root, before, after)));
}

/// What the settings file going from `before` to `after` says to the agent
/// that changed it: that Claktory can't use it, the settings it ignores
/// that weren't ignored before, and project folders it points at that
/// aren't there. None when none of these.
pub(crate) fn note(root: &Path, before: Option<&str>, after: Option<&str>) -> Option<String> {
    let after = after?;
    let config = match Config::parse_settled(after, root) {
        Ok((config, _)) => config,
        Err(error) => {
            return Some(format!(
                "Claktory can't use its settings file as it is now: {error}. It keeps the last good settings until the file is fixed."
            ));
        }
    };
    let earlier = before.and_then(|text| Config::parse_settled(text, root).ok()).map(|(config, _)| config);
    let ignored_before = earlier.as_ref().map(ignored).unwrap_or_default();
    let ignored: Vec<String> = ignored(&config).into_iter().filter(|key| !ignored_before.contains(key)).collect();
    let mut notes = Vec::new();
    if !ignored.is_empty() {
        let (these, do_) = if ignored.len() == 1 { ("this setting", "does") } else { ("these settings", "do") };
        notes.push(format!(
            "Claktory doesn't know {these} in its settings file, so {} {do_} nothing: {}. The settings-file note in the Claktory manual lists the ones it takes.",
            if ignored.len() == 1 { "it" } else { "they" },
            ignored.join(", ")
        ));
    }
    for project in &config.projects {
        let before = earlier.as_ref().and_then(|earlier| earlier.project(&project.id));
        if before.is_none_or(|before| before.path != project.path) && missing(&project.path) {
            notes.push(format!(
                "Project {}'s folder {} isn't there: make it (mkdir -p), or fix its path.",
                project.name,
                project.path.display()
            ));
        }
        for folder in &project.folders {
            let had = before.and_then(|before| before.folder(&folder.id)).is_some_and(|before| before.path == folder.path);
            if !had && missing(&folder.path) {
                notes.push(format!(
                    "Folder {} of project {} isn't there at {}: make it (mkdir -p), or fix its path.",
                    folder.name,
                    project.name,
                    folder.path.display()
                ));
            }
        }
    }
    (!notes.is_empty()).then(|| notes.join("\n"))
}

/// Settings the file has that Claktory keeps but ignores.
fn ignored(config: &Config) -> Vec<String> {
    let mut keys = config.unknown_keys();
    keys.extend(crate::extensions::unknown_settings(config));
    keys
}

/// Not there, as far as Claktory can tell without touching a place macOS
/// protects (where looking would make macOS ask the person).
fn missing(path: &Path) -> bool {
    factory_agent::tools::protected::protected_root(path).is_none() && !path.exists()
}
