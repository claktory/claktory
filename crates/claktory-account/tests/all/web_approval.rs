//! The account page signs in with an emailed code alone, so once the
//! account has a device that may approve, deleting it or removing what it
//! holds waits for that device's approval: a code from the mailbox alone
//! locks no one out.

use claktory_account::protocol::*;
use claktory_account::server::Config;
use serde_json::json;

use crate::authorize::{EMAIL, decide, shown, word};
use crate::support::*;
use crate::web::{field, get, post_form, web_sign_in};

/// The request id the page sent the browser on to.
fn asked_id(answer: &Answer) -> String {
    assert_eq!(answer.status, 303, "{}", answer.text());
    let to = answer.headers.get("location").and_then(|value| value.to_str().ok()).expect("a location");
    to.strip_prefix("/account/approval?id=").unwrap_or_else(|| panic!("{to}")).to_owned()
}

fn accounts(instance: &Instance) -> i64 {
    let conn = rusqlite::Connection::open(&instance.db).expect("the database");
    conn.query_row("SELECT count(*) FROM accounts", [], |row| row.get(0)).expect("a count")
}

#[tokio::test]
async fn the_account_page_deletes_or_removes_only_with_a_device_s_approval() {
    let instance = start_with(Config { trust_proxy: true, web_approval: true, ..Config::default() }).await;
    let mut studio = Claktory::new("198.51.100.30");
    let account = instance.sign_in(&mut studio, EMAIL, "Mac mini").await.account_id;
    let mut server = Claktory::new("203.0.113.9");
    instance.sign_in(&mut server, EMAIL, "Build box").await;
    let phone = Device::new("192.0.2.80");
    instance.sign_in_device(&phone, EMAIL, "Matt's iPhone").await;

    // Whoever has the mailbox signs in to the page, and a device of their
    // own by email too.
    instance.advance(60);
    let cookie = web_sign_in(&instance, EMAIL, "192.0.2.50").await;
    let csrf = field(&get(&instance, "/account", &cookie).await.text(), "csrf");
    let theirs = Device::new("203.0.113.66");
    instance.sign_in_device(&theirs, EMAIL, "Not Matt's").await;

    let remove = format!("csrf={csrf}&claktory={}&confirm=yes", server.id);
    let id = asked_id(&post_form(&instance, "/account/remove", &cookie, &remove).await);
    instance.advance(60);
    assert!(instance.share(&server, None).await.is_ok(), "not removed yet");
    let page = get(&instance, &format!("/account/approval?id={id}"), &cookie).await;
    assert!(page.text().contains("approve it in Claktory on your iPhone, iPad or Mac"), "{}", page.text());
    assert_eq!(page.headers.get("refresh").and_then(|value| value.to_str().ok()), Some("5"));

    // The card, on the account's devices only. A Claktory rings for it
    // only in `web_waiting`, never in `waiting`, so a Claktory whose apps
    // know only computers joining never rings for it.
    let cards = shown(&instance, &phone).await;
    let [card] = cards.as_slice() else { panic!("{cards:?}") };
    assert_eq!((card.id.as_str(), card.kind.as_str(), card.action), (id.as_str(), KIND_WEB, Some(WebAction::RemoveClaktory)));
    assert_eq!((card.says.name.as_str(), card.seen.ip.as_str()), ("Build box", "192.0.2.50"));
    let bell: ClaktoryAuthorizations = instance.signed(&studio, "GET", "/v1/claktories/authorizations", &json!({}), None).await.json();
    assert!(bell.waiting.is_empty(), "{:?}", bell.waiting);
    let ringing = [WebWaiting { id: id.clone(), action: "remove_claktory".into() }];
    assert_eq!(bell.web_waiting, ringing);
    let check_in = CheckIn { version: "v0.2.0".into(), platform: "macos-aarch64".into(), ..Default::default() };
    let checked: CheckedIn = instance.signed(&studio, "POST", "/v1/check-in", &check_in, None).await.json();
    assert_eq!((checked.authorizations_waiting.len(), checked.web_waiting.as_slice()), (0, ringing.as_slice()));

    // A device no Claktory of the account allows can't approve it, nor can
    // the card be polled as a computer's.
    let refused = decide(&instance, &theirs, &id, json!({"approve": true, "fingerprint": card.fingerprint})).await;
    assert_eq!((refused.status, refused.error()), (403, "not_allowed_to_approve".to_owned()));
    let (polled, _) = crate::authorize::poll(&instance, &server, &id).await;
    assert_eq!(polled.status, 410);
    instance.advance(60);
    assert!(instance.share(&server, None).await.is_ok(), "still not removed");

    // The person's phone, allowed on the studio, approves: it's removed.
    let allowed = word(&instance, &studio, &account, &phone, &id, None);
    let approved = decide(&instance, &phone, &id, json!({"approve": true, "fingerprint": card.fingerprint, "allowed": allowed})).await;
    assert_eq!(approved.status, 200, "{}", approved.text());
    let bell: ClaktoryAuthorizations = instance.signed(&studio, "GET", "/v1/claktories/authorizations", &json!({}), None).await.json();
    assert!(bell.web_waiting.is_empty(), "an answered request stops ringing: {:?}", bell.web_waiting);
    instance.advance(60);
    let gone = instance.share(&server, None).await.expect_err("removed");
    assert_eq!((gone.status, gone.error().as_str()), (403, "revoked"));
    assert!(get(&instance, &format!("/account/approval?id={id}"), &cookie).await.text().contains("and it's done"));

    // Deleting the account: declined, nothing happens; approved, it's gone.
    let delete = format!("csrf={csrf}&confirm=yes");
    let id = asked_id(&post_form(&instance, "/account/delete", &cookie, &delete).await);
    assert_eq!(accounts(&instance), 1);
    let card = shown(&instance, &phone).await.into_iter().find(|card| card.id == id).expect("the card");
    assert_eq!(card.action, Some(WebAction::DeleteAccount));
    let declined = decide(&instance, &phone, &id, json!({"approve": false, "fingerprint": card.fingerprint})).await;
    assert_eq!(declined.status, 200, "{}", declined.text());
    assert!(get(&instance, &format!("/account/approval?id={id}"), &cookie).await.text().contains("declined on your device"));
    assert_eq!(accounts(&instance), 1);

    let id = asked_id(&post_form(&instance, "/account/delete", &cookie, &delete).await);
    let card = shown(&instance, &phone).await.into_iter().find(|card| card.id == id).expect("the card");
    let allowed = word(&instance, &studio, &account, &phone, &id, None);
    let approved = decide(&instance, &phone, &id, json!({"approve": true, "fingerprint": card.fingerprint, "allowed": allowed})).await;
    assert_eq!(approved.status, 200, "{}", approved.text());
    assert_eq!(accounts(&instance), 0);
}

