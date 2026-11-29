//! Joining a computer over ssh (JoinComputerOverSsh, the person's alone):
//! home runs the computer's join line there with the person's own ssh, to
//! the target it was added with, so they needn't copy it over themselves.
//!
//! - Only the stored target and port, checked again here: nothing ssh
//!   could read as an option, and `--` before it.
//! - ssh never asks: BatchMode (the person's keys and agent, never a
//!   password), and only a host key it already knows
//!   (StrictHostKeyChecking=yes, over anything in their ssh config): in
//!   their known_hosts, or in Claktory's own, where a key they approved on
//!   an agent's request is kept (`super::hostkeys`). ssh writes neither.
//!   An unknown host is theirs to check once, by hand.
//! - The line, join code and all, goes only on ssh's stdin, from memory:
//!   never on its command line, in a log, or in what it said (the code is
//!   cut out of that before it's kept).
//! - One at a time per computer, in a session of its own with the cards'
//!   clean environment, stopped with everything it started after
//!   `TIME`; never once its code ran out or was used.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::now_ms;
use crate::factory::{Factory, RequestError};
use crate::locking::lock;

/// How long ssh may take to join it.
#[cfg(unix)]
const TIME: std::time::Duration = std::time::Duration::from_secs(5 * 60);
/// At most this much of what ssh said is kept and shown.
#[cfg(unix)]
const SAID_MOST: usize = 2 * 1024;
/// Runs this long, of characters a code is made of, are checked against
/// the code; any run sharing this many in a row with it goes.
#[cfg(unix)]
const CODE_PIECE: usize = 12;

/// The join lines waiting to be run over ssh, by computer, and how the
/// last run went.
#[derive(Default)]
pub(crate) struct Offers(Mutex<HashMap<String, Offer>>);

#[derive(Default)]
struct Offer {
    /// The line, and the join code in it: until `expires`, in memory only.
    line: zeroize::Zeroizing<String>,
    code: zeroize::Zeroizing<String>,
    expires: i64,
    joining: bool,
    error: String,
    /// AddComputer is making a new code for it now (`Making`).
    making: bool,
}

/// While AddComputer makes a computer's code: a join over ssh asked
/// meanwhile is told to wait, not that the code ran out.
pub(super) struct Making<'a> {
    factory: &'a Factory,
    computer: String,
}

/// AddComputer starts making `computer`'s code.
pub(super) fn making<'a>(factory: &'a Factory, computer: &str) -> Making<'a> {
    lock(&factory.computers.ssh.0).entry(computer.to_owned()).or_default().making = true;
    Making { factory, computer: computer.to_owned() }
}

impl Drop for Making<'_> {
    fn drop(&mut self) {
        let mut offers = lock(&self.factory.computers.ssh.0);
        let empty = offers.get_mut(&self.computer).is_some_and(|offer| {
            offer.making = false;
            offer.line.is_empty() && !offer.joining && offer.error.is_empty()
        });
        if empty {
            offers.remove(&self.computer);
        }
    }
}

/// AddComputer made `computer`'s join code `code`, in `line`, good until
/// `expires`: kept to run over ssh if the person asks.
pub(super) fn offer(factory: &Factory, computer: &str, line: &str, code: &str, expires: i64) {
    let mut offers = lock(&factory.computers.ssh.0);
    let offer = offers.entry(computer.to_owned()).or_default();
    offer.line = line.to_owned().into();
    offer.code = code.to_owned().into();
    offer.expires = expires;
}

/// RemoveComputer: what waited for it goes.
pub(super) fn forget(factory: &Factory, computer: &str) {
    lock(&factory.computers.ssh.0).remove(computer);
}

/// What the Workspace shows of it: joining now, and why the last failed.
pub(super) fn shown(factory: &Factory, computer: &str) -> (bool, String) {
    lock(&factory.computers.ssh.0).get(computer).map_or((false, String::new()), |offer| (offer.joining, offer.error.clone()))
}

