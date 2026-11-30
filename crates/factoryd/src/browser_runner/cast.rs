//! A headless Chrome's live view (a Mac's, where there's no private screen
//! to capture): the page in front, from CDP's screencast on a session of
//! the runner's own; the person's input in through CDP's Input domain on
//! that session; their pastes typed as text. Its calls have ids of its own
//! and its sessions are its own, so nothing of it reaches factoryd, and
//! nothing of factoryd's reaches it. The page shown is the one factoryd
//! last brought to the front, else the newest, as a window shows the tab
//! opened last. Its session on the browser also holds one on every page,
//! frame and worker, each held before it runs, to set what Chrome says of
//! itself there as a windowed Chrome would (`hints`).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Write;

use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};

use super::Outbox;
use super::wire::{self, Button, Channel, FrameHeader, InputEvent, Modifier};

/// The live view's own ids: above factoryd's errands', below the host's
/// own (2 000 000 000 on) and the runner's downloads'.
const OWN_IDS: u64 = 1_000_000_000;
const OWN_END: u64 = 1_900_000_000;

/// `Target.setAutoAttach`'s parameters: every page, frame and worker
/// attached to it, each held until it has set what Chrome says of itself
/// there.
fn hold_all() -> Value {
    json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true})
}

/// The quality of a frame when the viewer gives none.
const QUALITY: u8 = 60;
const MAX_HEIGHT: u16 = 4096;
/// Answers waited for at once; more means Chrome stopped answering, and
/// the oldest are forgotten.
const ASKED_MOST: usize = 256;

/// What one of its calls was for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Asked {
    /// Its own session on the browser, for the tabs.
    Browser,
    /// The tabs there already, told before this is answered.
    Discover,
    /// Its session on a page, to show it.
    Attach(String),
    Screencast,
    /// The first frame, before the page paints again.
    Shot,
    /// The window of the page shown, to resize it.
    Window(u16, u16),
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct View {
    max_width: u16,
    quality: u8,
}

pub(crate) struct Cast {
    out: Outbox,
    state: RefCell<State>,
}

struct State {
    /// The Chrome of now's pipe; None before one starts or once it broke.
    pipe: Option<File>,
    next: u64,
    asked: HashMap<u64, Asked>,
    /// Its session on the browser, for the tabs' comings and goings.
    browser: Option<String>,
    /// Pages, oldest first (those there before it looked, in Chrome's order).
    pages: Vec<String>,
    /// The tabs there before it looked have all been told.
    discovered: bool,
    /// The page factoryd last brought to the front, known yet or not.
    front: Option<String>,
    shown: Option<String>,
    /// Its session on the page shown.
    session: Option<String>,
    view: Option<View>,
    casting: bool,
    /// The screencast frame waiting for the viewer's ack.
    unacked: Option<i64>,
    seq: u32,
    size: (u16, u16),
    /// The person's turn on the clipboard: pastes count.
    watching: bool,
    /// The mouse buttons held, as CDP's `buttons`.
    buttons: u32,
    /// `Emulation.setUserAgentOverride`'s parameters (`hints`).
    identity: Option<Value>,
    /// `Emulation.setEmulatedMedia`'s, for pages and frames (`hints::media`).
    media: Option<Value>,
    /// Its sessions on every page, frame and worker, which keep `identity`
    /// set there while they last.
    held: HashSet<String>,
}

/// The fields of a DevTools message that say whose it is.
#[derive(Deserialize)]
struct Head {
    id: Option<u64>,
    #[serde(rename = "sessionId")]
    session: Option<String>,
    method: Option<String>,
}

impl Cast {
    pub fn new(out: &Outbox, width: u16, height: u16) -> Cast {
        Cast { out: out.clone(), state: RefCell::new(State::fresh(None, None, (width, height), false)) }
    }