#[tokio::test]
async fn removing_a_device_waits_for_another_s_approval() {
    let instance = start_with(Config { trust_proxy: true, web_approval: true, ..Config::default() }).await;
    let mut studio = Claktory::new("198.51.100.30");
    let account = instance.sign_in(&mut studio, EMAIL, "Mac mini").await.account_id;
    let phone = Device::new("192.0.2.80");
    instance.sign_in_device(&phone, EMAIL, "Matt's iPhone").await;
    let ipad = Device::new("192.0.2.81");
    instance.sign_in_device(&ipad, EMAIL, "Matt's iPad").await;
    instance.advance(60);
    let cookie = web_sign_in(&instance, EMAIL, "192.0.2.50").await;
    let csrf = field(&get(&instance, "/account", &cookie).await.text(), "csrf");

    let remove = format!("csrf={csrf}&device={}&confirm=yes", phone.account_key());
    let id = asked_id(&post_form(&instance, "/account/remove-device", &cookie, &remove).await);
    instance.advance(1);
    let me = instance.device_signed(&phone, "GET", "/v1/devices/me", None, None).await;
    assert_eq!(me.status, 200, "still signed in: {}", me.text());

    let card = shown(&instance, &ipad).await.into_iter().find(|card| card.id == id).expect("the card");
    assert_eq!((card.action, card.says.name.as_str()), (Some(WebAction::RemoveDevice), "Matt's iPhone"));
    let allowed = word(&instance, &studio, &account, &ipad, &id, None);
    let approved = decide(&instance, &ipad, &id, json!({"approve": true, "fingerprint": card.fingerprint, "allowed": allowed})).await;
    assert_eq!(approved.status, 200, "{}", approved.text());
    instance.advance(1);
    let me = instance.device_signed(&phone, "GET", "/v1/devices/me", None, None).await;
    assert_ne!(me.status, 200, "removed");
}

/// With no device that may approve (no device signed in by email, or no
/// Claktory), the page does it at once, as it always did.
#[tokio::test]
async fn with_no_device_to_approve_the_page_does_it_at_once() {
    let instance = start_with(Config { trust_proxy: true, web_approval: true, ..Config::default() }).await;
    let mut studio = Claktory::new("198.51.100.30");
    instance.sign_in(&mut studio, EMAIL, "Mac mini").await;
    instance.advance(60);
    let cookie = web_sign_in(&instance, EMAIL, "192.0.2.50").await;
    let csrf = field(&get(&instance, "/account", &cookie).await.text(), "csrf");
    let done = post_form(&instance, "/account/delete", &cookie, &format!("csrf={csrf}&confirm=yes")).await;
    assert!(done.text().contains("Your account was deleted."), "{}", done.text());
    assert_eq!(accounts(&instance), 0);
}
