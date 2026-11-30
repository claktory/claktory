//! Links between Claktories (`claktory-link/1`): requests signed by the
//! identity asking, served by the Claktory they're sent to, which checks
//! them itself (`claktory_link::envelope`). One request and one response
//! per stream, or for a follow (`Streamed`), one request and a response
//! frame for each thing that happens, until either end stops.
//!
//! - **Who gets in.** Only endpoints this Claktory trusts (`Trust`): the
//!   gate turns every other key away right after the handshake, before a
//!   frame, and each request is checked again.
//! - **Who's asking.** A request's key must speak for the principal it
//!   names (`Trust::speaks_for`): a Claktory by its own endpoint, listed; a
//!   device by a pass its organization signed and didn't revoke; an agent by
//!   a certificate from a listed Claktory; the organization by its key.
//! - **What it may do.** Each method is served with the permission it
//!   needs and where it acts (`Served`), and the dispatcher checks the
//!   caller's grants for that before the method runs (`crate::grants`), so
//!   no method can forget to. A method this Claktory doesn't serve is
//!   answered `unknown_method`.
//!
//! Nothing is trusted until the organization's documents say so: a
//! personal Claktory lets no one in.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use claktory_link::credentials::{AgentCertificate, DevicePass};
use claktory_link::envelope::{self, Frame, Problem, Replays, Request, Response, Status};
use claktory_link::{Issuer, Key, Place, Principal};
use ed25519_dalek::SigningKey;
use factory_protocol::v1;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use tokio::io::AsyncReadExt;

use crate::factory::Factory;
use crate::grants::{Decision, Grant, Permission, RoomAct};
use crate::locking::lock;

pub use claktory_link::envelope::ALPN;

#[doc(hidden)]
pub mod follows;

/// How long one request may take to arrive and be answered.
const PATIENCE: Duration = Duration::from_secs(30);
/// Requests served at once, per connection.
const STREAMS_AT_ONCE: usize = 8;
/// Requests a device's own Claktory carries for it: this many a second,
/// after a first `CARRIED_AT_ONCE`.
const CARRIED_A_SECOND: f64 = 4.0;
const CARRIED_AT_ONCE: f64 = 20.0;

/// Who a request came from, as the serving Claktory checked it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    /// Whose grants it asks with: a device's person, an agent, a Claktory,
    /// the organization.
    pub principal: Principal,
    /// The device it came through, when a person asked.
    pub device: Option<Principal>,
}

/// Why a method didn't answer: the response's code and words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub status: Status,
    pub code: String,
    pub message: String,
}

impl Refusal {
    pub fn refused(code: &str, message: &str) -> Refusal {
        Refusal { status: Status::Refused, code: code.to_owned(), message: message.to_owned() }
    }
}

type Answer = Pin<Box<dyn Future<Output = Result<Vec<u8>, Refusal>> + Send>>;

/// A method this Claktory serves: given who called, where it acts (as
/// checked) and the body (JSON), its answer's body (JSON).
pub type Method = Arc<dyn Fn(Arc<Factory>, Caller, Place, Vec<u8>) -> Answer + Send + Sync>;

/// Where a request to a method acts, read from its body (JSON).
pub type Where = Arc<dyn Fn(&Factory, &[u8]) -> Result<Place, Refusal> + Send + Sync>;

/// What a caller needs for a method to run.
#[derive(Clone)]
pub enum Need {
    /// A grant of the permission on the place the body names.
    Grant(Permission, Where),
    /// A Claktory asking for itself: the place is its own.
    ItsOwn,
    /// The organization itself: the place is this Claktory.
    Organization,
    /// Anyone the gate lets in, unproven: the caller is only the key that
    /// signed, as a device of this Claktory's organization, within
    /// `State::unproven_turn`'s limits. A Claktory that
    /// serves such a method lets every key past its gate.
    Unproven,
    /// Anyone whose key speaks for them, granted or not: the method answers
    /// only with what's theirs. The place is this Claktory.
    Verified,
}

/// What else a method asks of where it's served and how it's asked.
#[derive(Clone, Copy, Default)]
pub struct Terms {
    /// Served only while this says so; answered `unknown_method` otherwise.
    pub when: Option<fn(&Factory) -> bool>,
    /// A person's device must name a key its answer is sealed to
    /// (`claktory_link::seal`), and be one the organization lists for
    /// that person.
    pub sealed_for_devices: bool,
}

/// A method as it's served: what it needs, and the method.
#[derive(Clone)]
pub struct Served {
    pub need: Need,
    pub method: Method,
}

impl Served {
    /// A method that acts on this Claktory itself, for a caller granted
    /// `permission` on it.
    pub fn here(permission: Permission, method: Method) -> Served {
        let place: Where = Arc::new(|factory: &Factory, _: &[u8]| this_place(factory));
        Served { need: Need::Grant(permission, place), method }
    }
}

type Opening = Pin<Box<dyn Future<Output = Result<Stream, Refusal>> + Send>>;

/// A method that answers with a stream of frames (a follow): given who
/// called, the key that signed, where it acts (as checked) and the body,
/// the stream.
pub type Streamed = Arc<dyn Fn(Arc<Factory>, Caller, Key, Place, Vec<u8>) -> Opening + Send + Sync>;

/// A stream's frames (JSON): the first, then each that comes on `frames`
/// until it closes. `open` is held while the stream is, and dropped when
/// either end stops it.
pub struct Stream {
    pub first: Vec<u8>,
    pub frames: tokio::sync::mpsc::Receiver<Vec<u8>>,
    pub open: Box<dyn Send>,
}

fn this_place(factory: &Factory) -> Result<Place, Refusal> {
    here(factory).map(Place::Claktory).ok_or_else(|| Refusal { status: Status::Error, code: "internal".to_owned(), message: String::new() })
}

