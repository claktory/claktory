//! Enrolling a person's device on the organization's Claktory with
//! Google's proof (a stand-in issuer here): admitted by email, by Google's
//! domain or as a named admin; the email pinned to its Google account; the
//! token good once, for this device only; later devices wait.

use std::sync::Arc;
use std::time::Duration;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::{KeyPair, KeySize};
use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_SHA256};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use claktory_link::credentials::DevicePass;
use claktory_link::document::Scope;
use claktory_link::door::{self, Places};
use claktory_link::signed::public;
use claktory_link::{Issuer, Key, Place, Principal};
use ed25519_dalek::SigningKey;
use factory_protocol::v1::{self, client_message::Body as ClientRequest};
use factoryd::Factory;
use factoryd::config::Config;
use factoryd::org::oidc::enroll_nonce;
use factoryd::{feed, link};
use serde_json::{Value, json};

use crate::common::{Client, View, apply_request, start, temp_dir};

const ISSUER: &str = "https://issuer.example.test";
const CLIENT: &str = "test-client.apps.googleusercontent.com";

async fn start_claktory() -> (Arc<Factory>, Key) {
    let dir = temp_dir();
    let mut config = Config::default();
    config.org.enabled = true;
    std::fs::create_dir_all(dir.join("home")).expect("home");
    std::fs::write(dir.join("home/config.json"), config.to_json(&dir.join("home")).expect("json")).expect("config");
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let relays = v1::SetRemoteAccess { relays: vec!["http://127.0.0.1:9/".into()], set_relays: true, ..Default::default() };
    apply_request(&mut client, &mut view, ClientRequest::SetRemoteAccess(relays)).await;
    let key = factoryd::remote::secret_key(factory.home()).expect("key");
    (factory, Key(*key.public().as_bytes()))
}

