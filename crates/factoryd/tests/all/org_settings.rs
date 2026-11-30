//! What an organization sets on its Claktories beside grants (`settings`
//! and `update` documents): shown in Workspace.org, and in force where
//! it's asked. A Claktory in no organization is unchanged.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use claktory_link::document::Scope;
use claktory_link::{Key, Place};
use factory_protocol::v1::{self, client_message::Body as ClientRequest};
use factoryd::Factory;
use factoryd::config::Config;
use factoryd::feed::{self, settings};
use factoryd::{link, pipes};

use factoryd::models::Models;
use futures_util::future::BoxFuture;

use crate::common::{Client, MODEL, OTHER_MODEL, Scripted, View, apply_request, create_project, start_with_models, temp_dir};

/// A Claktory with organizations on and its tunnel answering.
pub(crate) async fn claktory() -> (Arc<Factory>, Key, PathBuf) {
    let (factory, key, dir, _, _) = claktory_with(Arc::new(Scripted::signed_in())).await;
    (factory, key, dir)
}

/// `claktory`, on `models`, and a client connected to it.
async fn claktory_with(models: Arc<dyn Models>) -> (Arc<Factory>, Key, PathBuf, Client, View) {
    let dir = temp_dir();
    let mut config = Config::default();
    config.org.enabled = true;
    std::fs::create_dir_all(dir.join("home")).expect("home");
    std::fs::write(dir.join("home/config.json"), config.to_json(&dir.join("home")).expect("json")).expect("config");
    let (addr, factory) = start_with_models(&dir, models).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let relays = v1::SetRemoteAccess { relays: vec!["http://127.0.0.1:9/".into()], set_relays: true, ..Default::default() };
    apply_request(&mut client, &mut view, ClientRequest::SetRemoteAccess(relays)).await;
    std::fs::create_dir_all(dir.join("site")).expect("site");
    apply_request(&mut client, &mut view, create_project("Site", &dir.join("site"))).await;
    let key = factoryd::remote::secret_key(factory.home()).expect("key");
    (factory, Key(*key.public().as_bytes()), dir, client, view)
}

