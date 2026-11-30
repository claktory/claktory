//! The formats links between Claktories share, for factoryd, the app, the
//! QA tools and the services a Claktory is given (a relay, a lookup).
//!
//! - [`Principal`]: who asks to do something, as a string that reads back
//!   to itself: `<kind>:<subject>@<issuer>`, the issuer after the last `@`.
//! - [`Place`]: where a grant applies: an organization, a Claktory, an app
//!   in it, a piece of that app. A grant on a place covers every place
//!   under it.
//! - [`credentials`]: a device's pass and an agent's certificate, which
//!   show that a key speaks for a principal.
//! - [`envelope`]: requests between Claktories, signed by the identity
//!   asking, and their responses, signed by the Claktory that served them.
//! - [`document`]: what a publisher (an organization) tells the
//!   Claktories that follow it, each document signed by its key.
//! - [`deploy`]: the token a member Claktory's first pull shows, signed
//!   by the organization's key.
//! - [`door`]: what a link answers, a door's tickets, and the lists an
//!   organization pushes to its door, signed by its key.
//! - [`seal`]: answers sealed to a key the device named in its request,
//!   so the Claktory that carries them can't read them.

pub mod credentials;
pub mod deploy;
pub mod document;
pub mod door;
pub mod envelope;
mod place;
mod principal;
pub mod seal;
pub mod signed;

pub use place::{Place, room_id};
pub use principal::{Issuer, Principal};

/// The longest principal or place, as a string.
pub const MAX_LEN: usize = 512;

/// An Ed25519 public key: an organization's, or an endpoint's (an iroh
/// endpoint id).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key(pub [u8; 32]);

impl Key {
    /// As an endpoint id is written: 64 lower-case hex characters.
    pub fn hex(&self) -> String {
        self.0.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// As an organization's key is written: base64url without padding.
    pub fn b64(&self) -> String {
        use base64::Engine;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(self.0)
    }

    /// From 64 lower-case hex characters, and nothing else.
    pub fn from_hex(text: &str) -> Option<Key> {
        if text.len() != 64 || !text.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) {
            return None;
        }
        let mut key = [0_u8; 32];
        for (index, byte) in key.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
        }
        Some(Key(key))
    }

    /// From base64url without padding: exactly 43 characters, read back to
    /// themselves (so no two strings name one key).
    pub fn from_b64(text: &str) -> Option<Key> {
        use base64::Engine;
        if text.len() != 43 {
            return None;
        }
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(text).ok()?;
        let key = Key(bytes.try_into().ok()?);
        (key.b64() == text).then_some(key)
    }
}

/// Why a principal or a place didn't read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Malformed(pub &'static str);

impl std::fmt::Display for Malformed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Malformed {}