/// JoinComputerOverSsh: starts ssh, or says why it can't.
pub(crate) fn join(factory: &Arc<Factory>, computer: &str) -> Result<(), RequestError> {
    let refuse = |why: String| Err(RequestError::Computer(why));
    let found = factory.computers.with(factory, |state, rows| {
        rows.iter().find(|row| row.id == computer).map(|row| {
            let waiting = state.joins.get(computer).is_some_and(|waiting| waiting.expires > now_ms());
            (row.name.clone(), row.ssh.clone(), row.key.is_empty(), waiting)
        })
    });
    let Some((name, target, unjoined, waiting)) = found else {
        return refuse(format!("There's no computer \"{computer}\"."));
    };
    if !unjoined {
        return refuse(format!("{name} has joined already."));
    }
    if target.is_empty() {
        return refuse(format!("{name} has no ssh address. Choose Show the command… and run it there yourself."));
    }
    let Some((host, port)) = parse(&target) else {
        return refuse(format!("{target} isn't an ssh address Claktory can use."));
    };
    let taken = {
        let mut offers = lock(&factory.computers.ssh.0);
        match offers.get_mut(computer) {
            Some(offer) if offer.joining => Err(format!("Claktory is already joining {name} over ssh.")),
            Some(offer) if offer.making => Err(format!("Claktory is still making the command to join {name}. Try again in a moment.")),
            Some(offer) if waiting && offer.expires > now_ms() && !offer.line.is_empty() => {
                offer.joining = true;
                offer.error.clear();
                Ok((offer.line.clone(), offer.code.clone()))
            }
            _ => Err(format!("The command to join {name} was used already, or ran out. Choose Show the command… for a new one, then Join over ssh again.")),
        }
    };
    let (line, code) = match taken {
        Ok(taken) => taken,
        Err(why) => return refuse(why),
    };
    tracing::info!(computer, "joining a computer over ssh");
    factory.broadcast_workspace(&factory.lock());
    let factory = factory.clone();
    let computer = computer.to_owned();
    tokio::spawn(async move {
        let error = run(&factory, &host, port, &target, &line, &code).await;
        match &error {
            None => tracing::info!(computer, "ssh ran a computer's join line"),
            Some(_) => tracing::warn!(computer, "joining a computer over ssh failed"),
        }
        if let Some(offer) = lock(&factory.computers.ssh.0).get_mut(&computer) {
            offer.joining = false;
            offer.error = error.unwrap_or_default();
        }
        factory.broadcast_workspace(&factory.lock());
    });
    Ok(())
}

/// `[user@]host[:port]` or `[user@][v6]:port` as ssh's destination and
/// port; None for anything else, or anything ssh could read as an option.
pub(super) fn parse(target: &str) -> Option<(String, Option<u16>)> {
    let (user, rest) = match target.split_once('@') {
        Some((user, rest)) => (Some(user), rest),
        None => (None, target),
    };
    let (host, port) = if let Some(v6) = rest.strip_prefix('[') {
        let (host, after) = v6.split_once(']')?;
        let port = match after {
            "" => None,
            _ => Some(after.strip_prefix(':')?),
        };
        (host.chars().all(|c| c.is_ascii_hexdigit() || c == ':').then_some(host)?, port)
    } else {
        match rest.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (rest, None),
        }
    };
    let word = |text: &str| {
        !text.is_empty() && !text.starts_with('-') && text.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
    };
    if !user.is_none_or(|user| word(user) && !user.contains(':')) || !word(host) {
        return None;
    }
    let port = match port {
        Some(port) => Some(port.parse::<u16>().ok().filter(|port| *port > 0)?),
        None => None,
    };
    let destination = match user {
        Some(user) => format!("{user}@{host}"),
        None => host.to_owned(),
    };
    Some((destination, port))
}

/// Runs `line` over ssh to `host`; why it failed, for the person, if it did.
#[cfg(unix)]
async fn run(factory: &Factory, host: &str, port: Option<u16>, target: &str, line: &str, code: &str) -> Option<String> {
    use crate::command_cards::{Line, Outcome, Shell, environment, run_shell};
    let mut args: Vec<std::ffi::OsString> = ["-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes", "-o", "ConnectTimeout=15"]
        .into_iter()
        .map(Into::into)
        .collect();
    args.extend(super::hostkeys::join_options(&factory.home, &super::hostkeys::user_files(factory, host, port).await));
    if let Some(port) = port {
        args.extend(["-p".into(), port.to_string().into()]);
    }
    args.extend(["--".into(), host.into(), "bash".into(), "-s".into()]);
    let mut input = line.as_bytes().to_vec();
    input.push(b'\n');
    let shell = Shell {
        command: Line::Program("ssh", args),
        cwd: std::path::Path::new("/"),
        environment: environment(&factory.home),
        input: Some(input),
        timeout: TIME,
    };
    let hide = factory.redaction.current();
    let ran = match run_shell(shell, |_| {}, |_, _, _| {}, std::future::pending()).await {
        Ok(ran) => ran,
        Err(why) => return Some(format!("Claktory couldn't run ssh: {}", said(why.as_bytes(), code, &hide))),
    };
    let tail = said(&ran.kept, code, &hide);
    let why = match ran.outcome {
        Outcome::Exited(0) => return None,
        Outcome::TimedOut => format!("ssh to {target} didn't finish in 5 minutes, so Claktory stopped it."),
        Outcome::Exited(_) if unknown_host(&tail) => format!(
            "ssh doesn't know {target} yet, and Claktory joins only a computer ssh knows. Connect to it once yourself (ssh {target} in a terminal), check the fingerprint it shows, then choose Join over ssh again."
        ),
        Outcome::Exited(_) if tail.contains("Permission denied") => format!(
            "ssh couldn't sign in to {target} with your keys, and Claktory never types a password. Set up a key for it (ssh-copy-id {target} in a terminal), then try again."
        ),
        Outcome::Exited(code) => format!("ssh to {target} ended with exit code {code}."),
        Outcome::Lost(why) => format!("ssh to {target} stopped: {why}"),
    };
    Some(if tail.is_empty() { why } else { format!("{why}\n\n{tail}") })
}