/// What this Claktory takes from its organization's documents: whose word
/// it takes, and what they may do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trust {
    /// The organization this Claktory belongs to: its key.
    pub org: Option<Key>,
    /// The organization's Claktories, by endpoint (its directory).
    pub claktories: HashSet<Key>,
    /// Where each of them is reached inside the organization (directory
    /// addresses), dialed before its relays.
    pub addresses: HashMap<Key, Vec<String>>,
    /// The organization's relays.
    pub relays: Vec<String>,
    /// The organization's lookup (directory `lookup`): a pkarr relay's URL,
    /// asked with signed requests. None: nothing is published or looked up.
    pub lookup: Option<String>,
    /// Devices whose passes no longer count.
    pub revoked_devices: HashSet<Key>,
    /// The organization's grants on this Claktory.
    pub grants: Vec<Grant>,
    /// The organization's people, by email: the Google account (`sub`)
    /// each is pinned to. A device's pass speaks for its person only with
    /// the same `sub`.
    pub people: HashMap<String, String>,
    /// The people's devices, by endpoint, none revoked: on a Claktory in an
    /// organization, the only devices let in (`crate::org::members`).
    pub devices: HashMap<Key, Listing>,
}

/// A device the organization lists, under its person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    /// Its person's email, in lower case.
    pub email: String,
    /// Its person's name, as the organization gives it; may be empty.
    pub person: String,
    /// Its own name, as the organization gives it; may be empty.
    pub name: String,
}

impl Trust {
    /// Who `key` speaks for, if it speaks for `from` with `creds` at
    /// `now`: the caller, or why not (a response code).
    pub fn speaks_for(&self, from: &str, key: &Key, creds: &[String], now: i64) -> Result<Caller, &'static str> {
        let from: Principal = from.parse().map_err(|_| "bad_request")?;
        let caller = |principal| Ok(Caller { principal, device: None });
        match &from {
            Principal::Claktory { key: claktory, org } if claktory == key && *org == self.org && self.claktories.contains(key) => {
                caller(from)
            }
            Principal::Organization(org) if Some(*org) == self.org && org == key => caller(from),
            Principal::Device { key: device, issuer: Issuer::Org(org) } if device == key && Some(*org) == self.org => {
                if self.revoked_devices.contains(device) {
                    return Err("revoked");
                }
                let pass = creds.iter().find_map(|text| DevicePass::verify(text, org, device, now).ok()).ok_or("bad_credentials")?;
                if self.people.get(&pass.person.to_ascii_lowercase()) != Some(&pass.sub) {
                    return Err("bad_credentials");
                }
                let person = pass.person().ok_or("bad_credentials")?;
                Ok(Caller { principal: person, device: Some(from) })
            }
            Principal::Agent { claktory, .. } if self.claktories.contains(claktory) => {
                let named = creds.iter().find_map(|text| AgentCertificate::verify(text, claktory, key, now).ok());
                if named.as_ref() == Some(&from) { caller(from) } else { Err("bad_credentials") }
            }
            _ => Err("bad_credentials"),
        }
    }
}

/// The links' state: whom the gate lets in, what's served, what was seen.
#[derive(Default)]
pub(crate) struct State {
    /// This Claktory's endpoint key, read once.
    key: std::sync::OnceLock<SigningKey>,
    trust: Mutex<Trust>,
    methods: Mutex<HashMap<String, Served>>,
    terms: Mutex<HashMap<String, Terms>>,
    streams: Mutex<HashMap<String, (Need, Streamed)>>,
    /// The rooms followed here (`crate::rooms::live`).
    rooms: crate::rooms::live::Live,
    /// Follows carried for this Claktory's devices, by device.
    carried_follows: follows::Counts,
    replays: Mutex<Replays>,
    /// What each device may still have carried now.
    carried: Mutex<Buckets>,
    /// What unproven requests (`Need::Unproven`) may still be taken now:
    /// from each key, from each endpoint that brings them, from everyone;
    /// and how many run at once.
    unproven_keys: Mutex<Buckets>,
    unproven_peers: Mutex<Buckets>,
    unproven_everyone: Mutex<Option<Bucket>>,
    unproven_running: std::sync::OnceLock<Arc<tokio::sync::Semaphore>>,
}

/// How many requests unproven keys may have served: from one key, from one
/// endpoint (a minute each), from everyone (a second), and at once.
const UNPROVEN_KEY_A_MINUTE: f64 = 10.0;
const UNPROVEN_PEER_A_MINUTE: f64 = 30.0;
const UNPROVEN_A_SECOND: f64 = 10.0;
const UNPROVEN_AT_ONCE: usize = 8;
/// The most keys a rate is kept for; past it, a new key waits until some
/// fill up again and are forgotten.
const MOST_COUNTED: usize = 4096;

/// What may still be taken now, refilling at a steady rate up to a most.
#[derive(Clone, Copy, Debug)]
struct Bucket {
    left: f64,
    since: std::time::Instant,
}

impl Bucket {
    fn full(most: f64, now: std::time::Instant) -> Bucket {
        Bucket { left: most, since: now }
    }

    fn now(&self, most: f64, a_second: f64, now: std::time::Instant) -> f64 {
        (self.left + now.duration_since(self.since).as_secs_f64() * a_second).min(most)
    }

    /// Takes one, if there's one left.
    fn take(&mut self, most: f64, a_second: f64, now: std::time::Instant) -> bool {
        let left = self.now(most, a_second, now);
        if left < 1.0 {
            return false;
        }
        *self = Bucket { left: left - 1.0, since: now };
        true
    }
}

/// A bucket for each key, at most `MOST_COUNTED` of them.
#[derive(Debug, Default)]
struct Buckets(HashMap<Key, Bucket>);

impl Buckets {
    /// Takes one from `key`'s bucket of `most`, refilling at `a_second`.
    fn take(&mut self, key: Key, most: f64, a_second: f64) -> bool {
        let now = std::time::Instant::now();
        if self.0.len() >= MOST_COUNTED && !self.0.contains_key(&key) {
            self.0.retain(|_, bucket| bucket.now(most, a_second, now) < most);
            if self.0.len() >= MOST_COUNTED {
                return false;
            }
        }
        self.0.entry(key).or_insert_with(|| Bucket::full(most, now)).take(most, a_second, now)
    }
}

impl State {
    /// Whether `device` may have one more request carried now.
    fn may_carry(&self, device: Key) -> bool {
        lock(&self.carried).take(device, CARRIED_AT_ONCE, CARRIED_A_SECOND)
    }

