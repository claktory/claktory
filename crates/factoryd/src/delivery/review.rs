//! What the person reviews before approving: an artifact's fields, each
//! with whose words it is, and what approving it would do, encoded one way
//! only, so the digest the app sends back names exactly what was shown.

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::Origin;

/// The encoding's version: a change to what's encoded is a new one, so an
/// app's digest of the old never passes for the new.
const VERSION: u32 = 1;

/// What the digest is of, ahead of the payload, so no other hash Claktory
/// makes of the same bytes can pass for a review.
const DOMAIN: &str = "claktory review v1\n";

/// One field the person read: its name on the card, whose words, and the
/// text as the agent will read it (redacted, before any escaping).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Field {
    pub name: &'static str,
    pub origin: Origin,
    pub text: String,
}

/// Something approving it does: the tool that does it and exactly what
/// it does, as resolved and kept (a grant's `Grant`), never the sentence
/// the card says it in, so a different target is another digest whatever
/// the sentence says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Effect {
    pub tool: String,
    pub target: serde_json::Value,
}

/// An artifact as the person reviews it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Reviewed {
    pub kind: &'static str,
    pub id: String,
    pub revision: u32,
    pub fields: Vec<Field>,
    pub effects: Vec<Effect>,
}

#[derive(Serialize)]
struct Encoded<'a> {
    v: u32,
    kind: &'a str,
    id: &'a str,
    revision: u32,
    fields: Vec<EncodedField<'a>>,
    effects: Vec<EncodedEffect<'a>>,
}

#[derive(Serialize)]
struct EncodedField<'a> {
    name: &'a str,
    origin: &'static str,
    by: &'a str,
    text: &'a str,
}

#[derive(Serialize)]
struct EncodedEffect<'a> {
    tool: &'a str,
    /// The target as canonical JSON: keys sorted, no spaces.
    target: String,
}

impl Reviewed {
    /// The bytes the person reviews: JSON with its keys in a fixed order,
    /// every string escaped as JSON escapes it, so no two artifacts encode
    /// alike.
    pub(crate) fn payload(&self) -> String {
        let fields = self
            .fields
            .iter()
            .map(|field| {
                let (origin, by) = kind_and_by(&field.origin);
                EncodedField { name: field.name, origin, by, text: &field.text }
            })
            .collect();
        let effects = self.effects.iter().map(|effect| EncodedEffect { tool: &effect.tool, target: canonical(&effect.target) }).collect();
        let encoded = Encoded { v: VERSION, kind: self.kind, id: &self.id, revision: self.revision, fields, effects };
        serde_json::to_string(&encoded).expect("strings and numbers encode")
    }

    /// The payload's SHA-256, in hex: what the app sends back as what it
    /// showed.
    pub(crate) fn digest(&self) -> String {
        let mut hash = Sha256::new();
        hash.update(DOMAIN.as_bytes());
        hash.update(self.payload().as_bytes());
        crate::encoding::hex(&hash.finalize())
    }

    /// Whether `reviewed`, the digest the person's app sent with their
    /// decision, is this payload's; compared in constant time.
    pub(crate) fn matches(&self, reviewed: &str) -> bool {
        crate::encoding::same(reviewed, &self.digest())
    }
}

/// `value` as JSON with every object's keys in order, whatever order it
/// was built or read in.
fn canonical(value: &serde_json::Value) -> String {
    use serde_json::Value;
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let fields: Vec<String> =
                keys.into_iter().map(|key| format!("{}:{}", Value::String(key.clone()), canonical(&map[key.as_str()]))).collect();
            format!("{{{}}}", fields.join(","))
        }
        Value::Array(items) => format!("[{}]", items.iter().map(canonical).collect::<Vec<_>>().join(",")),
        scalar => scalar.to_string(),
    }
}

