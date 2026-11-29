//! The browser on the Mac itself: Chrome as the person's own hidden browser
//! user, on the Mac's own graphics, run by Claktory Browser.app's daemon
//! (`crate::browser_runner::daemon`). The person sets it up once: Claktory
//! registers the app's daemon (`claktory-browser register`, as them), macOS
//! asks them to allow it in System Settings, and the daemon then makes the
//! browser user, its network rules, Chrome's policy and Google's Chrome,
//! and tests that it's kept from the person's things. Until it's Ready,
//! agents' browsers run as before, in the browser's VM (`mac`).
//!
//! Its state is the backend's, shown in the Workspace: read from
//! ServiceManagement and the daemon by a loop of its own (every 2 seconds
//! while it waits for the person's approval, every minute otherwise), never
//! under the Factory's lock. What must outlive a restart (that it was set
//! up once, the offer dismissed, the last Remove's result) is kept in
//! `<home>/browser-native.json`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::Io;
use crate::browser_runner::daemon::register::{Answer, Registration};
use crate::browser_runner::daemon::chrome::Standing;
use crate::browser_runner::daemon::{self, Failure, Said, Step, Verb};
use crate::browser_runner::wire::{self, Channel, Way};
use crate::factory::Factory;
use crate::transcript::now_ms;
use factory_protocol::v1;

/// Claktory Browser, beside factoryd.
const APP: &str = super::MAC_BROWSER_APP;
const KEPT: &str = "browser-native.json";
/// How often its state is read while the person is asked to allow it, and
/// otherwise.
const WAITING_EVERY: Duration = Duration::from_secs(2);
const EVERY: Duration = Duration::from_secs(60);
/// How long the daemon may say nothing in the middle of an answer (setup
/// says each step, and each part of Chrome's download).
const SILENT_MOST: Duration = Duration::from_secs(120);
/// How often Google's releases are looked at, for "Chrome is current".
const RELEASES_EVERY: Duration = Duration::from_secs(6 * 3600);
/// How often an update of Chrome is tried again once one failed.
const UPDATE_EVERY: Duration = Duration::from_secs(3600);

/// Where it stands, for the Workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Phase {
    #[default]
    NotSetUp,
    WaitingForApproval,
    SettingUp,
    Ready,
    Failed,
    /// Allowed once, then turned off in System Settings.
    TurnedOff,
    Removing,
}

/// What the Workspace shows of it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Shown {
    pub phase: Phase,
    pub step: Option<Step>,
    pub bytes: u64,
    pub total: u64,
    pub problem: Option<Failure>,
    /// What the daemon or ServiceManagement said, for Tell Rivet.
    pub detail: String,
    pub graphics: String,
    pub chrome_version: String,
    pub chrome_current: bool,
    pub tested_ms: i64,
    pub since_ms: i64,
    pub offer: bool,
    pub offer_agent: String,
    pub removed: Option<Removed>,
}

/// The last Remove's result, until the next Set up.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Removed {
    pub removed_ms: i64,
    pub left: Vec<String>,
    pub left_reason: String,
}

/// What's kept across restarts.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// When its setup last finished, once it has.
    set_up_ms: Option<i64>,
    offer_dismissed: bool,
    removed: Option<Removed>,
}

/// The Mac's browser, in the browser host.
#[derive(Default)]
pub(crate) struct Native {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    shown: Shown,
    /// Setup, a test or Remove under way: the loop leaves `shown` to it.
    working: Option<CancellationToken>,
    /// Setup was asked for and waits for the person's approval.
    approving: bool,
    /// Google's releases, and when they were read.
    releases: Option<(std::time::Instant, Vec<daemon::chrome::Release>)>,
    /// The loop runs.
    watching: bool,
    /// Its Chrome against Google's releases, when known.
    standing: Option<Standing>,
    /// When Claktory Browser last took an update of Chrome.
    updated: Option<std::time::Instant>,
}