    /// A turn for an unproven request from `key`, brought by `peer`: held
    /// while it runs; None when any of the limits says no.
    fn unproven_turn(&self, key: Key, peer: Key) -> Option<tokio::sync::OwnedSemaphorePermit> {
        let running = self.unproven_running.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(UNPROVEN_AT_ONCE))).clone();
        let turn = running.try_acquire_owned().ok()?;
        let now = std::time::Instant::now();
        let everyone = {
            let mut everyone = lock(&self.unproven_everyone);
            let bucket = everyone.get_or_insert_with(|| Bucket::full(2.0 * UNPROVEN_A_SECOND, now));
            bucket.now(2.0 * UNPROVEN_A_SECOND, UNPROVEN_A_SECOND, now) >= 1.0
        };
        let taken = everyone
            && lock(&self.unproven_peers).take(peer, UNPROVEN_PEER_A_MINUTE, UNPROVEN_PEER_A_MINUTE / 60.0)
            && lock(&self.unproven_keys).take(key, UNPROVEN_KEY_A_MINUTE, UNPROVEN_KEY_A_MINUTE / 60.0)
            && lock(&self.unproven_everyone).as_mut().is_some_and(|bucket| bucket.take(2.0 * UNPROVEN_A_SECOND, UNPROVEN_A_SECOND, now));
        taken.then_some(turn)
    }

    /// Whether a method for unproven keys is served here.
    fn serves_unproven(&self) -> bool {
        lock(&self.methods).values().any(|served| matches!(served.need, Need::Unproven))
    }
}

impl State {
    /// Whether the gate lets `endpoint` (hex) onto `claktory-link/1`.
    pub(crate) fn admits(&self, endpoint: &str) -> bool {
        Key::from_hex(endpoint).is_some_and(|key| lock(&self.trust).claktories.contains(&key) || self.serves_unproven())
    }

    /// Whether the organization lists `device` as one of its people's, not
    /// revoked.
    pub(crate) fn lists(&self, device: &Key) -> bool {
        lock(&self.trust).devices.contains_key(device)
    }

    /// The rooms followed here.
    pub(crate) fn rooms(&self) -> &crate::rooms::live::Live {
        &self.rooms
    }

    pub(crate) fn carried_follows(&self) -> &follows::Counts {
        &self.carried_follows
    }

    /// Whether the organization revoked `device`.
    pub(crate) fn revoked(&self, device: &Key) -> bool {
        lock(&self.trust).revoked_devices.contains(device)
    }

    /// Whether the tunnel should answer on every address, with relays: in
    /// an organization, or while there are Claktories to link with.
    pub(crate) fn wants_tunnel(&self) -> bool {
        let trust = lock(&self.trust);
        trust.org.is_some() || !trust.claktories.is_empty()
    }
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("link::State").field("trust", &*lock(&self.trust)).finish_non_exhaustive()
    }
}

/// Puts `trust` in force: whom the gate lets in, and whose word counts.
/// Connections from endpoints no longer trusted close, and the tunnel
/// looks again at whether it should answer.
pub fn set_trust(factory: &Arc<Factory>, trust: Trust) {
    *lock(&factory.links.trust) = trust;
    factory.links_trust_changed();
    crate::rooms::trust_changed(factory);
}

/// Serves `served` as `name` from now on.
pub fn serve_method(factory: &Factory, name: &str, served: Served) {
    lock(&factory.links.methods).insert(name.to_owned(), served);
}

/// Serves `served` as `name` from now on, on `terms`.
pub fn serve_method_on(factory: &Factory, name: &str, served: Served, terms: Terms) {
    lock(&factory.links.terms).insert(name.to_owned(), terms);
    serve_method(factory, name, served);
}

/// Serves `streamed` as `name` from now on, for a caller with `need`, on
/// `terms`: it answers with a stream of frames.
pub fn serve_stream_on(factory: &Factory, name: &str, need: Need, streamed: Streamed, terms: Terms) {
    lock(&factory.links.terms).insert(name.to_owned(), terms);
    lock(&factory.links.streams).insert(name.to_owned(), (need, streamed));
}

/// The organization this Claktory trusts, its key.
pub(crate) fn organization(factory: &Factory) -> Option<Key> {
    lock(&factory.links.trust).org
}

/// The organization's relays and lookup, as its directory gives them, for
/// the tunnel of a Claktory in it.
pub(crate) fn reached_through(factory: &Factory) -> (Vec<String>, claktory_lookup::Lookup) {
    let trust = lock(&factory.links.trust);
    let lookup = match trust.lookup.as_deref().map(str::parse::<url::Url>) {
        None => claktory_lookup::Lookup::None,
        Some(Ok(url)) if claktory_lookup::allowed(&url) => claktory_lookup::Lookup::Url { url, sign: true },
        // Checked as it's published too: one that isn't is never asked,
        // nor n0's in its place.
        Some(_) => claktory_lookup::Lookup::None,
    };
    (trust.relays.clone(), lookup)
}

/// Who the door lets in for the organization, as the org Claktory knows
/// them: its Claktories (directory) and its people's devices, none
/// revoked.
pub(crate) fn admitted_endpoints(factory: &Factory) -> BTreeSet<Key> {
    let trust = lock(&factory.links.trust);
    trust.claktories.iter().chain(trust.devices.keys()).copied().collect()
}

/// The organization's grants in force here.
pub(crate) fn granted(factory: &Factory) -> Vec<Grant> {
    lock(&factory.links.trust).grants.clone()
}

/// The person the organization lists `device` under, if it lists it.
pub(crate) fn listed_person(factory: &Factory, device: &Key) -> Option<Principal> {
    let trust = lock(&factory.links.trust);
    let listing = trust.devices.get(device)?;
    Principal::org_person(&listing.email, trust.org?).ok()
}

/// Whether the organization's people are known here: a people document
/// in force that lists someone.
pub(crate) fn lists_people(factory: &Factory) -> bool {
    !lock(&factory.links.trust).people.is_empty()
}

/// The Google account (`sub`) the organization pins `email` to now; None
/// for one it doesn't list.
pub(crate) fn pinned_sub(factory: &Factory, email: &str) -> Option<String> {
    lock(&factory.links.trust).people.get(email).cloned()
}