fn kind_and_by(origin: &Origin) -> (&'static str, &str) {
    match origin {
        Origin::Person => ("person", ""),
        Origin::TestPerson => ("test_person", ""),
        Origin::Claktory => ("claktory", ""),
        Origin::Agent { id, .. } => ("agent", id),
        Origin::App { name } => ("app", name),
        Origin::Remote { from } => ("remote", from),
        Origin::External { what } => ("external", what),
        Origin::UnknownLegacy => ("unknown", ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proposal(text: &str) -> Reviewed {
        Reviewed {
            kind: "proposal",
            id: "P3".into(),
            revision: 2,
            fields: vec![Field { name: "text", origin: Origin::Agent { id: "sam".into(), name: "Sam".into() }, text: text.into() }],
            effects: vec![Effect {
                tool: "apps_set_access".into(),
                target: serde_json::json!({"kind": "app", "app": "charts", "version": "0.1.0"}),
            }],
        }
    }

    #[test]
    fn any_change_to_what_was_shown_is_another_digest() {
        let shown = proposal("Add a DNS record.");
        let same = proposal("Add a DNS record.");
        assert_eq!(shown.digest(), same.digest());
        let mut changes = vec![
            proposal("Add a DNS record.\u{200B}"),
            proposal("Add a DNS record. "),
            Reviewed { revision: 3, ..proposal("Add a DNS record.") },
            Reviewed { id: "P4".into(), ..proposal("Add a DNS record.") },
            Reviewed { kind: "secret_request", ..proposal("Add a DNS record.") },
            Reviewed { effects: Vec::new(), ..proposal("Add a DNS record.") },
        ];
        let mut by_another = proposal("Add a DNS record.");
        by_another.fields[0].origin = Origin::Agent { id: "ana".into(), name: "Sam".into() };
        changes.push(by_another);
        let mut as_claktory = proposal("Add a DNS record.");
        as_claktory.fields[0].origin = Origin::Claktory;
        changes.push(as_claktory);
        for changed in changes {
            assert_ne!(changed.digest(), shown.digest(), "{changed:?}");
        }
    }

    #[test]
    fn only_the_digest_of_what_was_shown_matches() {
        let shown = proposal("Add a DNS record.");
        assert!(shown.matches(&shown.digest()));
        assert!(!shown.matches(&proposal("Add a DNS record!").digest()));
        assert!(!shown.matches(&crate::encoding::hex(&Sha256::digest(shown.payload().as_bytes()))), "the bare payload's hash");
        assert!(!shown.matches(""));
    }

    #[test]
    fn a_grants_target_is_in_the_digest_whatever_order_its_keys_come_in() {
        let shown = proposal("Add a DNS record.");
        let reordered: serde_json::Value = serde_json::from_str(r#"{"version": "0.1.0", "app": "charts", "kind": "app"}"#).unwrap();
        let same =
            Reviewed { effects: vec![Effect { tool: "apps_set_access".into(), target: reordered }], ..proposal("Add a DNS record.") };
        assert_eq!(same.digest(), shown.digest());
        let other = serde_json::json!({"kind": "app", "app": "charts", "version": "0.2.0"});
        let changed = Reviewed { effects: vec![Effect { tool: "apps_set_access".into(), target: other }], ..proposal("Add a DNS record.") };
        assert_ne!(changed.digest(), shown.digest());
        let tool = Reviewed {
            effects: vec![Effect { tool: "apps_uninstall".into(), ..shown.effects[0].clone() }],
            ..proposal("Add a DNS record.")
        };
        assert_ne!(tool.digest(), shown.digest());
    }

    #[test]
    fn no_split_of_the_same_words_across_fields_encodes_alike() {
        let field = |name, text: &str| Field { name, origin: Origin::Agent { id: "sam".into(), name: "Sam".into() }, text: text.into() };
        let one = Reviewed { fields: vec![field("purpose", "a\",\"text\":\"b"), field("reason", "")], ..proposal("") };
        let two = Reviewed { fields: vec![field("purpose", "a"), field("reason", "b")], ..proposal("") };
        assert_ne!(one.payload(), two.payload());
        assert_ne!(one.digest(), two.digest());
    }
}
