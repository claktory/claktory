//! Grants on a personal Claktory: with organizations on, every request its
//! person sends is checked against its grants, and its owner's `all` lets
//! each through as before. On a Claktory in an organization, only the
//! organization's grants count.

use factory_protocol::v1::{self, client_message, server_message::Body};
use factoryd::config::Config;

use crate::common::{Client, create_agent, create_project, start, temp_dir};

fn refused_for_no_grant(body: &Body) -> bool {
    matches!(body, Body::Error(error) if error.code == v1::ErrorCode::NoGrant as i32)
}

#[tokio::test]
async fn with_organizations_on_a_personal_claktorys_person_is_refused_nothing() {
    let dir = temp_dir();
    let mut config = Config::default();
    config.org.enabled = true;
    std::fs::create_dir_all(dir.join("home")).expect("home");
    std::fs::write(dir.join("home/config.json"), config.to_json(&dir.join("home")).expect("json")).expect("config");
    let (addr, _factory) = start(&dir).await;
    let (mut client, _, _) = Client::connect(addr).await;

    client.ok(create_project("Site", &dir.join("site"))).await;
    client.ok(create_agent("site", "Mike", "")).await;
    let requests = [
        client_message::Body::UpdateSettings(v1::UpdateSettings { user_name: Some("Ana".into()), ..Default::default() }),
        client_message::Body::ListDeviceActivity(v1::ListDeviceActivity::default()),
        client_message::Body::CheckForUpdates(v1::CheckForUpdates::default()),
    ];
    for request in requests {
        let reply = client.request(request.clone()).await;
        assert!(!refused_for_no_grant(&reply.body), "{request:?} was refused: {:?}", reply.body);
    }
}

#[tokio::test]
async fn signing_in_mid_connection_keeps_the_person_the_owner() {
    let dir = temp_dir();
    let instance = crate::claktory_account::Instance::start(&dir).await;
    std::fs::create_dir_all(dir.join("home")).expect("home");
    let config = format!(r#"{{"account": {{"enabled": true, "service": "{}"}}, "org": {{"enabled": true}}}}"#, instance.url);
    std::fs::write(dir.join("home/config.json"), config).expect("config");
    let (addr, _factory) = start(&dir).await;
    let (mut client, _, _) = Client::connect(addr).await;
    client.ok(create_project("Site", &dir.join("site"))).await;

    let workspace = crate::claktory_account::sign_in(&mut client, &instance, "ana@example.com").await;
    let person = workspace.person.expect("the person");
    assert!(person.identity_id.starts_with("acct:"), "the owner is now the account: {}", person.identity_id);
    client.ok(create_agent("site", "Mike", "")).await;
    let events = client.ok(client_message::Body::AccountSignOut(v1::AccountSignOut::default())).await;
    let account = crate::common::last_workspace(&events).and_then(|workspace| workspace.account.clone()).expect("the account");
    assert_eq!(account.state(), v1::ClaktoryAccountState::SignedOut, "signed out again");
    client.ok(create_agent("site", "Kai", "")).await;
}

#[tokio::test]
async fn on_a_claktory_in_an_organization_only_the_organizations_grants_count() {
    use claktory_link::document::Scope;
    use claktory_link::{Key, Place, Principal};

    let dir = temp_dir();
    let mut config = Config::default();
    config.org.enabled = true;
    std::fs::create_dir_all(dir.join("home")).expect("home");
    std::fs::write(dir.join("home/config.json"), config.to_json(&dir.join("home")).expect("json")).expect("config");
    let (addr, factory) = start(&dir).await;
    let (mut client, _, _) = Client::connect(addr).await;
    let org = factoryd::feed::found_for_tests(&factory).expect("founded");
    let here = Key(*factoryd::remote::secret_key(factory.home()).expect("key").public().as_bytes());
    let rename = || client_message::Body::UpdateSettings(v1::UpdateSettings { user_name: Some("Ana".into()), ..Default::default() });

    let reply = client.request(rename()).await;
    assert!(refused_for_no_grant(&reply.body), "no personal owner's all here: {:?}", reply.body);

    let place = format!("claktory:{}", here.hex());
    let cto = Principal::org_person("cto@urcompany.com", org).unwrap().to_string();
    let grants = serde_json::json!({"grants": [
        {"who": cto, "bundle": "admin", "place": place},
        {"who": Principal::owner_of(here).to_string(), "bundle": "owner", "place": place}
    ]});
    factoryd::feed::publish(&factory, "grants", Scope::Place(Place::Claktory(here)), grants).expect("granted");
    let reply = client.request(rename()).await;
    assert!(!refused_for_no_grant(&reply.body), "the organization's grant: {:?}", reply.body);
    let reply = client.request(client_message::Body::InstallUpdate(v1::InstallUpdate::default())).await;
    assert!(refused_for_no_grant(&reply.body), "an owner doesn't install updates: {:?}", reply.body);

    // Organizations turned off in the settings: the organization's rules
    // still hold.
    std::fs::write(dir.join("home/config.json"), Config::default().to_json(&dir.join("home")).expect("json")).expect("organizations off");
    for _ in 0..200 {
        if !factoryd::feed::enabled_for_tests(&factory) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(!factoryd::feed::enabled_for_tests(&factory), "the setting was read again");
    let reply = client.request(client_message::Body::InstallUpdate(v1::InstallUpdate::default())).await;
    assert!(refused_for_no_grant(&reply.body), "still not granted: {:?}", reply.body);

    // Which organization it's in can't be read: nothing is let through.
    factoryd::feed::forget_pinned_for_tests(&factory);
    let db = rusqlite::Connection::open(dir.join("home/factory.db")).expect("db");
    db.execute("UPDATE org_membership SET role = 'unknown'", []).expect("spoiled");
    let reply = client.request(rename()).await;
    assert!(refused_for_no_grant(&reply.body), "unreadable: {:?}", reply.body);
    db.execute("UPDATE org_membership SET role = 'org'", []).expect("mended");
    let reply = client.request(rename()).await;
    assert!(!refused_for_no_grant(&reply.body), "read again once it can be: {:?}", reply.body);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_database_written_by_another_connection_meanwhile_refuses_the_owner_nothing() {
    let dir = temp_dir();
    let mut config = Config::default();
    config.org.enabled = true;
    std::fs::create_dir_all(dir.join("home")).expect("home");
    std::fs::write(dir.join("home/config.json"), config.to_json(&dir.join("home")).expect("json")).expect("config");
    let (addr, factory) = start(&dir).await;
    let (mut client, _, _) = Client::connect(addr).await;
    let rename = || client_message::Body::UpdateSettings(v1::UpdateSettings { user_name: Some("Ana".into()), ..Default::default() });

    // Another connection holds the database's write lock for a second
    // while which organization this Claktory belongs to is read again.
    factoryd::feed::forget_pinned_for_tests(&factory);
    let (held, holding) = std::sync::mpsc::channel();
    let path = dir.join("home/factory.db");
    let holder = std::thread::spawn(move || {
        let db = rusqlite::Connection::open(path).expect("db");
        db.busy_timeout(std::time::Duration::from_secs(5)).expect("patience");
        db.execute_batch("BEGIN IMMEDIATE; UPDATE org_membership SET role = role;").expect("held");
        held.send(()).expect("told");
        std::thread::sleep(std::time::Duration::from_secs(1));
        db.execute_batch("COMMIT").expect("let go");
    });
    holding.recv().expect("held");
    let reply = client.request(rename()).await;
    assert!(!refused_for_no_grant(&reply.body), "not refused: {:?}", reply.body);
    holder.join().expect("the holder");
}
