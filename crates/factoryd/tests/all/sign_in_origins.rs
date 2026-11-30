//! Who added each provider account (12 §1), and losing the right to add
//! them (12 §2): a person who no longer holds `providers` here has their
//! own sign-ins signed out, everything else stays; a visitor can't sign
//! in; a Claktory with no grants document never signs anything out.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use claktory_link::document::Scope;
use claktory_link::{Key, Place, Principal};
use factory_agent::providers::models::Registry;
use factory_protocol::v1::{self, client_message::Body as ClientRequest};
use factoryd::Factory;
use factoryd::config::Config;
use factoryd::feed::{self, settings};
use factoryd::models::Models;
use futures_util::future::BoxFuture;

use crate::common::{Client, Scripted, View, apply_request, start_with_models, temp_dir};
use crate::org_settings::{claktory, reached, until};

/// Scripted models whose sign-ins each add an account at once, and whose
/// sign-outs remove one.
struct Accounts {
    scripted: Scripted,
    /// Each account: (id, label).
    accounts: Mutex<Vec<(String, String)>>,
    /// Each sign-out: (provider, account).
    signed_out: Mutex<Vec<(String, String)>>,
}

impl Accounts {
    fn new(accounts: &[(&str, &str)]) -> Arc<Accounts> {
        Arc::new(Accounts {
            scripted: Scripted::signed_in(),
            accounts: Mutex::new(accounts.iter().map(|(id, label)| ((*id).to_owned(), (*label).to_owned())).collect()),
            signed_out: Mutex::default(),
        })
    }

    fn ids(&self) -> Vec<String> {
        self.accounts.lock().expect("lock").iter().map(|(id, _)| id.clone()).collect()
    }
}

impl Models for Accounts {
    fn list(&self) -> BoxFuture<'_, Vec<v1::Model>> {
        self.scripted.list()
    }

    fn providers(&self) -> BoxFuture<'_, Vec<v1::Provider>> {
        let accounts = self.accounts.lock().expect("lock").clone();
        Box::pin(async move {
            let mut providers = self.scripted.providers().await;
            providers[0].accounts = accounts
                .into_iter()
                .map(|(id, label)| v1::Account { id, label, method_id: "oauth".into(), can_sign_out: true, ..Default::default() })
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
        _provider: &'a str,
        _method: &'a str,
        _interaction: &'a dyn factory_agent::auth::AuthInteraction,
        _add: bool,
    ) -> BoxFuture<'a, Result<(), factory_agent::Error>> {
        let mut accounts = self.accounts.lock().expect("lock");
        let id = format!("a{}", accounts.len() + 10);
        accounts.push((id.clone(), format!("{id}@gmail.com")));
        Box::pin(async { Ok(()) })
    }

    fn logout<'a>(&'a self, provider: &'a str, account: &'a str) -> BoxFuture<'a, Result<(), factory_agent::Error>> {
        self.accounts.lock().expect("lock").retain(|(id, _)| id != account);
        self.signed_out.lock().expect("lock").push((provider.to_owned(), account.to_owned()));
        Box::pin(async { Ok(()) })
    }
}

/// A Claktory with organizations on, on `models`, its tunnel answering.
async fn on(models: Arc<Accounts>) -> (Arc<Factory>, Key) {
    on_models(models).await
}

/// `on`, on any models.
pub(crate) async fn on_models(models: Arc<dyn Models>) -> (Arc<Factory>, Key) {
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
    let key = factoryd::remote::secret_key(factory.home()).expect("key");
    (factory, Key(*key.public().as_bytes()))
}

/// The member's accounts as Settings shows them: (id, added_by).
fn shown(factory: &Factory) -> Vec<(String, String)> {
    let shown = factoryd::sign_in_origins::shown_for_tests(factory);
    shown.into_iter().map(|(_, account, by, _)| (account, by)).collect()
}

/// Signs in as `by`, and waits until the new account is kept as theirs.
async fn sign_in(member: &Arc<Factory>, models: &Accounts, by: &Principal) -> String {
    let before = models.ids();
    member.start_login_as_for_tests("scripted", "oauth", true, by).await.expect("signing in");
    let added = until(member, |_| models.ids().into_iter().find(|id| !before.contains(id)), Option::is_some).await.expect("added");
    let by = by.to_string();
    until(
        member,
        |member| factoryd::sign_in_origins::origins_for_tests(member),
        |origins| origins.iter().any(|(_, account, who, _)| *account == added && *who == by),
    )
    .await;
    added
}

