//! A Claktory's first start in an organization from its bootstrap file
//! (interface 05): the org Claktory makes its key, signs its first
//! documents and claims its door, the claim erased once taken; a member
//! pulls first with its deploy token, taken once; a file that isn't one
//! stops the Claktory until it is, and leaves organizations off until
//! one turns them on.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use claktory_link::deploy::Deploys;
use claktory_link::document::Scope;
use claktory_link::{Key, Place, Principal};
use factory_protocol::v1::{self, client_message::Body as ClientRequest};
use factoryd::Factory;
use factoryd::config::Config;
use factoryd::org::bootstrap;
use factoryd::org::door::DoorState;
use factoryd::{feed, link};
use serde_json::{Value, json};

use crate::common::{Client, View, apply_request, start, temp_dir};
use crate::org_door::{signed_by, stand_in};

const CLAIM: &str = "Y2xhaW0tb25jZQ";

/// A Claktory with organizations on and its tunnel answering, and a
/// folder beside its home for its bootstrap file.
async fn claktory() -> (Arc<Factory>, Key, PathBuf) {
    let (factory, key, dir, _) = claktory_with(true).await;
    (factory, key, dir)
}

async fn claktory_with(organizations: bool) -> (Arc<Factory>, Key, PathBuf, SocketAddr) {
    let dir = temp_dir();
    let mut config = Config::default();
    config.org.enabled = organizations;
    std::fs::create_dir_all(dir.join("home")).expect("home");
    std::fs::write(dir.join("home/config.json"), config.to_json(&dir.join("home")).expect("json")).expect("config");
    let (addr, factory) = start(&dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    // A host's computer contains agents' commands, so joining does.
    factoryd::sandbox::available_for_test(&factory);
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let relays = v1::SetRemoteAccess { relays: vec!["http://127.0.0.1:9/".into()], set_relays: true, ..Default::default() };
    apply_request(&mut client, &mut view, ClientRequest::SetRemoteAccess(relays)).await;
    let key = factoryd::remote::secret_key(factory.home()).expect("key");
    (factory, Key(*key.public().as_bytes()), dir, addr)
}

/// `factoryd status --json`, as an installer asks it.
async fn status(dir: &Path, addr: SocketAddr) -> Value {
    let flags = factoryd::cli::Flags::parse(&["status".to_owned(), "--json".to_owned()]).expect("a command");
    let instance = factoryd::home::Instance { home: crate::common::home(dir), addr };
    let answer = factoryd::cli::run(&instance, &flags, String::new).await;
    assert_eq!(answer.json["ok"], true, "{answer:?}");
    answer.json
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

/// `file` written as a deployer writes it: this user's alone.
fn write(dir: &Path, file: &Value) -> PathBuf {
    let path = dir.join("bootstrap.json");
    std::fs::write(&path, serde_json::to_vec_pretty(file).unwrap()).expect("written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("0600");
    }
    path
}

fn admin(org: Key) -> Principal {
    Principal::org_person("cto@urcompany.com", org).expect("a person")
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).expect("the file")).expect("json")
}

fn org_file(door: &str, hosts: &[String]) -> Value {
    json!({"v": 1, "role": "org", "name": "Urcompany",
        "door": {"v": 1, "link": "https://urcompany.example/join", "relays": ["http://127.0.0.1:9/"],
            "lookup": "https://lookup.example/pkarr", "door": door, "claim": CLAIM},
        "admins": ["CTO@urcompany.com"], "admission": {"emails": [], "domains": ["urcompany.com"]},
        "google": {"client_ids": ["client.apps.googleusercontent.com"]},
        "devices": {"per_person": 3, "approval": "after_first"}, "hosts": hosts})
}

fn body(factory: &Factory, topic: &str, scope: &str) -> Value {
    feed::bodies_for_tests(factory)
        .into_iter()
        .find(|(held, at, _)| held == topic && at == scope)
        .map(|(_, _, body)| body)
        .unwrap_or_else(|| panic!("no {topic} for {scope}"))
}

