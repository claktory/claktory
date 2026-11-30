//! Rooms (`factoryd::rooms`): a Claktory that hosts them answers only the
//! people in each room, keeps who's in it in its own records, and seals
//! what it answers a person's device to a key the device names.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use claktory_link::credentials::DevicePass;
use claktory_link::envelope::{Frame, Request, Response, Status};
use claktory_link::seal::SealKey;
use claktory_link::signed::public;
use claktory_link::{Issuer, Key, Place, Principal};
use ed25519_dalek::SigningKey;
use factory_protocol::v1::{self, client_message::Body as ClientRequest};
use factoryd::Factory;
use factoryd::grants::{Bundle, Grant, Permission, RoomAct, What};
use factoryd::link::{self, Caller, Listing, Trust};
use serde_json::{Value, json};

use crate::common::{Client, View, apply_request, start, temp_dir};

const DOMAIN: &str = "urcompany.com";

async fn claktory() -> (Arc<Factory>, Key) {
    let (addr, factory) = start(&temp_dir()).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let relays = v1::SetRemoteAccess { relays: vec!["http://127.0.0.1:9/".into()], set_relays: true, ..Default::default() };
    apply_request(&mut client, &mut view, ClientRequest::SetRemoteAccess(relays)).await;
    let key = factoryd::remote::secret_key(factory.home()).expect("key");
    (factory, Key(*key.public().as_bytes()))
}

/// A Claktory hosting rooms for the organization `org`, where the people
/// named in `owners` hold `owner` (and so may make rooms).
struct Host {
    factory: Arc<Factory>,
    key: Key,
    org: SigningKey,
    /// The Claktories it trusts, and the devices it lists.
    carriers: std::sync::Mutex<(Vec<Key>, HashMap<Key, Listing>)>,
}

impl Host {
    async fn new(owners: &[&str]) -> Host {
        let (factory, key) = claktory().await;
        let host = Host { factory, key, org: SigningKey::from_bytes(&[7; 32]), carriers: Default::default() };
        link::set_trust(&host.factory, host.trust(owners));
        factoryd::rooms::host_for_tests(&host.factory, true).await;
        factoryd::rooms::directory_chat_for_tests(&host.factory, Some(host.key));
        host
    }

    fn trust(&self, owners: &[&str]) -> Trust {
        let (claktories, devices) = self.carriers.lock().unwrap().clone();
        let grants = owners
            .iter()
            .map(|name| Grant { who: self.person(name), what: What::Bundle(Bundle::Owner), place: Place::Claktory(self.key) })
            .collect();
        let people = ["ana", "bob", "carol", "dana"].iter().map(|name| (format!("{name}@{DOMAIN}"), format!("sub-{name}"))).collect();
        Trust { org: Some(public(&self.org)), claktories: claktories.into_iter().collect(), grants, people, devices, ..Trust::default() }
    }

    fn person(&self, name: &str) -> Principal {
        Principal::org_person(&format!("{name}@{DOMAIN}"), public(&self.org)).expect("a person")
    }

    /// `method` as `who` asks it: its answer, or the code it was refused
    /// with.
    async fn ask_as(&self, who: &Principal, method: &str, body: Value) -> Result<Value, String> {
        let caller = Caller { principal: who.clone(), device: None };
        let body = serde_json::to_vec(&body).unwrap();
        match link::dispatch_for_tests(&self.factory, caller, method, &body).await {
            Ok(answer) => Ok(serde_json::from_slice(&answer).expect("JSON")),
            Err(refusal) => Err(refusal.code),
        }
    }

    async fn ask(&self, name: &str, method: &str, body: Value) -> Result<Value, String> {
        self.ask_as(&self.person(name), method, body).await
    }

    /// Ana's room "Sales", with the people in `members`.
    async fn sales(&self, members: &[&str]) -> String {
        let members: Vec<String> = members.iter().map(|name| self.person(name).to_string()).collect();
        let made = self.ask("ana", "room.create", json!({ "name": "Sales", "members": members })).await.expect("made");
        made["room"].as_str().expect("its id").to_owned()
    }

    async fn post(&self, name: &str, room: &str, text: &str) -> Result<Value, String> {
        self.ask(name, "room.post", json!({ "room": room, "text": text })).await
    }