/// Signs in on the Claktory's own app, and waits until the new account
/// is kept as someone's.
async fn on_app(member: &Arc<Factory>, models: &Accounts) -> String {
    let before = models.ids();
    member.start_login("scripted", "oauth", true).await.expect("signing in");
    let added = until(member, |_| models.ids().into_iter().find(|id| !before.contains(id)), Option::is_some).await.expect("added");
    until(
        member,
        |member| factoryd::sign_in_origins::origins_for_tests(member),
        |origins| origins.iter().any(|(_, account, _, _)| *account == added),
    )
    .await;
    added
}

#[tokio::test]
async fn an_owner_change_signs_out_only_the_outgoing_owners_own_sign_ins() {
    // Signed in before who added it was kept.
    let models = Accounts::new(&[("a1", "before@gmail.com")]);
    let (org_claktory, org_endpoint, _) = claktory().await;
    let (member, member_endpoint) = on(models.clone()).await;
    let org = feed::found_for_tests(&org_claktory).expect("founded");
    let org_addresses = reached(&org_claktory).await;
    feed::join_for_tests(&member, org, org_endpoint, org_addresses.clone()).expect("joined");
    let directory = serde_json::json!({"name": "Urcompany", "places": [
        {"id": org_endpoint.hex(), "role": "org", "addresses": org_addresses},
        {"id": member_endpoint.hex(), "role": "member", "addresses": reached(&member).await}
    ]});
    feed::publish(&org_claktory, "directory", Scope::Everyone, directory).expect("published");
    let people = serde_json::json!({"people": [
        {"email": "ana@urcompany.com", "sub": "1", "name": "Ana Lima"},
        {"email": "ben@urcompany.com", "sub": "2", "name": "Ben Ode"},
        {"email": "cy@urcompany.com", "sub": "3"}
    ]});
    feed::publish(&org_claktory, "people", Scope::Everyone, people).expect("published");
    // Signed in on the Claktory's own app before its grants named an owner.
    let unowned = on_app(&member, &models).await;
    let person = |email: &str| Principal::org_person(email, org).expect("a person");
    let (ana, ben, cy) = (person("ana@urcompany.com"), person("ben@urcompany.com"), person("cy@urcompany.com"));
    let on_member = Scope::Place(Place::Claktory(member_endpoint));
    let place = format!("claktory:{}", member_endpoint.hex());
    // Cy may add providers here throughout.
    let cy_adds = serde_json::json!({"who": cy.to_string(), "permission": "providers", "place": place});
    let owned_by =
        |owner: &Principal| serde_json::json!({"grants": [{"who": owner.to_string(), "bundle": "owner", "place": place}, cy_adds.clone()]});
    feed::publish(&org_claktory, "grants", on_member.clone(), owned_by(&ana)).expect("published");
    until(&member, |member| settings::org_here_for_tests(member).map(|here| here.owner_name), |name| name.as_deref() == Some("Ana Lima"))
        .await;

    // Who added each account, by name, or by email with none; on the
    // Claktory's own app, its owner did.
    let anas = sign_in(&member, &models, &ana).await;
    let cys = sign_in(&member, &models, &cy).await;
    let on_anas_app = on_app(&member, &models).await;
    let origin = factoryd::sign_in_origins::origins_for_tests(&member).into_iter().find(|(_, account, _, _)| *account == on_anas_app);
    assert_eq!(origin.map(|(_, _, by, _)| by), Some(ana.to_string()), "the app's sign-in is the owner's, the organization's person");
    let added = until(&member, |member| shown(member), |shown| shown.len() == 5).await;
    assert_eq!(
        added,
        [
            ("a1".to_owned(), String::new()),
            (unowned.clone(), String::new()),
            (anas.clone(), "Ana Lima".to_owned()),
            (cys.clone(), "cy@urcompany.com".to_owned()),
            (on_anas_app.clone(), "Ana Lima".to_owned())
        ]
    );

    // Ben owns it now: Ana's own sign-ins go, on her devices and on the
    // app, and those that name no one of the organization too (hers, as
    // the owner leaving); Cy's stays.
    feed::publish(&org_claktory, "grants", on_member.clone(), owned_by(&ben)).expect("published");
    until(&member, |_| models.ids(), |ids| *ids == [cys.clone()]).await;
    let mut signed_out = models.signed_out.lock().expect("lock").clone();
    signed_out.sort();
    let mut expected: Vec<_> = ["a1", &unowned, &anas, &on_anas_app].iter().map(|id| ("scripted".to_owned(), (*id).to_owned())).collect();
    expected.sort();
    assert_eq!(signed_out, expected);
    let origins = factoryd::sign_in_origins::origins_for_tests(&member);
    assert_eq!(origins, [("scripted".to_owned(), cys.clone(), cy.to_string(), "own".to_owned())]);
    // The news first, as the alert's title; Secrets → History has it all.
    let title = "Ben Ode owns this Claktory now.".to_owned();
    until(&member, |member| factoryd::vault::org_share::alerts_for_tests(member), |alerts| alerts.contains(&title)).await;

    // Applied again, the same owner signs nothing more out; Ben's own go
    // only when he leaves, to no one (Cy still adding providers).
    let bens = sign_in(&member, &models, &ben).await;
    feed::publish(&org_claktory, "settings", on_member.clone(), serde_json::json!({"pipes": "org"})).expect("published");
    until(&member, |member| settings::org_here_for_tests(member).map(|here| here.pipes), |pipes| pipes.as_deref() == Some("org")).await;
    assert_eq!(models.ids(), [cys.clone(), bens.clone()]);
    feed::publish(&org_claktory, "grants", on_member, serde_json::json!({"grants": [cy_adds]})).expect("published");
    until(&member, |_| models.ids(), |ids| *ids == [cys.clone()]).await;
}

