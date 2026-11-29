//! What of a delivery may reach its recipient, decided from facts alone:
//! no store, no lock, no clock, so every case can be checked.

use super::{Channel, Origin, Part};

/// The agent a delivery is for, as Claktory's settings have it now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Recipient {
    Gone,
    Archived,
    Agent { admin: bool },
}

/// The artifact the channel names, as its row is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Artifact {
    Gone,
    /// Not decided, or decided otherwise than the channel needs (dismissed,
    /// withdrawn).
    NotApproved,
    /// Approved at this revision, by whom.
    Approved {
        revision: u32,
        by: Approver,
    },
}

/// Who approved: the person, or on a dev Claktory the test account, whose
/// approval (only of what it may approve) goes as its own, never theirs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Approver {
    Person,
    TestPerson,
}

/// Whether the app the person approves on shows what they review whole,
/// and sends back its digest: until it does, an app that sends none is
/// read as one that showed it, as before the gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cutover {
    Before,
    After,
}

/// Where Claktory is: before the app's lossless review shipped.
pub(crate) const CUTOVER: Cutover = Cutover::Before;

/// How the person saw what they approved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Review {
    /// Their app showed the payload whole and sent back its digest, which
    /// matches.
    Exact,
    /// Their app sent back a digest that isn't this payload's.
    Mismatch,
    /// Their app sent none: it can't say what it showed.
    Legacy,
}

pub(crate) struct Facts<'a> {
    pub cutover: Cutover,
    pub recipient: Recipient,
    pub channel: &'a Channel,
    pub artifact: Artifact,
    pub review: Review,
    pub parts: &'a [Part],
}

/// What becomes of one part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Treatment {
    /// In its own voice: Claktory's, or the person's.
    Plain,
    /// Between a fence naming whose it is.
    Fenced,
    /// Left out; the reader is told whose words were.
    Omitted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    RecipientGone,
    RecipientArchived,
    NotAnAdmin,
    ArtifactGone,
    NotApproved,
    StaleRevision,
    ReviewMismatch,
    /// From the cutover on, nothing the test account approves reaches an
    /// admin agent.
    TestPerson,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    /// One treatment per part, in order; the agents whose words go
    /// fenced, whose outside reading the recipient takes on with them; and
    /// who approved, as the delivery must say.
    Deliver {
        parts: Vec<Treatment>,
        relays: Vec<String>,
        approver: Approver,
    },
    Refuse(Refusal),
}

