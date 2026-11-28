//! Browser hours: outside the person's hours an agent only looks at
//! its browser; its own hours or the default's, in the browser's time zone;
//! none until the person sets them, and only the person does.
//!
//! A file of its own: it makes Claktory's browser part of the process, and
//! stands in for the clock.
//!
//! Claktory's browser isn't on Windows.
#![cfg(unix)]

#[path = "common/mod.rs"]
mod common;

use common::{Client, View, apply_request, create_agent, create_project, send_message, temp_dir};
use factory_protocol::v1::{self, AgentStatus, client_message::Body as Request, entry::Kind, server_message::Body};

/// The moment it is at `time` on `day` of March 2026 in Rome, in ms.
fn on(day: u8, time: &str) -> i64 {
    let at: jiff::ZonedDateTime = format!("2026-03-{day}T{time}:00[Europe/Rome]").parse().expect("a time");
    at.timestamp().as_millisecond()
}

/// On 28 March 2026, the day before the clocks go forward.
fn rome(time: &str) -> i64 {
    on(28, time)
}

fn idle(view: &View, agent: &str) -> bool {
    let agent = view.agent(agent);
    agent.status() == AgentStatus::Idle && agent.queued_messages == 0
}

/// `agent` calls `tool` with `args`: what it said.
async fn call(client: &mut Client, view: &mut View, agent: &str, tool: &str, args: &str) -> String {
    let before = view.entries.len();
    apply_request(client, view, send_message(agent, &format!("call {tool} {args}"))).await;
    view.follow(client, |view| view.entries.len() >= before + 3 && idle(view, agent)).await;
    view.entries[before..]
        .iter()
        .find_map(|entry| match &entry.kind {
            Some(Kind::ToolCall(call)) => Some(call.output.clone()),
            _ => None,
        })
        .expect("a tool call")
}

fn hours(from_minute: u32, until_minute: u32) -> Option<v1::BrowserHours> {
    Some(v1::BrowserHours { from_minute, until_minute })
}

fn set(agent: &str, hours: Option<v1::BrowserHours>, use_default: bool) -> Request {
    Request::SetBrowserHours(v1::SetBrowserHours { agent_id: agent.into(), hours, use_default })
}

fn zone(name: &str) -> Request {
    Request::SetAgentBrowserLocale(v1::SetAgentBrowserLocale { time_zone: name.into(), languages: Vec::new() })
}

fn ok(reply: Body) {
    assert!(matches!(reply, Body::Ack(_)), "{reply:?}");
}

/// The machine-wide browser's hours, and the runner's.
fn shown(view: &View) -> (v1::AgentBrowser, v1::AgentBrowser) {
    let machine = view.workspace.agent_browser.clone().expect("Claktory's browser");
    let runner = view.workspace.agent_browsers.iter().find(|browser| browser.agent_id == "runner").cloned().expect("the runner's");
    (machine, runner)
}

