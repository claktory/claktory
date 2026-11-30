//! A Mac's browser runner, run as it is (`factoryd browser-runner run`)
//! over a real headless Chrome, uncontained (a debug build's tests only:
//! the browser's own user and pf are the daemon's, proved on a VM): it
//! speaks C1 as the Linux runner does, shows the page in front over
//! DevTools, takes the person's input there, and passes nothing of
//! factoryd's while undriven.

use std::io::Write;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use factoryd::browser_runner::wire::{self, Channel, Control, FrameHeader, InputEvent, Mode, Report, Way};
use serde_json::{Value, json};

/// Chrome for Testing where the extension's tests put it, else Google
/// Chrome; None skips (a Mac without either).
fn chrome() -> Option<std::path::PathBuf> {
    let home = std::path::PathBuf::from(std::env::var_os("HOME")?);
    let root = home.join(".cache/chrome-for-testing/chrome");
    let mut versions: Vec<_> = std::fs::read_dir(&root).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    versions.sort();
    versions
        .iter()
        .rev()
        .map(|version| version.join("chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"))
        .chain([std::path::PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")])
        .find(|binary| binary.is_file())
}

struct Runner {
    child: Child,
    stdin: ChildStdin,
    from: Receiver<(Channel, Vec<u8>)>,
    tmp: std::path::PathBuf,
}

impl Runner {
    fn start(chrome: &std::path::Path) -> Runner {
        let tmp = std::env::temp_dir().join(format!("claktory-macrunner-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_factoryd"))
            .args(["browser-runner", "run"])
            .env("CLAKTORY_BROWSER_UNCONTAINED", "1")
            .env("CHROME", chrome)
            .env("TMPDIR", &tmp)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (to, from) = channel();
        std::thread::spawn(move || {
            while let Ok(Some(frame)) = wire::read(&mut stdout, Way::Out) {
                if to.send(frame).is_err() {
                    return;
                }
            }
        });
        Runner { child, stdin, from, tmp }
    }

    fn send(&mut self, channel: Channel, payload: &[u8]) {
        wire::write(&mut self.stdin, channel, payload, Way::In).unwrap();
        self.stdin.flush().unwrap();
    }

    fn control(&mut self, control: &Control) {
        self.send(Channel::Control, &wire::encode(control));
    }

    fn cdp(&mut self, message: Value) {
        self.send(Channel::Cdp, message.to_string().as_bytes());
    }

    /// The first frame `want` takes within 30 s; what comes before it is
    /// passed over.
    fn until<T>(&self, mut want: impl FnMut(Channel, &[u8]) -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let (channel, payload) = self.from.recv_timeout(left).expect("the runner said it in time");
            if let Some(found) = want(channel, &payload) {
                return found;
            }
        }
    }

    fn report(&self, mut want: impl FnMut(&Report) -> bool) -> Report {
        self.until(|channel, payload| {
            let report = (channel == Channel::Control).then(|| wire::decode::<Report>(payload)).flatten()?;
            assert!(!matches!(&report, Report::Error { fatal: true, .. }), "{report:?}");
            want(&report).then_some(report)
        })
    }

    fn answer(&self, id: u64) -> Value {
        self.until(|channel, payload| {
            let message: Value = (channel == Channel::Cdp).then(|| serde_json::from_slice(payload).ok()).flatten()?;
            (message["id"] == id).then_some(message)
        })
    }

    /// Nothing on CDP for `id` within `within`.
    fn no_answer(&self, id: u64, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match self.from.recv_timeout(left) {
                Ok((Channel::Cdp, payload)) if serde_json::from_slice::<Value>(&payload).is_ok_and(|message| message["id"] == id) => return false,
                Ok(_) => {}
                Err(_) => return true,
            }
        }
        true
    }

    fn frame(&self) -> (FrameHeader, Vec<u8>) {
        self.until(|channel, payload| {
            let (header, jpeg) = (channel == Channel::Frames).then(|| FrameHeader::split(payload)).flatten()?;
            Some((header, jpeg.to_vec()))
        })
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.tmp);
    }
}