/// Waits until the org Claktory's `door-state` says `word`.
async fn says(factory: &Factory, word: &str) {
    let path = factory.home().root().join("door-state");
    for _ in 0..250 {
        if std::fs::read_to_string(&path).is_ok_and(|said| said == word) {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            }
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("door-state never said {word}: {:?}", std::fs::read_to_string(&path));
}

async fn door_state(factory: &Factory, wanted: impl Fn(&DoorState) -> bool) -> DoorState {
    for _ in 0..250 {
        let state = factoryd::org::door::state_for_tests(factory);
        if wanted(&state) {
            return state;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the door never got there: {:?}", factoryd::org::door::state_for_tests(factory));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_org_claktory_starts_from_its_bootstrap_file_and_its_claim_goes_once_then_is_erased() {
    let door = stand_in(Vec::new()).await;
    let (factory, here, dir) = claktory().await;
    let host = "ab".repeat(32);
    let path = write(&dir, &org_file(&door.url, std::slice::from_ref(&host)));

    bootstrap::at_start(&factory, Some(path.clone())).await.expect("started from it");
    let org = feed::membership(&factory).expect("pinned").org;
    let first = door.got(1).await.remove(0);
    assert!(signed_by(&first, org), "signed by the key it made: {first:?}");
    assert_eq!(first.body["claim"], CLAIM);
    assert_eq!(first.body["enroll"], json!([here.hex()]));
    assert_eq!(
        first.body["admission"],
        json!({"emails": ["cto@urcompany.com"], "domains": ["urcompany.com"]}),
        "the first admin gets a ticket before ever signing in"
    );
    door_state(&factory, |state| matches!(state, DoorState::Open { .. })).await;
    says(&factory, "claimed_ok").await;
    for _ in 0..100 {
        if read(&path)["door"].get("claim").is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let erased = read(&path);
    assert_eq!(erased["door"].get("claim"), None, "erased once the door took it: {erased}");
    assert_eq!(erased["door"]["door"], json!(door.url), "and nothing else");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }

    let mine = format!("claktory:{}", here.hex());
    assert_eq!(body(&factory, "admission", &mine)["domains"], json!(["urcompany.com"]));
    let cto = claktory_link::Principal::org_person("cto@urcompany.com", org).unwrap().to_string();
    assert_eq!(body(&factory, "grants", &mine), json!({"grants": [{"who": cto, "bundle": "admin", "place": mine}]}));
    let directory = body(&factory, "directory", "*");
    assert_eq!(
        (&directory["name"], &directory["link"], &directory["lookup"], &directory["relays"]),
        (
            &json!("Urcompany"),
            &json!("https://urcompany.example/join"),
            &json!("https://lookup.example/pkarr"),
            &json!(["http://127.0.0.1:9/"])
        )
    );
    assert_eq!(directory["places"], json!([{"id": here.hex(), "name": "Urcompany", "role": "org", "addresses": [], "archived": false}]));
    assert_eq!(body(&factory, "people", "*"), json!({"people": []}));

    // The next push carries no claim.
    let device = Key([7; 32]).hex();
    let people = json!({"people": [{"email": "ana@urcompany.com", "sub": "1077", "devices": [{"key": device}]}]});
    feed::publish(&factory, "people", claktory_link::document::Scope::Everyone, people).expect("people");
    let second = door.got(2).await.remove(1);
    assert!(second.body.get("claim").is_none(), "{}", second.body);

    // Started again, it's left as it is.
    let held = feed::held_for_tests(&factory);
    bootstrap::at_start(&factory, Some(path.clone())).await.expect("a later start");
    bootstrap::at_start(&factory, None).await.expect("a later start");
    assert_eq!(feed::held_for_tests(&factory), held, "nothing signed again");

    // The host it names may be taken on once; no other.
    let host = Key::from_hex(&host).unwrap();
    assert!(bootstrap::take_named_host_for_tests(&factory, &host));
    assert!(!bootstrap::take_named_host_for_tests(&factory, &host), "once");
    assert!(!bootstrap::take_named_host_for_tests(&factory, &Key([0xcd; 32])), "a host it doesn't name");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claim_another_key_used_or_that_expired_stops_the_pushes_and_stays_in_the_file() {
    for (error, claimed) in [("claimed", true), ("claim_expired", false)] {
        let door = stand_in(vec![(403, json!({"error": error, "message": "no"}))]).await;
        let (factory, _, dir) = claktory().await;
        let path = write(&dir, &org_file(&door.url, &[]));
        bootstrap::at_start(&factory, Some(path.clone())).await.expect("started from it");
        door.got(1).await;
        let state = door_state(&factory, |state| !matches!(state, DoorState::Claiming)).await;
        if claimed {
            assert!(matches!(state, DoorState::Claimed { .. }), "{error}: {state:?}");
            says(&factory, "claimed_by_other").await;
        } else {
            assert!(matches!(state, DoorState::Expired { .. }), "{error}: {state:?}");
            says(&factory, "expired").await;
        }
        let people = json!({"people": [{"email": "ana@urcompany.com", "sub": "1077"}]});
        feed::publish(&factory, "people", claktory_link::document::Scope::Everyone, people).expect("people");
        factoryd::org::door::wake_for_tests(&factory);
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert_eq!(door.got.lock().unwrap().len(), 1, "{error}: never tried again");
        assert_eq!(read(&path)["door"]["claim"], CLAIM, "{error}: the claim isn't erased, the door didn't take it");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bootstrap_file_that_isnt_one_stops_the_claktory_at_every_start_until_it_is() {
    let door = stand_in(Vec::new()).await;
    let (factory, _, dir, addr) = claktory_with(false).await;
    let mut file = org_file(&door.url, &[]);
    file.as_object_mut().unwrap().remove("google");
    let path = write(&dir, &file);
    let checked = bootstrap::check(&path).expect_err("an installer's check refuses it too");
    assert!(!checked.contains("urcompany"), "nothing of it said: {checked}");

    let refused = bootstrap::at_start(&factory, Some(path.clone())).await.expect_err("not one");
    assert!(!refused.contains(CLAIM) && !refused.contains("urcompany"), "nothing of it said: {refused}");
    assert_eq!(feed::membership(&factory), None, "not in an organization, and nothing else either");
    bootstrap::at_start(&factory, None).await.expect_err("a later start reads the same file again");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        write(&dir, &org_file(&door.url, &[]));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        bootstrap::at_start(&factory, None).await.expect_err("others may read it");
    }
    let mut tampered = org_file(&door.url, &[]);
    tampered["door"]["door"] = json!("ftp://door.example/");
    write(&dir, &tampered);
    bootstrap::at_start(&factory, None).await.expect_err("a door that isn't one");
    assert!(door.got.lock().unwrap().is_empty(), "nothing went to the door");
    assert!(!feed::enabled_for_tests(&factory), "a refused file leaves organizations off");

    let before = status(&dir, addr).await;
    assert_eq!((before.get("bootstrap"), before.get("org")), (None, None), "{before}");

    write(&dir, &org_file(&door.url, &[]));
    assert_eq!(bootstrap::check(&path), Ok("org"), "the installer's check takes what the start takes");
    bootstrap::at_start(&factory, None).await.expect("once it's one");
    let after = status(&dir, addr).await;
    assert_eq!((&after["bootstrap"], &after["org"]), (&json!("done"), &json!({"role": "org"})), "{after}");
    assert!(feed::membership(&factory).is_some());
    assert!(feed::enabled_for_tests(&factory), "the file turned organizations on");
    let config: Value = serde_json::from_slice(&std::fs::read(factory.home().config_path()).expect("config")).expect("json");
    assert_eq!(config["org"]["enabled"], true, "in config.json, as Settings shows it");
    door.got(1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_pulls_first_with_its_deploy_token_which_is_taken_once_and_erased() {
    let (org_claktory, org_endpoint, _) = claktory().await;
    let org = feed::found_for_tests(&org_claktory).expect("founded");
    factoryd::org::door::wake_for_tests(&org_claktory);
    says(&org_claktory, "none").await;
    let org_addresses = reached(&org_claktory).await;
    let token =
        bootstrap::deploy_token_for_tests(&org_claktory, "Ana's Claktory", Deploys::Member, &["10.0.0.4:7600".to_owned()], &admin(org))
            .expect("a token");
    let member_file = |token: &str| {
        json!({"v": 1, "role": "member", "org": org.b64(), "org_claktory": org_endpoint.hex(),
            "addresses": org_addresses, "relays": [], "deploy_token": token})
    };

    let (member, member_endpoint, dir) = claktory().await;
    let path = write(&dir, &member_file(&token));
    bootstrap::at_start(&member, Some(path.clone())).await.expect("started from it");
    for _ in 0..200 {
        if feed::held_for_tests(&member).iter().any(|(topic, _, _)| topic == "directory") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let directory = body(&member, "directory", "*");
    let listed = directory["places"].as_array().unwrap().iter().find(|place| place["id"] == member_endpoint.hex()).cloned();
    assert_eq!(
        listed,
        Some(
            json!({"id": member_endpoint.hex(), "name": "Ana's Claktory", "role": "member", "addresses": ["10.0.0.4:7600"], "archived": false})
        ),
        "listed with the key it made itself: {directory}"
    );
    for _ in 0..100 {
        if !bootstrap::deploy_token_held_for_tests(&member) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!bootstrap::deploy_token_held_for_tests(&member), "forgotten once taken");
    assert_eq!(read(&path).get("deploy_token"), None, "erased from the file");
    assert_eq!(read(&path)["org"], json!(org.b64()));

    // Shown again by another key, it's refused; by the key that took it,
    // it's the same answer.
    let (other, other_endpoint, _) = claktory().await;
    link::set_trust(&other, link::Trust { claktories: [org_endpoint].into(), ..link::Trust::default() });
    reached(&other).await;
    let asked = json!({"deploy_token": token}).to_string();
    let answer = link::call(&other, org_endpoint, &[], &org_addresses, "feed.deploy", asked.as_bytes()).await.expect("an answer");
    assert_eq!(answer.header.code, "bad_deploy_token");
    let answer = link::call(&member, org_endpoint, &[], &org_addresses, "feed.deploy", asked.as_bytes()).await.expect("an answer");
    assert_eq!(answer.header.code, "");

    // An admin takes it out of the directory: shown again, the token
    // doesn't list it again.
    let mut directory = body(&org_claktory, "directory", "*");
    directory["places"].as_array_mut().unwrap().retain(|place| place["id"] != member_endpoint.hex());
    feed::publish(&org_claktory, "directory", Scope::Everyone, directory.clone()).expect("removed");
    let answer = link::call(&member, org_endpoint, &[], &org_addresses, "feed.deploy", asked.as_bytes()).await.expect("an answer");
    assert_eq!(answer.header.code, "removed");
    assert_eq!(body(&org_claktory, "directory", "*"), directory, "the directory as the admin left it");
    let forged = factoryd::org::bootstrap::deploy_token_for_tests(&other, "x", Deploys::Member, &[], &admin(org));
    assert!(forged.is_err(), "only the organization's own Claktory makes them");
    let listed: Vec<Value> = body(&org_claktory, "directory", "*")["places"].as_array().unwrap().clone();
    assert!(!listed.iter().any(|place| place["id"] == other_endpoint.hex()), "{listed:?}");
}

/// An organization of two admins whose chat Claktory, deployed from a
/// token `maker` made, started and was listed.
struct ChatDeployed {
    org_claktory: Arc<Factory>,
    chat_endpoint: Key,
    admins: Vec<String>,
}

async fn chat_deployed(maker: &str) -> ChatDeployed {
    let (org_claktory, org_endpoint, _) = claktory().await;
    let org = feed::found_for_tests(&org_claktory).expect("founded");
    let org_addresses = reached(&org_claktory).await;
    let org_place = format!("claktory:{}", org_endpoint.hex());
    let admins = ["cto@urcompany.com", "bea@urcompany.com"];
    let grants: Vec<Value> = admins
        .iter()
        .map(|email| json!({"who": Principal::org_person(email, org).unwrap().to_string(), "bundle": "admin", "place": org_place}))
        .collect();
    feed::publish(&org_claktory, "grants", Scope::Place(Place::Claktory(org_endpoint)), json!({"grants": grants})).expect("admins");
    let directory = json!({"name": "Urcompany", "places": [
        {"id": org_endpoint.hex(), "name": "Urcompany", "role": "org", "addresses": org_addresses, "archived": false}]});
    feed::publish(&org_claktory, "directory", Scope::Everyone, directory).expect("directory");

    let maker_of = |org: Key| Principal::org_person(maker, org).expect("a person");
    let token = bootstrap::deploy_token_for_tests(&org_claktory, "Chat", Deploys::Chat, &[], &maker_of(org)).expect("a token");
    let again = bootstrap::deploy_token_for_tests(&org_claktory, "Chat 2", Deploys::Chat, &[], &maker_of(org));
    assert!(again.is_err_and(|why| why.contains("groups already run on another Claktory")), "one chat Claktory on its way at a time");
    let chat_file = json!({"v": 1, "role": "chat", "org": org.b64(), "org_claktory": org_endpoint.hex(),
        "addresses": org_addresses, "relays": [], "deploy_token": token});

    let (chat, chat_endpoint, dir, addr) = claktory_with(false).await;
    let path = write(&dir, &chat_file);
    assert_eq!(bootstrap::check(&path), Ok("chat"));
    bootstrap::at_start(&chat, Some(path)).await.expect("started from it");
    let config: Value = serde_json::from_slice(&std::fs::read(chat.home().config_path()).expect("config")).expect("json");
    assert_eq!((&config["org"]["enabled"], &config["rooms"]["host"]), (&json!(true), &json!(true)), "it hosts the rooms: {config}");
    assert_eq!(status(&dir, addr).await["org"], json!({"role": "chat"}));

    let mut listed = None;
    for _ in 0..200 {
        listed = factoryd::feed::bodies_for_tests(&org_claktory)
            .into_iter()
            .find(|(topic, scope, _)| topic == "directory" && scope == "*")
            .and_then(|(_, _, body)| body["places"].as_array()?.iter().find(|place| place["id"] == chat_endpoint.hex()).cloned());
        if listed.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(listed.as_ref().map(|place| &place["role"]), Some(&json!("chat")), "listed as the chat Claktory: {listed:?}");
    let another = bootstrap::deploy_token_for_tests(&org_claktory, "Chat 2", Deploys::Chat, &[], &maker_of(org));
    assert!(another.is_err_and(|why| why.contains("groups already run on another Claktory")), "at most one chat Claktory");

    let admins = admins.iter().map(|email| Principal::org_person(email, org).unwrap().to_string()).collect();
    ChatDeployed { org_claktory, chat_endpoint, admins }
}

/// Who holds `bundle` on the Claktory `at`, as the org Claktory's grants
/// in force say.
fn holders(factory: &Factory, at: Key, bundle: &str) -> Vec<String> {
    let scope = format!("claktory:{}", at.hex());
    let mut holders: Vec<String> = feed::bodies_for_tests(factory)
        .into_iter()
        .filter(|(topic, at, _)| topic == "grants" && *at == scope)
        .flat_map(|(_, _, body)| body["grants"].as_array().cloned().unwrap_or_default())
        .filter(|record| record["bundle"] == bundle)
        .filter_map(|record| record["who"].as_str().map(str::to_owned))
        .collect();
    holders.sort();
    holders
}

async fn not_due(factory: &Factory) -> bool {
    for _ in 0..600 {
        if !factoryd::org::chat::visitors_due_for_tests(factory) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_chat_claktory_hosts_the_rooms_is_listed_once_and_its_visitors_are_the_admins_once_the_org_app_answers() {
    let ChatDeployed { org_claktory, chat_endpoint, admins, .. } = chat_deployed("cto@urcompany.com").await;

    // No org app here yet: its visitors wait, and are tried again.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(factoryd::org::chat::visitors_due_for_tests(&org_claktory), "still due while the org app can't answer");
    assert!(holders(&org_claktory, chat_endpoint, "visitor").is_empty());

    let Some((host, manifest, wasm)) = crate::org_apps_e2e::built("org") else {
        eprintln!("the rest skipped: set CLAKTORY_APPS_HOST_BIN and build apps/org for wasm32-wasip2 to run it");
        return;
    };
    crate::org_apps_e2e::ship(&org_claktory, host, &manifest, &wasm, "org");
    assert!(not_due(&org_claktory).await, "tried again until the org app built them");
    let mut wanted = admins.clone();
    wanted.sort();
    assert_eq!(holders(&org_claktory, chat_endpoint, "visitor"), wanted, "both admins visit the chat Claktory");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_chat_claktorys_visitors_stop_being_due_once_the_admins_visit_or_its_maker_isnt_an_admin() {
    let ChatDeployed { org_claktory, chat_endpoint, admins, .. } = chat_deployed("cto@urcompany.com").await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(factoryd::org::chat::visitors_due_for_tests(&org_claktory), "due while the org app can't answer");
    let place = format!("claktory:{}", chat_endpoint.hex());
    let visitors: Vec<Value> = admins.iter().map(|who| json!({"who": who, "bundle": "visitor", "place": place})).collect();
    feed::publish(&org_claktory, "grants", Scope::Place(Place::Claktory(chat_endpoint)), json!({"grants": visitors})).expect("visitors");
    assert!(not_due(&org_claktory).await, "built by another change of grants: nothing left to do");

    let ChatDeployed { org_claktory, chat_endpoint, .. } = chat_deployed("dan@urcompany.com").await;
    assert!(not_due(&org_claktory).await, "made by someone who isn't an admin: left to an admin");
    assert!(holders(&org_claktory, chat_endpoint, "visitor").is_empty());
}
