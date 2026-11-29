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
        let from = Principal::Device { key: public(device), issuer: Issuer::Org(self.key) };
        let body = json!({"id_token": token, "nonce_salt": salt, "device_name": "Ana's phone", "platform": "ios"}).to_string();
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

    let guest = google.token("guest@outside.example.test", "g-guest", None, &org.nonce(&laptop, "s10"), json!({}));
    let (code, body) = org.enroll(&laptop, &guest, "s10").await;
    assert_eq!((code.as_str(), body["state"].as_str()), ("", Some("admitted")), "an email the organization lists: {body}");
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

    let mut revoked = listed;
    revoked["revoked_devices"] = json!([public(&laptop).hex()]);
    feed::publish(&org.claktory, "people", Scope::Everyone, revoked).expect("people");
    assert_eq!(org.status(&laptop).await.0, "revoked", "no pass for a device the organization took back");
}