    /// A Chrome that started (again): what the one before showed is
    /// forgotten, and the page in front found again; the view stays as the
    /// viewer asked. `identity` is what it says of itself on every page and
    /// worker (`hints::user_agent_override`), `media` what pages read of the
    /// display beyond its screen (`hints::media`).
    pub fn attach(&self, pipe: Option<File>, identity: Value, media: Option<Value>) {
        let mut state = self.state.borrow_mut();
        let seq = state.seq;
        *state = State::fresh(pipe, state.view, state.size, state.watching);
        state.seq = seq;
        state.identity = Some(identity);
        state.media = media;
        state.call(None, "Target.attachToBrowserTarget", json!({}), Asked::Browser);
    }

    /// One of Chrome's messages: true when it's the live view's own (an
    /// answer to it, or on its sessions), which goes no further.
    pub fn take(&self, message: &[u8]) -> bool {
        let Ok(head) = serde_json::from_slice::<Head>(message) else { return false };
        let mut state = self.state.borrow_mut();
        let own_answer = head.id.is_some_and(|id| (OWN_IDS..OWN_END).contains(&id));
        let own_session = head.session.as_ref().is_some_and(|session| {
            Some(session) == state.browser.as_ref() || Some(session) == state.session.as_ref() || state.held.contains(session)
        });
        let detached = head.method.as_deref() == Some("Target.detachedFromTarget");
        if !own_answer && !own_session && !detached {
            return false;
        }
        let Ok(message) = serde_json::from_slice::<Value>(message) else { return own_answer || own_session };
        if own_answer {
            let id = head.id.unwrap_or_default();
            if let Some(asked) = state.asked.remove(&id) {
                state.answered(asked, &message, &self.out);
            }
            return true;
        }
        if detached {
            let gone = message["params"]["sessionId"].as_str().map(str::to_owned);
            if let Some(held) = gone.as_ref().filter(|gone| state.held.contains(*gone)) {
                state.held.remove(held);
                return true;
            }
            if gone.is_none() || (gone != state.session && gone != state.browser) {
                return false;
            }
            if gone == state.session {
                state.session = None;
                state.casting = false;
                state.unacked = None;
            } else {
                state.browser = None;
            }
            return true;
        }
        state.event(&message, &self.out);
        true
    }

    /// One of factoryd's messages on its way to Chrome: the page it brings
    /// to the front is the one shown.
    pub fn saw(&self, message: &[u8]) {
        let Ok(message) = serde_json::from_slice::<Value>(message) else { return };
        if message["method"] == "Target.activateTarget"
            && let Some(target) = message["params"]["targetId"].as_str().filter(|target| target.len() <= 128)
        {
            let mut state = self.state.borrow_mut();
            state.front = Some(target.to_owned());
            if state.pages.iter().any(|page| page == target) {
                state.show(target);
            }
        }
    }

    /// From factoryd, for the view (C1 channels 2 to 4): a frame's ack, the
    /// person's input, or text to paste. What doesn't read is dropped.
    pub fn screen(&self, channel: Channel, payload: Vec<u8>) {
        let mut state = self.state.borrow_mut();
        match channel {
            Channel::Frames => {
                if wire::read_ack(&payload).is_some()
                    && let Some(frame) = state.unacked.take()
                {
                    let session = state.session.clone();
                    state.call(session.as_deref(), "Page.screencastFrameAck", json!({"sessionId": frame}), Asked::Nothing);
                }
            }
            Channel::Input => {
                if let Some(event) = InputEvent::parse(&payload) {
                    state.input(event);
                }
            }
            Channel::Clipboard => {
                if state.watching
                    && let Ok(text) = String::from_utf8(payload)
                {
                    let session = state.session.clone();
                    state.call(session.as_deref(), "Input.insertText", json!({"text": text}), Asked::Nothing);
                }
            }
            Channel::Control | Channel::Cdp | Channel::Files => {}
        }
    }

