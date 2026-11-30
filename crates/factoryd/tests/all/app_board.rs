//! Work boards: a project's checklists as an app reads them
//! (`factoryd::apps::board`). Only the project the person gave, never a
//! join out of it: what's elsewhere reads "not shared", without a name, an
//! id or a count; values hidden as the vault hides them; links only to what
//! the project holds. An open view hears that its project changed through a
//! notice that says nothing, and taking the project back tells it too, and
//! stops its reads.

use std::time::Duration;

use ed25519_dalek::SigningKey;
use factory_protocol::apps::DataError;
use factory_protocol::v1::{self, AppSurfaceState as State, client_message::Body as Request, server_message::Body};
use serde_json::{Value, json};

use crate::app_data::Stand;
use crate::apps::clapp;
use crate::common::{Client, apply_request, create_agent, create_project, home_of, start, temp_dir};

const CATALOG: &str = "https://claktory.com/a2ui/catalog/v1";
const CHANGED: &str = r#"{"action":{"name":"$changed","context":{}}}"#;
const VALUE: &str = "sk-live-7d1f0c9a5e";

const MANIFEST: &str = r#"
id = "charts"
name = "Charts"
version = "0.1.0"
world = "claktory:app@1.1"
publisher = "claktory"
hosts = ["sync.example"]

[[views]]
id = "main"
title = "Charts"

[[data]]
kind = "checklist"
reason = "A board of a project's work"
"#;

fn grant(source: &str, granted: bool) -> Request {
    Request::GrantAppSource(v1::GrantAppSource { app_id: "charts".into(), source_id: source.into(), granted })
}

async fn running(client: &mut Client) -> v1::AppInfo {
    client
        .wait_for(|body| match body {
            Body::Workspace(workspace) => workspace.apps.first().filter(|app| app.state() == v1::AppState::Running).cloned(),
            _ => None,
        })
        .await
}

fn rows(answer: &factory_protocol::apps::DataAnswer) -> Vec<Value> {
    assert_eq!(answer.error(), DataError::None, "{}", answer.message);
    let table: Value = serde_json::from_str(&answer.json).expect("JSON");
    table["rows"].as_array().expect("rows").clone()
}