pub(crate) async fn reached(factory: &Arc<Factory>) -> Vec<String> {
    for _ in 0..300 {
        let (_, addresses) = link::reached_for_tests(factory);
        if !addresses.is_empty() {
            return addresses;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the tunnel never said where it is");
}

/// Waits until `check` holds for `factory`, saying what it saw if it never does.
pub(crate) async fn until<T: std::fmt::Debug>(factory: &Arc<Factory>, read: impl Fn(&Arc<Factory>) -> T, check: impl Fn(&T) -> bool) -> T {
    for _ in 0..200 {
        let seen = read(factory);
        if check(&seen) {
            return seen;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never came; last saw {:?}", read(factory));
}

fn held_back(factory: &Arc<Factory>) -> String {
    let (providers, _) = settings::providers_for_tests(factory);
    providers.into_iter().find(|(id, _)| id == "scripted").map(|(_, why)| why).unwrap_or_default()
}

#[tokio::test]
async fn a_member_shows_its_organization_and_uses_only_the_providers_it_allows() {
    let (org_claktory, org_endpoint, _) = claktory().await;
    let (member, member_endpoint, _) = claktory().await;
    let org = feed::found_for_tests(&org_claktory).expect("founded");
    let org_addresses = reached(&org_claktory).await;
    feed::join_for_tests(&member, org, org_endpoint, org_addresses.clone()).expect("joined");
    let directory = serde_json::json!({"name": "Urcompany", "domains": ["urcompany.com"], "places": [
        {"id": org_endpoint.hex(), "role": "org", "addresses": org_addresses},
        {"id": member_endpoint.hex(), "role": "member", "addresses": reached(&member).await}
    ]});
    feed::publish(&org_claktory, "directory", Scope::Everyone, directory).expect("published");

    // Its organization by name, and what every member takes from it; no
    // update order, so it doesn't update.
    let here = until(&member, |member| settings::org_here_for_tests(member), |here| here.as_ref().is_some_and(|here| here.org_name == "Urcompany")).await;
    let here = here.expect("here");
    assert_eq!(here.managed, ["updates", "devices", "relays", "lookup", "containment"]);
    assert_eq!((here.pipes.as_str(), here.owner_name.as_str()), ("", ""), "pipes not set, no owner");
    assert!(here.provider_kinds.is_empty(), "no providers.kinds held, so none offered by name");
    assert_eq!(here.role, "member");

    // Its owner, by the name the people list gives them.
    let people = serde_json::json!({"people": [{"email": "ana@urcompany.com", "sub": "1077", "name": "Ana Lima"}]});
    feed::publish(&org_claktory, "people", Scope::Everyone, people).expect("published");
    let ana = claktory_link::Principal::org_person("ana@urcompany.com", org).expect("ana").to_string();
    let grants = serde_json::json!({"grants": [{"who": ana, "bundle": "owner", "place": format!("claktory:{}", member_endpoint.hex())}]});
    feed::publish(&org_claktory, "grants", Scope::Place(Place::Claktory(member_endpoint)), grants).expect("published");
    until(&member, |member| settings::org_here_for_tests(member).map(|here| here.owner_name), |name| name.as_deref() == Some("Ana Lima"))
        .await;
    let org_own = settings::org_here_for_tests(&org_claktory).expect("the org Claktory's");
    assert_eq!(org_own.managed, ["devices", "relays", "lookup", "containment"], "the org Claktory updates as its person chooses");
    assert_eq!(org_own.role, "org", "the organization's own Claktory says so");
    assert_eq!(held_back(&member), "");

    // A provider it doesn't allow: kept signed in, but not offered and
    // its requests refused, saying why; signing in to it is refused too.
    let on_member = Scope::Place(Place::Claktory(member_endpoint));
    let settings_doc = serde_json::json!({"pipes": "org", "providers": {"kinds": ["anthropic"]}});
    feed::publish(&org_claktory, "settings", on_member.clone(), settings_doc).expect("published");
    let why = until(&member, held_back, |why| !why.is_empty()).await;
    assert_eq!(why, "Urcompany doesn't allow Scripted here.");
    let (_, models) = settings::providers_for_tests(&member);
    assert!(!models.contains(&MODEL.to_owned()), "{models:?}");
    assert_eq!(settings::request_refused_for_tests(&member, "scripted").as_deref(), Some(why.as_str()));
    let refused = member.start_login("scripted", "api_key", true).await.expect_err("refused");
    assert_eq!(refused.to_string(), "Urcompany doesn't allow Scripted here.");
    let here = settings::org_here_for_tests(&member).expect("here");
    assert_eq!(here.managed, ["pipes", "providers.kinds", "updates", "devices", "relays", "lookup", "containment"]);
    assert_eq!(here.pipes, "org");
    assert_eq!(here.provider_kinds, ["anthropic"], "the picker offers exactly what signing in allows");

    // Allowed again, but only with the organization's email addresses: a
    // key can't sign in.
    let settings_doc = serde_json::json!({"providers": {"kinds": ["scripted"], "org_email_only": true}});
    feed::publish(&org_claktory, "settings", on_member, settings_doc).expect("published");
    until(&member, held_back, String::is_empty).await;
    let (_, models) = settings::providers_for_tests(&member);
    assert!(models.contains(&MODEL.to_owned()), "{models:?}");
    assert_eq!(settings::request_refused_for_tests(&member, "scripted"), None);
    let refused = member.start_login("scripted", "api_key", true).await.expect_err("refused");
    assert_eq!(refused.to_string(), "Urcompany allows only its own email addresses here, so you can't add a key for Scripted.");
    member.start_login("scripted", "oauth", true).await.expect("a subscription signs in");
    member.cancel_login();
    assert_eq!(settings::org_here_for_tests(&member).expect("here").provider_kinds, ["scripted"]);
}

/// Scripted models whose subscription accounts the person can rename,
/// each signed in with the email its provider reported.
struct Signed {
    scripted: Scripted,
    /// Each account: (id, label, the email reported at sign-in).
    accounts: std::sync::Mutex<Vec<(String, String, String)>>,
    /// The account the next sign-in adds: (label, email reported).
    next: std::sync::Mutex<Option<(String, String)>>,
}

impl Signed {
    fn set(&self, label: &str, email: &str) {
        *self.accounts.lock().expect("lock") = vec![("a1".into(), label.into(), email.into())];
    }
}

impl Models for Signed {
    fn list(&self) -> BoxFuture<'_, Vec<v1::Model>> {
        self.scripted.list()
    }

    fn providers(&self) -> BoxFuture<'_, Vec<v1::Provider>> {
        let accounts = self.accounts.lock().expect("lock").clone();
        Box::pin(async move {
            let mut providers = self.scripted.providers().await;
            providers[0].accounts = accounts
                .into_iter()
                .map(|(id, label, email)| v1::Account { id, label, signed_in_email: email, method_id: "oauth".into(), can_sign_out: true, ..Default::default() })
                .collect();
            providers
        })
    }

    fn resolve(&self, id: &str) -> Option<factory_agent::Model> {
        self.scripted.resolve(id)
    }

    fn stream(&self) -> factory_agent::StreamFn {
        self.scripted.stream()
    }

    fn login<'a>(
        &'a self,
        provider: &'a str,
        method: &'a str,
        interaction: &'a dyn factory_agent::auth::AuthInteraction,
        add: bool,
    ) -> BoxFuture<'a, Result<(), factory_agent::Error>> {
        Box::pin(async move {
            self.scripted.login(provider, method, interaction, add).await?;
            if let Some((label, email)) = self.next.lock().expect("lock").take() {
                self.accounts.lock().expect("lock").push(("a2".into(), label, email));
            }
            Ok(())
        })
    }

    fn logout<'a>(&'a self, _provider: &'a str, account: &'a str) -> BoxFuture<'a, Result<(), factory_agent::Error>> {
        self.accounts.lock().expect("lock").retain(|(id, _, _)| id != account);
        Box::pin(async { Ok(()) })
    }

    fn update_account<'a>(
        &'a self,
        _provider: &'a str,
        account: &'a str,
        label: Option<&'a str>,
        _retry: bool,
    ) -> BoxFuture<'a, Result<(), factory_agent::Error>> {
        if let Some(label) = label {
            for (id, named, _) in self.accounts.lock().expect("lock").iter_mut() {
                if id == account {
                    *named = label.to_owned();
                }
            }
        }
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn only_the_email_its_provider_reported_counts_never_a_new_name() {
    let models = Arc::new(Signed { scripted: Scripted::signed_in(), accounts: Default::default(), next: Default::default() });
    models.set("ana@gmail.com", "ana@gmail.com");
    let (org_claktory, org_endpoint, _) = claktory().await;
    let (member, member_endpoint, _, mut client, mut view) = claktory_with(models.clone()).await;
    let org = feed::found_for_tests(&org_claktory).expect("founded");
    let org_addresses = reached(&org_claktory).await;
    feed::join_for_tests(&member, org, org_endpoint, org_addresses.clone()).expect("joined");
    let directory = serde_json::json!({"name": "Urcompany", "domains": ["urcompany.com"], "places": [
        {"id": org_endpoint.hex(), "role": "org", "addresses": org_addresses},
        {"id": member_endpoint.hex(), "role": "member", "addresses": reached(&member).await}
    ]});
    feed::publish(&org_claktory, "directory", Scope::Everyone, directory).expect("published");
    let on_member = Scope::Place(Place::Claktory(member_endpoint));
    let owner = claktory_link::Principal::owner_of(member_endpoint).to_string();
    let grants = serde_json::json!({"grants": [{"who": owner, "bundle": "owner", "place": format!("claktory:{}", member_endpoint.hex())}]});
    feed::publish(&org_claktory, "grants", on_member.clone(), grants).expect("published");
    let settings_doc = serde_json::json!({"providers": {"org_email_only": true}});
    feed::publish(&org_claktory, "settings", on_member, settings_doc).expect("published");
    let why = until(&member, held_back, |why| !why.is_empty()).await;
    assert_eq!(why, "Urcompany allows only its own email addresses here. Sign out of ana@gmail.com to use Scripted.");

    // Renamed to the organization's address: still held back, and its
    // requests still refused.
    member.update_account("scripted", "a1", Some("ana@urcompany.com"), false).await.expect("renamed");
    assert_eq!(held_back(&member), "Urcompany allows only its own email addresses here. Sign out of ana@urcompany.com (ana@gmail.com) to use Scripted.");
    assert!(settings::request_refused_for_tests(&member, "scripted").is_some());

    // A provider that reported only a name shaped like the organization's
    // email: held back until it says which email.
    models.set("ana@urcompany.com", "");
    member.update_account("scripted", "a1", None, false).await.expect("read again");
    assert!(held_back(&member).starts_with("Scripted can't be used until Claktory knows which email"), "{}", held_back(&member));

    // Signed in with the organization's email: allowed, whatever its label.
    models.set("Personal", "ana@urcompany.com");
    member.update_account("scripted", "a1", None, false).await.expect("read again");
    assert_eq!(held_back(&member), "");
    assert_eq!(settings::request_refused_for_tests(&member, "scripted"), None);

    // A new sign-in whose provider reports another email, named like the
    // organization's: undone at once, saying so, and the one before stays.
    *models.next.lock().expect("lock") = Some(("ana@urcompany.com".into(), "ana@gmail.com".into()));
    let start = v1::StartLogin { provider_id: "scripted".into(), method_id: "oauth".into(), add_account: true };
    let started = apply_request(&mut client, &mut view, ClientRequest::StartLogin(start)).await;
    assert!(matches!(started, v1::server_message::Body::Ack(_)), "{started:?}");
    view.follow(&mut client, |view| view.workspace.login.as_ref().is_some_and(|login| login.prompt.is_some())).await;
    let answer = v1::AnswerLogin { text: "http://localhost:53692/callback?code=good&state=s".into() };
    apply_request(&mut client, &mut view, ClientRequest::AnswerLogin(answer)).await;
    view.follow(&mut client, |view| view.workspace.login.as_ref().is_some_and(|login| !login.error.is_empty())).await;
    let login = view.workspace.login.clone().expect("login");
    assert_eq!(login.error, "Urcompany allows only its own email addresses here, so ana@urcompany.com was signed out of Scripted again.");
    let left: Vec<String> = models.accounts.lock().expect("lock").iter().map(|(id, _, _)| id.clone()).collect();
    assert_eq!(left, ["a1"]);
    assert_eq!(held_back(&member), "");
    member.cancel_login();
}