#[tokio::test]
async fn whoever_stops_holding_providers_loses_their_own_sign_ins_an_owner_turned_visitor_too() {
    let models = Accounts::new(&[]);
    let (org_claktory, org_endpoint, _) = claktory().await;
    let (member, member_endpoint) = on(models.clone()).await;
    let org = feed::found_for_tests(&org_claktory).expect("founded");
    let org_addresses = reached(&org_claktory).await;
    feed::join_for_tests(&member, org, org_endpoint, org_addresses.clone()).expect("joined");
    let directory = serde_json::json!({"name": "Urcompany", "places": [
        {"id": org_endpoint.hex(), "role": "org", "addresses": org_addresses},
        {"id": member_endpoint.hex(), "role": "member", "addresses": reached(&member).await}
    ]});
    feed::publish(&org_claktory, "directory", Scope::Everyone, directory).expect("published");
    let people = serde_json::json!({"people": [
        {"email": "ana@urcompany.com", "sub": "1", "name": "Ana Lima"},
        {"email": "cy@urcompany.com", "sub": "3"}
    ]});
    feed::publish(&org_claktory, "people", Scope::Everyone, people).expect("published");
    let person = |email: &str| Principal::org_person(email, org).expect("a person");
    let (ana, cy) = (person("ana@urcompany.com"), person("cy@urcompany.com"));
    let on_member = Scope::Place(Place::Claktory(member_endpoint));
    let place = format!("claktory:{}", member_endpoint.hex());
    let ana_as = |bundle: &str| serde_json::json!({"who": ana.to_string(), "bundle": bundle, "place": place});
    let cy_adds = serde_json::json!({"who": cy.to_string(), "permission": "providers", "place": place});
    feed::publish(&org_claktory, "grants", on_member.clone(), serde_json::json!({"grants": [ana_as("owner"), cy_adds.clone()]}))
        .expect("published");
    until(&member, |member| settings::org_here_for_tests(member).map(|here| here.owner_name), |name| name.as_deref() == Some("Ana Lima"))
        .await;
    let anas = sign_in(&member, &models, &ana).await;
    let cys = sign_in(&member, &models, &cy).await;
    let alerts = |member: &Arc<Factory>| factoryd::vault::org_share::alerts_for_tests(member);

    // Ana stays, as a visitor: she can't add providers, so hers go; Cy
    // still can, and his stay.
    feed::publish(&org_claktory, "grants", on_member.clone(), serde_json::json!({"grants": [ana_as("visitor"), cy_adds]}))
        .expect("published");
    until(&member, |_| models.ids(), |ids| *ids == [cys.clone()]).await;
    assert_eq!(*models.signed_out.lock().expect("lock"), [("scripted".to_owned(), anas)]);
    until(&member, alerts, |alerts| alerts.contains(&"No one owns this Claktory now.".to_owned())).await;

    // Cy's grant goes, the owner unchanged: his go.
    feed::publish(&org_claktory, "grants", on_member, serde_json::json!({"grants": [ana_as("visitor")]})).expect("published");
    until(&member, |_| models.ids(), Vec::is_empty).await;
    until(&member, alerts, |alerts| alerts.contains(&"cy@urcompany.com can't add AI providers here any more.".to_owned())).await;
    assert!(factoryd::sign_in_origins::origins_for_tests(&member).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_visitor_can_neither_sign_in_nor_approve_an_agents_sign_in() {
    use crate::members::{ask, claktory, hello, key_of, people, person};
    use crate::remote::{dial, new_device, open};
    use factory_protocol::v1::{ErrorCode, server_message::Body};
    let claktory = claktory().await;
    let org = feed::found_for_tests(&claktory.factory).expect("founded");
    let ana = new_device().await;
    let listed = people(serde_json::json!([{"email": "ana@urcompany.com", "sub": "g-ana", "devices": [{"key": key_of(&ana).hex()}]}]), &[]);
    feed::publish(&claktory.factory, "people", Scope::Everyone, listed).expect("people");
    let place = format!("claktory:{}", claktory.here.hex());
    let admin = serde_json::json!({"who": person("cto@urcompany.com", org), "bundle": "admin", "place": place});
    let visitor = serde_json::json!({"who": person("ana@urcompany.com", org), "bundle": "visitor", "place": place});
    feed::publish(
        &claktory.factory,
        "grants",
        Scope::Place(Place::Claktory(claktory.here)),
        serde_json::json!({"grants": [admin, visitor]}),
    )
    .expect("grants");
    let pass = factoryd::org::pass_for_tests(&claktory.factory, key_of(&ana), "ana@urcompany.com", "g-ana", None);
    let connection = dial(&ana, &claktory.local, &claktory.local.addresses).await.expect("listed");
    let mut socket = open(&connection).await;
    assert!(matches!(hello(&mut socket, &pass).await, Some(Body::Welcome(_))), "a visitor comes in");
    let accounts = |factory: &Factory| factoryd::sign_in_origins::shown_for_tests(factory).len();
    let before = accounts(&claktory.factory);

    let asks = [
        (
            ClientRequest::StartLogin(v1::StartLogin { provider_id: "scripted".into(), method_id: "oauth".into(), add_account: true }),
            "signing in",
        ),
        (
            ClientRequest::DecideProviderRequest(v1::DecideProviderRequest {
                agent_id: "rivet".into(),
                seq: 1,
                approve: true,
                ..Default::default()
            }),
            "approving an agent's sign-in",
        ),
        (ClientRequest::SignOut(v1::SignOut { provider_id: "scripted".into(), account_id: String::new() }), "signing out"),
    ];
    for (id, (body, case)) in (10..).zip(asks) {
        match ask(&mut socket, id, body).await {
            Some(Body::Error(error)) => assert_eq!(error.code(), ErrorCode::NoGrant, "{case}: {}", error.message),
            other => panic!("{case}: expected NoGrant, got {other:?}"),
        }
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(accounts(&claktory.factory), before, "no account added");
    assert!(factoryd::sign_in_origins::origins_for_tests(&claktory.factory).is_empty(), "no sign-in kept");
}

#[tokio::test]
async fn a_claktory_with_no_grants_document_never_signs_anything_out() {
    let models = Accounts::new(&[("a1", "before@gmail.com")]);
    let dir = temp_dir();
    let (_, personal) = start_with_models(&dir, models.clone()).await;
    let owner = Principal::owner_of(Key([3; 32]));
    let added = sign_in(&personal, &models, &owner).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(models.ids(), ["a1".to_owned(), added]);
    assert!(models.signed_out.lock().expect("lock").is_empty());
    assert!(shown(&personal).iter().all(|(_, by)| by.is_empty()), "no one named on a personal Claktory");
}

/// The real providers (none answering) over `registry`, whose sign-outs
/// wait while `gate` is held: a sign-out that takes its time. `entered`
/// counts the sign-outs begun. The accounts of the provider `failing`
/// names can't be read, as `Registry`'s listing shows that: none.
struct Gated {
    real: Registry,
    gate: Arc<tokio::sync::Mutex<()>>,
    entered: Arc<std::sync::atomic::AtomicUsize>,
    failing: Arc<Mutex<Option<String>>>,
    late: Arc<Mutex<Option<Late>>>,
}

/// An account signed in to, with its origin, just after the next read of
/// its provider's accounts: a sign-in that finishes as a pass begins.
struct Late {
    member: Arc<Factory>,
    provider: String,
    account: factory_agent::credentials::Account,
    by: String,
}

impl Models for Gated {
    fn list(&self) -> BoxFuture<'_, Vec<v1::Model>> {
        Models::list(&self.real)
    }

    fn providers(&self) -> BoxFuture<'_, Vec<v1::Provider>> {
        Box::pin(async move {
            let mut providers = Models::providers(&self.real).await;
            let failing = self.failing.lock().expect("lock").clone();
            for provider in providers.iter_mut().filter(|provider| Some(&provider.id) == failing.as_ref()) {
                provider.accounts.clear();
            }
            providers
        })
    }

    fn stored_accounts<'a>(&'a self, provider: &'a str) -> BoxFuture<'a, Result<Vec<String>, factory_agent::Error>> {
        if self.failing.lock().expect("lock").as_deref() == Some(provider) {
            return Box::pin(async { Err(factory_agent::Error::Other("the sign-ins couldn't be read".into())) });
        }
        Box::pin(async move {
            let read = Models::stored_accounts(&self.real, provider).await;
            let late = {
                let mut late = self.late.lock().expect("lock");
                if late.as_ref().is_some_and(|late| late.provider == provider) { late.take() } else { None }
            };
            if let Some(Late { member, provider, account, by }) = late {
                let id = account.id.clone();
                self.real.put_account(&provider, account).await.expect("put");
                factoryd::sign_in_origins::signed_in_for_tests(&member, &provider, &id, &by);
            }
            read
        })
    }

    fn resolve(&self, id: &str) -> Option<factory_agent::Model> {
        Models::resolve(&self.real, id)
    }

    fn stream(&self) -> factory_agent::StreamFn {
        Models::stream(&self.real)
    }

    fn login<'a>(
        &'a self,
        provider: &'a str,
        method: &'a str,
        interaction: &'a dyn factory_agent::auth::AuthInteraction,
        add: bool,
    ) -> BoxFuture<'a, Result<(), factory_agent::Error>> {
        Models::login(&self.real, provider, method, interaction, add)
    }

    fn logout<'a>(&'a self, provider: &'a str, account: &'a str) -> BoxFuture<'a, Result<(), factory_agent::Error>> {
        Box::pin(async move {
            self.entered.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _open = self.gate.lock().await;
            Models::logout(&self.real, provider, account).await
        })
    }

    fn hold_accounts(&self, held: factory_agent::providers::models::Hold) {
        self.real.hold_accounts(held);
    }
}

