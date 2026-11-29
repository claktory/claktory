//! `b64(payload) "." b64(signature)`: a payload, JSON, signed with its
//! label before it (a label of its own, ending in "\n"), over its bytes
//! exactly as sent, so nothing is canonicalized and a key never signs
//! something another format could read as its own.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

use crate::Key;

/// The longest signed text read.
pub const MAX_SIGNED: usize = 16 * 1024;

/// `payload` signed by `key` under `label`.
pub fn seal(label: &[u8], payload: &[u8], key: &SigningKey) -> String {
    let signature = key.sign(&[label, payload].concat());
    format!("{}.{}", B64.encode(payload), B64.encode(signature.to_bytes()))
}

/// The payload of `text` if `key` signed it under `label`.
pub fn open(label: &[u8], text: &str, key: &Key) -> Option<Vec<u8>> {
    open_up_to(label, text, key, MAX_SIGNED)
}

/// `open`, for a format that allows texts of up to `most` bytes.
pub fn open_up_to(label: &[u8], text: &str, key: &Key, most: usize) -> Option<Vec<u8>> {
    if text.len() > most {
        return None;
    }
    let (payload, signature) = text.split_once('.')?;
    let payload = B64.decode(payload).ok()?;
    let signature: [u8; 64] = B64.decode(signature).ok()?.try_into().ok()?;
    verify(label, &payload, &signature, key).then_some(payload)
}

/// Whether `signature` is `key`'s over `label` and `bytes`.
pub fn verify(label: &[u8], bytes: &[u8], signature: &[u8; 64], key: &Key) -> bool {
    let Ok(key) = VerifyingKey::from_bytes(&key.0) else { return false };
    key.verify_strict(&[label, bytes].concat(), &Signature::from_bytes(signature)).is_ok()
}

/// `key`'s signature over `label` and `bytes`.
pub fn sign(label: &[u8], bytes: &[u8], key: &SigningKey) -> [u8; 64] {
    key.sign(&[label, bytes].concat()).to_bytes()
}

/// The public half of `key`.
pub fn public(key: &SigningKey) -> Key {
    Key(key.verifying_key().to_bytes())
}
