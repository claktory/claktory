//! The org Claktory pushes its lists to the door (interface 06 §C): whole
//! snapshots signed by the organization's key, the claim only on the first,
//! again after a change to what's in force, past the door's version when
//! it's stale; a member Claktory never pushes.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use claktory_link::Key;
use claktory_link::credentials::DevicePass;
use claktory_link::document::Scope;
use claktory_link::door::Places;
use factoryd::config::Config;
use factoryd::org::door::DoorState;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use crate::common::{start, temp_dir};

const WAIT: Duration = Duration::from_secs(10);
const QUIET: Duration = Duration::from_secs(2);

/// A request the stand-in door got.
#[derive(Clone, Debug)]
pub(crate) struct Got {
    pub(crate) path: String,
    headers: std::collections::HashMap<String, String>,
    pub(crate) body: serde_json::Value,
    raw: Vec<u8>,
}

/// A door on 127.0.0.1 that only records what it gets and answers from
/// `answers` in turn (status and body), then 200 with the version it got.
/// It admits no one: the door itself is the hosted service's. Tests check
/// what it got with the door's own `verify_request`.
pub(crate) struct StandIn {
    pub(crate) url: String,
    pub(crate) got: Arc<Mutex<Vec<Got>>>,
}

pub(crate) async fn stand_in(answers: Vec<(u16, serde_json::Value)>) -> StandIn {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let url = format!("http://{}/door/", listener.local_addr().expect("its address"));
    let got = Arc::new(Mutex::new(Vec::new()));
    let log = got.clone();
    let answers = Arc::new(Mutex::new(answers.into_iter()));
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (log, answers) = (log.clone(), answers.clone());
            tokio::spawn(async move {
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                stream.read_line(&mut line).await.expect("a request line");
                let path = line.split_whitespace().nth(1).unwrap_or_default().to_owned();
                let mut headers = std::collections::HashMap::new();
                loop {
                    let mut header = String::new();
                    stream.read_line(&mut header).await.expect("a header");
                    let Some((name, value)) = header.trim_end().split_once(':') else { break };
                    headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
                }
                let length = headers.get("content-length").map_or(0, |length| length.parse().expect("a length"));
                let mut raw = vec![0; length];
                stream.read_exact(&mut raw).await.expect("the body");
                let body: serde_json::Value = serde_json::from_slice(&raw).unwrap_or_default();
                let version = body["version"].clone();
                log.lock().unwrap().push(Got { path, headers, body, raw });
                let (status, answer) = answers
                    .lock()
                    .unwrap()
                    .next()
                    .unwrap_or_else(|| (200, serde_json::json!({"version": version, "notices": ["3 of 10 seats used"]})));
                let answer = answer.to_string();
                let reason = match status {
                    200 => "OK",
                    409 => "Conflict",
                    _ => "Forbidden",
                };
                let head = format!(
                    "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    answer.len()
                );
                let stream = stream.get_mut();
                stream.write_all(head.as_bytes()).await.expect("answered");
                stream.write_all(answer.as_bytes()).await.expect("answered");
            });
        }
    });
    StandIn { url, got }
}