    /// Frames on or off, at most `max_width` wide; `quality_hint` 1 to
    /// 100, 0 for the runner's own.
    pub fn view(&self, on: bool, max_width: u16, quality_hint: u8) {
        let mut state = self.state.borrow_mut();
        if state.casting {
            let session = state.session.clone();
            state.call(session.as_deref(), "Page.stopScreencast", json!({}), Asked::Nothing);
        }
        state.casting = false;
        state.unacked = None;
        state.view = on.then(|| View { max_width: max_width.max(1), quality: if (1..=100).contains(&quality_hint) { quality_hint } else { QUALITY } });
        state.cast();
    }

    /// The page shown's window, `width` × `height` now.
    pub fn resize(&self, width: u16, height: u16) -> Result<(), String> {
        let mut state = self.state.borrow_mut();
        state.size = (width, height);
        let Some(target) = state.shown.clone() else { return Err("no page is shown".to_owned()) };
        state.call(None, "Browser.getWindowForTarget", json!({"targetId": target}), Asked::Window(width, height));
        if state.pipe.is_none() { Err("Chrome's pipe is closed".to_owned()) } else { Ok(()) }
    }

    /// The person's turn on the clipboard: pastes count, or don't.
    pub fn watch_clipboard(&self, on: bool) {
        self.state.borrow_mut().watching = on;
    }

    /// Nothing to empty: a headless Chrome's clipboard is its own, and goes
    /// with it when it starts again.
    pub fn forget_clipboard(&self) -> Result<(), String> {
        Ok(())
    }
}

impl State {
    fn fresh(pipe: Option<File>, view: Option<View>, size: (u16, u16), watching: bool) -> State {
        State {
            pipe,
            next: OWN_IDS,
            asked: HashMap::new(),
            browser: None,
            pages: Vec::new(),
            discovered: false,
            front: None,
            shown: None,
            session: None,
            view,
            casting: false,
            unacked: None,
            seq: 0,
            size,
            watching,
            buttons: 0,
            identity: None,
            media: None,
            held: HashSet::new(),
        }
    }

    /// One call of its own, on `session` (the browser itself for None).
    fn call(&mut self, session: Option<&str>, method: &str, params: Value, asked: Asked) {
        let Some(pipe) = &mut self.pipe else { return };
        self.next = if self.next + 1 >= OWN_END { OWN_IDS } else { self.next + 1 };
        let mut message = json!({"id": self.next, "method": method, "params": params});
        if let Some(session) = session {
            message["sessionId"] = json!(session);
        }
        let mut bytes = message.to_string().into_bytes();
        bytes.push(0);
        if pipe.write_all(&bytes).is_err() {
            self.pipe = None;
            return;
        }
        if self.asked.len() >= ASKED_MOST
            && let Some(oldest) = self.asked.keys().min().copied()
        {
            self.asked.remove(&oldest);
        }
        self.asked.insert(self.next, asked);
    }

