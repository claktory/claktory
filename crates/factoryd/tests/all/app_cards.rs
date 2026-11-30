//! B22: Rivet installs or updates an app, undoes a change to one's access,
//! and gives one its secret, each only through a card the person approves
//! (`factoryd::card_actions::apps`). An install is bound to the file shown:
//! one swapped since, or an installed app changed since, installs nothing.
//! A secret is a vault secret given to the app, never copied, or one the
//! person types on the card, which is never held for Undo, kept in a card
//! or written anywhere but the vault.

use ed25519_dalek::SigningKey;
use serde_json::json;

use crate::app_access::{call, charts};
use crate::apps::clapp;
use crate::common::{View, apply_request, home, temp_dir};
use crate::rivet_cards::{answer, cards, told};
use factory_protocol::v1::{self, client_message::Body as Request, server_message::Body};

const HOST: &str = "api.weather.example";

fn weather(version: &str, hosts: &[&str]) -> String {
    let hosts: Vec<String> = hosts.iter().map(|host| format!("\"{host}\"")).collect();
    format!(
        r#"
id = "weather"
name = "Weather"
version = "{version}"
world = "claktory:app@1"
publisher = "Sky Co"
hosts = [{}]

[[secrets]]
name = "api_key"
label = "API key"
description = "From your weather.example account."

[[scopes]]
id = "read"
label = "Read the forecast"
tools = ["weather_now"]

[[tools]]
name = "weather_now"
description = "The weather now."
"#,
        hosts.join(", ")
    )
}

fn bundle(version: &str, hosts: &[&str]) -> Vec<u8> {
    clapp(&weather(version, hosts), b"\0asm\x01\0\0\0 weather", &SigningKey::from_bytes(&[23; 32]))
}

fn sha_of(said: &str) -> String {
    let at = said.find("sha256: ").expect("a sha256") + "sha256: ".len();
    said[at..at + 64].to_owned()
}

fn installed(view: &View, id: &str) -> Option<v1::AppInfo> {
    view.workspace.apps.iter().find(|app| app.id == id).cloned()
}

/// The latest card, and its seq.
fn last(view: &View) -> (u64, v1::AskPerson) {
    cards(view).pop().expect("a card")
}

fn refusal(reply: Body) -> String {
    match reply {
        Body::Error(error) => error.message,
        other => panic!("not refused: {other:?}"),
    }
}

fn card_at(view: &View, seq: u64) -> v1::AskPerson {
    cards(view).into_iter().find(|(at, _)| *at == seq).expect("the card").1
}

