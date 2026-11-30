//! The organization's feed: its own Claktory publishes documents signed by
//! the organization's key, and a member follows them, nudged as they come;
//! what's held is checked again every time it's read.

use std::sync::Arc;
use std::time::Duration;

use claktory_link::document::Scope;
use claktory_link::{Key, Place, Principal};
use factory_protocol::v1::{self, client_message::Body as ClientRequest};
use factoryd::Factory;
use factoryd::config::Config;
use factoryd::{feed, link};

use crate::common::{Client, View, apply_request, start, temp_dir};

/// A Claktory with organizations on and its tunnel answering.
async fn claktory() -> (Arc<Factory>, Key, std::path::PathBuf) {
    claktory_with(true).await
}

async fn claktory_with(organizations: bool) -> (Arc<Factory>, Key, std::path::PathBuf) {
    let dir = temp_dir();
    let mut config = Config::default();
    config.org.enabled = organizations;
    std::fs::create_dir_all(dir.join("home")).expect("home");
    std::fs::write(dir.join("home/config.json"), config.to_json(&dir.join("home")).expect("json")).expect("config");
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let relays = v1::SetRemoteAccess { relays: vec!["http://127.0.0.1:9/".into()], set_relays: true, ..Default::default() };
    apply_request(&mut client, &mut view, ClientRequest::SetRemoteAccess(relays)).await;
    let key = factoryd::remote::secret_key(factory.home()).expect("key");
    (factory, Key(*key.public().as_bytes()), dir.join("home"))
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

/// Waits until `factory` holds `topic` for `scope` at `version`.
async fn holds(factory: &Factory, topic: &str, scope: &str, version: u64) {
    let wanted = (topic.to_owned(), scope.to_owned(), version);
    for _ in 0..200 {
        if feed::held_for_tests(factory).contains(&wanted) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{topic} for {scope} at {version} never came; holds {:?}", feed::held_for_tests(factory));
}

#[tokio::test]
async fn a_member_follows_its_organizations_feed_as_its_published() {
    let (org_claktory, org_endpoint, _) = claktory().await;
    let (member, member_endpoint, member_home) = claktory().await;
    let (stranger, _, _) = claktory().await;
    let org = feed::found_for_tests(&org_claktory).expect("founded");
    let org_addresses = reached(&org_claktory).await;
    // Pinned before it's listed: its first pull is turned away, and the
    // nudge that comes with the directory listing it brings it in.
    feed::join_for_tests(&member, org, org_endpoint, org_addresses.clone()).expect("joined");
    let member_addresses = reached(&member).await;
    let directory = serde_json::json!({"places": [
        {"id": org_endpoint.hex(), "role": "org", "addresses": org_addresses},
        {"id": member_endpoint.hex(), "role": "member", "addresses": member_addresses}
    ]});
    assert_eq!(feed::publish(&org_claktory, "directory", Scope::Everyone, directory), Ok(1));
    holds(&member, "directory", "*", 1).await;

    // Published later: the member is nudged, and pulls only what's for it.
    let ana = Principal::org_person("ana@urcompany.com", org).unwrap().to_string();
    let on = |claktory: Key| Scope::Place(Place::Claktory(claktory));
    let owner =
        |claktory: Key| serde_json::json!({"grants": [{"who": ana, "bundle": "owner", "place": format!("claktory:{}", claktory.hex())}]});
    assert_eq!(feed::publish(&org_claktory, "grants", on(member_endpoint), owner(member_endpoint)), Ok(2));
    let elsewhere = Key([9; 32]);
    assert_eq!(feed::publish(&org_claktory, "grants", on(elsewhere), owner(elsewhere)), Ok(3));
    let people = serde_json::json!({"people": [{"email": "ana@urcompany.com", "sub": "1077"}]});
    assert_eq!(feed::publish(&org_claktory, "people", Scope::Everyone, people), Ok(4));
    holds(&member, "people", "*", 4).await;
    let mine = format!("claktory:{}", member_endpoint.hex());
    assert_eq!(
        feed::held_for_tests(&member),
        vec![("directory".to_owned(), "*".to_owned(), 1), ("grants".to_owned(), mine.clone(), 2), ("people".to_owned(), "*".to_owned(), 4)],
        "its own grants and everyone's documents, never another Claktory's"
    );

    // Only the organization's own Claktory publishes; a Claktory it doesn't
    // list can't pull.
    let refused = feed::publish(&member, "people", Scope::Everyone, serde_json::json!({"people": []}));
    assert!(refused.is_err(), "{refused:?}");
    let pulled = link::call(&stranger, org_endpoint, &[], &org_addresses, "feed.pull", b"{}").await;
    assert!(pulled.is_err(), "{pulled:?}");

    // A document changed on disk no longer counts.
    let db = rusqlite::Connection::open(member_home.join("factory.db")).expect("db");
    db.execute("UPDATE feed_docs SET text = replace(text, 'a', 'b') WHERE topic = 'grants'", []).expect("changed");
    assert!(!feed::held_for_tests(&member).iter().any(|(topic, _, _)| topic == "grants"), "{:?}", feed::held_for_tests(&member));
}

#[tokio::test]
async fn a_claktory_joins_only_with_organizations_on_and_stays_in_once_pinned() {
    let (off, _, _) = claktory_with(false).await;
    assert!(feed::found_for_tests(&off).is_err(), "organizations are off");

    let (org_claktory, _, home) = claktory().await;
    feed::found_for_tests(&org_claktory).expect("founded");
    std::fs::write(home.join("config.json"), Config::default().to_json(&home).expect("json")).expect("organizations off");
    for _ in 0..200 {
        if !feed::enabled_for_tests(&org_claktory) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!feed::enabled_for_tests(&org_claktory), "the setting was read again");
    let people = serde_json::json!({"people": [{"email": "ana@urcompany.com", "sub": "1077"}]});
    assert_eq!(feed::publish(&org_claktory, "people", Scope::Everyone, people), Ok(1), "still the organization's Claktory");
}

/// A document a member can't read (a newer org Claktory's with a field it
/// doesn't know, or one that breaks a rule) leaves the one before it in
/// force, and the member stays behind on it; one of a topic it doesn't
/// know is kept and not used, and it isn't behind on it; one kept before
/// an update taught it the topic is used only if it reads; and the next
/// one it reads is taken as ever.
#[tokio::test]
async fn a_document_a_member_cant_read_leaves_the_one_before_in_force_and_it_stays_behind() {
    let (org_claktory, org_endpoint, org_home) = claktory().await;
    let (member, member_endpoint, member_home) = claktory().await;
    let org = feed::found_for_tests(&org_claktory).expect("founded");
    let org_addresses = reached(&org_claktory).await;
    feed::join_for_tests(&member, org, org_endpoint, org_addresses.clone()).expect("joined");
    let member_addresses = reached(&member).await;
    let directory = serde_json::json!({"places": [
        {"id": org_endpoint.hex(), "role": "org", "addresses": org_addresses},
        {"id": member_endpoint.hex(), "role": "member", "addresses": member_addresses}
    ]});
    assert_eq!(feed::publish(&org_claktory, "directory", Scope::Everyone, directory), Ok(1));
    let ana = serde_json::json!({"people": [{"email": "ana@urcompany.com", "sub": "1077"}]});
    assert_eq!(feed::publish(&org_claktory, "people", Scope::Everyone, ana.clone()), Ok(2));
    holds(&member, "people", "*", 2).await;
    let behind = |topic: &str, version: u64| feed::behind(&org_claktory, topic, &Scope::Everyone, version);
    let member_holds = |version: u64, behind: &[feed::Behind]| {
        behind.iter().any(|behind| behind.claktory == member_endpoint.hex() && behind.holds == version && behind.seen_at > 0)
    };

    // A field this Claktory doesn't know: signed, but it doesn't read here.
    let newer = serde_json::json!({"people": [{"email": "ana@urcompany.com", "sub": "1077"}], "seats": 3});
    assert_eq!(feed::publish_unchecked_for_tests(&org_claktory, "people", Scope::Everyone, newer), Ok(3));
    assert_eq!(feed::pull(&member).await, Ok(0), "nothing kept");
    assert_eq!(feed::document_for_tests(&member, "people", &Scope::Everyone), Some(ana.clone()), "the one before stays in force");
    assert!(feed::held_for_tests(&member).contains(&("people".to_owned(), "*".to_owned(), 2)));
    assert!(member_holds(2, &behind("people", 3)), "{:?}", behind("people", 3));

    // One that reads but breaks a rule: the same.
    let twice = serde_json::json!({"people": [
        {"email": "ana@urcompany.com", "sub": "1077"}, {"email": "ana@urcompany.com", "sub": "1078"}
    ]});
    assert_eq!(feed::publish_unchecked_for_tests(&org_claktory, "people", Scope::Everyone, twice), Ok(4));
    assert_eq!(feed::pull(&member).await, Ok(0), "nothing kept");
    assert_eq!(feed::document_for_tests(&member, "people", &Scope::Everyone), Some(ana));

    // A topic this Claktory doesn't know: kept, unused, and not behind.
    let rooms = serde_json::json!({"rooms": [{"name": "Launch"}]});
    assert_eq!(feed::publish_unchecked_for_tests(&org_claktory, "rooms", Scope::Everyone, rooms), Ok(5));
    holds(&member, "rooms", "*", 5).await;
    until_not_behind(|| behind("rooms", 5)).await;

    // Kept before an update taught it the topic (here, a people document
    // put in place as if it had been): used only if it reads, so not this
    // one, and the member is behind on people until a good one comes.
    let signed: String = rusqlite::Connection::open(org_home.join("factory.db"))
        .expect("the org's db")
        .query_row("SELECT text FROM feed_docs WHERE topic = 'people'", [], |row| row.get(0))
        .expect("the org's people");
    rusqlite::Connection::open(member_home.join("factory.db"))
        .expect("the member's db")
        .execute("UPDATE feed_docs SET version = 4, text = ?1 WHERE topic = 'people'", [&signed])
        .expect("kept as if before");
    assert_eq!(feed::document_for_tests(&member, "people", &Scope::Everyone), None, "not used");
    assert!(!feed::held_for_tests(&member).iter().any(|(topic, _, _)| topic == "people"), "{:?}", feed::held_for_tests(&member));
    assert_eq!(feed::pull(&member).await, Ok(0), "nothing kept");
    assert!(member_holds(0, &behind("people", 4)), "{:?}", behind("people", 4));

    // The next one it reads is taken, and the member is behind no more.
    let ana_and_ben = serde_json::json!({"people": [
        {"email": "ana@urcompany.com", "sub": "1077"}, {"email": "ben@urcompany.com", "sub": "2088"}
    ]});
    assert_eq!(feed::publish(&org_claktory, "people", Scope::Everyone, ana_and_ben.clone()), Ok(6));
    holds(&member, "people", "*", 6).await;
    assert_eq!(feed::document_for_tests(&member, "people", &Scope::Everyone), Some(ana_and_ben));
    until_not_behind(|| behind("people", 6)).await;
}

/// Waits until `behind` lists no one.
async fn until_not_behind(behind: impl Fn() -> Vec<feed::Behind>) {
    for _ in 0..200 {
        if behind().is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("still behind: {:?}", behind());
}
