//! Command cards from an agent on another computer: what the person
//! approves runs there, as them, through its worker, never here.
//!
//! Home sends the card's command, folder and time (`CardCall`), keeps its
//! side of the stream open while it runs, and follows what comes back: the
//! end of what it printed and what it waits for, every second, then how it
//! ended. The worker runs it as a card runs here (`command_cards::run_shell`:
//! the person's login shell, a session of its own, no terminal, stdin
//! empty, a clean environment, stopped with everything it started at its
//! time), and stops it at once if home's side goes (home stopped, or the
//! link dropped), so nothing a card started outlives home's knowing of it.
//!
//! What comes back is the worker's word: home caps it, hides secrets in it
//! as in a card run here, and trusts no number in it beyond showing it.
//! A computer that's offline, or runs a newer version, runs nothing: the
//! card fails at once, saying so, rather than waiting.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use iroh::endpoint::{RecvStream, SendStream};
use serde::{Deserialize, Serialize};

use super::{Offline, wire};
use crate::command_cards::{Command, Outcome, Run, State};
use crate::factory::Factory;

/// What of a run's output home keeps: as a card run here.
const KEPT: usize = 256 * 1024;
/// The most one frame from the worker may be.
const FRAME_MOST: usize = 1024 * 1024;
/// How long past a card's time home waits for its end before giving up on
/// it: the worker stops it at its time, then takes a few seconds more.
const SLACK: Duration = Duration::from_secs(30);

/// A command card to run on the worker's computer.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct CardCall {
    pub(crate) command: String,
    pub(crate) cwd: PathBuf,
    pub(crate) timeout_seconds: u32,
}

/// What the worker says of a card's run, frame by frame.
#[derive(Clone, Debug, Serialize, Deserialize)]
enum Frame {
    /// Every second while it runs: what it printed since the last frame
    /// (base64, at most `KEPT` bytes of it), how many bytes it printed in
    /// all, and the program asking who the person is, if one is.
    Running { printed: String, total: u64, asking: String },
    /// It ended: its exit code, or that its time was up, or why it didn't
    /// start or was lost.
    Ended { exit_code: Option<i32>, timed_out: bool, error: String },
}

/// Home: runs card `ask`'s command on `computer`, following it on the card.
pub(crate) async fn execute(factory: &Arc<Factory>, agent: &str, ask: i64, command: &Command, computer: &str, run: Run) -> Run {
    let failed = |mut run: Run, why: String| {
        run.state = State::FailedToStart;
        run.error = why;
        run
    };
    let name = factory.computers.computer(factory, computer).map_or_else(|| command.machine.clone(), |there| there.name);
    let connection = match factory.computers.link(factory, computer) {
        Ok(connection) => connection,
        Err(Offline::Away) => return failed(run, format!("{name} is offline, so it didn't run.")),
        Err(Offline::OtherVersion) => return failed(run, format!("{name} runs a newer version of Claktory than this one, so it didn't run. Update Claktory, then try again.")),
        Err(Offline::Removed) => return failed(run, format!("{name} was removed from Claktory, so it didn't run.")),
    };
    let call = CardCall { command: command.command.clone(), cwd: PathBuf::from(&command.cwd), timeout_seconds: command.timeout_seconds };
    let (mut send, mut receive) = match connection.open_bi().await {
        Ok(stream) => stream,
        Err(_) => return failed(run, format!("{name} is offline, so it didn't run.")),
    };
    if wire::write(&mut send, &wire::Request::Card(Box::new(call))).await.is_err() {
        return failed(run, format!("{name} is offline, so it didn't run."));
    }
    let started = tokio::time::Instant::now();
    let give_up = started + Duration::from_secs(u64::from(command.timeout_seconds)) + SLACK;
    let mut kept: Vec<u8> = Vec::new();
    let mut total = 0_usize;
    let outcome = loop {
        let frame = tokio::time::timeout_at(give_up, wire::next::<Frame>(&mut receive, FRAME_MOST)).await;
        match frame {
            Ok(Ok(Some(Frame::Running { printed, total: said, asking }))) => {
                let printed = B64.decode(printed.as_bytes()).unwrap_or_default();
                let printed = &printed[printed.len().saturating_sub(KEPT)..];
                kept.extend_from_slice(printed);
                if kept.len() > KEPT {
                    kept.drain(..kept.len() - KEPT);
                }
                total = usize::try_from(said).unwrap_or(usize::MAX).max(total.saturating_add(printed.len()));
                let asking = super::reported(&asking);
                let waiting = if asking.is_empty() { String::new() } else { crate::command_cards::waiting_for(&name, &asking) };
                crate::command_cards::following(factory, agent, ask, &kept, total, started.elapsed(), waiting);
            }
            Ok(Ok(Some(Frame::Ended { exit_code, timed_out, error }))) => {
                let error = super::reported(&error);
                break match (exit_code, timed_out) {
                    (_, true) => Outcome::TimedOut,
                    (Some(code), false) => Outcome::Exited(code),
                    (None, false) if kept.is_empty() && total == 0 => return failed(run, format!("It didn't start on {name}: {error}")),
                    (None, false) => Outcome::Lost(format!("Claktory lost track of it on {name}: {error}")),
                };
            }
            Ok(_) => break Outcome::Lost(format!("The command stopped when {name} went offline. It may have done part of its work.")),
            Err(_) => break Outcome::Lost(format!("{name} didn't say how the command ended, so Claktory stopped waiting.")),
        }
    };
    // Home's side ends: the worker's run, if any is left, stops with it.
    let _ = send.finish();
    let (state, interrupted) = match &outcome {
        Outcome::Lost(_) => (State::Interrupted, true),
        _ => (State::Exited, false),
    };
    let mut run = crate::command_cards::ended(factory, agent, run, &kept, total, started.elapsed(), outcome);
    if interrupted {
        run.state = state;
    }
    run
}

