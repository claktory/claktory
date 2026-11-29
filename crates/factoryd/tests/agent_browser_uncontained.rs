//! The Mac's own runner, uncontained (a debug build asked with
//! CLAKTORY_BROWSER_UNCONTAINED=1): an agent's browser is the runner's
//! Chrome, run as whoever runs Claktory, with no daemon, browser user or
//! network rules, and it looks to a page as the Mac's runner does.
//!
//! A file of its own: it sets the process's environment and turns
//! Claktory's browser on for the process.
#![cfg(all(debug_assertions, target_os = "macos"))]

#[path = "common/mod.rs"]
mod common;

use factory_protocol::v1::{self, client_message::Body as Request, server_message::Body};

use common::{Client, MODEL, View, apply_request, start, temp_dir};

#[test]
fn an_agents_browser_runs_on_the_macs_own_runner_uncontained() {
    if !std::path::Path::new("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome").is_file() {
        eprintln!("no Chrome on this Mac: skipped");
        return;
    }
    // SAFETY: set before the runtime starts, while this is the only thread.
    unsafe { std::env::set_var("CLAKTORY_BROWSER_UNCONTAINED", "1") };
    tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().expect("runtime").block_on(uncontained());
}

async fn uncontained() {
    factoryd::browser_host::enable_for_test();
    factoryd::browser_host::uncontained_program_for_test(env!("CARGO_BIN_EXE_factoryd").into());
    let dir = temp_dir();
    std::fs::create_dir_all(dir.join("home")).expect("home");
    let config = serde_json::json!({"agents": [{"id": "ada", "name": "Ada", "model": MODEL, "effort": "off"}]});
    std::fs::write(dir.join("home/config.json"), config.to_string()).expect("config");
    let (addr, factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let on = Request::UpdateAgent(v1::UpdateAgent {
        agent_id: "ada".into(),
        extension: Some(v1::ExtensionChange { id: "browser".into(), enabled: Some(true), ..Default::default() }),
        ..Default::default()
    });
    assert!(matches!(apply_request(&mut client, &mut view, on).await, Body::Ack(_)), "ada's browser on");

    let mut drive = factoryd::browser_host::drive_agent_for_test(&factory, "ada", "errand-1", None).await.expect("ada drives");
    let session = drive.page().await;
    let asked = serde_json::json!({
        "expression": "[navigator.userAgent, String(navigator.webdriver)].join('|')",
        "returnByValue": true,
    });
    let answer = drive.call_in(&session, "Runtime.evaluate", asked).await;
    let said = answer["result"]["result"]["value"].as_str().unwrap_or_else(|| panic!("{answer}")).to_owned();
    let [agent, webdriver] = said.split('|').collect::<Vec<_>>()[..] else { panic!("{said}") };
    assert!(agent.contains("Macintosh") && !agent.contains("Headless"), "the Mac's own Chrome, not a headless one: {agent}");
    assert_eq!(webdriver, "false");
    drop(drive);
    factoryd::browser_host::end_for_test(&factory, "errand-1");
    factoryd::browser_host::delete_for_test(&factory, "ada").ok();
}