    async fn texts(&self, name: &str, room: &str) -> Result<Vec<String>, String> {
        let read = self.ask(name, "room.read", json!({ "room": room })).await?;
        let messages = read["messages"].as_array().unwrap().iter();
        Ok(messages.filter(|message| message["event"] == "").map(|message| message["text"].as_str().unwrap().to_owned()).collect())
    }

    async fn members(&self, name: &str, room: &str) -> Vec<(String, String)> {
        let read = self.ask(name, "room.read", json!({ "room": room })).await.expect("read");
        read["members"]
            .as_array()
            .unwrap()
            .iter()
            .map(|member| (member["who"].as_str().unwrap().to_owned(), member["bundle"].as_str().unwrap().to_owned()))
            .collect()
    }

    async fn rooms(&self, name: &str) -> Vec<String> {
        let list = self.ask(name, "room.list", json!({})).await.expect("listed");
        list["rooms"].as_array().unwrap().iter().map(|room| room["id"].as_str().unwrap().to_owned()).collect()
    }
}

/// Every method that names a room.
const ON_A_ROOM: [&str; 5] = ["room.read", "room.post", "room.seen", "room.members", "room.leave"];

fn on_a_room(method: &str, room: &str) -> Value {
    match method {
        "room.post" => json!({ "room": room, "text": "hello", "id": "x" }),
        "room.seen" => json!({ "room": room, "seq": 1 }),
        _ => json!({ "room": room }),
    }
}

#[tokio::test]
async fn a_room_is_seen_only_by_its_people_and_one_outside_it_learns_nothing_of_it() {
    let host = Host::new(&["ana"]).await;
    let sales = host.sales(&["bob"]).await;
    host.post("ana", &sales, "Q3 numbers").await.expect("posted");
    assert_eq!(host.rooms("ana").await, std::slice::from_ref(&sales));
    assert_eq!(host.rooms("bob").await, std::slice::from_ref(&sales));
    assert_eq!(host.texts("bob", &sales).await.unwrap(), ["Q3 numbers"]);

    assert!(host.rooms("carol").await.is_empty(), "carol isn't in it");
    let made_up = "AAAAAAAAAAAAAAAAAAAAAA";
    for method in ON_A_ROOM {
        let refused = host.ask("carol", method, on_a_room(method, &sales)).await;
        let unknown = host.ask("carol", method, on_a_room(method, made_up)).await;
        assert_eq!(refused, Err("no_room".to_owned()), "{method}: a room she isn't in");
        assert_eq!(refused, unknown, "{method}: as if it weren't there");
    }
    assert_eq!(host.texts("ana", &sales).await.unwrap(), ["Q3 numbers"], "her tries changed nothing");
    assert_eq!(host.members("ana", &sales).await.len(), 2);
}

#[tokio::test]
async fn the_same_post_id_is_one_message_and_two_posters_ids_are_their_own() {
    let host = Host::new(&["ana"]).await;
    let sales = host.sales(&["bob"]).await;
    let once = host.ask("ana", "room.post", json!({ "room": sales, "text": "hi", "id": "m1" })).await.unwrap();
    let again = host.ask("ana", "room.post", json!({ "room": sales, "text": "hi", "id": "m1" })).await.unwrap();
    assert_eq!(once, again, "the same seq and time");
    assert_eq!(once["seq"], 2, "after the room's making");
    let bobs = host.ask("bob", "room.post", json!({ "room": sales, "text": "hi", "id": "m1" })).await.unwrap();
    assert_eq!(bobs["seq"], 3);
    assert_eq!(host.texts("ana", &sales).await.unwrap(), ["hi", "hi"]);

    let reply = host.ask("bob", "room.post", json!({ "room": sales, "text": "re", "reply_to": 2 })).await.unwrap();
    assert_eq!(reply["seq"], 4);
    let stray = host.ask("bob", "room.post", json!({ "room": sales, "text": "re", "reply_to": 9 })).await;
    assert_eq!(stray, Err("bad_request".to_owned()), "a reply to a message the room doesn't have");

    host.ask("ana", "room.seen", json!({ "room": sales, "seq": 3 })).await.unwrap();
    host.ask("ana", "room.seen", json!({ "room": sales, "seq": 1 })).await.unwrap();
    let list = host.ask("bob", "room.list", json!({})).await.unwrap();
    assert_eq!((list["rooms"][0]["last"].clone(), list["rooms"][0]["seen"].clone()), (json!(4), json!(4)), "his own post is seen");
    let list = host.ask("ana", "room.list", json!({})).await.unwrap();
    assert_eq!(list["rooms"][0]["seen"], 3, "a seen mark never goes down, and hers is her own");
}