#[tokio::test]
async fn a_provider_held_back_makes_no_images_either() {
    let (org_claktory, org_endpoint, _) = claktory().await;
    let (member, member_endpoint, _, mut client, mut view) = claktory_with(crate::image_generate::painter("ChatGPT Plus")).await;
    apply_request(&mut client, &mut view, crate::image_generate::create("Painter", OTHER_MODEL)).await;
    assert_eq!(settings::make_image_for_tests(&member, "painter").await, Ok(()), "in no organization, as ever");

    let org = feed::found_for_tests(&org_claktory).expect("founded");
    let org_addresses = reached(&org_claktory).await;
    feed::join_for_tests(&member, org, org_endpoint, org_addresses.clone()).expect("joined");
    let directory = serde_json::json!({"name": "Urcompany", "places": [
        {"id": org_endpoint.hex(), "role": "org", "addresses": org_addresses},
        {"id": member_endpoint.hex(), "role": "member", "addresses": reached(&member).await}
    ]});
    feed::publish(&org_claktory, "directory", Scope::Everyone, directory).expect("published");
    until(&member, |member| settings::org_here_for_tests(member), |here| here.as_ref().is_some_and(|here| here.org_name == "Urcompany")).await;
    assert_eq!(settings::make_image_for_tests(&member, "painter").await, Ok(()), "providers not set");

    let settings_doc = serde_json::json!({"providers": {"kinds": ["anthropic"]}});
    feed::publish(&org_claktory, "settings", Scope::Place(Place::Claktory(member_endpoint)), settings_doc).expect("published");
    until(&member, |member| settings::org_here_for_tests(member).map(|here| here.managed), |managed| {
        managed.as_ref().is_some_and(|managed| managed.iter().any(|setting| setting == "providers.kinds"))
    })
    .await;
    // Refused saying why, whether or not the models were read again since.
    assert_eq!(settings::make_image_for_tests(&member, "painter").await, Err("Urcompany doesn't allow Scripted here.".to_owned()));
}

