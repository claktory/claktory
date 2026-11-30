//! What each agent's view hides: every value too strong to guess, and the
//! weak values of the secrets it holds (`Factory::in_view`). A weak value it wasn't given is
//! left showing, since hiding it would tell the agent which of its guesses
//! is the value. What the person sees, and what goes out through pipes,
//! is checked against every value (`Factory::redaction`).

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use factory_agent::{Redaction, Redactor, SecretVariable};

#[derive(Default)]
pub(crate) struct Views(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    /// Every value too strong to guess.
    strong: Arc<Redactor>,
    /// The others, by secret.
    weak: Vec<SecretVariable>,
    /// Each agent's view, kept up to date as the vault changes.
    agents: HashMap<String, Redaction>,
}

impl Views {
    /// The vault's values are now `hidden`; `given` names the secrets an
    /// agent was given.
    /// `given` reads the vault and the database, so it's called with no
    /// view locked.
    /// Each view hides codes too (`codes`).
    pub(crate) fn set(
        &self,
        hidden: &[SecretVariable],
        partial: bool,
        codes: &crate::code_sightings::Sightings,
        given: impl Fn(&str) -> BTreeSet<String>,
    ) {
        let (strong, weak): (Vec<SecretVariable>, Vec<SecretVariable>) =
            hidden.iter().filter(|variable| !variable.public).cloned().partition(|variable| factory_agent::secrets::hard_to_guess(&variable.bytes()));
        let strong = codes.hiding(Redactor::new(&strong));
        let agents: Vec<String> = {
            let mut inner = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            inner.strong = Arc::new(if partial { strong.partial() } else { strong });
            inner.weak = weak;
            inner.agents.keys().cloned().collect()
        };
        for agent in agents {
            let names = given(&agent);
            self.renew(&agent, &names);
        }
    }

    /// `agent`'s view, which follows the vault's changes.
    pub(crate) fn of(&self, agent: &str, given: impl FnOnce() -> BTreeSet<String>) -> Redaction {
        if let Some(redaction) = self.0.lock().unwrap_or_else(PoisonError::into_inner).agents.get(agent) {
            return redaction.clone();
        }
        let names = given();
        let mut inner = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(redaction) = inner.agents.get(agent) {
            return redaction.clone();
        }
        let redaction = Redaction::new(view(&inner.strong, &inner.weak, &names));
        inner.agents.insert(agent.to_owned(), redaction.clone());
        redaction
    }

    /// `agent`'s view, made again with `given`, when it has one.
    pub(crate) fn renew(&self, agent: &str, given: &BTreeSet<String>) {
        let inner = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(redaction) = inner.agents.get(agent) {
            redaction.set(view(&inner.strong, &inner.weak, given));
        }
    }
}

fn view(strong: &Redactor, weak: &[SecretVariable], given: &BTreeSet<String>) -> Redactor {
    let strong = strong.naming_first(given);
    let mine: Vec<SecretVariable> = weak.iter().filter(|variable| given.contains(&variable.secret)).cloned().collect();
    if mine.is_empty() { strong } else { strong.with(&mine) }
}
