//! This device and its organization's Claktories: requests between
//! Claktories (`claktory-link/1`, crates/claktory-link) sent as one of the
//! device's organization identities, and the endpoint each such identity
//! dials from.
//!
//! An organization identity never meets the personal one on the wire: it
//! has a key of its own, made for it and used for nothing else, and its
//! endpoint homes only on the organization's relays and looks Claktories up
//! only in the organization's own lookup, so neither n0 nor Claktory's
//! relay hears of the organization's Claktories, and the organization never
//! sees the device's personal key.

use std::net::SocketAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use claktory_link::credentials::DevicePass;
use claktory_link::door;
use claktory_link::envelope::{self, Frame, Request, Response, Status};
use claktory_link::{Issuer, Key, Principal};
use claktory_lookup::{Lookup, Role};
use ed25519_dalek::SigningKey;
use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayConfig, RelayMap, RelayMode, RelayUrl, SecretKey};
use tokio::io::AsyncReadExt;

/// How long a request has to be dialled, sent and answered.
pub const PATIENCE: Duration = Duration::from_secs(30);

/// The endpoint the identity with [key] in the organization [org] dials
/// from: homed on the organization's [relays] only (as its link answer
/// writes them; none: direct addresses only, as an organization reached
/// only over its VPN is), each relay shown [ticket] when the
/// organization's door gave one and the identity's member statement
/// otherwise ([org_relays]), looking Claktories up only in [lookup]
/// ([org_lookup]).
pub async fn org_endpoint(key: SecretKey, org: Key, relays: &[String], ticket: Option<&str>, lookup: &Lookup) -> anyhow::Result<Endpoint> {
    let endpoint = Endpoint::builder(presets::Minimal)
        .relay_mode(org_relays(relays, org, ticket))
        .secret_key(key)
        .transport_config(crate::tunnel::device_transport())
        .bind()
        .await?;
    claktory_lookup::apply(&endpoint, lookup, Role::Resolve)?;
    Ok(endpoint)
}

/// The lookup an organization's link names ([written], its `lookup`): its
/// pkarr relay, each request signed with the identity's key; none when it
/// names none. Never n0's.
pub fn org_lookup(written: &str) -> anyhow::Result<Lookup> {
    match written.trim() {
        "" => Ok(Lookup::None),
        url => Ok(Lookup::Url { url: lookup_url(url)?, sign: true }),
    }
}

/// [text] as a lookup's URL: https, or plain http only to this device
/// itself.
pub fn lookup_url(text: &str) -> anyhow::Result<url::Url> {
    let url = url::Url::parse(text).map_err(|error| anyhow::anyhow!("not a lookup URL ({text}): {error}"))?;
    if !claktory_lookup::allowed(&url) {
        anyhow::bail!("not a lookup URL ({text}): only https is taken");
    }
    Ok(url)
}

/// The organization's relays as iroh takes them. Each connection to one
/// carries what lets its door through (06 §C): the door's [ticket] while
/// the device isn't listed yet, and otherwise the identity's statement
/// that it's [org]'s, signed by its endpoint key over the relay's URL as
/// the link answer writes it, byte for byte, the organization's key and
/// the time ([member_statement]).
fn org_relays(relays: &[String], org: Key, ticket: Option<&str>) -> RelayMode {
    let relays = relays_as_written(relays);
    if relays.is_empty() {
        return RelayMode::Disabled;
    }
    let map: RelayMap = relays
        .into_iter()
        .map(|(url, written)| {
            let config = RelayConfig::from(url);
            match ticket {
                Some(ticket) => config.with_auth_token(ticket),
                None => config.with_authorization(door::member_tag(written, &org), member_statement(written.to_owned(), org)),
            }
        })
        .collect();
    RelayMode::Custom(map)
}

/// The relays among [relays] an organization may use, each once, with the
/// text that named it first: a relay's URL is read into a normal form, and
/// a member statement is signed over the text the door was named by. Over
/// https, or in the clear only to this machine by its address
/// (`door::org_relay_allowed`, as factoryd takes them).
pub fn relays_as_written(relays: &[String]) -> Vec<(RelayUrl, &str)> {
    let mut found: Vec<(RelayUrl, &str)> = Vec::new();
    for relay in relays {
        if let Ok(url) = relay.parse::<RelayUrl>()
            && door::org_relay_allowed(&url)
            && !found.iter().any(|(seen, _)| *seen == url)
        {
            found.push((url, relay));
        }
    }
    found
}

