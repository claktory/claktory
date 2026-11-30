//! Requests to the Claktory that hosts the person's rooms (groups), for
//! Dart: each signed with the device's key and naming a key made for it
//! alone, so the answers its own Claktory carries back are sealed to this
//! device and only it reads them.

use std::sync::Mutex;

use claktory_link::envelope::{Frame, Request, Response, Status};
use claktory_link::seal::SealKey;
use claktory_link::{Issuer, Key, Principal};
use ed25519_dalek::SigningKey;
use flutter_rust_bridge::frb;

use crate::link;
use crate::tunnel;

/// Why a room request couldn't be made, or its answer couldn't be read.
#[derive(Debug)]
pub struct RoomError {
    /// The host's code (`no_room`, `not_granted`…), or `bad_answer` when
    /// what came back isn't the host's answer to this request, sealed to
    /// this device.
    pub code: String,
    /// The host's words, or why the request couldn't be made; may be empty.
    pub message: String,
}

impl RoomError {
    fn bad_answer() -> RoomError {
        RoomError { code: "bad_answer".to_owned(), message: String::new() }
    }

    fn unmade(message: impl ToString) -> RoomError {
        RoomError { code: "bad_request".to_owned(), message: message.to_string() }
    }
}

/// One request to the rooms host: the frame to have carried, and the key
/// that opens each frame of its answer.
#[frb(opaque)]
pub struct RoomRequest {
    frame: Vec<u8>,
    id: String,
    host: Key,
    seal: SealKey,
    /// The number the next frame of its answer must open at.
    next: Mutex<u64>,
}

impl RoomRequest {
    /// The signed request, as LinkRequest and LinkFollow carry it.
    #[frb(sync)]
    pub fn frame(&self) -> Vec<u8> {
        self.frame.clone()
    }

    /// The next frame of its answer (the opening answer first, then a
    /// follow's frames in the order they came), as the host signed it: its
    /// JSON body, opened. Each frame opens only at its own place, counted
    /// here, so one skipped, repeated or swapped doesn't. A refusal is the
    /// host's code and words.
    #[frb(sync)]
    pub fn open(&self, frame: Vec<u8>) -> Result<String, RoomError> {
        let number = {
            let mut next = self.next.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let number = *next;
            *next += 1;
            number
        };
        let frame = Frame::decode(&frame).map_err(|_| RoomError::bad_answer())?;
        let response = Response::check(frame, &self.host, &self.id).map_err(|_| RoomError::bad_answer())?;
        if response.header.status != Status::Ok {
            let code = if response.header.code.is_empty() { "error".to_owned() } else { response.header.code };
            return Err(RoomError { code, message: response.header.message });
        }
        if !response.header.sealed {
            return Err(RoomError::bad_answer());
        }
        let body = self.seal.open(&self.id, number, &response.body).map_err(|_| RoomError::bad_answer())?;
        String::from_utf8(body).map_err(|_| RoomError::bad_answer())
    }
}