impl StandIn {
    /// Waits for its `count`th request; all it got by then.
    pub(crate) async fn got(&self, count: usize) -> Vec<Got> {
        let until = tokio::time::Instant::now() + WAIT;
        loop {
            let got = self.got.lock().unwrap().clone();
            if got.len() >= count {
                return got;
            }
            assert!(tokio::time::Instant::now() < until, "only {} pushes came: {got:?}", got.len());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

async fn organizations_claktory() -> (Arc<factoryd::Factory>, std::path::PathBuf) {
    let dir = temp_dir();
    let mut config = Config::default();
    config.org.enabled = true;
    std::fs::create_dir_all(dir.join("home")).expect("home");
    std::fs::write(dir.join("home/config.json"), config.to_json(&dir.join("home")).expect("json")).expect("config");
    let (_, factory) = start(&dir).await;
    (factory, dir)
}

pub(crate) fn grant(door: &str) -> serde_json::Value {
    serde_json::json!({"v": 1, "link": "https://urcompany.example", "relays": [], "lookup": "https://lookup.example/pkarr",
        "door": door, "claim": "Y2xhaW0tb25jZQ"})
}

/// Whether `got` is signed by the organization's key over exactly what it
/// sent, as the door checks it: from its headers, its body's digest among
/// them, before the body, then the body against that digest.
pub(crate) fn signed_by(got: &Got, org: Key) -> bool {
    let signed = claktory_link::door::SignedBy {
        org: &got.headers["claktory-org"],
        time: &got.headers["claktory-time"],
        signature: &got.headers["claktory-signature"],
    };
    let Some(digest) = got.headers.get("claktory-content-sha256") else { return false };
    claktory_link::door::verify_request_digest(signed, "POST", &got.path, digest).is_some_and(|verified| verified.org == org)
        && claktory_link::door::content_digest(&got.raw) == *digest
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_org_claktory_pushes_its_lists_signed_whole_and_claims_the_door_once() {
    // The second push is found stale: the door holds version 40.
    let door =
        stand_in(vec![(200, serde_json::json!({"version": 1, "notices": ["Welcome"]})), (409, serde_json::json!({"version": 40}))]).await;
    let (factory, _dir) = organizations_claktory().await;
    let org = factoryd::feed::found_for_tests(&factory).expect("founded");
    let here = Key(*factoryd::remote::secret_key(factory.home()).expect("key").public().as_bytes());
    assert_eq!(factoryd::org::door::state_for_tests(&factory), DoorState::None, "no grant: not set up");
    let admission = serde_json::json!({"emails": ["ana@urcompany.com"], "domains": ["urcompany.com"],
        "google": {"client_ids": ["client"]}, "devices": {"per_person": 3, "approval": "never"}});
    factoryd::feed::publish(&factory, "admission", Scope::Place(claktory_link::Place::Claktory(here)), admission).expect("admission");

    factoryd::org::door::set_grant_for_tests(&factory, grant(&door.url)).expect("the grant");
    let first = door.got(1).await.remove(0);
    assert_eq!(first.path, "/door/v1/lists");
    assert!(signed_by(&first, org), "{first:?}");
    assert_eq!(
        first.body,
        serde_json::json!({"v": 1, "org": org.b64(), "version": 1, "claim": "Y2xhaW0tb25jZQ",
            "endpoints": [here.hex()], "enroll": [here.hex()],
            "admission": {"emails": ["ana@urcompany.com"], "domains": ["urcompany.com"]},
            "outsiders": [], "outsider_targets": {}, "places": {}, "waiting": []}),
        "a whole snapshot"
    );
    let open = || factoryd::org::door::state_for_tests(&factory);
    for _ in 0..100 {
        if matches!(open(), DoorState::Open { .. }) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(matches!(open(), DoorState::Open { accepted: 1, notices, .. } if notices == ["Welcome"]), "{:?}", open());
    assert!(!factoryd::org::door::claim_held_for_tests(&factory), "the door took the claim: it's no longer kept");

    // A device listed under a person: the lists go again, without the
    // claim. The door holds a newer version, so they go once more past it.
    let device_secret = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
    let device = claktory_link::signed::public(&device_secret);
    let people = serde_json::json!({"people": [{"email": "ana@urcompany.com", "sub": "1077", "devices": [{"key": device.hex()}]}]});
    let people_version = factoryd::feed::publish(&factory, "people", Scope::Everyone, people).expect("people");
    let got = door.got(3).await;
    let versions: Vec<_> = got.iter().map(|got| got.body["version"].clone()).collect();
    assert_eq!(versions, [1, 2, 41]);
    for later in &got[1..] {
        assert!(signed_by(later, org));
        assert!(later.body.get("claim").is_none(), "the claim goes only once: {}", later.body);
        let mut endpoints = vec![here.hex(), device.hex()];
        endpoints.sort();
        assert_eq!(later.body["endpoints"], serde_json::json!(endpoints));
        let places = later.body["places"].as_object().expect("places by device");
        assert_eq!(places.keys().collect::<Vec<_>>(), [&device.hex()], "the admitted device's alone");
        let sealed = places[&device.hex()].as_str().expect("sealed places");
        let pass = DevicePass {
            v: 1,
            org: org.b64(),
            device: device.hex(),
            person: "ana@urcompany.com".to_owned(),
            sub: "1077".to_owned(),
            iat: 0,
            exp: None,
            serial: 0,
        };
        let opened = Places::open(sealed, &org, &device_secret, &pass).expect("signed by the organization, sealed to the device");
        assert_eq!(opened.places, Vec::new(), "no grants");
        assert_eq!(opened.serial, people_version, "as of the people pushed");
    }
    for _ in 0..100 {
        if matches!(open(), DoorState::Open { accepted: 41, .. }) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(matches!(open(), DoorState::Open { accepted: 41, .. }), "{:?}", open());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_claktory_never_pushes_to_a_door() {
    let door = stand_in(Vec::new()).await;
    let (member, dir) = organizations_claktory().await;
    let refused = factoryd::org::door::set_grant_for_tests(&member, grant(&door.url));
    assert!(refused.is_err(), "not in an organization yet");
    // A door it was somehow given, before it joins: joining looks again at
    // what's in force, and still nothing goes.
    rusqlite::Connection::open(dir.join("home/factory.db"))
        .expect("factory.db")
        .execute("INSERT INTO org_door (one, door) VALUES (1, ?1)", [door.url.as_str()])
        .expect("a door row");
    let (org, publisher) = (Key([1; 32]), Key([2; 32]));
    factoryd::feed::join_for_tests(&member, org, publisher, Vec::new()).expect("joined");
    assert!(factoryd::org::door::set_grant_for_tests(&member, grant(&door.url)).is_err(), "a member has no door");
    tokio::time::sleep(QUIET).await;
    assert!(door.got.lock().unwrap().is_empty(), "nothing pushed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_door_that_redirects_elsewhere_never_gets_the_claim_there() {
    let elsewhere = stand_in(Vec::new()).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let door = format!("http://{}/door/", listener.local_addr().expect("its address"));
    let asked = Arc::new(Mutex::new(0usize));
    let counted = asked.clone();
    let to = elsewhere.url.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            *counted.lock().unwrap() += 1;
            let mut request = [0; 8192];
            let _ = stream.read(&mut request).await;
            let moved =
                format!("HTTP/1.1 307 Temporary Redirect\r\nlocation: {to}v1/lists\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
            let _ = stream.write_all(moved.as_bytes()).await;
        }
    });
    let (factory, _dir) = organizations_claktory().await;
    factoryd::feed::found_for_tests(&factory).expect("founded");
    factoryd::org::door::set_grant_for_tests(&factory, grant(&door)).expect("the grant");
    for _ in 0..200 {
        if *asked.lock().unwrap() > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(*asked.lock().unwrap() > 0, "the door was asked");
    tokio::time::sleep(QUIET).await;
    assert!(elsewhere.got.lock().unwrap().is_empty(), "the claim never went where the door pointed");
    assert!(factoryd::org::door::claim_held_for_tests(&factory), "not taken: still kept");
    assert_eq!(factoryd::org::door::state_for_tests(&factory), DoorState::Claiming);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claim_used_with_another_key_stops_the_pushes_and_says_so() {
    let door = stand_in(vec![(403, serde_json::json!({"error": "claimed", "message": "This door belongs to another key."}))]).await;
    let (factory, _dir) = organizations_claktory().await;
    factoryd::feed::found_for_tests(&factory).expect("founded");
    // A door's URL holds nothing to log or to vary.
    for odd in ["https://name:password@door.example/door/", "https://door.example/door/?key=1", "https://door.example/door/#here"] {
        assert!(factoryd::org::door::set_grant_for_tests(&factory, grant(odd)).is_err(), "{odd}");
    }
    factoryd::org::door::set_grant_for_tests(&factory, grant(&door.url)).expect("the grant");
    door.got(1).await;
    let state = || factoryd::org::door::state_for_tests(&factory);
    for _ in 0..100 {
        if matches!(state(), DoorState::Claimed { .. }) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(matches!(state(), DoorState::Claimed { .. }), "{:?}", state());

    // Never tried again as if the door were down, even after a change.
    let people = serde_json::json!({"people": [{"email": "ana@urcompany.com", "sub": "1077", "devices": [{"key": Key([7; 32]).hex()}]}]});
    factoryd::feed::publish(&factory, "people", Scope::Everyone, people).expect("people");
    tokio::time::sleep(QUIET).await;
    assert_eq!(door.got.lock().unwrap().len(), 1, "one push, then none");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_doors_answer_is_read_within_bounds() {
    let long = "x".repeat(2_000);
    let door = stand_in(vec![
        // Past 64 KiB: not read, so not taken.
        (200, serde_json::json!({"version": 1, "notices": ["y".repeat(70_000)]})),
        (200, serde_json::json!({"version": 2, "notices": vec![long; 25]})),
    ])
    .await;
    let (factory, _dir) = organizations_claktory().await;
    factoryd::feed::found_for_tests(&factory).expect("founded");
    factoryd::org::door::set_grant_for_tests(&factory, grant(&door.url)).expect("the grant");
    door.got(2).await;
    let state = || factoryd::org::door::state_for_tests(&factory);
    for _ in 0..100 {
        if matches!(state(), DoorState::Open { .. }) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let DoorState::Open { accepted: 2, notices, .. } = state() else { panic!("{:?}", state()) };
    assert_eq!(notices.len(), 20);
    assert!(notices.iter().all(|notice| notice.chars().count() == 1_000));
    assert!(!factoryd::org::door::claim_held_for_tests(&factory), "taken with the second push");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_goes_while_the_organizations_key_is_locked_away() {
    let door = stand_in(Vec::new()).await;
    let (factory, _dir) = organizations_claktory().await;
    factoryd::feed::found_for_tests(&factory).expect("founded");
    factoryd::org::door::set_grant_for_tests(&factory, grant(&door.url)).expect("the grant");
    door.got(1).await;
    factory.lock_vault_for_test();
    factoryd::org::door::wake_for_tests(&factory);
    tokio::time::sleep(QUIET + Duration::from_secs(3)).await;
    assert_eq!(door.got.lock().unwrap().len(), 1, "the door keeps the lists it has");
}
