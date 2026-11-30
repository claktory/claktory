use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use claktory_link::credentials::DevicePass;
use claktory_link::door::{self, PlaceRole, Places, ReachAnswer};
use claktory_link::envelope::{self, Frame, Request, RequestHeader, Response, Status};
use claktory_link::{Issuer, Key, Principal};
use claktory_lookup::{Lookup, Role};
use ed25519_dalek::SigningKey;
use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr, RelayMode, RelayUrl, SecretKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
use url::Url;

const MEDIA: &str = "application/vnd.claktory.door+json";
const CALLBACK: &str = "http://127.0.0.1:19051/oauth2redirect";

async fn enroll(approval: &str, feature: Option<&str>) {
    let root = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_claktory-qa"));
    command.args(["org-up", "--approval", approval, "--redirect-uri", "http://127.0.0.1:0/oauth2redirect", "--secs", "18"]);
    if let Some(feature) = feature {
        command.arg(feature);
    }
    if feature == Some("--reach") {
        command.stderr(Stdio::piped());
    }
    let mut run = command.env("CLAKTORY_QA_ROOT", root.path()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
    let diagnostics = run.stderr.take().map(|mut stderr| {
        tokio::spawn(async move {
            let mut text = String::new();
            stderr.read_to_string(&mut text).await.unwrap();
            text
        })
    });
    let mut output = BufReader::new(run.stdout.take().unwrap()).lines();
    let ready: Value = serde_json::from_str(&output.next_line().await.unwrap().expect("fixture readiness")).unwrap();
    assert_eq!(ready["ok"], true);
    for key in ["link", "issuer", "relay", "lookup"] {
        let url = Url::parse(ready[key].as_str().unwrap()).unwrap();
        assert_eq!(url.host_str(), Some("127.0.0.1"));
    }
    let http = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap();
    let link_url = ready["link"].as_str().unwrap();
    assert_eq!(http.get(link_url).send().await.unwrap().status(), reqwest::StatusCode::NOT_ACCEPTABLE);
    let link = http.get(link_url).header("accept", MEDIA).send().await.unwrap().error_for_status().unwrap();
    assert_eq!(link.headers()["content-type"], MEDIA);
    let link: Value = link.json().await.unwrap();
    let org = Key::from_b64(link["org"].as_str().unwrap()).unwrap();
    let org_endpoint = Key::from_hex(link["enroll"].as_str().unwrap()).unwrap();
    let relay: RelayUrl = link["relays"][0].as_str().unwrap().parse().unwrap();
    let lookup = Lookup::Url { url: link["lookup"].as_str().unwrap().parse().unwrap(), sign: true };
    assert!(link.get("door").is_none());
    if feature == Some("--member") {
        assert_eq!(ready["member"]["name"].as_str(), Some("QA Member"));
        let key = Key::from_hex(ready["member"]["endpoint"].as_str().unwrap()).unwrap();
        assert_ne!(key, org_endpoint);
    } else {
        assert!(ready.get("member").is_none());
    }

    let fixture = Fixture {
        http: http.clone(),
        issuer: ready["issuer"].as_str().unwrap(),
        client_id: link["google"]["desktop"].as_str().unwrap(),
        org,
        org_endpoint,
        relay,
        lookup,
    };
    if approval == "after_first" {
        assert!(enroll_device(&fixture, "cto@org.example.test", false).await.is_some());
        assert!(enroll_device(&fixture, "cto@org.example.test", true).await.is_none());
    } else {
        let device = enroll_device(&fixture, "member@org.example.test", approval == "on").await;
        if feature == Some("--reach") {
            let (key, pass) = device.expect("the device enrolled before the door was advertised");
            reach_after_push(&fixture, link_url, &key, &pass).await;
        }
    }
    assert!(run.wait().await.unwrap().success());
    if let Some(diagnostics) = diagnostics {
        let text = tokio::time::timeout(Duration::from_secs(2), diagnostics).await.expect("fixture closed stderr").unwrap();
        let labels: Vec<_> = text.lines().filter(|line| line.starts_with("org-up:")).collect();
        assert_eq!(labels.first().copied(), Some("org-up: join door absent"));
        assert!(labels.contains(&"org-up: join door advertised"));
        assert_eq!(labels.last().copied(), Some("org-up: reach served"));
        assert!(
            labels
                .iter()
                .all(|label| matches!(*label, "org-up: join door absent" | "org-up: join door advertised" | "org-up: reach served"))
        );
    }
    assert!(output.next_line().await.unwrap().is_none());
    assert_eq!(std::fs::read_dir(root.path().join("sandboxes")).unwrap().count(), 0);
    assert!(http.get(link_url).send().await.is_err());
}

async fn enroll_device(fixture: &Fixture<'_>, email: &str, waiting: bool) -> Option<(SigningKey, DevicePass)> {
    let Fixture { http, issuer, client_id, org, org_endpoint, relay, lookup } = fixture;
    let (org, org_endpoint, client_id) = (*org, *org_endpoint, *client_id);
    let key = SecretKey::generate();
    let device = Key(*key.public().as_bytes());
    let signing = SigningKey::from_bytes(&key.to_bytes());
    let salt = "integration-test-salt";
    let nonce = factoryd::org::oidc::enroll_nonce(&org, &device, salt);
    let verifier = "1234567890123456789012345678901234567890123";
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier));
    let authorized = http
        .get(format!("{issuer}/authorize"))
        .query(&[
            ("client_id", client_id),
            ("redirect_uri", CALLBACK),
            ("response_type", "code"),
            ("scope", "openid email"),
            ("state", "org-fixture"),
            ("nonce", &nonce),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
            ("login_hint", email),
        ])
        .send()
        .await
        .unwrap();
    assert_eq!(authorized.status(), reqwest::StatusCode::FOUND);
    let returned = Url::parse(authorized.headers()["location"].to_str().unwrap()).unwrap();
    assert_eq!(returned.port(), Some(19051));
    let code = returned.query_pairs().find(|(key, _)| key == "code").unwrap().1.into_owned();
    let proof: Value = http
        .post(format!("{issuer}/token"))
        .form(&[
            ("grant_type", "authorization_code"),
            ("client_id", client_id),
            ("redirect_uri", CALLBACK),
            ("code", &code),
            ("code_verifier", verifier),
        ])
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let body = json!({"id_token": proof["id_token"], "nonce_salt": salt, "device_name": "Fixture test", "platform": "macos"});
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
    let principal = Principal::Device { key: device, issuer: Issuer::Org(org) }.to_string();
    let request =
        Request::sign(&signing, &principal, Vec::new(), &org_endpoint, "org.enroll", &serde_json::to_vec(&body).unwrap(), [1; 16], now);
    let header: RequestHeader = serde_json::from_slice(&request.header).unwrap();
    let client = Endpoint::builder(presets::Minimal)
        .secret_key(key)
        .clear_ip_transports()
        .relay_mode(RelayMode::Custom(relay.clone().into()))
        .bind()
        .await
        .unwrap();
    claktory_lookup::apply(&client, lookup, Role::Resolve).unwrap();
    let target = EndpointAddr::new(iroh::PublicKey::from_bytes(&org_endpoint.0).unwrap());
    let conn = client.connect(target, envelope::ALPN).await.unwrap();
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    send.write_all(&request.encode()).await.unwrap();
    send.finish().unwrap();
    let frame = Frame::decode(&recv.read_to_end(64 * 1024).await.unwrap()).unwrap();
    let response = Response::check(frame, &org_endpoint, &header.id).unwrap();
    assert_eq!(response.header.status, Status::Ok, "{}", response.header.code);
    let body: Value = serde_json::from_slice(&response.body).unwrap();
    let admitted = if waiting {
        assert_eq!(body["state"].as_str(), Some("waiting"));
        assert!(body.get("pass").is_none());
        None
    } else {
        assert_eq!(body["state"].as_str(), Some("admitted"));
        assert_eq!(body["places"], json!([org_endpoint.hex()]));
        let pass = DevicePass::verify(body["pass"].as_str().unwrap(), &org, &device, now).expect("a signed pass bound to the test device");
        assert_eq!(pass.person, email);
        Some((signing, pass))
    };
    client.close().await;
    admitted
}