#[tokio::test(flavor = "multi_thread")]
async fn rivet_installs_and_updates_an_app_only_as_the_card_showed_it() {
    let dir = temp_dir();
    let (mut client, mut view, _factory, _stand, _tools) = charts(&dir).await;
    let file = dir.join("weather.clapp");
    std::fs::write(&file, bundle("1.0.0", &[HOST])).expect("written");
    let path = file.to_string_lossy().to_string();

    // Looking writes nothing.
    let said = call(&mut client, &mut view, "apps_inspect", &json!({"path": path})).await;
    assert!(said.starts_with("Weather 1.0.0 (app \"weather\") by Sky Co, signed by its developer's key"), "{said}");
    assert!(said.contains(&format!("Internet: it can reach {HOST}.")), "{said}");
    assert!(said.contains("Its setup asks for a secret, api_key: API key."), "{said}");
    let sha = sha_of(&said);
    assert!(installed(&view, "weather").is_none());
    assert!(!home(&dir).root().join("apps").join("weather").exists(), "nothing written");

    // Asked only for the file it looked at.
    let wrong = "0".repeat(64);
    let said =
        call(&mut client, &mut view, "apps_install", &json!({"path": path, "sha256": wrong, "reason": "Matt wants forecasts."})).await;
    assert!(said.contains("look at it again with apps_inspect. Nothing was asked."), "{said}");
    let said = call(&mut client, &mut view, "apps_install", &json!({"path": path, "sha256": sha, "reason": "Matt wants forecasts."})).await;
    assert!(said.starts_with("Asked "), "{said}");
    let (seq, card) = last(&view);
    assert_eq!(card.title, "Install Weather 1.0.0");
    assert!(
        card.action_description.contains("Once installed, it runs with nothing to read and no agents using it."),
        "{}",
        card.action_description
    );
    assert_eq!(card.action_reason, "Matt wants forecasts.");
    let shown = card.app_install.clone().expect("the install card");
    let permissions = shown.permissions.clone().expect("what it can reach");
    assert_eq!(
        (permissions.name.as_str(), permissions.sha256.as_str(), permissions.hosts.clone()),
        ("Weather", sha.as_str(), vec![HOST.to_owned()])
    );
    assert!(!shown.update);
    assert!(shown.source.ends_with("weather.clapp"), "{}", shown.source);

    // Swapped for another file meanwhile: approved, nothing is installed.
    std::fs::write(&file, bundle("1.0.1", &[HOST])).expect("written");
    apply_request(&mut client, &mut view, answer(seq, false)).await;
    let said = told(&mut client, &mut view, "couldn't be done").await;
    assert!(said.contains("Weather's file changed after this was asked, so nothing was installed."), "{said}");
    assert!(card_at(&view, seq).action_error.contains("Weather's file changed"), "{:?}", card_at(&view, seq).action_error);
    assert!(installed(&view, "weather").is_none());

    // The file shown, approved: installed, with nothing given.
    std::fs::write(&file, bundle("1.0.0", &[HOST])).expect("written");
    call(&mut client, &mut view, "apps_install", &json!({"path": path, "sha256": sha, "reason": "Again."})).await;
    let (seq, _) = last(&view);
    apply_request(&mut client, &mut view, answer(seq, false)).await;
    let said = told(&mut client, &mut view, "Weather 1.0.0 is installed").await;
    assert!(said.contains("It has nothing to read and no agent uses it"), "{said}");
    view.follow(&mut client, |view| installed(view, "weather").is_some()).await;
    let app = installed(&view, "weather").expect("weather");
    assert!(app.grants.is_empty() && app.sources.iter().all(|source| !source.granted), "{app:?}");

    // An update asked, then the installed app changes: refused, card stays.
    std::fs::write(&file, bundle("1.1.0", &[HOST, "maps.example"])).expect("written");
    let said = call(&mut client, &mut view, "apps_inspect", &json!({"path": path})).await;
    assert!(said.contains("Version 1.0.0 is installed: this updates it."), "{said}");
    assert!(said.contains("New in this version: Reach maps.example"), "{said}");
    let update = sha_of(&said);
    call(&mut client, &mut view, "apps_install", &json!({"path": path, "sha256": update, "reason": "Maps too."})).await;
    let (seq, card) = last(&view);
    assert_eq!(card.title, "Update Weather from 1.0.0 to 1.1.0");
    assert!(card.app_install.as_ref().is_some_and(|shown| shown.update));
    let other = dir.join("other.clapp");
    std::fs::write(&other, bundle("1.0.5", &[HOST])).expect("written");
    let by_hand = |approve: bool, sha256: &str| {
        Request::InstallLocalApp(v1::InstallLocalApp {
            path: other.to_string_lossy().into(),
            approve,
            sha256: sha256.into(),
            ..Default::default()
        })
    };
    let Body::AppPermissions(reviewed) = apply_request(&mut client, &mut view, by_hand(false, "")).await else { panic!("permissions") };
    apply_request(&mut client, &mut view, by_hand(true, &reviewed.sha256)).await;
    view.follow(&mut client, |view| installed(view, "weather").is_some_and(|app| app.version == "1.0.5")).await;
    let why = refusal(apply_request(&mut client, &mut view, answer(seq, false)).await);
    assert!(why.contains("installed, updated or uninstalled after this was asked, so nothing was done"), "{why}");
    assert_eq!(card_at(&view, seq).state(), v1::AskPersonState::Pending);
    assert_eq!(installed(&view, "weather").expect("weather").version, "1.0.5");
}

#[tokio::test(flavor = "multi_thread")]
async fn rivet_undoes_an_app_change_only_with_the_persons_approval() {
    let dir = temp_dir();
    let (mut client, mut view, _factory, _stand, _tools) = charts(&dir).await;
    let said = call(
        &mut client,
        &mut view,
        "apps_set_access",
        &json!({"app": "charts", "agents": [{"agent": "Lea", "scopes": ["view"]}], "reason": "Lea charts."}),
    )
    .await;
    assert!(said.starts_with("Done"), "{said}");
    view.follow(&mut client, |view| installed(view, "charts").is_some_and(|app| !app.grants.is_empty())).await;
    let said = call(&mut client, &mut view, "apps_list", &json!({"app": "charts"})).await;
    let line = said.lines().find(|line| line.contains("Rivet let Lea use Charts")).expect("the change listed");
    let id: i64 = line.trim_start_matches("- ").split(':').next().expect("its id").parse().expect("a number");

    let said = call(&mut client, &mut view, "apps_undo", &json!({"change": id, "reason": "Matt changed his mind."})).await;
    assert!(said.starts_with("Asked "), "{said}");
    let (seq, card) = last(&view);
    assert_eq!(card.title, "Undo a change to Charts");
    assert!(card.action_description.contains("Rivet let Lea use Charts: See dashboards"), "{}", card.action_description);
    assert!(!installed(&view, "charts").expect("charts").grants.is_empty(), "nothing undone yet");

    apply_request(&mut client, &mut view, answer(seq, false)).await;
    told(&mut client, &mut view, "Undone, as change").await;
    view.follow(&mut client, |view| installed(view, "charts").is_some_and(|app| app.grants.is_empty())).await;
    let said = call(&mut client, &mut view, "apps_undo", &json!({"change": id, "reason": "Again."})).await;
    assert_eq!(said, "That change was undone already. Nothing was asked.");
}