/// [method] with the JSON [body] for the rooms [host] (its endpoint, 64
/// hex), asked as the device whose key is [device_key] (the tunnel key its
/// own Claktory knows it by) in the organization [org] (its key,
/// base64url), showing its [pass].
#[frb(sync)]
pub fn room_request(
    device_key: String,
    org: String,
    pass: String,
    host: String,
    method: String,
    body: String,
) -> Result<RoomRequest, RoomError> {
    let device = tunnel::parse_key(&device_key).map_err(RoomError::unmade)?;
    let org = Key::from_b64(&org).ok_or_else(|| RoomError::unmade("That isn't an organization's key."))?;
    let host = Key::from_hex(host.trim()).ok_or_else(|| RoomError::unmade("That isn't a Claktory's endpoint."))?;
    let seal = SealKey::new().map_err(RoomError::unmade)?;
    let mut id = [0_u8; 16];
    getrandom::fill(&mut id).map_err(RoomError::unmade)?;
    let from = Principal::Device { key: link::endpoint_key(&device), issuer: Issuer::Org(org) }.to_string();
    let creds = if pass.is_empty() { Vec::new() } else { vec![pass] };
    let frame = Request::sign_sealed(
        &SigningKey::from_bytes(&device.to_bytes()),
        &from,
        creds,
        &host,
        &method,
        body.as_bytes(),
        id,
        now(),
        &seal.public_b64(),
    );
    let id = serde_json::from_slice::<claktory_link::envelope::RequestHeader>(&frame.header)
        .map(|header| header.id)
        .map_err(|_| RoomError::unmade("The request couldn't be made."))?;
    Ok(RoomRequest { frame: frame.encode(), id, host, seal, next: Mutex::new(0) })
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|since| since.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use claktory_link::seal;

    fn host() -> SigningKey {
        SigningKey::from_bytes(&[7; 32])
    }

    fn host_hex() -> String {
        Key(host().verifying_key().to_bytes()).hex()
    }

    fn org() -> String {
        Key(SigningKey::from_bytes(&[9; 32]).verifying_key().to_bytes()).b64()
    }

    fn asked(request: &RoomRequest) -> claktory_link::envelope::RequestHeader {
        let frame = Frame::decode(&request.frame()).expect("a frame");
        serde_json::from_slice(&frame.header).expect("a header")
    }

    fn answer(request: &RoomRequest, number: u64, body: &str) -> Vec<u8> {
        let header = asked(request);
        let sealed = seal::seal(&header.seal, &header.id, number, body.as_bytes()).expect("sealed");
        let from = Principal::Claktory { key: Key(host().verifying_key().to_bytes()), org: None }.to_string();
        Response::sign_sealed(&host(), &from, &header.id, Status::Ok, &sealed, now()).encode()
    }

    fn request() -> RoomRequest {
        room_request(tunnel::generate_key(), org(), "pass".into(), host_hex(), "room.list".into(), "{}".into()).expect("made")
    }

    #[test]
    fn a_request_names_its_device_its_pass_and_a_key_of_its_own() {
        let key = tunnel::generate_key();
        let made = room_request(key.clone(), org(), "pass".into(), host_hex(), "room.read".into(), "{}".into()).expect("made");
        let header = asked(&made);
        let device = link::endpoint_key(&tunnel::parse_key(&key).expect("a key"));
        assert_eq!(header.key, device.b64());
        assert_eq!(header.from, Principal::Device { key: device, issuer: Issuer::Org(Key::from_b64(&org()).expect("org")) }.to_string());
        assert_eq!(header.creds, vec!["pass".to_owned()]);
        assert_eq!(header.to, host_hex());
        assert_eq!(header.method, "room.read");
        assert!(!header.seal.is_empty());
        assert_ne!(header.seal, asked(&request()).seal, "a key for each request");
    }

    #[test]
    fn each_frame_opens_only_at_its_place_in_the_answer() {
        let made = request();
        let first = answer(&made, 0, r#"{"rooms":[]}"#);
        assert_eq!(made.open(first.clone()).expect("opened"), r#"{"rooms":[]}"#);
        assert_eq!(made.open(first).expect_err("again").code, "bad_answer");
        assert_eq!(made.open(answer(&made, 3, "{}")).expect_err("one skipped").code, "bad_answer");
        assert_eq!(made.open(answer(&made, 3, r#"{"n":3}"#)).expect("at its place"), r#"{"n":3}"#);
        let other = request();
        assert_eq!(other.open(answer(&made, 0, "{}")).expect_err("another request's").code, "bad_answer");
    }

    #[test]
    fn a_refusal_is_the_hosts_code_and_an_unsealed_answer_isnt_taken() {
        let made = request();
        let header = asked(&made);
        let from = Principal::Claktory { key: Key(host().verifying_key().to_bytes()), org: None }.to_string();
        let refused = Response::sign(&host(), &from, &header.id, Status::Refused, "no_room", "Gone.", b"", now());
        let error = made.open(refused.encode()).expect_err("refused");
        assert_eq!((error.code.as_str(), error.message.as_str()), ("no_room", "Gone."));
        let plain = Response::sign(&host(), &from, &header.id, Status::Ok, "", "", b"{}", now());
        assert_eq!(made.open(plain.encode()).expect_err("not sealed").code, "bad_answer");
        let impostor = SigningKey::from_bytes(&[8; 32]);
        let sealed = seal::seal(&header.seal, &header.id, 2, b"{}").expect("sealed");
        let forged = Response::sign_sealed(&impostor, &from, &header.id, Status::Ok, &sealed, now());
        assert_eq!(made.open(forged.encode()).expect_err("another Claktory's").code, "bad_answer");
    }
}