/// For tests: `computer`'s join code runs out now.
pub fn expire_join_for_test(factory: &Factory, computer: &str) {
    factory.computers.with(factory, |state, _| {
        if let Some(waiting) = state.joins.get_mut(computer) {
            waiting.expires = 0;
        }
    });
    if let Some(offer) = lock(&factory.computers.ssh.0).get_mut(computer) {
        offer.expires = 0;
    }
}

#[cfg(not(unix))]
async fn run(_factory: &Factory, _host: &str, _port: Option<u16>, _target: &str, _line: &str, _code: &str) -> Option<String> {
    Some("Joining over ssh isn't available on Windows yet: run the line on the computer yourself.".to_owned())
}

#[cfg(unix)]
fn unknown_host(said: &str) -> bool {
    ["Host key verification failed", "No ED25519 host key is known", "No RSA host key is known", "No ECDSA host key is known", "IDENTIFICATION HAS CHANGED"]
        .iter()
        .any(|sign| said.contains(sign))
}

/// The end of what ssh said, made fit to keep and show: no piece of the
/// join code, secrets hidden, no control, format or bidi characters, at
/// most `SAID_MOST` bytes.
#[cfg(unix)]
fn said(output: &[u8], code: &str, hide: &factory_agent::Redactor) -> String {
    let text = String::from_utf8_lossy(output);
    let text = without_code(&text, code);
    let text = hide.redact(&text);
    let clean: String = text.chars().filter(|c| (!c.is_control() || *c == '\n') && !super::shown_badly(*c)).collect();
    let clean = clean.trim();
    let mut start = clean.len().saturating_sub(SAID_MOST);
    while !clean.is_char_boundary(start) {
        start += 1;
    }
    clean[start..].trim_start().to_owned()
}

/// `text` with every run of a code's characters that shares `CODE_PIECE`
/// characters in a row with `code` replaced: the whole code, and any piece
/// of it a shell or the installer echoed.
#[cfg(unix)]
fn without_code(text: &str, code: &str) -> String {
    let in_code = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '-' | '_' | '.' | ':');
    let pieces: std::collections::HashSet<&[u8]> = code.as_bytes().windows(CODE_PIECE).collect();
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        if run.as_bytes().windows(CODE_PIECE).any(|piece| pieces.contains(piece)) {
            out.push_str("[join code]");
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for c in text.chars() {
        if in_code(c) {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn only_an_address_and_port_reach_ssh_never_an_option() {
        assert_eq!(parse("me@box.local"), Some(("me@box.local".to_owned(), None)));
        assert_eq!(parse("box:2222"), Some(("box".to_owned(), Some(2222))));
        assert_eq!(parse("me@[fe80::1]:22"), Some(("me@fe80::1".to_owned(), Some(22))));
        for refused in ["-oProxyCommand=touch /tmp/x", "me@-oProxyCommand=x", "-me@box", "me@box:0", "me@box:70000", "me@box x", "me@box\n", "a@b@c", "box;id", "me@[fe80::1;id]", ""] {
            assert_eq!(parse(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn no_piece_of_the_join_code_is_kept_from_what_ssh_said() {
        let code = "claktory-join-1:eyJlIjoiYWJjZGVmZ2hpamtsbW5vcHFyc3R1dnd4eXoiLCJ0IjoiMDEyMzQ1Njc4OSJ9";
        let output = format!("installing\nbash: line 3: {code}: command not found\necho {}\nHost key verification failed.\n\u{202e}x", &code[20..50]);
        let kept = said(output.as_bytes(), code, &factory_agent::Redactor::default());
        assert!(!kept.contains(&code[20..32]) && !kept.contains("eyJ"), "{kept}");
        assert!(kept.contains("installing") && kept.contains("Host key verification failed.") && !kept.contains('\u{202e}'), "{kept}");
        let long = "x".repeat(10_000);
        assert!(said(long.as_bytes(), code, &factory_agent::Redactor::default()).len() <= SAID_MOST);
    }
}