/// What the identity says when it connects to [relay] (written as its
/// organization's link answer names it): that it's the organization
/// [org]'s, signed by its endpoint key at that moment.
fn member_statement(relay: String, org: Key) -> impl Fn(&SecretKey) -> String + Send + Sync + 'static {
    move |key| door::member_statement(&signing_key(key), &relay, &org, u64::try_from(now()).unwrap_or_default())
}

/// The key an identity signs its requests with: its endpoint's own.
fn signing_key(key: &SecretKey) -> SigningKey {
    SigningKey::from_bytes(&key.to_bytes())
}

/// Its endpoint, as a link key.
pub fn endpoint_key(key: &SecretKey) -> Key {
    Key(*key.public().as_bytes())
}

/// Whether [pass] is the organization [org]'s pass for the device [key],
/// in force now: what an answer that admits the device must carry before
/// the app keeps it.
pub fn pass_holds(pass: &str, org: &Key, key: &SecretKey) -> bool {
    DevicePass::verify(pass, org, &endpoint_key(key), now()).is_ok()
}

/// Where the organization [org] lets the device [key] go: [sealed], places
/// from its door or its Claktory sealed to this device, unsealed with its
/// key and opened with the organization's key this device keeps, never the
/// one the text names. Only places for this device and its person, no
/// older than [pass], which must hold now. None for anything else,
/// unsealed places included.
pub fn open_places(sealed: &str, org: &Key, key: &SecretKey, pass: &str) -> Option<door::Places> {
    let pass = DevicePass::verify(pass, org, &endpoint_key(key), now()).ok()?;
    door::Places::open(sealed, org, &signing_key(key), &pass)
}

/// A request to an organization's door, as sent: POST [url] with
/// [headers] and [body].
pub struct Reach {
    pub url: url::Url,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// What asking the organization's [door] where the device [key] may go
/// sends, signed with the device's endpoint key now. Fails for a door that
/// isn't https (or plain http to this computer), or names a user, a query
/// or a fragment.
pub fn reach_request(key: &SecretKey, door: &str) -> anyhow::Result<Reach> {
    let door = url::Url::parse(door).map_err(|error| anyhow::anyhow!("not a door ({door}): {error}"))?;
    if !claktory_lookup::allowed(&door)
        || !door.username().is_empty()
        || door.password().is_some()
        || door.query().is_some()
        || door.fragment().is_some()
    {
        anyhow::bail!("not a door ({door})");
    }
    let url = door.join(door::REACH_PATH)?;
    let body = b"{}".to_vec();
    let time = u64::try_from(now()).unwrap_or(0);
    let headers = door::sign_reach(&signing_key(key), "POST", url.path(), time, &body)
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect();
    Ok(Reach { url, headers, body })
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64)
}

/// One request, as the identity whose key is [device] in the organization
/// [org].
pub struct Ask<'a> {
    pub device: &'a SecretKey,
    pub org: Key,
    /// The Claktory asked.
    pub to: Key,
    /// The organization's relays, as its link answer writes them.
    pub relays: &'a [String],
    pub addresses: &'a [SocketAddr],
    pub lookup: &'a Lookup,
    /// The door's ticket, while the device isn't one of the organization's
    /// yet and the organization has a door.
    pub ticket: Option<&'a str>,
    /// The device's pass, once it has one.
    pub pass: Option<&'a str>,
    pub method: &'a str,
    pub body: &'a [u8],
}

/// Why a request got no answer the app can use.
#[derive(Debug, PartialEq, Eq)]
pub enum Failed {
    /// The Claktory answered, and said no, not now or that it failed: its
    /// code and its words.
    Answered { status: Status, code: String, message: String },
    /// It couldn't be reached, or it turned the device away: why.
    Unreachable(String),
    /// What came back isn't the Claktory's signed answer to this request.
    BadAnswer,
}

