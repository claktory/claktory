//! Requests between Claktories (`claktory-link/1`), signed by the identity
//! asking: one request and one response per stream, each a frame:
//!
//! ```text
//! u32be(len H) ‖ H ‖ signature (64) ‖ u32be(len B) ‖ B
//! ```
//!
//! H is the header (JSON), B the body (JSON). A request's signature is the
//! asker's key's over "claktory link request v1\n" and H; a response's,
//! the serving Claktory's endpoint key's over "claktory link response
//! v1\n" and H. H names B by its SHA-256, so the signature covers both.
//!
//! What a serving Claktory checks before it reads a request's body: the
//! frame (`Request::check`: the version, that it's the one asked (`to`),
//! the time, the signature, that the body is the one signed), then who the
//! key speaks for (its credentials, the server's), then that the request
//! wasn't taken before (`Replays::take`). Only a request whose key speaks
//! for someone is remembered, so keys no one vouches for can't fill the
//! memory; and each endpoint that brings requests has its own share of it,
//! so one can't crowd out the others. Whether the asker may is the server's
//! too (grants).

use std::collections::{BTreeMap, HashMap, HashSet};

use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Key;
use crate::signed::{public, sign, verify};

const REQUEST: &[u8] = b"claktory link request v1\n";
const RESPONSE: &[u8] = b"claktory link response v1\n";

/// The ALPN links speak on the tunnel's endpoint.
pub const ALPN: &[u8] = b"claktory-link/1";
/// The largest header.
pub const MAX_HEADER: usize = 16 * 1024;
/// The largest body.
pub const MAX_BODY: usize = 1024 * 1024;
/// How far a request's time may be from the serving Claktory's clock.
pub const MAX_SKEW: i64 = 300;

/// A request's header.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestHeader {
    pub v: u32,
    /// 16 random bytes, base64url.
    pub id: String,
    /// Who asks (`crate::Principal`).
    pub from: String,
    /// The key that signed, base64url.
    pub key: String,
    /// What shows `key` speaks for `from`: a pass, a certificate.
    #[serde(default)]
    pub creds: Vec<String>,
    /// The Claktory asked, its endpoint (64 hex).
    pub to: String,
    pub method: String,
    pub time: i64,
    /// The body's SHA-256, hex.
    pub body: String,
    /// A key made for this request (`crate::seal`), base64url: the answer,
    /// and each frame of a stream it opens, are sealed to it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub seal: String,
}

/// How a request was answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Refused,
    Later,
    Error,
}

/// A response's header.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResponseHeader {
    pub v: u32,
    /// The request's id.
    pub re: String,
    /// The serving Claktory (`crate::Principal`).
    pub from: String,
    /// Its endpoint key, base64url.
    pub key: String,
    pub status: Status,
    /// What went wrong, for the asker to act on; empty when it's ok.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
    /// For people.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
    /// The serving Claktory's clock, so an asker whose clock is off can tell.
    pub time: i64,
    pub body: String,
    /// The body is sealed to the request's `seal` key; `body` is the sealed
    /// bytes' SHA-256.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sealed: bool,
}

/// A frame as it goes on the wire: its header's bytes, signature and body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub header: Vec<u8>,
    pub signature: [u8; 64],
    pub body: Vec<u8>,
}

impl Frame {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + self.header.len() + 64 + self.body.len());
        out.extend_from_slice(&u32::try_from(self.header.len()).unwrap_or(u32::MAX).to_be_bytes());
        out.extend_from_slice(&self.header);
        out.extend_from_slice(&self.signature);
        out.extend_from_slice(&u32::try_from(self.body.len()).unwrap_or(u32::MAX).to_be_bytes());
        out.extend_from_slice(&self.body);
        out
    }

    /// One whole frame in `bytes`, and nothing after it.
    pub fn decode(bytes: &[u8]) -> Result<Frame, Problem> {
        let (header_len, rest) = take_len(bytes, MAX_HEADER)?;
        let (header, rest) = take(rest, header_len)?;
        let (signature, rest) = take(rest, 64)?;
        let (body_len, rest) = take_len(rest, MAX_BODY)?;
        let (body, rest) = take(rest, body_len)?;
        if !rest.is_empty() {
            return Err(Problem::BadRequest);
        }
        Ok(Frame { header: header.to_vec(), signature: signature.try_into().map_err(|_| Problem::BadRequest)?, body: body.to_vec() })
    }
}