/// Worker: runs a card's command (`wire::Request::Card`), saying how it
/// goes; home's side going stops it.
pub(super) async fn serve(_dir: &Path, call: CardCall, mut send: SendStream, mut receive: RecvStream) {
    let (frames, mut sending) = tokio::sync::mpsc::unbounded_channel::<Frame>();
    let writer = tokio::spawn(async move {
        while let Some(frame) = sending.recv().await {
            if wire::write(&mut send, &frame).await.is_err() {
                return;
            }
        }
        let _ = send.finish();
    });
    let ended = run(&call, &frames, async move {
        // Home keeps its side open while it follows the run: its end, or
        // anything else, means it's gone.
        let mut byte = [0u8; 1];
        let _ = receive.read(&mut byte).await;
    })
    .await;
    let _ = frames.send(ended);
    drop(frames);
    let _ = writer.await;
}

#[cfg(unix)]
async fn run(call: &CardCall, frames: &tokio::sync::mpsc::UnboundedSender<Frame>, gone: impl std::future::Future<Output = ()>) -> Frame {
    let ended = |exit_code: Option<i32>, timed_out: bool, error: String| Frame::Ended { exit_code, timed_out, error };
    if !call.cwd.is_absolute() {
        return ended(None, false, format!("its folder, {}, isn't a full path.", call.cwd.display()));
    }
    // As for the agent's own tools: its folder there is made at its first use.
    let _ = std::fs::create_dir_all(&call.cwd);
    if !call.cwd.is_dir() {
        return ended(None, false, format!("its folder, {}, isn't there.", call.cwd.display()));
    }
    let timeout = Duration::from_secs(u64::from(call.timeout_seconds.clamp(1, crate::command_cards::MAX_TIMEOUT)));
    let shell = crate::command_cards::Shell {
        command: crate::command_cards::Line::Shell(&call.command),
        cwd: &call.cwd,
        environment: crate::command_cards::environment_here(),
        input: None,
        timeout,
    };
    let mut sent = 0_usize;
    let each = |pgid: i32, kept: &[u8], total: usize| {
        let new = total.saturating_sub(sent).min(kept.len());
        sent = total;
        let asking = crate::command_cards::asking_in(pgid).unwrap_or_default().to_owned();
        let printed = B64.encode(&kept[kept.len() - new..]);
        let _ = frames.send(Frame::Running { printed, total: total as u64, asking });
    };
    match crate::command_cards::run_shell(shell, |_| {}, each, gone).await {
        Ok(ran) => {
            // What it printed since the last second.
            let new = ran.total.saturating_sub(sent).min(ran.kept.len());
            let printed = B64.encode(&ran.kept[ran.kept.len() - new..]);
            let _ = frames.send(Frame::Running { printed, total: ran.total as u64, asking: String::new() });
            match ran.outcome {
                Outcome::Exited(code) => ended(Some(code), false, String::new()),
                Outcome::TimedOut => ended(None, true, String::new()),
                Outcome::Lost(why) => ended(None, false, why),
            }
        }
        Err(why) => ended(None, false, why),
    }
}

#[cfg(not(unix))]
async fn run(_call: &CardCall, _frames: &tokio::sync::mpsc::UnboundedSender<Frame>, _gone: impl std::future::Future<Output = ()>) -> Frame {
    Frame::Ended { exit_code: None, timed_out: false, error: "a card can't run a command on Windows yet.".to_owned() }
}
