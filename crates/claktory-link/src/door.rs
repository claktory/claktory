//! The door (interface 06 §B–§C), formats and signing only: what a link
//! answers, a door ticket's request and answer, the organization's lists
//! pushed to the door (`POST <door>v1/lists`) and what the door answers,
//! and the signature on a push; and where a device may go, the
//! organization's signed places for it, sealed to that device, which the
//! door serves (`POST <door>v1/reach`) and the org Claktory answers too.
//! The door's own rules (who's admitted, what a seat is, how old a push it
//! takes) are the door's, not here.
//!
//! Two of these shapes are also read in Dart, by the app, and a change to
//! either changes both: [`LinkAnswer`] (`LinkAnswer` in
//! `app/lib/org/identity.dart`) and the ticket's request and answer
//! ([`TicketRequest`], [`TicketAnswer`], [`Refusal`]; `doorTicket` in
//! `app/lib/org/enroll.dart`).

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ed25519_dalek::{SigningKey, VerifyingKey};
use hpke_rs::hpke_types::{AeadAlgorithm, KdfAlgorithm, KemAlgorithm};
use hpke_rs::libcrux::HpkeLibcrux;
use hpke_rs::{Hpke, HpkePrivateKey, HpkePublicKey, Mode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::Digest as _;
use zeroize::Zeroizing;

use crate::Key;
use crate::credentials::DevicePass;
use crate::signed;

/// What a link is asked for, as `Accept`, to get a [`LinkAnswer`] rather
/// than a page.
pub const LINK_ANSWER_TYPE: &str = "application/vnd.claktory.door+json";
/// Where a ticket is asked for, under the door's URL.
pub const TICKET_PATH: &str = "v1/ticket";
/// Where the lists go, under the door's URL.
pub const LISTS_PATH: &str = "v1/lists";
/// Where a device asks for its signed places, under the door's URL.
pub const REACH_PATH: &str = "v1/reach";

/// The most of any answer read (a link's, a ticket's, the lists'): the
/// other side is untrusted.
pub const MOST_ANSWER: usize = 64 * 1024;
/// The most notices taken from one answer, and the most characters of
/// each (and of a refusal's `message`).
pub const MOST_NOTICES: usize = 20;
pub const MOST_NOTICE_CHARS: usize = 1000;
/// The most Claktories one device's places name, and the most characters
/// of each one's name: so its places, signed and sealed, stay within
/// [`MOST_SEALED_PLACES`] whatever the names hold.
pub const MOST_PLACES: usize = 256;
pub const MOST_PLACE_NAME_CHARS: usize = 64;
/// The most of a device's sealed places read, and of a reach answer
/// beyond them.
pub const MOST_SEALED_PLACES: usize = 256 * 1024;

/// The headers that sign a push: the organization's key (base64url), the
/// time (Unix seconds) and the signature (base64url).
pub const ORG_HEADER: &str = "Claktory-Org";
pub const TIME_HEADER: &str = "Claktory-Time";
pub const SIGNATURE_HEADER: &str = "Claktory-Signature";
/// A push's body digest, lower-case hex SHA-256: what its signature
/// covers, sent ahead of the body so the door can check the signature
/// before it reads the body.
pub const DIGEST_HEADER: &str = "Claktory-Content-Sha256";
/// The header naming the device's endpoint (hex) that signs a reach
/// request, in place of [`ORG_HEADER`].
pub const ENDPOINT_HEADER: &str = "Claktory-Endpoint";

/// What a push's signature covers first, before its method, path, time and
/// the hex SHA-256 of its body, each on a line of its own.
const REQUEST_LABEL: &[u8] = b"claktory door request v1\n";
/// The same for a reach request, signed by the device.
const REACH_LABEL: &[u8] = b"claktory door reach v1\n";
/// What the organization's signature on a device's places covers first.
pub const PLACES_LABEL: &[u8] = b"claktory places v1\n";
/// What a member's statement on relay connect covers first (06 §C, S-1b),
/// before the relay URL, the organization's key and the time, each on a
/// line of its own.
const MEMBER_LABEL: &[u8] = b"claktory door member v1\n";
/// The `Authorization` scheme of a member's statement.
pub const MEMBER_SCHEME: &str = "Claktory-Org";

/// What a member's statements to `relay` (as written) for `org` say, apart
/// from when: the same for every statement it makes there, and different
/// for any other relay or organization. The relay config's tag, so one
/// built again unchanged is the same config.
pub fn member_tag(relay: &str, org: &Key) -> String {
    format!("{MEMBER_SCHEME} {} {relay}", org.b64())
}

/// Whether an organization's Claktories and devices may use the relay at
/// `relay`: over https, or over plain http only to an IP address of this
/// machine itself written as one (127.0.0.0/8, ::1), since that never
/// leaves it and a statement made for it holds for no other relay. Never
/// to a name (localhost included), an IPv4-mapped address, 0.0.0.0 or
/// [::], nor at a URL naming a user. factoryd and the app both ask this.
pub fn org_relay_allowed(relay: &url::Url) -> bool {
    if !relay.username().is_empty() || relay.password().is_some() {
        return false;
    }
    match relay.scheme() {
        "https" => true,
        "http" => match relay.host() {
            Some(url::Host::Ipv4(address)) => address.is_loopback(),
            Some(url::Host::Ipv6(address)) => address.is_loopback(),
            _ => false,
        },
        _ => false,
    }
}
/// What a seal of places to a device binds first, before the device's
/// endpoint (hex), as HPKE's `info`. Nothing else seals to an endpoint's
/// key under this label.
const SEAL_LABEL: &[u8] = b"claktory places seal v1\n";

/// The `error` a door refuses with. Clients act on these, never on the
/// `message`.
pub mod error {
    pub const BAD_REQUEST: &str = "bad_request";
    pub const NOT_ADMITTED: &str = "not_admitted";
    pub const NO_SEAT: &str = "no_seat";
    pub const RATE_LIMITED: &str = "rate_limited";
    /// The door's claim was used with another organization's key.
    pub const CLAIMED: &str = "claimed";
    /// The door's claim is past the lifetime its provider gives it, unused.
    pub const CLAIM_EXPIRED: &str = "claim_expired";
    /// The push's version is below the door's.
    pub const STALE: &str = "stale";
    /// A reach request from a key with no places at the door.
    pub const UNKNOWN: &str = "unknown";
}

/// `bytes` as `T`, if they're within [`MOST_ANSWER`] and read as one.
fn bounded<T: DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    if bytes.len() > MOST_ANSWER {
        return None;
    }
    serde_json::from_slice(bytes).ok()
}

