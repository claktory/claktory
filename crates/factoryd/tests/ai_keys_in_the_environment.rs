//! An AI provider's key in Claktory's own environment (OPENAI_API_KEY, set
//! where Claktory started) never shows to an agent: its command's output
//! shows the key only as a label, or not at all where the command doesn't
//! get it.
//!
//! A file of its own: the environment is the whole process's.

#[path = "common/mod.rs"]
mod common;

use common::{Client, View, apply_request, create_agent, create_project, send_message, start, temp_dir};
use factory_protocol::v1::{self, AgentStatus, client_message, entry::Kind};

/// A made-up key: nothing real.
const KEY: &str = "sk-proj-Zt4Wq9LmR2xKv7Bn5Hc8Jd3Fs6Gy1Pa0";

#[tokio::test]
async fn an_ai_key_in_claktorys_environment_shows_to_an_agent_only_as_a_label() {
    // SAFETY: the only test in this process, before anything else runs.
    unsafe { std::env::set_var("OPENAI_API_KEY", KEY) };
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_agent("site", "Ana", "")).await;
    apply_request(&mut client, &mut view, client_message::Body::SelectAgent(v1::SelectAgent { agent_id: "ana".into() })).await;
    let script = serde_json::json!({"command": "env | grep OPENAI_API_KEY; echo listed"});
    apply_request(&mut client, &mut view, send_message("ana", &format!("call bash {script}"))).await;
    let output = |view: &View| {
        view.entries.iter().find_map(|entry| match &entry.kind {
            Some(Kind::ToolCall(call)) if call.name == "bash" && call.output.contains("listed") => Some(call.output.clone()),
            _ => None,
        })
    };
    view.follow(&mut client, |view| output(view).is_some() && view.agent("ana").status() == AgentStatus::Idle).await;
    let output = output(&view).expect("the command's output");

    assert!(!output.contains(KEY) && !output.contains(&KEY[..12]), "the agent saw the key in Claktory's environment: {output}");
}
