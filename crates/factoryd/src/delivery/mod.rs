//! One gate for what reaches an agent: each part of a delivery says whose
//! words it is, one policy (`policy::decide`) says what of it may go, and
//! one renderer (`render`) writes what the agent reads, an agent's or an
//! outside source's words fenced as theirs, never as Claktory's or the
//! person's.

// Producers move to the gate one channel at a time: the channels, origins
// and refusals of those still to come are only its tests' until they do.
#![allow(dead_code)]

mod policy;
mod render;
mod review;

pub(crate) use policy::{Approver, Artifact, CUTOVER, Cutover, Decision, Facts, Recipient, Refusal, Review, Treatment, decide};
pub(crate) use render::{Fence, render};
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
    /// How it's set apart when it's fenced.
    pub fence: Fence,
}

impl Part {
    pub(crate) fn of(origin: Origin, text: impl Into<String>) -> Part {
        Part { origin, text: text.into(), fence: Fence::Words }
    }

    pub(crate) fn claktory(text: impl Into<String>) -> Part {
        Part::of(Origin::Claktory, text)
    }

    pub(crate) fn person(text: impl Into<String>) -> Part {
        Part::of(Origin::Person, text)
    }

    pub(crate) fn agent(id: &str, name: &str, text: impl Into<String>) -> Part {
        Part::of(Origin::Agent { id: id.to_owned(), name: name.to_owned() }, text)
    }

    /// Fenced as a proposal, after `lead`.
    pub(crate) fn fenced_as_proposal(self, lead: impl Into<String>) -> Part {
        Part { fence: Fence::Proposal { lead: lead.into() }, ..self }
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

/// What a producer asks to deliver: to whom, on which channel, the
/// artifact's state and how the person reviewed it, and its parts.
pub(crate) struct Delivery<'a> {
    pub recipient_id: &'a str,
    pub recipient: Recipient,
    pub channel: Channel,
    pub artifact: Artifact,
    pub review: Review,
    pub reviewed: &'a Reviewed,
    pub parts: Vec<Part>,
}

/// A delivery the policy let through: bound to its recipient and what the
/// person reviewed, with each part's treatment. Only the gate
/// makes one, and only `render` and `Factory::deliver_admitted` read it.
#[derive(Debug)]
pub(crate) struct Admitted {
    recipient: String,
    digest: String,
    parts: Vec<Part>,
    treatments: Vec<Treatment>,
    relays: Vec<String>,
}

/// The gate: what of `delivery` may go, as the policy decides from its
/// facts now, or why none of it does.
pub(crate) fn admit(delivery: Delivery<'_>) -> Result<Admitted, Refusal> {
    let facts = Facts {
        cutover: CUTOVER,
        recipient: delivery.recipient,
        channel: &delivery.channel,
        artifact: delivery.artifact,
        review: delivery.review,
        parts: &delivery.parts,
    };
    match decide(&facts) {
        Decision::Refuse(refusal) => Err(refusal),
        Decision::Deliver { parts: treatments, relays, .. } => Ok(Admitted {
            recipient: delivery.recipient_id.to_owned(),
            digest: delivery.reviewed.digest(),
            parts: delivery.parts,
            treatments,
            relays,
        }),
    }
}

impl Admitted {
    /// Whom it goes to.
    pub(crate) fn recipient(&self) -> &str {
        &self.recipient
    }

    /// What the recipient reads, `person` naming whom it works for.
    pub(crate) fn render(&self, person: &str) -> String {
        render(&self.parts, &self.treatments, person)
    }

    /// The digest of what the person reviewed, as it was admitted.
    pub(crate) fn digest(&self) -> &str {
        &self.digest
    }

    /// Whether any agent's words go fenced: the recipient reads them.
    pub(crate) fn fences_agents(&self) -> bool {
        !self.relays.is_empty()
    }
}

impl crate::factory::Factory {
    /// Delivers what the gate admitted, as `by`'s message (the test
    /// person's, or the person's when None), `person` naming whom the
    /// recipient works for. One transaction commits what `decided` writes
    /// (the decision that sends it), the message, and what the agents whose
    /// words go fenced read from outside as read by the recipient too, with
    /// `stored`, what the artifact's author had read when it wrote it; the
    /// recipient gets the message only after that. An error recorded none
    /// of it.
    pub(crate) fn deliver_admitted(
        self: &std::sync::Arc<Self>,
        admitted: &Admitted,
        person: &str,
        by: Option<factory_agent::SentFrom>,
        stored: Option<&str>,
        decided: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<(), crate::factory::RequestError>,
    ) -> Result<(), crate::factory::RequestError> {
        let recipient = admitted.recipient.as_str();
        let mut marks: Vec<String> =
            admitted.relays.iter().filter_map(|agent| crate::errands::relayed_mark(self, recipient, agent)).collect();
        if let Some(stored) = stored.filter(|_| admitted.fences_agents()) {
            marks.push(stored.to_owned());
        }
        let text = admitted.render(person);
        let mut marked = false;
        let mut inner = self.lock();
        if inner.config.agent(recipient).is_none() {
            return Err(crate::factory::RequestError::UnknownAgent(recipient.to_owned()));
        }
        self.enqueue_with(&mut inner, recipient, crate::factory::Queued::from_person(text.trim(), by), |transaction| {
            decided(transaction)?;
            for what in &marks {
                marked |= crate::errands::mark_outside(transaction, recipient, what)?;
            }
            Ok::<_, crate::factory::RequestError>(())
        })?;
        drop(inner);
        if marked {
            crate::vault::requests::refresh_fitting(self);
        }
        Ok(())
    }
}
