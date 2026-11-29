//! Documents: what a publisher's key (an organization's) tells the
//! Claktories that follow it, one topic for one scope at a time, as
//! `b64(payload) "." b64(signature)` under "claktory feed doc v1\n".
//!
//! A document replaces the one before it of the same topic and scope, and
//! only a higher `version` does: the version is one counter for everything
//! the publisher signs, so a removal is never overtaken by an older
//! document arriving late.

use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};

use crate::signed::{open_up_to, seal};
use crate::{Key, Place};

const LABEL: &[u8] = b"claktory feed doc v1\n";

/// The longest document read, as signed text.
pub const MAX_DOCUMENT: usize = 1024 * 1024;

/// Who a document is for: every Claktory that follows the publisher, or
/// one place.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    Everyone,
    Place(Place),
}

impl std::fmt::Display for Scope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Scope::Everyone => f.write_str("*"),
            Scope::Place(place) => place.fmt(f),
        }
    }
}

impl std::str::FromStr for Scope {
    type Err = crate::Malformed;

    fn from_str(text: &str) -> Result<Scope, crate::Malformed> {
        if text == "*" { Ok(Scope::Everyone) } else { text.parse().map(Scope::Place) }
    }
}

impl Serialize for Scope {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Scope {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Scope, D::Error> {
        String::deserialize(deserializer)?.parse().map_err(|_| serde::de::Error::custom("not a scope"))
    }
}

/// One document, as its publisher signed it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub v: u32,
    /// The publisher's key (base64url).
    pub org: String,
    pub topic: String,
    pub scope: Scope,
    pub version: u64,
    pub iat: i64,
    pub body: serde_json::Value,
}

impl Document {
    /// Signed by `publisher`, whose key it names.
    pub fn seal(&self, publisher: &SigningKey) -> String {
        seal(LABEL, &serde_json::to_vec(self).unwrap_or_default(), publisher)
    }

    /// `text` as a document if `publisher` signed it and it names
    /// `publisher` as its own.
    pub fn open(text: &str, publisher: &Key) -> Option<Document> {
        let payload = open_up_to(LABEL, text, publisher, MAX_DOCUMENT)?;
        let document: Document = serde_json::from_slice(&payload).ok()?;
        let topic_ok = !document.topic.is_empty()
            && document.topic.len() <= 32
            && document.topic.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'_');
        (document.v == 1 && document.org == publisher.b64() && topic_ok && document.version > 0).then_some(document)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signed::public;

    fn document(scope: Scope) -> Document {
        Document {
            v: 1,
            org: public(&SigningKey::from_bytes(&[7; 32])).b64(),
            topic: "grants".into(),
            scope,
            version: 412,
            iat: 1_795_183_320,
            body: serde_json::json!({"grants": []}),
        }
    }

    #[test]
    fn a_document_reads_back_only_with_its_publishers_key() {
        let org = SigningKey::from_bytes(&[7; 32]);
        let here: Place = format!("claktory:{}", Key([1; 32]).hex()).parse().unwrap();
        for scope in [Scope::Everyone, Scope::Place(here)] {
            let text = document(scope.clone()).seal(&org);
            assert_eq!(Document::open(&text, &public(&org)), Some(document(scope.clone())));
            let other = SigningKey::from_bytes(&[8; 32]);
            assert_eq!(Document::open(&text, &public(&other)), None, "another publisher");
        }
        let naming_another = Document { org: Key([9; 32]).b64(), ..document(Scope::Everyone) }.seal(&org);
        assert_eq!(Document::open(&naming_another, &public(&org)), None, "it names another publisher");
        let as_a_pass = crate::signed::seal(b"claktory device pass v1\n", &serde_json::to_vec(&document(Scope::Everyone)).unwrap(), &org);
        assert_eq!(Document::open(&as_a_pass, &public(&org)), None, "signed as something else");
    }
}
