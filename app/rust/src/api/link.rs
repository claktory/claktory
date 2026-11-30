//! An organization identity's requests to its organization's Claktories,
//! for Dart (src/link.rs): its own device key, enrolling with
//! `org.enroll` and asking with `org.status`, and checking the pass an
//! answer brings before the app keeps it.

use flutter_rust_bridge::frb;

use crate::link::{self, Ask, Failed};
use crate::tunnel;

/// A new key for an organization identity, made on this device and used
/// for nothing else: the same form as [crate::api::tunnel::open_tunnel]'s
/// device key.
#[frb(sync)]
pub fn org_new_device_key() -> String {
    tunnel::generate_key()
}

/// The endpoint [device_key] dials as, 64 lower-case hex: what the
/// enrollment nonce and the door's ticket name.
#[frb(sync)]
pub fn org_endpoint_hex(device_key: String) -> anyhow::Result<String> {
    Ok(link::endpoint_key(&tunnel::parse_key(&device_key)?).hex())
}

/// Whether [pass] is the organization [org]'s (its key, base64url) pass
/// for [device_key], in force now. An answer that admits the device but
/// whose pass doesn't hold is a refusal: nothing of it is kept.
#[frb(sync)]
pub fn org_check_pass(pass: String, org: String, device_key: String) -> bool {
    let (Some(org), Ok(key)) = (claktory_link::Key::from_b64(&org), tunnel::parse_key(&device_key)) else { return false };
    link::pass_holds(&pass, &org, &key)
}

/// One of an organization's Claktories this device may go to.
pub struct OrgReachable {
    /// Its endpoint, 64 hex.
    pub endpoint: String,
    /// Its name in the organization's directory; may be empty.
    pub name: String,
    /// "org" (the organization's own, where its person is an admin),
    /// "chat" or "member".
    pub role: String,
}

/// Where an organization lets this device go, as it signed it.
pub struct OrgPlaces {
    /// With [iat], what tells newer places from a replay of older ones:
    /// take a pair higher than the last seen, or the same pair with the
    /// same places, never the same pair with others.
    pub serial: u64,
    /// When it was signed, Unix seconds; never before the pass.
    pub iat: i64,
    /// The device's person, as the organization knows them.
    pub person: String,
    pub places: Vec<OrgReachable>,
}

/// [sealed], the places the organization [org]'s (base64url) door or
/// Claktory answered, sealed to [device_key] and opened with it and its
/// [pass]: None when they aren't sealed to this device, the
/// organization's, for this device and person, and no older than the pass.
#[frb(sync)]
pub fn org_open_places(sealed: String, org: String, device_key: String, pass: String) -> Option<OrgPlaces> {
    let (Some(org), Ok(key)) = (claktory_link::Key::from_b64(&org), tunnel::parse_key(&device_key)) else { return None };
    let places = link::open_places(&sealed, &org, &key, &pass)?;
    Some(OrgPlaces {
        serial: places.serial,
        iat: places.iat,
        person: places.person,
        places: places
            .places
            .into_iter()
            .map(|place| OrgReachable {
                endpoint: place.endpoint,
                name: place.name,
                role: match place.role {
                    claktory_link::door::PlaceRole::Org => "org",
                    claktory_link::door::PlaceRole::Chat => "chat",
                    claktory_link::door::PlaceRole::Member => "member",
                }
                .to_string(),
            })
            .collect(),
    })
}

/// Asking an organization's door where this device may go: POST [url]
/// with [headers] and [body].
pub struct OrgReachRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

/// The request that asks the organization's [door] (its URL, from its
/// link) where the device [device_key] may go, signed with the device's
/// endpoint key now. Fails for a door that isn't https (or plain http to
/// this device).
#[frb(sync)]
pub fn org_reach_request(device_key: String, door: String) -> anyhow::Result<OrgReachRequest> {
    let reach = link::reach_request(&tunnel::parse_key(&device_key)?, &door)?;
    Ok(OrgReachRequest { url: reach.url.to_string(), headers: reach.headers, body: String::from_utf8(reach.body)? })
}