fn take(bytes: &[u8], len: usize) -> Result<(&[u8], &[u8]), Problem> {
    (bytes.len() >= len).then(|| bytes.split_at(len)).ok_or(Problem::BadRequest)
}

fn take_len(bytes: &[u8], most: usize) -> Result<(usize, &[u8]), Problem> {
    let (len, rest) = take(bytes, 4)?;
    let len = u32::from_be_bytes(len.try_into().map_err(|_| Problem::BadRequest)?) as usize;
    if len > most {
        return Err(Problem::TooLarge);
    }
    Ok((len, rest))
}

/// Why a request isn't taken, as its response's `code` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    BadRequest,
    TooLarge,
    /// Made for another Claktory.
    NotHere,
    ClockSkew,
    BadSignature,
    Replayed,
    /// The endpoint that brought it has brought as many as are remembered
    /// for one, lately.
    TooMany,
}

impl Problem {
    pub fn code(self) -> &'static str {
        match self {
            Problem::BadRequest => "bad_request",
            Problem::TooLarge => "too_large",
            Problem::NotHere => "not_here",
            Problem::ClockSkew => "clock_skew",
            Problem::BadSignature => "bad_signature",
            Problem::Replayed => "replayed",
            Problem::TooMany => "too_many",
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A request, read and checked (`Request::check`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub header: RequestHeader,
    /// The key that signed it.
    pub key: Key,
    pub body: Vec<u8>,
}

impl Request {
    /// A request frame from `from` with `creds`, signed by `key`, for the
    /// Claktory `to`, with `id` (16 random bytes) and `time` now.
    #[allow(clippy::too_many_arguments)]
    pub fn sign(key: &SigningKey, from: &str, creds: Vec<String>, to: &Key, method: &str, body: &[u8], id: [u8; 16], time: i64) -> Frame {
        Request::sign_sealed(key, from, creds, to, method, body, id, time, "")
    }

    /// As `sign`, naming `seal` (`crate::seal::SealKey::public_b64`), the
    /// key its answers are sealed to; "" for none.
    #[allow(clippy::too_many_arguments)]
    pub fn sign_sealed(
        key: &SigningKey,
        from: &str,
        creds: Vec<String>,
        to: &Key,
        method: &str,
        body: &[u8],
        id: [u8; 16],
        time: i64,
        seal: &str,
    ) -> Frame {
        use base64::Engine;
        let header = RequestHeader {
            v: 1,
            id: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(id),
            from: from.to_owned(),
            key: public(key).b64(),
            creds,
            to: to.hex(),
            method: method.to_owned(),
            time,
            body: sha256_hex(body),
            seal: seal.to_owned(),
        };
        let header = serde_json::to_vec(&header).unwrap_or_default();
        let signature = sign(REQUEST, &header, key);
        Frame { header, signature, body: body.to_vec() }
    }

    /// Checks `frame` as the Claktory `here` at `now`: everything but who
    /// the key speaks for and whether it was taken before, so its body
    /// waits behind `Replays::take`.
    pub fn check(frame: Frame, here: &Key, now: i64) -> Result<Checked, Problem> {
        let header: RequestHeader = serde_json::from_slice(&frame.header).map_err(|_| Problem::BadRequest)?;
        if header.v != 1 || header.id.is_empty() || header.id.len() > 64 {
            return Err(Problem::BadRequest);
        }
        if !header.seal.is_empty() && !crate::seal::plain_key(&header.seal) {
            return Err(Problem::BadRequest);
        }
        if header.to != here.hex() {
            return Err(Problem::NotHere);
        }
        if (header.time - now).abs() > MAX_SKEW {
            return Err(Problem::ClockSkew);
        }
        let key = Key::from_b64(&header.key).ok_or(Problem::BadRequest)?;
        if !verify(REQUEST, &frame.header, &frame.signature, &key) {
            return Err(Problem::BadSignature);
        }
        if header.body != sha256_hex(&frame.body) {
            return Err(Problem::BadSignature);
        }
        Ok(Checked(Request { header, key, body: frame.body }))
    }
}

/// A request whose frame checked out, not yet taken: its header and key,
/// to check whom it speaks for, before `Replays::take` gives it whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked(Request);

impl Checked {
    pub fn header(&self) -> &RequestHeader {
        &self.0.header
    }

    pub fn key(&self) -> &Key {
        &self.0.key
    }

    /// Its body, for a request no one vouches for, which isn't remembered
    /// against replays: whatever it carries must be good once only.
    pub fn into_body(self) -> Vec<u8> {
        self.0.body
    }
}

/// A response, from the serving Claktory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub header: ResponseHeader,
    pub body: Vec<u8>,
}

impl Response {
    /// The serving Claktory's answer to `request`, signed with its endpoint
    /// key `key`; `from` is its principal.
    #[allow(clippy::too_many_arguments)]
    pub fn sign(
        key: &SigningKey,
        from: &str,
        request_id: &str,
        status: Status,
        code: &str,
        message: &str,
        body: &[u8],
        time: i64,
    ) -> Frame {
        Response::sign_as(key, from, request_id, status, code, message, body, time, false)
    }