/// A provider's first model, as the real providers list it.
fn first_model(provider: &str) -> factory_agent::Model {
    factory_agent::providers::models::default_providers()
        .into_iter()
        .find(|listed| listed.id == provider)
        .and_then(|listed| listed.models.into_iter().next())
        .expect("a model")
}

/// An API key account, as the sign-ins keep it.
fn key(id: &str, key: &str) -> serde_json::Value {
    serde_json::json!({"type": "api_key", "key": key, "factoryAccount": id})
}

/// A member owned by Ana, with `ben_adds` Ben adding providers too, on
/// the real providers with sign-outs held at a gate: Ana's two Anthropic
/// keys and her OpenRouter key, Ben's Anthropic key, each kept as theirs.
struct Leaving {
    org_claktory: Arc<Factory>,
    member: Arc<Factory>,
    registry: Registry,
    gate: Arc<tokio::sync::Mutex<()>>,
    entered: Arc<std::sync::atomic::AtomicUsize>,
    failing: Arc<Mutex<Option<String>>>,
    late: Arc<Mutex<Option<Late>>>,
    ana: Principal,
    ben: Principal,
    on_member: Scope,
    place: String,
}

impl Leaving {
    async fn new(ben_adds: bool) -> Leaving {
        let file = temp_dir().join("auth.json");
        let mut anthropic = key("ana1", "sk-ant-api03-ana-one-Rz5Kq8WmT2xLp7Vb");
        anthropic["factoryAccounts"] =
            serde_json::json!([key("ana2", "sk-ant-api03-ana-two-N4cHs9DjQ1wE6tYu"), key("ben1", "sk-ant-api03-ben-one-Xc4Lk8Wz3Pd6Tf1H")]);
        let signed_in = serde_json::json!({"anthropic": anthropic, "openrouter": key("anaor", "sk-or-v1-ana-Vb7Hn2Qm9Xc4Lk8Wz3Pd")});
        std::fs::write(&file, signed_in.to_string()).expect("auth.json");
        let registry = crate::accounts::registry_over(file, "http://127.0.0.1:9");
        let (gate, entered) = (Arc::new(tokio::sync::Mutex::new(())), Arc::new(std::sync::atomic::AtomicUsize::new(0)));
        let (org_claktory, org_endpoint, _) = claktory().await;
        let (failing, late) = (Arc::new(Mutex::new(None)), Arc::new(Mutex::new(None)));
        let gated =
            Gated { real: registry.clone(), gate: gate.clone(), entered: entered.clone(), failing: failing.clone(), late: late.clone() };
        let (member, member_endpoint) = on_models(Arc::new(gated)).await;
        let org = feed::found_for_tests(&org_claktory).expect("founded");
        let org_addresses = reached(&org_claktory).await;
        feed::join_for_tests(&member, org, org_endpoint, org_addresses.clone()).expect("joined");
        let directory = serde_json::json!({"name": "Urcompany", "places": [
            {"id": org_endpoint.hex(), "role": "org", "addresses": org_addresses},
            {"id": member_endpoint.hex(), "role": "member", "addresses": reached(&member).await}
        ]});
        feed::publish(&org_claktory, "directory", Scope::Everyone, directory).expect("published");
        let people = serde_json::json!({"people": [
            {"email": "ana@urcompany.com", "sub": "1", "name": "Ana Lima"},
            {"email": "ben@urcompany.com", "sub": "2", "name": "Ben Ode"}
        ]});
        feed::publish(&org_claktory, "people", Scope::Everyone, people).expect("published");
        let person = |email: &str| Principal::org_person(email, org).expect("a person");
        let leaving = Leaving {
            org_claktory,
            member,
            registry,
            gate,
            entered,
            failing,
            late,
            ana: person("ana@urcompany.com"),
            ben: person("ben@urcompany.com"),
            on_member: Scope::Place(Place::Claktory(member_endpoint)),
            place: format!("claktory:{}", member_endpoint.hex()),
        };
        let mut grants = vec![leaving.owner(&leaving.ana)];
        if ben_adds {
            grants.push(leaving.adds(&leaving.ben));
        }
        leaving.grants(&grants, "Ana Lima").await;
        let (ana, ben) = (leaving.ana.to_string(), leaving.ben.to_string());
        for (provider, account, by) in
            [("anthropic", "ana1", &ana), ("anthropic", "ana2", &ana), ("anthropic", "ben1", &ben), ("openrouter", "anaor", &ana)]
        {
            factoryd::sign_in_origins::signed_in_for_tests(&leaving.member, provider, account, by);
        }
        leaving
    }