#[tokio::test]
async fn a_record_naming_anything_but_a_person_of_the_organization_gives_nothing() {
    let host = Host::new(&["ana"]).await;
    let org = public(&host.org);
    let claktory = Principal::Claktory { key: Key([5; 32]), org: Some(org) };
    let device = Principal::Device { key: Key([6; 32]), issuer: Issuer::Org(org) };
    let agent = Principal::Agent { id: "mike".into(), claktory: host.key };
    let stranger = Principal::org_person("eve@elsewhere.com", Key([8; 32])).unwrap();
    for who in [&claktory, &device, &agent, &stranger, &Principal::Organization(org)] {
        let refused = host.ask("ana", "room.create", json!({ "name": "Sales", "members": [who.to_string()] })).await;
        assert_eq!(refused, Err("bad_request".to_owned()), "made with {who}");
    }
    let sales = host.sales(&["bob"]).await;
    for who in [&claktory, &device, &agent, &stranger] {
        let refused =
            host.ask("ana", "room.members", json!({ "room": sales, "add": [{ "who": who.to_string(), "bundle": "room_member" }] })).await;
        assert_eq!(refused, Err("bad_request".to_owned()), "added {who}");
    }
    let refused = host
        .ask("ana", "room.members", json!({ "room": sales, "add": [{ "who": host.person("carol").to_string(), "bundle": "all" }] }))
        .await;
    assert_eq!(refused, Err("bad_request".to_owned()), "a room record gives only a room's bundles");

    for who in [&claktory, &device, &agent, &stranger] {
        factoryd::rooms::write_record_for_tests(&host.factory, &sales, &who.to_string(), "room_admin");
        let read = host.ask_as(who, "room.read", json!({ "room": sales })).await;
        assert_eq!(read, Err("no_room".to_owned()), "{who}, written straight into the store");
    }
    factoryd::rooms::write_record_for_tests(&host.factory, &sales, &host.person("carol").to_string(), "all");
    assert_eq!(host.texts("carol", &sales).await, Err("no_room".to_owned()), "a bundle no room record gives");
    let members: Vec<String> = host.members("ana", &sales).await.into_iter().map(|(who, _)| who).collect();
    assert_eq!(members, [host.person("ana").to_string(), host.person("bob").to_string()], "none of them is in it");

    host.ask("ana", "room.members", json!({ "room": sales, "add": [{ "who": host.person("bob").to_string(), "bundle": "room_member" }] }))
        .await
        .unwrap();
    let ana_admin = host.ask("ana", "room.read", json!({ "room": sales })).await.unwrap();
    assert_eq!(ana_admin["manage"], true);
    let made = host.ask("bob", "room.create", json!({ "name": "Mine", "members": [] })).await;
    assert_eq!(made, Err("not_granted".to_owned()), "a room's admin or member may make no rooms on the host");
}