    /// As `sign`, for a body already sealed to the request's `seal` key.
    #[allow(clippy::too_many_arguments)]
    pub fn sign_sealed(key: &SigningKey, from: &str, request_id: &str, status: Status, sealed: &[u8], time: i64) -> Frame {
        Response::sign_as(key, from, request_id, status, "", "", sealed, time, true)
    }

    #[allow(clippy::too_many_arguments)]
    fn sign_as(
        key: &SigningKey,
        from: &str,
        request_id: &str,
        status: Status,
        code: &str,
        message: &str,
        body: &[u8],
        time: i64,
        sealed: bool,
    ) -> Frame {
        let header = ResponseHeader {
            v: 1,
            re: request_id.to_owned(),
            from: from.to_owned(),
            key: public(key).b64(),
            status,
            code: code.to_owned(),
            message: message.to_owned(),
            time,
            body: sha256_hex(body),
            sealed,
        };
        let header = serde_json::to_vec(&header).unwrap_or_default();
        let signature = sign(RESPONSE, &header, key);
        Frame { header, signature, body: body.to_vec() }
    }

    /// `frame` as the answer to the request `request_id` that was sent to
    /// the Claktory `asked`: signed by it, about that request, with its
    /// body.
    pub fn check(frame: Frame, asked: &Key, request_id: &str) -> Result<Response, Problem> {
        let header: ResponseHeader = serde_json::from_slice(&frame.header).map_err(|_| Problem::BadRequest)?;
        if header.v != 1 || header.re != request_id || Key::from_b64(&header.key) != Some(*asked) {
            return Err(Problem::BadRequest);
        }
        if !verify(RESPONSE, &frame.header, &frame.signature, asked) || header.body != sha256_hex(&frame.body) {
            return Err(Problem::BadSignature);
        }
        Ok(Response { header, body: frame.body })
    }
}

/// The requests taken lately, by key and id, each until its time stops
/// being taken (`MAX_SKEW` after it), so none is taken twice, whichever
/// endpoint brings it again. Each endpoint (`peer`) has two shares of at
/// most `MOST_PER_PEER` each: one for the requests it signs itself, one for
/// those it carries (its devices'), so what it carries never crowds out its
/// own.
#[derive(Debug, Default)]
pub struct Replays {
    taken: HashSet<(Key, String)>,
    /// What to forget when: by the last second each is remembered, with
    /// the share it counts against.
    until: BTreeMap<i64, Vec<(Key, String, Share)>>,
    per_share: HashMap<Share, usize>,
}

/// An endpoint's share: what it signs itself (`own`), or what it carries.
type Share = (Key, bool);

impl Replays {
    /// The most remembered at once for one endpoint; past it, its new
    /// requests are refused rather than old ones forgotten early.
    pub const MOST_PER_PEER: usize = 20_000;

    /// Takes `checked`, brought by the endpoint `peer`, at `now`: the
    /// request, or `Replayed` if it was taken before, or `TooMany` if
    /// `peer` has its share.
    pub fn take(&mut self, peer: &Key, checked: Checked, now: i64) -> Result<Request, Problem> {
        self.forget(now);
        let request = checked.0;
        let entry = (request.key, request.header.id.clone());
        if self.taken.contains(&entry) {
            return Err(Problem::Replayed);
        }
        let share_of = (*peer, request.key == *peer);
        let share = self.per_share.entry(share_of).or_default();
        if *share >= Self::MOST_PER_PEER {
            return Err(Problem::TooMany);
        }
        *share += 1;
        self.taken.insert(entry.clone());
        self.until.entry(request.header.time + MAX_SKEW).or_default().push((entry.0, entry.1, share_of));
        Ok(request)
    }