/// Two projects, Web (Ana and Cy) and Ops (Bob), and Charts installed and
/// running with a value in the vault; checklists written straight to
/// factory.db.
async fn board() -> (std::path::PathBuf, Client, std::sync::Arc<factoryd::factory::Factory>, Stand) {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    let stand = Stand::default();
    factory.set_apps_host(stand.launcher());
    let (mut client, _, _) = Client::connect(addr).await;
    for (name, folder) in [("Web", "web"), ("Ops", "ops")] {
        client.ok(create_project(name, &dir.join(folder))).await;
    }
    for (project, name) in [("web", "Ana"), ("web", "Cy"), ("ops", "Bob")] {
        client.ok(create_agent(project, name, "")).await;
    }
    let secret = v1::CreateSecret {
        name: "Stripe".into(),
        entries: vec![v1::SecretEntry { variable: "STRIPE_KEY".into(), value: VALUE.into(), file: false }],
        ..Default::default()
    };
    client.ok(Request::CreateSecret(secret)).await;

    let bundle = clapp(MANIFEST, b"\0asm\x01\0\0\0 board", &SigningKey::from_bytes(&[13; 32]));
    let install = |approve: bool, sha256: &str| {
        Request::InstallLocalApp(v1::InstallLocalApp { approve, sha256: sha256.into(), content: bundle.clone(), ..Default::default() })
    };
    let Body::AppPermissions(permissions) = client.request(install(false, "")).await.body else { panic!("permissions") };
    let asked = &permissions.sources[0];
    assert_eq!((asked.id.as_str(), asked.label.as_str(), asked.private), ("checklist:*", "The checklists of projects you choose", true));
    client.ok(install(true, &permissions.sha256)).await;
    running(&mut client).await;
    stand.wait_for("start charts").await;

    let db = rusqlite::Connection::open(home_of(addr).db_path()).expect("factory.db");
    db.busy_timeout(Duration::from_secs(5)).expect("a timeout");
    let item = |agent: &str, id: i64, text: &str, status: &str, owner: &str, kind: &str, on: &str, waits: &str| {
        db.execute(
            "INSERT INTO checklist_items (agent, id, text, status, owner, created, updated, blocked_kind, blocked_ref, blocked_on, blocked_since)
             VALUES (?1, ?2, ?3, ?4, ?5, 1000, 2000, ?6, ?7, ?8, CASE WHEN ?4 = 'blocked' THEN 1500 END)",
            rusqlite::params![agent, id, text, status, owner, kind, on, waits],
        )
        .expect("an item");
    };
    item("ana", 1, &format!("Ship login with {VALUE}"), "blocked", "", "item", "bob#1", "the ops key");
    item("ana", 2, "Write the docs", "open", "bob", "", "", "");
    for id in 3..=5 {
        item("ana", id, &format!("Task {id}"), "blocked", "ana", "item", "cy#1", "QA");
    }
    item("ana", 6, "Pick a name", "blocked", "", "person_decision", "", "a name for the app");
    item("ana", 7, "Old idea", "dropped", "", "", "", "");
    item("cy", 1, "QA pass", "in_progress", "cy", "", "", "");
    item("bob", 1, "Rotate the ops key", "open", "bob", "", "", "");
    let event = |agent: &str, item: i64, actor: &str, kind: &str, value: &str| {
        db.execute(
            "INSERT INTO checklist_events (agent, item, time, actor, kind, value) VALUES (?1, ?2, 1000, ?3, ?4, ?5)",
            rusqlite::params![agent, item, actor, kind, value],
        )
        .expect("an event");
    };
    event("ana", 1, "ana", "created", &format!("Ship login with {VALUE}"));
    event("ana", 2, "bob", "owner", "bob");
    event("ana", 2, "", "note", "the person wrote this");
    event("bob", 1, "bob", "created", "Rotate the ops key");
    // Requests waiting for the person about items, and commits landed for
    // them, as the team's checklist reads them.
    let ask = |asker: &str, item: &str, title: &str, created: i64, steps: Option<&str>| {
        db.execute(
            "INSERT INTO asks (agent, title, body, wants_text, created, state, answer, item, steps)
             VALUES (?1, ?2, '', 0, ?3, 'pending', '', ?4, ?5)",
            rusqlite::params![asker, title, created, item, steps],
        )
        .expect("an ask");
    };
    ask("ana", "ana#3", &format!("Approve {VALUE}"), 3000, Some(r#"[{"text": "One", "state": "done"}, {"text": "Two"}]"#));
    ask("bob", "ana#4", "Ops asks about it", 3100, None);
    ask("bob", "bob#1", "Rotate it now?", 3200, None);
    let landed = |agent: &str, item: i64, hash: &str, message: &str, by: &str, at: i64| {
        db.execute(
            "INSERT INTO checklist_landed (agent, item, hash, message, onto, repo, by_agent, at) VALUES (?1, ?2, ?3, ?4, '', '', ?5, ?6)",
            rusqlite::params![agent, item, hash, message, by, at],
        )
        .expect("a landing");
    };
    landed("ana", 5, "aaaa1111", "Task 5, first part", "ana", 4000);
    landed("ana", 5, "bbbb2222", "Task 5, the rest", "bob", 5000);
    landed("bob", 1, "cccc3333", "Rotated", "bob", 6000);
    (home_of(addr).db_path(), client, factory, stand)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_board_reads_one_project_and_nothing_outside_it() {
    let (_db_path, mut client, _factory, stand) = board().await;

    // Each project is a source of its own, saying where the app could send
    // it; none read until given.
    let info = running(&mut client).await;
    let web = info.sources.iter().find(|source| source.id == "checklist:web").expect("Web's checklists");
    assert_eq!(web.label, "Web's checklists");
    assert!(web.private);
    assert!(web.holds.contains("Charts could send these checklist items to: sync.example."), "{}", web.holds);
    assert!(info.sources.iter().any(|source| source.id == "checklist:ops"));
    assert_eq!(stand.query("checklist:web", "SELECT 1", "").await.error(), DataError::NotGranted);

    client.ok(grant("checklist:web", true)).await;
    let answer = stand
        .query(
            "checklist:web",
            "SELECT ref, text, board, owner, owner_name, blocked_ref, blocked_text, blocked_link, link FROM items ORDER BY agent, item",
            "",
        )
        .await;
    for never in [VALUE, "Rotate the ops key", "bob", "the ops key"] {
        assert!(!answer.json.contains(never), "{never} in {}", answer.json);
    }
    let found = rows(&answer);
    let row = |at: &str| -> Vec<Value> {
        found.iter().find(|row| row[0] == at).and_then(Value::as_array).unwrap_or_else(|| panic!("{at} in {found:?}")).clone()
    };
    // A value is hidden; what it waits on outside is "not shared", keyed
    // to the item itself, so no count of what waits on it shows.
    let first = row("ana#1");
    assert!(first[1].as_str().expect("text").contains("[secret Stripe"), "{first:?}");
    assert_eq!(first[5..9], [json!("hidden:ana#1"), json!("not shared"), Value::Null, json!("item:ana:1")]);
    // An owner outside the project isn't named.
    assert_eq!(row("ana#2")[3..5], [json!(""), json!("not shared")]);
    assert_eq!(row("ana#2")[2], "ready");
    // Three wait on Cy's QA item: one key, its words and a link to it.
    for at in ["ana#3", "ana#4", "ana#5"] {
        assert_eq!(row(at)[5..8], [json!("cy#1"), json!("QA pass"), json!("item:cy:1")], "{at}");
    }
    // A wait on the person is its own, never lumped with others.
    assert_eq!(row("ana#6")[5..7], [json!("person:ana#6"), json!("a name for the app")]);
    assert_eq!(row("ana#7")[2], "", "dropped stays off the board");
    let blockers = rows(
        &stand
            .query(
                "checklist:web",
                "SELECT blocked_ref, count(*) FROM items WHERE board = 'blocked' AND blocked_kind IN ('item', 'agent') GROUP BY 1 ORDER BY 2 DESC",
                "",
            )
            .await,
    );
    assert_eq!(blockers, [json!(["cy#1", 3]), json!(["hidden:ana#1", 1])]);

    // Its history: nothing of Ops', someone outside unnamed, values hidden.
    let answer = stand.query("checklist:web", "SELECT agent, item, actor, actor_name, kind, value FROM transitions ORDER BY seq", "").await;
    assert!(!answer.json.contains(VALUE) && !answer.json.contains("Rotate"), "{}", answer.json);
    let history = rows(&answer);
    assert_eq!(history.len(), 3, "{history:?}");
    assert_eq!(history[1], json!(["ana", 2, "", "not shared", "owner", "not shared"]));
    assert_eq!(history[2][2], "", "the person's own");
    assert_ne!(history[2][3], "not shared");

    // Nothing else of factory.db, whatever the statement says.
    for refused in [
        "SELECT * FROM main.checklist_items",
        "SELECT text FROM checklist_items",
        "SELECT * FROM checklist_events",
        "SELECT * FROM messages",
        "SELECT name FROM sqlite_master",
        "SELECT i.text FROM items i JOIN main.checklist_items c ON c.agent = i.agent",
    ] {
        let answer = stand.query("checklist:web", refused, "").await;
        assert_eq!(answer.error(), DataError::Invalid, "{refused}: {}", answer.json);
    }
    assert_eq!(stand.query("checklist:ops", "SELECT 1", "").await.error(), DataError::NotGranted);

    // The requests waiting for the person about its items and the commits
    // landed for them, as the team's checklist has them; who asked or
    // landed outside the project unnamed, values hidden, nothing of Ops'.
    let answer = stand
        .query(
            "checklist:web",
            "SELECT ref, waits_on_person, requests, request_title, asked, landed, landed_hash, landed_message, landed_at FROM items ORDER BY agent, item",
            "",
        )
        .await;
    assert!(!answer.json.contains(VALUE), "{}", answer.json);
    let found = rows(&answer);
    let row = |at: &str| -> Vec<Value> {
        found.iter().find(|row| row[0] == at).and_then(Value::as_array).unwrap_or_else(|| panic!("{at} in {found:?}")).clone()
    };
    let third = row("ana#3");
    assert_eq!((&third[1], &third[2], &third[4]), (&json!(0), &json!(1), &json!(3000)));
    assert!(third[3].as_str().expect("its title").contains("[secret Stripe"), "{third:?}");
    assert_eq!(row("ana#4")[2..4], [json!(1), json!("Ops asks about it")]);
    assert_eq!(row("ana#5")[5..9], [json!(2), json!("bbbb2222"), json!("Task 5, the rest"), json!(5000)]);
    assert_eq!(row("ana#6")[1], 1, "it waits on the person");
    assert_eq!(row("ana#2")[2..6], [json!(0), Value::Null, Value::Null, json!(0)]);
    let asked = rows(
        &stand
            .query("checklist:web", "SELECT ref, kind, asker, asker_name, steps_done, steps_total FROM requests ORDER BY asked", "")
            .await,
    );
    assert_eq!(asked, [json!(["ana#3", "steps", "ana", "Ana", 1, 2]), json!(["ana#4", "question", "", "not shared", 0, 0])]);
    let commits = rows(&stand.query("checklist:web", "SELECT ref, hash, by, by_name FROM landed ORDER BY at", "").await);
    assert_eq!(commits, [json!(["ana#5", "aaaa1111", "ana", "Ana"]), json!(["ana#5", "bbbb2222", "", "not shared"])]);

    // Any agent reads them through the app's tool, words and all.
    for sql in ["SELECT count(*), max(changed) FROM items", "SELECT board, blocked_ref FROM items", "SELECT kind, time FROM transitions"] {
        assert_eq!(stand.query_by("rivet", "checklist:web", sql, "").await.error(), DataError::None, "{sql}");
    }
    assert_eq!(stand.query("checklist:web", "SELECT text FROM items", "").await.error(), DataError::None);
    for (sql, who) in [
        ("SELECT count(*) FROM items WHERE text LIKE '%login%'", "rivet"),
        ("SELECT blocked_on FROM items", "ana"),
        ("SELECT text FROM goals", "cy"),
        ("SELECT value FROM transitions", "bob"),
    ] {
        assert_eq!(stand.query_by(who, "checklist:web", sql, "").await.error(), DataError::None, "{sql}");
    }
}

/// The person's card for giving an app a project's checklists names the
/// project and every site the app could send them to, or says it reaches
/// none; Rivet never gives them without it.
#[tokio::test(flavor = "multi_thread")]
async fn the_card_for_a_projects_checklists_says_where_they_could_go() {
    let dir = temp_dir();
    let (mut client, mut view, _factory, _stand, _) = crate::app_access::charts(&dir).await;
    apply_request(&mut client, &mut view, create_project("Web", &dir.join("web"))).await;
    for (id, name, hosts, said) in [
        (
            "boards",
            "Boards",
            "hosts = [\"sync.example\", \"api.example\"]\n",
            "Boards could send these checklist items to: sync.example, api.example.",
        ),
        ("quiet", "Quiet", "", "Quiet can't reach the internet, so they stay on this computer."),
    ] {
        let manifest = MANIFEST
            .replace("id = \"charts\"", &format!("id = \"{id}\""))
            .replace("name = \"Charts\"", &format!("name = \"{name}\""))
            .replace("hosts = [\"sync.example\"]\n", hosts);
        let bundle = clapp(&manifest, b"\0asm\x01\0\0\0 board", &SigningKey::from_bytes(&[14; 32]));
        let install = |approve: bool, sha256: &str| {
            Request::InstallLocalApp(v1::InstallLocalApp { approve, sha256: sha256.into(), content: bundle.clone(), ..Default::default() })
        };
        let Body::AppPermissions(permissions) = client.request(install(false, "")).await.body else { panic!("permissions") };
        client.ok(install(true, &permissions.sha256)).await;
        view.follow(&mut client, |view| view.workspace.apps.iter().any(|app| app.id == id)).await;
        let cards = crate::app_access::cards(&view);
        let args = json!({"app": id, "sources": {"checklist:web": true}, "reason": "A board of Web's work."});
        let told = crate::app_access::set(&mut client, &mut view, &args).await;
        assert!(told.contains("Web's checklists holds what people wrote, so letting"), "{told}");
        assert_eq!(crate::app_access::cards(&view), cards + 1, "{told}");
        let (_, card) = crate::app_access::card(&view);
        assert_eq!(card.app_id, id);
        assert_eq!(card.sources.len(), 1);
        let source = &card.sources[0];
        assert_eq!((source.id.as_str(), source.label.as_str(), source.private), ("checklist:web", "Web's checklists", true));
        assert!(source.holds.contains("The checklist items and goals of the agents in Web"), "{}", source.holds);
        assert!(source.holds.ends_with(said), "{}", source.holds);
        let expected: Vec<String> = if hosts.is_empty() { Vec::new() } else { vec!["sync.example".into(), "api.example".into()] };
        assert_eq!(card.hosts, expected);
        let app = view.workspace.apps.iter().find(|app| app.id == id).expect("installed");
        assert!(app.sources.iter().any(|source| source.id == "checklist:web" && !source.granted), "not given before the person says");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_view_hears_its_project_change_with_nothing_in_the_notice() {
    let (_dir, mut client, _factory, stand) = board().await;
    for agent in ["ana", "bob"] {
        let on = v1::ExtensionChange { id: "checklist".into(), enabled: Some(true), ..Default::default() };
        client.ok(Request::UpdateAgent(v1::UpdateAgent { agent_id: agent.into(), extension: Some(on), ..Default::default() })).await;
    }
    client.ok(grant("checklist:web", true)).await;
    let open = Request::OpenAppView(v1::OpenAppView {
        app_id: "charts".into(),
        view: String::new(),
        params: String::new(),
        catalogs: vec![CATALOG.into()],
    });
    let Body::AppSurface(opened) = client.request(open).await.body else { panic!("a surface") };
    let id = opened.surface_id.clone();
    if opened.state() != State::Open {
        client
            .wait_for(|body| {
                matches!(body, Body::AppSurface(found) if found.surface_id == id && found.state() == State::Open).then_some(())
            })
            .await;
    }
    let notices = |stand: &Stand| stand.log().iter().filter(|line| line.starts_with("action ")).cloned().collect::<Vec<_>>();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(notices(&stand).is_empty(), "nothing changed yet: {:?}", notices(&stand));

    // Web changes: the view hears it, and the notice says nothing.
    client.ok(Request::AddGoal(v1::AddGoal { agent_id: "ana".into(), text: format!("Launch with {VALUE}") })).await;
    stand.wait_for(&format!("action {id} {CHANGED}")).await;
    assert_eq!(notices(&stand), [format!("action {id} {CHANGED}")]);

    // Ops changing isn't Web's.
    client.ok(Request::AddGoal(v1::AddGoal { agent_id: "bob".into(), text: "Elsewhere".into() })).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(notices(&stand).len(), 1, "{:?}", notices(&stand));

    // Taken back: the view hears it, and reads nothing more.
    client.ok(grant("checklist:web", false)).await;
    for _ in 0..200 {
        if notices(&stand).len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(notices(&stand), [format!("action {id} {CHANGED}"), format!("action {id} {CHANGED}")]);
    assert_eq!(stand.query("checklist:web", "SELECT count(*) FROM items", "").await.error(), DataError::NotGranted);

    // No device sends Claktory's own action.
    let forged = Request::AppViewAction(v1::AppViewAction { surface_id: id.clone(), message: CHANGED.into() });
    let refused = client.request(forged).await.body;
    assert!(matches!(&refused, Body::Error(_)), "{refused:?}");
}

/// An update that lets the app reach a new site says, beside each private
/// source it already reads, that it could go there too; until the person
/// approves that card, the app runs as approved, its new site out of reach
/// (the host refuses any site Load.hosts doesn't name).
#[tokio::test(flavor = "multi_thread")]
async fn an_update_that_reaches_a_new_site_names_the_checklists_that_could_go_there() {
    let (_db, mut client, _factory, stand) = board().await;
    client.ok(grant("checklist:web", true)).await;
    let reaches = |stand: &Stand, version: &str| -> Option<Vec<String>> {
        stand.loads().into_iter().rev().find(|(app, at, _)| app == "charts" && at == version).map(|(_, _, hosts)| hosts)
    };
    assert_eq!(reaches(&stand, "0.1.0"), Some(vec!["sync.example".to_owned()]));

    let newer = MANIFEST
        .replace("version = \"0.1.0\"", "version = \"0.2.0\"")
        .replace("hosts = [\"sync.example\"]", "hosts = [\"sync.example\", \"api.example\"]");
    let bundle = clapp(&newer, b"\0asm\x01\0\0\0 board", &SigningKey::from_bytes(&[13; 32]));
    let install = |approve: bool, sha256: &str| {
        Request::InstallLocalApp(v1::InstallLocalApp { approve, sha256: sha256.into(), content: bundle.clone(), ..Default::default() })
    };
    let Body::AppPermissions(card) = client.request(install(false, "")).await.body else { panic!("permissions") };
    assert!(card.added.iter().any(|line| line == "Reach api.example"), "{:?}", card.added);
    let goes: Vec<&String> = card.added.iter().filter(|line| line.contains("could go to")).collect();
    assert_eq!(goes, ["Web's checklists could go to api.example too"], "only what it reads, and only the new site");

    // Not approved yet: still the version approved, reaching only its site,
    // and still reading Web's checklists.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(reaches(&stand, "0.2.0"), None);
    assert!(stand.loads().iter().all(|(_, _, hosts)| !hosts.iter().any(|host| host == "api.example")), "{:?}", stand.loads());
    assert_eq!(rows(&stand.query("checklist:web", "SELECT count(*) FROM items", "").await), [json!([8])]);

    // Approved: the new version, and its new site with it.
    client.ok(install(true, &card.sha256)).await;
    for _ in 0..200 {
        if reaches(&stand, "0.2.0").is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(reaches(&stand, "0.2.0"), Some(vec!["sync.example".to_owned(), "api.example".to_owned()]));
}
