//! Google's proof of who signs in: an OpenID Connect ID token (a JWT,
//! RS256), checked here against Google's published keys, never taken from
//! anyone's word.
//!
//! What a token must be: signed by one of the issuer's current keys; from
//! the issuer; for one of the organization's client ids alone (`aud`, and
//! `azp` when it's named); fresh; for this device's sign-in (`nonce`);
//! with a verified email; and used once (its `jti`, or its hash, kept
//! until it expires).

use std::collections::HashMap;
use std::sync::Mutex;

use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::locking::lock;

const GOOGLE_ISSUERS: [&str; 2] = ["https://accounts.google.com", "accounts.google.com"];
const GOOGLE_KEYS: &str = "https://www.googleapis.com/oauth2/v3/certs";
/// How long the issuer's keys are taken without asking again, and how
/// soon after asking it's asked again for a key it didn't have.
const KEYS_KEPT: i64 = 3600;
const KEYS_ASKED_AGAIN: i64 = 60;
/// How long fetching the issuer's keys may take.
const FETCH_PATIENCE: std::time::Duration = std::time::Duration::from_secs(5);
/// The clock difference allowed with the issuer.
const SKEW: i64 = 60;
/// The longest token read.
const MAX_TOKEN: usize = 16 * 1024;

/// Who the token says signed in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proof {
    /// Lower-cased.
    pub email: String,
    pub sub: String,
    /// The Google Workspace domain the account belongs to, if any.
    pub hd: Option<String>,
}

/// RSA public keys by `kid`: (n, e).
type Keys = HashMap<String, (Vec<u8>, Vec<u8>)>;

/// The issuer's keys as last fetched: when they were, and when they were
/// last asked for, which a failed fetch changes and the keys' age doesn't.
#[derive(Debug, Default)]
struct Fetched {
    keys: Keys,
    fetched: i64,
    asked: i64,
}

impl Fetched {
    /// `kid`'s key while the keys are fresh; None past `KEYS_KEPT` without
    /// a fetch that worked, whatever else happened.
    fn key(&self, kid: &str, now: i64) -> Option<(Vec<u8>, Vec<u8>)> {
        (now - self.fetched < KEYS_KEPT).then(|| self.keys.get(kid).cloned()).flatten()
    }
}

/// Whose tokens are taken, and its keys.
#[derive(Clone, Debug)]
enum Issuer {
    Google,
    /// Tests: an issuer with its keys given.
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    Given {
        iss: String,
        keys: HashMap<String, (Vec<u8>, Vec<u8>)>,
    },
}

/// The issuer's keys as last fetched, and the tokens used.
#[derive(Debug)]
pub(crate) struct State {
    issuer: Mutex<Issuer>,
    /// kid → (n, e), and when they were fetched.
    keys: Mutex<Fetched>,
    /// Tokens used, until each expires.
    used: Mutex<HashMap<String, i64>>,
    /// Held while the keys are fetched: one fetch at a time.
    fetching: tokio::sync::Mutex<()>,
}

impl Default for State {
    fn default() -> State {
        State { issuer: Mutex::new(Issuer::Google), keys: Mutex::default(), used: Mutex::default(), fetching: tokio::sync::Mutex::new(()) }
    }
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Flag {
    Bool(bool),
    Text(String),
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    aud: Audience,
    #[serde(default)]
    azp: Option<String>,
    exp: i64,
    iat: i64,
    sub: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    email_verified: Option<Flag>,
    #[serde(default)]
    hd: Option<String>,
    #[serde(default)]
    nonce: Option<String>,
    #[serde(default)]
    jti: Option<String>,
}

#[derive(Deserialize)]
struct Jwks {
    keys: Vec<Jwk>,
}

#[derive(Deserialize)]
struct Jwk {
    kid: String,
    #[serde(default)]
    kty: String,
    #[serde(default)]
    n: String,
    #[serde(default)]
    e: String,
}

fn parse_keys(jwks: &serde_json::Value) -> Keys {
    let Ok(jwks) = serde_json::from_value::<Jwks>(jwks.clone()) else { return HashMap::new() };
    jwks.keys
        .into_iter()
        .filter(|key| key.kty == "RSA")
        .filter_map(|key| Some((key.kid, (B64.decode(&key.n).ok()?, B64.decode(&key.e).ok()?))))
        .collect()
}

impl State {
    /// The key `kid`, fetching the issuer's keys when they're old or it
    /// doesn't know `kid` (at most once a minute).
    async fn key(&self, kid: &str, now: i64) -> Option<(Vec<u8>, Vec<u8>)> {
        let issuer = lock(&self.issuer).clone();
        if let Issuer::Given { keys, .. } = issuer {
            return keys.get(kid).cloned();
        }
        // Known now, or asked lately enough not to ask again.
        let known = || {
            let fetched = lock(&self.keys);
            match fetched.key(kid, now) {
                Some(key) => Some(Some(key)),
                None if now - fetched.asked < KEYS_ASKED_AGAIN => Some(None),
                None => None,
            }
        };
        if let Some(known) = known() {
            return known;
        }
        let _fetching = self.fetching.lock().await;
        // Fetched meanwhile by the one before.
        if let Some(known) = known() {
            return known;
        }
        let fetched = async {
            let client = reqwest::Client::builder().timeout(FETCH_PATIENCE).build()?;
            client.get(GOOGLE_KEYS).send().await?.error_for_status()?.json::<serde_json::Value>().await
        }
        .await;
        let fetched = match fetched {
            Ok(jwks) => parse_keys(&jwks),
            Err(error) => {
                tracing::warn!(%error, "couldn't fetch Google's keys");
                HashMap::new()
            }
        };
        let mut known = lock(&self.keys);
        known.asked = now;
        if !fetched.is_empty() {
            *known = Fetched { keys: fetched, fetched: now, asked: now };
        }
        known.key(kid, now)
    }

