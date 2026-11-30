//! This computer's own programs acting as the person, the Windows app's
//! token and the test person, ask with the owner's grants. On a Claktory in
//! an organization only what the organization grants this Claktory's owner
//! gets through, and each is still held to its own rules first: what the
//! Windows app may send (`local_may`) and what the test person may
//! (`test_person_may`). On a personal Claktory nothing changes.

use factory_protocol::PROTOCOL_VERSION;
use factory_protocol::v1::{self, ErrorCode, client_message::Body as Request, server_message::Body};
use factoryd::config::Config;

use crate::common::{Client, create_project, start, temp_dir};

const APP_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const PERSON_TOKEN: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
const NOT_ON_WINDOWS: &str = "Claktory on Windows can't do this. Do it on your phone, tablet or Mac.";

/// A Claktory with organizations on or off, the Windows app's token and
/// the test person's held; its address, the Claktory and its folder.
async fn claktory(organizations: bool) -> (std::net::SocketAddr, std::sync::Arc<factoryd::Factory>, std::path::PathBuf) {
    let dir = temp_dir();
    let mut config = Config::default();
    config.org.enabled = organizations;
    std::fs::create_dir_all(dir.join("home")).expect("home");
    std::fs::write(dir.join("home/config.json"), config.to_json(&dir.join("home")).expect("json")).expect("config");
    let (addr, factory) = start(&dir).await;
    factoryd::browser_host::persons_data_deleted_for_test(factory.home().root());
    factory.set_app_token_for_test(APP_TOKEN);
    factoryd::authority::set_test_person_token_for_test(factory.home().root(), PERSON_TOKEN);
    factoryd::sandbox::set_user_home_for_test(&factory, &dir.join("user"));
    (addr, factory, dir)
}

/// Connects on the loopback port with `token`, welcomed.
async fn connect(addr: std::net::SocketAddr, token: &str) -> Client {
    let mut client = Client::open(addr).await;
    let hello =
        v1::Hello { protocol_version: PROTOCOL_VERSION, client_version: "grants test".into(), token: token.into(), ..Default::default() };
    client.send(v1::ClientMessage { id: 1, body: Some(Request::Hello(hello)) }).await;
    let answer = client.receive().await.body.expect("an answer");
    assert!(matches!(answer, Body::Welcome(_)), "welcomed: {answer:?}");
    let Some(Body::Workspace(_)) = client.receive().await.body else { panic!("expected the workspace") };
    client
}

/// The refusal's code, or None when it went through.
async fn refusal(client: &mut Client, body: Request) -> Option<ErrorCode> {
    match client.request(body).await.body {
        Body::Error(error) => Some(error.code()),
        _ => None,
    }
}

fn rename_person() -> Request {
    Request::UpdateSettings(v1::UpdateSettings { user_name: Some("Ana".into()), ..Default::default() })
}

fn rename_claktory() -> Request {
    Request::UpdateSettings(v1::UpdateSettings { name: Some("Studio".into()), ..Default::default() })
}

fn check_protected_places() -> Request {
    Request::CheckProtectedPlaces(v1::CheckProtectedPlaces::default())
}

fn list_device_activity() -> Request {
    Request::ListDeviceActivity(v1::ListDeviceActivity::default())
}

#[tokio::test]
async fn on_a_claktory_in_an_organization_the_windows_app_and_the_test_person_get_only_the_owners_grants() {
    use claktory_link::document::Scope;
    use claktory_link::{Key, Place, Principal};

    let (addr, factory, dir) = claktory(true).await;
    // Connected before it joins: with no grant, a Hello afterwards gets no
    // Workspace.
    let mut app = connect(addr, APP_TOKEN).await;
    let mut person = connect(addr, PERSON_TOKEN).await;
    let org = factoryd::feed::found_for_tests(&factory).expect("founded");
    let here = Key(*factoryd::remote::secret_key(factory.home()).expect("key").public().as_bytes());

    // No grant yet: neither gets anything through, not even what its own
    // rules allow.
    for client in [&mut app, &mut person] {
        assert_eq!(refusal(client, rename_person()).await, Some(ErrorCode::NoGrant));
        assert_eq!(refusal(client, create_project("Work", &dir.join("work"))).await, Some(ErrorCode::NoGrant));
    }

    let place = format!("claktory:{}", here.hex());
    let cto = Principal::org_person("cto@urcompany.com", org).unwrap().to_string();
    let grants = serde_json::json!({"grants": [
        {"who": cto, "bundle": "admin", "place": place},
        {"who": Principal::owner_of(here).to_string(), "bundle": "owner", "place": place}
    ]});
    factoryd::feed::publish(&factory, "grants", Scope::Place(Place::Claktory(here)), grants).expect("granted");

    for client in [&mut app, &mut person] {
        // What an owner holds goes through.
        assert_eq!(refusal(client, rename_person()).await, None);
        // The machine and the Claktory's name are the organization's.
        assert_eq!(refusal(client, rename_claktory()).await, Some(ErrorCode::NoGrant));
        assert_eq!(refusal(client, check_protected_places()).await, Some(ErrorCode::NoGrant));
        // Updates are the organization's too.
        assert_eq!(refusal(client, Request::InstallUpdate(v1::InstallUpdate::default())).await, Some(ErrorCode::NoGrant));
    }
    std::fs::create_dir_all(dir.join("work")).expect("a folder");
    app.ok(create_project("Work", &dir.join("work"))).await;

    // Each is still held to its own rules within the owner's grants:
    // reading Device activity is an owner's, never the Windows app's nor
    // the test person's.
    let answer = app.request(list_device_activity()).await;
    assert!(
        matches!(&answer.body, Body::Error(error) if error.code() == ErrorCode::PersonOnly && error.message == NOT_ON_WINDOWS),
        "{:?}",
        answer.body
    );
    assert_eq!(refusal(&mut person, list_device_activity()).await, Some(ErrorCode::PersonOnly));
    // Spending the person's plans is an owner's, never the test person's.
    let plans = Request::SetUsageAutoContinue(v1::SetUsageAutoContinue::default());
    assert_eq!(refusal(&mut person, plans).await, Some(ErrorCode::PersonOnly));
    // What the Windows app may send by its own rules, signing this
    // Claktory in, isn't anyone's here: the organization's Claktory belongs
    // to no one's account.
    let sign_in = Request::AccountSignIn(v1::AccountSignIn { email: "ana@example.com".into() });
    assert_eq!(refusal(&mut app, sign_in).await, Some(ErrorCode::NoGrant));
}

#[tokio::test]
async fn on_a_personal_claktory_the_windows_app_and_the_test_person_are_held_only_to_their_own_rules() {
    let (addr, _factory, dir) = claktory(false).await;
    let mut app = connect(addr, APP_TOKEN).await;
    let mut person = connect(addr, PERSON_TOKEN).await;

    std::fs::create_dir_all(dir.join("work")).expect("a folder");
    app.ok(create_project("Work", &dir.join("work"))).await;
    for client in [&mut app, &mut person] {
        assert_eq!(refusal(client, rename_person()).await, None);
        assert_eq!(refusal(client, rename_claktory()).await, None);
        assert_eq!(refusal(client, check_protected_places()).await, None);
        assert_eq!(refusal(client, list_device_activity()).await, Some(ErrorCode::PersonOnly));
    }
}
