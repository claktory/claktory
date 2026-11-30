//! A command whose sandbox refuses it before it runs never reads as a
//! success: its result says how what should have run it ended. A file of
//! its own, since what commands run under is the whole process's.

#![cfg(unix)]

use std::sync::Arc;

use factory_agent::tools::coding_tools;
use factory_agent::types::{ToolResult, ToolResultPart};
use serde_json::json;
use tokio_util::sync::CancellationToken;

fn text(result: &ToolResult) -> String {
    result.content.iter().map(|part| if let ToolResultPart::Text { text } = part { text.clone() } else { String::new() }).collect()
}

#[tokio::test]
async fn a_command_its_sandbox_refused_doesnt_read_as_exit_0() {
    let dir = tempfile::tempdir().expect("a folder");
    let refusing: Vec<std::ffi::OsString> = vec!["/bin/sh".into(), "-c".into(), "echo 'sandbox initialization failed' >&2; exit 71".into()];
    factory_agent::tools::confine::set(Some(Arc::new(move || Some(refusing.clone()))));
    let background = factory_agent::Background {
        contain: None,
        slots: None,
        dir: dir.path().join("tasks"),
        environment: Vec::new(),
        started: Arc::new(|_| {}),
        finished: Arc::new(|_| {}),
    };
    for background in [Some(background), None] {
        let bash = coding_tools(dir.path(), &[], background).into_iter().find(|tool| tool.spec.name == "bash").expect("bash");
        let result = bash.execute(&json!({"command": "echo ran"}), &CancellationToken::new(), &|_| {}).await.expect("a result");
        let said = text(&result);
        assert!(!said.contains("ran\n") && said.contains("[exit 71, "), "{said}");
        assert_eq!(result.details["exitCode"], 71, "{}", result.details);
    }
    factory_agent::tools::confine::set(None);
}
