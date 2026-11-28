//! A program that starts a macOS sandbox of its own (SwiftPM's manifests and
//! plugins, Xcode's Swift package steps, `sandbox-exec`) fails inside one,
//! as agents' commands are while they're wrapped (`confine`): macOS refuses
//! a sandbox inside a sandbox with "sandbox_apply: Operation not permitted".
//! The agent would read that as a bug to work around; the result says what
//! it is and what to pass instead.

use crate::types::{ToolResult, ToolResultPart};

/// What macOS prints when a sandboxed program can't start its own.
const SIGN: &str = "sandbox_apply: Operation not permitted";

/// The details key a result with the line carries.
pub const DETAILS_KEY: &str = "nested_sandbox";

/// What the agent is told when its command's output has `SIGN`.
pub const LINE: &str = "Claktory: this command runs inside a macOS sandbox, and macOS doesn't let a program start a sandbox of its own inside one, so that step failed. Turn the program's own sandbox off instead: `swift build`, `swift test`, `swift run` and `swift package` take --disable-sandbox, and xcodebuild takes -IDEPackageSupportDisableManifestSandbox=YES -IDEPackageSupportDisablePluginExecutionSandbox=YES. While commands are sandboxed, the xcodebuild, xcrun and swift first on your PATH are Claktory's and pass these already, so call them by name, not by their /usr/bin path. The command still runs inside Claktory's sandbox either way.";

/// Whether `output` shows a program refused its own sandbox.
pub fn refused(output: &str) -> bool {
    output.contains(SIGN)
}

/// `output` with `LINE` after it when it shows the refusal, once.
pub fn noted_text(output: &str) -> String {
    if refused(output) && !output.contains(LINE) { format!("{output}\n{LINE}") } else { output.to_owned() }
}

/// bash's result with `LINE` added when its output shows the refusal.
pub fn noted(mut result: ToolResult) -> ToolResult {
    let shown = result.content.iter().any(|part| matches!(part, ToolResultPart::Text { text } if refused(text)));
    if !shown {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swifts_refusal_gets_the_line_once_and_other_output_none() {
        let failed = "Fetching…\nsandbox-exec: sandbox_apply: Operation not permitted\nerror: fatalError\n[exit 1, 0.4s]";
        let noted = noted(ToolResult::text(failed, serde_json::json!({"exitCode": 1})));
        let ToolResultPart::Text { text } = &noted.content[0] else { panic!("text") };
        assert!(text.starts_with(failed) && text.ends_with(LINE), "{text}");
        assert_eq!(noted.details[DETAILS_KEY], true);
        assert_eq!(noted_text(&noted_text(failed)).matches(LINE).count(), 1);

        let fine = ToolResult::text("cat: a: Operation not permitted\n[exit 1, 0.0s]", serde_json::json!({}));
        let kept = super::noted(fine);
        let ToolResultPart::Text { text } = &kept.content[0] else { panic!("text") };
        assert!(!text.contains(LINE) && kept.details.get(DETAILS_KEY).is_none());
    }
}