#[tokio::test]
async fn an_admin_adds_and_removes_people_and_one_added_reads_what_came_before() {
    let host = Host::new(&["ana"]).await;
    let sales = host.sales(&["bob"]).await;
    host.post("bob", &sales, "before carol").await.unwrap();
    let carol = host.person("carol").to_string();
    let bob = host.person("bob").to_string();
    host.ask("ana", "room.members", json!({ "room": sales, "add": [{ "who": carol, "bundle": "room_member" }] })).await.unwrap();
    assert_eq!(host.texts("carol", &sales).await.unwrap(), ["before carol"]);

    let refused = host.ask("bob", "room.members", json!({ "room": sales, "remove": [carol] })).await;
    assert_eq!(refused, Err("not_granted".to_owned()), "a member doesn't run the room");
    let refused = host.ask("bob", "room.create", json!({ "name": "Mine" })).await;
    assert_eq!(refused, Err("not_granted".to_owned()));
    let refused = host.ask("ana", "room.members", json!({ "room": sales, "add": [{ "who": bob, "bundle": "room_admin" }] })).await;
    assert_eq!(refused, Err("not_granted".to_owned()), "only one who may make rooms runs one");
    let read = host.ask("ana", "room.read", json!({ "room": sales })).await.unwrap();
    let may_admin: Vec<(&str, bool)> =
        read["members"].as_array().unwrap().iter().map(|member| (member["who"].as_str().unwrap(), member["may_admin"] == true)).collect();
    assert!(
        may_admin.contains(&(host.person("ana").to_string().as_str(), true)) && may_admin.contains(&(bob.as_str(), false)),
        "{may_admin:?}"
    );

    host.ask("ana", "room.members", json!({ "room": sales, "remove": [bob] })).await.unwrap();
    assert_eq!(host.texts("bob", &sales).await, Err("no_room".to_owned()));
    let read = host.ask("carol", "room.read", json!({ "room": sales })).await.unwrap();
    let events: Vec<(String, Value)> = read["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["event"] != "")
        .map(|message| (message["event"].as_str().unwrap().to_owned(), message["who"].clone()))
        .collect();
    assert_eq!(events, [("created".to_owned(), json!([bob])), ("added".to_owned(), json!([carol])), ("removed".to_owned(), json!([bob]))]);
    assert!(host.rooms("bob").await.is_empty());
    let refused = host.ask("ana", "room.members", json!({ "room": sales, "remove": [host.person("ana").to_string()] })).await;
    assert_eq!(refused, Err("last_admin".to_owned()), "a room keeps an admin while anyone's in it");
}

/// The organization's chat Claktory: its admins hold `visitor` there and
/// no one owns it, so each reads and runs every room, one they aren't in
/// too (13).
#[tokio::test]
async fn two_admins_visiting_the_chat_claktory_read_and_run_a_room_they_arent_in() {
    let host = Host::new(&[]).await;
    let mut trust = host.trust(&[]);
    trust.grants = vec![
        Grant { who: host.person("ana"), what: What::Permission(Permission::Room(RoomAct::Create)), place: Place::Claktory(host.key) },
        Grant { who: host.person("carol"), what: What::Bundle(Bundle::Visitor), place: Place::Claktory(host.key) },
        Grant { who: host.person("dana"), what: What::Bundle(Bundle::Visitor), place: Place::Claktory(host.key) },
    ];
    link::set_trust(&host.factory, trust);
    let sales = host.sales(&["bob"]).await;
    host.post("bob", &sales, "Q3 numbers").await.expect("posted");
    for admin in ["carol", "dana"] {
        assert!(host.rooms(admin).await.contains(&sales), "{admin} lists it");
        assert_eq!(host.texts(admin, &sales).await.unwrap(), ["Q3 numbers"], "{admin} reads it");
        assert!(!host.members(admin, &sales).await.iter().any(|(who, _)| *who == host.person(admin).to_string()), "{admin} isn't in it");
    }
    let bob = host.person("bob").to_string();
    host.ask("carol", "room.members", json!({ "room": sales, "remove": [bob.clone()] })).await.expect("one admin runs it");
    assert_eq!(host.texts("bob", &sales).await, Err("no_room".to_owned()));
    host.ask("dana", "room.members", json!({ "room": sales, "add": [{ "who": bob, "bundle": "room_member" }] })).await.expect("so does the other");
    assert_eq!(host.texts("bob", &sales).await.unwrap(), ["Q3 numbers"]);
}

#[tokio::test]
async fn one_leaves_a_room_but_its_last_admin_stays_while_others_remain() {
    let host = Host::new(&["ana"]).await;
    let sales = host.sales(&["bob", "carol"]).await;
    host.ask("bob", "room.leave", json!({ "room": sales })).await.unwrap();
    assert_eq!(host.members("ana", &sales).await.len(), 2);
    assert_eq!(host.texts("bob", &sales).await, Err("no_room".to_owned()));
    assert_eq!(host.ask("bob", "room.leave", json!({ "room": sales })).await, Err("no_room".to_owned()), "a room he isn't in");
    assert_eq!(host.ask("ana", "room.leave", json!({ "room": sales })).await, Err("last_admin".to_owned()));
    host.ask("carol", "room.leave", json!({ "room": sales })).await.unwrap();
    host.ask("ana", "room.leave", json!({ "room": sales })).await.expect("alone in it, she leaves");
    assert!(host.members("ana", &sales).await.is_empty(), "no one's in it; as the host's owner, she still reads it");
}

#[tokio::test]
async fn of_the_only_two_admins_leaving_at_once_exactly_one_leaves() {
    let host = Host::new(&["ana", "dana"]).await;
    for _ in 0..10 {
        let sales = host.sales(&["carol"]).await;
        let dana = host.person("dana").to_string();
        host.ask("ana", "room.members", json!({ "room": sales, "add": [{ "who": dana, "bundle": "room_admin" }] })).await.unwrap();
        let (ana, dana) =
            tokio::join!(host.ask("ana", "room.leave", json!({ "room": sales })), host.ask("dana", "room.leave", json!({ "room": sales })));
        let mut outcomes =
            [ana.map(|_| "left".to_owned()), dana.map(|_| "left".to_owned())].map(|outcome| outcome.unwrap_or_else(|code| code));
        outcomes.sort();
        assert_eq!(outcomes, ["last_admin", "left"]);
        let admins = host.ask("carol", "room.read", json!({ "room": sales })).await.unwrap()["members"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|member| member["bundle"] == "room_admin")
            .count();
        assert_eq!(admins, 1);
    }
}

#[tokio::test]
async fn posting_is_held_to_sixty_a_minute_and_a_claktory_the_directory_doesnt_name_serves_none_whatever_its_setting() {
    let host = Host::new(&["ana"]).await;
    let sales = host.sales(&["bob"]).await;
    for n in 0..60 {
        host.post("bob", &sales, &format!("{n}")).await.expect("within the minute's posts");
    }
    assert_eq!(host.post("bob", &sales, "one more").await, Err("too_many".to_owned()));
    host.post("ana", &sales, "hers").await.expect("each person has their own");

    // The directory names another chat Claktory: this one, rooms.host still
    // on, sends its devices there and serves no room.
    let chat = Key::from_hex(&"ab".repeat(32)).expect("a key");
    factoryd::rooms::directory_chat_for_tests(&host.factory, Some(chat));
    assert_eq!(factoryd::rooms::shown_host_for_tests(&host.factory), Some(chat.hex()));
    for method in ON_A_ROOM {
        assert_eq!(host.ask("ana", method, on_a_room(method, &sales)).await, Err("unknown_method".to_owned()), "{method}");
    }
    for method in ["room.list", "room.create", "room.people"] {
        assert_eq!(host.ask("ana", method, json!({ "name": "x" })).await, Err("unknown_method".to_owned()), "{method}");
    }
    // Named again, it hosts again; and with none named, there are no rooms.
    factoryd::rooms::directory_chat_for_tests(&host.factory, Some(host.key));
    assert_eq!(factoryd::rooms::shown_host_for_tests(&host.factory), Some(host.key.hex()));
    host.post("ana", &sales, "back").await.expect("hosting again");
    factoryd::rooms::directory_chat_for_tests(&host.factory, None);
    assert_eq!(factoryd::rooms::shown_host_for_tests(&host.factory), None);
    assert_eq!(host.ask("ana", "room.list", json!({})).await, Err("unknown_method".to_owned()));
}

#[tokio::test]
async fn outside_an_organization_the_setting_alone_says_whether_a_claktory_hosts_rooms() {
    let (factory, key) = claktory().await;
    factoryd::rooms::host_for_tests(&factory, false).await;
    assert_eq!(factoryd::rooms::shown_host_for_tests(&factory), None);
    factoryd::rooms::host_for_tests(&factory, true).await;
    assert_eq!(factoryd::rooms::shown_host_for_tests(&factory), Some(key.hex()));
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

static REQUEST: AtomicU8 = AtomicU8::new(1);

/// A host and a Claktory that carries its people's devices' requests to
/// it, with `devices` listed for their people.
async fn carried(devices: &[(&SigningKey, &str)]) -> (Host, Arc<Factory>) {
    let host = Host::new(&["ana"]).await;
    let (carrier, carrier_key) = claktory().await;
    let listed = devices
        .iter()
        .map(|(key, name)| (public(key), Listing { email: format!("{name}@{DOMAIN}"), person: (*name).into(), name: "Phone".into() }))
        .collect();
    *host.carriers.lock().unwrap() = (vec![carrier_key], listed);
    link::set_trust(&host.factory, host.trust(&["ana"]));
    let addresses = tunnel_up(&host.factory).await;
    assert!(!addresses.is_empty(), "the host's tunnel said where it is");
    let org = public(&host.org);
    let trust = Trust { org: Some(org), claktories: [host.key].into(), addresses: [(host.key, addresses)].into(), ..Trust::default() };
    link::set_trust(&carrier, trust);
    // Trusting another Claktory starts the carrier's own tunnel, which a
    // follow dials out through.
    assert!(!tunnel_up(&carrier).await.is_empty(), "the carrier's tunnel started");
    (host, carrier)
}

/// The addresses `factory`'s tunnel answers on, once it says (empty if it
/// never does).
async fn tunnel_up(factory: &Factory) -> Vec<String> {
    for _ in 0..300 {
        let addresses = link::reached_for_tests(factory).1;
        if !addresses.is_empty() {
            return addresses;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Vec::new()
}

/// `method` signed by `key`, the device of `name`, with its pass, sealed
/// to `seal` (empty: unsealed): the frame and its request's id.
fn signed(host: &Host, key: &SigningKey, name: &str, method: &str, body: Value, seal: &str) -> (Vec<u8>, String) {
    let org = public(&host.org);
    let pass = DevicePass {
        v: 1,
        org: org.b64(),
        device: public(key).hex(),
        person: format!("{name}@{DOMAIN}"),
        sub: format!("sub-{name}"),
        iat: now(),
        exp: None,
        serial: 1,
    }
    .issue(&host.org);
    let from = Principal::Device { key: public(key), issuer: Issuer::Org(org) }.to_string();
    let id = [REQUEST.fetch_add(1, Ordering::Relaxed); 16];
    let body = serde_json::to_vec(&body).unwrap();
    let frame = Request::sign_sealed(key, &from, vec![pass], &host.key, method, &body, id, now(), seal);
    let request_id = serde_json::from_slice::<Value>(&frame.header).unwrap()["id"].as_str().unwrap().to_owned();
    (frame.encode(), request_id)
}

/// A request carried for the device `key` of `name`: the host's answer,
/// as checked, and the bytes the carrier passed back.
async fn ask_carried(
    host: &Host,
    carrier: &Arc<Factory>,
    key: &SigningKey,
    name: &str,
    method: &str,
    body: Value,
    seal: &str,
) -> (Response, String, Vec<u8>) {
    let (frame, request_id) = signed(host, key, name, method, body, seal);
    let request = v1::LinkRequest { target: host.key.hex(), frame };
    let answer = link::carry_for_tests(carrier, &public(key).hex(), request).await.expect("carried");
    let response = Response::check(Frame::decode(&answer).expect("a frame"), &host.key, &request_id).expect("the host's answer");
    (response, request_id, answer)
}

#[tokio::test]
async fn what_a_device_reads_through_its_claktory_is_sealed_to_it_and_only_a_listed_device_reads() {
    let device = SigningKey::from_bytes(&[3; 32]);
    let unlisted = SigningKey::from_bytes(&[4; 32]);
    let (host, carrier) = carried(&[(&device, "ana")]).await;
    let sales = host.sales(&["bob"]).await;
    host.post("ana", &sales, "the secret plan").await.unwrap();

    let seal = SealKey::new().unwrap();
    let (response, request_id, passed) =
        ask_carried(&host, &carrier, &device, "ana", "room.read", json!({ "room": sales }), &seal.public_b64()).await;
    assert_eq!((response.header.status, response.header.sealed), (Status::Ok, true));
    let read: Value = serde_json::from_slice(&seal.open(&request_id, 0, &response.body).expect("opens with its key")).unwrap();
    assert_eq!(read["messages"][1]["text"], "the secret plan");
    assert!(!String::from_utf8_lossy(&passed).contains("secret plan"), "what the carrier passed holds no text");
    assert!(SealKey::new().unwrap().open(&request_id, 0, &response.body).is_err(), "no other key opens it");
    assert!(seal.open(&request_id, 1, &response.body).is_err(), "nor as another frame");
    assert!(factoryd::rooms::texts_for_tests(&carrier).is_empty(), "the carrier keeps none of it");

    let (unsealed, _, _) = ask_carried(&host, &carrier, &device, "ana", "room.read", json!({ "room": sales }), "").await;
    assert_eq!((unsealed.header.status, unsealed.header.code.as_str()), (Status::Refused, "bad_request"), "a device's read goes sealed");
    let other_seal = SealKey::new().unwrap().public_b64();
    let (unlisted, _, _) = ask_carried(&host, &carrier, &unlisted, "ana", "room.list", json!({}), &other_seal).await;
    assert_eq!(
        (unlisted.header.status, unlisted.header.code.as_str()),
        (Status::Refused, "bad_credentials"),
        "a key the host doesn't list for her"
    );
}

/// One device's follow, as its connection gets it.
struct Following<'a> {
    port: &'a link::follows::PortForTests,
    follow: u64,
    request_id: String,
    seal: SealKey,
    next: u64,
}

impl Following<'_> {
    /// The follow's next frame, opened; None when it closed instead.
    async fn frame(&mut self, host: &Host) -> Option<Value> {
        let body = tokio::time::timeout(Duration::from_secs(20), self.port.next()).await.expect("a frame in time");
        match body {
            v1::server_message::Body::LinkFrame(frame) => {
                assert_eq!(frame.follow, self.follow);
                let response = Response::check(Frame::decode(&frame.frame).unwrap(), &host.key, &self.request_id).expect("the host's");
                assert_eq!(response.header.status, Status::Ok, "{}", response.header.code);
                assert!(!String::from_utf8_lossy(&frame.frame).contains("plan"), "the carrier passes nothing it can read");
                let opened = self.seal.open(&self.request_id, self.next, &response.body).expect("this frame, in order");
                self.next += 1;
                Some(serde_json::from_slice(&opened).unwrap())
            }
            v1::server_message::Body::LinkClosed(closed) => {
                assert_eq!((closed.follow, closed.code.as_str()), (self.follow, ""));
                None
            }
            other => panic!("{other:?}"),
        }
    }

    /// The host ends it: a last frame saying so, then it closes.
    async fn ends(&mut self, host: &Host) {
        assert_eq!(self.frame(host).await, Some(json!({ "end": true })));
        assert_eq!(self.frame(host).await, None);
    }

    async fn nothing_more(&self) {
        let more = tokio::time::timeout(Duration::from_millis(500), self.port.next()).await;
        assert!(more.is_err(), "nothing after: {more:?}");
    }
}

async fn follow<'a>(
    host: &Host,
    carrier: &Arc<Factory>,
    port: &'a link::follows::PortForTests,
    key: &SigningKey,
    name: &str,
    follow: u64,
    rooms: Value,
) -> Result<Following<'a>, v1::ErrorCode> {
    let seal = SealKey::new().unwrap();
    let (frame, request_id) = signed(host, key, name, "room.follow", json!({ "rooms": rooms }), &seal.public_b64());
    let request = v1::LinkFollow { follow, target: host.key.hex(), frame };
    port.follow(carrier, &public(key).hex(), request).await.map_err(|(code, _)| code)?;
    Ok(Following { port, follow, request_id, seal, next: 0 })
}

