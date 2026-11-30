//! The Mac's own runner, uncontained (a debug build asked with
//! CLAKTORY_BROWSER_UNCONTAINED=1): an agent's browser is the runner's
//! Chrome, run as whoever runs Claktory, with no daemon, browser user or
//! network rules, and it looks to a page as the Mac's runner does: as a
//! windowed Chrome on this Mac, in its user agent and client hints, on a
//! page, in its requests and in a worker, and on this Mac's display.
//!
//! A file of its own: it sets the process's environment and turns
//! Claktory's browser on for the process.
#![cfg(all(debug_assertions, target_os = "macos"))]

#[path = "common/mod.rs"]
mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use factory_protocol::v1::{self, client_message::Body as Request, server_message::Body};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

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
    let (url, heard) = site().await;
    drive.call_in(&session, "Page.navigate", serde_json::json!({"url": url})).await;
    let evaluate = |expression: &str| serde_json::json!({"expression": expression, "returnByValue": true, "awaitPromise": true});
    let mut loaded = false;
    for _ in 0..100 {
        let answer = drive.call_in(&session, "Runtime.evaluate", evaluate("location.protocol + document.readyState")).await;
        if answer["result"]["result"]["value"] == "http:complete" {
            loaded = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(loaded, "the page loads");
    let looks = r#"(async () => {
        const hints = await navigator.userAgentData.getHighEntropyValues(["platformVersion", "fullVersionList", "architecture"]);
        const worker = await new Promise((done) => { const worker = new Worker("/worker.js"); worker.onmessage = (event) => done(event.data); });
        const screenSays = [screen.width, screen.height, screen.availTop, screen.availHeight, devicePixelRatio, screen.colorDepth, matchMedia("(color-gamut: p3)").matches, screenX, screenY, outerWidth, outerHeight];
        return JSON.stringify({agent: navigator.userAgent, webdriver: navigator.webdriver, hints, worker, screen: screenSays});
    })()"#;
    let answer = drive.call_in(&session, "Runtime.evaluate", evaluate(looks)).await;
    let said: serde_json::Value = serde_json::from_str(answer["result"]["result"]["value"].as_str().unwrap_or_else(|| panic!("{answer}"))).expect("json");
    let agent = said["agent"].as_str().unwrap_or_default();
    assert!(agent.contains("Macintosh") && !agent.contains("Headless"), "the Mac's own Chrome, not a headless one: {said}");
    assert_eq!(said["webdriver"], false);
    let hints = &said["hints"];
    assert_eq!(hints["platform"], "macOS", "{said}");
    assert!(hints["platformVersion"].as_str().is_some_and(|version| version.split('.').count() == 3 && !version.starts_with("0.")), "{said}");
    assert!(["arm", "x86"].contains(&hints["architecture"].as_str().unwrap_or_default()), "{said}");
    let full = hints["fullVersionList"].as_array().cloned().unwrap_or_default();
    assert!(full.iter().any(|brand| brand["brand"] == "Google Chrome" && brand["version"].as_str().is_some_and(|version| version.split('.').count() == 4)), "{said}");
    assert_eq!(said["worker"]["agent"], agent, "a worker says the same");
    assert_eq!(said["worker"]["platformVersion"], hints["platformVersion"], "a worker's hints are the page's");
    // The person's display, as factoryd reads it, when this Mac shows one.
    let display = std::process::Command::new(env!("CARGO_BIN_EXE_factoryd")).args(["browser-runner", "screen"]).output().expect("factoryd runs");
    if display.status.success() {
        let display: serde_json::Value = serde_json::from_slice(&display.stdout).expect("a display");
        let says = said["screen"].as_array().cloned().unwrap_or_default();
        let [width, height, avail_top, avail_height, ratio, depth, p3, x, y, outer_width, outer_height] = &says[..] else {
            panic!("{said}")
        };
        assert_eq!((width, height, ratio), (&display["width"], &display["height"], &display["scale"]), "the display, not 800×600: {said}");
        assert_eq!(avail_top, &display["work_top"], "under the menu bar: {said}");
        let work_height = display["height"].as_u64().unwrap() - display["work_top"].as_u64().unwrap() - display["work_bottom"].as_u64().unwrap();
        assert_eq!(avail_height.as_u64(), Some(work_height), "{said}");
        assert_eq!((depth, p3), (&display["color_depth"], &display["p3"]), "{said}");
        assert!(y.as_u64() >= display["work_top"].as_u64() && x.as_u64() >= display["work_left"].as_u64(), "the window is inside the work area: {said}");
        assert!(outer_width.as_u64() <= Some(work_width(&display)) && outer_height.as_u64() <= Some(work_height), "and fits it: {said}");
    } else {
        eprintln!("no display on this Mac: its checks skipped");
    }
    let heard = heard.lock().unwrap().clone();
    let page_heard = heard.iter().find(|request| request.starts_with("GET / ")).unwrap_or_else(|| panic!("{heard:?}"));
    assert!(page_heard.contains("sec-ch-ua: ") && page_heard.contains("\"Google Chrome\""), "the page's request names Google Chrome: {page_heard}");
    assert!(page_heard.contains("sec-ch-ua-platform: \"macOS\""), "{page_heard}");
    assert!(heard.iter().all(|request| !request.to_lowercase().contains("headless")), "no request says Headless: {heard:?}");
    drop(drive);
    factoryd::browser_host::end_for_test(&factory, "errand-1");
    factoryd::browser_host::delete_for_test(&factory, "ada").ok();
}

/// A page and its worker, served on this computer (a secure context, where
/// pages read client hints), and every request's head as it came.
async fn site() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let heard = Arc::new(Mutex::new(Vec::new()));
    let kept = heard.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else { return };
            let kept = kept.clone();
            tokio::spawn(async move {
                let mut request = [0u8; 8192];
                let read = stream.read(&mut request).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&request[..read]).into_owned();
                let (kind, body) = if head.starts_with("GET /worker.js ") {
                    ("text/javascript", "navigator.userAgentData.getHighEntropyValues(['platformVersion']).then((hints) => postMessage({agent: navigator.userAgent, platformVersion: hints.platformVersion}));")
                } else {
                    ("text/html", "<!doctype html><title>Hints</title><body>hints")
                };
                kept.lock().unwrap().push(head);
                let reply = format!("HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                let _ = stream.write_all(reply.as_bytes()).await;
            });
        }
    });
    (format!("http://{address}/"), heard)
}

fn work_width(display: &serde_json::Value) -> u64 {
    display["width"].as_u64().unwrap_or(0) - display["work_left"].as_u64().unwrap_or(0) - display["work_right"].as_u64().unwrap_or(0)
}