/// Whose device `device` is, by the pass it shows: its person, as
/// `Trust::speaks_for` checks a device's pass (the organization's, for this
/// endpoint, the person's pinned account, not revoked, in time), and the
/// listing that names it under that person. Why not otherwise, as a
/// response code.
pub(crate) fn listed_device(factory: &Factory, device: Key, pass: &str, now: i64) -> Result<(Principal, Listing), &'static str> {
    let trust = lock(&factory.links.trust);
    let org = trust.org.ok_or("bad_credentials")?;
    let from = Principal::Device { key: device, issuer: Issuer::Org(org) }.to_string();
    let caller = trust.speaks_for(&from, &device, &[pass.to_owned()], now)?;
    let listing = trust.devices.get(&device).ok_or("not_listed")?;
    if Principal::org_person(&listing.email, org).ok().as_ref() != Some(&caller.principal) {
        return Err("not_listed");
    }
    Ok((caller.principal, listing.clone()))
}

/// This Claktory's endpoint key, which signs its responses and its own
/// requests.
fn own_key(factory: &Factory) -> Option<SigningKey> {
    if let Some(key) = factory.links.key.get() {
        return Some(key.clone());
    }
    let key = crate::remote::secret_key(&factory.home).ok().map(|key| SigningKey::from_bytes(&key.to_bytes()))?;
    Some(factory.links.key.get_or_init(|| key).clone())
}

/// This Claktory's endpoint, as grants and links name it.
pub(crate) fn here(factory: &Factory) -> Option<Key> {
    own_key(factory).map(|key| claktory_link::signed::public(&key))
}

/// This Claktory, as a principal.
fn own_principal(factory: &Factory, key: &SigningKey) -> Principal {
    let org = lock(&factory.links.trust).org;
    Principal::Claktory { key: claktory_link::signed::public(key), org }
}

fn now() -> i64 {
    crate::transcript::now_ms() / 1000
}

/// One connection on `claktory-link/1`: each stream a request, answered,
/// while its endpoint is trusted.
pub(crate) async fn serve(connection: Connection, factory: Weak<Factory>) {
    let Some(peer) = Key::from_hex(&connection.remote_id().to_string()) else { return };
    let reading = Arc::new(tokio::sync::Semaphore::new(STREAMS_AT_ONCE));
    while let Ok((send, receive)) = connection.accept_bi().await {
        let Some(strong) = factory.upgrade() else { return };
        if crate::feed::traffic(&strong).is_err() {
            connection.close(crate::remote::REFUSED.into(), b"out of the organization");
            return;
        }
        if !strong.links.admits(&peer.hex()) {
            connection.close(crate::remote::REFUSED.into(), b"not trusted");
            return;
        }
        let reading = reading.clone();
        tokio::spawn(async move {
            let Ok(reading) = reading.acquire_owned().await else { return };
            let answered = tokio::time::timeout(PATIENCE, answer(strong, peer, send, receive))
                .await
                .unwrap_or(Err(std::io::ErrorKind::TimedOut.into()));
            // A stream holds no turn to read: its caller's own limits bound it.
            drop(reading);
            let answered = match answered {
                Ok(Some(streaming)) => streaming.run().await,
                Ok(None) => Ok(()),
                Err(error) => Err(error),
            };
            if let Err(error) = answered {
                tracing::debug!(%error, "a link request failed");
            }
        });
    }
}

/// Reads one frame: its header and body within their limits.
async fn read_frame(receive: &mut RecvStream) -> std::io::Result<Result<Frame, Problem>> {
    let header_len = receive.read_u32().await? as usize;
    if header_len > envelope::MAX_HEADER {
        return Ok(Err(Problem::TooLarge));
    }
    let mut header = vec![0; header_len];
    receive.read_exact(&mut header).await.map_err(std::io::Error::other)?;
    let mut signature = [0_u8; 64];
    receive.read_exact(&mut signature).await.map_err(std::io::Error::other)?;
    let body_len = receive.read_u32().await? as usize;
    if body_len > envelope::MAX_BODY {
        return Ok(Err(Problem::TooLarge));
    }
    let mut body = vec![0; body_len];
    receive.read_exact(&mut body).await.map_err(std::io::Error::other)?;
    Ok(Ok(Frame { header, signature, body }))
}

async fn write_frame(send: &mut SendStream, frame: &Frame) -> std::io::Result<()> {
    send.write_all(&frame.encode()).await?;
    send.finish().map_err(std::io::Error::other)?;
    Ok(())
}

/// A stream's last frame, when this end ends it.
const END: &[u8] = br#"{"end":true}"#;

enum Stop {
    Ended,
    Stopped,
}

/// A stream being answered: each frame signed as an answer to the request
/// that opened it, sealed for its number when the request named a seal.
struct Streaming {
    factory: Arc<Factory>,
    send: SendStream,
    stream: Stream,
    key: SigningKey,
    me: String,
    id: String,
    seal: String,
}

impl Streaming {
    fn frame(&self, number: u64, body: &[u8]) -> Frame {
        if self.seal.is_empty() {
            return Response::sign(&self.key, &self.me, &self.id, Status::Ok, "", "", body, now());
        }
        match claktory_link::seal::seal(&self.seal, &self.id, number, body) {
            Ok(sealed) => Response::sign_sealed(&self.key, &self.me, &self.id, Status::Ok, &sealed, now()),
            Err(_) => Response::sign(&self.key, &self.me, &self.id, Status::Refused, "bad_request", "", b"{}", now()),
        }
    }

    /// Sends the first frame and each after it until the stream closes or
    /// the asker stops reading.
    async fn run(mut self) -> std::io::Result<()> {
        let first = std::mem::take(&mut self.stream.first);
        let first = self.frame(0, &first);
        self.send.write_all(&first.encode()).await?;
        let mut number = 0;
        loop {
            let body = tokio::select! {
                body = self.stream.frames.recv() => body.ok_or(Stop::Ended),
                _ = self.send.stopped() => Err(Stop::Stopped),
            };
            // Out of the organization: it stops, sending nothing more.
            if crate::feed::traffic(&self.factory).is_err() {
                break;
            }
            // One that ends here says so in a last frame of its own, so a cut
            // stream can't pass for an ended one.
            let body = match body {
                Ok(body) => body,
                Err(Stop::Ended) => END.to_vec(),
                Err(Stop::Stopped) => break,
            };
            number += 1;
            let frame = self.frame(number, &body);
            self.send.write_all(&frame.encode()).await?;
            if body == END {
                break;
            }
        }
        let _ = self.send.finish();
        Ok(())
    }
}