const FORM: &str = "data:text/html,<title>form</title><input id=x style='position:absolute;left:10px;top:10px;width:300px;height:40px'>";

#[test]
fn a_macs_runner_shows_the_page_in_front_and_takes_the_persons_input() {
    let Some(chrome) = chrome() else { return };
    let mut runner = Runner::start(&chrome);
    let start = Control::Start { profile: "macrunner".into(), mode: Mode::Driven, url: None, width: 1024, height: 768, time_zone: None, languages: Vec::new(), screen: None };
    runner.control(&start);
    let Report::Ready { wire: version, chrome: said, mode, .. } = runner.report(|report| matches!(report, Report::Ready { .. })) else { unreachable!() };
    assert_eq!((version, mode), (wire::VERSION, Mode::Driven));
    assert!(said.starts_with(|first: char| first.is_ascii_digit()), "Chrome's version: {said}");

    // factoryd opens a page and brings it to the front: the view shows it.
    runner.cdp(json!({"id": 1, "method": "Target.createTarget", "params": {"url": FORM}}));
    let target = runner.answer(1)["result"]["targetId"].as_str().unwrap().to_owned();
    runner.cdp(json!({"id": 2, "method": "Target.activateTarget", "params": {"targetId": target}}));
    runner.answer(2);
    runner.control(&Control::View { on: true, max_width: 640, quality_hint: 0 });
    let (header, jpeg) = runner.frame();
    assert_eq!(&jpeg[..2], [0xff, 0xd8], "a JPEG");
    assert!(header.width <= 640 && header.screen_width > 0, "{header:?}");
    runner.send(Channel::Frames, &wire::ack(header.seq));

    // The person's click and typing land in the page shown. (The first
    // frame may still be the blank tab Chrome started with, if it was
    // asked for before Chrome told of the new one: the person clicks
    // again, as they would, until their text is there.)
    runner.cdp(json!({"id": 3, "method": "Target.attachToTarget", "params": {"targetId": target, "flatten": true}}));
    let session = runner.answer(3)["result"]["sessionId"].as_str().unwrap().to_owned();
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut id = 10;
    loop {
        let select_all = InputEvent::Key { key: "a".into(), mods: vec![wire::Modifier::Meta] };
        for event in [InputEvent::Click { x: 50, y: 30 }, select_all, InputEvent::Text { s: "hello".into() }] {
            runner.send(Channel::Input, &serde_json::to_vec(&event).unwrap());
        }
        id += 1;
        runner.cdp(json!({"id": id, "sessionId": session, "method": "Runtime.evaluate", "params": {"expression": "document.getElementById('x').value", "returnByValue": true}}));
        if runner.answer(id)["result"]["result"]["value"] == "hello" {
            break;
        }

        assert!(Instant::now() < deadline, "the person's typing never reached the page");
        std::thread::sleep(Duration::from_millis(500));
    }

    // Pages see a windowed Chrome, not a headless one.
    runner.cdp(json!({"id": 50, "sessionId": session, "method": "Runtime.evaluate", "params": {"expression": "navigator.userAgent", "returnByValue": true}}));
    let agent = runner.answer(50)["result"]["result"]["value"].as_str().unwrap_or_default().to_owned();
    assert!(agent.contains(" Chrome/") && !agent.contains("Headless"), "{agent}");

    // Undriven, Chrome keeps its pipe for the view, but nothing of
    // factoryd's reaches it, and nothing of it reaches factoryd.
    runner.control(&Control::Mode { mode: Mode::Undriven, url: Some("https://example.com/".into()) });
    runner.report(|report| matches!(report, Report::ModeChanged { mode: Mode::Undriven }));
    runner.cdp(json!({"id": 99, "method": "Browser.getVersion"}));
    assert!(runner.no_answer(99, Duration::from_secs(3)), "factoryd drove an undriven Chrome");
    runner.control(&Control::View { on: true, max_width: 640, quality_hint: 0 });
    let (header, _) = runner.frame();
    runner.send(Channel::Frames, &wire::ack(header.seq));

    runner.control(&Control::Stop);
    runner.report(|report| matches!(report, Report::Stopped { .. }));
}