/// `text` cut to [`MOST_NOTICE_CHARS`] characters.
fn cut(text: String) -> String {
    if text.chars().count() <= MOST_NOTICE_CHARS { text } else { text.chars().take(MOST_NOTICE_CHARS).collect() }
}

/// What a link answers (06 §B, with 11 §2's additions): where the
/// organization is reached. Only `v` 1 reads; every other field may be
/// missing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkAnswer {
    pub v: u32,
    #[serde(default)]
    pub relays: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lookup: Option<String>,
    /// None: no door, an organization reached only on its own network.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub door: Option<String>,
    /// The organization's key, base64url.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org: Option<String>,
    /// The org Claktory's endpoint, hex: where devices enroll.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enroll: Option<String>,
    /// The organization's name and the domain it names for its people: the
    /// link's own claims, which only the link's host vouches for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    /// Google client ids by what a platform presents: `apple`,
    /// `android_web`, `desktop`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub google: BTreeMap<String, String>,
}

impl LinkAnswer {
    /// A link's answer, from its bytes; None past [`MOST_ANSWER`], or when
    /// it isn't version 1.
    pub fn parse(bytes: &[u8]) -> Option<LinkAnswer> {
        bounded::<LinkAnswer>(bytes).filter(|answer| answer.v == 1)
    }
}

/// `POST <door>v1/ticket`: a Google proof, for a ticket bound to an
/// endpoint: a device enrolling, or an outsider's Claktory reaching one
/// member for a pipe (`outsider`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketRequest {
    pub id_token: String,
    /// The endpoint asking, hex: the key the ticket is bound to.
    pub endpoint: String,
    /// The salt the Google nonce was made with, base64url.
    pub nonce_salt: String,
    /// For an outsider: the member and the pending pipe its proof was made
    /// for. None for a device enrolling, and when either is missing.
    #[serde(flatten, default, skip_serializing_if = "Option::is_none")]
    pub outsider: Option<ForMember>,
}

/// What an outsider's proof binds besides its own endpoint: the member it
/// may reach (hex) and the pending pipe's id there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForMember {
    pub member: String,
    pub pipe: String,
}

impl std::fmt::Debug for TicketRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TicketRequest").field("endpoint", &self.endpoint).field("outsider", &self.outsider).finish_non_exhaustive()
    }
}

/// A ticket: shown to the door's relay (`Authorization: Bearer <ticket>`)
/// by the endpoint it's bound to, for packets to and from `targets` alone,
/// until `expires_at` (Unix seconds).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketAnswer {
    pub ticket: String,
    pub expires_at: u64,
    pub targets: Vec<String>,
}

impl TicketAnswer {
    /// A ticket from the door's answer; None past [`MOST_ANSWER`].
    pub fn parse(bytes: &[u8]) -> Option<TicketAnswer> {
        bounded(bytes)
    }
}

impl std::fmt::Debug for TicketAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TicketAnswer").field("expires_at", &self.expires_at).field("targets", &self.targets).finish_non_exhaustive()
    }
}

/// A door's refusal: its [`error`] code, and text for the person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    pub error: String,
    #[serde(default)]
    pub message: String,
}

impl Refusal {
    /// A refusal from the door's answer, its message cut to
    /// [`MOST_NOTICE_CHARS`]; None past [`MOST_ANSWER`].
    pub fn parse(bytes: &[u8]) -> Option<Refusal> {
        bounded::<Refusal>(bytes).map(|refusal| Refusal { message: cut(refusal.message), ..refusal })
    }
}

/// Who may come in, as the door takes it: every field, every push.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lists {
    /// Admitted with no ticket, and reaching each other: the
    /// organization's Claktories and its people's devices; hex. Never an
    /// outsider's key.
    pub endpoints: BTreeSet<String>,
    /// The org Claktory, which devices enroll with; hex.
    pub enroll: Vec<String>,
    /// Whom a ticket is given to at a first sign-in.
    pub admission: Admission,
    /// Whom each member lets in from outside for a pipe: a ticket for an
    /// outsider is checked against its member's entry alone.
    pub outsiders: Vec<Outsiders>,
    /// Outsiders' Claktories let in with no ticket (hex), each only to and
    /// from its members (hex).
    pub outsider_targets: BTreeMap<String, Vec<String>>,
    /// Each admitted device's [`Places`], signed and sealed to it
    /// ([`seal`]), by its endpoint (hex), for the door to serve at
    /// `v1/reach` as it is.
    #[serde(default)]
    pub places: BTreeMap<String, String>,
    /// Devices the org Claktory holds waiting for an admin's approval
    /// (hex): let in as a ticket holder is, only to and from `enroll`,
    /// while a push lists them.
    #[serde(default)]
    pub waiting: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Admission {
    pub emails: Vec<String>,
    pub domains: Vec<String>,
}

/// One member's outsiders: the emails, and the domains on Google's `hd`,
/// it allows a pipe with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outsiders {
    /// The member, hex.
    pub target: String,
    pub emails: Vec<String>,
    pub domains: Vec<String>,
}

/// `POST <door>v1/lists`'s body: the whole lists at `version`, from the
/// organization `org` (base64url). `claim` only on the first push: the
/// door grant's, which pins `org` at the door.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Push {
    pub v: u32,
    pub org: String,
    pub version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<Zeroizing<String>>,
    #[serde(flatten)]
    pub lists: Lists,
}

impl std::fmt::Debug for Push {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Push")
            .field("org", &self.org)
            .field("version", &self.version)
            .field("claim", &self.claim.as_ref().map(|_| "…"))
            .field("lists", &self.lists)
            .finish()
    }
}

/// The door's answer to a push: the version it holds now (the push's when
/// taken; its own, newer, when the push was stale) and its notices for the
/// organization's admins, text to show and never to act on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListsAnswer {
    pub version: u64,
    #[serde(default)]
    pub notices: Vec<String>,
}

impl ListsAnswer {
    /// The door's answer, with its first [`MOST_NOTICES`] notices, each cut
    /// to [`MOST_NOTICE_CHARS`] characters; None past [`MOST_ANSWER`].
    pub fn parse(bytes: &[u8]) -> Option<ListsAnswer> {
        let answer = bounded::<ListsAnswer>(bytes)?;
        let notices = answer.notices.into_iter().take(MOST_NOTICES).map(cut).collect();
        Some(ListsAnswer { version: answer.version, notices })
    }
}