/// One request, brought by the endpoint `peer`: checked, served, answered;
/// a stream, once opened, to run on.
async fn answer(factory: Arc<Factory>, peer: Key, mut send: SendStream, mut receive: RecvStream) -> std::io::Result<Option<Streaming>> {
    let Some(key) = own_key(&factory) else { return Err(std::io::Error::other("no endpoint key")) };
    let here = claktory_link::signed::public(&key);
    let me = own_principal(&factory, &key).to_string();
    let reply = |id: &str, outcome: Result<Vec<u8>, Refusal>| match outcome {
        Ok(body) => Response::sign(&key, &me, id, Status::Ok, "", "", &body, now()),
        Err(refusal) => Response::sign(&key, &me, id, refusal.status, &refusal.code, &refusal.message, b"{}", now()),
    };
    // An answer to a request that names a seal key goes sealed to it.
    let reply_sealed = |id: &str, seal: &str, outcome: Result<Vec<u8>, Refusal>| match outcome {
        Ok(body) if !seal.is_empty() => match claktory_link::seal::seal(seal, id, 0, &body) {
            Ok(sealed) => Response::sign_sealed(&key, &me, id, Status::Ok, &sealed, now()),
            Err(_) => reply(id, Err(Refusal::refused("bad_request", ""))),
        },
        outcome => reply(id, outcome),
    };
    let frame = match read_frame(&mut receive).await? {
        Ok(frame) => frame,
        Err(problem) => return write_frame(&mut send, &reply("", Err(Refusal::refused(problem.code(), "")))).await.map(|()| None),
    };
    // The id a refusal answers: what the header says, whether or not the
    // rest of it checks out.
    let said_id = serde_json::from_slice::<serde_json::Value>(&frame.header)
        .ok()
        .and_then(|header| header.get("id").and_then(serde_json::Value::as_str).map(str::to_owned))
        .filter(|id| id.len() <= 64)
        .unwrap_or_default();
    let refuse = |problem: Problem| Err(Refusal::refused(problem.code(), ""));
    let checked = match Request::check(frame, &here, now()) {
        Ok(checked) => checked,
        Err(problem) => return write_frame(&mut send, &reply(&said_id, refuse(problem))).await.map(|()| None),
    };
    let id = checked.header().id.clone();
    let seal = checked.header().seal.clone();
    let signer = *checked.key();
    let header = checked.header();
    let caller = lock(&factory.links.trust).speaks_for(&header.from, checked.key(), &header.creds, now());
    let caller = caller.and_then(|caller| sealed_as_asked(&factory, &header.method, &seal, checked.key(), caller));
    let unproven = lock(&factory.links.methods).get(&header.method).is_some_and(|served| matches!(served.need, Need::Unproven));
    let outcome = match caller {
        // Nothing of it is remembered: what it asks must be good once only
        // (a Google token, say).
        Err(_) if unproven => {
            let org = lock(&factory.links.trust).org;
            match org {
                None => Err(Refusal::refused("bad_credentials", "")),
                Some(org) => match factory.links.unproven_turn(*checked.key(), peer) {
                    None => Err(Refusal::refused("too_many", "")),
                    Some(_turn) => {
                        let caller =
                            Caller { principal: Principal::Device { key: *checked.key(), issuer: Issuer::Org(org) }, device: None };
                        let (method, body) = (checked.header().method.clone(), checked.into_body());
                        dispatch(factory.clone(), caller, &method, body).await
                    }
                },
            }
        }
        Err(code) => Err(Refusal::refused(code, "")),
        Ok(caller) => {
            let taken = lock(&factory.links.replays).take(&peer, checked, now());
            match taken {
                Err(problem) => refuse(problem),
                Ok(request) => {
                    let streamed = lock(&factory.links.streams).get(&request.header.method).cloned();
                    match streamed {
                        None => dispatch(factory.clone(), caller, &request.header.method, request.body).await,
                        Some((need, streamed)) => match admit(&factory, &caller, &request.header.method, &need, &request.body) {
                            Err(refusal) => Err(refusal),
                            Ok(place) => match streamed(factory.clone(), caller, signer, place, request.body).await {
                                Err(refusal) => Err(refusal),
                                Ok(stream) => {
                                    return Ok(Some(Streaming {
                                        factory: factory.clone(),
                                        send,
                                        stream,
                                        key: key.clone(),
                                        me: me.clone(),
                                        id,
                                        seal,
                                    }));
                                }
                            },
                        },
                    }
                }
            }
        }
    };
    write_frame(&mut send, &reply_sealed(&id, &seal, outcome)).await.map(|()| None)
}

/// `caller`, if the method's terms take how it asked: a person's device
/// that must have its answer sealed names a key (`seal`), and only a
/// device the organization lists for that person may (M13-5).
fn sealed_as_asked(factory: &Factory, method: &str, seal: &str, key: &Key, caller: Caller) -> Result<Caller, &'static str> {
    let terms = lock(&factory.links.terms).get(method).copied().unwrap_or_default();
    let served = terms.when.is_none_or(|when| when(factory));
    if caller.device.is_none() || !served || (seal.is_empty() && !terms.sealed_for_devices) {
        return Ok(caller);
    }
    if seal.is_empty() {
        return Err("bad_request");
    }
    let trust = lock(&factory.links.trust);
    let listed = trust.devices.get(key).zip(trust.org).and_then(|(listing, org)| Principal::org_person(&listing.email, org).ok());
    if listed.as_ref() != Some(&caller.principal) {
        return Err("bad_credentials");
    }
    Ok(caller)
}