#[tokio::test]
async fn a_follow_through_ones_own_claktory_brings_each_post_in_order_and_ends_with_leaving() {
    let phone = SigningKey::from_bytes(&[3; 32]);
    let laptop = SigningKey::from_bytes(&[5; 32]);
    let (host, carrier) = carried(&[(&phone, "bob"), (&laptop, "bob")]).await;
    let sales = host.sales(&["bob", "carol"]).await;
    let (phone_port, laptop_port) = (link::follows::PortForTests::new(), link::follows::PortForTests::new());
    let mut every = follow(&host, &carrier, &phone_port, &phone, "bob", 1, json!("*")).await.expect("followed");
    let mut these = follow(&host, &carrier, &laptop_port, &laptop, "bob", 7, json!([sales])).await.expect("followed");
    assert_eq!(every.frame(&host).await.unwrap(), json!({ "following": [sales] }));
    assert_eq!(these.frame(&host).await.unwrap(), json!({ "following": [sales] }));

    for text in ["the plan, one", "the plan, two"] {
        host.post("ana", &sales, text).await.unwrap();
    }
    for following in [&mut every, &mut these] {
        for (seq, text) in [(2, "the plan, one"), (3, "the plan, two")] {
            let frame = following.frame(&host).await.unwrap();
            assert_eq!(
                (frame["room"].as_str(), frame["message"]["seq"].as_i64(), frame["message"]["text"].as_str()),
                (Some(sales.as_str()), Some(seq), Some(text))
            );
        }
    }
    host.ask("carol", "room.seen", json!({ "room": sales, "seq": 3 })).await.unwrap();
    let seen = every.frame(&host).await.unwrap();
    assert_eq!((seen["seen"].as_i64(), seen["who"].as_str()), (Some(3), Some(host.person("carol").to_string().as_str())));
    these.frame(&host).await.unwrap();

    host.ask("bob", "room.leave", json!({ "room": sales })).await.unwrap();
    for following in [&mut every, &mut these] {
        assert_eq!(following.frame(&host).await.unwrap(), json!({ "room": sales, "gone": true }), "his own leaving");
    }
    these.ends(&host).await;
    host.post("ana", &sales, "the plan, three").await.unwrap();
    every.nothing_more().await;
    let (read, _, _) =
        ask_carried(&host, &carrier, &laptop, "bob", "room.read", json!({ "room": sales }), &SealKey::new().unwrap().public_b64()).await;
    assert_eq!(read.header.code, "no_room");
    let refused = follow(&host, &carrier, &laptop_port, &laptop, "bob", 8, json!([sales])).await.expect("carried");
    let mut refused = refused;
    let body = tokio::time::timeout(Duration::from_secs(20), refused.port.next()).await.unwrap();
    let v1::server_message::Body::LinkFrame(frame) = body else { panic!("{body:?}") };
    let response = Response::check(Frame::decode(&frame.frame).unwrap(), &host.key, &refused.request_id).unwrap();
    assert_eq!(response.header.code, "no_room", "a follow of a room he left");
    assert_eq!(refused.frame(&host).await, None);

    // Added again, the follow of every room hears it once more.
    let bob = host.person("bob").to_string();
    host.ask("ana", "room.members", json!({ "room": sales, "add": [{ "who": bob, "bundle": "room_member" }] })).await.unwrap();
    let added = every.frame(&host).await.unwrap();
    assert_eq!((added["message"]["event"].as_str(), added["message"]["who"].clone()), (Some("added"), json!([bob])));
    assert!(every.frame(&host).await.unwrap()["members"].is_array());

    // A device carries at most four follows.
    for n in 0..3 {
        follow(&host, &carrier, &phone_port, &phone, "bob", 100 + n, json!("*")).await.expect("within four");
    }
    let fifth = follow(&host, &carrier, &phone_port, &phone, "bob", 200, json!("*")).await;
    assert_eq!(fifth.err(), Some(v1::ErrorCode::RateLimited));
    phone_port.unfollow(1);
}