/// Where a device may go (06 §C): the organization's Claktories it may
/// open, signed by the organization's key for that device alone. The door
/// only serves it, so it can neither add a place nor change one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Places {
    pub v: u32,
    /// The organization's key, base64url.
    pub org: String,
    /// The device's endpoint, hex.
    pub device: String,
    /// The device's person: their email, as their pass names them.
    pub person: String,
    pub places: Vec<Place>,
    /// When it was signed (Unix seconds): never before the pass the device
    /// was last given.
    pub iat: i64,
    /// The `people` version it was made from, as a pass's `serial`.
    pub serial: u64,
}

/// One Claktory a device may open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    /// Its endpoint, hex.
    pub endpoint: String,
    /// Its name in the organization's directory; empty when it has none.
    pub name: String,
    pub role: PlaceRole,
}

/// What a place is in the organization, as its directory says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaceRole {
    /// The org Claktory, where the person is an admin.
    Org,
    Chat,
    Member,
}

impl Places {
    /// Signed by the organization's `key`, which must be `org` (signed by
    /// another, it never opens).
    pub fn sign(&self, key: &SigningKey) -> String {
        signed::seal(PLACES_LABEL, &serde_json::to_vec(self).unwrap_or_default(), key)
    }

    /// The places `sealed` holds, opened by `device` (its endpoint's secret
    /// key) as [`seal`] sealed them to it, if the organization's key `org`
    /// (the one the device keeps, never the text's own) signed them, as
    /// version 1, for this organization, for this device and for the
    /// person its `pass` names, and they're no older than that pass:
    /// neither its `serial` nor its `iat`. `pass` must be one already
    /// verified for this device, and every place's endpoint must be 64
    /// lower-case hex. None otherwise, never part of a list. Whether
    /// they're older than places already seen is the device's to check.
    pub fn open(sealed: &str, org: &Key, device: &SigningKey, pass: &DevicePass) -> Option<Places> {
        let me = signed::public(device);
        let text = unseal(sealed, device, &me)?;
        Places::open_signed(&text, org, &me, pass)
    }

    /// [`Places::open`] once unsealed: the signed text's checks.
    fn open_signed(text: &str, org: &Key, device: &Key, pass: &DevicePass) -> Option<Places> {
        let payload = signed::open_up_to(PLACES_LABEL, text, org, MOST_SEALED_PLACES)?;
        let places: Places = serde_json::from_slice(&payload).ok()?;
        let bound = places.v == 1
            && places.org == org.b64()
            && places.device == device.hex()
            && pass.device == device.hex()
            && places.person == pass.person
            && places.places.iter().all(|place| Key::from_hex(&place.endpoint).is_some());
        let fresh = places.serial >= pass.serial && places.iat >= pass.iat;
        (bound && fresh).then_some(places)
    }
}

/// HPKE as places are sealed: base mode, DHKEM(X25519, HKDF-SHA256),
/// HKDF-SHA256, AES-256-GCM.
fn hpke() -> Hpke<HpkeLibcrux> {
    Hpke::new(Mode::Base, KemAlgorithm::DhKem25519, KdfAlgorithm::HkdfSha256, AeadAlgorithm::Aes256Gcm)
}

fn seal_info(device: &Key) -> Vec<u8> {
    [SEAL_LABEL, device.hex().as_bytes()].concat()
}

/// The X25519 key places are sealed to for `device`: its endpoint key's
/// Montgomery form. None for a key that isn't a point, or is one of small
/// order, whose seal anyone could open.
fn seal_key(device: &Key) -> Option<[u8; 32]> {
    let key = VerifyingKey::from_bytes(&device.0).ok()?;
    (!key.is_weak()).then(|| key.to_montgomery().to_bytes())
}

/// The X25519 secret `device` opens seals with: its ed25519 secret's
/// scalar, clamped as X25519 takes it, so its public half is the
/// endpoint's Montgomery form.
fn x25519_secret(device: &SigningKey) -> Zeroizing<[u8; 32]> {
    let mut scalar = Zeroizing::new(device.to_scalar_bytes());
    scalar[0] &= 248;
    scalar[31] &= 127;
    scalar[31] |= 64;
    scalar
}

/// `plain` sealed to the X25519 key `to` with `info`, as
/// `b64(enc) "." b64(ciphertext)`, with a fresh ephemeral key each time.
fn seal_to(to: &[u8; 32], info: &[u8], plain: &[u8]) -> Option<String> {
    let (enc, sealed) = hpke().seal(&HpkePublicKey::new(to.to_vec()), info, b"", plain, None, None, None).ok()?;
    Some(format!("{}.{}", B64.encode(enc), B64.encode(sealed)))
}

/// Signed places (`Places::sign`) sealed to the device they're for, so
/// the door that serves them reads nothing in them. None for an endpoint
/// that can't be sealed to.
pub fn seal(signed: &str, device: &Key) -> Option<String> {
    seal_to(&seal_key(device)?, &seal_info(device), signed.as_bytes())
}

/// The signed text `sealed` holds, opened with `device`'s secret, whose
/// endpoint is `me`.
fn unseal(sealed: &str, device: &SigningKey, me: &Key) -> Option<String> {
    if sealed.len() > MOST_SEALED_PLACES {
        return None;
    }
    let (enc, ciphertext) = sealed.split_once('.')?;
    let (enc, ciphertext) = (B64.decode(enc).ok()?, B64.decode(ciphertext).ok()?);
    let secret = HpkePrivateKey::new(x25519_secret(device).to_vec());
    let plain = hpke().open(&enc, &secret, &seal_info(me), b"", &ciphertext, None, None, None).ok()?;
    String::from_utf8(plain).ok()
}

/// The door's answer to a reach request: the device's sealed [`Places`],
/// to open with [`Places::open`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReachAnswer {
    pub places: String,
}

impl ReachAnswer {
    /// The answer, from its bytes; None past [`MOST_SEALED_PLACES`] and a
    /// little more for the rest.
    pub fn parse(bytes: &[u8]) -> Option<ReachAnswer> {
        if bytes.len() > MOST_SEALED_PLACES + 1024 {
            return None;
        }
        serde_json::from_slice(bytes).ok()
    }
}