/// Runs the method `name` for `caller`, once its grants allow what the
/// method needs where it acts.
async fn dispatch(factory: Arc<Factory>, caller: Caller, name: &str, body: Vec<u8>) -> Result<Vec<u8>, Refusal> {
    let served = lock(&factory.links.methods).get(name).cloned();
    let Some(served) = served else { return Err(unknown_method()) };
    let place = admit(&factory, &caller, name, &served.need, &body)?;
    (served.method)(factory, caller, place, body).await
}

fn unknown_method() -> Refusal {
    Refusal::refused("unknown_method", "This Claktory doesn't serve that.")
}

/// Where the method `name` acts for `caller`, once it's served now and the
/// caller has what it needs there.
fn admit(factory: &Factory, caller: &Caller, name: &str, need: &Need, body: &[u8]) -> Result<Place, Refusal> {
    let when = lock(&factory.links.terms).get(name).and_then(|terms| terms.when);
    if when.is_some_and(|when| !when(factory)) {
        return Err(unknown_method());
    }
    let not_granted = || Refusal::refused("not_granted", crate::grants::not_granted().1);
    let place = match need {
        Need::Grant(permission, place) => {
            let place = place(factory, body)?;
            match crate::grants::caller_may(factory, &caller.principal, *permission, &place) {
                Decision::Allowed => place,
                // A room one isn't in reads as one that isn't there.
                Decision::NotGranted if matches!(place, Place::Room { .. }) => {
                    let member = crate::grants::caller_may(factory, &caller.principal, Permission::Room(RoomAct::Read), &place);
                    return Err(if member == Decision::Allowed { not_granted() } else { crate::rooms::no_room() });
                }
                Decision::NotGranted => return Err(not_granted()),
            }
        }
        Need::ItsOwn => match &caller.principal {
            Principal::Claktory { key, .. } => Place::Claktory(*key),
            _ => return Err(not_granted()),
        },
        Need::Organization => match &caller.principal {
            Principal::Organization(_) => this_place(factory)?,
            _ => return Err(not_granted()),
        },
        Need::Unproven | Need::Verified => this_place(factory)?,
    };
    Ok(place)
}

/// Why a call to another Claktory didn't get an answer.
#[derive(Debug)]
pub enum CallError {
    /// Couldn't reach it, or it turned this Claktory away.
    Unreachable(String),
    /// What came back isn't its signed answer to this request.
    BadAnswer,
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallError::Unreachable(why) => write!(f, "couldn't reach it: {why}"),
            CallError::BadAnswer => f.write_str("its answer didn't check out"),
        }
    }
}

/// Asks the Claktory `to` (found at `relays` and `addresses`), as this
/// Claktory: its answer, signed by it.
pub async fn call(
    factory: &Arc<Factory>,
    to: Key,
    relays: &[String],
    addresses: &[String],
    method: &str,
    body: &[u8],
) -> Result<Response, CallError> {
    let key = own_key(factory).ok_or_else(|| CallError::Unreachable("no endpoint key".to_owned()))?;
    let from = own_principal(factory, &key);
    call_as(factory, &key, &from, Destination { to, relays, addresses }, method, body).await
}

/// Where a call goes: the Claktory, its relays and its addresses.
pub(crate) struct Destination<'a> {
    pub(crate) to: Key,
    pub(crate) relays: &'a [String],
    pub(crate) addresses: &'a [String],
}

/// Asks as `from`, signed with `key`, which speaks for it (the
/// organization's key, say, on its org Claktory).
pub(crate) async fn call_as(
    factory: &Arc<Factory>,
    key: &SigningKey,
    from: &Principal,
    to: Destination<'_>,
    method: &str,
    body: &[u8],
) -> Result<Response, CallError> {
    let Destination { to, relays, addresses } = to;
    let from = from.to_string();
    let mut id = [0_u8; 16];
    getrandom::fill(&mut id).map_err(|error| CallError::Unreachable(error.to_string()))?;
    let frame = Request::sign(key, &from, Vec::new(), &to, method, body, id, now());
    let request_id = serde_json::from_slice::<envelope::RequestHeader>(&frame.header).map(|header| header.id).unwrap_or_default();
    let answer = exchange(factory, to, relays, addresses, &frame).await?;
    Response::check(answer, &to, &request_id).map_err(|_| CallError::BadAnswer)
}

/// Sends `frame` to the Claktory `to` on a stream of its own: the frame it
/// answers with, unchecked.
async fn exchange(factory: &Arc<Factory>, to: Key, relays: &[String], addresses: &[String], frame: &Frame) -> Result<Frame, CallError> {
    in_organization(factory)?;
    let connection = crate::iroh_link::dial(factory, &to.hex(), ALPN, relays, addresses, PATIENCE)
        .await
        .map_err(|error| CallError::Unreachable(error.to_string()))?;
    let exchange = async {
        let (mut send, mut receive) = connection.open_bi().await.map_err(std::io::Error::other)?;
        write_frame(&mut send, frame).await?;
        read_frame(&mut receive).await
    };
    let answered = tokio::time::timeout(PATIENCE, exchange).await.map_err(|_| CallError::Unreachable("it didn't answer".to_owned()))?;
    let answer = answered.map_err(|error| CallError::Unreachable(error.to_string()))?.map_err(|_| CallError::BadAnswer)?;
    // Taken only while still in: out since it was asked, the answer goes
    // unread.
    in_organization(factory)?;
    Ok(answer)
}

/// Carries a device's own signed request (LinkRequest) to `target`, one of
/// the organization's Claktories: its answer's frame, as it came. Checks
/// only that the device that sent it, over the tunnel with
/// `device_endpoint`, signed it, and that the target is known here; the
/// target decides the rest.
pub(crate) async fn carry(
    factory: &Arc<Factory>,
    device_endpoint: &str,
    request: v1::LinkRequest,
) -> Result<Vec<u8>, (v1::ErrorCode, String)> {
    let carried = carried(factory, device_endpoint, &request.target, &request.frame)?;
    match exchange(factory, carried.target, &carried.relays, &carried.addresses, &carried.frame).await {
        Ok(answer) => Ok(answer.encode()),
        Err(error) => Err((v1::ErrorCode::Unreachable, format!("That Claktory can't be reached now: {error}."))),
    }
}

