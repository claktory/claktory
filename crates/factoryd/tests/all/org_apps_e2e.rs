//! The org app and the member app themselves (apps/org, apps/member), run
//! by the real apps host on an organization of two Claktories: an admin
//! changes the people from the org app's view and the member Claktory gets
//! it; an agent removes someone by the app's tool only with the grant for
//! it, and restores no one, which is a person's; and a member Claktory's
//! owner sees the member app's view.
//!
//! Runs when `CLAKTORY_APPS_HOST_BIN` names the claktory-apps binary and
//! both apps are built (`cargo build --release --target wasm32-wasip2` in
//! apps/org and apps/member); skipped otherwise.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use claktory_link::document::Scope;
use claktory_link::{Key, Place, Principal};
use ed25519_dalek::SigningKey;
use factory_protocol::v1::{self, client_message::Body as Request, server_message::Body};
use factoryd::Factory;
use factoryd::apps::AppsLink;
use factoryd::feed;
use serde_json::{Value, json};

use crate::apps::clapp;
use crate::common::{Client, temp_dir};
use crate::members::{claktory, person};

const CATALOG: &str = "https://claktory.com/a2ui/catalog/v1";

/// The real apps host, and the built app `name` (its manifest and wasm).
pub(crate) fn built(name: &str) -> Option<(PathBuf, String, Vec<u8>)> {
    let host = PathBuf::from(std::env::var_os("CLAKTORY_APPS_HOST_BIN")?);
    let app = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps").join(name);
    let manifest = std::fs::read_to_string(app.join("manifest.toml")).ok()?;
    let wasm = std::fs::read(app.join(format!("target/wasm32-wasip2/release/claktory_{name}.wasm"))).ok()?;
    Some((host, manifest, wasm))
}

/// Ships the app as one of Claktory's own, signed with a key the test
/// counts as Claktory's, and runs apps with the real host.
pub(crate) fn ship(factory: &Arc<Factory>, host: PathBuf, manifest: &str, wasm: &[u8], name: &str) {
    let key = SigningKey::from_bytes(&[21; 32]);
    factoryd::apps::trust_key_for_tests(&STANDARD.encode(key.verifying_key().as_bytes()));
    let folder = temp_dir().join("shipped");
    std::fs::create_dir_all(&folder).expect("folder");
    std::fs::write(folder.join(format!("{name}.clapp")), clapp(manifest, wasm, &key)).expect("shipped");
    factoryd::apps::bundled::set_folder_for_test(factory, folder);
    factory.set_apps_host(Arc::new(move || {
        let mut child = tokio::process::Command::new(&host)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let (stdin, stdout) = (child.stdin.take().expect("stdin"), child.stdout.take().expect("stdout"));
        Ok(AppsLink { reader: Box::new(stdout), writer: Box::new(stdin), child: Some(child) })
    }));
}

async fn running(client: &mut Client, app: &str) {
    client
        .wait_for(|body| match body {
            Body::Workspace(workspace) => {
                workspace.apps.iter().find(|found| found.id == app && found.state() == v1::AppState::Running).map(|_| ())
            }
            _ => None,
        })
        .await;
}