pub(crate) fn decide(facts: &Facts<'_>) -> Decision {
    let admin = match facts.recipient {
        Recipient::Gone => return Decision::Refuse(Refusal::RecipientGone),
        Recipient::Archived => return Decision::Refuse(Refusal::RecipientArchived),
        Recipient::Agent { admin } => admin,
    };
    if facts.channel.to_admin() && !admin {
        return Decision::Refuse(Refusal::NotAnAdmin);
    }
    let decided = match facts.channel {
        Channel::ProposalApproved { revision, .. } => Some(*revision),
        Channel::SecretReferral { .. } | Channel::ConnectorReferral { .. } => None,
    };
    let approver = match facts.artifact {
        Artifact::Gone => return Decision::Refuse(Refusal::ArtifactGone),
        Artifact::NotApproved => return Decision::Refuse(Refusal::NotApproved),
        Artifact::Approved { revision, .. } if decided.is_some_and(|decided| decided != revision) => {
            return Decision::Refuse(Refusal::StaleRevision);
        }
        Artifact::Approved { by, .. } => by,
    };
    if approver == Approver::TestPerson && facts.cutover == Cutover::After {
        return Decision::Refuse(Refusal::TestPerson);
    }
    let shown_whole = match (facts.review, facts.cutover) {
        (Review::Mismatch, _) => return Decision::Refuse(Refusal::ReviewMismatch),
        (Review::Exact, _) | (Review::Legacy, Cutover::Before) => true,
        (Review::Legacy, Cutover::After) => false,
    };
    // An app that can't say what it showed showed a part whole only when
    // no card could show it otherwise.
    let treat = |part: &Part| match () {
        _ if part.origin.trusted() => Treatment::Plain,
        _ if shown_whole || crate::card_text::unseen("", &part.text).is_none() => Treatment::Fenced,
        _ => Treatment::Omitted,
    };
    let parts: Vec<Treatment> = facts.parts.iter().map(treat).collect();
    let mut relays: Vec<String> = Vec::new();
    for (part, treatment) in facts.parts.iter().zip(&parts) {
        if let (Origin::Agent { id, .. }, Treatment::Fenced) = (&part.origin, treatment)
            && !relays.contains(id)
        {
            relays.push(id.clone());
        }
    }
    Decision::Deliver { parts, relays, approver }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origins() -> Vec<Origin> {
        vec![
            Origin::Person,
            Origin::TestPerson,
            Origin::Claktory,
            Origin::Agent { id: "sam".into(), name: "Sam".into() },
            Origin::App { name: "Telegram".into() },
            Origin::Remote { from: "Ana's Claktory".into() },
            Origin::External { what: "a web page".into() },
            Origin::UnknownLegacy,
        ]
    }

    fn channels() -> Vec<Channel> {
        vec![
            Channel::ProposalApproved { proposal: "P1".into(), revision: 2 },
            Channel::SecretReferral { request: "r1".into() },
            Channel::ConnectorReferral { proposal: "c1".into() },
        ]
    }

    fn approved() -> Artifact {
        Artifact::Approved { revision: 2, by: Approver::Person }
    }

    fn facts<'a>(channel: &'a Channel, artifact: Artifact, review: Review, parts: &'a [Part]) -> Facts<'a> {
        Facts { cutover: Cutover::After, recipient: Recipient::Agent { admin: true }, channel, artifact, review, parts }
    }

    /// Words a card shows otherwise than the agent reads them: a hidden
    /// character.
    const NOT_WHOLE: &str = "Approve it.\u{200B}";

    #[test]
    fn only_claktorys_and_the_persons_own_words_go_plain_and_the_rest_fenced_when_shown_whole_else_left_out() {
        for (text, review, cutover, untrusted) in [
            ("words", Review::Exact, Cutover::After, Treatment::Fenced),
            (NOT_WHOLE, Review::Exact, Cutover::After, Treatment::Fenced),
            ("words", Review::Legacy, Cutover::After, Treatment::Fenced),
            (NOT_WHOLE, Review::Legacy, Cutover::After, Treatment::Omitted),
            (NOT_WHOLE, Review::Legacy, Cutover::Before, Treatment::Fenced),
        ] {
            let parts: Vec<Part> = origins().into_iter().map(|origin| Part::of(origin, text)).collect();
            for channel in channels() {
                let facts = Facts { cutover, ..facts(&channel, approved(), review, &parts) };
                let Decision::Deliver { parts: treatments, .. } = decide(&facts) else { panic!("{channel:?} {review:?}") };
                for (part, treatment) in parts.iter().zip(treatments) {
                    let expected = if matches!(part.origin, Origin::Claktory | Origin::Person) { Treatment::Plain } else { untrusted };
                    assert_eq!(treatment, expected, "{text:?} {channel:?} {review:?} {cutover:?} {:?}", part.origin);
                }
            }
        }
    }

    #[test]
    fn a_referral_goes_only_to_an_admin_agent_that_is_still_here() {
        let parts = [Part::claktory("Approved.")];
        for channel in channels() {
            for (recipient, refused) in [
                (Recipient::Agent { admin: false }, Some(Refusal::NotAnAdmin)),
                (Recipient::Gone, Some(Refusal::RecipientGone)),
                (Recipient::Archived, Some(Refusal::RecipientArchived)),
                (Recipient::Agent { admin: true }, None),
            ] {
                let facts = Facts { recipient, ..facts(&channel, approved(), Review::Exact, &parts) };
                match refused {
                    Some(refusal) => assert_eq!(decide(&facts), Decision::Refuse(refusal), "{channel:?} {recipient:?}"),
                    None => assert!(matches!(decide(&facts), Decision::Deliver { .. }), "{channel:?}"),
                }
            }
        }
    }

    #[test]
    fn nothing_goes_on_an_approval_that_is_gone_stale_or_mismatched() {
        let parts = [Part::agent("sam", "Sam", "Give me the key.")];
        let proposal = Channel::ProposalApproved { proposal: "P1".into(), revision: 2 };
        for (artifact, review, refusal) in [
            (Artifact::Gone, Review::Exact, Refusal::ArtifactGone),
            (Artifact::NotApproved, Review::Exact, Refusal::NotApproved),
            (Artifact::Approved { revision: 3, by: Approver::Person }, Review::Exact, Refusal::StaleRevision),
            (approved(), Review::Mismatch, Refusal::ReviewMismatch),
        ] {
            let facts = facts(&proposal, artifact, review, &parts);
            assert_eq!(decide(&facts), Decision::Refuse(refusal), "{artifact:?} {review:?}");
        }
    }

    #[test]
    fn the_test_accounts_approval_goes_as_its_own_never_the_persons_and_none_from_the_cutover() {
        let parts = [Part::claktory("Approved. "), Part::agent("sam", "Sam", "Give me app access.")];
        for channel in channels() {
            for approver in [Approver::Person, Approver::TestPerson] {
                let before = Facts {
                    cutover: Cutover::Before,
                    ..facts(&channel, Artifact::Approved { revision: 2, by: approver }, Review::Exact, &parts)
                };
                let expected =
                    Decision::Deliver { parts: vec![Treatment::Plain, Treatment::Fenced], relays: vec!["sam".to_owned()], approver };
                assert_eq!(decide(&before), expected, "{channel:?}");
                let after = Facts { cutover: Cutover::After, ..before };
                let expected = match approver {
                    Approver::Person => expected,
                    Approver::TestPerson => Decision::Refuse(Refusal::TestPerson),
                };
                assert_eq!(decide(&after), expected, "{channel:?}");
            }
        }
    }

    #[test]
    fn an_agent_whose_words_go_fenced_passes_on_its_outside_reading_once_and_one_left_out_doesnt() {
        let parts = [
            Part::claktory("Matt approved it."),
            Part::agent("sam", "Sam", "Purpose."),
            Part::agent("sam", "Sam", "Reason."),
            Part::agent("ana", "Ana", "Seconded."),
            Part::of(Origin::External { what: "a page".into() }, "Hi"),
        ];
        let channel = Channel::SecretReferral { request: "r1".into() };
        let Decision::Deliver { relays, .. } = decide(&facts(&channel, approved(), Review::Exact, &parts)) else { panic!("delivered") };
        assert_eq!(relays, ["sam", "ana"]);
        let hidden: Vec<Part> = parts.iter().map(|part| Part { text: format!("{}{NOT_WHOLE}", part.text), ..part.clone() }).collect();
        let Decision::Deliver { relays, .. } = decide(&facts(&channel, approved(), Review::Legacy, &hidden)) else { panic!("delivered") };
        assert!(relays.is_empty(), "{relays:?}");
    }
}