    fn issued_by(&self, iss: &str) -> bool {
        match &*lock(&self.issuer) {
            Issuer::Google => GOOGLE_ISSUERS.contains(&iss),
            Issuer::Given { iss: given, .. } => given == iss,
        }
    }

    /// Who `token` proves signed in, for one of `client_ids`, with
    /// `nonce`, at `now`; or why not (a response code). A token that
    /// passes is used up.
    pub(crate) async fn check(&self, token: &str, client_ids: &[String], nonce: &str, now: i64) -> Result<Proof, &'static str> {
        if token.len() > MAX_TOKEN {
            return Err("bad_proof");
        }
        let mut parts = token.split('.');
        let (Some(header), Some(claims), Some(signature), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
            return Err("bad_proof");
        };
        let header: Header = B64.decode(header).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).ok_or("bad_proof")?;
        if header.alg != "RS256" {
            return Err("bad_proof");
        }
        let (n, e) = self.key(&header.kid, now).await.ok_or("bad_proof")?;
        let signature = B64.decode(signature).map_err(|_| "bad_proof")?;
        let signed = &token[..header_and_claims_len(token)];
        RsaPublicKeyComponents { n: n.as_slice(), e: e.as_slice() }
            .verify(&RSA_PKCS1_2048_8192_SHA256, signed.as_bytes(), &signature)
            .map_err(|_| "bad_proof")?;
        let claims: Claims = B64.decode(claims).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).ok_or("bad_proof")?;
        if !self.issued_by(&claims.iss) || !for_us_alone(&claims, client_ids) {
            return Err("bad_proof");
        }
        if claims.exp < now - SKEW || claims.iat > now + SKEW {
            return Err("stale_proof");
        }
        if claims.nonce.as_deref() != Some(nonce) {
            return Err("bad_proof");
        }
        let verified = matches!(claims.email_verified, Some(Flag::Bool(true)))
            || matches!(&claims.email_verified, Some(Flag::Text(text)) if text == "true");
        if !verified || claims.email.is_empty() || claims.sub.is_empty() {
            return Err("unverified_email");
        }
        let once =
            claims.jti.clone().unwrap_or_else(|| Sha256::digest(token.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect());
        {
            let mut used = lock(&self.used);
            used.retain(|_, until| *until >= now - SKEW);
            if used.contains_key(&once) {
                return Err("used_proof");
            }
            used.insert(once, claims.exp);
        }
        Ok(Proof { email: claims.email.to_ascii_lowercase(), sub: claims.sub, hd: claims.hd.map(|hd| hd.to_ascii_lowercase()) })
    }

    /// Tests: takes tokens from `iss`, signed by `jwks`' keys, in place of
    /// Google's.
    #[cfg(feature = "test-hooks")]
    pub(crate) fn trust_issuer(&self, iss: &str, jwks: &serde_json::Value) {
        *lock(&self.issuer) = Issuer::Given { iss: iss.to_owned(), keys: parse_keys(jwks) };
    }
}

/// Whether a token was made for one of `client_ids` and no one else: one
/// audience, one of them, and the party it was issued to, when named,
/// one of them too, so a token Google made for another client of the same
/// project, naming ours only as an audience, proves nothing here.
fn for_us_alone(claims: &Claims, client_ids: &[String]) -> bool {
    let aud = match &claims.aud {
        Audience::One(one) => one,
        Audience::Many(many) => match many.as_slice() {
            [one] => one,
            _ => return false,
        },
    };
    client_ids.contains(aud) && claims.azp.as_ref().is_none_or(|azp| client_ids.contains(azp))
}

/// How long the signed part of `token` (header and claims) is.
fn header_and_claims_len(token: &str) -> usize {
    token.rfind('.').unwrap_or(0)
}

/// The nonce a device's sign-in carries, binding its token to the
/// organization, the device's endpoint and the device's salt.
pub fn enroll_nonce(org: &claktory_link::Key, device: &claktory_link::Key, salt: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"claktory enroll nonce v1\n");
    hash.update(org.b64().as_bytes());
    hash.update(b"\n");
    hash.update(device.hex().as_bytes());
    hash.update(b"\n");
    hash.update(salt.as_bytes());
    B64.encode(hash.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_count_only_while_fresh_from_a_fetch_that_worked() {
        let key = (vec![1], vec![3]);
        let mut fetched = Fetched { keys: HashMap::from([("k1".to_owned(), key.clone())]), fetched: 1000, asked: 1000 };
        assert_eq!(fetched.key("k1", 1000 + KEYS_KEPT - 1), Some(key));
        fetched.asked = 1000 + KEYS_KEPT - 1;
        assert_eq!(fetched.key("k1", 1000 + KEYS_KEPT), None, "a failed fetch since doesn't keep them fresh");
        assert_eq!(Fetched::default().key("k1", 0), None);
    }
}