    fn owner(&self, who: &Principal) -> serde_json::Value {
        serde_json::json!({"who": who.to_string(), "bundle": "owner", "place": self.place})
    }

    fn adds(&self, who: &Principal) -> serde_json::Value {
        serde_json::json!({"who": who.to_string(), "permission": "providers", "place": self.place})
    }

    /// Publishes `grants` for the member and waits until they're in force
    /// there, its owner named `owner` ("" for none).
    async fn grants(&self, grants: &[serde_json::Value], owner: &str) {
        feed::publish(&self.org_claktory, "grants", self.on_member.clone(), serde_json::json!({ "grants": grants })).expect("published");
        until(
            &self.member,
            |member| settings::org_here_for_tests(member).map(|here| here.owner_name),
            |name| name.as_deref().unwrap_or_default() == owner,
        )
        .await;
    }

    /// Of `accounts` (provider, account), those signed in to and held now.
    async fn held(&self, accounts: &[(&str, &str)]) -> Vec<String> {
        let mut held = Vec::new();
        for (provider, account) in accounts {
            if self.ids(provider).await.iter().any(|id| id == account) && self.registry.is_held(provider, account) {
                held.push((*account).to_owned());
            }
        }
        held
    }

    async fn ids(&self, provider: &str) -> Vec<String> {
        self.registry.accounts(provider).await.expect("accounts").into_iter().map(|account| account.id).collect()
    }

