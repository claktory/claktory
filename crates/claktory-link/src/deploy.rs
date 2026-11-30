//! A deploy token: what lets a member Claktory, deployed with a bootstrap
//! file, make its first pull from the org Claktory with the key it made
//! itself at its first start, which the deployer never knows. The org
//! Claktory makes it, signed by the organization's key, for one Claktory
//! (its name) and one day; it takes it once, and from the first key that
//! shows it. It also says what that Claktory is to be: a member, or the
//! organization's chat Claktory.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};

use crate::{Key, signed};

/// What the organization's signature on a deploy token covers first.
pub const LABEL: &[u8] = b"claktory deploy token v1\n";
/// How long a deploy token is good for, from when it's made.
pub const LIFETIME_SECS: i64 = 24 * 60 * 60;
/// The most of a signed deploy token read.
pub const MOST: usize = 4 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeployToken {
    pub v: u32,
    /// The organization's key, base64url.
    pub org: String,
    /// The Claktory it deploys, as the directory will name it.
    pub name: String,
    /// What that Claktory is to be.
    #[serde(default)]
    pub role: Deploys,
    /// 16 random bytes, base64url: which token it is.
    pub token: String,
    /// Unix seconds after which it's no good.
    pub exp: i64,
}

/// What a deployed Claktory is to be in its organization.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Deploys {
    #[default]
    Member,
    /// The organization's chat Claktory, which hosts its rooms: at most
    /// one.
    Chat,
}

impl DeployToken {
    /// A new one for `org`, naming `name` as `role`, good from `now` for
    /// [`LIFETIME_SECS`]: `random` must be fresh random bytes.
    pub fn new(org: &Key, name: &str, role: Deploys, now: i64, random: [u8; 16]) -> DeployToken {
        DeployToken { v: 1, org: org.b64(), name: name.to_owned(), role, token: B64.encode(random), exp: now + LIFETIME_SECS }
    }

    /// Signed by the organization's `key`.
    pub fn sign(&self, key: &SigningKey) -> String {
        signed::seal(LABEL, &serde_json::to_vec(self).unwrap_or_default(), key)
    }

    /// The token `text` holds, if the organization's key `org` signed it,
    /// as version 1, for `org`, and it isn't past its time at `now`. Whether
    /// it was already taken is the org Claktory's to check.
    pub fn open(text: &str, org: &Key, now: i64) -> Option<DeployToken> {
        let payload = signed::open_up_to(LABEL, text, org, MOST)?;
        let token: DeployToken = serde_json::from_slice(&payload).ok()?;
        (token.v == 1 && token.org == org.b64() && now <= token.exp && B64.decode(&token.token).is_ok_and(|random| random.len() == 16))
            .then_some(token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(byte: u8) -> SigningKey {
        SigningKey::from_bytes(&[byte; 32])
    }

    #[test]
    fn a_deploy_token_opens_only_with_its_organizations_key_and_within_its_day() {
        let org = key(1);
        let public = signed::public(&org);
        let made = DeployToken::new(&public, "Ana's Claktory", Deploys::Member, 1_000, [7; 16]);
        let text = made.sign(&org);
        assert_eq!(DeployToken::open(&text, &public, 1_000), Some(made.clone()));
        assert_eq!(DeployToken::open(&text, &public, 1_000 + LIFETIME_SECS), Some(made.clone()), "its last second");
        assert_eq!(DeployToken::open(&text, &public, 1_001 + LIFETIME_SECS), None, "a day later");
        assert_eq!(DeployToken::open(&text, &signed::public(&key(2)), 1_000), None, "another organization's key");

        let other = key(2);
        let for_another = DeployToken { org: signed::public(&other).b64(), ..made.clone() }.sign(&org);
        assert_eq!(DeployToken::open(&for_another, &public, 1_000), None, "signed by the key, naming another organization");
        let newer = DeployToken { v: 2, ..made.clone() }.sign(&org);
        assert_eq!(DeployToken::open(&newer, &public, 1_000), None, "a newer version");
        let short = DeployToken { token: B64.encode([0_u8; 8]), ..made.clone() }.sign(&org);
        assert_eq!(DeployToken::open(&short, &public, 1_000), None, "not 16 random bytes");
        let mut changed = text.clone();
        changed.replace_range(0..1, if text.starts_with('A') { "B" } else { "A" });
        assert_eq!(DeployToken::open(&changed, &public, 1_000), None, "changed after signing");
        let chat = DeployToken { role: Deploys::Chat, ..made.clone() };
        let signed_chat = chat.sign(&org);
        assert_eq!(
            DeployToken::open(&signed_chat, &public, 1_000).map(|token| token.role),
            Some(Deploys::Chat),
            "the role is signed with it"
        );
    }
}
