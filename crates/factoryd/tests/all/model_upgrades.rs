//! Newer models: when a provider's list brings a newer version of a
//! model an agent runs on, Rivet hears of it once, with the agents on the
//! older one, across list reads and restarts; a later version is news
//! again. One already out when Claktory first saw the list isn't news.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::common::{Client, MODEL, Scripted, View, apply_request, create_agent, temp_dir};
use factory_agent::auth::AuthInteraction;
use factory_agent::{Error, Model, StreamFn};
use factory_protocol::v1::{self, client_message::Body as Request, server_message::Body};
use factoryd::factory::Factory;
use factoryd::models::Models;
use futures_util::future::BoxFuture;

/// The scripted provider, whose list has "scripted/echo-1" and, once read,
/// every version up to `newest`.
struct Versions {
    scripted: Scripted,
    /// The newest version its list has once read.
    newest: AtomicU64,
    /// What its list had when it was last read (or kept).
    read: AtomicU64,
    /// More models it lists, by id.
    more: std::sync::Mutex<Vec<String>>,
    /// How many times its list was read.
    fetches: AtomicU64,
    /// While true, a read of its list waits.
    hold: tokio::sync::watch::Sender<bool>,
}

impl Versions {
    fn new(newest: u64) -> Arc<Versions> {
        Versions::listing(1, newest)
    }

    /// Listing up to `read` from the start.
    fn listing(read: u64, newest: u64) -> Arc<Versions> {
        Arc::new(Versions {
            scripted: Scripted::signed_in(),
            newest: AtomicU64::new(newest),
            read: AtomicU64::new(read),
            more: std::sync::Mutex::default(),
            fetches: AtomicU64::new(0),
            hold: tokio::sync::watch::Sender::new(false),
        })
    }
}

impl Models for Versions {
    fn list(&self) -> BoxFuture<'_, Vec<v1::Model>> {
        Box::pin(async move {
            let mut models = self.scripted.list().await;
            for version in 1..=self.read.load(Ordering::Relaxed) {
                models.push(v1::Model {
                    id: format!("scripted/echo-{version}"),
                    name: format!("Echo {version}"),
                    context_window: 10_000,
                    efforts: vec!["off".into()],
                    ..Default::default()
                });
            }
            for id in self.more.lock().expect("lock").iter() {
                models.push(v1::Model { id: id.clone(), name: id.clone(), efforts: vec!["off".into()], ..Default::default() });
            }
            models
        })
    }

    fn providers(&self) -> BoxFuture<'_, Vec<v1::Provider>> {
        self.scripted.providers()
    }

    /// Echo N runs as Echo does, at $N and $5N per million input and
    /// output tokens.
    fn resolve(&self, id: &str) -> Option<Model> {
        let Some(version) = id.strip_prefix("scripted/echo-").and_then(|version| version.parse::<f64>().ok()) else {
            return self.scripted.resolve(id);
        };
        let mut model = self.scripted.resolve(MODEL)?;
        model.id = id.trim_start_matches("scripted/").to_owned();
        model.cost.input = version;
        model.cost.output = 5.0 * version;
        Some(model)
    }

    fn stream(&self) -> StreamFn {
        self.scripted.stream()
    }

    fn login<'a>(
        &'a self,
        provider: &'a str,
        method: &'a str,
        interaction: &'a dyn AuthInteraction,
        add: bool,
    ) -> BoxFuture<'a, Result<(), Error>> {
        self.scripted.login(provider, method, interaction, add)
    }

    fn logout<'a>(&'a self, provider: &'a str, account: &'a str) -> BoxFuture<'a, Result<(), Error>> {
        self.scripted.logout(provider, account)
    }

    fn fetches_models(&self, provider: &str) -> bool {
        provider == "scripted"
    }

    fn fetch_models<'a>(&'a self, _provider: &'a str) -> BoxFuture<'a, Result<Option<Vec<u8>>, factory_agent::Error>> {
        let mut hold = self.hold.subscribe();
        Box::pin(async move {
            let _ = hold.wait_for(|held| !held).await;
            self.fetches.fetch_add(1, Ordering::Relaxed);
            Ok(Some(self.newest.load(Ordering::Relaxed).to_string().into_bytes()))
        })
    }

    fn take_models(&self, _provider: &str, body: &[u8]) -> Result<bool, String> {
        let newest: u64 = String::from_utf8_lossy(body).parse().map_err(|_| "not a list".to_owned())?;
        Ok(self.read.swap(newest, Ordering::Relaxed) != newest)
    }
}