    fn forget(&mut self, now: i64) {
        while let Some(entry) = self.until.first_entry() {
            if *entry.key() >= now {
                return;
            }
            for (key, id, share_of) in entry.remove() {
                self.taken.remove(&(key, id));
                if let Some(share) = self.per_share.get_mut(&share_of) {
                    *share -= 1;
                    if *share == 0 {
                        self.per_share.remove(&share_of);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_795_183_320;

    fn keys() -> (SigningKey, SigningKey) {
        (SigningKey::from_bytes(&[1; 32]), SigningKey::from_bytes(&[2; 32]))
    }

    const PEER: Key = Key([4; 32]);

    /// Checked and taken, as brought by `PEER`.
    fn taken(frame: Frame, here: &Key, now: i64, replays: &mut Replays) -> Result<Request, Problem> {
        replays.take(&PEER, Request::check(frame, here, now)?, now)
    }

    fn request(asker: &SigningKey, here: &Key, id: u8, time: i64) -> Frame {
        Request::sign(asker, "claktory:x", vec![], here, "feed.pull", br#"{"have":{}}"#, [id; 16], time)
    }

    #[test]
    fn a_signed_request_reads_back_once_and_only_where_it_was_sent() {
        let (asker, server) = keys();
        let here = public(&server);
        let mut replays = Replays::default();
        let frame = Frame::decode(&request(&asker, &here, 1, NOW).encode()).expect("one frame");
        let checked = taken(frame.clone(), &here, NOW + 10, &mut replays).expect("checks");
        assert_eq!(
            (checked.key, checked.header.method.as_str(), checked.body.as_slice()),
            (public(&asker), "feed.pull", &br#"{"have":{}}"#[..])
        );
        assert_eq!(taken(frame.clone(), &here, NOW + 20, &mut replays), Err(Problem::Replayed), "twice");
        let elsewhere = public(&SigningKey::from_bytes(&[3; 32]));
        assert_eq!(taken(frame, &elsewhere, NOW, &mut Replays::default()), Err(Problem::NotHere), "at another Claktory");
        let other_id = request(&asker, &here, 2, NOW);
        assert!(taken(other_id, &here, NOW, &mut replays).is_ok(), "another request is taken");
    }

    #[test]
    fn a_changed_body_header_or_signer_is_refused() {
        let (asker, server) = keys();
        let here = public(&server);
        let mut body = request(&asker, &here, 1, NOW);
        body.body = br#"{"have":{"grants/x":1}}"#.to_vec();
        assert_eq!(taken(body, &here, NOW, &mut Replays::default()), Err(Problem::BadSignature));
        let mut header = request(&asker, &here, 1, NOW);
        header.header = String::from_utf8(header.header).unwrap().replace("feed.pull", "feed.push").into_bytes();
        assert_eq!(taken(header, &here, NOW, &mut Replays::default()), Err(Problem::BadSignature));
        let mut signer = request(&asker, &here, 1, NOW);
        let impostor = SigningKey::from_bytes(&[9; 32]);
        signer.signature = sign(REQUEST, &signer.header, &impostor);
        assert_eq!(taken(signer, &here, NOW, &mut Replays::default()), Err(Problem::BadSignature), "signed by a key it doesn't name");
    }

    #[test]
    fn a_request_too_old_or_too_far_ahead_is_refused_and_a_replay_after_its_time_too() {
        let (asker, server) = keys();
        let here = public(&server);
        for time in [NOW - MAX_SKEW - 1, NOW + MAX_SKEW + 1] {
            assert_eq!(taken(request(&asker, &here, 1, time), &here, NOW, &mut Replays::default()), Err(Problem::ClockSkew));
        }
        let mut replays = Replays::default();
        let frame = request(&asker, &here, 1, NOW + MAX_SKEW);
        assert!(taken(frame.clone(), &here, NOW, &mut replays).is_ok());
        let last = NOW + 2 * MAX_SKEW;
        assert_eq!(taken(frame.clone(), &here, last, &mut replays), Err(Problem::Replayed), "remembered as long as its time is taken");
        assert_eq!(taken(frame, &here, last + 1, &mut replays), Err(Problem::ClockSkew), "and refused for its time after");
    }

    #[test]
    fn frames_too_large_or_cut_short_are_refused() {
        let (asker, server) = keys();
        let bytes = request(&asker, &public(&server), 1, NOW).encode();
        for cut in [0, 3, 10, bytes.len() - 1] {
            assert_eq!(Frame::decode(&bytes[..cut]), Err(Problem::BadRequest), "cut at {cut}");
        }
        assert_eq!(Frame::decode(&[bytes.as_slice(), b"x"].concat()), Err(Problem::BadRequest), "trailing bytes");
        let huge = [u32::try_from(MAX_HEADER + 1).unwrap().to_be_bytes().as_slice(), &[0; 8]].concat();
        assert_eq!(Frame::decode(&huge), Err(Problem::TooLarge));
    }

    #[test]
    fn a_response_checks_only_from_the_claktory_asked_and_for_its_request() {
        let (_, server) = keys();
        let asked = public(&server);
        let frame = Response::sign(&server, "claktory:x", "abc", Status::Refused, "not_granted", "No.", b"{}", NOW);
        let response = Response::check(frame.clone(), &asked, "abc").expect("checks");
        assert_eq!((response.header.status, response.header.code.as_str()), (Status::Refused, "not_granted"));
        assert_eq!(Response::check(frame.clone(), &asked, "other"), Err(Problem::BadRequest), "another request's");
        let carrier = SigningKey::from_bytes(&[5; 32]);
        let forged = Response::sign(&carrier, "claktory:x", "abc", Status::Ok, "", "", b"{}", NOW);
        assert!(Response::check(forged, &asked, "abc").is_err(), "a carrier can't answer for it");
        let as_request = Frame { signature: sign(REQUEST, &frame.header, &server), ..frame };
        assert_eq!(
            Response::check(as_request, &asked, "abc"),
            Err(Problem::BadSignature),
            "a request's signature never reads as a response's"
        );
    }

    #[test]
    fn a_request_is_taken_once_whoever_brings_it_and_one_endpoint_cant_crowd_out_another() {
        let (asker, server) = keys();
        let here = public(&server);
        let mut replays = Replays::default();
        let frame = request(&asker, &here, 1, NOW);
        let checked = Request::check(frame.clone(), &here, NOW).expect("checks");
        assert_eq!(Request::check(frame.clone(), &here, NOW), Ok(checked.clone()), "checking alone remembers nothing");
        replays.take(&PEER, checked.clone(), NOW).expect("taken");
        assert_eq!(replays.take(&Key([5; 32]), checked, NOW), Err(Problem::Replayed), "brought again by another endpoint");

        let flooder = Key([6; 32]);
        let mut id = 0_u32;
        let mut next = |asker: &SigningKey| {
            id += 1;
            let mut bytes = [0; 16];
            bytes[..4].copy_from_slice(&id.to_be_bytes());
            Request::check(Request::sign(asker, "claktory:x", vec![], &here, "feed.pull", b"{}", bytes, NOW), &here, NOW).expect("checks")
        };
        for _ in 0..Replays::MOST_PER_PEER {
            replays.take(&flooder, next(&asker), NOW).expect("within its share");
        }
        assert_eq!(replays.take(&flooder, next(&asker), NOW), Err(Problem::TooMany), "past its share");
        assert!(replays.take(&PEER, next(&asker), NOW).is_ok(), "another endpoint's request is still taken");
        assert!(replays.take(&flooder, next(&asker), NOW + MAX_SKEW + 1).is_ok(), "its share comes back as its requests' time passes");

        let carrier = SigningKey::from_bytes(&[8; 32]);
        for _ in 0..Replays::MOST_PER_PEER {
            replays.take(&public(&carrier), next(&asker), NOW).expect("carried, within its share");
        }
        assert_eq!(replays.take(&public(&carrier), next(&asker), NOW), Err(Problem::TooMany), "carried past its share");
        assert!(replays.take(&public(&carrier), next(&carrier), NOW).is_ok(), "what it carries never crowds out its own");
    }
}
