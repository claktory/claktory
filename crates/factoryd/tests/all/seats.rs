//! Extra seats (interface 12 §3) on the wire: the org Claktory holds a
//! seat out of its own models, hands it to the Claktory whose `seats`
//! document lists it, one copy at a time, and takes back only the same
//! account, refreshed at once.

use std::sync::{Arc, Mutex};

use claktory_account::protocol::{Ephemeral, seal_to};
use claktory_link::document::Scope;
use claktory_link::{Key, Place};
use factory_agent::credentials::{Account, Credential};
use factory_protocol::v1;
use factoryd::Factory;
use factoryd::feed;
use factoryd::models::Models;
use factoryd::seats::{ask_org_for_tests as ask, labels_for_tests};
use futures_util::future::BoxFuture;
use serde_json::{Value, json};

use crate::common::Scripted;
use crate::org_settings::{reached, until};
use crate::sign_in_origins::on_models;

/// Scripted models whose accounts carry credentials, which can be taken
/// out, and whose sign-ins refresh to new tokens each time.
struct Seated {
    scripted: Scripted,
    accounts: Mutex<Vec<Account>>,
    /// The refresh tokens refreshed, in order.
    refreshed: Mutex<Vec<String>>,
}

impl Seated {
    fn new(accounts: Vec<Account>) -> Arc<Seated> {
        Arc::new(Seated { scripted: Scripted::signed_in(), accounts: Mutex::new(accounts), refreshed: Mutex::default() })
    }

    fn ids(&self) -> Vec<String> {
        self.accounts.lock().expect("lock").iter().map(|account| account.id.clone()).collect()
    }
}

/// A subscription of the account `who`, with tokens numbered `n`.
fn subscription(who: &str, n: u32) -> Credential {
    Credential::Oauth {
        access: format!("access-{who}-{n}"),
        refresh: format!("refresh-{who}-{n}"),
        expires: 4_000_000_000_000,
        account_id: Some(who.to_owned()),
        extra: Default::default(),
    }
}

fn api_key(key: &str) -> Credential {
    Credential::ApiKey { key: key.to_owned(), extra: Default::default() }
}

fn account(id: &str, label: &str, credential: Credential) -> Account {
    let identity = match &credential {
        Credential::Oauth { account_id, .. } => account_id.clone().unwrap_or_default(),
        Credential::ApiKey { .. } => String::new(),
    };
    Account { id: id.to_owned(), label: label.to_owned(), identity, ..Account::new(credential) }
}

impl Models for Seated {
    fn list(&self) -> BoxFuture<'_, Vec<v1::Model>> {
        self.scripted.list()
    }

    fn providers(&self) -> BoxFuture<'_, Vec<v1::Provider>> {
        let accounts = self.accounts.lock().expect("lock").clone();
        Box::pin(async move {
            let mut providers = self.scripted.providers().await;
            providers[0].accounts = accounts
                .into_iter()
                .map(|account| v1::Account {
                    id: account.id,
                    label: account.label,
                    method_id: "oauth".into(),
                    can_sign_out: true,
                    ..Default::default()
                })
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
        Box::pin(async { Ok(()) })
    }

    fn logout<'a>(&'a self, _provider: &'a str, account: &'a str) -> BoxFuture<'a, Result<(), factory_agent::Error>> {
        self.accounts.lock().expect("lock").retain(|stored| stored.id != account);
        Box::pin(async { Ok(()) })
    }

    fn take_account<'a>(&'a self, _provider: &'a str, account: &'a str) -> BoxFuture<'a, Result<Option<Account>, factory_agent::Error>> {
        let mut accounts = self.accounts.lock().expect("lock");
        let taken = accounts.iter().position(|stored| stored.id == account).map(|position| accounts.remove(position));
        Box::pin(async move { Ok(taken) })
    }

    fn put_account<'a>(&'a self, _provider: &'a str, account: Account) -> BoxFuture<'a, Result<(), factory_agent::Error>> {
        self.accounts.lock().expect("lock").push(account);
        Box::pin(async { Ok(()) })
    }

    fn refresh_held<'a>(&'a self, _provider: &'a str, credential: Credential) -> BoxFuture<'a, Result<Credential, factory_agent::Error>> {
        let Credential::Oauth { refresh, account_id, .. } = credential else {
            return Box::pin(async { Err(factory_agent::Error::Other("not a sign-in".into())) });
        };
        let who = account_id.unwrap_or_else(|| who_from(&refresh));
        let mut refreshed = self.refreshed.lock().expect("lock");
        refreshed.push(refresh);
        let n = u32::try_from(refreshed.len()).expect("few");
        Box::pin(async move { Ok(subscription(&who, n)) })
    }

    fn identify_held<'a>(&'a self, _provider: &'a str, credential: &'a Credential) -> BoxFuture<'a, String> {
        let who = match credential {
            Credential::Oauth { account_id: Some(who), .. } => who.clone(),
            Credential::Oauth { access, .. } => who_from(access),
            Credential::ApiKey { .. } => String::new(),
        };
        Box::pin(async move { who })
    }
}

