//! Links between Claktories (`claktory-link/1`): a request signed by the
//! Claktory asking, served by one that trusts it, answered and signed by
//! it, once the asker's grants allow the method; an endpoint it doesn't
//! trust is turned away before a frame.

use std::sync::Arc;
use std::time::Duration;

use claktory_link::credentials::{AgentCertificate, DevicePass};
use claktory_link::envelope::{Frame, Request, Response, Status};
use claktory_link::signed::public;
use claktory_link::{Issuer, Key, Place, Principal};
use ed25519_dalek::SigningKey;
use factory_protocol::v1::{self, client_message::Body as ClientRequest};
use factoryd::Factory;
use factoryd::grants::{Access, Bundle, Grant, OrgPiece, Permission, What};
use factoryd::link::{self, Served, Trust};

use crate::common::{Client, View, apply_request, start, temp_dir};

async fn claktory(dir: &std::path::Path) -> (Arc<Factory>, Key) {
    let (addr, factory) = start(dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let relays = v1::SetRemoteAccess { relays: vec!["http://127.0.0.1:9/".into()], set_relays: true, ..Default::default() };
    apply_request(&mut client, &mut view, ClientRequest::SetRemoteAccess(relays)).await;
    let key = factoryd::remote::secret_key(factory.home()).expect("key");
    (factory, Key(*key.public().as_bytes()))
}

/// Serves "test.whoami", which needs `use` here: the caller as the serving
/// Claktory saw it. The method checks nothing itself.
fn whoami(factory: &Factory) {
    serve(factory, "test.whoami", Permission::Use);
}

fn serve(factory: &Factory, name: &str, permission: Permission) {
    let method: link::Method = Arc::new(|_, caller, _, _| Box::pin(async move { Ok(caller.principal.to_string().into_bytes()) }));
    link::serve_method(factory, name, Served::here(permission, method));
}

/// `what` for `who` on the Claktory `on`.
fn grant(who: &Principal, what: What, on: Key) -> Grant {
    Grant { who: who.clone(), what, place: Place::Claktory(on) }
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

#[tokio::test]
async fn a_trusted_claktory_is_answered_as_itself_and_an_untrusted_one_is_turned_away() {
    let org = Key([7; 32]);
    let (asker, asker_key) = claktory(&temp_dir()).await;
    let (server, server_key) = claktory(&temp_dir()).await;
    let trusting = |keys: &[Key]| Trust { org: Some(org), claktories: keys.iter().copied().collect(), ..Trust::default() };
    link::set_trust(&asker, trusting(&[server_key]));
    let stranger = Key([9; 32]);
    link::set_trust(&server, trusting(&[stranger]));
    whoami(&server);
    let addresses = reached(&server).await;
    reached(&asker).await;

    // Not trusted: the gate turns it away.
    let turned = link::call(&asker, server_key, &[], &addresses, "test.whoami", b"{}").await;
    assert!(matches!(turned, Err(link::CallError::Unreachable(_))), "{turned:?}");

    link::set_trust(&server, trusting(&[asker_key]));
    let ungranted = link::call(&asker, server_key, &[], &addresses, "test.whoami", b"{}").await.expect("an answer");
    assert_eq!(
        (ungranted.header.status, ungranted.header.code.as_str()),
        (Status::Refused, "not_granted"),
        "trusted, but nothing granted: a method that checks nothing itself is still closed"
    );

    let caller = Principal::Claktory { key: asker_key, org: Some(org) };
    let granted = Trust { grants: vec![grant(&caller, What::Permission(Permission::Use), server_key)], ..trusting(&[asker_key]) };
    link::set_trust(&server, granted);
    let answer = link::call(&asker, server_key, &[], &addresses, "test.whoami", b"{}").await.expect("an answer");
    assert_eq!(answer.header.status, Status::Ok);
    assert_eq!(String::from_utf8(answer.body).unwrap(), caller.to_string(), "it asked as itself");

    let unknown = link::call(&asker, server_key, &[], &addresses, "test.nothing", b"{}").await.expect("an answer");
    assert_eq!((unknown.header.status, unknown.header.code.as_str()), (Status::Refused, "unknown_method"));

    // Trusted no more: turned away again.
    link::set_trust(&server, trusting(&[stranger]));
    let turned = link::call(&asker, server_key, &[], &addresses, "test.whoami", b"{}").await;
    assert!(turned.is_err(), "{turned:?}");
}

#[tokio::test]
async fn a_claktory_of_another_organization_isnt_taken_at_its_word() {
    let (asker, asker_key) = claktory(&temp_dir()).await;
    let (server, server_key) = claktory(&temp_dir()).await;
    link::set_trust(&asker, Trust { org: Some(Key([8; 32])), claktories: [server_key].into(), ..Trust::default() });
    link::set_trust(&server, Trust { org: Some(Key([7; 32])), claktories: [asker_key].into(), ..Trust::default() });
    whoami(&server);
    let addresses = reached(&server).await;
    reached(&asker).await;
    let answer = link::call(&asker, server_key, &[], &addresses, "test.whoami", b"{}").await.expect("an answer");
    assert_eq!((answer.header.status, answer.header.code.as_str()), (Status::Refused, "bad_credentials"));
}

fn pass(org: &SigningKey, device: Key, person: &str) -> String {
    DevicePass {
        v: 1,
        org: public(org).b64(),
        device: device.hex(),
        person: person.into(),
        sub: "1077".into(),
        iat: now(),
        exp: None,
        serial: 1,
    }
    .issue(org)
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

#[tokio::test]
async fn a_devices_own_claktory_carries_its_signed_request_and_only_its_own() {
    let org = SigningKey::from_bytes(&[7; 32]);
    let (carrier, carrier_key) = claktory(&temp_dir()).await;
    let (server, server_key) = claktory(&temp_dir()).await;
    let ana = Principal::org_person("ana@urcompany.com", public(&org)).expect("a person");
    let grants = vec![grant(&ana, What::Permission(Permission::Use), server_key)];
    let people = [("ana@urcompany.com".to_owned(), "1077".to_owned())].into();
    link::set_trust(&server, Trust { org: Some(public(&org)), claktories: [carrier_key].into(), grants, people, ..Trust::default() });
    whoami(&server);
    let addresses = reached(&server).await;
    let trust =
        Trust { org: Some(public(&org)), claktories: [server_key].into(), addresses: [(server_key, addresses)].into(), ..Trust::default() };
    link::set_trust(&carrier, trust);
    reached(&carrier).await;

    let device = SigningKey::from_bytes(&[3; 32]);
    let from = Principal::Device { key: public(&device), issuer: Issuer::Org(public(&org)) }.to_string();
    let creds = vec![pass(&org, public(&device), "ana@urcompany.com")];
    let frame = Request::sign(&device, &from, creds.clone(), &server_key, "test.whoami", b"{}", [1; 16], now());
    let request_id = serde_json::from_slice::<serde_json::Value>(&frame.header).unwrap()["id"].as_str().unwrap().to_owned();
    let carried = |frame: &claktory_link::envelope::Frame, target: Key| v1::LinkRequest { target: target.hex(), frame: frame.encode() };

    let answer = link::carry_for_tests(&carrier, &public(&device).hex(), carried(&frame, server_key)).await.expect("carried");
    let answer = Response::check(Frame::decode(&answer).expect("a frame"), &server_key, &request_id).expect("the server's own answer");
    assert_eq!(answer.header.status, Status::Ok);
    assert_eq!(
        String::from_utf8(answer.body).unwrap(),
        format!("person:ana@urcompany.com@org.{}", public(&org).b64()),
        "it asked as its person"
    );

    let someone_else = SigningKey::from_bytes(&[4; 32]);
    let refused = link::carry_for_tests(&carrier, &public(&someone_else).hex(), carried(&frame, server_key)).await;
    assert_eq!(refused.map_err(|(code, _)| code), Err(v1::ErrorCode::InvalidRequest), "a device carries only what it signed");
    let refused = link::carry_for_tests(&carrier, "", carried(&frame, server_key)).await;
    assert_eq!(refused.map_err(|(code, _)| code), Err(v1::ErrorCode::InvalidRequest), "only through the tunnel");
    let elsewhere = Key([9; 32]);
    let other = Request::sign(&device, &from, creds, &elsewhere, "test.whoami", b"{}", [2; 16], now());
    let refused = link::carry_for_tests(&carrier, &public(&device).hex(), carried(&other, elsewhere)).await;
    assert_eq!(refused.map_err(|(code, _)| code), Err(v1::ErrorCode::NotFound), "only to the organization's Claktories");
}

#[tokio::test]
async fn this_computers_app_cant_send_a_request_to_another_claktory() {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut client, _, _) = Client::connect(addr).await;
    let request = ClientRequest::LinkRequest(v1::LinkRequest { target: Key([9; 32]).hex(), frame: vec![0; 8] });
    let reply = client.request(request).await;
    assert!(
        matches!(&reply.body, factory_protocol::v1::server_message::Body::Error(error) if error.code == v1::ErrorCode::InvalidRequest as i32),
        "{:?}",
        reply.body
    );
}

#[tokio::test]
async fn an_agent_of_another_claktory_holds_no_organization_write_whatever_its_granted() {
    let org = Key([7; 32]);
    let (carrier, carrier_key) = claktory(&temp_dir()).await;
    let (server, server_key) = claktory(&temp_dir()).await;
    let agent_key = SigningKey::from_bytes(&[5; 32]);
    let agent = Principal::Agent { id: "mike".into(), claktory: carrier_key };
    let grants = vec![grant(&agent, What::Bundle(Bundle::All), server_key)];
    link::set_trust(&server, Trust { org: Some(org), claktories: [carrier_key].into(), grants, ..Trust::default() });
    serve(&server, "test.people.read", Permission::Org(OrgPiece::People, Access::Read));
    serve(&server, "test.people.write", Permission::Org(OrgPiece::People, Access::Write));
    let addresses = reached(&server).await;
    let trust = Trust { org: Some(org), claktories: [server_key].into(), addresses: [(server_key, addresses)].into(), ..Trust::default() };
    link::set_trust(&carrier, trust);
    reached(&carrier).await;

    let carrier_secret = SigningKey::from_bytes(&factoryd::remote::secret_key(carrier.home()).expect("key").to_bytes());
    let certificate = AgentCertificate::issue(&carrier_secret, "mike", &public(&agent_key), now());
    let ask = |method: &str, id: u8| {
        let frame = Request::sign(&agent_key, &agent.to_string(), vec![certificate.clone()], &server_key, method, b"{}", [id; 16], now());
        let request_id = serde_json::from_slice::<serde_json::Value>(&frame.header).unwrap()["id"].as_str().unwrap().to_owned();
        (v1::LinkRequest { target: server_key.hex(), frame: frame.encode() }, request_id)
    };
    for (method, id, expected) in [("test.people.read", 1, ""), ("test.people.write", 2, "not_granted")] {
        let (request, request_id) = ask(method, id);
        let answer = link::carry_for_tests(&carrier, &public(&agent_key).hex(), request).await.expect("carried");
        let answer = Response::check(Frame::decode(&answer).expect("a frame"), &server_key, &request_id).expect("its answer");
        assert_eq!(answer.header.code, expected, "{method}");
    }
}