impl Native {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The Workspace's view: None where there's no Claktory Browser (not a
    /// Mac, or a build without it).
    pub(crate) fn view(&self, home: &Path) -> Option<Shown> {
        program(home).is_file().then(|| self.inner().shown.clone())
    }

    /// Whether agents' browsers run on it now.
    pub(crate) fn ready(&self) -> bool {
        let inner = self.inner();
        inner.shown.phase == Phase::Ready && inner.standing != Some(Standing::TooOld)
    }

    /// An agent starts a browser while it isn't set up: the one-time offer,
    /// unless the person said Not now.
    pub(crate) fn offer(&self, factory: &Arc<Factory>, agent: &str) {
        let home = factory.home().root();
        if !program(home).is_file() || read_kept(home).offer_dismissed {
            return;
        }
        let changed = {
            let mut inner = self.inner();
            let wanted = matches!(inner.shown.phase, Phase::NotSetUp) && !inner.shown.offer;
            if wanted {
                inner.shown.offer = true;
                inner.shown.offer_agent = agent.to_owned();
            }
            wanted
        };
        if changed {
            broadcast(factory);
        }
    }

    /// Starts its loop, once.
    pub(crate) fn watch(self: &Arc<Self>, factory: &Arc<Factory>) {
        if !program(factory.home().root()).is_file() {
            return;
        }
        {
            let mut inner = self.inner();
            if inner.watching {
                return;
            }
            inner.watching = true;
        }
        let native = Arc::downgrade(self);
        let factory = Arc::downgrade(factory);
        tokio::spawn(watching(native, factory));
    }

    /// Set up…, Turn on again…, Try again: registers Claktory Browser, then
    /// sets it up once the person allows it. Returns once the Workspace
    /// shows where it stands.
    pub(crate) async fn set_up(self: &Arc<Self>, factory: &Arc<Factory>) -> Result<(), String> {
        let home = factory.home().root().to_path_buf();
        if !program(&home).is_file() {
            return Err("This version of Claktory doesn't have Claktory Browser.".to_owned());
        }
        if self.inner().working.is_some() {
            return Err("Claktory's browser is already being set up or removed.".to_owned());
        }
        update_kept(&home, |kept| {
            kept.offer_dismissed = true;
            kept.removed = None;
        });
        let answer = ask_app(&home, "register").await;
        match answer.status {
            Some(Registration::Enabled) => {
                self.inner().approving = false;
                self.start_setup(factory);
                Ok(())
            }
            Some(Registration::RequiresApproval) => {
                self.set(factory, |inner| {
                    inner.approving = true;
                    inner.shown.offer = false;
                    inner.shown.removed = None;
                    enter(&mut inner.shown, Phase::WaitingForApproval);
                });
                Ok(())
            }
            _ => Err(answer.error.unwrap_or_else(|| "macOS didn't add Claktory Browser.".to_owned())),
        }
    }

    /// The guide's or the progress's Cancel: what was made goes.
    pub(crate) async fn cancel(self: &Arc<Self>, factory: &Arc<Factory>) -> Result<(), String> {
        let working = {
            let mut inner = self.inner();
            inner.approving = false;
            inner.working.take()
        };
        if let Some(working) = working {
            working.cancel();
        }
        self.remove(factory).await
    }

    /// Remove…: the daemon deletes this person's browser user, rules,
    /// policy (and Chrome with the last one), and is unregistered.
    pub(crate) async fn remove(self: &Arc<Self>, factory: &Arc<Factory>) -> Result<(), String> {
        let home = factory.home().root().to_path_buf();
        let working = CancellationToken::new();
        self.set(factory, |inner| {
            inner.approving = false;
            inner.working = Some(working.clone());
            enter(&mut inner.shown, Phase::Removing);
        });
        let native = self.clone();
        let factory = factory.clone();
        tokio::spawn(async move {
            let registration = ask_app(&home, "status").await.status;
            let mut removed = Removed { removed_ms: now_ms(), ..Default::default() };
            let mut last = true;
            if registration == Some(Registration::Enabled) {
                match ask(Verb::Remove, |_| {}).await {
                    Ok(Said::Removed { left, why, last: was_last }) => {
                        removed.left = left;
                        removed.left_reason = why;
                        last = was_last;
                    }
                    Ok(other) => left_everything(&mut removed, &format!("{other:?}")),
                    Err(why) => left_everything(&mut removed, &why),
                }
            } else if read_kept(&home).set_up_ms.is_some() {
                left_everything(&mut removed, "Claktory Browser is turned off in System Settings, so it couldn't delete what it made");
            }
            if last {
                let answer = ask_app(&home, "unregister").await;
                if let Some(error) = answer.error.filter(|_| answer.status != Some(Registration::NotRegistered)) {
                    removed.left.push("background_item".to_owned());
                    removed.left_reason = join(&removed.left_reason, &error);
                }
            }
            update_kept(&home, |kept| {
                kept.set_up_ms = None;
                kept.removed = Some(removed.clone());
            });
            native.set(&factory, |inner| {
                inner.working = None;
                enter(&mut inner.shown, Phase::NotSetUp);
                inner.shown.removed = Some(removed);
            });
        });
        Ok(())
    }

    /// Test again: the safety test, now.
    pub(crate) async fn test_again(self: &Arc<Self>, factory: &Arc<Factory>) -> Result<(), String> {
        if self.inner().working.is_some() {
            return Err("Claktory's browser is being set up or removed.".to_owned());
        }
        let working = CancellationToken::new();
        self.inner().working = Some(working);
        let tested = ask(Verb::Check, |_| {}).await;
        self.set(factory, |inner| {
            inner.working = None;
            settle_check(&mut inner.shown, tested);
        });
        Ok(())
    }

    /// A runner on it refused to start (its safety test before each start,
    /// say): the safety test runs again, so the section says why.
    pub(crate) fn start_refused(self: &Arc<Self>, factory: &Arc<Factory>) {
        if !self.ready() {
            return;
        }
        let native = self.clone();
        let factory = factory.clone();
        tokio::spawn(async move {
            let _ = native.test_again(&factory).await;
        });
    }

    /// The offer's Not now, for good.
    pub(crate) fn dismiss_offer(&self, factory: &Arc<Factory>) {
        update_kept(factory.home().root(), |kept| kept.offer_dismissed = true);
        self.set(factory, |inner| {
            inner.shown.offer = false;
            inner.shown.offer_agent.clear();
        });
    }

    /// The daemon's setup, step by step, then its safety test.
    fn start_setup(self: &Arc<Self>, factory: &Arc<Factory>) {
        let working = CancellationToken::new();
        self.set(factory, |inner| {
            inner.working = Some(working.clone());
            inner.shown.offer = false;
            inner.shown.removed = None;
            enter(&mut inner.shown, Phase::SettingUp);
            inner.shown.step = Some(Step::UserAndRules);
        });
        let native = self.clone();
        let factory = factory.clone();
        tokio::spawn(async move {
            let progress = {
                let native = Arc::downgrade(&native);
                let factory = Arc::downgrade(&factory);
                move |said: Said| {
                    let (Some(native), Some(factory)) = (native.upgrade(), factory.upgrade()) else { return };
                    if let Said::Step { step, bytes, total } = said {
                        native.set(&factory, |inner| {
                            inner.shown.step = Some(step);
                            inner.shown.bytes = bytes;
                            inner.shown.total = total;
                        });
                    }
                }
            };
            let said = tokio::select! {
                () = working.cancelled() => return,
                said = ask(Verb::Setup, progress) => said,
            };
            let home = factory.home().root().to_path_buf();
            if matches!(said, Ok(Said::Done { .. })) {
                update_kept(&home, |kept| kept.set_up_ms = Some(now_ms()));
            }
            native.set(&factory, |inner| {
                inner.working = None;
                inner.shown.step = None;
                settle_check(&mut inner.shown, said);
            });
            native.refresh(&factory).await;
        });
    }

    /// Changes what's shown, and sends the Workspace when it changed.
    fn set(&self, factory: &Arc<Factory>, change: impl FnOnce(&mut Inner)) {
        let changed = {
            let mut inner = self.inner();
            let before = inner.shown.clone();
            change(&mut inner);
            inner.shown != before
        };
        if changed {
            broadcast(factory);
        }
    }

    /// Reads where it stands from ServiceManagement and the daemon, unless
    /// setup, a test or Remove is under way.
    async fn refresh(self: &Arc<Self>, factory: &Arc<Factory>) {
        let home = factory.home().root().to_path_buf();
        if self.inner().working.is_some() {
            return;
        }
        let registration = ask_app(&home, "status").await.status;
        let kept = read_kept(&home);
        let approving = self.inner().approving;
        let phase = match registration {
            Some(Registration::RequiresApproval) if kept.set_up_ms.is_some() && !approving => Phase::TurnedOff,
            Some(Registration::RequiresApproval) => Phase::WaitingForApproval,
            Some(Registration::Enabled) if approving || kept.set_up_ms.is_none() => {
                if approving {
                    self.inner().approving = false;
                    self.start_setup(factory);
                    return;
                }
                Phase::NotSetUp
            }
            Some(Registration::Enabled) => Phase::Ready,
            _ => Phase::NotSetUp,
        };
        let status = if phase == Phase::Ready { ask(Verb::Status, |_| {}).await.ok() } else { None };
        let chrome = match &status {
            Some(Said::Status { chrome, .. }) => chrome.clone().unwrap_or_default(),
            _ => String::new(),
        };
        let standing = self.standing(&chrome).await;
        self.inner().standing = standing;
        let due = self.inner().updated.is_none_or(|at| at.elapsed() >= UPDATE_EVERY);
        if phase == Phase::Ready && due && matches!(standing, Some(Standing::Behind | Standing::TooOld)) {
            // Claktory Browser refuses while a runner runs on it: the next
            // look tries again.
            let updated = ask(Verb::UpdateChrome, |_| {}).await;
            let mut inner = self.inner();
            match updated {
                Ok(Said::Done { .. }) => inner.releases = None,
                Ok(Said::Failed { problem: Failure::Busy, .. }) => {}
                _ => inner.updated = Some(std::time::Instant::now()),
            }
        }
        let graphics = graphics();
        self.set(factory, |inner| {
            if inner.working.is_some() {
                return;
            }
            let shown = &mut inner.shown;
            let phase = match (phase, &status) {
                (Phase::Ready, Some(Said::Status { set_up: false, .. })) => Phase::Failed,
                // A failed test stays failed until it passes again.
                (Phase::Ready, _) if shown.phase == Phase::Failed => Phase::Failed,
                (phase, _) => phase,
            };
            if phase == Phase::Failed && shown.phase != Phase::Failed {
                shown.problem = Some(Failure::NotSetUp);
                shown.detail = "Claktory Browser is on, but what it set up isn't there any more".to_owned();
            }
            if shown.phase != phase {
                enter(shown, phase);
            }
            if phase != Phase::NotSetUp {
                shown.offer = false;
            }
            shown.chrome_version = chrome;
            shown.chrome_current = standing == Some(Standing::Current);
            shown.graphics = graphics.to_owned();
            if shown.removed.is_none() {
                shown.removed = kept.removed.clone();
            }
        });
    }

    /// Where `chrome` stands against Google's stable releases, read at most
    /// every few hours; None when not known.
    async fn standing(&self, chrome: &str) -> Option<Standing> {
        let installed = daemon::chrome::version(chrome)?;
        let fresh = self.inner().releases.as_ref().is_some_and(|(at, _)| at.elapsed() < RELEASES_EVERY);
        if !fresh {
            let client = reqwest::Client::builder().timeout(Duration::from_secs(20)).build().unwrap_or_default();
            if let Ok(releases) = daemon::chrome::releases(&client).await {
                self.inner().releases = Some((std::time::Instant::now(), releases));
            }
        }
        let inner = self.inner();
        let (_, releases) = inner.releases.as_ref()?;
        Some(daemon::chrome::standing(installed, releases, now_ms() / 1000))
    }
}

/// The Workspace's MacBrowser for `shown`.
pub(crate) fn proto(shown: &Shown) -> v1::MacBrowser {
    use v1::{MacBrowserProblem as P, MacBrowserState as S, MacBrowserStep as T};
    let state = match shown.phase {
        Phase::NotSetUp => S::NotSetUp,
        Phase::WaitingForApproval => S::WaitingForApproval,
        Phase::SettingUp => S::SettingUp,
        Phase::Ready => S::Ready,
        Phase::Failed => S::Failed,
        Phase::TurnedOff => S::TurnedOff,
        Phase::Removing => S::Removing,
    };
    let step = match shown.step {
        None => T::Unspecified,
        Some(Step::UserAndRules) => T::UserAndRules,
        Some(Step::Chrome) => T::Chrome,
        Some(Step::SafetyTest) => T::SafetyTest,
    };
    let problem = match shown.problem {
        None => P::Unspecified,
        Some(Failure::Network) => P::Network,
        Some(Failure::Clipboard) => P::Clipboard,
        Some(Failure::Screen) => P::Screen,
        Some(Failure::Policy) => P::Policy,
        Some(Failure::Files) => P::Files,
        Some(Failure::Download) => P::Download,
        Some(Failure::Signature) => P::Signature,
        Some(Failure::Disk) => P::Disk,
        Some(Failure::Managed) => P::Managed,
        Some(Failure::NotSetUp | Failure::Busy | Failure::Other) => P::Other,
    };
    v1::MacBrowser {
        state: state.into(),
        step: step.into(),
        chrome_bytes: shown.bytes,
        chrome_total: shown.total,
        seconds_left: 0,
        problem: problem.into(),
        detail: shown.detail.clone(),
        graphics: shown.graphics.clone(),
        chrome_version: shown.chrome_version.clone(),
        chrome_current: shown.chrome_current,
        tested_ms: shown.tested_ms,
        mac_name: crate::remote::machine_name().to_owned(),
        offer: shown.offer,
        offer_agent_id: shown.offer_agent.clone(),
        removed: shown.removed.as_ref().map(|removed| v1::MacBrowserRemoved {
            removed_ms: removed.removed_ms,
            left: removed.left.clone(),
            left_reason: removed.left_reason.clone(),
        }),
        since_ms: shown.since_ms,
    }
}

/// Its loop: reads where it stands, often while the person is asked to
/// allow it, until Claktory ends.
async fn watching(native: Weak<Native>, factory: Weak<Factory>) {
    loop {
        let (Some(native), Some(factory)) = (native.upgrade(), factory.upgrade()) else { return };
        native.refresh(&factory).await;
        let every = if native.inner().shown.phase == Phase::WaitingForApproval { WAITING_EVERY } else { EVERY };
        drop((native, factory));
        tokio::time::sleep(every).await;
    }
}

/// Moves to `phase`, from now; what belonged to the one before goes.
fn enter(shown: &mut Shown, phase: Phase) {
    shown.phase = phase;
    shown.since_ms = now_ms();
    shown.step = None;
    shown.bytes = 0;
    shown.total = 0;
    if phase != Phase::Failed {
        shown.problem = None;
        shown.detail.clear();
    }
}

/// Ready after a passed test (setup's or Test again's), Failed otherwise.
fn settle_check(shown: &mut Shown, said: Result<Said, String>) {
    match said {
        Ok(Said::Done { chrome }) => {
            enter(shown, Phase::Ready);
            shown.tested_ms = now_ms();
            if let Some(chrome) = chrome {
                shown.chrome_version = chrome;
            }
        }
        Ok(Said::Failed { problem, why }) => {
            enter(shown, Phase::Failed);
            shown.problem = Some(problem);
            shown.detail = why;
        }
        Ok(other) => {
            enter(shown, Phase::Failed);
            shown.problem = Some(Failure::Other);
            shown.detail = format!("Claktory Browser answered {other:?}");
        }
        Err(why) => {
            enter(shown, Phase::Failed);
            shown.problem = Some(Failure::Other);
            shown.detail = why;
        }
    }
}

fn left_everything(removed: &mut Removed, why: &str) {
    removed.left = ["hidden_user", "network_rules", "policy", "chrome"].map(str::to_owned).to_vec();
    removed.left_reason = why.to_owned();
}

fn join(before: &str, more: &str) -> String {
    if before.is_empty() { more.to_owned() } else { format!("{before}; {more}") }
}

fn broadcast(factory: &Arc<Factory>) {
    factory.broadcast_workspace(&factory.lock());
}

/// Claktory Browser's program, beside this Claktory's factoryd.
fn program(home: &Path) -> PathBuf {
    home.join("bin").join(APP).join("Contents/MacOS/claktory-browser")
}

/// Runs Claktory Browser's own program as the person: `register`,
/// `unregister` or `status`, its one JSON line read back.
async fn ask_app(home: &Path, verb: &str) -> Answer {
    let said = tokio::process::Command::new(program(home))
        .arg(verb)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(Duration::from_secs(30), said).await {
        Ok(Ok(said)) => serde_json::from_slice::<Answer>(said.stdout.trim_ascii())
            .unwrap_or_else(|_| Answer { status: None, error: Some("Claktory Browser said nothing that reads".to_owned()) }),
        Ok(Err(error)) => Answer { status: None, error: Some(format!("couldn't run Claktory Browser: {error}")) },
        Err(_) => Answer { status: None, error: Some("Claktory Browser didn't answer".to_owned()) },
    }
}

/// One request to the daemon: each step it says to `each`, then its last
/// word.
async fn ask(verb: Verb, mut each: impl FnMut(Said)) -> Result<Said, String> {
    let mut stream = connect(verb).await?;
    let mut lines = BufReader::new(&mut stream);
    loop {
        let mut line = String::new();
        match tokio::time::timeout(SILENT_MOST, (&mut lines).take(64 * 1024).read_line(&mut line)).await {
            Ok(Ok(0)) => return Err("Claktory Browser ended without answering".to_owned()),
            Ok(Ok(_)) => {}
            Ok(Err(error)) => return Err(format!("couldn't read Claktory Browser's answer: {error}")),
            Err(_) => return Err("Claktory Browser stopped answering".to_owned()),
        }
        let said: Said = serde_json::from_str(line.trim()).map_err(|_| "Claktory Browser answered something that doesn't read".to_owned())?;
        match said {
            Said::Step { .. } => each(said),
            said => return Ok(said),
        }
    }
}

/// A connection to the daemon, `verb` asked.
async fn connect(verb: Verb) -> Result<UnixStream, String> {
    let mut stream = UnixStream::connect(daemon::SOCKET).await.map_err(|error| format!("couldn't reach Claktory Browser: {error}"))?;
    let mut line = serde_json::to_string(&serde_json::json!({ "verb": verb })).unwrap_or_default();
    line.push('\n');
    stream.write_all(line.as_bytes()).await.map_err(|error| format!("couldn't ask Claktory Browser: {error}"))?;
    Ok(stream)
}

/// Starts an agent's runner through the daemon: C1 over the daemon's
/// connection once it says Running. Its first line is read a byte at a
/// time, so nothing of the runner's is read with it; a refusal ends the
/// runner's output at once, with the daemon's words in the log.
pub(crate) fn spawn() -> Io {
    let (to, mut to_runner) = mpsc::channel::<(Channel, Vec<u8>)>(64);
    let (from_runner, from) = mpsc::channel::<(Channel, Vec<u8>)>(64);
    let quit = CancellationToken::new();
    let quitting = quit.clone();
    tokio::spawn(async move {
        let stream = match running().await {
            Ok(stream) => stream,
            Err(why) => {
                tracing::warn!(%why, "Claktory Browser didn't start the browser");
                return;
            }
        };
        let (reading, mut writing) = stream.into_split();
        tokio::spawn(super::linux::frames_out(reading, from_runner));
        loop {
            let next = tokio::select! {
                biased;
                () = quitting.cancelled() => None,
                next = to_runner.recv() => next,
            };
            let Some((channel, payload)) = next else { break };
            let Ok(header) = wire::header(channel, payload.len(), Way::In) else { continue };
            if writing.write_all(&header).await.is_err() || writing.write_all(&payload).await.is_err() || writing.flush().await.is_err() {
                break;
            }
        }
        // Its input ends: the runner closes Chrome and ends.
        let _ = writing.shutdown().await;
    });
    Io { to, from, quit }
}

/// A connection to the daemon that runs a runner now.
async fn running() -> Result<UnixStream, String> {
    let mut stream = connect(Verb::Run).await?;
    let mut line = Vec::new();
    loop {
        let byte = tokio::time::timeout(SILENT_MOST, stream.read_u8())
            .await
            .map_err(|_| "it didn't answer".to_owned())?
            .map_err(|error| error.to_string())?;
        if byte == b'\n' {
            break;
        }
        if line.len() >= 4096 {
            return Err("its answer doesn't read".to_owned());
        }
        line.push(byte);
    }
    match serde_json::from_slice::<Said>(&line) {
        Ok(Said::Running) => Ok(stream),
        Ok(Said::Failed { why, .. }) => Err(why),
        _ => Err("its answer doesn't read".to_owned()),
    }
}

/// What sites see of the Mac's graphics ("Apple M2 Ultra"), read once.
fn graphics() -> &'static str {
    static GRAPHICS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    GRAPHICS.get_or_init(|| {
        let said = std::process::Command::new("/usr/sbin/system_profiler")
            .args(["SPDisplaysDataType", "-json"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output();
        said.ok().and_then(|said| serde_json::from_slice::<serde_json::Value>(&said.stdout).ok()).map(|said| model_of(&said)).unwrap_or_default()
    })
}

fn model_of(said: &serde_json::Value) -> String {
    said["SPDisplaysDataType"].as_array().into_iter().flatten().find_map(|each| each["sppci_model"].as_str()).unwrap_or_default().to_owned()
}

fn read_kept(home: &Path) -> Kept {
    std::fs::read(home.join(KEPT)).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

fn update_kept(home: &Path, change: impl FnOnce(&mut Kept)) {
    let mut kept = read_kept(home);
    change(&mut kept);
    let Ok(bytes) = serde_json::to_vec_pretty(&kept) else { return };
    let staged = home.join(format!("{KEPT}.new"));
    if std::fs::write(&staged, bytes).is_ok() {
        let _ = std::fs::rename(&staged, home.join(KEPT));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A passed test is Ready, tested now; a failed one says which problem,
    /// with the daemon's words kept for Tell Rivet.
    #[test]
    fn a_test_settles_ready_or_failed_with_its_problem() {
        let mut shown = Shown { phase: Phase::SettingUp, step: Some(Step::SafetyTest), ..Default::default() };
        settle_check(&mut shown, Ok(Said::Failed { problem: Failure::Clipboard, why: "pasteboard reachable".to_owned() }));
        assert_eq!((shown.phase, shown.problem, shown.step), (Phase::Failed, Some(Failure::Clipboard), None));
        assert_eq!(shown.detail, "pasteboard reachable");
        settle_check(&mut shown, Ok(Said::Done { chrome: Some("143.0.7499.40".to_owned()) }));
        assert_eq!((shown.phase, shown.problem, shown.detail.as_str()), (Phase::Ready, None, ""));
        assert!(shown.tested_ms > 0 && shown.since_ms > 0);
        assert_eq!(shown.chrome_version, "143.0.7499.40");
        settle_check(&mut shown, Err("Claktory Browser stopped answering".to_owned()));
        assert_eq!((shown.phase, shown.problem), (Phase::Failed, Some(Failure::Other)));
    }

    /// What's kept reads an older or partial file, and a missing one, as
    /// nothing kept.
    #[test]
    fn whats_kept_survives_a_restart_and_reads_partial_files() {
        let home = std::env::temp_dir().join(format!("mac-native-kept-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        assert!(read_kept(&home).set_up_ms.is_none());
        std::fs::write(home.join(KEPT), br#"{"offer_dismissed":true}"#).unwrap();
        assert!(read_kept(&home).offer_dismissed);
        update_kept(&home, |kept| kept.set_up_ms = Some(5));
        let kept = read_kept(&home);
        assert_eq!((kept.set_up_ms, kept.offer_dismissed), (Some(5), true));
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn the_graphics_are_the_first_display_adapters_model() {
        let said = serde_json::json!({"SPDisplaysDataType": [{"_name": "kHW_AppleM2UltraItem", "sppci_model": "Apple M2 Ultra"}]});
        assert_eq!(model_of(&said), "Apple M2 Ultra");
        assert_eq!(model_of(&serde_json::json!({})), "");
    }
}