    fn answered(&mut self, asked: Asked, message: &Value, out: &Outbox) {
        let result = &message["result"];
        match asked {
            Asked::Browser => {
                let Some(session) = result["sessionId"].as_str().filter(|session| session.len() <= 128) else { return };
                self.browser = Some(session.to_owned());
                self.call(Some(session), "Target.setAutoAttach", hold_all(), Asked::Nothing);
                self.call(Some(session), "Target.setDiscoverTargets", json!({"discover": true}), Asked::Discover);
            }
            Asked::Attach(target) => {
                let Some(session) = result["sessionId"].as_str().filter(|session| session.len() <= 128).map(str::to_owned) else { return };
                if self.shown.as_deref() != Some(target.as_str()) {
                    self.call(None, "Target.detachFromTarget", json!({"sessionId": session}), Asked::Nothing);
                    return;
                }
                self.session = Some(session.clone());
                self.call(Some(&session), "Page.enable", json!({}), Asked::Nothing);
                // The page shown is the one in front, focused as a window
                // in front is, so the person's click focuses what's under it.
                self.call(Some(&session), "Emulation.setFocusEmulationEnabled", json!({"enabled": true}), Asked::Nothing);
                self.cast();
            }
            Asked::Discover => {
                self.discovered = true;
                // The page in front, or the newest there was.
                if self.shown.is_none()
                    && let Some(page) = self.front.clone().filter(|front| self.pages.contains(front)).or_else(|| self.pages.last().cloned())
                {
                    self.show(&page);
                }
            }
            Asked::Screencast => {
                if result.is_object() {
                    self.casting = true;
                    self.first_frame();
                }
            }
            Asked::Shot => {
                if let Some(data) = result["data"].as_str() {
                    let (width, height) = self.size;
                    self.frame(data, width, height, out);
                }
            }
            Asked::Window(width, height) => {
                if let Some(window) = result["windowId"].as_i64() {
                    let bounds = json!({"width": width, "height": height});
                    self.call(None, "Browser.setWindowBounds", json!({"windowId": window, "bounds": bounds}), Asked::Nothing);
                }
            }
            Asked::Nothing => {}
        }
    }

    /// An event on one of its sessions.
    fn event(&mut self, message: &Value, out: &Outbox) {
        let params = &message["params"];
        match message["method"].as_str() {
            Some("Target.attachedToTarget") => {
                let Some(session) = params["sessionId"].as_str().filter(|session| session.len() <= 128).map(str::to_owned) else { return };
                let kind = params["targetInfo"]["type"].as_str().unwrap_or_default().to_owned();
                self.hold(&session, &kind);
            }
            Some("Target.targetCreated") if params["targetInfo"]["type"] == "page" => {
                let Some(target) = params["targetInfo"]["targetId"].as_str().filter(|target| target.len() <= 128) else { return };
                if !self.pages.iter().any(|page| page == target) {
                    self.pages.push(target.to_owned());
                }
                // A tab opened since it looked comes to the front, as a new
                // tab does; of those there before, the one factoryd brought
                // to the front, or else the newest, once all are told.
                if self.discovered || self.front.as_deref() == Some(target) {
                    self.show(target);
                }
            }
            Some("Target.targetDestroyed") => {
                let Some(target) = params["targetId"].as_str() else { return };
                self.pages.retain(|page| page != target);
                if self.shown.as_deref() == Some(target) {
                    self.shown = None;
                    self.session = None;
                    self.casting = false;
                    self.unacked = None;
                    let front = self.front.clone().filter(|front| self.pages.contains(front));
                    if let Some(next) = front.or_else(|| self.pages.last().cloned()) {
                        self.show(&next);
                    }
                }
            }
            // A screencast refused while the page was between two documents
            // starts once it's in one.
            Some("Page.frameNavigated" | "Page.loadEventFired") => self.cast(),
            Some("Page.screencastFrame") => {
                let Some(data) = params["data"].as_str() else { return };
                let frame = params["sessionId"].as_i64();
                let size = |name: &str| params["metadata"][name].as_f64().map(|pixels| pixels.round().clamp(1.0, f64::from(u16::MAX)) as u16);
                let (width, height) = (size("deviceWidth").unwrap_or(self.size.0), size("deviceHeight").unwrap_or(self.size.1));
                if self.frame(data, width, height, out) {
                    self.unacked = frame;
                } else if let Some(frame) = frame {
                    // One it couldn't send is acked here, or Chrome would wait
                    // for the viewer's ack forever.
                    let session = self.session.clone();
                    self.call(session.as_deref(), "Page.screencastFrameAck", json!({"sessionId": frame}), Asked::Nothing);
                }
            }
            _ => {}
        }
    }