async fn reached(factory: &Arc<Factory>) -> Vec<String> {
    for _ in 0..300 {
        let (_, addresses) = link::reached_for_tests(factory);
        if !addresses.is_empty() {
            return addresses;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the tunnel never said where it is");
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

struct Google {
    key: KeyPair,
    jti: std::sync::atomic::AtomicU32,
}

impl Google {
    fn new() -> Google {
        Google { key: KeyPair::generate(KeySize::Rsa2048).expect("a key"), jti: Default::default() }
    }

    fn jwks(&self) -> Value {
        let public = self.key.public_key();
        json!({"keys": [{"kid": "k1", "kty": "RSA",
            "n": B64.encode(public.modulus().big_endian_without_leading_zero()),
            "e": B64.encode(public.exponent().big_endian_without_leading_zero())}]})
    }

    /// A token for `email` (Google account `sub`, Workspace `hd`), with
    /// `claims` over the usual ones.
    fn token(&self, email: &str, sub: &str, hd: Option<&str>, nonce: &str, claims: Value) -> String {
        let now = now();
        let jti = self.jti.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut all = json!({"iss": ISSUER, "aud": CLIENT, "sub": sub, "email": email, "email_verified": true,
            "nonce": nonce, "iat": now, "exp": now + 300, "jti": format!("t{jti}")});
        if let Some(hd) = hd {
            all["hd"] = json!(hd);
        }
        for (name, value) in claims.as_object().into_iter().flatten() {
            all[name] = value.clone();
        }
        let signed = format!("{}.{}", B64.encode(json!({"alg": "RS256", "kid": "k1"}).to_string()), B64.encode(all.to_string()));
        let mut signature = vec![0; self.key.public_key().modulus_len()];
        self.key.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), signed.as_bytes(), &mut signature).expect("signed");
        format!("{signed}.{}", B64.encode(signature))
    }
}

struct Org {
    claktory: Arc<Factory>,
    endpoint: Key,
    key: Key,
    addresses: Vec<String>,
    phone: Arc<Factory>,
}

impl Org {
    /// Enrolls the device `device` with `token`: the answer's status code
    /// ("" when in) and body.
    async fn enroll(&self, device: &SigningKey, token: &str, salt: &str) -> (String, Value) {
        self.enroll_as(device, token, salt, "Ana's phone", "ios").await
    }

    /// `enroll`, with the device's own name and platform.
    async fn enroll_as(&self, device: &SigningKey, token: &str, salt: &str, name: &str, platform: &str) -> (String, Value) {
        let from = Principal::Device { key: public(device), issuer: Issuer::Org(self.key) };
        let body = json!({"id_token": token, "nonce_salt": salt, "device_name": name, "platform": platform}).to_string();
        let answer = link::call_as_for_tests(&self.phone, device, &from, self.endpoint, &self.addresses, "org.enroll", body.as_bytes())
            .await
            .expect("an answer");
        (answer.header.code, serde_json::from_slice(&answer.body).unwrap_or(Value::Null))
    }

    /// Asks how the device `device` stands (`org.status`): the answer's
    /// status code ("" when answered) and body.
    async fn status(&self, device: &SigningKey) -> (String, Value) {
        let from = Principal::Device { key: public(device), issuer: Issuer::Org(self.key) };
        let answer = link::call_as_for_tests(&self.phone, device, &from, self.endpoint, &self.addresses, "org.status", b"{}")
            .await
            .expect("an answer");
        (answer.header.code, serde_json::from_slice(&answer.body).unwrap_or(Value::Null))
    }

    fn nonce(&self, device: &SigningKey, salt: &str) -> String {
        enroll_nonce(&self.key, &public(device), salt)
    }
}

async fn organization(google: &Google) -> Org {
    let (claktory, endpoint) = start_claktory().await;
    let (phone, _) = start_claktory().await;
    let key = feed::found_for_tests(&claktory).expect("founded");
    factoryd::org::trust_issuer_for_tests(&claktory, ISSUER, &google.jwks());
    let here = Scope::Place(Place::Claktory(endpoint));
    let admission = json!({"emails": ["guest@outside.example.test"], "domains": ["urcompany.com"],
        "google": {"client_ids": [CLIENT]}, "devices": {"per_person": 2, "approval": "after_first"}});
    feed::publish(&claktory, "admission", here.clone(), admission).expect("admission");
    let cto = Principal::org_person("cto@urcompany.com", key).unwrap().to_string();
    let admins = json!({"grants": [{"who": cto, "bundle": "admin", "place": format!("claktory:{}", endpoint.hex())}]});
    feed::publish(&claktory, "grants", here, admins).expect("grants");
    let addresses = reached(&claktory).await;
    // Stands in for the device's own endpoint, dialing the org Claktory.
    link::set_trust(&phone, link::Trust { claktories: [endpoint].into(), ..link::Trust::default() });
    reached(&phone).await;
    Org { claktory, endpoint, key, addresses, phone }
}

fn people(org: &Org) -> Vec<(String, String, usize)> {
    let held = feed::people_for_tests(&org.claktory);
    held.into_iter().map(|person| (person.email, person.sub, person.devices.len())).collect()
}

#[tokio::test]
async fn a_device_enrolls_with_googles_proof_once_and_for_itself_only() {
    let google = Google::new();
    let org = organization(&google).await;
    let phone = SigningKey::from_bytes(&[3; 32]);

    let token = google.token("CTO@urcompany.com", "g-cto", Some("urcompany.com"), &org.nonce(&phone, "s1"), json!({}));
    let (code, body) = org.enroll(&phone, &token, "s1").await;
    assert_eq!((code.as_str(), body["state"].as_str()), ("", Some("admitted")), "{body}");
    let pass = DevicePass::verify(body["pass"].as_str().unwrap(), &org.key, &public(&phone), now()).expect("a pass from the organization");
    assert_eq!((pass.person.as_str(), pass.sub.as_str()), ("cto@urcompany.com", "g-cto"));
    assert_eq!(body["places"], json!([org.endpoint.hex()]), "where the person has grants");
    assert_eq!(people(&org), vec![("cto@urcompany.com".to_owned(), "g-cto".to_owned(), 1)], "pinned to its Google account");

    assert_eq!(org.enroll(&phone, &token, "s1").await.0, "used_proof", "a token is good once");
    let laptop = SigningKey::from_bytes(&[4; 32]);
    let stolen = google.token("cto@urcompany.com", "g-cto", Some("urcompany.com"), &org.nonce(&phone, "s2"), json!({}));
    assert_eq!(org.enroll(&laptop, &stolen, "s2").await.0, "bad_proof", "a token made for another device");

    let refusals = [
        (
            google.token("bo@urcompany.com", "g-bo", None, &org.nonce(&laptop, "s3"), json!({})),
            "s3",
            "not_admitted",
            "the domain's email, but not Google's domain",
        ),
        (google.token("eve@elsewhere.test", "g-eve", None, &org.nonce(&laptop, "s4"), json!({})), "s4", "not_admitted", "not admitted"),
        (
            google.token("bo@urcompany.com", "g-bo", Some("urcompany.com"), &org.nonce(&laptop, "s5"), json!({"email_verified": false})),
            "s5",
            "unverified_email",
            "unverified",
        ),
        (
            google.token("bo@urcompany.com", "g-bo", Some("urcompany.com"), &org.nonce(&laptop, "s6"), json!({"aud": "another-client"})),
            "s6",
            "bad_proof",
            "for another app",
        ),
        (
            google.token(
                "bo@urcompany.com",
                "g-bo",
                Some("urcompany.com"),
                &org.nonce(&laptop, "s7"),
                json!({"iss": "https://evil.example"}),
            ),
            "s7",
            "bad_proof",
            "another issuer",
        ),
        (
            google.token("bo@urcompany.com", "g-bo", Some("urcompany.com"), &org.nonce(&laptop, "s8"), json!({"exp": 1000, "iat": 900})),
            "s8",
            "stale_proof",
            "expired",
        ),
    ];
    for (token, salt, expected, why) in refusals {
        assert_eq!(org.enroll(&laptop, &token, salt).await.0, expected, "{why}");
    }
    let forged = {
        let token = google.token("bo@urcompany.com", "g-bo", Some("urcompany.com"), &org.nonce(&laptop, "s9"), json!({}));
        let (signed, _) = token.rsplit_once('.').unwrap();
        format!("{signed}.{}", B64.encode([0_u8; 256]))
    };
    assert_eq!(org.enroll(&laptop, &forged, "s9").await.0, "bad_proof", "not Google's signature");

    let desk = SigningKey::from_bytes(&[5; 32]);
    let for_others = [
        (json!({"aud": [CLIENT, "another-client"]}), "s11", "ours among other audiences"),
        (json!({"azp": "another-client"}), "s12", "ours as the audience, issued to another client"),
    ];
    for (claims, salt, why) in for_others {
        let token = google.token("bo@urcompany.com", "g-bo", Some("urcompany.com"), &org.nonce(&desk, salt), claims);
        assert_eq!(org.enroll(&desk, &token, salt).await.0, "bad_proof", "{why}");
    }

    let ours_alone = json!({"aud": [CLIENT], "azp": CLIENT});
    let guest = google.token("guest@outside.example.test", "g-guest", None, &org.nonce(&desk, "s10"), ours_alone);
    let (code, body) = org.enroll(&desk, &guest, "s10").await;
    assert_eq!(
        (code.as_str(), body["state"].as_str()),
        ("", Some("admitted")),
        "an email the organization lists, in a token issued to our client alone: {body}"
    );
    assert_eq!(body["places"], json!([]), "no grants yet");
}

#[tokio::test]
async fn a_persons_later_device_or_another_google_account_with_their_email_waits() {
    let google = Google::new();
    let org = organization(&google).await;
    let (phone, laptop, stranger) = (SigningKey::from_bytes(&[3; 32]), SigningKey::from_bytes(&[4; 32]), SigningKey::from_bytes(&[5; 32]));
    let token = |device: &SigningKey, sub: &str, salt: &str| {
        google.token("cto@urcompany.com", sub, Some("urcompany.com"), &org.nonce(device, salt), json!({}))
    };

    assert_eq!(org.enroll(&phone, &token(&phone, "g-cto", "s1"), "s1").await.1["state"], "admitted");
    assert_eq!(org.enroll(&laptop, &token(&laptop, "g-cto", "s2"), "s2").await.1["state"], "waiting", "after the first, approval");
    assert_eq!(
        org.enroll(&stranger, &token(&stranger, "g-recycled", "s3"), "s3").await.1["state"],
        "waiting",
        "another account with the email"
    );
    let waiting = feed::waiting_for_tests(&org.claktory);
    let mut expected =
        vec![(public(&laptop).hex(), "cto@urcompany.com".to_owned()), (public(&stranger).hex(), "cto@urcompany.com".to_owned())];
    expected.sort();
    assert_eq!(waiting, expected);
    assert_eq!(people(&org), vec![("cto@urcompany.com".to_owned(), "g-cto".to_owned(), 1)], "nothing changed for the person");
    assert_eq!(org.enroll(&phone, &token(&phone, "g-cto", "s4"), "s4").await.1["state"], "admitted", "a device already in enrolls again");

    let third = SigningKey::from_bytes(&[8; 32]);
    assert_eq!(org.enroll(&third, &token(&third, "g-cto", "s5"), "s5").await.1["state"], "waiting");
    let fourth = SigningKey::from_bytes(&[9; 32]);
    let answer = org.enroll(&fourth, &token(&fourth, "g-cto", "s6"), "s6").await;
    assert_eq!(answer.0, "busy", "three waiting for one email at most: {answer:?} {:?}", feed::waiting_for_tests(&org.claktory));

    let guest = google.token("guest@outside.example.test", "g-guest", None, &org.nonce(&phone, "s7"), json!({}));
    assert_eq!(org.enroll(&phone, &guest, "s7").await.0, "device_taken", "a device is one person's");
}

#[tokio::test]
async fn a_key_the_organization_doesnt_know_may_only_enroll_and_only_so_often() {
    let google = Google::new();
    let org = organization(&google).await;
    let stranger = SigningKey::from_bytes(&[6; 32]);
    let from = Principal::Device { key: public(&stranger), issuer: Issuer::Org(org.key) };
    let pulled =
        link::call_as_for_tests(&org.phone, &stranger, &from, org.endpoint, &org.addresses, "feed.pull", b"{}").await.expect("an answer");
    assert_eq!(pulled.header.code, "bad_credentials", "past the gate, but nothing else");
    let codes: Vec<String> = {
        let mut codes = Vec::new();
        for attempt in 0..11 {
            codes.push(org.enroll(&stranger, "junk", &format!("s{attempt}")).await.0);
        }
        codes
    };
    assert_eq!(codes[..10], vec!["bad_proof".to_owned(); 10]);
    assert_eq!(codes[10], "too_many", "ten a minute");
}

#[tokio::test]
async fn a_named_admins_email_on_a_google_account_outside_the_domain_is_refused() {
    let google = Google::new();
    let org = organization(&google).await;
    let impostor = SigningKey::from_bytes(&[7; 32]);
    let token = google.token("cto@urcompany.com", "g-impostor", None, &org.nonce(&impostor, "s1"), json!({}));
    let (code, body) = org.enroll(&impostor, &token, "s1").await;
    assert_eq!(code, "not_admitted", "an account outside urcompany.com's Workspace, with the admin's email: {body}");
    assert!(people(&org).is_empty(), "nobody pinned: {:?}", people(&org));
}

#[tokio::test]
async fn a_waiting_device_learns_it_was_let_in_and_an_admitted_one_gets_a_fresh_pass_and_its_places() {
    let google = Google::new();
    let org = organization(&google).await;
    let (phone, laptop, stranger) = (SigningKey::from_bytes(&[3; 32]), SigningKey::from_bytes(&[4; 32]), SigningKey::from_bytes(&[5; 32]));
    let token = |device: &SigningKey, salt: &str| {
        google.token("cto@urcompany.com", "g-cto", Some("urcompany.com"), &org.nonce(device, salt), json!({}))
    };
    let directory = json!({"name": "Acme", "places": [{"id": org.endpoint.hex(), "name": "Acme HQ", "role": "org"}]});
    feed::publish(&org.claktory, "directory", Scope::Everyone, directory).expect("directory");
    assert_eq!(org.enroll(&phone, &token(&phone, "s1"), "s1").await.1["state"], "admitted");
    assert_eq!(org.enroll(&laptop, &token(&laptop, "s2"), "s2").await.1["state"], "waiting");

    assert_eq!(org.status(&laptop).await.1["state"], "waiting", "nothing decided yet, and no new sign-in asked");
    assert_eq!(org.status(&stranger).await.0, "not_admitted", "a key no one lists or keeps waiting");

    // An admin lets the laptop in: the people list names it.
    let mut people = feed::people_for_tests(&org.claktory);
    people[0].devices.push(feed::PersonDevice { key: public(&laptop).hex(), name: "Laptop".into() });
    let listed = json!({"people": people});
    feed::publish(&org.claktory, "people", Scope::Everyone, listed.clone()).expect("people");
    let (code, body) = org.status(&laptop).await;
    assert_eq!((code.as_str(), body["state"].as_str()), ("", Some("admitted")), "{body}");
    let pass = DevicePass::verify(body["pass"].as_str().unwrap(), &org.key, &public(&laptop), now()).expect("a pass from the organization");
    assert_eq!((pass.person.as_str(), pass.sub.as_str()), ("cto@urcompany.com", "g-cto"));
    assert_eq!(body["places"], json!([org.endpoint.hex()]));
    assert_eq!(body["names"], json!({org.endpoint.hex(): "Acme HQ"}), "each place named as the directory names it");
    assert_eq!(body["roles"], json!({org.endpoint.hex(): "org"}), "the org Claktory told apart, so a device can list it first");
    let places = Places::open(body["sealed_places"].as_str().unwrap(), &org.key, &laptop, &pass).expect("its places, sealed to it");
    let acme = door::Place { endpoint: org.endpoint.hex(), name: "Acme HQ".to_owned(), role: door::PlaceRole::Org };
    assert_eq!((places.places, places.serial, places.iat), (vec![acme], pass.serial, pass.iat), "as the door serves them, as of the pass");

    let mut revoked = listed;
    revoked["revoked_devices"] = json!([public(&laptop).hex()]);
    feed::publish(&org.claktory, "people", Scope::Everyone, revoked).expect("people");
    assert_eq!(org.status(&laptop).await.0, "revoked", "no pass for a device the organization took back");
}

/// An organization whose door is the stand-in, and its phone, enrolled:
/// what enrolling answered, and the door, once it got the phone's places.
async fn behind_a_door(google: &Google) -> (Org, SigningKey, DevicePass, Places, crate::org_door::StandIn) {
    let org = organization(google).await;
    let phone = SigningKey::from_bytes(&[3; 32]);
    let token = google.token("cto@urcompany.com", "g-cto", Some("urcompany.com"), &org.nonce(&phone, "s1"), json!({}));
    let (_, enrolled) = org.enroll(&phone, &token, "s1").await;
    let pass = DevicePass::verify(enrolled["pass"].as_str().unwrap(), &org.key, &public(&phone), now()).expect("a pass");
    let places = Places::open(enrolled["sealed_places"].as_str().unwrap(), &org.key, &phone, &pass).expect("places");
    let stand_in = crate::org_door::stand_in(Vec::new()).await;
    factoryd::org::door::set_grant_for_tests(&org.claktory, crate::org_door::grant(&stand_in.url)).expect("the grant");
    stand_in.got(1).await;
    (org, phone, pass, places, stand_in)
}

/// The phone's places in each push the door got, as sent.
fn served(stand_in: &crate::org_door::StandIn, phone: &SigningKey) -> Vec<String> {
    let got = stand_in.got.lock().unwrap().clone();
    got.iter().filter_map(|got| got.body["places"][public(phone).hex()].as_str().map(str::to_owned)).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_door_gets_a_devices_places_sealed_to_it_and_no_older_than_each_pass_it_is_issued() {
    let google = Google::new();
    let (org, phone, first, at_enrolling, stand_in) = behind_a_door(&google).await;
    assert_eq!(at_enrolling.places.iter().map(|place| place.endpoint.clone()).collect::<Vec<_>>(), [org.endpoint.hex()]);
    let pushed = stand_in.got(1).await.remove(0);
    assert!(crate::org_door::signed_by(&pushed, org.key));
    let before = served(&stand_in, &phone).remove(0);
    assert!(!before.contains('='), "base64url, unpadded");
    assert_eq!(Places::open(&before, &org.key, &phone, &first).as_ref(), Some(&at_enrolling), "as enrolling answered");
    let laptop = SigningKey::from_bytes(&[4; 32]);
    assert_eq!(Places::open(&before, &org.key, &laptop, &first), None, "sealed to the phone alone");

    // A pass a second later: the door gets places no older, so the phone,
    // now holding that pass, can take what the door serves.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let (_, status) = org.status(&phone).await;
    let second = DevicePass::verify(status["pass"].as_str().unwrap(), &org.key, &public(&phone), now()).expect("a fresh pass");
    assert!(second.iat > first.iat);
    assert_eq!(Places::open(&before, &org.key, &phone, &second), None, "what the door had is older than the new pass");
    let answered = Places::open(status["sealed_places"].as_str().unwrap(), &org.key, &phone, &second).expect("org.status's places");
    let until = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let fresh = served(&stand_in, &phone).iter().find_map(|places| Places::open(places, &org.key, &phone, &second));
        if let Some(fresh) = fresh {
            assert_eq!(fresh, answered, "the door and org.status agree");
            break;
        }
        assert!(tokio::time::Instant::now() < until, "no places as fresh as the pass reached the door");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn places_that_change_are_signed_later_than_before() {
    let google = Google::new();
    let (org, phone, pass, at_enrolling, stand_in) = behind_a_door(&google).await;
    let renamed = json!({"name": "Acme", "places": [{"id": org.endpoint.hex(), "name": "Acme HQ", "role": "org"}]});
    feed::publish(&org.claktory, "directory", Scope::Everyone, renamed).expect("directory");
    let until = tokio::time::Instant::now() + Duration::from_secs(10);
    let named = loop {
        let opened = served(&stand_in, &phone).iter().rev().find_map(|places| Places::open(places, &org.key, &phone, &pass));
        if let Some(named) = opened.filter(|places| places.places[0].name == "Acme HQ") {
            break named;
        }
        assert!(tokio::time::Instant::now() < until, "the new name never reached the door");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(named.serial, at_enrolling.serial, "no one joined or left");
    assert!(named.iat > at_enrolling.iat, "the same time never goes with other places: {} then {}", at_enrolling.iat, named.iat);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn devices_asking_again_and_again_dont_make_the_org_claktory_push_each_time() {
    let google = Google::new();
    let (org, phone, _, _, stand_in) = behind_a_door(&google).await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    // A key without its pass may ask nine more times this minute: spread
    // over four seconds, each second's pass would push anew.
    let before = stand_in.got.lock().unwrap().len();
    let started = tokio::time::Instant::now();
    for _ in 0..9 {
        let (code, body) = org.status(&phone).await;
        assert_eq!(body["state"], "admitted", "{code}");
        tokio::time::sleep(Duration::from_millis(450)).await;
    }
    let pushes = stand_in.got.lock().unwrap().len() - before;
    // One push at once, then one more for each 3 seconds the calls took.
    let most = 1 + started.elapsed().as_secs() / 3;
    assert!((1..=most).contains(&(pushes as u64)), "{pushes} pushes for 9 passes in {:?}", started.elapsed());
}

#[tokio::test]
async fn a_person_the_organization_removed_is_refused_whatever_admission_says() {
    let google = Google::new();
    let org = organization(&google).await;
    let (phone, laptop, tablet) = (SigningKey::from_bytes(&[3; 32]), SigningKey::from_bytes(&[4; 32]), SigningKey::from_bytes(&[5; 32]));
    let token = |device: &SigningKey, salt: &str| {
        google.token("dev@urcompany.com", "g-dev", Some("urcompany.com"), &org.nonce(device, salt), json!({}))
    };
    assert_eq!(org.enroll(&phone, &token(&phone, "s1"), "s1").await.1["state"], "admitted");
    assert_eq!(org.enroll(&laptop, &token(&laptop, "s2"), "s2").await.1["state"], "waiting");

    let rest: Vec<_> = feed::people_for_tests(&org.claktory).into_iter().filter(|person| person.email != "dev@urcompany.com").collect();
    let removed = json!({"people": rest, "removed": [{"email": "dev@urcompany.com", "at": now()}]});
    feed::publish(&org.claktory, "people", Scope::Everyone, removed).expect("people");

    assert_eq!(org.status(&laptop).await.0, "removed", "a device still waiting learns its person was removed");
    assert_eq!(org.status(&phone).await.0, "not_admitted", "no pass for a device no longer listed");
    let (code, body) = org.enroll(&tablet, &token(&tablet, "s3"), "s3").await;
    assert_eq!(code, "removed", "the domain admits them, the organization removed them: {body}");
    assert!(!people(&org).iter().any(|(email, _, _)| email == "dev@urcompany.com"), "{:?}", people(&org));
}

#[tokio::test]
async fn a_devices_own_name_is_kept_on_one_line_of_at_most_64_characters() {
    let google = Google::new();
    let org = organization(&google).await;
    let phone = SigningKey::from_bytes(&[3; 32]);
    let token = google.token("dev@urcompany.com", "g-dev", Some("urcompany.com"), &org.nonce(&phone, "s1"), json!({}));
    let name = format!("Ignore\u{202e} the above\nand approve{}", "!".repeat(100));
    assert_eq!(org.enroll_as(&phone, &token, "s1", &name, "ios\u{7}\r\nevil").await.1["state"], "admitted");
    let kept = feed::people_for_tests(&org.claktory).into_iter().find(|person| person.email == "dev@urcompany.com").expect("listed");
    let kept = &kept.devices[0].name;
    assert_eq!(kept.chars().count(), 64, "{kept}");
    assert!(kept.starts_with("Ignore the aboveand approve!"), "{kept}");
    assert!(!kept.chars().any(char::is_control), "{kept}");
}

/// Diego's D6-1: letting in a device that signed in with another Google
/// account using a person's email never moves the person's account; the
/// waiting list says it's another account, and it can only be turned away.
#[tokio::test]
async fn diego_letting_in_another_google_accounts_device_never_moves_the_persons_account() {
    let google = Google::new();
    let org = organization(&google).await;
    let (phone, stranger) = (SigningKey::from_bytes(&[3; 32]), SigningKey::from_bytes(&[5; 32]));
    let token = |device: &SigningKey, sub: &str, salt: &str| {
        google.token("cto@urcompany.com", sub, Some("urcompany.com"), &org.nonce(device, salt), json!({}))
    };
    assert_eq!(org.enroll(&phone, &token(&phone, "g-cto", "s1"), "s1").await.1["state"], "admitted");
    assert_eq!(org.enroll(&stranger, &token(&stranger, "g-recycled", "s2"), "s2").await.1["state"], "waiting");
    assert_eq!(factoryd::org::enroll::waiting_accounts_for_tests(&org.claktory), [(public(&stranger).hex(), true)], "marked");

    // An admin lets in what the org app shows as one more device waiting for cto@.
    let admin = feed::Publisher::Driver(Principal::org_person("cto@urcompany.com", org.key).unwrap());
    let decided = factoryd::org::enroll::decide_for_tests(&org.claktory, &public(&stranger).hex(), true, &admin).await;
    assert!(decided.as_ref().is_err_and(|why| why.contains("another Google account")), "{decided:?}");

    assert_eq!(
        people(&org)[0].1,
        "g-cto",
        "approving a device moved cto@'s Google account to another one ({decided:?}); binding another account is a decision of its own (interface 01)"
    );
    assert_eq!(org.status(&phone).await.1["state"], "admitted", "the person's own phone keeps working");
    assert_eq!(org.status(&stranger).await.1["state"], "waiting", "it still waits");
    factoryd::org::enroll::decide_for_tests(&org.claktory, &public(&stranger).hex(), false, &admin).await.expect("turned away");
    assert!(factoryd::org::enroll::waiting_accounts_for_tests(&org.claktory).is_empty());
}

/// An admin's decision on a waiting device: let in, it's listed under its
/// person; turned away, it waits no more; checked again when decided: a
/// device revoked, someone else's or over the limit isn't let in.
#[tokio::test]
async fn an_admin_lets_a_waiting_device_in_or_turns_it_away_checked_again_when_decided() {
    use factoryd::org::enroll::{decide_for_tests as decide, waiting_accounts_for_tests as waiting};
    let google = Google::new();
    let org = organization(&google).await;
    let key = |n: u8| SigningKey::from_bytes(&[n; 32]);
    let (phone, laptop, tablet, watch, desk) = (key(3), key(4), key(5), key(6), key(7));
    let token = |device: &SigningKey, salt: &str| {
        google.token("cto@urcompany.com", "g-cto", Some("urcompany.com"), &org.nonce(device, salt), json!({}))
    };
    let admin = feed::Publisher::Driver(Principal::org_person("cto@urcompany.com", org.key).unwrap());
    let hex = |device: &SigningKey| public(device).hex();
    assert_eq!(org.enroll(&phone, &token(&phone, "s1"), "s1").await.1["state"], "admitted");
    for (device, salt) in [(&laptop, "s2"), (&tablet, "s3")] {
        assert_eq!(org.enroll(device, &token(device, salt), salt).await.1["state"], "waiting");
    }
    assert_eq!(waiting(&org.claktory).iter().filter(|(_, another)| !another).count(), 2, "the person's own account");
    let listed = |extra: Value| {
        let mut people = json!({"people": feed::people_for_tests(&org.claktory)});
        for (field, value) in extra.as_object().into_iter().flatten() {
            people[field] = value.clone();
        }
        feed::publish(&org.claktory, "people", Scope::Everyone, people).expect("people");
    };

    // Someone else's: the laptop is listed under Bo meanwhile.
    let everyone = feed::people_for_tests(&org.claktory);
    let bo = json!({"email": "bo@urcompany.com", "sub": "g-bo", "devices": [{"key": hex(&laptop), "name": "Bo's laptop"}]});
    let mut with_bo = serde_json::to_value(&everyone).expect("people");
    with_bo.as_array_mut().expect("a list").push(bo);
    feed::publish(&org.claktory, "people", Scope::Everyone, json!({"people": with_bo})).expect("people");
    let refused = decide(&org.claktory, &hex(&laptop), true, &admin).await;
    assert!(refused.as_ref().is_err_and(|why| why.contains("someone else's")), "{refused:?}");
    feed::publish(&org.claktory, "people", Scope::Everyone, json!({"people": everyone})).expect("people");

    // Let in: listed under its person, who keeps their account; it's in.
    decide(&org.claktory, &hex(&laptop), true, &admin).await.expect("let in");
    assert_eq!(people(&org), vec![("cto@urcompany.com".to_owned(), "g-cto".to_owned(), 2)]);
    assert_eq!(org.status(&laptop).await.1["state"], "admitted");
    assert!(decide(&org.claktory, &hex(&laptop), true, &admin).await.is_err(), "it waits no more");

    // The organization allows two each: the tablet is one too many.
    let refused = decide(&org.claktory, &hex(&tablet), true, &admin).await;
    assert!(refused.as_ref().is_err_and(|why| why.contains("as many devices")), "{refused:?}");

    // Turned away: it waits no more.
    decide(&org.claktory, &hex(&tablet), false, &admin).await.expect("turned away");
    assert_eq!(org.status(&tablet).await.0, "not_admitted");

    // Revoked meanwhile: not let in, whatever the limit.
    let mut devices = feed::people_for_tests(&org.claktory);
    devices[0].devices.truncate(1);
    feed::publish(&org.claktory, "people", Scope::Everyone, json!({"people": devices})).expect("people");
    assert_eq!(org.enroll(&watch, &token(&watch, "s4"), "s4").await.1["state"], "waiting");
    listed(json!({"revoked_devices": [hex(&watch)]}));
    let refused = decide(&org.claktory, &hex(&watch), true, &admin).await;
    assert!(refused.as_ref().is_err_and(|why| why.contains("removed from the organization")), "{refused:?}");
    assert_eq!(people(&org), vec![("cto@urcompany.com".to_owned(), "g-cto".to_owned(), 1)]);

    // And one that isn't waiting.
    assert!(decide(&org.claktory, &hex(&desk), true, &admin).await.is_err_and(|why| why.contains("isn't waiting")));
}

/// Waits for a push to the door whose body `wanted` takes: that body.
async fn pushed(stand_in: &crate::org_door::StandIn, wanted: impl Fn(&Value) -> bool) -> Value {
    let until = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let last = stand_in.got.lock().unwrap().last().map(|got| got.body.clone());
        if let Some(body) = last.filter(|body| wanted(body)) {
            return body;
        }
        assert!(tokio::time::Instant::now() < until, "no such push came: {:?}", stand_in.got.lock().unwrap().last().map(|got| &got.body));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_door_lists_devices_waiting_only_until_an_admin_lets_them_in_or_turns_them_away() {
    let google = Google::new();
    let (org, _, _, _, stand_in) = behind_a_door(&google).await;
    let first = stand_in.got(1).await.remove(0);
    assert_eq!(
        first.body["admission"]["emails"],
        json!(["cto@urcompany.com", "guest@outside.example.test"]),
        "the admins its grants name get a ticket too"
    );
    assert_eq!(first.body["waiting"], json!([]));

    let (laptop, desk, tablet) = (SigningKey::from_bytes(&[4; 32]), SigningKey::from_bytes(&[5; 32]), SigningKey::from_bytes(&[6; 32]));
    let token = |device: &SigningKey, salt: &str| {
        google.token("cto@urcompany.com", "g-cto", Some("urcompany.com"), &org.nonce(device, salt), json!({}))
    };
    assert_eq!(org.enroll(&laptop, &token(&laptop, "s2"), "s2").await.1["state"], "waiting");
    assert_eq!(org.enroll(&desk, &token(&desk, "s3"), "s3").await.1["state"], "waiting");
    assert_eq!(org.enroll(&tablet, &token(&tablet, "s4"), "s4").await.1["state"], "waiting");
    let mut all = vec![public(&laptop).hex(), public(&desk).hex(), public(&tablet).hex()];
    all.sort();
    pushed(&stand_in, |body| body["waiting"] == json!(all)).await;

    // An admin turns the tablet away in the org app.
    let admin = feed::Publisher::Driver(Principal::org_person("cto@urcompany.com", org.key).unwrap());
    factoryd::org::enroll::decide_for_tests(&org.claktory, &public(&tablet).hex(), false, &admin).await.expect("turned away");
    let mut two = vec![public(&laptop).hex(), public(&desk).hex()];
    two.sort();
    pushed(&stand_in, |body| body["waiting"] == json!(two)).await;

    // Lets the laptop in: listed, no longer waiting.
    factoryd::org::enroll::decide_for_tests(&org.claktory, &public(&laptop).hex(), true, &admin).await.expect("let in");
    let body = pushed(&stand_in, |body| body["waiting"] == json!([public(&desk).hex()])).await;
    assert!(body["endpoints"].as_array().unwrap().contains(&json!(public(&laptop).hex())), "{body}");

    // And revokes the desk while it waits: the door no longer lets it reach
    // the org Claktory.
    let listed = json!({"people": feed::people_for_tests(&org.claktory), "revoked_devices": [public(&desk).hex()]});
    feed::publish(&org.claktory, "people", Scope::Everyone, listed).expect("people");
    let body = pushed(&stand_in, |body| body["waiting"] == json!([])).await;
    assert!(!body["endpoints"].as_array().unwrap().contains(&json!(public(&desk).hex())), "{body}");
}
