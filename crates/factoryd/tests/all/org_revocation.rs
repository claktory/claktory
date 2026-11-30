//! What a device of the organization's has open ends once it may no
//! longer use the Claktory: a localhost forward it holds is cut when its
//! person's grant is narrowed or the device is revoked, without waiting
//! for it to ask again. The org Claktory knows which of its Claktories
//! haven't had a change, a removal say, yet.

use std::time::Duration;

use claktory_link::Key;
use claktory_link::document::Scope;
use factoryd::{feed, link};
use iroh::endpoint::{RecvStream, SendStream};
use serde_json::json;

use crate::allowlist::org;
use crate::members::{key_of, people};
use crate::org_settings::{claktory, reached, until};
use crate::remote::{dial_offering, forward_to};

/// A listener on this machine's localhost that sends back what it's sent.
async fn echo() -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (mut read, mut write) = socket.split();
                let _ = tokio::io::copy(&mut read, &mut write).await;
            });
        }
    });
    port
}

/// Sends `text` up the forward and reads it back.
async fn round_trip(send: &mut SendStream, receive: &mut RecvStream, text: &str) {
    send.write_all(text.as_bytes()).await.expect("sent");
    let mut back = vec![0; text.len()];
    tokio::time::timeout(Duration::from_secs(10), receive.read_exact(&mut back)).await.expect("in time").expect("read");
    assert_eq!(back, text.as_bytes());
}

/// Whether the forward ends, its other side reset or finished, within a
/// few seconds, rather than staying open.
async fn ends(receive: &mut RecvStream) -> bool {
    let mut byte = [0u8; 1];
    matches!(tokio::time::timeout(Duration::from_secs(5), receive.read(&mut byte)).await, Ok(Err(_) | Ok(None)))
}

#[cfg_attr(windows, ignore = "its device reaches this machine directly, and on Windows remote access goes through the relays only")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_members_open_forward_ends_when_its_grant_is_narrowed() {
    let org = org().await;
    let port = echo().await;
    let (_held, _ana, _) = org.connect(&org.ana, "ana").await;
    let local = &org.claktory.local;
    let forwards = dial_offering(&org.ana, local, &local.addresses, &[factoryd::remote::ALPN_FORWARD]).await.expect("let in");
    let (answer, mut send, mut receive) = forward_to(&forwards, port).await;
    assert_eq!(answer, "ok", "a visitor may");
    round_trip(&mut send, &mut receive, "before").await;

    // Bea's grant changing leaves Ana's forward open.
    org.grant(&[("ana", json!({"bundle": "visitor"})), ("bea", json!({"bundle": "message_app_only"}))]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    round_trip(&mut send, &mut receive, "still").await;

    // Ana's narrowed: the forward she holds is cut, unasked.
    org.grant(&[("ana", json!({"bundle": "message_app_only"})), ("bea", json!({"bundle": "message_app_only"}))]);
    assert!(ends(&mut receive).await, "the open forward is cut");
}

#[cfg_attr(windows, ignore = "its device reaches this machine directly, and on Windows remote access goes through the relays only")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revoked_devices_open_forward_ends_though_its_person_may_still_use_the_claktory() {
    let org = org().await;
    let port = echo().await;
    let (_held, _ana, _) = org.connect(&org.ana, "ana").await;
    let local = &org.claktory.local;
    let forwards = dial_offering(&org.ana, local, &local.addresses, &[factoryd::remote::ALPN_FORWARD]).await.expect("let in");
    let (answer, mut send, mut receive) = forward_to(&forwards, port).await;
    assert_eq!(answer, "ok");
    round_trip(&mut send, &mut receive, "before").await;

    // The phone is lost: revoked, Ana's grant unchanged.
    let listed = people(
        json!([
            {"email": "ana@urcompany.com", "sub": "g-ana", "devices": [{"key": key_of(&org.ana).hex(), "name": "iPhone"}]},
            {"email": "bea@urcompany.com", "sub": "g-bea", "devices": [{"key": key_of(&org.bea).hex(), "name": "iPad"}]}
        ]),
        &[&org.ana],
    );
    feed::publish(&org.claktory.factory, "people", Scope::Everyone, listed).expect("people");
    assert!(ends(&mut receive).await, "the open forward is cut");
}

#[tokio::test]
async fn the_org_claktory_knows_which_claktories_havent_had_a_change_yet() {
    let (org_claktory, org_endpoint, _) = claktory().await;
    let (member, member_endpoint, _) = claktory().await;
    let org = feed::found_for_tests(&org_claktory).expect("founded");
    let org_addresses = reached(&org_claktory).await;
    assert!(feed::behind(&org_claktory, "people", &Scope::Everyone, 1).is_empty(), "no directory yet");
    feed::join_for_tests(&member, org, org_endpoint, org_addresses.clone()).expect("joined");
    let org_addresses_again = org_addresses.clone();
    let away = Key([9; 32]);
    let directory = json!({"places": [
        {"id": org_endpoint.hex(), "role": "org", "addresses": org_addresses},
        {"id": member_endpoint.hex(), "role": "member", "addresses": reached(&member).await},
        {"id": away.hex(), "role": "member", "addresses": []}
    ]});
    let listed = feed::publish(&org_claktory, "directory", Scope::Everyone, directory).expect("published");
    let behind_on = |topic: &str, version| {
        feed::behind(&org_claktory, topic, &Scope::Everyone, version).into_iter().map(|behind| (behind.claktory, behind.holds)).collect::<Vec<_>>()
    };
    let behind = |version| behind_on("directory", version);

    // Nudged, the member pulls it and says so; the one away never pulled,
    // and the org Claktory itself never counts.
    until(&org_claktory, |_| behind(listed), |behind| behind.len() == 1).await;
    assert_eq!(behind(listed), [(away.hex(), 0)]);

    // A removal: the member has it as soon as it's pulled it, without
    // waiting for its next pull to say so.
    let removal = feed::publish(&org_claktory, "people", Scope::Everyone, json!({"people": []})).expect("published");
    until(&org_claktory, |_| behind_on("people", removal), |behind| behind.len() == 1).await;
    let away_row = feed::behind(&org_claktory, "people", &Scope::Everyone, removal).remove(0);
    assert_eq!((away_row.claktory, away_row.holds, away_row.seen_at), (away.hex(), 0, 0));
    assert!(feed::behind(&member, "people", &Scope::Everyone, removal).is_empty(), "only the org Claktory knows");
    // Per topic: holding the newest directory isn't holding the removal.
    assert_eq!(behind_on("directory", removal), [(member_endpoint.hex(), listed), (away.hex(), 0)]);

    // A Claktory saying it holds more than was ever published counts as
    // holding only what was.
    let inflated = serde_json::to_vec(&json!({"have": {"people/*": u64::MAX, "directory/*": u64::MAX}})).expect("json");
    link::call(&member, org_endpoint, &[], &org_addresses_again, "feed.pull", &inflated).await.expect("pulled");
    assert_eq!(behind_on("people", removal + 1), [(member_endpoint.hex(), removal), (away.hex(), 0)]);
}