/// A device's request, checked to be carried.
pub(crate) struct Carried {
    pub(crate) device: Key,
    pub(crate) target: Key,
    pub(crate) frame: Frame,
    pub(crate) relays: Vec<String>,
    pub(crate) addresses: Vec<String>,
}

/// What `carry` checks of a device's request (`frame`, for `target`).
pub(crate) fn carried(factory: &Factory, device_endpoint: &str, target: &str, frame: &[u8]) -> Result<Carried, (v1::ErrorCode, String)> {
    let invalid = |why: &str| (v1::ErrorCode::InvalidRequest, why.to_owned());
    let device = Key::from_hex(device_endpoint)
        .ok_or_else(|| invalid("Only a device connected through the tunnel sends requests to other Claktories."))?;
    let frame = Frame::decode(frame).map_err(|_| invalid("That isn't a request to another Claktory."))?;
    let header: envelope::RequestHeader =
        serde_json::from_slice(&frame.header).map_err(|_| invalid("That isn't a request to another Claktory."))?;
    if Key::from_b64(&header.key) != Some(device) {
        return Err(invalid("A device sends only requests it signed itself."));
    }
    if !factory.links.may_carry(device) {
        return Err((v1::ErrorCode::RateLimited, "Too many requests to other Claktories at once. Try again in a moment.".to_owned()));
    }
    let target =
        Key::from_hex(target).filter(|target| target.hex() == header.to).ok_or_else(|| invalid("The request is for another Claktory."))?;
    let (relays, addresses) = {
        let trust = lock(&factory.links.trust);
        if !trust.claktories.contains(&target) {
            return Err((v1::ErrorCode::NotFound, "That Claktory isn't one of your organization's.".to_owned()));
        }
        (trust.relays.clone(), trust.addresses.get(&target).cloned().unwrap_or_default())
    };
    Ok(Carried { device, target, frame, relays, addresses })
}

/// Nothing goes out while this Claktory is out of its organization
/// (`crate::feed::traffic`): why, as a call's error.
fn in_organization(factory: &Factory) -> Result<(), CallError> {
    crate::feed::traffic(factory).map_err(|out| CallError::Unreachable(out.said(factory)))
}

/// Opens a stream to `to` and sends `frame` on it: what it answers on.
pub(crate) async fn open_stream(
    factory: &Arc<Factory>,
    to: Key,
    relays: &[String],
    addresses: &[String],
    frame: &Frame,
) -> Result<RecvStream, CallError> {
    in_organization(factory)?;
    let connection = crate::iroh_link::dial(factory, &to.hex(), ALPN, relays, addresses, PATIENCE)
        .await
        .map_err(|error| CallError::Unreachable(error.to_string()))?;
    let opened = async {
        let (mut send, receive) = connection.open_bi().await.map_err(std::io::Error::other)?;
        write_frame(&mut send, frame).await?;
        Ok::<_, std::io::Error>(receive)
    };
    let opened = tokio::time::timeout(PATIENCE, opened).await.map_err(|_| CallError::Unreachable("it didn't answer".to_owned()))?;
    let receive = opened.map_err(|error| CallError::Unreachable(error.to_string()))?;
    in_organization(factory)?;
    Ok(receive)
}

/// The next frame on a stream `open_stream` opened: None once it ends.
pub(crate) async fn next_frame(receive: &mut RecvStream) -> Result<Option<Frame>, CallError> {
    match read_frame(receive).await {
        Ok(Ok(frame)) => Ok(Some(frame)),
        Ok(Err(_)) => Err(CallError::BadAnswer),
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
        Err(error) => Err(CallError::Unreachable(error.to_string())),
    }
}

/// Tests: `call_as`, signed with `key` as `from`.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub async fn call_as_for_tests(
    factory: &Arc<Factory>,
    key: &SigningKey,
    from: &Principal,
    to: Key,
    addresses: &[String],
    method: &str,
    body: &[u8],
) -> Result<Response, CallError> {
    call_as(factory, key, from, Destination { to, relays: &[], addresses }, method, body).await
}

/// Tests: runs the method `name` for `caller` as a request that reached
/// this Claktory would, its terms and grants checked first.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub async fn dispatch_for_tests(factory: &Arc<Factory>, caller: Caller, name: &str, body: &[u8]) -> Result<Vec<u8>, Refusal> {
    dispatch(factory.clone(), caller, name, body.to_vec()).await
}

/// Tests: `carry`, as a device connected with `device_endpoint`.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub async fn carry_for_tests(
    factory: &Arc<Factory>,
    device_endpoint: &str,
    request: v1::LinkRequest,
) -> Result<Vec<u8>, (v1::ErrorCode, String)> {
    carry(factory, device_endpoint, request).await
}

/// Tests: where this Claktory can be dialed now, its relays and
/// addresses.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn reached_for_tests(factory: &Factory) -> (Vec<String>, Vec<String>) {
    crate::iroh_link::here(factory)
}

#[cfg(test)]
mod tests {
    use super::*;
    use claktory_link::signed::public;

    const NOW: i64 = 1_795_183_320;

    fn org() -> SigningKey {
        SigningKey::from_bytes(&[7; 32])
    }

    fn trust(claktories: &[Key]) -> Trust {
        Trust {
            org: Some(public(&org())),
            claktories: claktories.iter().copied().collect(),
            people: HashMap::from([("ana@urcompany.com".to_owned(), "1077".to_owned())]),
            ..Trust::default()
        }
    }

    #[test]
    fn a_claktory_speaks_for_itself_only_when_listed() {
        let member = public(&SigningKey::from_bytes(&[1; 32]));
        let from = Principal::Claktory { key: member, org: Some(public(&org())) }.to_string();
        assert_eq!(trust(&[member]).speaks_for(&from, &member, &[], NOW).map(|caller| caller.principal.to_string()), Ok(from.clone()));
        assert_eq!(trust(&[]).speaks_for(&from, &member, &[], NOW), Err("bad_credentials"), "not in the directory");
        let impostor = public(&SigningKey::from_bytes(&[2; 32]));
        assert_eq!(trust(&[member, impostor]).speaks_for(&from, &impostor, &[], NOW), Err("bad_credentials"), "another's key");
        let personal = Principal::Claktory { key: member, org: None }.to_string();
        assert_eq!(trust(&[member]).speaks_for(&personal, &member, &[], NOW), Err("bad_credentials"), "not of this organization");
    }