async fn reach_after_push(fixture: &Fixture<'_>, link_url: &str, key: &SigningKey, pass: &DevicePass) {
    let door_base = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let resolved: Value =
                fixture.http.get(link_url).header("accept", MEDIA).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
            if let Some(door) = resolved.get("door").and_then(Value::as_str) {
                break Url::parse(door).unwrap();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the org's real push did not fill the fixture door with places");
    assert_eq!(door_base.host_str(), Some("127.0.0.1"));
    assert_eq!(door_base.port(), Url::parse(link_url).unwrap().port());
    let reach = door_base.join(door::REACH_PATH).unwrap();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let body = b"{}";
    let mut request = fixture.http.post(reach.as_str());
    for (name, value) in door::sign_reach(key, "POST", reach.path(), now, body) {
        request = request.header(name, value);
    }
    let body = request.body(body.as_slice()).send().await.unwrap().error_for_status().unwrap().bytes().await.unwrap();
    let answer = ReachAnswer::parse(&body).expect("the door answered with places");
    let places =
        Places::open(&answer.places, &fixture.org, key, pass).expect("the device opens the org's sealed places for its verified pass");
    assert_eq!(places.places.len(), 1);
    assert_eq!(places.places[0].endpoint, fixture.org_endpoint.hex());
    assert_eq!(places.places[0].name, "QA Organization");
    assert_eq!(places.places[0].role, PlaceRole::Org);
}

struct Fixture<'a> {
    http: reqwest::Client,
    issuer: &'a str,
    client_id: &'a str,
    org: Key,
    org_endpoint: Key,
    relay: RelayUrl,
    lookup: Lookup,
}

#[tokio::test]
async fn org_up_issues_proof_and_enrolls_through_its_lookup_and_relay() {
    tokio::time::timeout(Duration::from_secs(60), enroll("off", None)).await.expect("fixture timed out");
}

#[tokio::test]
async fn org_up_with_approval_on_keeps_the_device_waiting() {
    tokio::time::timeout(Duration::from_secs(60), enroll("on", None)).await.expect("fixture timed out");
}

#[tokio::test]
async fn org_up_after_first_admits_the_first_admin_device_and_defers_the_second() {
    tokio::time::timeout(Duration::from_secs(60), enroll("after_first", None)).await.expect("fixture timed out");
}

#[tokio::test]
async fn a_member_fixture_starts_separately_but_enrollment_does_not_offer_it_before_assignment() {
    tokio::time::timeout(Duration::from_secs(60), enroll("off", Some("--member"))).await.expect("fixture timed out");
}

#[tokio::test]
async fn org_up_advertises_the_door_after_its_real_enrollment_push_and_serves_those_places() {
    tokio::time::timeout(Duration::from_secs(60), enroll("off", Some("--reach"))).await.expect("fixture timed out");
}