/// Sends [ask] and waits for its answer: the body of an answer that's ok.
pub async fn request(ask: Ask<'_>) -> Result<Vec<u8>, Failed> {
    let unreachable = |error: &dyn std::fmt::Display| Failed::Unreachable(error.to_string());
    let from = Principal::Device { key: endpoint_key(ask.device), issuer: Issuer::Org(ask.org) }.to_string();
    let creds = ask.pass.map(str::to_owned).into_iter().collect();
    let mut id = [0_u8; 16];
    getrandom::fill(&mut id).map_err(|error| unreachable(&error))?;
    let frame = Request::sign(&signing_key(ask.device), &from, creds, &ask.to, ask.method, ask.body, id, now());
    let request_id = serde_json::from_slice::<envelope::RequestHeader>(&frame.header).map(|header| header.id).unwrap_or_default();

    let endpoint =
        org_endpoint(ask.device.clone(), ask.org, ask.relays, ask.ticket, ask.lookup).await.map_err(|error| unreachable(&error))?;
    let target = EndpointId::from_bytes(&ask.to.0).map_err(|error| unreachable(&error))?;
    let mut addr = EndpointAddr::new(target);
    for (relay, _) in relays_as_written(ask.relays) {
        addr = addr.with_relay_url(relay);
    }
    for address in ask.addresses {
        addr = addr.with_ip_addr(*address);
    }
    let exchanged = tokio::time::timeout(PATIENCE, exchange(&endpoint, addr, &frame)).await;
    endpoint.close().await;
    let answer = match exchanged {
        Err(_) => return Err(Failed::Unreachable(format!("Nothing answered within {} seconds.", PATIENCE.as_secs()))),
        Ok(Err(error)) => return Err(unreachable(&error)),
        Ok(Ok(None)) => return Err(Failed::BadAnswer),
        Ok(Ok(Some(answer))) => answer,
    };
    let response = Response::check(answer, &ask.to, &request_id).map_err(|_| Failed::BadAnswer)?;
    match response.header.status {
        Status::Ok => Ok(response.body),
        status => Err(Failed::Answered { status, code: response.header.code, message: response.header.message }),
    }
}

/// The frame sent on a stream of its own, and the one that answers it
/// (None: one past the limits).
async fn exchange(endpoint: &Endpoint, addr: EndpointAddr, frame: &Frame) -> anyhow::Result<Option<Frame>> {
    let connection = endpoint.connect(addr, envelope::ALPN).await?;
    let (mut send, mut receive) = connection.open_bi().await?;
    send.write_all(&frame.encode()).await?;
    send.finish()?;
    let answer = read_frame(&mut receive).await;
    connection.close(0u32.into(), b"done");
    answer
}

