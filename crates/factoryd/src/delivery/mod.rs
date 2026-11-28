//! One gate for what reaches an agent: each part of a delivery says whose
//! words it is, one policy (`policy::decide`) says what of it may go, and
//! one renderer (`render`) writes what the agent reads, an agent's or an
//! outside source's words fenced as theirs, never as Claktory's or the
//! person's.

// Producers move to the gate one channel at a time; until the first does,
// only its tests use it.
#![allow(dead_code, unused_imports)]

mod policy;
mod render;
mod review;

pub(crate) use policy::{Approver, Artifact, Decision, Facts, Recipient, Refusal, Review, Treatment, decide};
pub(crate) use render::render;
pub(crate) use review::{Effect, Field, Reviewed};

/// Whose words a part is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    /// The person, signed in on a device of theirs: their comment, their
    /// answer.
    Person,
    /// The Windows app's test token: what it says, and what it may approve,
    /// go as its own, never as the person's.
    TestPerson,
    /// Claktory's own words, and facts it keeps itself (ids, states, the
    /// names in its settings).
    Claktory,
    /// An agent, by its id and its name then.
    Agent { id: String, name: String },
    /// An app's event, by the app's name.
    App { name: String },
    /// Another Claktory, through a pipe or a direct message.
    Remote { from: String },
    /// Anything else from outside: a page, a command's output, a file.
    External { what: String },
    /// Kept from before origins were, so not known.
    UnknownLegacy,
}

impl Origin {
    /// Whose words, as the agent reading them is told.
    pub(crate) fn label(&self, person: &str) -> String {
        match self {
            Origin::Person => person.to_owned(),
            Origin::TestPerson => format!("the test account standing in for {person}"),
            Origin::Claktory => "Claktory".to_owned(),
            Origin::Agent { name, .. } => name.clone(),
            Origin::App { name } => format!("the app {name}"),
            Origin::Remote { from } => from.clone(),
            Origin::External { what } => what.clone(),
            Origin::UnknownLegacy => "an unknown source".to_owned(),
        }
    }

    /// Words that speak for themselves, never fenced: Claktory's, and the
    /// person's own.
    pub(crate) fn trusted(&self) -> bool {
        matches!(self, Origin::Claktory | Origin::Person)
    }
}

/// One stretch of a delivery's text and whose it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Part {
    pub origin: Origin,
    pub text: String,
}

impl Part {
    pub(crate) fn claktory(text: impl Into<String>) -> Part {
        Part { origin: Origin::Claktory, text: text.into() }
    }

    pub(crate) fn person(text: impl Into<String>) -> Part {
        Part { origin: Origin::Person, text: text.into() }
    }

    pub(crate) fn agent(id: &str, name: &str, text: impl Into<String>) -> Part {
        Part { origin: Origin::Agent { id: id.to_owned(), name: name.to_owned() }, text: text.into() }
    }
}

/// What a delivery is for, naming what the person decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Channel {
    /// A proposal to the admin agent, approved or answered at `revision`.
    ProposalApproved { proposal: String, revision: u32 },
    /// A secret request the person handed to an admin agent to fill.
    SecretReferral { request: String },
    /// A connection the person made for a proposal, for an admin agent to
    /// scope.
    ConnectorReferral { proposal: String },
}

impl Channel {
    /// Whether only an admin agent may be given it.
    pub(crate) fn to_admin(&self) -> bool {
        match self {
            Channel::ProposalApproved { .. } | Channel::SecretReferral { .. } | Channel::ConnectorReferral { .. } => true,
        }
    }
}