#[tokio::test]
async fn a_claktory_in_no_organization_is_unchanged() {
    let (personal, _, _) = claktory().await;
    assert_eq!(settings::org_here_for_tests(&personal), None);
    assert_eq!(held_back(&personal), "");
    let (_, models) = settings::providers_for_tests(&personal);
    assert!(models.contains(&MODEL.to_owned()), "{models:?}");
    assert_eq!(settings::request_refused_for_tests(&personal, "scripted"), None);
    assert_eq!(settings::pipes_off_for_tests(&personal), None);
    personal.start_login("scripted", "api_key", true).await.expect("signs in as ever");
    personal.cancel_login();
}

/// A pipe's other side's key, as the pipe pins it.
fn pinned(key: Key) -> String {
    iroh::PublicKey::from_bytes(&key.0).expect("a key").to_string()
}

fn lines(factory: &Factory, pipe: &str) -> Vec<String> {
    pipes::messages_for_test(factory, pipe).into_iter().map(|message| message.text).collect()
}

#[tokio::test]
async fn a_member_pipes_only_as_its_organization_allows() {
    let (org_claktory, org_endpoint, _) = claktory().await;
    let (member, member_endpoint, _) = claktory().await;
    let ours = pipes::open_for_test(&member, "site", "With the org", &[], "", false);
    pipes::peer_key_for_test(&member, &ours, &pinned(org_endpoint));
    let theirs = pipes::open_for_test(&member, "site", "With Ana", &[], "", false);
    pipes::peer_key_for_test(&member, &theirs, &pinned(Key([3; 32])));

    let org = feed::found_for_tests(&org_claktory).expect("founded");
    let org_addresses = reached(&org_claktory).await;
    feed::join_for_tests(&member, org, org_endpoint, org_addresses.clone()).expect("joined");
    let directory = serde_json::json!({"name": "Urcompany", "places": [
        {"id": org_endpoint.hex(), "role": "org", "addresses": org_addresses},
        {"id": member_endpoint.hex(), "role": "member", "addresses": reached(&member).await}
    ]});
    feed::publish(&org_claktory, "directory", Scope::Everyone, directory).expect("published");
    until(&member, |member| settings::org_here_for_tests(member), Option::is_some).await;
    // Pipes left out of its settings: as they were.
    assert_eq!(settings::pipe_state_for_tests(&member, &theirs), "Open");

    // Only with the organization's own Claktories: the other one pauses,
    // saying why, and can't be resumed.
    let on_member = Scope::Place(Place::Claktory(member_endpoint));
    feed::publish(&org_claktory, "settings", on_member.clone(), serde_json::json!({"pipes": "org"})).expect("published");
    until(&member, |member| settings::pipe_state_for_tests(member, &theirs), |state| state == "Paused").await;
    let why = "Your organization allows pipes here only with its own Claktories.";
    assert!(lines(&member, &theirs).contains(&format!("{why} It's paused.")), "{:?}", lines(&member, &theirs));
    assert_eq!(settings::resume_pipe_for_tests(&member, &theirs), Err(why.to_owned()));
    assert_eq!(settings::pipe_state_for_tests(&member, &ours), "Open");
    assert_eq!(settings::pipes_off_for_tests(&member), None);

    // Pipes off: every pipe pauses, and none can be made.
    feed::publish(&org_claktory, "settings", on_member, serde_json::json!({"pipes": "none"})).expect("published");
    until(&member, |member| settings::pipe_state_for_tests(member, &ours), |state| state == "Paused").await;
    let off = "Your organization turned pipes off here.";
    assert_eq!(settings::pipes_off_for_tests(&member).as_deref(), Some(off));
    assert_eq!(settings::resume_pipe_for_tests(&member, &ours), Err(off.to_owned()));
}

