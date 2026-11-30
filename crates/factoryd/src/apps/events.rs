//! Apps' events, to the agents subscribed to them that have the event's
//! scope (emit-to: to one of them alone). Bursts are folded: an agent hears an app at most once per window
//! (5 s), what came meanwhile in one event, a line each; an event whose
//! dedupe key was seen lately is dropped.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use factory_protocol::apps::Emit;

use crate::factory::Factory;

/// The dedupe keys remembered per app.
const KEYS_KEPT: usize = 512;
/// The most an event's text may be.
const TEXT_LIMIT: usize = 8_000;

pub(crate) struct Events {
    state: Mutex<State>,
    /// How long an agent's window lasts, in ms.
    window_ms: AtomicU64,
}

impl Default for Events {
    fn default() -> Self {
        Events { state: Mutex::default(), window_ms: AtomicU64::new(5_000) }
    }
}

#[derive(Default)]
struct State {
    /// Each app's recent dedupe keys.
    seen: HashMap<String, VecDeque<String>>,
    /// The texts waiting for each (app, agent) window to end; a window is
    /// open while its entry is there.
    waiting: HashMap<(String, String), Vec<String>>,
}

impl Factory {
    /// How long agents' windows for app events last (5 s); tests make it
    /// shorter.
    pub fn set_app_event_window(&self, window: Duration) {
        self.apps.events.window_ms.store(u64::try_from(window.as_millis()).unwrap_or(u64::MAX), Ordering::Relaxed);
    }
}

/// An app emitted an event.
pub(super) fn emit(factory: &Arc<Factory>, emitted: Emit) {
    let Some(manifest) = factory.apps.manifest(&emitted.app_id) else { return };
    // Its kind and scope are the manifest's, whatever the app says.
    let Some(spec) = manifest.event(&emitted.kind) else {
        tracing::warn!(app = %emitted.app_id, kind = %emitted.kind, "an app emitted an event its manifest doesn't declare");
        return;
    };
    let events = &factory.apps.events;
    if !emitted.dedupe_key.is_empty() {
        let mut state = events.state.lock().expect("events");
        let seen = state.seen.entry(emitted.app_id.clone()).or_default();
        if seen.contains(&emitted.dedupe_key) {
            return;
        }
        if seen.len() >= KEYS_KEPT {
            seen.pop_front();
        }
        seen.push_back(emitted.dedupe_key.clone());
    }
    let text = said(&factory.redaction.current(), &emitted.text);
    if text.is_empty() {
        return;
    }
    let agents: Vec<String> = {
        let inner = factory.lock();
        let Some(app) = inner.config.apps.iter().find(|app| app.id == emitted.app_id) else { return };
        app.subscriptions
            .get(&spec.kind)
            .into_iter()
            .flatten()
            .filter(|agent| emitted.to_agent.is_empty() || **agent == emitted.to_agent)
            .filter(|agent| inner.config.agent(agent).is_some())
            .filter(|agent| app.grants.get(*agent).is_some_and(|scopes| scopes.contains(&spec.scope)))
            .cloned()
            .collect()
    };
    for agent in agents {
        let key = (emitted.app_id.clone(), agent.clone());
        let open = {
            let mut state = events.state.lock().expect("events");
            match state.waiting.get_mut(&key) {
                Some(waiting) => {
                    waiting.push(text.clone());
                    true
                }
                None => {
                    state.waiting.insert(key.clone(), Vec::new());
                    false
                }
            }
        };
        if open {
            continue;
        }
        deliver(factory, &key.0, &manifest.name, &agent, &text);
        window(factory, key, manifest.name.clone());
    }
}

/// Waits out an agent's window, then delivers what came meanwhile in one
/// event (opening another window), or closes it.
fn window(factory: &Arc<Factory>, key: (String, String), name: String) {
    let weak = Arc::downgrade(factory);
    let wait = Duration::from_millis(factory.apps.events.window_ms.load(Ordering::Relaxed));
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(wait).await;
            let Some(factory) = weak.upgrade() else { return };
            let texts = {
                let mut state = factory.apps.events.state.lock().expect("events");
                let texts = state.waiting.get_mut(&key).map(std::mem::take).unwrap_or_default();
                if texts.is_empty() {
                    state.waiting.remove(&key);
                }
                texts
            };
            if texts.is_empty() {
                return;
            }
            deliver(&factory, &key.0, &name, &key.1, &texts.join("\n"));
        }
    });
}

/// What an app's event says, as far as an agent is told it: the vault's
/// values hidden before it's cut to `TEXT_LIMIT`.
fn said(redactor: &factory_agent::Redactor, text: &str) -> String {
    redactor.quote(text.trim(), factory_agent::Length::Chars(TEXT_LIMIT)).text
}

/// An event's first line, as its summary: at most 120 characters, its
/// values hidden before it's cut.
fn summary(redactor: &factory_agent::Redactor, text: &str) -> String {
    let first = text.lines().next().unwrap_or_default();
    let whole = redactor.quote(first, factory_agent::Length::Chars(120));
    if whole.cut { redactor.quote(first, factory_agent::Length::Chars(119)).with_ellipsis() } else { whole.text }
}

fn deliver(factory: &Arc<Factory>, app: &str, name: &str, agent: &str, text: &str) {
    let summary = summary(&factory.redaction.current(), text);
    let event = factory_agent::Event {
        source: factory_agent::EventSource::App,
        from: name.to_owned(),
        id: app.to_owned(),
        summary,
        transient: false,
        pipe_seqs: Vec::new(),
        provenance: None,
    };
    factory.deliver_event(agent, text.to_owned(), event);
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALUE: &str = "Rz5Kq8WmT2xLp7VbN4cHs9Dj";

    fn hiding() -> factory_agent::Redactor {
        factory_agent::Redactor::new(&[factory_agent::SecretVariable {
            secret: "Deploy".into(),
            variable: "DEPLOY_KEY".into(),
            value: zeroize::Zeroizing::new(VALUE.into()),
            file: false,
            public: false,
            binary: false,
        }])
    }

    /// What an agent is told of an app's event never holds a piece of a
    /// value where it's cut: it's always part of the whole text hidden.
    #[test]
    fn an_apps_event_is_hidden_before_its_cut() {
        let redactor = hiding();
        for at in 0..=VALUE.len() {
            let text = format!("{}{VALUE} and after\nmore", "a".repeat(TEXT_LIMIT - at));
            let told = said(&redactor, &text);
            assert!(redactor.redact(&text).contains(&told), "{at}");
            let line = format!("{}{VALUE} and after\nmore", "b".repeat(119 - at.min(119)));
            let summed = summary(&redactor, &line);
            assert!(redactor.redact(&line).starts_with(summed.trim_end_matches('…')), "{at}: {summed}");
            for piece in VALUE.as_bytes().windows(4) {
                let piece = std::str::from_utf8(piece).expect("ascii");
                assert!(!told.contains(piece) && !summed.contains(piece), "{at}: {summed}");
            }
        }
        assert_eq!(summary(&redactor, &format!("key {VALUE}\nnext")), "key [secret Deploy/DEPLOY_KEY]");
    }
}