async fn read_frame(receive: &mut iroh::endpoint::RecvStream) -> anyhow::Result<Option<Frame>> {
    let header_len = receive.read_u32().await? as usize;
    if header_len > envelope::MAX_HEADER {
        return Ok(None);
    }
    let mut header = vec![0; header_len];
    receive.read_exact(&mut header).await?;
    let mut signature = [0_u8; 64];
    receive.read_exact(&mut signature).await?;
    let body_len = receive.read_u32().await? as usize;
    if body_len > envelope::MAX_BODY {
        return Ok(None);
    }
    let mut body = vec![0; body_len];
    receive.read_exact(&mut body).await?;
    Ok(Some(Frame { header, signature, body }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use claktory_link::signed::public;

    /// A Claktory of the organization on this computer, answering every
    /// request with [answer] for what it asked (its checked header and
    /// body), signed with its own key ([forged]: another's); and what it
    /// was asked.
    async fn claktory<F>(
        answer: F,
        forged: bool,
    ) -> (Endpoint, Key, tokio::sync::mpsc::UnboundedReceiver<(envelope::RequestHeader, Vec<u8>)>)
    where
        F: Fn(&envelope::RequestHeader, &[u8]) -> (Status, String, Vec<u8>) + Send + Sync + 'static,
    {
        let secret = SecretKey::generate();
        let key = endpoint_key(&secret);
        let signer = if forged { SigningKey::from_bytes(&[9; 32]) } else { signing_key(&secret) };
        let endpoint = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .secret_key(secret)
            .alpns(vec![envelope::ALPN.to_vec()])
            .bind()
            .await
            .unwrap();
        let (asked, heard) = tokio::sync::mpsc::unbounded_channel();
        let server = endpoint.clone();
        tokio::spawn(async move {
            while let Some(incoming) = server.accept().await {
                let Ok(connection) = incoming.await else { continue };
                let Ok((mut send, mut receive)) = connection.accept_bi().await else { continue };
                let Ok(Some(frame)) = read_frame(&mut receive).await else { continue };
                let checked = Request::check(frame, &key, now()).expect("a request signed for this Claktory");
                let header = checked.header().clone();
                assert_eq!(header.key, checked.key().b64());
                let body = checked.into_body();
                let (status, code, reply) = answer(&header, &body);
                let from = Principal::Claktory { key, org: None }.to_string();
                let frame = Response::sign(&signer, &from, &header.id, status, &code, "", &reply, now());
                let _ = asked.send((header, body));
                send.write_all(&frame.encode()).await.unwrap();
                send.finish().unwrap();
                let _ = connection.closed().await;
            }
        });
        (endpoint, key, heard)
    }

    /// The organization's signing key, this device's key, and a pass for
    /// it of serial 3, issued a minute ago.
    fn admitted() -> (SigningKey, SecretKey, String) {
        let org = SigningKey::from_bytes(&[7; 32]);
        let device = SecretKey::generate();
        let pass = DevicePass {
            v: 1,
            org: public(&org).b64(),
            device: endpoint_key(&device).hex(),
            person: "ana@acme.com".into(),
            sub: "g-ana".into(),
            iat: now() - 60,
            exp: None,
            serial: 3,
        }
        .issue(&org);
        (org, device, pass)
    }

    fn places(org: &SigningKey, device: &SecretKey, endpoints: &[&str]) -> door::Places {
        door::Places {
            v: 1,
            org: public(org).b64(),
            device: endpoint_key(device).hex(),
            person: "ana@acme.com".into(),
            places: endpoints
                .iter()
                .map(|endpoint| door::Place { endpoint: (*endpoint).into(), name: "Sales".into(), role: door::PlaceRole::Member })
                .collect(),
            iat: now(),
            serial: 3,
        }
    }

    #[test]
    fn the_places_open_with_the_kept_organization_key_for_this_device_and_its_pass() {
        let (org, device, pass) = admitted();
        let sales = "aa".repeat(32);
        let sealed = |places: door::Places, by: &SigningKey| door::seal(&places.sign(by), &endpoint_key(&device)).unwrap();
        let text = sealed(places(&org, &device, &[&sales]), &org);
        let opened = open_places(&text, &public(&org), &device, &pass).expect("the organization's places for this device");
        assert_eq!(opened.places.iter().map(|place| place.endpoint.as_str()).collect::<Vec<_>>(), [sales.as_str()]);

        let rogue = SigningKey::from_bytes(&[8; 32]);
        assert!(open_places(&sealed(places(&rogue, &device, &[&sales]), &rogue), &public(&org), &device, &pass).is_none(), "another key");
        assert!(open_places(&text, &public(&org), &SecretKey::generate(), &pass).is_none(), "another device");
        assert!(open_places(&text, &public(&org), &device, "not a pass").is_none(), "no pass that holds");
        assert!(open_places(&places(&org, &device, &[&sales]).sign(&org), &public(&org), &device, &pass).is_none(), "not sealed");
        let odd = sealed(places(&org, &device, &[&sales, "not an endpoint"]), &org);
        assert!(open_places(&odd, &public(&org), &device, &pass).is_none(), "an endpoint that isn't one");
    }

    #[test]
    fn a_reach_request_is_signed_by_the_devices_endpoint_key_for_the_doors_path() {
        let device = SecretKey::generate();
        let Reach { url, headers, body } = reach_request(&device, "https://r1.acme.example/door/").unwrap();
        assert_eq!(url.as_str(), "https://r1.acme.example/door/v1/reach");
        assert_eq!(body, b"{}");
        let header = |name: &str| headers.iter().find(|(header, _)| header == name).map(|(_, value)| value.as_str()).unwrap();
        let signed = door::SignedByEndpoint {
            endpoint: header(door::ENDPOINT_HEADER),
            time: header("Claktory-Time"),
            signature: header("Claktory-Signature"),
        };
        let verified = door::verify_reach(signed, "POST", "/door/v1/reach", &body).expect("signed as the door checks it");
        assert_eq!(verified.endpoint, endpoint_key(&device));
        assert!(door::verify_reach(signed, "POST", "/other/v1/reach", &body).is_none());

        assert!(reach_request(&device, "http://r1.acme.example/door/").is_err(), "plain http elsewhere");
        assert!(reach_request(&device, "http://127.0.0.1:7600/door/").is_ok(), "plain http on this computer");
        assert!(reach_request(&device, "https://r1.acme.example/door/?x=1").is_err());
    }

    fn addresses(endpoint: &Endpoint) -> Vec<SocketAddr> {
        endpoint.bound_sockets().into_iter().map(|socket| SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), socket.port())).collect()
    }

    #[tokio::test]
    async fn a_request_goes_as_the_identitys_device_signed_with_its_own_key_with_its_pass() {
        let (server, to, mut heard) = claktory(|_, _| (Status::Ok, String::new(), br#"{"state":"waiting"}"#.to_vec()), false).await;
        let device = SecretKey::generate();
        let org = public(&SigningKey::from_bytes(&[7; 32]));
        let addresses = addresses(&server);
        let ask = Ask {
            device: &device,
            org,
            to,
            relays: &[],
            addresses: &addresses,
            lookup: &Lookup::None,
            ticket: None,
            pass: Some("the pass"),
            method: "org.status",
            body: b"{}",
        };
        assert_eq!(request(ask).await.unwrap(), br#"{"state":"waiting"}"#);
        let (header, body) = heard.recv().await.unwrap();
        assert_eq!(header.from, format!("device:{}@org.{}", endpoint_key(&device).hex(), org.b64()));
        assert_eq!(header.key, endpoint_key(&device).b64(), "the endpoint's own key signs");
        assert_eq!(header.creds, vec!["the pass".to_owned()]);
        assert_eq!((header.method.as_str(), body.as_slice()), ("org.status", &b"{}"[..]));
        server.close().await;
    }

    #[tokio::test]
    async fn a_refusal_comes_back_with_its_code() {
        let (server, to, _heard) = claktory(|_, _| (Status::Refused, "not_admitted".to_owned(), b"{}".to_vec()), false).await;
        let device = SecretKey::generate();
        let addresses = addresses(&server);
        let ask = Ask {
            device: &device,
            org: Key([7; 32]),
            to,
            relays: &[],
            addresses: &addresses,
            lookup: &Lookup::None,
            ticket: None,
            pass: None,
            method: "org.enroll",
            body: b"{}",
        };
        let Err(Failed::Answered { status, code, .. }) = request(ask).await else { panic!("refused") };
        assert_eq!((status, code.as_str()), (Status::Refused, "not_admitted"));
        server.close().await;
    }

    #[tokio::test]
    async fn an_answer_not_signed_by_the_claktory_asked_is_no_answer() {
        let (server, to, _heard) = claktory(|_, _| (Status::Ok, String::new(), br#"{"state":"admitted"}"#.to_vec()), true).await;
        let device = SecretKey::generate();
        let addresses = addresses(&server);
        let ask = Ask {
            device: &device,
            org: Key([7; 32]),
            to,
            relays: &[],
            addresses: &addresses,
            lookup: &Lookup::None,
            ticket: None,
            pass: None,
            method: "org.enroll",
            body: b"{}",
        };
        assert_eq!(request(ask).await, Err(Failed::BadAnswer));
        server.close().await;
    }

    #[test]
    fn each_relay_hears_the_identitys_statement_over_its_url_as_written_or_the_doors_ticket() {
        let device = SecretKey::generate();
        let org = public(&SigningKey::from_bytes(&[7; 32]));
        let written = vec![
            "https://R1.acme.example".to_owned(),
            "https://r1.acme.example/".to_owned(),
            "https://r2.acme.example/door/".to_owned(),
            "not a relay".to_owned(),
            "ftp://r3.acme.example/".to_owned(),
            "http://r4.acme.example/".to_owned(),
        ];
        let RelayMode::Custom(map) = org_relays(&written, org, None) else { panic!("the organization's relays") };
        let urls: Vec<RelayUrl> = map.urls();
        assert_eq!(urls.len(), 2, "each relay once, https only: {urls:?}");
        for (relay, text) in
            [("https://r1.acme.example/", "https://R1.acme.example"), ("https://r2.acme.example/door/", "https://r2.acme.example/door/")]
        {
            let config = map.get(&relay.parse().unwrap()).expect(relay);
            assert_eq!(config.auth_token, None);
            let statement = config.authorization.as_ref().expect("a statement").header_value(&device);
            let said = door::verify_member_statement(&statement, text, &endpoint_key(&device)).expect("over the relay as first written");
            assert_eq!(said.org, org);
            assert!(said.time.abs_diff(now() as u64) <= 5);
            if relay != text {
                assert_eq!(door::verify_member_statement(&statement, relay, &endpoint_key(&device)), None, "not over its normal form");
            }
        }

        // Made again, the same: a relay map given them again changes nothing.
        let RelayMode::Custom(again) = org_relays(&written, org, None) else { panic!("the organization's relays") };
        assert_eq!(map.relays::<Vec<_>>(), again.relays::<Vec<_>>());
        let RelayMode::Custom(other) = org_relays(&written, Key([8; 32]), None) else { panic!("the organization's relays") };
        assert_ne!(map.relays::<Vec<_>>(), other.relays::<Vec<_>>(), "another organization's say something else");

        let RelayMode::Custom(map) = org_relays(&written, org, Some("the ticket")) else { panic!("the organization's relays") };
        for config in map.relays::<Vec<_>>() {
            assert_eq!(config.auth_token.as_deref(), Some("the ticket"), "the ticket while the device isn't listed");
            assert!(config.authorization.is_none());
        }
        assert!(matches!(org_relays(&["not a relay".to_owned()], org, None), RelayMode::Disabled));
    }

    #[test]
    fn an_organizations_relays_are_https_or_on_this_machine_by_its_address() {
        let written: Vec<String> = [
            "https://r1.acme.example/",
            "http://127.0.0.1:7842/",
            "http://[::1]:7842/",
            "http://localhost:7842/",
            "http://127.0.0.1.nip.io/",
            "http://127.0.0.1@evil.example/",
            "http://user@127.0.0.1:7842/",
            "http://[::ffff:127.0.0.1]:7842/",
            "http://[::ffff:10.0.0.1]/",
            "http://10.0.0.4/",
            "http://192.168.1.2/",
            "http://relay.acme.example/",
            "http://0.0.0.0/",
            "http://[::]/",
        ]
        .map(str::to_owned)
        .into();
        let kept: Vec<&str> = relays_as_written(&written).into_iter().map(|(_, text)| text).collect();
        assert_eq!(kept, ["https://r1.acme.example/", "http://127.0.0.1:7842/", "http://[::1]:7842/"]);
    }

    #[test]
    fn a_pass_holds_only_from_its_organization_for_this_device() {
        let org = SigningKey::from_bytes(&[7; 32]);
        let device = SecretKey::generate();
        let pass = |device: &SecretKey, org_key: &SigningKey| {
            DevicePass {
                v: 1,
                org: public(org_key).b64(),
                device: endpoint_key(device).hex(),
                person: "ana@urcompany.com".into(),
                sub: "1077".into(),
                iat: now(),
                exp: None,
                serial: 1,
            }
            .issue(org_key)
        };
        assert!(pass_holds(&pass(&device, &org), &public(&org), &device));
        assert!(!pass_holds(&pass(&SecretKey::generate(), &org), &public(&org), &device), "another device's");
        let other = SigningKey::from_bytes(&[8; 32]);
        assert!(!pass_holds(&pass(&device, &other), &public(&org), &device), "another organization's");
        assert!(!pass_holds("not a pass", &public(&org), &device));
    }

    #[test]
    fn the_signing_key_is_the_endpoints() {
        let device = SecretKey::generate();
        assert_eq!(public(&signing_key(&device)), endpoint_key(&device));
    }

    #[test]
    fn an_organization_identity_homes_only_on_its_organizations_relays_with_its_ticket() {
        let relay: RelayUrl = "https://relay.acme.example/".parse().unwrap();
        let RelayMode::Custom(map) = org_relays(&[relay.to_string()], Key([7; 32]), Some("ticket")) else { panic!("custom") };
        assert_eq!(map.urls::<Vec<_>>(), vec![relay.clone()]);
        assert_eq!(map.get(&relay).unwrap().auth_token.as_deref(), Some("ticket"));
        assert!(matches!(org_relays(&[], Key([7; 32]), None), RelayMode::Disabled), "none: never Claktory's or n0's");
    }

    #[test]
    fn an_organization_identity_looks_up_only_in_its_organizations_lookup_signed_or_nowhere() {
        assert_eq!(
            org_lookup("https://acme.example/pkarr").unwrap(),
            Lookup::Url { url: "https://acme.example/pkarr".parse().unwrap(), sign: true }
        );
        assert_eq!(org_lookup("").unwrap(), Lookup::None, "never n0's");
        assert!(org_lookup("ftp://acme.example/pkarr").is_err());
        assert!(org_lookup("http://acme.example/pkarr").is_err(), "plain http only to this device");
        assert!(org_lookup("http://127.0.0.1:7600/pkarr").is_ok());
        assert!(org_lookup("acme.example").is_err());
    }
}