/// Why a request got no answer to use.
#[derive(Debug)]
pub struct LinkError {
    pub kind: LinkErrorKind,
    /// Refused, Later, Failed: the Claktory's code, such as
    /// `not_admitted`; empty otherwise.
    pub code: String,
    /// The Claktory's words, or why it couldn't be reached; may be empty.
    pub message: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum LinkErrorKind {
    /// It said no.
    Refused,
    /// Not now: try again later (`later`, `busy`).
    Later,
    /// It failed answering.
    Failed,
    /// It couldn't be reached, or turned this device away.
    Unreachable,
    /// What came back isn't its signed answer.
    BadAnswer,
}

/// Asks the organization [org]'s (base64url) Claktory [endpoint] (64 hex),
/// found through [relays], [addresses] and the link's [lookup] (none when
/// it names none), [method] with the JSON [body],
/// as the identity whose key is [device_key]: with its [pass] once it has
/// one, and through the door with its [ticket] when there's one. On an
/// endpoint of the identity's own, homed only on [relays], made for this
/// request and closed after it. The answer's JSON body.
#[allow(clippy::too_many_arguments)]
pub async fn link_request(
    device_key: String,
    org: String,
    endpoint: String,
    relays: Vec<String>,
    addresses: Vec<String>,
    lookup: String,
    ticket: Option<String>,
    pass: Option<String>,
    method: String,
    body: String,
) -> Result<String, LinkError> {
    let bad = |message: String| LinkError { kind: LinkErrorKind::Unreachable, code: String::new(), message };
    let device = tunnel::parse_key(&device_key).map_err(|error| bad(error.to_string()))?;
    let org = claktory_link::Key::from_b64(&org).ok_or_else(|| bad("That isn't an organization's key.".to_owned()))?;
    let to = claktory_link::Key::from_hex(endpoint.trim()).ok_or_else(|| bad("That isn't a Claktory's endpoint.".to_owned()))?;
    let relays = tunnel::relay_urls(&relays);
    let lookup = link::org_lookup(&lookup).map_err(|error| bad(error.to_string()))?;
    let addresses = addresses
        .iter()
        .map(|address| address.trim().parse())
        .collect::<Result<Vec<std::net::SocketAddr>, _>>()
        .map_err(|error| bad(format!("Not an address: {error}")))?;
    let answered = crate::api::tunnel::on_runtime(async move {
        let ask = Ask {
            device: &device,
            org,
            to,
            relays: &relays,
            addresses: &addresses,
            lookup: &lookup,
            ticket: ticket.as_deref(),
            pass: pass.as_deref(),
            method: &method,
            body: body.as_bytes(),
        };
        link::request(ask).await
    })
    .await
    .map_err(|error| bad(error.to_string()))?;
    match answered {
        Ok(body) => {
            String::from_utf8(body).map_err(|_| LinkError { kind: LinkErrorKind::BadAnswer, code: String::new(), message: String::new() })
        }
        Err(failed) => Err(failed.into()),
    }
}

impl From<Failed> for LinkError {
    fn from(failed: Failed) -> LinkError {
        use claktory_link::envelope::Status;
        match failed {
            Failed::Answered { status, code, message } => LinkError {
                kind: match status {
                    Status::Later => LinkErrorKind::Later,
                    Status::Error => LinkErrorKind::Failed,
                    Status::Refused | Status::Ok => LinkErrorKind::Refused,
                },
                code,
                message,
            },
            Failed::Unreachable(message) => LinkError { kind: LinkErrorKind::Unreachable, code: String::new(), message },
            Failed::BadAnswer => LinkError { kind: LinkErrorKind::BadAnswer, code: String::new(), message: String::new() },
        }
    }
}