/// Who a token made by `subscription` (or the token server here) is for:
/// "access-team-3-0" and "refresh-team-3-0" are team-3's.
fn who_from(token: &str) -> String {
    let rest = token.strip_prefix("access-").or_else(|| token.strip_prefix("refresh-")).unwrap_or_default();
    rest.rsplit_once('-').map(|(who, _)| who.to_owned()).unwrap_or_default()
}

/// An org Claktory on `models` with two members, A and B, joined and
/// listed: (org, A, B), each with its endpoint.
async fn organization(models: Arc<Seated>) -> ((Arc<Factory>, Key), (Arc<Factory>, Key), (Arc<Factory>, Key)) {
    let (org_claktory, org_endpoint) = on_models(models).await;
    let (a, a_endpoint) = on_models(Seated::new(Vec::new())).await;
    let (b, b_endpoint) = on_models(Seated::new(Vec::new())).await;
    let org = feed::found_for_tests(&org_claktory).expect("founded");
    let org_addresses = reached(&org_claktory).await;
    feed::join_for_tests(&a, org, org_endpoint, org_addresses.clone()).expect("joined");
    feed::join_for_tests(&b, org, org_endpoint, org_addresses.clone()).expect("joined");
    let directory = json!({"name": "Urcompany", "places": [
        {"id": org_endpoint.hex(), "role": "org", "addresses": org_addresses},
        {"id": a_endpoint.hex(), "role": "member", "addresses": reached(&a).await},
        {"id": b_endpoint.hex(), "role": "member", "addresses": reached(&b).await}
    ]});
    feed::publish(&org_claktory, "directory", Scope::Everyone, directory).expect("published");
    ((org_claktory, org_endpoint), (a, a_endpoint), (b, b_endpoint))
}

/// The `seats` document for the Claktory at `to`, listing `seats`: (id,
/// label, kind).
fn assign(org: &Arc<Factory>, to: Key, seats: &[(&str, &str, &str)]) -> Result<u64, String> {
    let listed: Vec<Value> =
        seats.iter().map(|(id, label, kind)| json!({"id": id, "provider": "scripted", "label": label, "kind": kind})).collect();
    feed::publish(org, "seats", Scope::Place(Place::Claktory(to)), json!({ "seats": listed }))
}

/// A member asks to take seat `id`: the refusal's code, or the seat, opened.
async fn take(member: &Arc<Factory>, member_endpoint: Key, org_endpoint: Key, id: &str) -> Result<Value, String> {
    let key = Ephemeral::new();
    let (code, body) = ask(member, "seat.take", &json!({"id": id, "eph_pub": key.public_b64()})).await;
    if !code.is_empty() {
        return Err(code);
    }
    let sealed: Value = serde_json::from_slice(&body).expect("json");
    let (take_label, _) = labels_for_tests(&member_endpoint, &org_endpoint, id);
    let opened = key.open_sealed(sealed["sealed"].as_str().expect("sealed"), &take_label).expect("it opens with the take label");
    Ok(serde_json::from_slice(&opened).expect("a seat"))
}

/// A member hands seat `id` back as `seat` (a carried account): the
/// refusal's code, "" when it's taken.
async fn hand_back(member: &Arc<Factory>, member_endpoint: Key, org_endpoint: Key, id: &str, seat: &Value) -> String {
    let (code, body) = ask(member, "seat.return_key", &json!({"id": id})).await;
    if !code.is_empty() {
        return code;
    }
    let eph_pub: Value = serde_json::from_slice(&body).expect("json");
    let eph_pub = claktory_account::protocol::unb64_32(eph_pub["eph_pub"].as_str().expect("a key")).expect("32 bytes");
    let (_, return_label) = labels_for_tests(&member_endpoint, &org_endpoint, id);
    let sealed = seal_to(&serde_json::to_vec(seat).expect("json"), &eph_pub, &return_label).expect("sealed");
    ask(member, "seat.return", &json!({"id": id, "sealed": sealed})).await.0
}

fn refresh_of(seat: &Value) -> &str {
    seat["credential"]["refresh"].as_str().unwrap_or_default()
}