/// A vault secret given to the app, never copied; the card says where the
/// app can send it, and an app updated since to reach elsewhere fails it.
#[tokio::test(flavor = "multi_thread")]
async fn rivet_gives_an_app_a_vault_secret_only_as_the_card_said() {
    let dir = temp_dir();
    let (mut client, mut view, factory, _stand, _tools) = charts(&dir).await;
    install_by_hand(&mut client, &mut view, &dir, "1.0.0", &[HOST]).await;
    let secret = v1::CreateSecret {
        name: "Weather key".into(),
        entries: vec![v1::SecretEntry { variable: "WEATHER_KEY".into(), value: "wk-123456789012345".into(), file: false }],
        ..Default::default()
    };
    apply_request(&mut client, &mut view, Request::CreateSecret(secret)).await;

    let said = call(&mut client, &mut view, "apps_set_secret", &json!({"app": "weather", "name": "api_key", "reason": "x"})).await;
    assert!(said.contains("Never its value. Nothing was asked."), "{said}");
    let args = json!({"app": "weather", "name": "api_key", "vault_secret": "Weather key", "reason": "Matt made it for this."});
    let said = call(&mut client, &mut view, "apps_set_secret", &args).await;
    assert!(said.starts_with("Asked "), "{said}");
    let (seq, card) = last(&view);
    assert_eq!(card.title, "Give Weather the secret Weather key");
    assert!(card.action_description.contains(&format!("Weather can send it to: {HOST}.")), "{}", card.action_description);
    assert!(card.app_secret.is_none(), "nothing to type");

    // Updated to reach another site: the card fails, and stays.
    install_by_hand(&mut client, &mut view, &dir, "1.1.0", &[HOST, "elsewhere.example"]).await;
    let why = refusal(apply_request(&mut client, &mut view, answer(seq, false)).await);
    assert!(why.contains("where it can send the secret may have changed"), "{why}");
    apply_request(&mut client, &mut view, answer(seq, true)).await;

    let said = call(&mut client, &mut view, "apps_set_secret", &args).await;
    assert!(said.starts_with("Asked "), "{said}");
    let (seq, card) = last(&view);
    assert!(
        card.action_description.contains(&format!("Weather can send it to: {HOST}, elsewhere.example.")),
        "{}",
        card.action_description
    );
    // The Windows app's token can't approve it: that releases a secret.
    let mut windows = windows_app(&factory).await;
    let approve = Request::AnswerAsk(v1::AnswerAsk { agent_id: "rivet".into(), seq, ..Default::default() });
    let Body::Error(refused) = windows.request(approve).await.body else { panic!("not refused") };
    assert_eq!(refused.message, "Claktory on Windows can't do this. Do it on your phone, tablet or Mac.", "{refused:?}");
    let vault = view.workspace.vault.clone().expect("vault");
    assert!(vault.secrets.iter().all(|secret| secret.grants.iter().all(|grant| grant.agent_id != "app:weather")));
    apply_request(&mut client, &mut view, answer(seq, false)).await;
    told(&mut client, &mut view, "Weather has Weather key as its api_key now").await;
    let vault = view.workspace.vault.clone().expect("vault");
    let kept = vault.secrets.iter().find(|secret| secret.name == "Weather key").expect("kept");
    assert!(kept.grants.iter().any(|grant| grant.agent_id == "app:weather"), "{:?}", kept.grants);
    assert_eq!(vault.secrets.len(), 1, "no copy made");
}