    #[test]
    fn a_device_asks_as_its_person_with_its_pass_for_their_google_account_until_its_revoked() {
        let device_key = SigningKey::from_bytes(&[3; 32]);
        let device = public(&device_key);
        let pass = DevicePass {
            v: 1,
            org: public(&org()).b64(),
            device: device.hex(),
            person: "ana@urcompany.com".into(),
            sub: "1077".into(),
            iat: NOW,
            exp: None,
            serial: 1,
        }
        .issue(&org());
        let from = Principal::Device { key: device, issuer: Issuer::Org(public(&org())) }.to_string();
        let caller = trust(&[]).speaks_for(&from, &device, std::slice::from_ref(&pass), NOW).expect("the pass");
        assert_eq!(caller.principal, Principal::org_person("ana@urcompany.com", public(&org())).unwrap());
        assert_eq!(caller.device.map(|device| device.to_string()), Some(from.clone()));
        assert_eq!(trust(&[]).speaks_for(&from, &device, &[], NOW), Err("bad_credentials"), "no pass");
        let mut rebound = trust(&[]);
        rebound.people.insert("ana@urcompany.com".to_owned(), "2048".to_owned());
        assert_eq!(
            rebound.speaks_for(&from, &device, std::slice::from_ref(&pass), NOW),
            Err("bad_credentials"),
            "the email is another account's now"
        );
        let mut gone = trust(&[]);
        gone.people.clear();
        assert_eq!(
            gone.speaks_for(&from, &device, std::slice::from_ref(&pass), NOW),
            Err("bad_credentials"),
            "no longer one of its people"
        );
        let mut revoked = trust(&[]);
        revoked.revoked_devices.insert(device);
        assert_eq!(revoked.speaks_for(&from, &device, &[pass], NOW), Err("revoked"));
    }

    #[test]
    fn an_agent_speaks_with_its_claktorys_certificate_and_a_person_never_signs_directly() {
        let member_key = SigningKey::from_bytes(&[1; 32]);
        let member = public(&member_key);
        let agent_key = public(&SigningKey::from_bytes(&[4; 32]));
        let certificate = AgentCertificate::issue(&member_key, "rivet", &agent_key, NOW);
        let from = Principal::Agent { id: "rivet".into(), claktory: member }.to_string();
        assert!(trust(&[member]).speaks_for(&from, &agent_key, std::slice::from_ref(&certificate), NOW).is_ok());
        assert_eq!(trust(&[]).speaks_for(&from, &agent_key, std::slice::from_ref(&certificate), NOW), Err("bad_credentials"));
        let other = Principal::Agent { id: "mike".into(), claktory: member }.to_string();
        assert_eq!(trust(&[member]).speaks_for(&other, &agent_key, &[certificate], NOW), Err("bad_credentials"), "another agent's name");
        let person = Principal::org_person("ana@urcompany.com", public(&org())).unwrap().to_string();
        assert_eq!(trust(&[member]).speaks_for(&person, &member, &[], NOW), Err("bad_credentials"));
    }

    #[test]
    fn a_device_has_so_many_requests_carried_at_once_then_so_many_a_second() {
        let state = State::default();
        let (device, other) = (Key([1; 32]), Key([2; 32]));
        let carried = (0..100).take_while(|_| state.may_carry(device)).count();
        assert_eq!(carried, CARRIED_AT_ONCE as usize);
        assert!(state.may_carry(other), "another device's are its own");
        lock(&state.carried).0.get_mut(&device).expect("counted").since -= Duration::from_secs(1);
        let carried = (0..100).take_while(|_| state.may_carry(device)).count();
        assert_eq!(carried, CARRIED_A_SECOND as usize, "a second later");
    }

    #[test]
    fn unproven_requests_are_held_to_each_key_each_endpoint_everyone_and_so_many_at_once() {
        let (peer, other_peer) = (Key([1; 32]), Key([2; 32]));
        let state = State::default();
        let from_one = (0..20).take_while(|_| state.unproven_turn(Key([9; 32]), peer).is_some()).count();
        assert_eq!(from_one, UNPROVEN_KEY_A_MINUTE as usize, "one key");
        assert!(state.unproven_turn(Key([10; 32]), peer).is_some(), "another key");

        let state = State::default();
        let mut taken = 0;
        for key in 0..100_u8 {
            *lock(&state.unproven_everyone) = None;
            if state.unproven_turn(Key([key; 32]), peer).is_none() {
                break;
            }
            taken += 1;
        }
        assert_eq!(taken, UNPROVEN_PEER_A_MINUTE as usize, "one endpoint, whatever keys it signs with");
        assert!(state.unproven_turn(Key([200; 32]), other_peer).is_some(), "another endpoint");

        let state = State::default();
        let everyone = (0..100_u8).take_while(|key| state.unproven_turn(Key([*key; 32]), Key([*key; 32])).is_some()).count();
        assert_eq!(everyone, 2 * UNPROVEN_A_SECOND as usize, "everyone together");

        let state = State::default();
        let running: Vec<_> =
            (0..UNPROVEN_AT_ONCE as u8).map(|key| state.unproven_turn(Key([key; 32]), Key([key; 32])).expect("a turn")).collect();
        assert!(state.unproven_turn(Key([100; 32]), Key([100; 32])).is_none(), "so many at once");
        drop(running);
        assert!(state.unproven_turn(Key([101; 32]), Key([101; 32])).is_some(), "once they're done");
    }

    #[test]
    fn rates_are_kept_for_so_many_keys_and_a_new_one_waits_past_that() {
        let mut buckets = Buckets::default();
        for key in 0..MOST_COUNTED as u32 {
            let mut bytes = [0; 32];
            bytes[..4].copy_from_slice(&key.to_be_bytes());
            assert!(buckets.take(Key(bytes), 10.0, 0.0));
        }
        assert!(!buckets.take(Key([255; 32]), 10.0, 0.0), "none forgotten, none taken");
        assert_eq!(buckets.0.len(), MOST_COUNTED);
    }
}