    /// Waits until the sign-outs begun reach `count`.
    async fn entered(&self, count: usize) {
        for _ in 0..200 {
            if self.entered.load(std::sync::atomic::Ordering::SeqCst) >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{count} sign-outs never began");
    }

    /// Whether a call to `provider` fails as signed out, finding no account
    /// to go as.
    async fn signed_out(&self, provider: &str) -> bool {
        let call = self.registry.stream_fn()(&first_model(provider), Default::default(), Default::default()).expect("a call");
        let said = call.result().await.and_then(|message| message.error_message).unwrap_or_default();
        said.contains("signed out")
    }
}

const EVERY: [(&str, &str); 6] = [
    ("anthropic", "ana1"),
    ("anthropic", "ana2"),
    ("anthropic", "ben1"),
    ("openrouter", "anaor"),
    ("anthropic", "old1"),
    ("openrouter", "benor"),
];

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_leaving_persons_sign_ins_serve_no_call_from_the_moment_their_grant_goes_until_theyre_signed_out() {
    let setup = Leaving::new(true).await;
    let registry = &setup.registry;
    // Signed in before origins were kept: it names no one, and isn't
    // listed by Settings yet.
    let old = factory_agent::credentials::Account::new(factory_agent::credentials::Credential::ApiKey {
        key: "sk-ant-api03-old-Lk8Wz3Pd6Tf1HXc4".to_owned(),
        extra: Default::default(),
    });
    let old = factory_agent::credentials::Account { id: "old1".to_owned(), ..old };
    let in_use = async || {
        let accounts = registry.accounts("anthropic").await.expect("accounts");
        accounts.into_iter().find(|account| account.in_use).map(|account| account.id)
    };
    assert_eq!(in_use().await.as_deref(), Some("ana1"), "Ana's first, while she may add providers");
    assert!(setup.held(&EVERY).await.is_empty());

    // Ben owns it now, and signing Ana out takes its time: her accounts,
    // and the one that names no one, serve nothing meanwhile, not even as
    // the last left.
    let slow = setup.gate.lock().await;
    registry.put_account("anthropic", old).await.expect("put");
    let ben_owns = [setup.owner(&setup.ben)];
    setup.grants(&ben_owns, "Ben Ode").await;
    assert_eq!(setup.held(&EVERY).await, ["ana1", "ana2", "anaor", "old1"], "held as the grants hold");
    assert_eq!(in_use().await.as_deref(), Some("ben1"), "the next call goes to Ben's");
    let auth = registry.get_auth(&first_model("anthropic")).await.expect("auth").expect("an account");
    assert_eq!(auth.auth.api_key.as_deref(), Some("sk-ant-api03-ben-one-Xc4Lk8Wz3Pd6Tf1H"));
    assert!(registry.get_auth(&first_model("openrouter")).await.expect("auth").is_none(), "only Ana's: no account");
    assert!(setup.signed_out("openrouter").await, "a call with only Ana's accounts has none");
    assert_eq!(setup.ids("anthropic").await.len(), 4, "still listed, to be signed out");

    // A Claktory starting now, its accounts held by nothing yet, works the
    // same out again from what it keeps.
    setup.entered(1).await;
    registry.hold_accounts(Default::default());
    factoryd::sign_in_origins::hold_at_start_for_tests(&setup.member);
    assert_eq!(setup.held(&EVERY).await, ["ana1", "ana2", "anaor", "old1"], "held again at start");

    // Signed out, they're let go: the one that named no one went as hers.
    drop(slow);
    for _ in 0..200 {
        if setup.ids("anthropic").await == ["ben1"] && setup.held(&EVERY).await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(setup.ids("anthropic").await, ["ben1"]);
    assert!(setup.held(&EVERY).await.is_empty(), "nothing held once they're out");
}

/// Grants changed again while a sign-out pass is still under way: a
/// sign-in of whoever leaves now is held at once, though the pass under
/// way didn't start for them and they held no `providers` as last kept,
/// and signed out after it (Diego's S2-A). Ben adds providers only as
/// the owner.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_change_during_a_sign_out_holds_whoever_leaves_now_at_once() {
    let setup = Leaving::new(false).await;
    let registry = &setup.registry;
    let slow = setup.gate.lock().await;
    let ben_owns = [setup.owner(&setup.ben)];
    setup.grants(&ben_owns, "Ben Ode").await;
    setup.entered(1).await;

    // Ben, owner now, signs in to OpenRouter while Ana's are still going.
    let benor = factory_agent::credentials::Account::new(factory_agent::credentials::Credential::ApiKey {
        key: "sk-or-v1-ben-Hn2Qm9Xc4Lk8Wz3PdVb7".to_owned(),
        extra: Default::default(),
    });
    registry.put_account("openrouter", factory_agent::credentials::Account { id: "benor".to_owned(), ..benor }).await.expect("put");
    factoryd::sign_in_origins::signed_in_for_tests(&setup.member, "openrouter", "benor", &setup.ben.to_string());
    assert_eq!(setup.held(&EVERY).await, ["ana1", "ana2", "anaor"]);
    let auth = registry.get_auth(&first_model("openrouter")).await.expect("auth").expect("Ben's");
    assert_eq!(auth.auth.api_key.as_deref(), Some("sk-or-v1-ben-Hn2Qm9Xc4Lk8Wz3PdVb7"));

    // No one owns it now: Ben's are held as soon as that holds.
    setup.grants(&[], "").await;
    assert_eq!(setup.held(&EVERY).await, ["ana1", "ana2", "ben1", "anaor", "benor"]);
    assert!(registry.get_auth(&first_model("openrouter")).await.expect("auth").is_none(), "nothing to go as");
    assert!(setup.signed_out("openrouter").await, "a call says signed out");

    // Once the sign-outs go through, all of them are out, Ben's too.
    drop(slow);
    for _ in 0..200 {
        if setup.ids("anthropic").await.is_empty() && setup.ids("openrouter").await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(setup.ids("anthropic").await.is_empty() && setup.ids("openrouter").await.is_empty());
    assert!(setup.held(&EVERY).await.is_empty(), "nothing held once they're out");
}

/// The grant back while a sign-out pass is under way: the person's
/// accounts are let go at once, and the pass signs out none it hadn't
/// reached (Diego's S2-B).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_grant_back_during_a_sign_out_lets_the_rest_stay() {
    let setup = Leaving::new(true).await;
    let slow = setup.gate.lock().await;
    let ben_owns = [setup.owner(&setup.ben)];
    setup.grants(&ben_owns, "Ben Ode").await;
    // The pass is signing out the first of Ana's three.
    setup.entered(1).await;
    assert_eq!(setup.held(&EVERY).await, ["ana1", "ana2", "anaor"]);

    // Ana owns it again.
    let ana_owns = [setup.owner(&setup.ana), setup.adds(&setup.ben)];
    setup.grants(&ana_owns, "Ana Lima").await;
    assert!(setup.held(&EVERY).await.is_empty(), "let go as soon as she holds it again");

    // The sign-out under way finishes; the pass then stops.
    drop(slow);
    let remaining = async || [setup.ids("anthropic").await, setup.ids("openrouter").await].concat().len();
    for _ in 0..200 {
        if remaining().await == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(remaining().await, 3, "only the one under way went");
    assert_eq!(setup.entered.load(std::sync::atomic::Ordering::SeqCst), 1, "no other sign-out began");
    assert!(setup.held(&EVERY).await.is_empty(), "the rest stay, in use");
    assert!(setup.ids("anthropic").await.contains(&"ben1".to_owned()));
}

/// The sign-ins can't be read while a change is handled: no account is
/// taken for gone for want of a read. Nothing is signed out, no origin
/// forgotten, nothing kept as applied, and every account leaving stays
/// held, Ana's and the one that names no one; the next apply, with the
/// sign-ins read, handles it (Diego's S2-C, Fugo).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_read_of_the_sign_ins_signs_out_nothing_and_lets_nothing_go() {
    let setup = Leaving::new(true).await;
    let old = factory_agent::credentials::Account::new(factory_agent::credentials::Credential::ApiKey {
        key: "sk-ant-api03-old-Lk8Wz3Pd6Tf1HXc4".to_owned(),
        extra: Default::default(),
    });
    setup.registry.put_account("anthropic", factory_agent::credentials::Account { id: "old1".to_owned(), ..old }).await.expect("put");
    let applied = factoryd::sign_in_origins::applied_for_tests(&setup.member);
    let anas = |member: &Factory| {
        let origins = factoryd::sign_in_origins::origins_for_tests(member);
        let ana = setup.ana.to_string();
        origins.into_iter().filter(|(_, _, by, _)| *by == ana).map(|(_, account, _, _)| account).collect::<Vec<_>>()
    };
    let before = anas(&setup.member);
    *setup.failing.lock().expect("lock") = Some("anthropic".to_owned());

    let ben_owns = [setup.owner(&setup.ben)];
    setup.grants(&ben_owns, "Ben Ode").await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(setup.held(&EVERY).await, ["ana1", "ana2", "anaor", "old1"], "all still held");
    assert_eq!(setup.entered.load(std::sync::atomic::Ordering::SeqCst), 0, "nothing signed out");
    assert_eq!(anas(&setup.member), before, "no origin forgotten");
    assert_eq!(factoryd::sign_in_origins::applied_for_tests(&setup.member), applied, "nothing kept as applied");

    // Read again, the next apply (Ana stays on, as a visitor) finishes it.
    *setup.failing.lock().expect("lock") = None;
    let visitor = serde_json::json!({"who": setup.ana.to_string(), "bundle": "visitor", "place": setup.place});
    setup.grants(&[setup.owner(&setup.ben), visitor], "Ben Ode").await;
    for _ in 0..200 {
        if setup.ids("anthropic").await == ["ben1"] && setup.ids("openrouter").await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(setup.ids("anthropic").await, ["ben1"]);
    assert!(setup.ids("openrouter").await.is_empty());
    assert!(setup.held(&EVERY).await.is_empty(), "nothing held once they're out");
    let ben = setup.ben.to_string();
    assert_eq!(factoryd::sign_in_origins::applied_for_tests(&setup.member), Some((ben.clone(), vec![ben])), "kept once done");
}

/// A sign-in of Ana's that finishes just as the pass reads the accounts,
/// its origin written after that read, isn't taken for gone: it's signed
/// out with her others, never forgotten and left in use (Diego's S2-D).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sign_in_that_finishes_as_a_pass_begins_is_signed_out_with_the_rest() {
    let setup = Leaving::new(true).await;
    let ana3 = factory_agent::credentials::Account::new(factory_agent::credentials::Credential::ApiKey {
        key: "sk-ant-api03-ana-three-Pd6Tf1HXc4Lk8Wz3".to_owned(),
        extra: Default::default(),
    });
    let account = factory_agent::credentials::Account { id: "ana3".to_owned(), ..ana3 };
    *setup.late.lock().expect("lock") =
        Some(Late { member: setup.member.clone(), provider: "anthropic".to_owned(), account, by: setup.ana.to_string() });

    let ben_owns = [setup.owner(&setup.ben)];
    setup.grants(&ben_owns, "Ben Ode").await;
    let gone_or_held = async || {
        let ids = setup.ids("anthropic").await;
        !ids.contains(&"ana3".to_owned()) || setup.registry.is_held("anthropic", "ana3")
    };
    for _ in 0..200 {
        if setup.ids("anthropic").await == ["ben1"] {
            break;
        }
        assert!(gone_or_held().await, "never left in use");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(setup.late.lock().expect("lock").is_none(), "signed in as the pass began");
    assert_eq!(setup.ids("anthropic").await, ["ben1"], "signed out with the rest");
    assert!(setup.ids("openrouter").await.is_empty());
    assert!(setup.held(&EVERY).await.is_empty());
}
