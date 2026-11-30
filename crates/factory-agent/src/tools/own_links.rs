//! While an agent's commands are contained, none can make a link in its
//! own folder (its conversation and records are there, and Claktory writes
//! them): `npm install` (its `.bin` links) and Python's `venv` fail there
//! with a bare "Operation not permitted". The agent would read that as a
//! bug to work around; the result says what it is and where to go instead.

use std::path::{Path, PathBuf};

use crate::types::{ToolResult, ToolResultPart};

/// What the agent is told.
pub const LINE: &str = "Claktory: while your commands are contained, they can't make links (symbolic or hard) in your own folder, so this failed there. Install packages and make virtual environments (npm, Python's venv) in the workspace or your project instead.";

/// The details key a result with the line carries.
pub const DETAILS_KEY: &str = "own_folder_links";

/// Whether a line of output says a link wasn't made: in the system's words,
/// venv's, or npm's last lines (all that's left of its error when its output
/// is cut short with `| tail`).
fn refusal(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    line.contains("operation not permitted")
        || line.contains("unable to symlink")
        || (line.contains("npm error") && line.contains("permissions"))
}

/// Where bash's `command` ran as far as its output's relative paths go:
/// the agent's own folder `own` when the command names it (`cd` there),
/// else `cwd`.
fn ran_in<'a>(command: &str, cwd: &'a Path, own: &'a Path) -> &'a Path {
    if command.contains(&*own.to_string_lossy()) { own } else { cwd }
}

/// Whether bash's `output`, run in `cwd`, shows a refusal in `own`: one
/// that names a path there, or none elsewhere while it ran there.
pub fn refused_in(output: &str, cwd: &Path, own: &Path) -> bool {
    let refusals: String = output
        .lines()
        .filter(|line| refusal(line))
        .map(|line| {
            if line.to_ascii_lowercase().contains("operation not permitted") {
                line.to_owned()
            } else {
                format!("{line}: Operation not permitted")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let in_own = |path: &Path| -> Option<PathBuf> { path.starts_with(own).then(|| own.to_path_buf()) };
    super::protected::refused_in(&refusals, cwd, in_own).is_some()
}

/// bash's result with `LINE` added when a contained command's output shows
/// a refusal in the agent's own folder `own`.
pub fn noted(mut result: ToolResult, command: &str, cwd: &Path, own: Option<&Path>, contained: bool) -> ToolResult {
    let Some(own) = own.filter(|_| contained) else { return result };
    let cwd = ran_in(command, cwd, own);
    let text: String = result
        .content
        .iter()
        .filter_map(|part| match part {
            ToolResultPart::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    if text.contains(LINE) || !refused_in(&text, cwd, own) {
        return result;
    }
    if let serde_json::Value::Object(details) = &mut result.details {
        details.insert(DETAILS_KEY.to_owned(), serde_json::Value::Bool(true));
    }
    let line = format!("\n{LINE}");
    match result.content.iter_mut().rev().find_map(|part| match part {
        ToolResultPart::Text { text } => Some(text),
        _ => None,
    }) {
        Some(text) => text.push_str(&line),
        None => result.content.push(ToolResultPart::Text { text: line }),
    }
    result
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const OWN: &str = "/Users/ana/.factory/agents/kai";

    #[test]
    fn npms_and_venvs_refusals_in_its_own_folder_are_explained() {
        let own = Path::new(OWN);
        let elsewhere = Path::new("/Users/ana/code/site");
        let npm = "npm error code EPERM\nnpm error EPERM: operation not permitted, symlink '../typescript/bin/tsc' -> '/Users/ana/.factory/agents/kai/onpm/node_modules/.bin/tsc'";
        assert!(refused_in(npm, elsewhere, own));
        let venv = "Error: Unable to symlink '/usr/bin/python3' to '/Users/ana/.factory/agents/kai/venv1/bin/python3'";
        assert!(refused_in(venv, elsewhere, own));
        assert!(refused_in("ln: lk/sym: Operation not permitted", Path::new("/Users/ana/.factory/agents/kai"), own));

        assert!(!refused_in("ln: /usr/bin/x: Operation not permitted", Path::new(OWN), own), "a place elsewhere");
        assert!(!refused_in("ln: lk/sym: Operation not permitted", elsewhere, own), "run elsewhere");
        assert!(!refused_in("ln: lk/sym: File exists", Path::new(OWN), own), "not a refusal");
    }

    #[test]
    fn the_line_is_added_once_and_only_while_contained() {
        let own = Path::new(OWN);
        let failed = || ToolResult::text("ln: lk/sym: Operation not permitted\n[exit 1, 0.0s]", serde_json::json!({"exitCode": 1}));
        let noted = noted(failed(), "ln -s x lk/sym", own, Some(own), true);
        let ToolResultPart::Text { text } = &noted.content[0] else { panic!("text") };
        assert!(text.ends_with(LINE), "{text}");
        assert_eq!(noted.details[DETAILS_KEY], true);
        let again = super::noted(noted.clone(), "ln -s x lk/sym", own, Some(own), true);
        let ToolResultPart::Text { text } = &again.content[0] else { panic!("text") };
        assert_eq!(text.matches(LINE).count(), 1);

        let uncontained = super::noted(failed(), "ln -s x lk/sym", own, Some(own), false);
        assert!(uncontained.details.get(DETAILS_KEY).is_none());

        // Run from elsewhere, a `cd` into it counts for its relative paths.
        let workspace = Path::new("/Users/ana/.factory/workspace");
        let cd = format!("cd {OWN} && ln -s /etc/hosts lnk3");
        let after_cd = super::noted(failed(), &cd, workspace, Some(own), true);
        assert_eq!(after_cd.details[DETAILS_KEY], true);
        let elsewhere = super::noted(failed(), "ln -s x lk/sym", workspace, Some(own), true);
        assert!(elsewhere.details.get(DETAILS_KEY).is_none());
        // npm's last lines, cut short.
        let npm = "npm error the command again as root/Administrator.\nnpm error permissions of the file and its parent directories, or try running\n[exit 255]";
        let cut = ToolResult::text(npm, serde_json::json!({"exitCode": 255}));
        let cut = super::noted(cut, &format!("cd {OWN}/onpm && npm install typescript | tail -4"), workspace, Some(own), true);
        assert_eq!(cut.details[DETAILS_KEY], true);
    }
}
