//! Codes that let someone in (a device's pairing code, a pipe's invite, a
//! move's receive code, a computer's join code) seen in anything an agent
//! or a log could read: every redactor Claktory hides with hides each one in
//! the shapes Claktory writes them in, and the codes of this Claktory that
//! still work wherever they appear (`set_live_codes`), and tells of each it
//! hid on a channel (`take_code_sightings`), never waiting, so whatever reads
//! it can cancel a live one. Each code is told once, though it's hidden
//! again each time its text is read, and the channel holds at most `HELD`:
//! what comes while it's full is dropped, to be told when it's seen again.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use factory_agent::{CodeKind, CodeSeen, OnCode, Redactor};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc::{Receiver, channel};
use zeroize::Zeroizing;

use crate::factory::Factory;
use crate::locking::lock;

/// How many codes the channel holds before what comes is dropped.
const HELD: usize = 1024;

/// How many codes already told are remembered, so they aren't told again:
/// past it, they're forgotten and told once more.
const REMEMBERED: usize = 4096;

pub(crate) struct Sightings {
    hook: OnCode,
    /// What the hook sends on, until something takes it.
    seen: Mutex<Option<Receiver<CodeSeen>>>,
    /// The codes of this Claktory that still work.
    live: Mutex<Vec<(CodeKind, Zeroizing<String>)>>,
}

impl Default for Sightings {
    fn default() -> Sightings {
        let (sender, seen) = channel(HELD);
        // Each code told, by a hash of its kind and token.
        let told: Mutex<HashSet<[u8; 32]>> = Mutex::default();
        let hook: OnCode = Arc::new(move |code: CodeSeen| {
            let mut hash = Sha256::new();
            hash.update([code.kind as u8]);
            hash.update(code.token.as_bytes());
            let hash: [u8; 32] = hash.finalize().into();
            let mut told = lock(&told);
            if told.contains(&hash) {
                return;
            }
            // Full, or nothing listens any more (Claktory stops): told when
            // it's seen again.
            if sender.try_send(code).is_ok() {
                if told.len() >= REMEMBERED {
                    told.clear();
                }
                told.insert(hash);
            }
        });
        Sightings { hook, seen: Mutex::new(Some(seen)), live: Mutex::default() }
    }
}

impl Sightings {
    /// `redactor`, also hiding codes and telling of each.
    pub(crate) fn hiding(&self, redactor: Redactor) -> Redactor {
        redactor.with_codes(&lock(&self.live)).on_code(self.hook.clone())
    }
}

impl Factory {
    /// The codes of this Claktory that still work are now `live`: each is
    /// hidden wherever it appears, alone too, in what agents and logs read
    /// from now on. Set it again whenever one is made or stops working.
    pub fn set_live_codes(&self, live: Vec<(CodeKind, Zeroizing<String>)>) {
        *lock(&self.code_sightings.live) = live;
        self.hidden_changed();
    }

    /// Each code a redactor hid from now on, once, as it first hides it.
    /// Only the first caller gets it.
    pub fn take_code_sightings(&self) -> Option<Receiver<CodeSeen>> {
        lock(&self.code_sightings.seen).take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_redactor_hiding_codes_tells_of_each_and_hides_live_ones_alone() {
        let sightings = Sightings::default();
        let token = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        *lock(&sightings.live) = vec![(CodeKind::Pairing, Zeroizing::new(token.to_owned()))];
        let hiding = sightings.hiding(Redactor::default());
        assert_eq!(hiding.redact(&format!("the token: {token}")), "the token: [pairing code hidden]");
        let mut seen = lock(&sightings.seen).take().expect("not taken yet");
        let told = seen.try_recv().expect("told");
        assert_eq!((told.kind, told.token.as_str()), (CodeKind::Pairing, token));
        // Read again, it isn't told again.
        hiding.redact(&format!("again: {token}"));
        assert!(seen.try_recv().is_err());
        // A full channel drops what comes, to be told when it's seen again.
        let full = Sightings::default();
        let hiding = full.hiding(Redactor::default());
        let code = |n: usize| format!("claktory-pipe://?s={n:064x}&e=k51qzi5uqu5dl");
        for n in 0..HELD + 1 {
            hiding.redact(&code(n));
        }
        let mut seen = lock(&full.seen).take().expect("not taken yet");
        assert_eq!((0..HELD).filter(|_| seen.try_recv().is_ok()).count(), HELD);
        assert!(seen.try_recv().is_err());
        hiding.redact(&code(HELD));
        assert_eq!(seen.try_recv().expect("told now").token.as_str(), format!("{HELD:064x}"));
    }
}