/// A member updates only to the version its organization chose, and a
/// failed update still goes back to the one before, older as it is: the
/// supervisor's way back is never the organization's to hold.
#[tokio::test]
async fn a_member_updates_only_as_its_organization_says_and_still_goes_back_from_a_failed_update() {
    use crate::supervisor::{install, publish, reconnect, supervise};
    let (org_claktory, org_endpoint, _) = claktory().await;
    let (member, member_endpoint, member_dir) = claktory().await;
    let org = feed::found_for_tests(&org_claktory).expect("founded");
    let org_addresses = reached(&org_claktory).await;
    feed::join_for_tests(&member, org, org_endpoint, org_addresses.clone()).expect("joined");
    let directory = serde_json::json!({"places": [
        {"id": org_endpoint.hex(), "role": "org", "addresses": org_addresses},
        {"id": member_endpoint.hex(), "role": "member", "addresses": reached(&member).await}
    ]});
    feed::publish(&org_claktory, "directory", Scope::Everyone, directory).expect("published");
    let on_member = Scope::Place(Place::Claktory(member_endpoint));
    let place = format!("claktory:{}", member_endpoint.hex());
    let owner = claktory_link::Principal::owner_of(member_endpoint).to_string();
    let grants = serde_json::json!({"grants": [
        {"who": owner, "bundle": "owner", "place": place},
        {"who": owner, "permission": "updates", "place": place}
    ]});
    feed::publish(&org_claktory, "grants", on_member.clone(), grants).expect("published");
    let chosen = "2099.01.01-0000";
    let version = feed::publish(&org_claktory, "update", on_member, serde_json::json!({"version": chosen})).expect("published");
    let held = (String::from("update"), place.clone(), version);
    until(&member, |member| feed::held_for_tests(member), |holds| holds.contains(&held)).await;
    member.close_tunnel(Duration::from_secs(5)).await;
    drop(member);

    // The member runs under its supervisor, from the backend installed.
    let home = member_dir.join("home");
    std::fs::create_dir_all(home.join("bin")).expect("bin");
    let original = std::fs::read(crate::supervisor::factoryd("FACTORYD_UNDER_TEST")).expect("read factoryd");
    let installed = factoryd::home::Home::new(home.clone()).backend();
    std::fs::write(&installed, &original).expect("install");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&installed, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let port = std::net::TcpListener::bind("127.0.0.1:0").expect("bind").local_addr().expect("addr").port();
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    crate::common::serves(addr, factoryd::home::Home::new(home.clone()));
    let _supervisor = supervise(&home, port);

    // Another version than the one chosen isn't offered, nor installed.
    let broken: &[u8] = if cfg!(windows) { b"not a program" } else { b"#!/bin/sh\nexit 3\n" };
    publish(&home, "2099.01.01-0001", broken);
    let (mut client, mut view) = reconnect(addr, |workspace| workspace.org.is_some() && workspace.latest_release.is_empty()).await;
    match apply_request(&mut client, &mut view, install()).await {
        v1::server_message::Body::Error(error) => assert_eq!(error.message, format!("Your organization chose {chosen} for this Claktory.")),
        other => panic!("refused, got {other:?}"),
    }
    assert_eq!(std::fs::read(&installed).expect("read"), original);

    // The one chosen is; it doesn't start, and the one before comes back.
    // Recorded as a channel's download records it: on Linux, while agents'
    // commands are contained, only such a release goes in.
    publish(&home, chosen, broken);
    factoryd::channel::record_download_for_tests(&factoryd::home::Home::new(home.clone()), chosen);
    drop((client, view));
    let (mut client, mut view) = reconnect(addr, |workspace| workspace.latest_release == chosen).await;
    match apply_request(&mut client, &mut view, install()).await {
        v1::server_message::Body::Ack(_) => {}
        other => panic!("installing the chosen version, got {other:?}"),
    }
    let (_client, view) = reconnect(addr, |workspace| !workspace.update_error.is_empty()).await;
    assert_eq!(view.workspace.version, "dev");
    assert!(view.workspace.update_error.starts_with(&format!("{chosen} didn't start, so ")), "{}", view.workspace.update_error);
    assert!(view.workspace.update_error.contains(" went back to the version before."), "{}", view.workspace.update_error);
    assert_eq!(std::fs::read(&installed).expect("read"), original, "the one before is back");
}