    /// A page, frame or worker Chrome held for it before it ran: what Chrome
    /// says of itself is set there (and on a page or frame, what it reads of
    /// the display), the same for whatever it starts in turn, and it runs. Anything else runs, let go.
    fn hold(&mut self, session: &str, kind: &str) {
        let domain = match kind {
            "page" | "iframe" => Some("Emulation"),
            "worker" | "shared_worker" | "service_worker" => Some("Network"),
            _ => None,
        };
        match (domain, self.identity.clone()) {
            (Some(domain), Some(identity)) => {
                self.held.insert(session.to_owned());
                self.call(Some(session), &format!("{domain}.setUserAgentOverride"), identity, Asked::Nothing);
                if let Some(media) = self.media.clone().filter(|_| domain == "Emulation") {
                    self.call(Some(session), "Emulation.setEmulatedMedia", media, Asked::Nothing);
                }
                self.call(Some(session), "Target.setAutoAttach", hold_all(), Asked::Nothing);
                self.call(Some(session), "Runtime.runIfWaitingForDebugger", json!({}), Asked::Nothing);
            }
            _ => {
                self.call(Some(session), "Runtime.runIfWaitingForDebugger", json!({}), Asked::Nothing);
                self.call(None, "Target.detachFromTarget", json!({"sessionId": session}), Asked::Nothing);
            }
        }
    }

    /// Shows `target`: its own session on it, the one before let go.
    fn show(&mut self, target: &str) {
        if self.shown.as_deref() == Some(target) {
            return;
        }
        if let Some(session) = self.session.take() {
            self.call(None, "Target.detachFromTarget", json!({"sessionId": session}), Asked::Nothing);
        }
        self.shown = Some(target.to_owned());
        self.casting = false;
        self.unacked = None;
        self.call(None, "Target.attachToTarget", json!({"targetId": target, "flatten": true}), Asked::Attach(target.to_owned()));
    }

    /// Starts the screencast the viewer wants, unless it runs.
    fn cast(&mut self) {
        let (Some(view), Some(session), false) = (self.view, self.session.clone(), self.casting) else { return };
        let params = json!({"format": "jpeg", "quality": view.quality, "maxWidth": view.max_width, "maxHeight": MAX_HEIGHT, "everyNthFrame": 1});
        self.call(Some(&session), "Page.startScreencast", params, Asked::Screencast);
    }

    /// A headless Chrome sends no screencast frame until the page paints
    /// again, so an idle page would show nothing: the first frame is a
    /// screenshot, scaled to fit the view.
    fn first_frame(&mut self) {
        let (Some(view), Some(session)) = (self.view, self.session.clone()) else { return };
        let (width, height) = self.size;
        let scale = if width > view.max_width { f64::from(view.max_width.saturating_sub(1).max(1)) / f64::from(width) } else { 1.0 };
        let clip = json!({"x": 0, "y": 0, "width": width, "height": height, "scale": scale});
        self.call(Some(&session), "Page.captureScreenshot", json!({"format": "jpeg", "quality": view.quality, "clip": clip}), Asked::Shot);
    }

    /// One frame to factoryd: a base64 JPEG of a page `width` × `height`;
    /// false when it isn't one, or no one watches.
    fn frame(&mut self, data: &str, width: u16, height: u16, out: &Outbox) -> bool {
        if self.view.is_none() {
            return false;
        }
        let Ok(jpeg) = base64::engine::general_purpose::STANDARD.decode(data) else { return false };
        let Some((frame_width, frame_height)) = crate::browser_host::view::jpeg_size(&jpeg) else { return false };
        self.seq = self.seq.wrapping_add(1);
        let header = FrameHeader { seq: self.seq, width: frame_width, height: frame_height, screen_width: width, screen_height: height };
        let mut payload = header.encode().to_vec();
        payload.extend_from_slice(&jpeg);
        out.send(Channel::Frames, payload);
        true
    }

    /// The person's input, on the page shown.
    fn input(&mut self, event: InputEvent) {
        let Some(session) = self.session.clone() else { return };
        for (method, params) in self.calls(event) {
            self.call(Some(&session), method, params, Asked::Nothing);
        }
    }

