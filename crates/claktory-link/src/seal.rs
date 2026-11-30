//! Sealed answers: a device that has its requests carried by its own
//! Claktory names, in the request it signs, a key made fresh for that
//! request (`seal` in its header), and the Claktory it asks seals each
//! answer's body, and each frame of a stream it opened, to that key, so
//! the carrier can't read them.
//!
//! HPKE (RFC 9180) single-shot base mode: DHKEM(X25519, HKDF-SHA256),
//! HKDF-SHA256, AES-256-GCM, a fresh ephemeral key for each answer and each
//! frame. `info` binds each to its request and its place in the stream:
//! "claktory link seal v1\n" ‖ request id ‖ "\n" ‖ u64be(frame number), the
//! opening answer being frame 0, so a frame repeated, skipped or moved to
//! another request doesn't open. Sealed bytes are the encapsulated key (32
//! bytes) and then the ciphertext.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hpke_rs::hpke_types::{AeadAlgorithm, KdfAlgorithm, KemAlgorithm};
use hpke_rs::libcrux::HpkeLibcrux;
use hpke_rs::{Hpke, HpkePrivateKey, HpkePublicKey, Mode};

const INFO: &[u8] = b"claktory link seal v1\n";
/// An X25519 key, and the encapsulated key that starts sealed bytes.
const KEY_LEN: usize = 32;

fn hpke() -> Hpke<HpkeLibcrux> {
    Hpke::new(Mode::Base, KemAlgorithm::DhKem25519, KdfAlgorithm::HkdfSha256, AeadAlgorithm::Aes256Gcm)
}

fn info(request_id: &str, frame: u64) -> Vec<u8> {
    let mut info = Vec::with_capacity(INFO.len() + request_id.len() + 9);
    info.extend_from_slice(INFO);
    info.extend_from_slice(request_id.as_bytes());
    info.push(b'\n');
    info.extend_from_slice(&frame.to_be_bytes());
    info
}

/// Why sealing or opening failed. Opening says nothing more: anything that
/// isn't this frame of this request, sealed to this key, reads the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SealError {
    /// The key named isn't an X25519 public key.
    BadKey,
    /// It didn't open.
    Unopened,
}

impl std::fmt::Display for SealError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            SealError::BadKey => "that isn't a key answers can be sealed to",
            SealError::Unopened => "it didn't open",
        })
    }
}

/// A key made for one request: the device keeps it to open what comes
/// back, and names its public half in the request.
pub struct SealKey {
    secret: HpkePrivateKey,
    public: Vec<u8>,
}

impl SealKey {
    /// A new key, from the system's randomness.
    pub fn new() -> Result<SealKey, SealError> {
        let (secret, public) = hpke().generate_key_pair().map_err(|_| SealError::BadKey)?.into_keys();
        Ok(SealKey { secret, public: public.as_slice().to_vec() })
    }

    /// Its public half, base64url, as a request's `seal` names it.
    pub fn public_b64(&self) -> String {
        URL_SAFE_NO_PAD.encode(&self.public)
    }

    /// Opens frame `frame` of the answers to `request_id`.
    pub fn open(&self, request_id: &str, frame: u64, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
        if sealed.len() < KEY_LEN {
            return Err(SealError::Unopened);
        }
        let (enc, ciphertext) = sealed.split_at(KEY_LEN);
        hpke().open(enc, &self.secret, &info(request_id, frame), b"", ciphertext, None, None, None).map_err(|_| SealError::Unopened)
    }
}

/// Whether `key` (base64url, as a request's `seal` names it) is a key
/// answers can be sealed to.
pub fn plain_key(key: &str) -> bool {
    URL_SAFE_NO_PAD.decode(key).is_ok_and(|bytes| bytes.len() == KEY_LEN)
}

/// Seals frame `frame` of the answers to `request_id` to `key` (base64url).
pub fn seal(key: &str, request_id: &str, frame: u64, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
    let key = URL_SAFE_NO_PAD.decode(key).ok().filter(|key| key.len() == KEY_LEN).ok_or(SealError::BadKey)?;
    let (mut sealed, ciphertext) =
        hpke().seal(&HpkePublicKey::new(key), &info(request_id, frame), b"", plaintext, None, None, None).map_err(|_| SealError::BadKey)?;
    sealed.extend_from_slice(&ciphertext);
    Ok(sealed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_that_frame_of_that_request_opens_and_only_with_its_key() {
        let key = SealKey::new().unwrap();
        let sealed = seal(&key.public_b64(), "req-1", 0, b"the answer").unwrap();
        assert_eq!(key.open("req-1", 0, &sealed).unwrap(), b"the answer");
        assert!(!sealed.windows(10).any(|window| window == b"the answer"), "the carrier sees none of it");
        assert_eq!(key.open("req-1", 1, &sealed), Err(SealError::Unopened), "another frame's place");
        assert_eq!(key.open("req-2", 0, &sealed), Err(SealError::Unopened), "another request's");
        assert_eq!(SealKey::new().unwrap().open("req-1", 0, &sealed), Err(SealError::Unopened), "another key");
        let mut changed = sealed.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert_eq!(key.open("req-1", 0, &changed), Err(SealError::Unopened), "a byte changed");
        assert_ne!(seal(&key.public_b64(), "req-1", 0, b"the answer").unwrap(), sealed, "a fresh ephemeral key each time");
        assert_eq!(seal("not a key", "req-1", 0, b"x"), Err(SealError::BadKey));
        assert!(plain_key(&key.public_b64()) && !plain_key("abc"));
    }
}
