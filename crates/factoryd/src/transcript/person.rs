//! What the person's app is sent of a conversation: every value in the
//! vault hidden (`Factory::redaction`), whatever its agent's view hides.
//! The view leaves showing the weak values of secrets the agent doesn't
//! hold (hiding them would tell it which of its guesses is one); the
//! person's devices never show them.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use factory_agent::secrets::StreamRedactor;
use factory_protocol::v1::Entry;

use super::{Change, Transcript, hide::hide_entry};
use crate::factory::Factory;

/// `entries` as the person's app shows them.
pub(crate) fn hidden(factory: &Factory, entries: &mut [Entry]) {
    let hide = factory.redaction.current();
    for entry in entries {
        hide_entry(&hide, entry);
    }
}

/// The latest entries of `transcript` as the person's app shows them, and
/// whether there are earlier ones (`Transcript::recent`).
pub(crate) fn recent(factory: &Factory, transcript: &Transcript) -> (Vec<Entry>, bool) {
    let (mut entries, more) = transcript.recent();
    hidden(factory, &mut entries);
    (entries, more)
}

/// The pieces of a model's text as they stream to the person's app, each
/// part's hidden as one stream, so a value split across pieces is still
/// caught: what could still become a value waits for the next piece, and
/// the part goes whole once its message ends (`Transcript::show_assistant`).
#[derive(Default)]
pub(crate) struct Streams(Mutex<HashMap<(String, u64), StreamRedactor>>);

impl Streams {
    /// `change` to `agent`'s conversation as the person's app is sent it.
    pub(crate) fn change(&self, factory: &Factory, agent: &str, change: Change) -> Change {
        let mut streams = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match change {
            Change::Entry(mut entry) => {
                // Parts stream one after the other: an entry whole, or a
                // later one, ends the streams up to it.
                streams.retain(|(of, seq), _| of != agent || *seq > entry.seq);
                drop(streams);
                hide_entry(&factory.redaction.current(), &mut entry);
                Change::Entry(entry)
            }
            Change::Delta { seq, text } => {
                let stream = streams.entry((agent.to_owned(), seq)).or_insert_with(|| StreamRedactor::new(factory.redaction.current()));
                Change::Delta { seq, text: stream.push(&text) }
            }
        }
    }
}