/// A Claktory on `models` in `dir` past its first day, and a client of it.
async fn start(dir: &Path, models: Arc<Versions>) -> (Client, View, Arc<Factory>) {
    let started = start_on_first_day(dir, models).await;
    first_day_over(dir);
    started
}

/// A Claktory on `models` in `dir`, as new, and a client of it.
async fn start_on_first_day(dir: &Path, models: Arc<Versions>) -> (Client, View, Arc<Factory>) {
    let (addr, factory) = crate::common::start_with_models(dir, models).await;
    let (client, workspace, _) = Client::connect(addr).await;
    (client, View { workspace, ..View::default() }, factory)
}

fn sql(dir: &Path, statement: &str) {
    rusqlite::Connection::open(dir.join("home/factory.db")).expect("factory.db").execute_batch(statement).expect("sql");
}

fn first_day_over(dir: &Path) {
    sql(dir, "UPDATE first_start SET started_ms = 0");
}

/// The Claktory events Rivet's conversation has, as their full text.
fn rivets_news(view: &View) -> Vec<String> {
    view.entries
        .iter()
        .filter_map(|entry| match &entry.kind {
            Some(v1::entry::Kind::Event(event)) if event.text.contains("has a newer version") => Some(event.text.clone()),
            _ => None,
        })
        .collect()
}

async fn read_list(client: &mut Client, view: &mut View) {
    let read = apply_request(client, view, Request::RefreshModels(v1::RefreshModels { provider_id: "scripted".into() })).await;
    assert!(matches!(read, Body::Ack(_)), "{read:?}");
}

/// Rivet on a model that can run, Mike on Echo 1 (chosen long ago),
/// Rivet's conversation open.
async fn mike_on_echo_1(dir: &Path, client: &mut Client, view: &mut View) {
    let model = |agent: &str, model: &str| {
        Request::UpdateAgent(v1::UpdateAgent {
            agent_id: agent.into(),
            model: Some(model.into()),
            effort: Some("off".into()),
            ..Default::default()
        })
    };
    apply_request(client, view, model("rivet", MODEL)).await;
    apply_request(client, view, create_agent("", "Mike", "Builds things.")).await;
    assert!(matches!(apply_request(client, view, model("mike", "scripted/echo-1")).await, Body::Ack(_)));
    sql(dir, "UPDATE models_chosen SET chosen_ms = 0");
    apply_request(client, view, Request::SelectAgent(v1::SelectAgent { agent_id: "rivet".into() })).await;
}

