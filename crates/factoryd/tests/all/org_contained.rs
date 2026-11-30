//! An organization's traffic goes in and out of a Claktory pinned to it
//! only while that Claktory's agents' commands are contained: the pin in
//! its database decides it's in, never `org.enabled`; containment turned
//! off takes it out at once, both ways, and says why; turned on again, it's
//! back in.

use std::sync::Arc;
use std::time::Duration;

use claktory_link::document::Scope;
use claktory_link::Key;
use factory_protocol::v1::{self, client_message::Body as ClientRequest};
use factoryd::Factory;
use factoryd::config::Config;
use factoryd::{feed, link};

use crate::common::{Client, View, apply_request, start, temp_dir};

/// A Claktory with organizations on and its tunnel answering.
async fn claktory() -> (Arc<Factory>, Key, std::path::PathBuf) {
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

fn holds(factory: &Factory, topic: &str, version: u64) -> bool {
    feed::held_for_tests(factory).iter().any(|(held, scope, at)| held == topic && scope == "*" && *at == version)
}

async fn comes(factory: &Factory, topic: &str, version: u64) {
    for _ in 0..200 {
        if holds(factory, topic, version) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{topic} at {version} never came; holds {:?}", feed::held_for_tests(factory));
}

fn people(emails: &[&str]) -> serde_json::Value {
    serde_json::json!({"people": emails.iter().map(|email| serde_json::json!({"email": email, "sub": "1077"})).collect::<Vec<_>>()})
}

#[tokio::test]
async fn a_claktory_is_in_its_organization_only_while_its_agents_commands_are_contained() {
    let (org_claktory, org_endpoint, _) = claktory().await;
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
    comes(&member, "directory", 1).await;

    // The pin decides it's in: organizations turned off in config.json
    // afterwards change nothing.
    std::fs::write(member_home.join("config.json"), Config::default().to_json(&member_home).expect("json")).expect("organizations off");
    for _ in 0..200 {
        if !feed::enabled_for_tests(&member) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!feed::enabled_for_tests(&member), "config.json wasn't read again");
    assert_eq!(feed::traffic_for_tests(&member), Ok(()));
    assert_eq!(feed::publish(&org_claktory, "people", Scope::Everyone, people(&["ana@urcompany.com"])), Ok(2));
    comes(&member, "people", 2).await;

    // Containment off on the member: out at once, both ways, and it says
    // why, to the person too.
    factoryd::sandbox::contain_for_test(&member, false);
    assert_eq!(feed::traffic_for_tests(&member), Err(feed::UNCONTAINED.to_owned()));
    assert_eq!(feed::publish(&org_claktory, "people", Scope::Everyone, people(&["ana@urcompany.com", "bo@urcompany.com"])), Ok(3));
    let asked = link::call(&member, org_endpoint, &[], &org_addresses, "feed.pull", b"{}").await;
    assert!(matches!(&asked, Err(link::CallError::Unreachable(why)) if why == feed::UNCONTAINED), "it asked: {asked:?}");
    let reached_it = link::call(&org_claktory, member_endpoint, &[], &member_addresses, "feed.nudge", b"{}").await;
    assert!(matches!(reached_it, Err(link::CallError::Unreachable(_))), "it was reached: {reached_it:?}");
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!holds(&member, "people", 3), "what the organization published came in while it was out");
    assert_eq!(feed::out_shown_for_tests(&member).as_deref(), Some(feed::UNCONTAINED), "Settings doesn't say why");

    // On again: back in, and what it missed comes with the next nudge.
    factoryd::sandbox::contain_for_test(&member, true);
    assert_eq!(feed::traffic_for_tests(&member), Ok(()));
    assert_eq!(feed::out_shown_for_tests(&member).as_deref(), Some(""));
    assert_eq!(feed::publish(&org_claktory, "people", Scope::Everyone, people(&["bo@urcompany.com"])), Ok(4));
    comes(&member, "people", 4).await;

    // The organization's own Claktory out: a member that's in can't pull
    // from it either.
    factoryd::sandbox::contain_for_test(&org_claktory, false);
    let pulled = link::call(&member, org_endpoint, &[], &org_addresses, "feed.pull", b"{}").await;
    assert!(matches!(pulled, Err(link::CallError::Unreachable(_))), "it pulled: {pulled:?}");
}

/// Joining contains agents' commands as the person's switch does; where
/// the computer can't, containment stays as it was, the person's agents
/// work as before, and the Claktory stays out, saying why.
#[tokio::test]
async fn joining_contains_agents_commands_and_where_the_computer_cant_it_stays_out_saying_why() {
    let (org_claktory, org_endpoint, _) = claktory().await;
    let org = feed::found_for_tests(&org_claktory).expect("founded");
    assert!(factoryd::sandbox::on_for_test(&org_claktory), "joining didn't contain agents' commands");

    let (member, _, _) = claktory().await;
    factoryd::sandbox::set_namespace_refused_for_test(&member);
    feed::join_for_tests(&member, org, org_endpoint, reached(&org_claktory).await).expect("joined");
    assert!(!factoryd::sandbox::on_for_test(&member), "containment turned on where it can't contain");
    let out = feed::traffic_for_tests(&member).expect_err("in, though nothing is contained");
    assert!(
        out.starts_with("This Claktory is out of its organization: this computer can't contain its agents' commands.")
            && out.contains(factoryd::sandbox::NO_NAMESPACE),
        "{out}"
    );
}