/// Where the seat is, by `org_seats`: (out_to, taken, unreturned).
fn state(org: &Arc<Factory>) -> (String, bool, bool) {
    let seats = factoryd::seats::org::seats(org).expect("seats");
    let (_, _, _, _, out_to, taken, unreturned) = seats.into_iter().next().expect("one seat");
    (out_to, taken, unreturned)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_seat_moves_out_and_back_one_copy_at_a_time_and_only_the_same_account_comes_back() {
    let models = Seated::new(vec![account("s1", "team-3@urcompany.com", subscription("team-3", 0))]);
    let ((org, org_endpoint), (a, a_endpoint), (b, b_endpoint)) = organization(models.clone()).await;

    // Held for the organization: out of the org Claktory's own accounts.
    let id = factoryd::seats::org::hold(&org, "scripted", "s1").await.expect("held");
    assert!(models.ids().is_empty(), "taken out of the sign-ins");
    let accounts = until(&org, |org| factoryd::sign_in_origins::shown_for_tests(org), |shown| shown.is_empty()).await;
    assert!(accounts.is_empty(), "the org Claktory's models don't have it");
    assert_eq!(state(&org), (String::new(), false, false));

    // Not listed for A yet, and an id no one has: the same refusal.
    assert_eq!(take(&a, a_endpoint, org_endpoint, &id).await.err().as_deref(), Some("not_granted"));
    let unknown = factoryd::seats::new_id_for_tests();
    assert_eq!(take(&a, a_endpoint, org_endpoint, &unknown).await.err().as_deref(), Some("not_granted"));

    // Assigned to A; never in two places' documents at once.
    assign(&org, a_endpoint, &[(&id, "team-3@urcompany.com", "subscription")]).expect("assigned");
    let twice = assign(&org, b_endpoint, &[(&id, "team-3@urcompany.com", "subscription")]).expect_err("refused");
    assert!(twice.contains("another Claktory"), "{twice}");
    assert!(assign(&org, b_endpoint, &[(&unknown, "x", "subscription")]).is_err(), "only a seat it holds");

    // A takes it, and again before saying it arrived: the same copy.
    let seat = take(&a, a_endpoint, org_endpoint, &id).await.expect("taken");
    assert_eq!(refresh_of(&seat), "refresh-team-3-0");
    assert_eq!(take(&a, a_endpoint, org_endpoint, &id).await.expect("again"), seat);
    assert_eq!(state(&org), (a_endpoint.hex(), false, false));

    // Reassigned to B without coming back: B is refused while it's out to A.
    assign(&org, a_endpoint, &[]).expect("taken back");
    assign(&org, b_endpoint, &[(&id, "team-3@urcompany.com", "subscription")]).expect("assigned");
    assert_eq!(take(&b, b_endpoint, org_endpoint, &id).await.err().as_deref(), Some("not_granted"));
    assert_eq!(hand_back(&b, b_endpoint, org_endpoint, &id, &seat).await, "not_granted", "nor hands it back");

    // A says it arrived: the copy here is gone, and A can't take it again.
    assert_eq!(ask(&a, "seat.taken", &json!({"id": id})).await.0, "");
    assert_eq!(take(&a, a_endpoint, org_endpoint, &id).await.err().as_deref(), Some("not_granted"));
    assert_eq!(state(&org), (a_endpoint.hex(), true, false));
    factoryd::seats::org::forget_calls_for_tests(&org);

    // A hands it back: refreshed at once, so A's copy is spent.
    assert_eq!(hand_back(&a, a_endpoint, org_endpoint, &id, &seat).await, "");
    assert_eq!(*models.refreshed.lock().expect("lock"), ["refresh-team-3-0"]);
    assert_eq!(state(&org), (String::new(), false, false));
    // Sent again, its answer lost: done, and nothing overwritten.
    assert_eq!(hand_back(&a, a_endpoint, org_endpoint, &id, &seat).await, "");
    assert_eq!(models.refreshed.lock().expect("lock").len(), 1);

    // B takes it now, with the tokens it was refreshed to.
    let seat = take(&b, b_endpoint, org_endpoint, &id).await.expect("taken");
    assert_eq!(refresh_of(&seat), "refresh-team-3-1");
    assert_eq!(ask(&b, "seat.taken", &json!({"id": id})).await.0, "");

    // Another account handed back is refused: the seat stays out, marked
    // not returned, and the admin is told.
    let mut other = seat.clone();
    other["credential"] = serde_json::to_value(subscription("eve", 7)).expect("json");
    assert_eq!(hand_back(&b, b_endpoint, org_endpoint, &id, &other).await, "wrong_account");
    assert_eq!(state(&org), (b_endpoint.hex(), true, true));
    let alerts = until(&org, |org| factoryd::vault::org_share::alerts_for_tests(org), |alerts| !alerts.is_empty()).await;
    assert!(alerts.iter().any(|alert| alert.contains("returned a different account")), "{alerts:?}");
    // The right one still comes back.
    assert_eq!(hand_back(&b, b_endpoint, org_endpoint, &id, &seat).await, "");
    assert_eq!(state(&org), (String::new(), false, false));

    // Nothing of a credential in the org Claktory's database.
    let home = org.home().root().to_path_buf();
    for file in ["factory.db", "factory.db-wal"] {
        let bytes = std::fs::read(home.join(file)).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("refresh-team-3") && !text.contains("access-team-3"), "a token in {file}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sign_in_that_never_rotates_is_a_key_back_byte_for_byte_and_nothing_of_a_claktorys_own_rides_along() {
    // As OpenRouter's: a sign-in with no refresh token, whose refresh hands
    // back what it's given.
    let unrotating = Credential::Oauth {
        access: "or-key-0001".into(),
        refresh: String::new(),
        expires: u64::MAX,
        account_id: None,
        extra: Default::default(),
    };
    let models = Seated::new(vec![account("o1", "Team router", unrotating)]);
    let ((org, org_endpoint), (a, a_endpoint), _) = organization(models.clone()).await;
    let id = factoryd::seats::org::hold(&org, "scripted", "o1").await.expect("held, as a key");
    assert!(assign(&org, a_endpoint, &[(&id, "Team router", "subscription")]).is_err(), "it's a key-like seat");
    assign(&org, a_endpoint, &[(&id, "Team router", "api_key")]).expect("assigned");
    let seat = take(&a, a_endpoint, org_endpoint, &id).await.expect("taken");
    assert_eq!(ask(&a, "seat.taken", &json!({"id": id})).await.0, "");

    let mut planted = seat.clone();
    planted["credential"]["factoryAccounts"] = json!([{"type": "api_key", "key": "sk-a-owned"}]);
    let mut other = planted.clone();
    other["credential"]["access"] = json!("or-key-0002");
    assert_eq!(hand_back(&a, a_endpoint, org_endpoint, &id, &other).await, "wrong_account");
    assert_eq!(hand_back(&a, a_endpoint, org_endpoint, &id, &planted).await, "");
    assert!(models.refreshed.lock().expect("lock").is_empty(), "nothing to rotate");
    factoryd::seats::org::forget_calls_for_tests(&org);
    assert_eq!(take(&a, a_endpoint, org_endpoint, &id).await.expect("taken again"), seat, "cleaned");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_subscription_the_provider_doesnt_name_isnt_held() {
    let unnamed = Credential::Oauth {
        access: "access-x".into(),
        refresh: "refresh-x".into(),
        expires: 4_000_000_000_000,
        account_id: None,
        extra: Default::default(),
    };
    let models = Seated::new(vec![account("s1", "someone", unnamed)]);
    let ((org, _), _, _) = organization(models.clone()).await;
    let refused = factoryd::seats::org::hold(&org, "scripted", "s1").await.expect_err("refused");
    assert!(refused.contains("didn't say who"), "{refused}");
    assert_eq!(models.ids(), ["s1"], "put back in the sign-ins");
    assert!(factoryd::seats::org::seats(&org).expect("seats").is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_api_key_seat_comes_back_only_as_the_same_key_and_a_claktory_asks_a_few_times_a_minute() {
    let models = Seated::new(vec![account("k1", "Team key", api_key("sk-team-0001"))]);
    let ((org, org_endpoint), (a, a_endpoint), _) = organization(models.clone()).await;
    let id = factoryd::seats::org::hold(&org, "scripted", "k1").await.expect("held");
    assign(&org, a_endpoint, &[(&id, "Team key", "api_key")]).expect("assigned");
    assert!(assign(&org, a_endpoint, &[(&id, "Team key", "subscription")]).is_err(), "as it's held");
    let seat = take(&a, a_endpoint, org_endpoint, &id).await.expect("taken");
    assert_eq!(seat["credential"]["key"], "sk-team-0001");
    assert_eq!(ask(&a, "seat.taken", &json!({"id": id})).await.0, "");

    let mut other = seat.clone();
    other["credential"]["key"] = json!("sk-team-0002");
    assert_eq!(hand_back(&a, a_endpoint, org_endpoint, &id, &other).await, "wrong_account");
    // The same key with things planted beside it (SB-1): only the key
    // comes back, with the label, email and identity it was taken in with.
    let mut planted = seat.clone();
    planted["credential"]["factoryAccounts"] = json!([{"type": "api_key", "key": "sk-a-owned", "factoryAccount": "x1"}]);
    planted["credential"]["factoryExhaustedUntil"] = json!(4_000_000_000_000u64);
    planted["label"] = json!("Eve's key");
    planted["identity"] = json!("key:planted");
    assert_eq!(hand_back(&a, a_endpoint, org_endpoint, &id, &planted).await, "");
    assert!(models.refreshed.lock().expect("lock").is_empty(), "a key isn't refreshed");
    factoryd::seats::org::forget_calls_for_tests(&org);
    let again = take(&a, a_endpoint, org_endpoint, &id).await.expect("taken again");
    assert_eq!(again, seat, "as it was taken in, nothing planted");
    assert_eq!(ask(&a, "seat.taken", &json!({"id": id})).await.0, "");
    assert_eq!(hand_back(&a, a_endpoint, org_endpoint, &id, &seat).await, "");

    factoryd::seats::org::forget_calls_for_tests(&org);
    let mut codes = Vec::new();
    for _ in 0..11 {
        codes.push(ask(&a, "seat.taken", &json!({"id": id})).await.0);
    }
    assert_eq!(codes[..10], vec!["not_granted".to_owned(); 10], "back here, so nothing to say it arrived");
    assert_eq!(codes[10], "rate_limited");
}

/// A member on the real providers (none answering), so its sign-ins are
/// kept as Claktory keeps them: in its vault, once it's made.
async fn on_real_models() -> (Arc<Factory>, Key) {
    let file = crate::common::temp_dir().join("auth.json");
    on_models(Arc::new(crate::accounts::registry_over(file, "http://127.0.0.1:9"))).await
}

/// An org Claktory on `models` holding `account` of `provider` as a seat,
/// and a member on `member_models`, joined and listed: (org, member, the
/// member's endpoint, the seat's id).
async fn org_and_member(
    models: Arc<Seated>,
    member_models: Arc<dyn Models>,
    provider: &str,
    account: &str,
) -> (Arc<Factory>, Arc<Factory>, Key, String) {
    let (org, org_endpoint) = on_models(models).await;
    let (a, a_endpoint) = on_models(member_models).await;
    let org_key = feed::found_for_tests(&org).expect("founded");
    let org_addresses = reached(&org).await;
    feed::join_for_tests(&a, org_key, org_endpoint, org_addresses.clone()).expect("joined");
    let directory = json!({"name": "Urcompany", "places": [
        {"id": org_endpoint.hex(), "role": "org", "addresses": org_addresses},
        {"id": a_endpoint.hex(), "role": "member", "addresses": reached(&a).await}
    ]});
    feed::publish(&org, "directory", Scope::Everyone, directory).expect("published");
    let id = factoryd::seats::org::hold(&org, provider, account).await.expect("held");
    (org, a, a_endpoint, id)
}

/// Assigns seat `id` of `provider` to the member at `to`, its settings
/// allowing the provider, and waits until the member holds it: the account
/// id it's used as.
async fn assigned_and_held(org: &Arc<Factory>, member: &Arc<Factory>, to: Key, id: &str, provider: &str) -> String {
    let on = Scope::Place(Place::Claktory(to));
    feed::publish(org, "settings", on.clone(), json!({"providers": {"kinds": [provider]}})).expect("published");
    let listed = json!({"seats": [{"id": id, "provider": provider, "label": "team@urcompany.com", "kind": "subscription"}]});
    feed::publish(org, "seats", on, listed).expect("assigned");
    let seats = synced(member, |seats| seats.iter().any(|(seat, _, _, state)| seat == id && state == "held")).await;
    seats[0].2.clone()
}

/// What the member keeps of its sign-ins where it could be read: `auth.json`
/// and the vault's outline of them, as text.
fn sign_ins_on_disk(member: &Arc<Factory>) -> String {
    let home = member.home().root().to_path_buf();
    [member.home().auth_path(), home.join("vault/sign-ins.json")]
        .iter()
        .map(|file| String::from_utf8_lossy(&std::fs::read(file).unwrap_or_default()).into_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Passes over the member's seats until they're as `check` wants.
async fn synced(
    member: &Arc<Factory>,
    check: impl Fn(&[(String, String, String, String)]) -> bool,
) -> Vec<(String, String, String, String)> {
    for _ in 0..200 {
        factoryd::seats::member::sync_for_tests(member).await;
        let seats = factoryd::seats::member::seats(member);
        if check(&seats) {
            return seats;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the seats never came as wanted: {:?}", factoryd::seats::member::seats(member));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_uses_an_assigned_seat_kept_only_in_its_vault_and_hands_it_back_when_its_taken_off() {
    let models = Seated::new(vec![account("s1", "team-3@urcompany.com", subscription("team-3", 0))]);
    let (org, org_endpoint) = on_models(models.clone()).await;
    let (a, a_endpoint) = on_real_models().await;
    let org_key = feed::found_for_tests(&org).expect("founded");
    let org_addresses = reached(&org).await;
    feed::join_for_tests(&a, org_key, org_endpoint, org_addresses.clone()).expect("joined");
    let directory = json!({"name": "Urcompany", "places": [
        {"id": org_endpoint.hex(), "role": "org", "addresses": org_addresses},
        {"id": a_endpoint.hex(), "role": "member", "addresses": reached(&a).await}
    ]});
    feed::publish(&org, "directory", Scope::Everyone, directory).expect("published");
    let id = factoryd::seats::org::hold(&org, "anthropic", "s1").await.expect("held");
    let hidden = |factory: &Factory| factoryd::seats::member::shown_to_agents_for_tests(factory, "say refresh-team-3-0");
    assert!(hidden(&org).contains("[secret Anthropic seat/refresh token]"), "held, hidden: {}", hidden(&org));

    // Taken, used as an Anthropic account, assigned by Urcompany.
    let on_a = Scope::Place(Place::Claktory(a_endpoint));
    let listed = json!({"seats": [{"id": id, "provider": "anthropic", "label": "team-3@urcompany.com", "kind": "subscription"}]});
    feed::publish(&org, "settings", on_a.clone(), json!({"providers": {"kinds": ["anthropic"], "org_email_only": true}}))
        .expect("published");
    feed::publish(&org, "seats", on_a.clone(), listed.clone()).expect("assigned");
    let seats = synced(&a, |seats| seats.iter().any(|(seat, _, _, state)| *seat == id && state == "held")).await;
    let account = seats[0].2.clone();
    let shown = until(
        &a,
        |a| factoryd::sign_in_origins::shown_for_tests(a),
        |shown| shown.iter().any(|(provider, known, _, _)| provider == "anthropic" && *known == account),
    )
    .await;
    let seat = shown.iter().find(|(_, known, _, _)| *known == account).expect("shown");
    assert_eq!((seat.2.as_str(), seat.3), ("Urcompany", true), "assigned by the organization");
    let (providers, _) = feed::settings::providers_for_tests(&a);
    let held_back = providers.iter().find(|(provider, _)| provider == "anthropic").map(|(_, why)| why.clone()).unwrap_or_default();
    assert_eq!(held_back, "", "org_email_only doesn't hold a seat back");
    assert_eq!(state(&org), (a_endpoint.hex(), true, false), "taken, and said to have arrived");
    assert!(hidden(&a).contains("[secret Anthropic seat/refresh token]"), "taken, hidden: {}", hidden(&a));

    // Kept only in the vault: never in auth.json nor the sign-ins' outline,
    // however the sign-ins are kept again (a seat moved first, here).
    a.move_account("anthropic", &account, 0).await.expect("moved");
    let home = a.home().root().to_path_buf();
    for file in [a.home().auth_path(), home.join("vault/sign-ins.json"), home.join("factory.db")] {
        let text = String::from_utf8_lossy(&std::fs::read(&file).unwrap_or_default()).into_owned();
        assert!(!text.contains("refresh-team-3") && !text.contains("access-team-3"), "the seat in {}", file.display());
    }
    let outline = std::fs::read_to_string(home.join("vault/sign-ins.json")).expect("the sign-ins are in the vault");
    assert!(!outline.contains(&account), "the seat isn't one of the sign-ins kept: {outline}");

    // Nobody here signs it out or renames it, and signing out of all of
    // Anthropic leaves it.
    let refused = a.sign_out("anthropic", &account).await.expect_err("refused");
    assert!(refused.to_string().contains("assigned"), "{refused}");
    assert!(a.update_account("anthropic", &account, Some("mine"), false).await.is_err());
    a.sign_out("anthropic", "").await.expect("signed out of the rest");
    assert!(factoryd::seats::member::seats(&a).iter().any(|(_, _, known, state)| *known == account && state == "held"));

    // Taken off A's document: out of use at once, then handed back.
    feed::publish(&org, "seats", on_a.clone(), json!({"seats": []})).expect("taken back");
    synced(&a, <[_]>::is_empty).await;
    assert_eq!(state(&org), (String::new(), false, false), "back with the org Claktory");
    assert_eq!(*models.refreshed.lock().expect("lock"), ["refresh-team-3-0"], "refreshed as it came back");
    let shown =
        until(&a, |a| factoryd::sign_in_origins::shown_for_tests(a), |shown| !shown.iter().any(|(_, known, _, _)| *known == account)).await;
    assert!(shown.iter().all(|(_, known, _, _)| *known != account));

    // Assigned again, but of a provider the place's settings don't allow:
    // not taken.
    feed::publish(&org, "settings", on_a.clone(), json!({"providers": {"kinds": ["openai-codex"]}})).expect("published");
    feed::publish(&org, "seats", on_a, listed).expect("assigned");
    let held_back = |a: &Arc<Factory>| {
        let (providers, _) = feed::settings::providers_for_tests(a);
        providers.into_iter().find(|(provider, _)| provider == "anthropic").map(|(_, why)| why).unwrap_or_default()
    };
    until(&a, held_back, |why| why.contains("doesn't allow")).await;
    for _ in 0..5 {
        factoryd::seats::member::sync_for_tests(&a).await;
    }
    assert!(factoryd::seats::member::seats(&a).is_empty(), "a provider the settings don't allow");
    assert_eq!(state(&org), (String::new(), false, false));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_seat_forgotten_while_the_sign_ins_are_being_kept_is_never_kept_as_one_of_them() {
    let models = Seated::new(vec![account("s1", "team-3@urcompany.com", subscription("team-3", 0))]);
    let file = crate::common::temp_dir().join("auth.json");
    let member: Arc<dyn Models> = Arc::new(crate::accounts::registry_over(file, "http://127.0.0.1:9"));
    let (org, a, a_endpoint, id) = org_and_member(models, member.clone(), "anthropic", "s1").await;
    let own = account("own1", "me@example.com", subscription("me", 0));
    member.put_account("anthropic", own).await.expect("the person's own sign-in");
    let seat = assigned_and_held(&org, &a, a_endpoint, &id, "anthropic").await;
    assert!(seat.starts_with("seat-"), "a seat's account is marked as one: {seat}");

    // The seat goes between the sign-ins' load and their write (a writer
    // that didn't wait for it): the person's change is kept, the seat isn't.
    factoryd::seats::member::forget_at_write_for_tests(&a, &id);
    a.update_account("anthropic", "own1", Some("Mine"), false).await.expect("renamed");
    assert!(factoryd::seats::member::seats(&a).is_empty(), "forgotten");
    let on_disk = sign_ins_on_disk(&a);
    assert!(on_disk.contains("Mine"), "the person's change is kept: {on_disk}");
    assert!(!on_disk.contains(&seat) && !on_disk.contains("team-3"), "the seat isn't one of the sign-ins: {on_disk}");
    let accounts = factoryd::sign_in_origins::shown_for_tests(&a);
    assert!(accounts.iter().all(|(_, known, _, _)| *known != seat), "nor listed: {accounts:?}");
}

/// xAI's token endpoint, on this computer, answering a refresh only once
/// `release` is told, with tokens a step on: its address, and told when a
/// refresh comes in.
async fn token_server(release: Arc<tokio::sync::Notify>) -> (String, Arc<tokio::sync::Notify>) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("addr"));
    let arrived = Arc::new(tokio::sync::Notify::new());
    let told = arrived.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { return };
            let (release, told) = (release.clone(), told.clone());
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buffer = [0u8; 4096];
                loop {
                    let Ok(read) = socket.read(&mut buffer).await else { return };
                    if read == 0 {
                        return;
                    }
                    raw.extend_from_slice(&buffer[..read]);
                    let text = String::from_utf8_lossy(&raw).into_owned();
                    let Some(end) = text.find("\r\n\r\n") else { continue };
                    let length = text[..end]
                        .lines()
                        .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|value| value.trim().to_owned()))
                        .and_then(|value| value.parse::<usize>().ok())
                        .unwrap_or(0);
                    if raw.len() >= end + 4 + length {
                        break;
                    }
                }
                told.notify_one();
                release.notified().await;
                let body = json!({"access_token": "access-team-g-9", "refresh_token": "refresh-team-g-9", "expires_in": 3600}).to_string();
                let answer = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(answer.as_bytes()).await;
            });
        }
    });
    (url, arrived)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_seat_taken_off_during_a_refresh_goes_back_with_the_refreshed_tokens_and_stays_out_of_the_sign_ins() {
    // Grok's sign-in, due a refresh: taken by the member, refreshed there.
    let due = Credential::Oauth {
        access: "access-team-g-0".into(),
        refresh: "refresh-team-g-0".into(),
        expires: 0,
        account_id: Some("team-g".into()),
        extra: Default::default(),
    };
    let models = Seated::new(vec![account("g1", "team-g@urcompany.com", due)]);
    let release = Arc::new(tokio::sync::Notify::new());
    let (url, arrived) = token_server(release.clone()).await;
    let registry = crate::accounts::registry_over(crate::common::temp_dir().join("auth.json"), &url);
    let (org, a, a_endpoint, id) = org_and_member(models.clone(), Arc::new(registry.clone()), "grok", "g1").await;
    let seat = assigned_and_held(&org, &a, a_endpoint, &id, "grok").await;

    // A call refreshes it, and the provider takes its time.
    let model = factory_agent::providers::models::default_providers()
        .into_iter()
        .find(|provider| provider.id == "grok")
        .and_then(|provider| provider.models.into_iter().next())
        .expect("a Grok model");
    let calling = registry.clone();
    let call = tokio::spawn(async move { calling.get_auth(&model).await.map(|auth| auth.is_some()) });
    arrived.notified().await;

    // Taken off meanwhile: it waits for the refresh rather than handing
    // back the tokens the refresh is retiring.
    let on_a = Scope::Place(Place::Claktory(a_endpoint));
    feed::publish(&org, "seats", on_a.clone(), json!({"seats": []})).expect("taken back");
    let listed = |a: &Arc<Factory>| feed::document_for_tests(a, "seats", &on_a).map(|seats| seats["seats"].as_array().map_or(0, Vec::len));
    until(&a, listed, |listed| *listed == Some(0)).await;
    let member = a.clone();
    let going = tokio::spawn(async move { factoryd::seats::member::sync_for_tests(&member).await });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!going.is_finished(), "it waits for the refresh under way");
    release.notify_one();
    assert!(call.await.expect("the call").expect("its auth"), "the call had its refreshed sign-in");
    going.await.expect("handed back");
    synced(&a, <[_]>::is_empty).await;

    // The org Claktory took the refreshed copy, which it refreshes in turn.
    assert_eq!(*models.refreshed.lock().expect("lock"), ["refresh-team-g-9"], "the latest copy came back");
    assert_eq!(state(&org), (String::new(), false, false));
    let on_disk = sign_ins_on_disk(&a);
    assert!(!on_disk.contains(&seat) && !on_disk.contains("team-g"), "the seat isn't one of the sign-ins: {on_disk}");
    assert!(registry.accounts("grok").await.expect("accounts").is_empty(), "nor listed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_seat_stays_in_use_through_an_owner_change_and_is_never_held() {
    let models = Seated::new(vec![account("s1", "team-3@urcompany.com", subscription("team-3", 0))]);
    let registry = crate::accounts::registry_over(crate::common::temp_dir().join("auth.json"), "http://127.0.0.1:9");
    let (org, a, a_endpoint, id) = org_and_member(models, Arc::new(registry.clone()), "anthropic", "s1").await;
    let seat = assigned_and_held(&org, &a, a_endpoint, &id, "anthropic").await;
    let org_key = feed::membership(&a).expect("a member").org;
    let people = json!({"people": [
        {"email": "ana@urcompany.com", "sub": "1", "name": "Ana Lima"},
        {"email": "ben@urcompany.com", "sub": "2", "name": "Ben Ode"}
    ]});
    feed::publish(&org, "people", Scope::Everyone, people).expect("published");
    let on_a = Scope::Place(Place::Claktory(a_endpoint));
    let owned_by = |email: &str| {
        let who = claktory_link::Principal::org_person(email, org_key).expect("a person").to_string();
        json!({"grants": [{"who": who, "bundle": "owner", "place": format!("claktory:{}", a_endpoint.hex())}]})
    };
    let owner = |a: &Arc<Factory>| feed::settings::org_here_for_tests(a).map(|here| here.owner_name);
    feed::publish(&org, "grants", on_a.clone(), owned_by("ana@urcompany.com")).expect("published");
    until(&a, owner, |name| name.as_deref() == Some("Ana Lima")).await;

    // Ben owns it now: Ana's sign-ins go, the organization's seat stays,
    // in use, held at no point.
    feed::publish(&org, "grants", on_a, owned_by("ben@urcompany.com")).expect("published");
    until(&a, owner, |name| name.as_deref() == Some("Ben Ode")).await;
    for _ in 0..10 {
        assert!(!registry.is_held("anthropic", &seat), "never held: {:?}", registry.held_accounts());
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let listed = registry.accounts("anthropic").await.expect("accounts");
    assert!(listed.iter().any(|account| account.id == seat && account.in_use), "the seat serves calls still: {listed:?}");
    assert!(factoryd::seats::member::seats(&a).iter().any(|(_, _, known, state)| *known == seat && state == "held"));
    let origin = factoryd::sign_in_origins::origins_for_tests(&a).into_iter().find(|(_, known, _, _)| *known == seat);
    let by = claktory_link::Principal::Organization(org_key).to_string();
    assert_eq!(origin.map(|(_, _, who, kind)| (who, kind)), Some((by, "assigned".to_owned())), "still the organization's, no one's own");
}