/// Where `factory`'s tunnel says it's reached.
async fn reached(factory: &Arc<Factory>) -> Vec<String> {
    for _ in 0..300 {
        let (_, addresses) = factoryd::link::reached_for_tests(factory);
        if !addresses.is_empty() {
            return addresses;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the tunnel never said where it is");
}

fn version_of(factory: &Factory, topic: &str) -> u64 {
    feed::held_for_tests(factory).into_iter().find(|(held, _, _)| held == topic).map_or(0, |(_, _, version)| version)
}

/// Waits until `factory` holds `topic` at `version` or later.
async fn holds(factory: &Factory, topic: &str, version: u64) {
    for _ in 0..200 {
        if version_of(factory, topic) >= version {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never got {topic} {version}: {:?}", feed::held_for_tests(factory));
}

fn removed(factory: &Factory) -> Vec<String> {
    let people = feed::document_for_tests(factory, "people", &Scope::Everyone).unwrap_or_default();
    people["removed"].as_array().into_iter().flatten().filter_map(|gone| gone["email"].as_str().map(str::to_owned)).collect()
}

/// The surface `open` shows once the app has drawn it.
async fn drawn(open: impl Fn() -> Body) -> v1::AppSurface {
    for _ in 0..200 {
        match open() {
            Body::AppSurface(surface) if surface.state() == v1::AppSurfaceState::Open => return surface,
            Body::AppSurface(_) => {}
            other => panic!("not a surface: {other:?}"),
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the app never drew it");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_admin_and_an_agent_change_the_people_through_the_org_app_and_a_member_gets_it() {
    let (Some((host, org_manifest, org_wasm)), Some((_, member_manifest, member_wasm))) = (built("org"), built("member")) else {
        eprintln!("skipped: set CLAKTORY_APPS_HOST_BIN and build apps/org and apps/member for wasm32-wasip2 to run it");
        return;
    };
    let mut org = claktory().await;
    let mut member = claktory().await;
    let key: Key = feed::found_for_tests(&org.factory).expect("founded");
    let org_addresses = reached(&org.factory).await;
    feed::join_for_tests(&member.factory, key, org.here, org_addresses.clone()).expect("joined");
    let directory = json!({"name": "Acme", "places": [
        {"id": org.here.hex(), "name": "Acme", "role": "org", "addresses": org_addresses, "archived": false},
        {"id": member.here.hex(), "name": "Sales", "role": "member", "addresses": reached(&member.factory).await, "archived": false},
    ]});
    feed::publish(&org.factory, "directory", Scope::Everyone, directory).expect("directory");
    let people = json!({"people": [
        {"email": "cto@urcompany.com", "sub": "g-cto", "name": "Cleo", "devices": []},
        {"email": "bea@urcompany.com", "sub": "g-bea", "name": "Bea", "devices": []},
        {"email": "dan@urcompany.com", "sub": "g-dan", "name": "Dan", "devices": []}], "revoked_devices": []});
    feed::publish(&org.factory, "people", Scope::Everyone, people).expect("people");

    // The org Claktory: Cleo its admin, its owner the one who gives its org app
    // to agents, and Rivet given more as the test goes.
    let org_place = format!("claktory:{}", org.here.hex());
    let rivet = Principal::Agent { id: "rivet".into(), claktory: org.here }.to_string();
    let grant = |more: &[Value]| {
        let owner = Principal::owner_of(org.here).to_string();
        let mut grants = vec![
            json!({"who": person("cto@urcompany.com", key), "bundle": "admin"}),
            json!({"who": owner, "bundle": "owner"}),
            json!({"who": owner, "permission": "org.deploy.write"}),
        ];
        grants.extend(more.iter().cloned());
        for record in &mut grants {
            record["place"] = json!(org_place);
        }
        feed::publish(&org.factory, "grants", Scope::Place(Place::Claktory(org.here)), json!({"grants": grants})).expect("grants");
    };
    grant(&[]);
    let member_place = format!("claktory:{}", member.here.hex());
    let owner = json!({"grants": [{"who": Principal::owner_of(member.here).to_string(), "bundle": "owner", "place": member_place}]});
    let owned = feed::publish(&org.factory, "grants", Scope::Place(Place::Claktory(member.here)), owner).expect("grants");
    holds(&member.factory, "grants", owned).await;

    ship(&org.factory, host.clone(), &org_manifest, &org_wasm, "org");
    running(&mut org.client, "org").await;
    ship(&member.factory, host, &member_manifest, &member_wasm, "member");
    running(&mut member.client, "member").await;

    // Cleo, on her phone, removes Bea from the org app's People.
    let cleo = org.factory.app_viewer_of_for_test("cleo-phone", Principal::org_person("cto@urcompany.com", key).expect("a person"));
    let open = v1::OpenAppView { app_id: "org".into(), view: "main".into(), params: "{}".into(), catalogs: vec![CATALOG.into()] };
    let shown = drawn(|| cleo.open(&org.factory, &open)).await;
    let snapshot: Value = serde_json::from_str(&shown.snapshot).expect("JSON");
    let names: Vec<&str> = snapshot["createSurface"]["dataModel"]["org"]["people"]
        .as_array()
        .expect("people")
        .iter()
        .filter_map(|row| row["name"].as_str())
        .collect();
    assert_eq!(names, ["Cleo", "Bea", "Dan"], "{snapshot}");
    let before = version_of(&org.factory, "people");
    let action = json!({"version": "1.0", "action": {"name": "remove_person", "surfaceId": shown.surface_id, "sourceComponentId": "p_menu",
        "timestamp": "2026-11-29T18:00:00Z", "context": {"email": "bea@urcompany.com"}}});
    let acted = cleo.act(&org.factory, &v1::AppViewAction { surface_id: shown.surface_id.clone(), message: action.to_string() });
    assert!(matches!(acted, Body::Ack(_)), "{acted:?}");
    holds(&org.factory, "people", before + 1).await;
    assert_eq!(removed(&org.factory), ["bea@urcompany.com"]);
    holds(&member.factory, "people", version_of(&org.factory, "people")).await;
    assert_eq!(removed(&member.factory), ["bea@urcompany.com"], "the member Claktory got it");

    // Rivet, given the app's write scope but not people's: refused, and
    // nothing published.
    let scopes = v1::GrantApp { app_id: "org".into(), agent_id: "rivet".into(), scopes: vec!["write".into()] };
    org.client.ok(Request::GrantApp(scopes)).await;
    let remove_dan = json!({"remove": "dan@urcompany.com"});
    let unchanged = version_of(&org.factory, "people");
    let refused = org.factory.call_app_tool_for_test("org", "org_people", remove_dan.clone(), "rivet").await;
    assert!(refused.as_ref().is_err_and(|why| why.contains("org.people.read") || why.contains("org.people.write")), "{refused:?}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(version_of(&org.factory, "people"), unchanged, "a refusal publishes nothing");
    assert_eq!(removed(&org.factory), ["bea@urcompany.com"]);

    // Given people's read and write, it removes Dan, and the member gets it.
    grant(&[json!({"who": rivet, "permission": "org.people.read"}), json!({"who": rivet, "permission": "org.people.write"})]);
    let said = org.factory.call_app_tool_for_test("org", "org_people", remove_dan, "rivet").await;
    assert!(said.is_ok(), "{said:?}");
    holds(&org.factory, "people", unchanged + 1).await;
    assert_eq!(removed(&org.factory), ["bea@urcompany.com", "dan@urcompany.com"]);
    holds(&member.factory, "people", version_of(&org.factory, "people")).await;
    assert_eq!(removed(&member.factory), ["bea@urcompany.com", "dan@urcompany.com"], "the member Claktory got it");

    // Restoring someone is a person's alone: Rivet, holding people's write,
    // is refused, and Cleo restores Bea from the view.
    let unchanged = version_of(&org.factory, "people");
    let refused = org.factory.call_app_tool_for_test("org", "org_people", json!({"restore": "bea@urcompany.com"}), "rivet").await;
    assert!(refused.as_ref().is_err_and(|why| why.contains("Only a person restores")), "{refused:?}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(version_of(&org.factory, "people"), unchanged, "a refusal publishes nothing");
    let action = json!({"version": "1.0", "action": {"name": "restore_person", "surfaceId": shown.surface_id, "sourceComponentId": "restore",
        "timestamp": "2026-11-29T18:05:00Z", "context": {"email": "bea@urcompany.com"}}});
    let acted = cleo.act(&org.factory, &v1::AppViewAction { surface_id: shown.surface_id.clone(), message: action.to_string() });
    assert!(matches!(acted, Body::Ack(_)), "{acted:?}");
    holds(&org.factory, "people", unchanged + 1).await;
    assert_eq!(removed(&org.factory), ["dan@urcompany.com"]);
    holds(&member.factory, "people", version_of(&org.factory, "people")).await;
    assert_eq!(removed(&member.factory), ["dan@urcompany.com"], "the member Claktory got it");

    // The member Claktory's owner sees what Acme set there.
    let mine = member.factory.app_viewer_for_test("");
    let open = v1::OpenAppView { app_id: "member".into(), view: "main".into(), params: "{}".into(), catalogs: vec![CATALOG.into()] };
    let shown = drawn(|| mine.open(&member.factory, &open)).await;
    assert!(shown.snapshot.contains("is part of Acme"), "{}", shown.snapshot);
}