#[tokio::test]
async fn rivet_hears_once_of_a_newer_version_of_a_model_agents_run_on() {
    let dir = temp_dir();
    let models = Versions::new(1);
    let (mut client, mut view, factory) = start(&dir, models.clone()).await;
    mike_on_echo_1(&dir, &mut client, &mut view).await;
    let mike = "mike";

    // Nothing newer: nothing said.
    read_list(&mut client, &mut view).await;
    // Echo 2 comes out.
    models.newest.store(2, Ordering::Relaxed);
    read_list(&mut client, &mut view).await;
    view.follow(&mut client, |view| !rivets_news(view).is_empty()).await;
    let news = rivets_news(&view);
    assert_eq!(news.len(), 1, "{news:?}");
    assert!(
        news[0].starts_with(&format!(
            "Scripted has a newer version of a model your agents run on: Echo 2 (scripted/echo-2).\n\n\
             These agents run on an older version:\n- Mike ({mike}), on Echo 1 (scripted/echo-1)\n\n"
        )) && news[0].contains("\n\nAsk the person before anything changes"),
        "{}",
        news[0]
    );
    assert!(news[0].contains("move each one with models_set, giving only the model (scripted/echo-2)"), "Rivet can change models");

    // Read again: not said again.
    models.newest.store(2, Ordering::Relaxed);
    read_list(&mut client, &mut view).await;
    drop(client);
    drop(factory);

    // A restart doesn't say it again, whatever the person answered.
    let again = Versions::new(2);
    let (mut client, mut view, _factory) = start(&dir, again.clone()).await;
    apply_request(&mut client, &mut view, Request::SelectAgent(v1::SelectAgent { agent_id: "rivet".into() })).await;
    read_list(&mut client, &mut view).await;
    assert_eq!(rivets_news(&view).len(), 1, "{:?}", rivets_news(&view));

    // A later one is news.
    again.newest.store(3, Ordering::Relaxed);
    read_list(&mut client, &mut view).await;
    view.follow(&mut client, |view| rivets_news(view).len() == 2).await;
    assert!(rivets_news(&view)[1].contains(": Echo 3 (scripted/echo-3)"));
}

#[tokio::test]
async fn a_newer_model_already_out_when_claktory_first_saw_the_list_isnt_news() {
    let dir = temp_dir();
    // Echo 2 is out already: Mike was put on Echo 1 by choice.
    let models = Versions::listing(2, 2);
    let (mut client, mut view, _factory) = start(&dir, models.clone()).await;
    mike_on_echo_1(&dir, &mut client, &mut view).await;
    read_list(&mut client, &mut view).await;
    assert!(rivets_news(&view).is_empty(), "{:?}", rivets_news(&view));
    // Echo 3 comes out: news.
    models.newest.store(3, Ordering::Relaxed);
    read_list(&mut client, &mut view).await;
    view.follow(&mut client, |view| !rivets_news(view).is_empty()).await;
    assert!(rivets_news(&view)[0].contains(": Echo 3 (scripted/echo-3)"), "{:?}", rivets_news(&view));
}