/// `body`'s SHA-256 in lower-case hex, as [`DIGEST_HEADER`] carries it.
pub fn content_digest(body: &[u8]) -> String {
    sha2::Sha256::digest(body).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What a request's signature covers after its label, for a body whose
/// [`content_digest`] is `digest`.
fn request_message(method: &str, path: &str, time: u64, digest: &str) -> Vec<u8> {
    format!("{method}\n{path}\n{time}\n{digest}").into_bytes()
}

/// The headers that sign a request of `method` to `path` (the URL's path,
/// as sent) at `time` (Unix seconds) with `body`, by the organization's
/// `key`: [`ORG_HEADER`], [`TIME_HEADER`], [`SIGNATURE_HEADER`] and
/// [`DIGEST_HEADER`], in that order.
pub fn sign_request(key: &SigningKey, method: &str, path: &str, time: u64, body: &[u8]) -> [(&'static str, String); 4] {
    let digest = content_digest(body);
    let signature = signed::sign(REQUEST_LABEL, &request_message(method, path, time, &digest), key);
    [
        (ORG_HEADER, signed::public(key).b64()),
        (TIME_HEADER, time.to_string()),
        (SIGNATURE_HEADER, signed::signature_header(&signature)),
        (DIGEST_HEADER, digest),
    ]
}

/// A request whose signature holds: the key that signed it and the time it
/// names. How old a time to take is the door's to decide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verified {
    pub org: Key,
    pub time: u64,
}

/// A request's signature headers, as it came: [`ORG_HEADER`],
/// [`TIME_HEADER`] and [`SIGNATURE_HEADER`].
#[derive(Clone, Copy, Debug)]
pub struct SignedBy<'a> {
    pub org: &'a str,
    pub time: &'a str,
    pub signature: &'a str,
}

/// Whether a request of `method` to `path` with `body` is signed by the key
/// its [`ORG_HEADER`] names. None when a header is malformed (each must
/// read back to itself), or the signature doesn't hold.
pub fn verify_request(signed: SignedBy<'_>, method: &str, path: &str, body: &[u8]) -> Option<Verified> {
    verify_request_digest(signed, method, path, &content_digest(body))
}

/// Whether a request of `method` to `path` whose body has [`DIGEST_HEADER`]
/// `digest` is signed by the key its [`ORG_HEADER`] names, from its headers
/// alone, before its body is read. A door that takes it then reads the
/// body and refuses it unless its [`content_digest`] is `digest`. None
/// when a header is malformed (`digest` must be 64 lower-case hex), or the
/// signature doesn't hold.
pub fn verify_request_digest(signed: SignedBy<'_>, method: &str, path: &str, digest: &str) -> Option<Verified> {
    if digest.len() != 64 || !digest.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let org = Key::from_b64(signed.org)?;
    let time: u64 = signed.time.parse().ok()?;
    if time.to_string() != signed.time {
        return None;
    }
    let signature = signed::signature_of_header(signed.signature)?;
    signed::verify(REQUEST_LABEL, &request_message(method, path, time, digest), &signature, &org).then_some(Verified { org, time })
}

/// The headers that sign a reach request of `method` to `path` at `time`
/// with `body`, by the device's endpoint `key`: [`ENDPOINT_HEADER`],
/// [`TIME_HEADER`] and [`SIGNATURE_HEADER`], in that order.
pub fn sign_reach(key: &SigningKey, method: &str, path: &str, time: u64, body: &[u8]) -> [(&'static str, String); 3] {
    let signature = signed::sign(REACH_LABEL, &request_message(method, path, time, &content_digest(body)), key);
    [
        (ENDPOINT_HEADER, signed::public(key).hex()),
        (TIME_HEADER, time.to_string()),
        (SIGNATURE_HEADER, signed::signature_header(&signature)),
    ]
}

/// What a member's statement signs, after [`MEMBER_LABEL`]: the relay URL
/// as its bytes are, the organization's key (base64url) and the time.
fn member_message(relay: &str, org: &Key, time: u64) -> Vec<u8> {
    format!("{relay}\n{}\n{time}", org.b64()).into_bytes()
}

/// The `Authorization` header value a Claktory or device in organization
/// `org` sends when it connects to `relay` at `time` (Unix seconds), signed
/// by its endpoint `key`: `Claktory-Org <org>.<time>.<signature>`. `relay`
/// is the URL exactly as its own directory or link answer names it, never
/// one a relay announces, so a statement sent to one door can't be
/// replayed to another.
pub fn member_statement(key: &SigningKey, relay: &str, org: &Key, time: u64) -> String {
    let signature = signed::sign(MEMBER_LABEL, &member_message(relay, org, time), key);
    format!("{MEMBER_SCHEME} {}.{time}.{}", org.b64(), signed::signature_header(&signature))
}

/// A member's statement whose signature holds: the organization it names
/// and its time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemberStatement {
    pub org: Key,
    pub time: u64,
}

/// Whether `value`, an `Authorization` header's, is a member statement for
/// `relay` (the door's own URL, compared as exact bytes) signed by
/// `endpoint` (the key the relay handshake proved). None when it's
/// malformed (each part must read back to itself) or the signature doesn't
/// hold. How old a statement the door takes (within `MAX_SKEW` of its
/// clock, and newer than the last from that key) is the door's to check.
pub fn verify_member_statement(value: &str, relay: &str, endpoint: &Key) -> Option<MemberStatement> {
    let statement = value.strip_prefix(MEMBER_SCHEME)?.strip_prefix(' ')?;
    let mut parts = statement.split('.');
    let (org, time, signature) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let org = Key::from_b64(org)?;
    let parsed: u64 = time.parse().ok()?;
    if parsed.to_string() != time {
        return None;
    }
    let signature = signed::signature_of_header(signature).filter(|read| signed::signature_header(read) == signature)?;
    signed::verify(MEMBER_LABEL, &member_message(relay, &org, parsed), &signature, endpoint)
        .then_some(MemberStatement { org, time: parsed })
}

/// A reach request's signature headers, as it came: [`ENDPOINT_HEADER`],
/// [`TIME_HEADER`] and [`SIGNATURE_HEADER`].
#[derive(Clone, Copy, Debug)]
pub struct SignedByEndpoint<'a> {
    pub endpoint: &'a str,
    pub time: &'a str,
    pub signature: &'a str,
}