/// A secret typed on its card: never held for Undo, never in the card, the
/// transcript, factory.db or the log.
#[tokio::test(flavor = "multi_thread")]
async fn a_secret_typed_on_its_card_goes_only_into_the_vault() {
    let dir = temp_dir();
    let (mut client, mut view, factory, _stand, _tools) = charts(&dir).await;
    install_by_hand(&mut client, &mut view, &dir, "1.0.0", &[HOST]).await;
    let args = json!({"app": "weather", "name": "api_key", "entry": true, "reason": "Matt has the key."});
    let said = call(&mut client, &mut view, "apps_set_secret", &args).await;
    assert!(said.starts_with("Asked "), "{said}");
    let (seq, card) = last(&view);
    assert_eq!(card.title, "Weather asks for its API key");
    let entry = card.app_secret.clone().expect("the entry card");
    assert_eq!((entry.app_id.as_str(), entry.name.as_str(), entry.label.as_str()), ("weather", "api_key", "API key"));
    assert_eq!(entry.hosts, [HOST]);

    // Words aren't a secret: no reply; nothing typed, nothing saved.
    let reply = Request::AnswerAsk(v1::AnswerAsk { agent_id: "rivet".into(), seq, reply: true, text: "hm".into(), ..Default::default() });
    assert!(refusal(apply_request(&mut client, &mut view, reply).await).starts_with("Type it and choose Save"));
    assert!(refusal(apply_request(&mut client, &mut view, answer(seq, false)).await).starts_with("Type it and choose Save"));

    // An app that offers Undo: this answer still goes at once.
    let value = "sk-weather-7f3a9c1e5b2d8046";
    let logged = crate::common::logged(&[value, "app=weather"]);
    // Typed from the Windows app, it goes through: the value is whoever
    // answers', as Marketplace → Apps lets that app set it.
    let mut windows = windows_app(&factory).await;
    windows.ok(Request::SetAnswerHold(v1::SetAnswerHold { hold_ms: 30_000 })).await;
    let save = Request::AnswerAsk(v1::AnswerAsk { agent_id: "rivet".into(), seq, text: value.into(), ..Default::default() });
    let reply = windows.request(save).await.body;
    assert!(matches!(reply, Body::Ack(_)), "not held: {reply:?}");
    let said = told(&mut client, &mut view, "Weather's api_key is saved with the person's secrets").await;
    assert!(!said.contains(value));
    let card = card_at(&view, seq);
    assert_eq!((card.state(), card.answer.as_str()), (v1::AskPersonState::Answered, ""));
    let vault = view.workspace.vault.clone().expect("vault");
    assert!(vault.secrets.iter().any(|secret| secret.grants.iter().any(|grant| grant.agent_id == "app:weather")));

    // Nowhere on disk in the clear (the vault keeps it sealed), nor in what
    // Claktory logged, nor in the transcript.
    for entry in walk(&home(&dir).root().to_path_buf()) {
        let bytes = std::fs::read(&entry).unwrap_or_default();
        assert!(!contains(&bytes, value.as_bytes()), "{} holds the value", entry.display());
    }
    let logged = logged.text();
    assert!(logged.contains("app=weather"), "the capture works");
    assert!(!logged.contains(value), "logged");
    assert!(!format!("{:?}", view.entries).contains(value), "in the transcript");
}

async fn install_by_hand(client: &mut crate::common::Client, view: &mut View, dir: &std::path::Path, version: &str, hosts: &[&str]) {
    let file = dir.join(format!("weather-{version}.clapp"));
    std::fs::write(&file, bundle(version, hosts)).expect("written");
    let ask = |approve: bool, sha256: &str| {
        Request::InstallLocalApp(v1::InstallLocalApp {
            path: file.to_string_lossy().into(),
            approve,
            sha256: sha256.into(),
            ..Default::default()
        })
    };
    let Body::AppPermissions(reviewed) = apply_request(client, view, ask(false, "")).await else { panic!("permissions") };
    apply_request(client, view, ask(true, &reviewed.sha256)).await;
    view.follow(client, |view| installed(view, "weather").is_some_and(|app| app.version == version)).await;
}

/// A connection as the Windows app's token (`local_may`).
async fn windows_app(factory: &std::sync::Arc<factoryd::Factory>) -> crate::common::Client {
    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    factory.set_app_token_for_test(TOKEN);
    let mut client = crate::common::Client::open(crate::common::addr_of(factory)).await;
    let hello = v1::Hello {
        protocol_version: factory_protocol::PROTOCOL_VERSION,
        client_version: "app cards test".into(),
        token: TOKEN.into(),
        ..Default::default()
    };
    client.send(v1::ClientMessage { id: 1, body: Some(Request::Hello(hello)) }).await;
    assert!(matches!(client.receive().await.body, Some(Body::Welcome(_))), "welcomed");
    assert!(matches!(client.receive().await.body, Some(Body::Workspace(_))), "the workspace");
    client
}

fn walk(dir: &std::path::PathBuf) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(walk(&path));
        } else {
            found.push(path);
        }
    }
    found
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}