const REFUSED: [(&str, &str); 5] = [
    ("browser_open", r#"{"url": "https://example.com/"}"#),
    ("browser_act", r#"{"op": "scroll", "direction": "down"}"#),
    ("browser_upload", r#"{"document": "d1", "target": "e1", "path": "notes.txt"}"#),
    ("browser_download", r#"{"url": "https://example.com/file.pdf"}"#),
    ("browser_sign_in", r#"{"document": "d1", "password": "e2"}"#),
];

const LOOKS: [(&str, &str); 5] = [
    ("browser_read", "{}"),
    ("browser_screenshot", "{}"),
    ("browser_watch", "{}"),
    ("browser_handoff", r#"{"kind": "payment", "what": "Pay for the order."}"#),
    ("browser_close", "{}"),
];

fn outside(said: &str) -> bool {
    said.starts_with("It's outside the person's browser hours")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn outside_its_hours_an_agent_only_looks_at_whats_open_in_its_browser() {
    factoryd::browser_host::enable_for_test();
    factoryd::browser_hours::clock_for_test(Some(rome("03:00")));
    let dir = temp_dir();
    let (addr, factory) = common::start_with(&dir, common::Scripted::signed_in()).await;
    factoryd::errands::browser_ready_for_test(&factory);
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, create_agent("site", "Runner", "")).await;
    let browser = v1::ExtensionChange { id: "browser".into(), enabled: Some(true), ..Default::default() };
    ok(apply_request(&mut client, &mut view, Request::UpdateAgent(v1::UpdateAgent { agent_id: "runner".into(), extension: Some(browser), ..Default::default() })).await);
    ok(apply_request(&mut client, &mut view, zone("Europe/Rome")).await);
    apply_request(&mut client, &mut view, Request::SelectAgent(v1::SelectAgent { agent_id: "runner".into() })).await;

    // A fresh Claktory has no hours: an agent acts even at 3:00.
    view.follow(&mut client, |view| view.workspace.agent_browsers.iter().any(|browser| browser.agent_id == "runner")).await;
    let (machine, runner) = shown(&view);
    assert_eq!((machine.hours, runner.hours, runner.own_hours, runner.look_only, runner.hours_change_ms), (None, None, false, false, 0));
    let said = call(&mut client, &mut view, "runner", "browser_act", r#"{"op": "scroll", "direction": "down"}"#).await;
    assert!(!outside(&said), "{said}");

    // From 7:00 until midnight, for every agent.
    factoryd::browser_hours::clock_for_test(Some(rome("06:30")));
    ok(apply_request(&mut client, &mut view, set("", hours(420, 1440), false)).await);
    let (machine, runner) = shown(&view);
    assert_eq!(machine.hours, hours(420, 1440));
    assert_eq!((runner.hours, runner.own_hours, runner.look_only), (hours(420, 1440), false, true));
    assert_eq!(runner.hours_change_ms, rome("07:00"));

    // Before 7:00 it only looks.
    for (tool, args) in REFUSED {
        let said = call(&mut client, &mut view, "runner", tool, args).await;
        assert!(outside(&said), "{tool}: {said}");
        assert!(said.contains("it's 6:30 where your browser is, and you can act in it again at 7:00 (Europe/Rome time)"), "{said}");
        assert!(said.contains("browser_read, browser_screenshot, browser_watch, browser_handoff and browser_close still work") && said.contains(r#"{"at": "2026-03-28 "#), "{said}");
        assert!(said.ends_with("Nothing was done."), "{said}");
    }
    for (tool, args) in LOOKS {
        let said = call(&mut client, &mut view, "runner", tool, args).await;
        assert!(!said.contains("browser hours"), "{tool}: {said}");
    }
    // Reached through extension_call, as an extension turned on mid-context is.
    let said = call(&mut client, &mut view, "runner", "extension_call", r#"{"tool": "browser_act", "args": {"op": "scroll"}}"#).await;
    assert!(outside(&said), "{said}");

    // From 7:00 it acts.
    factoryd::browser_hours::clock_for_test(Some(rome("07:00")));
    let said = call(&mut client, &mut view, "runner", "browser_act", r#"{"op": "scroll", "direction": "down"}"#).await;
    assert!(!outside(&said), "{said}");

    // Its time zone is the browser's: 7:30 in Rome is 6:30 in London.
    factoryd::browser_hours::clock_for_test(Some(rome("07:30")));
    ok(apply_request(&mut client, &mut view, zone("Europe/London")).await);
    let said = call(&mut client, &mut view, "runner", "browser_act", r#"{"op": "scroll", "direction": "down"}"#).await;
    assert!(said.contains("it's 6:30 where your browser is, and you can act in it again at 7:00 (Europe/London time)"), "{said}");
    ok(apply_request(&mut client, &mut view, zone("Europe/Rome")).await);

    // Hours past midnight: from 22:00 until 6:00.
    ok(apply_request(&mut client, &mut view, set("", hours(22 * 60, 6 * 60), false)).await);
    let said = call(&mut client, &mut view, "runner", "browser_act", r#"{"op": "scroll", "direction": "down"}"#).await;
    assert!(said.contains("you can act in it again at 22:00"), "{said}");
    for time in ["23:30", "05:59"] {
        factoryd::browser_hours::clock_for_test(Some(rome(time)));
        let said = call(&mut client, &mut view, "runner", "browser_act", r#"{"op": "scroll", "direction": "down"}"#).await;
        assert!(!outside(&said), "{time}: {said}");
    }
    factoryd::browser_hours::clock_for_test(Some(rome("23:30")));
    ok(apply_request(&mut client, &mut view, set("", hours(22 * 60, 6 * 60), false)).await);
    let (machine, runner) = shown(&view);
    assert_eq!((machine.hours, runner.look_only), (hours(1320, 360), false));
    assert_eq!(runner.hours_change_ms, on(29, "06:00"));

    // Its own hours, any time, over the default's; then the default's again.
    factoryd::browser_hours::clock_for_test(Some(rome("12:00")));
    ok(apply_request(&mut client, &mut view, set("runner", None, false)).await);
    let (machine, runner) = shown(&view);
    assert_eq!(machine.hours, hours(1320, 360), "the default stays");
    assert_eq!((runner.hours, runner.own_hours, runner.look_only, runner.hours_change_ms), (None, true, false, 0));
    let said = call(&mut client, &mut view, "runner", "browser_act", r#"{"op": "scroll", "direction": "down"}"#).await;
    assert!(!outside(&said), "{said}");
    ok(apply_request(&mut client, &mut view, set("runner", None, true)).await);
    let (_, runner) = shown(&view);
    assert_eq!((runner.hours, runner.own_hours, runner.look_only), (hours(1320, 360), false, true));
    let said = call(&mut client, &mut view, "runner", "browser_act", r#"{"op": "scroll", "direction": "down"}"#).await;
    assert!(outside(&said), "{said}");

    // Deleted, its own hours go with it: an agent given its id later
    // follows the default.
    ok(apply_request(&mut client, &mut view, set("runner", hours(9 * 60, 10 * 60), false)).await);
    assert!(shown(&view).1.own_hours);
    apply_request(&mut client, &mut view, Request::DeleteAgent(v1::DeleteAgent { agent_id: "runner".into() })).await;
    apply_request(&mut client, &mut view, create_agent("site", "Runner", "")).await;
    let browser = v1::ExtensionChange { id: "browser".into(), enabled: Some(true), ..Default::default() };
    ok(apply_request(&mut client, &mut view, Request::UpdateAgent(v1::UpdateAgent { agent_id: "runner".into(), extension: Some(browser), ..Default::default() })).await);
    view.follow(&mut client, |view| view.workspace.agent_browsers.iter().any(|browser| browser.agent_id == "runner")).await;
    let (_, runner) = shown(&view);
    assert_eq!((runner.hours, runner.own_hours), (hours(1320, 360), false));
    apply_request(&mut client, &mut view, Request::SelectAgent(v1::SelectAgent { agent_id: "runner".into() })).await;

    // Any time, for everyone.
    ok(apply_request(&mut client, &mut view, set("", None, false)).await);
    let (machine, runner) = shown(&view);
    assert_eq!((machine.hours, runner.hours, runner.look_only), (None, None, false));

    // What can't be.
    let refused = |reply: Body| match reply {
        Body::Error(error) => error.message,
        other => panic!("not refused: {other:?}"),
    };
    assert!(refused(apply_request(&mut client, &mut view, set("", hours(600, 600), false)).await).contains("isn't their start"));
    assert!(refused(apply_request(&mut client, &mut view, set("", None, true)).await).contains("Only an agent"));
    refused(apply_request(&mut client, &mut view, set("nobody", None, false)).await);
    factoryd::browser_hours::clock_for_test(None);
}

/// Only the person sets them and the time zone they're in, never an
/// agent's command or the settings file; they outlast a restart, and an
/// existing Claktory has none until they're set.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_person_sets_browser_hours_and_they_outlast_a_restart() {
    factoryd::browser_host::enable_for_test();
    let dir = temp_dir();
    std::fs::create_dir_all(dir.join("home")).expect("home");
    std::fs::write(dir.join("home/config.json"), r#"{"browser": {"time_zone": "Asia/Tokyo"}}"#).expect("an older config");
    let (addr, factory) = common::start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    assert_eq!(view.workspace.agent_browser.clone().expect("the browser").hours, None);

    let mut script = Client::open(addr).await;
    let hello = v1::Hello {
        protocol_version: factory_protocol::PROTOCOL_VERSION,
        client_version: "test".into(),
        token: common::tool_token(addr),
        ..Default::default()
    };
    script.send(v1::ClientMessage { id: 1, body: Some(Request::Hello(hello)) }).await;
    script.welcomed().await;
    match script.request(set("", None, false)).await.body {
        Body::Error(error) => assert_eq!(error.code(), v1::ErrorCode::PersonOnly),
        other => panic!("an agent's command set them: {other:?}"),
    }

    ok(apply_request(&mut client, &mut view, set("", hours(9 * 60, 17 * 60), false)).await);

    // The time zone they're in is the person's too: written in the settings
    // file, it's put back.
    let path = dir.join("home/config.json");
    std::fs::write(&path, r#"{"browser": {"time_zone": "Pacific/Kiritimati"}}"#).expect("an agent's edit");
    let put_back = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !std::fs::read_to_string(&path).expect("config").contains("Asia/Tokyo") {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(put_back.is_ok(), "{}", std::fs::read_to_string(&path).expect("config"));
    assert_eq!(view.workspace.agent_browser.clone().expect("the browser").time_zone, "Asia/Tokyo");
    drop((client, script));
    drop(factory);
    let (addr, _factory) = common::start(&dir).await;
    let (_client, workspace, _) = Client::connect(addr).await;
    assert_eq!(workspace.agent_browser.expect("the browser").hours, hours(540, 1020));
}