/// A reach request whose signature holds: the device's endpoint that
/// signed it and the time it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerifiedEndpoint {
    pub endpoint: Key,
    pub time: u64,
}

/// Whether a reach request of `method` to `path` with `body` is signed by
/// the endpoint its [`ENDPOINT_HEADER`] names (64 lower-case hex). None
/// when a header is malformed (each must read back to itself), or the
/// signature doesn't hold.
pub fn verify_reach(signed: SignedByEndpoint<'_>, method: &str, path: &str, body: &[u8]) -> Option<VerifiedEndpoint> {
    let endpoint = Key::from_hex(signed.endpoint).filter(|key| key.hex() == signed.endpoint)?;
    let time: u64 = signed.time.parse().ok()?;
    if time.to_string() != signed.time {
        return None;
    }
    let signature = signed::signature_of_header(signed.signature)?;
    signed::verify(REACH_LABEL, &request_message(method, path, time, &content_digest(body)), &signature, &endpoint)
        .then_some(VerifiedEndpoint { endpoint, time })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATH: &str = "/door/v1/lists";

    fn headers<'a>(signed: &'a [(&'static str, String); 4]) -> SignedBy<'a> {
        assert_eq!([signed[0].0, signed[1].0, signed[2].0, signed[3].0], [ORG_HEADER, TIME_HEADER, SIGNATURE_HEADER, DIGEST_HEADER]);
        SignedBy { org: &signed[0].1, time: &signed[1].1, signature: &signed[2].1 }
    }

    #[test]
    fn a_push_verifies_only_as_it_was_signed() {
        let org = SigningKey::from_bytes(&[7; 32]);
        let body = br#"{"v":1,"version":3}"#;
        let signed = sign_request(&org, "POST", PATH, 1_700_000_000, body);
        assert_eq!(verify_request(headers(&signed), "POST", PATH, body), Some(Verified { org: signed::public(&org), time: 1_700_000_000 }));
        assert_eq!(verify_request(headers(&signed), "PUT", PATH, body), None, "another method");
        assert_eq!(verify_request(headers(&signed), "POST", "/door/v1/ticket", body), None, "another path");
        assert_eq!(verify_request(headers(&signed), "POST", PATH, br#"{"v":1,"version":4}"#), None, "another body");

        let mut later = signed.clone();
        later[1].1 = "1700000001".to_owned();
        assert_eq!(verify_request(headers(&later), "POST", PATH, body), None, "another time");
        let mut padded = signed.clone();
        padded[1].1 = "01700000000".to_owned();
        assert_eq!(verify_request(headers(&padded), "POST", PATH, body), None, "the time as another text");
        let mut named = signed.clone();
        named[0].1 = signed::public(&SigningKey::from_bytes(&[8; 32])).b64();
        assert_eq!(verify_request(headers(&named), "POST", PATH, body), None, "another organization named");

        let as_lookup = {
            let message = format!("claktory lookup request v1\nPOST\n{PATH}\n1700000000");
            signed::signature_header(&signed::sign(b"", message.as_bytes(), &org))
        };
        let mut other_label = signed.clone();
        other_label[2].1 = as_lookup;
        assert_eq!(verify_request(headers(&other_label), "POST", PATH, body), None, "a signature made for the lookup");
    }

    #[test]
    fn a_push_verifies_from_its_headers_before_its_body_is_read() {
        let org = SigningKey::from_bytes(&[7; 32]);
        let body = br#"{"v":1,"version":3}"#;
        let signed = sign_request(&org, "POST", PATH, 1_700_000_000, body);
        let digest = signed[3].1.as_str();
        assert_eq!(digest, content_digest(body));
        let verified = Some(Verified { org: signed::public(&org), time: 1_700_000_000 });
        assert_eq!(verify_request_digest(headers(&signed), "POST", PATH, digest), verified);

        let another_body = content_digest(br#"{"v":1,"version":4}"#);
        assert_eq!(verify_request_digest(headers(&signed), "POST", PATH, &another_body), None, "a digest of another body");
        assert_ne!(content_digest(br#"{"v":1,"version":4}"#), digest, "a body that isn't the one signed shows by its digest");
        assert_eq!(verify_request_digest(headers(&signed), "POST", PATH, &digest.to_uppercase()), None, "upper-case hex");
        assert_eq!(verify_request_digest(headers(&signed), "POST", PATH, &digest[..63]), None, "too short");
        assert_eq!(verify_request_digest(headers(&signed), "POST", PATH, &format!("{digest}0")), None, "too long");
        assert_eq!(verify_request_digest(headers(&signed), "POST", "/door/v1/reach", digest), None, "another path");
    }

    #[test]
    fn signatures_are_base64url_without_padding_and_nothing_else() {
        let org = SigningKey::from_bytes(&[7; 32]);
        let signed = sign_request(&org, "POST", PATH, 1_700_000_000, b"{}");
        assert!(!signed[2].1.contains(['=', '+', '/']), "{}", signed[2].1);
        let bytes = signed::signature_of_header(&signed[2].1).expect("64 bytes");
        use base64::Engine as _;
        for other in [
            base64::engine::general_purpose::URL_SAFE.encode(bytes),
            base64::engine::general_purpose::STANDARD_NO_PAD.encode(bytes),
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&bytes[..63]),
        ] {
            if other != signed[2].1 {
                assert_eq!(signed::signature_of_header(&other), None, "{other}");
                let mut changed = signed.clone();
                changed[2].1 = other;
                assert_eq!(verify_request(headers(&changed), "POST", PATH, b"{}"), None);
            }
        }
    }

    #[test]
    fn the_doors_answers_are_read_within_bounds() {
        let notices = vec!["x".repeat(2_000); 25];
        let answer = serde_json::to_vec(&serde_json::json!({"version": 9, "notices": notices})).unwrap();
        let read = ListsAnswer::parse(&answer).expect("within 64 KiB");
        assert_eq!(read.version, 9);
        assert_eq!(read.notices.len(), MOST_NOTICES);
        assert!(read.notices.iter().all(|notice| notice.chars().count() == MOST_NOTICE_CHARS));
        let accented = serde_json::to_vec(&serde_json::json!({"version": 9, "notices": ["é".repeat(1_500)]})).unwrap();
        assert_eq!(ListsAnswer::parse(&accented).unwrap().notices[0].chars().count(), MOST_NOTICE_CHARS, "characters, not bytes");

        let long = serde_json::to_vec(&serde_json::json!({"version": 9, "notices": ["y".repeat(MOST_ANSWER)]})).unwrap();
        assert_eq!(ListsAnswer::parse(&long), None, "past 64 KiB");
        let refusal = serde_json::to_vec(&serde_json::json!({"error": "no_seat", "message": "z".repeat(5_000)})).unwrap();
        let refusal = Refusal::parse(&refusal).expect("a refusal");
        assert_eq!((refusal.error.as_str(), refusal.message.chars().count()), (error::NO_SEAT, MOST_NOTICE_CHARS));
        let long_link = serde_json::to_vec(&serde_json::json!({"v": 1, "name": "n".repeat(MOST_ANSWER)})).unwrap();
        assert_eq!(LinkAnswer::parse(&long_link), None);
    }

    #[test]
    fn a_link_answer_reads_only_as_version_one_and_without_a_door_when_it_has_none() {
        let vpn_only = br#"{"v":1,"relays":["https://relay.acme.internal/"],"enroll":"ab","unknown":true}"#;
        let answer = LinkAnswer::parse(vpn_only).expect("an answer");
        assert_eq!((answer.door, answer.lookup, answer.relays.len()), (None, None, 1));
        assert_eq!(LinkAnswer::parse(br#"{"v":2,"relays":[]}"#), None, "a newer answer");
        assert_eq!(LinkAnswer::parse(br#"{"relays":[]}"#), None, "no version");
    }

    #[test]
    fn a_push_carries_the_claim_only_when_given_and_never_shows_it() {
        let lists = Lists { endpoints: ["bb".to_owned(), "aa".to_owned()].into(), enroll: vec!["aa".to_owned()], ..Lists::default() };
        let first = Push { v: 1, org: "org".to_owned(), version: 1, claim: Some(Zeroizing::new("secret-claim".to_owned())), lists };
        let body = serde_json::to_value(&first).unwrap();
        assert_eq!(
            body,
            serde_json::json!({"v": 1, "org": "org", "version": 1, "claim": "secret-claim", "endpoints": ["aa", "bb"], "enroll": ["aa"],
                "admission": {"emails": [], "domains": []}, "outsiders": [], "outsider_targets": {}, "places": {}, "waiting": []})
        );
        assert_eq!(serde_json::from_value::<Push>(body).unwrap(), first, "the door reads what was sent");
        let later = Push { claim: None, ..first.clone() };
        assert!(serde_json::to_value(&later).unwrap().get("claim").is_none());
        assert!(!format!("{first:?}").contains("secret-claim"));

        let ticket = TicketAnswer { ticket: "bearer-ticket".to_owned(), expires_at: 1, targets: Vec::new() };
        let request =
            TicketRequest { id_token: "google-token".to_owned(), endpoint: "aa".to_owned(), nonce_salt: "s".to_owned(), outsider: None };
        assert!(!format!("{ticket:?}").contains("bearer-ticket"));
        assert!(!format!("{request:?}").contains("google-token"));
    }

    #[test]
    fn outsiders_are_listed_per_member_and_apart_from_the_admitted() {
        let lists = Lists {
            endpoints: ["aa".to_owned()].into(),
            outsiders: vec![Outsiders { target: "bb".to_owned(), emails: vec!["carol@othercorp.com".to_owned()], domains: Vec::new() }],
            outsider_targets: [("cc".to_owned(), vec!["bb".to_owned()])].into(),
            ..Lists::default()
        };
        let body = serde_json::to_value(&lists).unwrap();
        assert_eq!(body["outsiders"], serde_json::json!([{"target": "bb", "emails": ["carol@othercorp.com"], "domains": []}]));
        assert_eq!(body["outsider_targets"], serde_json::json!({"cc": ["bb"]}));
        assert_eq!(body["endpoints"], serde_json::json!(["aa"]));
        assert_eq!(serde_json::from_value::<Lists>(body).unwrap(), lists);
    }

    #[test]
    fn an_outsiders_ticket_request_names_its_member_and_pipe_and_a_devices_neither() {
        let device = TicketRequest { id_token: "t".to_owned(), endpoint: "aa".to_owned(), nonce_salt: "s".to_owned(), outsider: None };
        assert_eq!(serde_json::to_value(&device).unwrap(), serde_json::json!({"id_token": "t", "endpoint": "aa", "nonce_salt": "s"}));
        let outsider = TicketRequest { outsider: Some(ForMember { member: "bb".to_owned(), pipe: "p1".to_owned() }), ..device.clone() };
        let body = serde_json::to_value(&outsider).unwrap();
        assert_eq!(body, serde_json::json!({"id_token": "t", "endpoint": "aa", "nonce_salt": "s", "member": "bb", "pipe": "p1"}));
        assert_eq!(serde_json::from_value::<TicketRequest>(body).unwrap(), outsider);
        let half = serde_json::json!({"id_token": "t", "endpoint": "aa", "nonce_salt": "s", "member": "bb"});
        assert_eq!(serde_json::from_value::<TicketRequest>(half).unwrap().outsider, None, "a member without its pipe binds nothing");
    }

    const NOW: i64 = 1_700_000_000;

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn pass_for(org: &SigningKey, device: &SigningKey, person: &str, serial: u64, iat: i64) -> DevicePass {
        let pass = DevicePass {
            v: 1,
            org: signed::public(org).b64(),
            device: signed::public(device).hex(),
            person: person.to_owned(),
            sub: "1".to_owned(),
            iat,
            exp: None,
            serial,
        };
        let verified = DevicePass::verify(&pass.issue(org), &signed::public(org), &signed::public(device), NOW).expect("a pass");
        assert_eq!(verified, pass);
        pass
    }

    fn places_for(org: &SigningKey, pass: &DevicePass) -> Places {
        Places {
            v: 1,
            org: signed::public(org).b64(),
            device: pass.device.clone(),
            person: pass.person.clone(),
            places: vec![Place { endpoint: "ab".repeat(32), name: "Legal".to_owned(), role: PlaceRole::Member }],
            iat: pass.iat,
            serial: pass.serial,
        }
    }

    /// `signed` sealed to `device`, then opened as the device opens it.
    fn sealed_open(signed: &str, org: &Key, device: &SigningKey, pass: &DevicePass) -> Option<Places> {
        Places::open(&seal(signed, &signed::public(device)).expect("sealed"), org, device, pass)
    }

    #[test]
    fn places_open_only_as_the_organization_signed_them_for_this_device_and_person() {
        let (org, laptop) = (key(1), key(2));
        let pass = pass_for(&org, &laptop, "ana@acme.com", 4, NOW);
        let places = places_for(&org, &pass);
        let org_key = signed::public(&org);
        assert_eq!(sealed_open(&places.sign(&org), &org_key, &laptop, &pass), Some(places.clone()));
        let body: serde_json::Value = serde_json::from_slice(&signed::open(PLACES_LABEL, &places.sign(&org), &org_key).unwrap()).unwrap();
        assert_eq!(body["places"], serde_json::json!([{"endpoint": "ab".repeat(32), "name": "Legal", "role": "member"}]));

        let rogue = key(3);
        let claims_rogue = Places { org: signed::public(&rogue).b64(), ..places.clone() };
        assert_eq!(sealed_open(&claims_rogue.sign(&rogue), &org_key, &laptop, &pass), None, "signed by another organization");
        assert_eq!(sealed_open(&places.sign(&rogue), &org_key, &laptop, &pass), None, "naming this organization, signed by another");
        let other_org = Places { org: signed::public(&rogue).b64(), ..places.clone() };
        assert_eq!(sealed_open(&other_org.sign(&org), &org_key, &laptop, &pass), None, "naming another organization");

        let phone = key(4);
        let phones = Places { device: signed::public(&phone).hex(), ..places.clone() };
        assert_eq!(sealed_open(&phones.sign(&org), &org_key, &laptop, &pass), None, "the same person's other device");
        let bens = Places { person: "ben@acme.com".to_owned(), ..places.clone() };
        assert_eq!(sealed_open(&bens.sign(&org), &org_key, &laptop, &pass), None, "another person");
        for endpoint in ["AB".repeat(32), "ab".repeat(31), "zz".repeat(32)] {
            let odd = Places { places: vec![Place { endpoint: endpoint.clone(), ..places.places[0].clone() }], ..places.clone() };
            assert_eq!(sealed_open(&odd.sign(&org), &org_key, &laptop, &pass), None, "a place at {endpoint}");
        }
        let newer = Places { v: 2, ..places.clone() };
        assert_eq!(sealed_open(&newer.sign(&org), &org_key, &laptop, &pass), None, "another version");

        let phone_pass = pass_for(&org, &phone, "ana@acme.com", 4, NOW);
        assert_eq!(sealed_open(&places.sign(&org), &org_key, &laptop, &phone_pass), None, "with another device's pass");
        let signed_as_pass = signed::seal(b"claktory device pass v1\n", &serde_json::to_vec(&places).unwrap(), &org);
        assert_eq!(sealed_open(&signed_as_pass, &org_key, &laptop, &pass), None, "signed under another label");
    }

    #[test]
    fn places_older_than_the_devices_pass_are_refused() {
        let (org, laptop) = (key(1), key(2));
        let org_key = signed::public(&org);
        let pass = pass_for(&org, &laptop, "ana@acme.com", 4, NOW);
        let places = places_for(&org, &pass);
        let fewer = Places { serial: 3, ..places.clone() };
        assert_eq!(sealed_open(&fewer.sign(&org), &org_key, &laptop, &pass), None, "from people before the pass");
        let earlier = Places { iat: NOW - 1, ..places.clone() };
        assert_eq!(sealed_open(&earlier.sign(&org), &org_key, &laptop, &pass), None, "signed before the pass");
        let later = Places { serial: 5, iat: NOW + 1, ..places };
        assert!(sealed_open(&later.sign(&org), &org_key, &laptop, &pass).is_some(), "newer than the pass");
    }

    #[test]
    fn places_are_sealed_to_their_device_alone() {
        let (org, laptop, phone) = (key(1), key(2), key(4));
        let org_key = signed::public(&org);
        let pass = pass_for(&org, &laptop, "ana@acme.com", 4, NOW);
        let signed_text = places_for(&org, &pass).sign(&org);
        let sealed = seal(&signed_text, &signed::public(&laptop)).expect("sealed");
        assert!(!sealed.contains(&B64.encode(br#""Legal""#)) && !sealed.contains(&signed_text[..20]), "nothing readable: {sealed}");
        assert_ne!(seal(&signed_text, &signed::public(&laptop)), Some(sealed.clone()), "a fresh ephemeral key each time");
        assert!(Places::open(&sealed, &org_key, &laptop, &pass).is_some());

        let phone_pass = pass_for(&org, &phone, "ana@acme.com", 4, NOW);
        assert_eq!(Places::open(&sealed, &org_key, &phone, &phone_pass), None, "another device can't open it");
        let as_phones = seal_to(&seal_key(&signed::public(&laptop)).unwrap(), &seal_info(&signed::public(&phone)), signed_text.as_bytes());
        assert_eq!(Places::open(&as_phones.unwrap(), &org_key, &laptop, &pass), None, "sealed with another device's info");
        assert_eq!(Places::open(&signed_text, &org_key, &laptop, &pass), None, "unsealed: there's no other way in");
        let (enc, body) = sealed.split_once('.').unwrap();
        let mut bytes = B64.decode(body).unwrap();
        bytes[0] ^= 1;
        assert_eq!(Places::open(&format!("{enc}.{}", B64.encode(bytes)), &org_key, &laptop, &pass), None, "changed on the way");
    }

    #[test]
    fn the_most_places_with_the_longest_names_seal_and_open() {
        let (org, laptop) = (key(1), key(2));
        let pass = pass_for(&org, &laptop, "ana@acme.com", 4, NOW);
        let place = |index: usize| Place {
            endpoint: format!("{index:064x}"),
            name: "\u{1}".repeat(MOST_PLACE_NAME_CHARS),
            role: PlaceRole::Member,
        };
        let most = Places { places: (0..MOST_PLACES).map(place).collect(), ..places_for(&org, &pass) };
        let sealed = seal(&most.sign(&org), &signed::public(&laptop)).expect("sealed");
        assert!(sealed.len() <= MOST_SEALED_PLACES, "{} bytes", sealed.len());
        assert_eq!(Places::open(&sealed, &signed::public(&org), &laptop, &pass), Some(most));
        let answer = serde_json::to_vec(&ReachAnswer { places: sealed }).unwrap();
        assert!(ReachAnswer::parse(&answer).is_some(), "a reach answer holds them");
        assert!(!answer.iter().any(|byte| !(byte.is_ascii_alphanumeric() || b"._-{}\":".contains(byte))), "base64url alone");
    }

    #[test]
    fn the_seal_key_is_the_endpoint_keys_montgomery_form_as_libsodium_converts_it() {
        let seed: [u8; 32] = hex("421151a459faeade3d247115f94aedae42318124095afabe4d1451a559faedee");
        let device = SigningKey::from_bytes(&seed);
        assert_eq!(seal_key(&signed::public(&device)), Some(hex("f1814f0e8ff1043d8a44d25babff3cedcae6c22c3edaa48f857ae70de2baae50")));
        assert_eq!(*x25519_secret(&device), hex::<32>("8052030376d47112be7f73ed7a019293dd12ad910b654455798b4667d73de166"));
    }

    #[test]
    fn nothing_is_sealed_to_an_endpoint_of_small_order() {
        let order_eight: [u8; 32] = hex("c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac03fa");
        let weak = VerifyingKey::from_bytes(&order_eight).expect("a point");
        assert!(weak.is_weak());
        assert_eq!(seal("signed", &Key(order_eight)), None);
        let montgomery = weak.to_montgomery().to_bytes();
        assert_eq!(seal_to(&montgomery, b"", b"signed"), None, "HPKE itself refuses an all-zero shared secret");
    }

    fn hex<const N: usize>(text: &str) -> [u8; N] {
        let bytes: Vec<u8> = (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect();
        bytes.try_into().unwrap()
    }

    #[test]
    fn a_member_statement_holds_only_for_its_relay_its_endpoint_and_as_written() {
        let (member, org) = (key(2), signed::public(&key(1)));
        let relay = "https://r1.urcompany.claktory.com/";
        let statement = member_statement(&member, relay, &org, 1_700_000_000);
        assert!(statement.starts_with(&format!("Claktory-Org {}.1700000000.", org.b64())), "{statement}");
        let endpoint = signed::public(&member);
        assert_eq!(verify_member_statement(&statement, relay, &endpoint), Some(MemberStatement { org, time: 1_700_000_000 }));
        // Another door's URL, even one that means the same place: exact bytes.
        for other in ["https://r1.urcompany.claktory.com", "https://R1.urcompany.claktory.com/", "https://r1.urcompany.claktory.com:443/"] {
            assert_eq!(verify_member_statement(&statement, other, &endpoint), None, "{other}");
        }
        assert_eq!(verify_member_statement(&statement, relay, &signed::public(&key(3))), None, "another endpoint");
        // Changed or malformed.
        let (head, signature) = statement.rsplit_once('.').unwrap();
        let other_org = statement.replace(&org.b64(), &signed::public(&key(4)).b64());
        let later = statement.replace(".1700000000.", ".1700000001.");
        for bad in [
            other_org.as_str(),
            later.as_str(),
            &statement.replace(".1700000000.", ".01700000000."),
            &statement.replacen("Claktory-Org ", "Bearer ", 1),
            &statement.replacen("Claktory-Org ", "Claktory-Org  ", 1),
            &format!("{statement}.x"),
            &format!("{head}.{signature}="),
            head,
        ] {
            assert_eq!(verify_member_statement(bad, relay, &endpoint), None, "{bad}");
        }
        // Not a reach request's signature over other words.
        let reach = sign_reach(&member, "POST", relay, 1_700_000_000, b"{}");
        assert_eq!(verify_member_statement(&format!("{head}.{}", reach[2].1), relay, &endpoint), None);
    }

    #[test]
    fn a_reach_request_verifies_only_as_its_device_signed_it() {
        let device = key(2);
        let path = "/door/v1/reach";
        let signed = sign_reach(&device, "POST", path, 1_700_000_000, b"{}");
        assert_eq!(signed.each_ref().map(|header| header.0), [ENDPOINT_HEADER, TIME_HEADER, SIGNATURE_HEADER]);
        let headers = |signed: &[(&'static str, String); 3]| -> Option<VerifiedEndpoint> {
            verify_reach(SignedByEndpoint { endpoint: &signed[0].1, time: &signed[1].1, signature: &signed[2].1 }, "POST", path, b"{}")
        };
        assert_eq!(headers(&signed), Some(VerifiedEndpoint { endpoint: signed::public(&device), time: 1_700_000_000 }));
        let by =
            |endpoint: &str| verify_reach(SignedByEndpoint { endpoint, time: &signed[1].1, signature: &signed[2].1 }, "POST", path, b"{}");
        assert_eq!(by(&signed[0].1.to_uppercase()), None, "hex in upper case");
        assert_eq!(by(&signed::public(&key(3)).hex()), None, "another endpoint named");
        let other_body = SignedByEndpoint { endpoint: &signed[0].1, time: &signed[1].1, signature: &signed[2].1 };
        assert_eq!(verify_reach(other_body, "POST", path, b"{\"x\":1}"), None, "another body");

        let as_push = sign_request(&device, "POST", path, 1_700_000_000, b"{}");
        let mut push_signature = signed.clone();
        push_signature[2].1 = as_push[2].1.clone();
        assert_eq!(headers(&push_signature), None, "a lists push's signature");
    }

    #[test]
    fn an_organizations_relay_is_https_or_plain_http_to_this_machine_by_its_address_alone() {
        let allowed = |text: &str| org_relay_allowed(&text.parse().expect(text));
        for kept in
            ["https://relay.acme.example/", "https://10.0.0.4/", "http://127.0.0.1:7842/", "http://127.9.0.1/", "http://[::1]:7842/"]
        {
            assert!(allowed(kept), "{kept}");
        }
        for dropped in [
            "http://10.0.0.4/",
            "http://192.168.1.2:7842/",
            "http://relay.acme.example/",
            "http://localhost:7842/",
            "http://LOCALHOST/",
            "http://127.0.0.1.nip.io/",
            "http://localtest.me/",
            "http://127.0.0.1@evil.example/",
            "http://user@127.0.0.1/",
            "http://user:pass@127.0.0.1/",
            "https://user@relay.acme.example/",
            "http://[::ffff:127.0.0.1]/",
            "http://[::ffff:10.0.0.1]/",
            "http://0.0.0.0/",
            "http://[::]/",
            "ftp://127.0.0.1/",
            "ws://127.0.0.1/",
            "httpss://relay.acme.example/",
        ] {
            assert!(!allowed(dropped), "{dropped}");
        }
    }
}