#[tokio::test]
async fn this_versions_first_start_tells_rivet_once_of_every_newer_model_already_out() {
    let dir = temp_dir();
    let models = Versions::listing(1, 1);
    let (mut client, mut view, factory) = start(&dir, models.clone()).await;
    mike_on_echo_1(&dir, &mut client, &mut view).await;
    apply_request(&mut client, &mut view, create_agent("", "Ana", "Writes.")).await;
    let talk =
        Request::UpdateAgent(v1::UpdateAgent { agent_id: "ana".into(), model: Some("scripted/talk-1".into()), ..Default::default() });
    models.more.lock().expect("lock").extend(["scripted/talk-1".to_owned()]);
    read_list(&mut client, &mut view).await;
    assert!(matches!(apply_request(&mut client, &mut view, talk).await, Body::Ack(_)));
    drop(client);
    drop(factory);

    // As if this version starts for the first time on a Claktory whose
    // agents have worked: its first look at the models is to come.
    {
        let db = rusqlite::Connection::open(dir.join("home/factory.db")).expect("factory.db");
        db.execute_batch("DELETE FROM models_seen; DELETE FROM models_catch_up; INSERT INTO models_catch_up (due) VALUES (1);")
            .expect("reset");
    }
    let again = Versions::listing(2, 2);
    again.more.lock().expect("lock").extend(["scripted/talk-1".to_owned(), "scripted/talk-2".to_owned()]);
    let (mut client, mut view, factory) = start(&dir, again.clone()).await;
    apply_request(&mut client, &mut view, Request::SelectAgent(v1::SelectAgent { agent_id: "rivet".into() })).await;
    view.follow(&mut client, |view| {
        view.entries
            .iter()
            .any(|entry| matches!(&entry.kind, Some(v1::entry::Kind::Event(event)) if event.text.starts_with("Newer versions")))
    })
    .await;
    let told: Vec<String> = view
        .entries
        .iter()
        .filter_map(|entry| match &entry.kind {
            Some(v1::entry::Kind::Event(event)) if event.text.starts_with("Newer versions") => Some(event.text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(told.len(), 1, "one event for them all: {told:?}");
    assert!(
        told[0].contains("Echo 2 (scripted/echo-2), from Scripted. These agents run on an older version:\n- Mike (mike), on Echo 1 (scripted/echo-1)")
            && told[0].contains("scripted/talk-2 (scripted/talk-2), from Scripted. These agents run on an older version:\n- Ana (ana), on scripted/talk-1 (scripted/talk-1)")
            && told[0].contains("in one ask_person request for them all"),
        "{}",
        told[0]
    );
    assert!(rivets_news(&view).is_empty(), "not one per model as well");
    drop(client);
    drop(factory);

    // Once: the next start says nothing, and a later model is news as usual.
    let third = Versions::listing(2, 3);
    third.more.lock().expect("lock").extend(["scripted/talk-1".to_owned(), "scripted/talk-2".to_owned()]);
    let (mut client, mut view, _factory) = start(&dir, third.clone()).await;
    apply_request(&mut client, &mut view, Request::SelectAgent(v1::SelectAgent { agent_id: "rivet".into() })).await;
    read_list(&mut client, &mut view).await;
    view.follow(&mut client, |view| !rivets_news(view).is_empty()).await;
    assert_eq!(rivets_news(&view).len(), 1);
    assert!(rivets_news(&view)[0].contains(": Echo 3 (scripted/echo-3)"));
    let caught_up = view
        .entries
        .iter()
        .filter(|entry| matches!(&entry.kind, Some(v1::entry::Kind::Event(event)) if event.text.starts_with("Newer versions")))
        .count();
    assert_eq!(caught_up, 1, "not again");
}

#[tokio::test]
async fn a_new_claktory_has_nothing_to_catch_up_on() {
    let dir = temp_dir();
    let (_client, _view, _factory) = start(&dir, Versions::new(1)).await;
    let db = rusqlite::Connection::open(dir.join("home/factory.db")).expect("factory.db");
    let due: i64 = db.query_row("SELECT COUNT(*) FROM models_catch_up", [], |row| row.get(0)).expect("count");
    assert_eq!(due, 0);
}

/// A list another version of Claktory kept is read again as this one
/// starts, however fresh, since an update may ask the provider for more;
/// one this version read waits for its time.
#[tokio::test]
async fn a_list_an_earlier_version_kept_is_read_again_at_start() {
    let dir = temp_dir();
    let home = crate::common::home(&dir);
    std::fs::create_dir_all(home.root()).expect("home");
    std::fs::write(home.root().join("scripted-models.json"), "1").expect("a fresh list from before the update");
    let models = Versions::new(2);
    let (_client, _view, factory) = start(&dir, models.clone()).await;
    let kept = async {
        while !home.root().join("scripted-models.read-by").exists() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), kept).await.expect("read again at start, and kept");
    assert_eq!(models.fetches.load(Ordering::Relaxed), 1);
    drop(factory);

    let again = Versions::new(2);
    let (_client, _view, _factory) = start(&dir, again.clone()).await;
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!(again.fetches.load(Ordering::Relaxed), 0, "this version read it, and it's fresh");
}

/// An agent on a model Claktory came with for OpenAI Codex that Codex's
/// list no longer has is moved to the newest of its tier Codex lists, its
/// effort kept where the new model takes it; one on a model Codex lists
/// stays.
#[tokio::test]
async fn an_agent_on_a_codex_model_codex_dropped_moves_to_the_closest_it_lists() {
    let dir = temp_dir();
    let models = Versions::new(1);
    let codex = ["openai-codex/gpt-5.5", "openai-codex/gpt-5.6-sol", "openai-codex/gpt-6.2-sol"];
    models.more.lock().expect("lock").extend(codex.map(str::to_owned));
    let (mut client, mut view, _factory) = start(&dir, models.clone()).await;
    read_list(&mut client, &mut view).await;
    for (name, model) in [("Mike", "openai-codex/gpt-5.5"), ("Ana", "openai-codex/gpt-5.6-sol")] {
        apply_request(&mut client, &mut view, create_agent("", name, "Builds things.")).await;
        let set = Request::UpdateAgent(v1::UpdateAgent {
            agent_id: name.to_lowercase(),
            model: Some(model.into()),
            effort: Some("off".into()),
            ..Default::default()
        });
        assert!(matches!(apply_request(&mut client, &mut view, set).await, Body::Ack(_)));
    }

    // Codex's list is read, without GPT-5.5.
    models.more.lock().expect("lock").retain(|id| id != "openai-codex/gpt-5.5");
    models.newest.store(2, Ordering::Relaxed);
    read_list(&mut client, &mut view).await;
    let on = |view: &View, agent: &str| {
        view.workspace.agents.iter().find(|known| known.id == agent).map(|known| (known.model.clone(), known.effort.clone()))
    };
    view.follow(&mut client, |view| on(view, "mike").is_some_and(|(model, _)| model != "openai-codex/gpt-5.5")).await;
    assert_eq!(on(&view, "mike"), Some(("openai-codex/gpt-6.2-sol".to_owned(), "off".to_owned())));
    assert_eq!(on(&view, "ana"), Some(("openai-codex/gpt-5.6-sol".to_owned(), "off".to_owned())), "Codex still lists it");
}

/// What the scripted provider's list read last, as Workspace says.
fn read_at(view: &View) -> u64 {
    view.workspace.providers.iter().find(|provider| provider.id == "scripted").map_or(0, |provider| provider.models_fetched_ms)
}

/// A provider just signed in to shows the models Claktory came with until
/// its own list is read: what that first read adds was out already, and
/// isn't news. A later one is, with what it costs on a key.
#[tokio::test]
async fn a_provider_s_first_list_brings_no_news_and_a_later_model_comes_with_its_price() {
    let dir = temp_dir();
    let models = Versions::listing(1, 2);
    models.hold.send_replace(true);
    let (mut client, mut view, _factory) = start(&dir, models.clone()).await;
    mike_on_echo_1(&dir, &mut client, &mut view).await;
    models.hold.send_replace(false);
    view.follow(&mut client, |view| read_at(view) > 0).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(rivets_news(&view).is_empty(), "Echo 2 was out before the list was read: {:?}", rivets_news(&view));

    models.newest.store(3, Ordering::Relaxed);
    read_list(&mut client, &mut view).await;
    view.follow(&mut client, |view| !rivets_news(view).is_empty()).await;
    let news = rivets_news(&view);
    assert_eq!(news.len(), 1, "{news:?}");
    assert!(
        news[0].contains(
            "The person pays Scripted per use. Echo 3 costs $3 per million input tokens and $15 per million output tokens; \
             Echo 1 costs $1 per million input tokens and $5 per million output tokens. Say in the request, in plain words, what moving does to the cost"
        ),
        "{}",
        news[0]
    );
}

/// A newer model waits out the Claktory's first day, the week after the
/// person chose an agent's model, and the agent's work; then it's raised,
/// once.
#[tokio::test]
async fn a_newer_model_waits_for_the_first_day_the_person_s_choice_and_the_agent_s_work() {
    let dir = temp_dir();
    let models = Versions::new(1);
    let (mut client, mut view, _factory) = start_on_first_day(&dir, models.clone()).await;
    mike_on_echo_1(&dir, &mut client, &mut view).await;
    models.newest.store(2, Ordering::Relaxed);
    read_list(&mut client, &mut view).await;
    let held = || -> i64 {
        rusqlite::Connection::open(dir.join("home/factory.db"))
            .expect("factory.db")
            .query_row("SELECT held FROM models_seen WHERE model = 'scripted/echo-2'", [], |row| row.get(0))
            .expect("Echo 2 seen")
    };
    assert_eq!(held(), 1, "held on the first day");

    // The first day over, but the person just chose Mike's model.
    first_day_over(&dir);
    for model in [MODEL, "scripted/echo-1"] {
        let chosen =
            Request::UpdateAgent(v1::UpdateAgent { agent_id: "mike".into(), model: Some(model.into()), ..Default::default() });
        assert!(matches!(apply_request(&mut client, &mut view, chosen).await, Body::Ack(_)));
    }
    read_list(&mut client, &mut view).await;
    assert_eq!(held(), 1, "held: the person chose Echo 1 for Mike just now");

    // Chosen over a week ago, but Mike is at work.
    sql(&dir, &format!("UPDATE models_chosen SET chosen_ms = chosen_ms - {}", 8 * 24 * 3600 * 1000_i64));
    apply_request(&mut client, &mut view, crate::common::send_message("mike", r#"call bash {"command":"sleep 2"}"#)).await;
    view.follow(&mut client, |view| view.agent("mike").status() == v1::AgentStatus::Working).await;
    read_list(&mut client, &mut view).await;
    assert_eq!(held(), 1, "held while Mike works");
    assert!(rivets_news(&view).is_empty());

    // Mike done: raised, once.
    view.follow(&mut client, |view| view.agent("mike").status() == v1::AgentStatus::Idle).await;
    read_list(&mut client, &mut view).await;
    view.follow(&mut client, |view| !rivets_news(view).is_empty()).await;
    assert!(rivets_news(&view)[0].contains(": Echo 2 (scripted/echo-2)"), "{:?}", rivets_news(&view));
    assert_eq!(held(), 0);
    read_list(&mut client, &mut view).await;
    assert_eq!(rivets_news(&view).len(), 1);
}

/// On a new Claktory's first day its agents aren't told of models coming
/// and going: news no one asked for. After it, one note says it all.
#[tokio::test]
async fn models_coming_and_going_are_news_only_after_the_first_day() {
    let dir = temp_dir();
    let models = Versions::new(1);
    let (mut client, mut view, _factory) = start_on_first_day(&dir, models.clone()).await;
    let rivet = Request::UpdateAgent(v1::UpdateAgent {
        agent_id: "rivet".into(),
        model: Some(MODEL.into()),
        effort: Some("off".into()),
        ..Default::default()
    });
    apply_request(&mut client, &mut view, rivet).await;
    apply_request(&mut client, &mut view, Request::SelectAgent(v1::SelectAgent { agent_id: "rivet".into() })).await;
    let replies = |view: &View| view.entries.iter().filter(|entry| matches!(entry.kind, Some(v1::entry::Kind::Assistant(_)))).count();
    let told = |view: &View| {
        view.entries.iter().any(
            |entry| matches!(&entry.kind, Some(v1::entry::Kind::Event(event)) if event.text.contains("Models now available: ") && event.text.contains("scripted/new-1")),
        )
    };
    let say = async |client: &mut Client, view: &mut View, text: &str| {
        let before = replies(view);
        apply_request(client, view, crate::common::send_message("rivet", text)).await;
        view.follow(client, |view| replies(view) > before && view.agent("rivet").status() == v1::AgentStatus::Idle).await;
    };
    say(&mut client, &mut view, "hello").await;
    models.more.lock().expect("lock").push("scripted/new-1".to_owned());
    models.newest.store(2, Ordering::Relaxed);
    read_list(&mut client, &mut view).await;
    view.follow(&mut client, |view| view.workspace.models.iter().any(|model| model.id == "scripted/new-1")).await;
    say(&mut client, &mut view, "again").await;
    assert!(!told(&view), "not on the first day");

    first_day_over(&dir);
    say(&mut client, &mut view, "and again").await;
    assert!(told(&view), "{:?}", crate::common::describe(&view.entries));
}