    /// What `event` is in CDP's Input domain, keeping track of the buttons
    /// held.
    fn calls(&mut self, event: InputEvent) -> Vec<(&'static str, Value)> {
        let mouse = |kind: &str, x: u32, y: u32, button: &str, buttons: u32| {
            ("Input.dispatchMouseEvent", json!({"type": kind, "x": x, "y": y, "button": button, "buttons": buttons, "clickCount": 1}))
        };
        match event {
            InputEvent::Move { x, y } => {
                let held = held_button(self.buttons);
                vec![("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x, "y": y, "button": held, "buttons": self.buttons}))]
            }
            InputEvent::Down { button, x, y } => {
                self.buttons |= bit(button);
                vec![mouse("mousePressed", x, y, name(button), self.buttons)]
            }
            InputEvent::Up { button, x, y } => {
                self.buttons &= !bit(button);
                vec![mouse("mouseReleased", x, y, name(button), self.buttons)]
            }
            InputEvent::Click { x, y } => vec![mouse("mousePressed", x, y, "left", 1), mouse("mouseReleased", x, y, "left", 0)],
            InputEvent::Wheel { x, y, dx, dy } => {
                vec![("Input.dispatchMouseEvent", json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": dx * 100, "deltaY": dy * 100}))]
            }
            InputEvent::Key { key, mods } => key_events(&key, &mods).into_iter().map(|params| ("Input.dispatchKeyEvent", params)).collect(),
            InputEvent::Text { s } => vec![("Input.insertText", json!({"text": s}))],
        }
    }
}

fn bit(button: Button) -> u32 {
    match button {
        Button::Left => 1,
        Button::Right => 2,
        Button::Middle => 4,
    }
}

fn name(button: Button) -> &'static str {
    match button {
        Button::Left => "left",
        Button::Middle => "middle",
        Button::Right => "right",
    }
}

/// The button a move drags with: the first held, or none.
fn held_button(buttons: u32) -> &'static str {
    if buttons & 1 != 0 {
        "left"
    } else if buttons & 2 != 0 {
        "right"
    } else if buttons & 4 != 0 {
        "middle"
    } else {
        "none"
    }
}

/// Keys with a name of their own: (key, code, Windows' virtual key, the
/// text it types).
const NAMED: [(&str, &str, u32, &str); 15] = [
    ("Enter", "Enter", 13, "\r"),
    ("Tab", "Tab", 9, ""),
    ("Backspace", "Backspace", 8, ""),
    ("Escape", "Escape", 27, ""),
    ("Delete", "Delete", 46, ""),
    ("Insert", "Insert", 45, ""),
    ("Home", "Home", 36, ""),
    ("End", "End", 35, ""),
    ("PageUp", "PageUp", 33, ""),
    ("PageDown", "PageDown", 34, ""),
    ("ArrowLeft", "ArrowLeft", 37, ""),
    ("ArrowUp", "ArrowUp", 38, ""),
    ("ArrowRight", "ArrowRight", 39, ""),
    ("ArrowDown", "ArrowDown", 40, ""),
    ("ContextMenu", "ContextMenu", 93, ""),
];

/// Chord letters and the editing command each is on a Mac (where
/// Command, not Control, makes them): with either held, Chrome runs the
/// command, as the person's own keyboard would.
const COMMANDS: [(&str, &str); 5] = [("a", "selectAll"), ("c", "copy"), ("x", "cut"), ("v", "paste"), ("z", "undo")];

/// A key pressed and let go, with `mods` held: its keyDown (with the text
/// it types when no chord) and keyUp; nothing for a key it doesn't know.
fn key_events(key: &str, mods: &[Modifier]) -> Vec<Value> {
    let modifiers: u32 = mods
        .iter()
        .map(|modifier| match modifier {
            Modifier::Alt => 1,
            Modifier::Ctrl => 2,
            Modifier::Meta => 4,
            Modifier::Shift => 8,
        })
        .fold(0, |all, one| all | one);
    let chord = modifiers & 7 != 0;
    let (key, code, vk, text) = if let Some(&(key, code, vk, text)) = NAMED.iter().find(|(name, ..)| *name == key) {
        (key.to_owned(), code.to_owned(), vk, text.to_owned())
    } else if let Some(number) = key.strip_prefix('F').and_then(|number| number.parse::<u32>().ok()).filter(|number| (1..=24).contains(number)) {
        (key.to_owned(), key.to_owned(), 111 + number, String::new())
    } else if let Some(found) = crate::errands::keys::key(key) {
        (found.key.to_owned(), found.code, found.vk, found.key.to_owned())
    } else {
        return Vec::new();
    };
    let mut down = json!({"type": "keyDown", "key": key, "code": code, "windowsVirtualKeyCode": vk, "modifiers": modifiers});
    if chord || text.is_empty() {
        down["type"] = json!("rawKeyDown");
    } else {
        down["text"] = json!(text);
        down["unmodifiedText"] = json!(text);
    }
    if modifiers & (2 | 4) != 0
        && let Some((_, command)) = COMMANDS.iter().find(|(letter, _)| key.eq_ignore_ascii_case(letter))
    {
        let command = if *command == "undo" && modifiers & 8 != 0 { "redo" } else { command };
        down["commands"] = json!([command]);
    }
    let up = json!({"type": "keyUp", "key": key, "code": code, "windowsVirtualKeyCode": vk, "modifiers": modifiers});
    vec![down, up]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_type_their_text_and_chords_run_the_macs_editing_commands() {
        let enter = key_events("Enter", &[]);
        assert_eq!((enter[0]["type"].as_str(), enter[0]["text"].as_str(), enter[0]["windowsVirtualKeyCode"].as_u64()), (Some("keyDown"), Some("\r"), Some(13)));
        let backspace = key_events("Backspace", &[]);
        assert_eq!((backspace[0]["type"].as_str(), backspace[0]["text"].as_str()), (Some("rawKeyDown"), None));
        let capital = key_events("A", &[Modifier::Shift]);
        assert_eq!((capital[0]["text"].as_str(), capital[0]["code"].as_str(), capital[0]["modifiers"].as_u64()), (Some("A"), Some("KeyA"), Some(8)));
        for held in [Modifier::Meta, Modifier::Ctrl] {
            let copy = key_events("c", &[held]);
            assert_eq!((copy[0]["type"].as_str(), copy[0]["text"].as_str(), copy[0]["commands"][0].as_str()), (Some("rawKeyDown"), None, Some("copy")));
        }
        assert_eq!(key_events("z", &[Modifier::Meta, Modifier::Shift])[0]["commands"][0], "redo");
        assert_eq!(key_events("F5", &[])[0]["windowsVirtualKeyCode"], 116);
        assert!(key_events("Unidentified", &[]).is_empty());
        assert!(key_events("é", &[]).is_empty());
    }

    /// A drag holds its button through the moves, and lets go of it.
    #[test]
    fn a_drag_moves_with_its_button_held() {
        let mut state = State::fresh(None, None, (800, 600), false);
        state.calls(InputEvent::Down { button: Button::Left, x: 1, y: 1 });
        let moved = state.calls(InputEvent::Move { x: 5, y: 5 });
        assert_eq!((moved[0].1["button"].as_str(), moved[0].1["buttons"].as_u64()), (Some("left"), Some(1)));
        state.calls(InputEvent::Up { button: Button::Left, x: 5, y: 5 });
        let moved = state.calls(InputEvent::Move { x: 6, y: 6 });
        assert_eq!((moved[0].1["button"].as_str(), moved[0].1["buttons"].as_u64()), (Some("none"), Some(0)));
    }
}