#[tokio::test]
async fn a_person_the_organization_removes_or_binds_again_loses_every_room() {
    let phone = SigningKey::from_bytes(&[3; 32]);
    let (host, carrier) = carried(&[(&phone, "bob")]).await;
    let sales = host.sales(&["bob", "carol"]).await;
    let port = link::follows::PortForTests::new();
    let mut every = follow(&host, &carrier, &port, &phone, "bob", 1, json!("*")).await.expect("followed");
    every.frame(&host).await.unwrap();

    let mut trust = host.trust(&["ana"]);
    trust.people.remove(&format!("bob@{DOMAIN}"));
    link::set_trust(&host.factory, trust);
    every.ends(&host).await;
    let members: Vec<String> = host.members("ana", &sales).await.into_iter().map(|(who, _)| who).collect();
    assert_eq!(members, [host.person("ana").to_string(), host.person("carol").to_string()]);

    // Back with the same email: none of the old rooms.
    link::set_trust(&host.factory, host.trust(&["ana"]));
    assert!(host.rooms("bob").await.is_empty());
    assert_eq!(host.texts("bob", &sales).await, Err("no_room".to_owned()));

    // Carol pinned to another Google account: a new person, in no room.
    let mut trust = host.trust(&["ana"]);
    trust.people.insert(format!("carol@{DOMAIN}"), "another".into());
    link::set_trust(&host.factory, trust);
    assert_eq!(host.texts("carol", &sales).await, Err("no_room".to_owned()));
    let read = host.ask("ana", "room.read", json!({ "room": sales })).await.unwrap();
    let removed: Vec<&Value> = read["messages"].as_array().unwrap().iter().filter(|message| message["event"] == "removed").collect();
    assert_eq!(removed.len(), 2, "each change shows in the room");
}
