//! Apps that hold a role in their organization (interface 09): the org app
//! reaches the organization's documents through claktory:org, every use
//! checked against whoever drives the call (an agent with its grants and
//! its mark, the person acting in a view), never the app; reads only while
//! a view opens or a document changes; a role app's view is one person's;
//! and only Claktory installs these apps, for this Claktory's place. The
//! host is a stand-in that asks what each call tells it to.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use claktory_link::document::Scope;
use claktory_link::signed::public;
use claktory_link::{Key, Place, Principal};
use ed25519_dalek::SigningKey;
use factory_protocol::apps::{self as wire, Frame, frame::Body as Host, org_answer::Answer, org_ask::Ask};
use factory_protocol::v1::{self, client_message::Body as Request, server_message::Body};
use factoryd::Factory;
use factoryd::apps::AppsLink;
use factoryd::feed;
use prost::Message;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

use crate::apps::clapp;
use crate::common::{Client, create_agent, create_project, temp_dir};
use crate::members::{Claktory, claktory, person};

const CATALOG: &str = "https://claktory.com/a2ui/catalog/v1";

const ORG_APP: &str = r#"
id = "org"
name = "Organization"
version = "0.1.0"
world = "claktory:app@1.2"
publisher = "claktory"

[org]
role = "org"
pieces = ["people", "grants", "devices", "door", "deploy"]

[[scopes]]
id = "run"
label = "Run the organization"
tools = ["org_ask"]

[[tools]]
name = "org_ask"
description = "Asks the organization."

[[views]]
id = "people"
title = "People"
"#;

/// A stand-in host for the org app. A tool call's `ask` (and a view
/// action's context `ask`) is one claktory:org function, asked in that
/// call: "read <topic> <scope>", "publish <topic> <scope> <after> <body>",
/// "driver", "may <permission>", "agents", "waiting", "door",
/// "set-door <grant>", "deploy <name> <size> <host> <member|chat>",
/// "deploys". Opening a view reads
/// people and tries to publish it. What each answered is logged and, in a
/// view, pushed to it; an action may push to another surface too (its
/// context's `elsewhere`).
#[derive(Clone, Default)]
pub(crate) struct Stand {
    log: Arc<Mutex<Vec<String>>>,
    out: Arc<Mutex<Option<mpsc::UnboundedSender<Frame>>>>,
    waiting: Arc<Mutex<HashMap<u64, oneshot::Sender<Host>>>>,
    next: Arc<AtomicU64>,
}

impl Stand {
    pub(crate) fn log(&self) -> Vec<String> {
        self.log.lock().expect("log").clone()
    }

    fn note(&self, line: String) {
        self.log.lock().expect("log").push(line);
    }

    pub(crate) async fn wait_for(&self, wanted: impl Fn(&str) -> bool) -> String {
        self.wait_for_after(0, wanted).await
    }

    /// `wait_for`, among the lines logged after the first `logged`.
    pub(crate) async fn wait_for_after(&self, logged: usize, wanted: impl Fn(&str) -> bool) -> String {
        for _ in 0..400 {
            if let Some(line) = self.log().into_iter().skip(logged).find(|line| wanted(line)) {
                return line;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the host never logged it: {:?}", self.log());
    }

    fn send(&self, frame: Frame) {
        if let Some(out) = self.out.lock().expect("out").as_ref() {
            let _ = out.send(frame);
        }
    }

    /// Asks factoryd and waits for its answer.
    async fn ask(&self, body: Host) -> Host {
        let id = 1_000_000 + self.next.fetch_add(1, Ordering::Relaxed);
        let (answer, answered) = oneshot::channel();
        self.waiting.lock().expect("waiting").insert(id, answer);
        self.send(Frame { id, reply_to: 0, body: Some(body) });
        answered.await.expect("factoryd answers")
    }

    async fn org(&self, app: &str, driven: u64, ask: Ask) -> String {
        let asked = wire::OrgAsk { app_id: app.into(), driven, ask: Some(ask) };
        match self.ask(Host::OrgAsk(asked)).await {
            Host::OrgAnswer(wire::OrgAnswer { answer: Some(answer) }) => shown(answer),
            other => panic!("not an OrgAnswer: {other:?}"),
        }
    }

    async fn push(&self, app: &str, surface: &str, driven: u64, message: Value) -> String {
        let push = wire::PushView { app_id: app.into(), surface: surface.into(), message: message.to_string(), driven };
        match self.ask(Host::PushView(push)).await {
            Host::Done(done) if done.error.is_empty() => "pushed".into(),
            Host::Done(done) => done.error,
            other => panic!("not Done: {other:?}"),
        }
    }

    fn launcher(&self) -> factoryd::apps::Launcher {
        let stand = self.clone();
        Arc::new(move || {
            let (ours, theirs) = tokio::io::duplex(1 << 22);
            let (their_read, their_write) = tokio::io::split(theirs);
            tokio::spawn(stand.clone().serve(ours));
            Ok(AppsLink { reader: Box::new(their_read), writer: Box::new(their_write), child: None })
        })
    }

    async fn serve(self, stream: tokio::io::DuplexStream) {
        let (mut read, mut write) = tokio::io::split(stream);
        let (out, mut outgoing) = mpsc::unbounded_channel::<Frame>();
        *self.out.lock().expect("out") = Some(out);
        tokio::spawn(async move {
            while let Some(frame) = outgoing.recv().await {
                let bytes = frame.encode_to_vec();
                if write.write_all(&(bytes.len() as u32).to_be_bytes()).await.is_err() || write.write_all(&bytes).await.is_err() {
                    return;
                }
            }
        });
        loop {
            let mut length = [0u8; 4];
            if read.read_exact(&mut length).await.is_err() {
                return;
            }
            let mut bytes = vec![0; u32::from_be_bytes(length) as usize];
            if read.read_exact(&mut bytes).await.is_err() {
                return;
            }
            let frame = Frame::decode(bytes.as_slice()).expect("a frame");
            let body = frame.body.expect("a body");
            if frame.reply_to != 0 {
                if let Some(waiting) = self.waiting.lock().expect("waiting").remove(&frame.reply_to) {
                    let _ = waiting.send(body);
                }
                continue;
            }
            let stand = self.clone();
            tokio::spawn(async move {
                let reply = stand.handle(body).await;
                stand.send(Frame { id: 0, reply_to: frame.id, body: Some(reply) });
            });
        }
    }

    async fn handle(&self, body: Host) -> Host {
        let done = |error: &str| Host::Done(wire::Done { error: error.to_owned() });
        match body {
            Host::Hello(_) => Host::Ready(wire::Ready {
                version: "stand-in".into(),
                worlds: vec!["claktory:app@1".into(), "claktory:app@1.1".into(), "claktory:app@1.2".into()],
            }),
            Host::Load(load) => {
                self.note(format!("load {} {}", load.app_id, load.org_role));
                done("")
            }
            Host::Start(_) | Host::Stop(_) | Host::Unload(_) => done(""),
            Host::Call(call) => {
                let args: Value = serde_json::from_str(&call.args).expect("JSON");
                let text = self.org(&call.app_id, call.driven, ask(args["ask"].as_str().unwrap_or_default())).await;
                Host::CallResult(wire::CallResult { text, data: String::new(), is_error: false })
            }
            Host::ViewOpen(open) => {
                let read = self.org(&open.app_id, open.driven, ask("read people *")).await;
                let wrote = self.org(&open.app_id, open.driven, ask(r#"publish people * 0 {"people":[]}"#)).await;
                self.note(format!("open {} read: {read}; publish: {wrote}", open.surface));
                let create = json!({"version": "1.0", "createSurface": {"surfaceId": open.surface, "catalogId": CATALOG,
                    "components": [
                        {"id": "root", "component": "Column", "children": ["said", "go"]},
                        {"id": "said", "component": "Text", "text": {"@path": "/said"}},
                        {"id": "go_label", "component": "Text", "text": "Go"},
                        {"id": "go", "component": "Button", "child": "go_label",
                         "action": {"event": {"name": "go", "context": {"ask": {"@path": "/ask"}, "elsewhere": {"@path": "/elsewhere"}}}}},
                    ],
                    "dataModel": {"said": read}}});
                let pushed = self.push(&open.app_id, &open.surface, open.driven, create).await;
                done(if pushed == "pushed" { "" } else { &pushed })
            }
            Host::ViewAction(action) => {
                let message: Value = serde_json::from_str(&action.message).expect("JSON");
                let context = &message["action"]["context"];
                let said = self.org(&action.app_id, action.driven, ask(context["ask"].as_str().unwrap_or("driver"))).await;
                let update = |surface: &str| json!({"version": "1.0", "updateDataModel": {"surfaceId": surface, "path": "/said", "value": said}});
                let here = self.push(&action.app_id, &action.surface, action.driven, update(&action.surface)).await;
                let mut line = format!("action {} said: {said}; here: {here}", action.surface);
                if let Some(elsewhere) = context["elsewhere"].as_str() {
                    let there = self.push(&action.app_id, elsewhere, action.driven, update(elsewhere)).await;
                    line.push_str(&format!("; elsewhere: {there}"));
                }
                self.note(line);
                done("")
            }
            Host::OnDocument(document) => {
                let read = self.org(&document.app_id, document.driven, ask(&format!("read {} {}", document.topic, document.scope))).await;
                let wrote = self.org(&document.app_id, document.driven, ask(r#"publish people * 0 {"people":[]}"#)).await;
                self.note(format!("document {} {} {} read: {read}; publish: {wrote}", document.surface, document.topic, document.version));
                done("")
            }
            Host::ViewClosed(closed) => {
                self.note(format!("closed {}", closed.surface));
                done("")
            }
            other => panic!("the stand-in host got {other:?}"),
        }
    }
}

/// One claktory:org function, from its words.
fn ask(text: &str) -> Ask {
    if let Some(grant) = text.strip_prefix("set-door ") {
        return Ask::SetDoorGrant(grant.to_owned());
    }
    let words: Vec<&str> = text.splitn(5, ' ').collect();
    let word = |n: usize| words.get(n).copied().unwrap_or_default().to_owned();
    match words[0] {
        "read" => Ask::Read(wire::OrgRead { topic: word(1), scope: word(2) }),
        "publish" => Ask::Publish(wire::OrgPublish { topic: word(1), scope: word(2), after: word(3).parse().unwrap_or(0), body: word(4) }),
        "may" => Ask::May(word(1)),
        "agents" => Ask::Agents(wire::OrgNothing {}),
        "waiting" => Ask::Waiting(wire::OrgNothing {}),
        "door" => Ask::Door(wire::OrgNothing {}),
        "pulled" => Ask::Pulled(wire::OrgRead { topic: word(1), scope: word(2) }),
        "deploy" => {
            let role = match word(4).as_str() {
                "chat" => wire::OrgDeployRole::Chat.into(),
                "member" => wire::OrgDeployRole::Member.into(),
                raw => raw.parse().expect("a role, or its number"),
            };
            Ask::Deploy(wire::OrgDeploy { name: word(1), size: word(2), host: word(3), role })
        }
        "deploys" => Ask::Deploys(wire::OrgNothing {}),
        _ => Ask::Driver(wire::OrgNothing {}),
    }
}

/// An answer, in a line.
fn shown(answer: Answer) -> String {
    match answer {
        Answer::Error(error) => match error.kind() {
            wire::OrgErrorKind::Stale => format!("stale {}", error.stale),
            kind => format!("{kind:?} {}", error.text).trim().to_owned(),
        },
        Answer::None(_) => "none".into(),
        Answer::Belonging(belonging) => format!("belonging {}", belonging.role),
        Answer::Driver(driver) => format!("driver {driver}"),
        Answer::May(may) => format!("may {may}"),
        Answer::Document(document) => format!("document {}", document.version),
        Answer::Published(version) => format!("published {version}"),
        Answer::Waiting(list) => format!("waiting {}", list.devices.len()),
        Answer::Decided(_) => "decided".into(),
        Answer::Agents(list) => format!("agents {}", list.agents.iter().map(|agent| agent.id.as_str()).collect::<Vec<_>>().join(",")),
        Answer::Release(release) => format!("release {release}"),
        Answer::Door(door) => format!("door {:?} {}", door.phase(), door.notices.join("|")).trim().to_owned(),
        Answer::DoorSet(_) => "door set".into(),
        Answer::Pulled(list) => {
            let claktories: Vec<String> = list
                .claktories
                .iter()
                .map(|pulled| format!("{}:{}:{}:{}", &pulled.claktory[..4], pulled.holds, pulled.seen_at, if pulled.behind { "behind" } else { "fine" }))
                .collect();
            format!("pulled {} every {} {}", list.current, list.every, claktories.join(",")).trim().to_owned()
        }
        Answer::Deploying(id) => format!("deploying {id}"),
        Answer::Deploys(list) => {
            let each =
                |deploying: &wire::OrgDeploying| format!("{} {:?} {}", deploying.name, deploying.state(), deploying.why).trim().to_owned();
            format!("deploys {}", list.deploys.iter().map(each).collect::<Vec<_>>().join("|"))
        }
    }
}

pub(crate) struct Org {
    pub(crate) claktory: Claktory,
    pub(crate) org: Key,
    pub(crate) stand: Stand,
}

impl Org {
    fn place(&self) -> String {
        format!("claktory:{}", self.claktory.here.hex())
    }

    /// The grants on the org Claktory: its admin's, its owner's (with the
    /// org app to manage), and `more`, each {"who", and a bundle or a
    /// permission}.
    pub(crate) fn grant(&self, more: &[Value]) -> u64 {
        let owner = Principal::owner_of(self.claktory.here).to_string();
        let mut grants = vec![
            json!({"who": person("cto@urcompany.com", self.org), "bundle": "admin"}),
            json!({"who": owner, "bundle": "owner"}),
            json!({"who": owner, "permission": "org.deploy.write"}),
        ];
        grants.extend(more.iter().cloned());
        for grant in &mut grants {
            grant["place"] = json!(self.place());
        }
        let scope = Scope::Place(Place::Claktory(self.claktory.here));
        feed::publish(&self.claktory.factory, "grants", scope, json!({"grants": grants})).expect("grants")
    }

    pub(crate) fn agent(&self, id: &str) -> String {
        Principal::Agent { id: id.into(), claktory: self.claktory.here }.to_string()
    }

    pub(crate) fn person(&self, name: &str) -> Principal {
        Principal::org_person(&format!("{name}@urcompany.com"), self.org).expect("a person")
    }

    pub(crate) async fn ask(&self, agent: &str, what: &str) -> String {
        let factory = &self.claktory.factory;
        factory.call_app_tool_for_test("org", "org_ask", json!({"ask": what}), agent).await.unwrap_or_else(|why| why)
    }

    fn people_version(&self) -> u64 {
        feed::held_for_tests(&self.claktory.factory)
            .into_iter()
            .find(|(topic, _, _)| topic == "people")
            .map_or(0, |(_, _, version)| version)
    }
}

/// The org Claktory, with the org app installed by Claktory itself (signed
/// with a key the test counts as Claktory's) and running, Rivet given its
/// tool, and people published.
pub(crate) async fn org() -> Org {
    let claktory = claktory().await;
    let key = feed::found_for_tests(&claktory.factory).expect("founded");
    let people = json!({"people": [{"email": "ana@urcompany.com", "sub": "g-ana"}, {"email": "bea@urcompany.com", "sub": "g-bea"}]});
    feed::publish(&claktory.factory, "people", Scope::Everyone, people).expect("people");
    let stand = Stand::default();
    let mut org = Org { claktory, org: key, stand };
    org.grant(&[]);
    let dir = temp_dir();
    org.claktory.client.ok(create_project("Ops", &dir.join("ops"))).await;
    org.claktory.client.ok(create_agent("ops", "Ivo", "")).await;
    shipped(&org.claktory.factory, &dir, ORG_APP);
    org.claktory.factory.set_apps_host(org.stand.launcher());
    running(&mut org.claktory.client, "org").await;
    let grant = v1::GrantApp { app_id: "org".into(), agent_id: "ivo".into(), scopes: vec!["run".into()] };
    org.claktory.client.ok(Request::GrantApp(grant.clone())).await;
    org.claktory.client.ok(Request::GrantApp(v1::GrantApp { agent_id: "rivet".into(), ..grant })).await;
    org
}

/// Ships `manifest` as one of Claktory's own apps in a folder of its own.
fn shipped(factory: &Arc<Factory>, dir: &std::path::Path, manifest: &str) {
    let key = SigningKey::from_bytes(&[11; 32]);
    factoryd::apps::trust_key_for_tests(&STANDARD.encode(key.verifying_key().as_bytes()));
    let folder = dir.join("shipped");
    std::fs::create_dir_all(&folder).expect("folder");
    let id = manifest.lines().find_map(|line| line.strip_prefix("id = ")).expect("an id").trim_matches('"');
    std::fs::write(folder.join(format!("{id}.clapp")), clapp(manifest, b"\0asm\x01\0\0\0 stand-in", &key)).expect("shipped");
    factoryd::apps::bundled::set_folder_for_test(factory, folder);
}

/// Waits until the Workspace shows `app` running.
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

pub(crate) fn surface_of(body: Body) -> v1::AppSurface {
    match body {
        Body::AppSurface(surface) => surface,
        other => panic!("expected AppSurface, got {other:?}"),
    }
}

pub(crate) fn open_people() -> v1::OpenAppView {
    v1::OpenAppView { app_id: "org".into(), view: "people".into(), params: "{}".into(), catalogs: vec![CATALOG.into()] }
}

pub(crate) fn go(surface: &str, data: Value) -> v1::AppViewAction {
    let message = json!({"version": "1.0", "action": {"name": "go", "surfaceId": surface, "sourceComponentId": "go",
        "timestamp": "2026-11-29T10:00:00Z", "context": data}});
    v1::AppViewAction { surface_id: surface.into(), message: message.to_string() }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_uses_the_organization_only_as_far_as_its_own_grants_and_mark_allow() {
    let org = org().await;
    assert!(org.stand.log().contains(&"load org org".to_owned()), "{:?}", org.stand.log());
    let before = org.people_version();
    let people = r#"{"people":[{"email":"ana@urcompany.com","sub":"g-ana"}]}"#;
    let publish = format!("publish people * {before} {people}");

    // Without a grant: refused, and nothing signed.
    assert_eq!(org.ask("ivo", "read people *").await, "NotGranted org.people.read");
    assert_eq!(org.ask("ivo", &publish).await, "NotGranted org.people.write");
    assert_eq!(org.people_version(), before);
    assert_eq!(org.ask("ivo", "driver").await, format!("driver {}", org.agent("ivo")));
    assert_eq!(org.ask("ivo", "may org.people.write").await, "may false");
    assert_eq!(org.ask("ivo", "may org.nonsense").await, "may false");

    // Given people's write: it publishes, only on what it read.
    org.grant(&[json!({"who": org.agent("ivo"), "permission": "org.people.write"}), json!({"who": org.agent("ivo"), "permission": "org.people.read"})]);
    assert_eq!(org.ask("ivo", "may org.people.write").await, "may true");
    assert_eq!(org.ask("ivo", "read people *").await, format!("document {before}"));
    assert_eq!(org.ask("ivo", &format!("publish people * {} {people}", before - 1)).await, format!("stale {before}"));
    assert_eq!(org.people_version(), before, "an old read changes nothing");
    let said = org.ask("ivo", &publish).await;
    let version: u64 = said.strip_prefix("published ").and_then(|version| version.parse().ok()).expect(&said);
    assert_eq!(org.people_version(), version);
    assert_eq!(org.ask("ivo", "read grants *").await, "NotGranted org.grants.read", "only what it was given");
    assert_eq!(org.ask("ivo", "agents").await, "NotGranted org.grants.read");
    assert_eq!(org.ask("ivo", &format!("read admission {}", org.place())).await, "NotGranted org.admission.read", "the app wasn't given admission");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_a_person_gives_grants_to_anyone_but_people() {
    let org = org().await;
    org.grant(&[json!({"who": org.agent("ivo"), "permission": "org.grants.write"})]);
    let in_force = feed::held_for_tests(&org.claktory.factory)
        .into_iter()
        .find(|(topic, _, _)| topic == "grants")
        .map(|(_, _, version)| version)
        .expect("grants");
    let owner = Principal::owner_of(org.claktory.here).to_string();
    let records = |more: Value| -> String {
        let mut grants = vec![
            json!({"who": person("cto@urcompany.com", org.org), "bundle": "admin", "place": org.place()}),
            json!({"who": owner, "bundle": "owner", "place": org.place()}),
            json!({"who": owner, "permission": "org.deploy.write", "place": org.place()}),
            json!({"who": org.agent("ivo"), "permission": "org.grants.write", "place": org.place()}),
        ];
        grants.push(more);
        json!({"grants": grants}).to_string()
    };
    let scope = org.place();
    let to_rivet = records(json!({"who": org.agent("rivet"), "permission": "org.people.write", "place": org.place()}));
    assert_eq!(org.ask("ivo", &format!("publish grants {scope} {in_force} {to_rivet}")).await, "NotGranted only a person gives these grants");
    let unparsed = records(json!({"who": "person:bea", "bundle": "visitor", "place": org.place()}));
    assert!(org.ask("ivo", &format!("publish grants {scope} {in_force} {unparsed}")).await.starts_with("Invalid"), "a who that doesn't parse");

    // The giver and the time are Claktory's: a new grant is the driver's,
    // now; one in force keeps its own.
    let claimed = json!({"who": person("bea@urcompany.com", org.org), "bundle": "visitor", "place": org.place(), "by": person("cto@urcompany.com", org.org), "at": 1});
    let mut to_bea: Value = serde_json::from_str(&records(claimed)).unwrap();
    to_bea["grants"][0]["by"] = json!("agent:someone-else");
    let said = org.ask("ivo", &format!("publish grants {scope} {in_force} {to_bea}")).await;
    assert!(said.starts_with("published "), "a person's grant it may give: {said}");
    let held = feed::document_for_tests(&org.claktory.factory, "grants", &Scope::Place(Place::Claktory(org.claktory.here))).expect("grants");
    let by = |who: &str| -> (String, i64) {
        let record = held["grants"].as_array().unwrap().iter().find(|record| record["who"] == who).expect(who);
        (record["by"].as_str().unwrap_or_default().to_owned(), record["at"].as_i64().unwrap_or_default())
    };
    let (giver, when) = by(&person("bea@urcompany.com", org.org));
    assert_eq!(giver, org.agent("ivo"));
    assert!(when > 1_700_000_000, "{when}");
    assert_eq!(by(&person("cto@urcompany.com", org.org)), (String::new(), 0), "unchanged, as it was");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_view_is_one_persons_reads_as_it_opens_and_writes_only_in_an_action() {
    let org = org().await;
    org.grant(&[json!({"who": person("ana@urcompany.com", org.org), "bundle": "admin"}), json!({"who": person("bea@urcompany.com", org.org), "permission": "enter"})]);
    let factory = &org.claktory.factory;
    let ana = factory.app_viewer_of_for_test("ana-phone", org.person("ana"));
    let bea = factory.app_viewer_of_for_test("bea-phone", org.person("bea"));

    // Each opens their own; Ana's reads people as she opens it, and its
    // publish is refused even though she may write.
    let anas = surface_of(ana.open(factory, &open_people()));
    let beas = surface_of(bea.open(factory, &open_people()));
    assert_ne!(anas.surface_id, beas.surface_id, "two people, two surfaces");
    let opened = org.stand.wait_for(|line| line.starts_with(&format!("open {}", anas.surface_id))).await;
    assert!(opened.contains("read: document") && opened.ends_with("publish: NoDriver"), "{opened}");
    let theirs = org.stand.wait_for(|line| line.starts_with(&format!("open {}", beas.surface_id))).await;
    assert!(theirs.contains("read: NotGranted org.people.read"), "{theirs}");

    // Ana acts: she drives it, writes, and her pushes reach her surface alone.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = org.people_version();
    let people = r#"{"people":[{"email":"ana@urcompany.com","sub":"g-ana"}]}"#;
    let acted = ana.act(factory, &go(&anas.surface_id, json!({"ask": format!("publish people * {before} {people}"), "elsewhere": beas.surface_id})));
    assert!(matches!(acted, Body::Ack(_)), "{acted:?}");
    let line = org.stand.wait_for(|line| line.starts_with(&format!("action {}", anas.surface_id))).await;
    assert!(line.contains("said: published ") && line.contains("here: pushed") && line.contains("elsewhere: The surface"), "{line}");
    assert!(org.people_version() > before);
    // Bea can't act in Ana's.
    let refused = bea.act(factory, &go(&anas.surface_id, json!({"ask": "driver"})));
    assert!(matches!(refused, Body::Error(_)), "{refused:?}");
    // Nor does a call no one drives (a timer, say) push to a surface
    // that's one person's (D6-2).
    let update = json!({"version": "1.0", "updateDataModel": {"surfaceId": anas.surface_id, "path": "/said", "value": "from a timer"}});
    let timer = org.stand.push("org", &anas.surface_id, 0, update).await;
    assert!(timer.contains("isn't open for whoever"), "{timer}");

    // A document changing reaches each surface its person may read,
    // driven by them, reading only.
    let document = org.stand.wait_for(|line| line.starts_with(&format!("document {} people", anas.surface_id))).await;
    assert!(document.contains("read: document") && document.ends_with("publish: NoDriver"), "{document}");
    assert!(!org.stand.log().iter().any(|line| line.starts_with(&format!("document {}", beas.surface_id))), "Bea may not read people");

    // Ana no longer an admin: her surface closes.
    org.grant(&[json!({"who": person("ana@urcompany.com", org.org), "permission": "enter"})]);
    org.stand.wait_for(|line| *line == format!("closed {}", anas.surface_id)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_no_one_drives_reads_and_writes_nothing() {
    let org = org().await;
    let stand = &org.stand;
    for what in ["read people *", "driver", r#"publish people * 0 {"people":[]}"#, "may enter"] {
        let said = stand.org("org", 0, ask(what)).await;
        assert!(["NoDriver", "none", "may false"].contains(&said.as_str()), "{what}: {said}");
    }
    // A token that ended, or another app's, is no one's either.
    assert_eq!(stand.org("org", 987_654, ask("read people *")).await, "NoDriver");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_person_installs_no_app_that_holds_a_role() {
    let org = org().await;
    // Signed as Claktory's own is: still not the person's to install.
    let key = SigningKey::from_bytes(&[11; 32]);
    let bundle = clapp(ORG_APP, b"\0asm\x01\0\0\0 stand-in", &key);
    let mut client = Client::connect(org.claktory.addr).await.0;
    let reviewed = client
        .request(Request::InstallLocalApp(v1::InstallLocalApp { content: bundle, ..Default::default() }))
        .await
        .body;
    let Body::Error(refused) = reviewed else { panic!("refused: {reviewed:?}") };
    assert!(refused.message.contains("comes with your organization"), "{}", refused.message);
    // Under another key, its id isn't the other app's to take: the one
    // installed is Claktory's own.
    let other = clapp(ORG_APP, b"\0asm\x01\0\0\0 stand-in", &SigningKey::from_bytes(&[12; 32]));
    let reviewed = client.request(Request::InstallLocalApp(v1::InstallLocalApp { content: other, ..Default::default() })).await.body;
    let Body::Error(refused) = reviewed else { panic!("refused: {reviewed:?}") };
    assert_eq!(
        refused.message,
        "This Organization comes from a different publisher than the one installed. To install it, uninstall that one first."
    );
    let shipped = client.request(Request::InstallLocalApp(v1::InstallLocalApp { bundled: "org".into(), ..Default::default() })).await.body;
    assert!(matches!(shipped, Body::Error(_)), "not from the Marketplace either: {shipped:?}");
    let (_, workspace, _) = Client::connect(org.claktory.addr).await;
    assert!(!workspace.bundled_apps.iter().any(|app| app.id == "org"), "never offered");
}

const MEMBER_APP: &str = r#"
id = "member"
name = "Membership"
version = "0.1.0"
world = "claktory:app@1.2"
publisher = "claktory"

[org]
role = "member"

[[views]]
id = "membership"
title = "Membership"
"#;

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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_owner_of_a_member_opens_its_app_and_can_neither_stop_uninstall_nor_hand_it_to_an_agent() {
    let org = claktory().await;
    let mut member = claktory().await;
    let key = feed::found_for_tests(&org.factory).expect("founded");
    let org_addresses = reached(&org.factory).await;
    feed::join_for_tests(&member.factory, key, org.here, org_addresses.clone()).expect("joined");
    let directory = json!({"places": [
        {"id": org.here.hex(), "role": "org", "addresses": org_addresses},
        {"id": member.here.hex(), "role": "member", "addresses": reached(&member.factory).await},
    ]});
    feed::publish(&org.factory, "directory", Scope::Everyone, directory).expect("directory");
    let place = format!("claktory:{}", member.here.hex());
    let owner = json!({"grants": [{"who": Principal::owner_of(member.here).to_string(), "bundle": "owner", "place": place}]});
    let version = feed::publish(&org.factory, "grants", Scope::Place(Place::Claktory(member.here)), owner).expect("grants");
    for _ in 0..200 {
        if feed::held_for_tests(&member.factory).iter().any(|(topic, _, held)| topic == "grants" && *held == version) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        feed::held_for_tests(&member.factory).iter().any(|(topic, _, held)| topic == "grants" && *held == version),
        "the member never got its grants: {:?}",
        feed::held_for_tests(&member.factory)
    );

    let stand = Stand::default();
    let dir = temp_dir();
    member.client.ok(create_project("Ops", &dir.join("ops"))).await;
    member.client.ok(create_agent("ops", "Ivo", "")).await;
    shipped(&member.factory, &dir, MEMBER_APP);
    member.factory.set_apps_host(stand.launcher());
    stand.wait_for(|line| line == "load member member").await;
    running(&mut member.client, "member").await;

    let open = v1::OpenAppView { app_id: "member".into(), view: "membership".into(), params: "{}".into(), catalogs: vec![CATALOG.into()] };
    let opened = member.client.request(Request::OpenAppView(open)).await.body;
    assert!(matches!(opened, Body::AppSurface(_)), "the owner reads it: {opened:?}");

    let refusals = [
        Request::SetAppRunning(v1::SetAppRunning { id: "member".into(), running: false }),
        Request::UninstallApp(v1::UninstallApp { id: "member".into(), ..Default::default() }),
        Request::GrantApp(v1::GrantApp { app_id: "member".into(), agent_id: "ivo".into(), scopes: Vec::new() }),
    ];
    for request in refusals {
        let reply = member.client.request(request.clone()).await.body;
        assert!(matches!(&reply, Body::Error(error) if error.code == v1::ErrorCode::NoGrant as i32), "{request:?}: {reply:?}");
    }
    let (_, workspace, _) = Client::connect(member.addr).await;
    let app = workspace.apps.iter().find(|app| app.id == "member").expect("the owner still sees it");
    assert_eq!(app.state(), v1::AppState::Running, "still running");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_door_grant_is_a_persons_with_the_doors_write_and_its_claim_never_comes_back() {
    let org = org().await;
    let factory = &org.claktory.factory;
    let grant = json!({"v": 1, "door": "https://door.example.com/org/", "claim": "the-claim-itself"}).to_string();
    let set = format!("set-door {grant}");
    assert_eq!(org.ask("ivo", "door").await, "NotGranted org.door.read");
    assert_eq!(org.ask("ivo", &set).await, "NotGranted org.door.write");

    // An agent given the door's write reads it, but where the door sends
    // the organization's lists is a person's decision (D6-3).
    org.grant(&[json!({"who": org.agent("ivo"), "permission": "org.door.read"}), json!({"who": org.agent("ivo"), "permission": "org.door.write"})]);
    assert_eq!(org.ask("ivo", "door").await, "door None");
    assert_eq!(org.ask("ivo", &set).await, "NotGranted only a person gives the door a new grant");
    assert_eq!(factoryd::org::door::state_for_tests(factory), factoryd::org::door::DoorState::None);

    // A person with it sets it, in an action of their own view.
    org.grant(&[
        json!({"who": person("ana@urcompany.com", org.org), "bundle": "admin"}),
        json!({"who": org.agent("ivo"), "permission": "org.door.read"}),
    ]);
    let ana = factory.app_viewer_of_for_test("ana-phone", org.person("ana"));
    let anas = surface_of(ana.open(factory, &open_people()));
    org.stand.wait_for(|line| line.starts_with(&format!("open {}", anas.surface_id))).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut said = Vec::new();
    for ask in ["set-door {\"v\": 1}".to_owned(), format!("set-door {}", json!({"v": 1, "door": "http://door.example.com/", "claim": "c"})), set] {
        let before = org.stand.log().len();
        assert!(matches!(ana.act(factory, &go(&anas.surface_id, json!({"ask": ask}))), Body::Ack(_)));
        let line = org.stand.wait_for_after(before, |line| line.starts_with(&format!("action {}", anas.surface_id))).await;
        said.push(line);
    }
    assert!(said[0].contains("said: Invalid This isn't a door grant."), "{said:?}");
    assert!(said[1].contains("said: Invalid The door grant's door must be"), "{said:?}");
    assert!(said[2].contains("said: door set"), "{said:?}");
    assert_eq!(factoryd::org::door::state_for_tests(factory), factoryd::org::door::DoorState::Claiming);
    assert!(factoryd::org::door::claim_held_for_tests(factory));
    let read = org.ask("ivo", "door").await;
    assert_eq!(read, "door Claiming", "it still reads");
    assert!(!read.contains("the-claim-itself"));
}

/// A key active in the directory is one of the organization's Claktories,
/// and the one marked "org" its own: only a person lists a new one, brings
/// one back from the archive or moves that mark; an agent with the
/// directory's write renames, archives or moves one between member and
/// chat (D6-4). A place's id is an endpoint's key of full order, whoever
/// publishes it (D6-5).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_a_person_lists_a_new_claktory_in_the_directory() {
    let org = org().await;
    let factory = &org.claktory.factory;
    let here = org.claktory.here.hex();
    let build = public(&SigningKey::from_bytes(&[21; 32])).hex();
    let old = public(&SigningKey::from_bytes(&[22; 32])).hex();
    let place = |id: &str, name: &str, role: &str, archived: bool| json!({"id": id, "name": name, "role": role, "archived": archived});
    let listed = |places: Vec<Value>| json!({"name": "Acme", "places": places}).to_string();
    let start = listed(vec![place(&here, "HQ", "org", false), place(&old, "Old", "member", true)]);
    let mut version = feed::publish(factory, "directory", Scope::Everyone, serde_json::from_str(&start).unwrap()).expect("directory");
    org.grant(&[json!({"who": org.agent("ivo"), "permission": "org.deploy.write"}), json!({"who": org.agent("ivo"), "permission": "org.deploy.read"})]);
    let refusal =
        "NotGranted only a person adds a Claktory to the organization, brings one back, says which is its own or makes one its chat Claktory";

    // Refused to an agent: a new one, one brought back, the mark moved, a
    // place made the chat Claktory, whose visitors the admins become.
    let with_build = listed(vec![place(&here, "HQ", "org", false), place(&old, "Old", "member", true), place(&build, "Build", "member", false)]);
    let brought_back = listed(vec![place(&here, "HQ", "org", false), place(&old, "Old", "member", false)]);
    let moved = listed(vec![place(&here, "HQ", "member", false), place(&old, "Old", "org", true)]);
    let made_chat = listed(vec![place(&here, "HQ", "org", false), place(&old, "Old", "chat", true)]);
    for body in [&with_build, &brought_back, &moved, &made_chat] {
        assert_eq!(org.ask("ivo", &format!("publish directory * {version} {body}")).await, refusal, "{body}");
    }
    // Nor where the Claktories look each other up (D6-7), while their
    // addresses, hints under their keys, are its to change.
    let looked_up = json!({"name": "Acme", "places": [place(&here, "HQ", "org", false), place(&old, "Old", "member", true)], "lookup": "https://lookup.example.com/"});
    assert_eq!(
        org.ask("ivo", &format!("publish directory * {version} {looked_up}")).await,
        "NotGranted only a person changes where the organization's Claktories look each other up"
    );
    // Nor the relays they all go through.
    let relayed = json!({"name": "Acme", "places": [place(&here, "HQ", "org", false), place(&old, "Old", "member", true)], "relays": ["https://relay.example.com/"]});
    assert_eq!(org.ask("ivo", &format!("publish directory * {version} {relayed}")).await, "NotGranted only a person changes the organization's relays");
    // Its own to do: renaming, archiving, chat back to member, addresses.
    let chat = listed(vec![place(&here, "HQ", "org", false), place(&old, "Old", "chat", true)]);
    version = feed::publish(factory, "directory", Scope::Everyone, serde_json::from_str(&chat).unwrap()).expect("a person's");
    for body in [
        json!({"name": "Acme", "places": [
            {"id": here, "name": "HQ", "role": "org", "addresses": ["10.0.0.9:7600"]}, place(&old, "Old", "chat", true)]})
        .to_string(),
        listed(vec![place(&here, "Head office", "org", false), place(&old, "Old", "chat", true)]),
        listed(vec![place(&here, "Head office", "org", false), place(&old, "Old", "member", true)]),
        listed(vec![place(&here, "Head office", "org", false)]),
    ] {
        let said = org.ask("ivo", &format!("publish directory * {version} {body}")).await;
        assert!(said.starts_with("published "), "{body}: {said}");
        version = said["published ".len()..].parse().expect("a version");
    }

    // Two chat Claktories: refused, whoever publishes it.
    let two = json!({"name": "Acme", "places": [place(&here, "HQ", "org", false), place(&old, "Old", "chat", false), place(&build, "Build", "chat", false)]});
    assert!(feed::publish(factory, "directory", Scope::Everyone, two).is_err_and(|why| why.contains("one chat Claktory at most")));
    let one_archived = json!({"name": "Acme", "places": [place(&here, "Head office", "org", false), place(&old, "Old", "chat", true), place(&build, "Build", "chat", false)]});
    version = feed::publish(factory, "directory", Scope::Everyone, one_archived).expect("one of them archived");

    // Not an endpoint's key, or one of small order: refused, whoever publishes it.
    let not_a_point = (0..=255u8)
        .map(|byte| Key([byte; 32]))
        .find(|key| ed25519_dalek::VerifyingKey::from_bytes(&key.0).is_err())
        .expect("a 32-byte string that's no Ed25519 point");
    let mut identity = [0u8; 32];
    identity[0] = 1;
    for bogus in [not_a_point, Key(identity)] {
        let body = json!({"name": "Acme", "places": [{"id": here, "role": "org"}, {"id": bogus.hex(), "role": "member"}]});
        assert!(feed::publish(factory, "directory", Scope::Everyone, body).is_err_and(|why| why.contains("isn't an endpoint")), "{}", bogus.hex());
    }

    // A person does all three, in an action of their own view.
    org.grant(&[json!({"who": person("ana@urcompany.com", org.org), "bundle": "admin"})]);
    let ana = factory.app_viewer_of_for_test("ana-phone", org.person("ana"));
    let anas = surface_of(ana.open(factory, &open_people()));
    org.stand.wait_for(|line| line.starts_with(&format!("open {}", anas.surface_id))).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    for body in [
        listed(vec![place(&here, "HQ", "org", false), place(&build, "Build", "member", false)]),
        listed(vec![place(&here, "HQ", "org", false), place(&build, "Build", "member", false), place(&old, "Old", "member", false)]),
        listed(vec![place(&here, "HQ", "member", false), place(&build, "Build", "org", false), place(&old, "Old", "member", false)]),
    ] {
        let before = org.stand.log().len();
        let ask = format!("publish directory * {version} {body}");
        assert!(matches!(ana.act(factory, &go(&anas.surface_id, json!({"ask": ask}))), Body::Ack(_)));
        let line = org.stand.wait_for_after(before, |line| line.starts_with(&format!("action {}", anas.surface_id))).await;
        let said = line.split("said: ").nth(1).and_then(|said| said.split(';').next()).unwrap_or_default();
        version = said.strip_prefix("published ").and_then(|version| version.parse().ok()).unwrap_or_else(|| panic!("{line}"));
    }
}

/// Where each of the organization's Claktories stands with a document (15):
/// every one the directory lists for it, but the org Claktory and the
/// archived ones, by endpoint, for whoever reads the topic and the
/// directory.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_org_app_reads_where_each_claktory_stands_with_a_document() {
    let org = org().await;
    let factory = &org.claktory.factory;
    let here = org.claktory.here.hex();
    let keys: Vec<Key> = [31u8, 32, 33].iter().map(|byte| public(&SigningKey::from_bytes(&[*byte; 32]))).collect();
    let mut members = [keys[0], keys[1]];
    members.sort_by_key(|key| key.hex());
    let place = |id: &str, role: &str, archived: bool| json!({"id": id, "name": &id[..6], "role": role, "archived": archived});
    let directory = json!({"name": "Acme", "places": [
        place(&members[1].hex(), "member", false), place(&here, "org", false),
        place(&members[0].hex(), "chat", false), place(&keys[2].hex(), "member", true)]});
    feed::publish(factory, "directory", Scope::Everyone, directory).expect("directory");
    let people = org.people_version();

    assert_eq!(org.ask("ivo", "pulled people *").await, "NotGranted org.people.read");
    org.grant(&[json!({"who": org.agent("ivo"), "permission": "org.people.read"})]);
    assert_eq!(org.ask("ivo", "pulled people *").await, "NotGranted org.deploy.read", "it names the organization's Claktories");
    org.grant(&[json!({"who": org.agent("ivo"), "permission": "org.people.read"}), json!({"who": org.agent("ivo"), "permission": "org.deploy.read"})]);
    let short = |key: &Key| key.hex()[..4].to_owned();
    // Neither has pulled; just signed, neither is behind yet.
    assert_eq!(
        org.ask("ivo", "pulled people *").await,
        format!("pulled {people} every 600 {}:0:0:fine,{}:0:0:fine", short(&members[0]), short(&members[1]))
    );
    // One pulled it, one pulled only what came before: neither is behind
    // within a pull interval of its pull.
    feed::seen_for_tests(factory, members[0], &[("people/*", people)]);
    feed::seen_for_tests(factory, members[1], &[("people/*", people - 1)]);
    let said = org.ask("ivo", "pulled people *").await;
    let rows: Vec<&str> = said.split(' ').nth(4).unwrap_or_default().split(',').collect();
    assert_eq!(rows.len(), 2, "{said}");
    assert!(rows[0].starts_with(&format!("{}:{people}:", short(&members[0]))) && rows[0].ends_with(":fine"), "{said}");
    assert!(rows[1].starts_with(&format!("{}:{}:", short(&members[1]), people - 1)) && rows[1].ends_with(":fine"), "{said}");
    assert!(!rows[0].contains(":0:fine"), "when it pulled: {said}");
    // No such document, a scope that isn't one, a topic that isn't one.
    assert_eq!(org.ask("ivo", &format!("pulled people claktory:{}", members[0].hex())).await, "none");
    assert!(org.ask("ivo", "pulled people nowhere").await.starts_with("Invalid"));
    assert!(org.ask("ivo", "pulled seats *").await.starts_with("Invalid"));
}

/// Each write an agent makes in the organization is kept for good, naming
/// it and whoever gave it the grant it used; a person's goes in their
/// Device activity instead.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_writes_are_kept_for_good_with_who_gave_it_the_grant() {
    let org = org().await;
    let factory = &org.claktory.factory;
    let cto = person("cto@urcompany.com", org.org);
    org.grant(&[
        json!({"who": org.agent("ivo"), "permission": "org.people.write", "by": cto, "at": 1}),
        json!({"who": org.agent("ivo"), "permission": "org.people.read"}),
        json!({"who": person("ana@urcompany.com", org.org), "bundle": "admin"}),
    ]);
    let people = r#"{"people":[{"email":"ana@urcompany.com","sub":"g-ana"}]}"#;
    let said = org.ask("ivo", &format!("publish people * {} {people}", org.people_version())).await;
    let version: u64 = said.strip_prefix("published ").and_then(|version| version.parse().ok()).expect(&said);
    assert_eq!(org.ask("ivo", &format!("publish people * 1 {people}")).await, format!("stale {version}"), "refused, so not kept");
    let kept = factoryd::org::history::agent_writes_for_tests(factory);
    assert_eq!(kept, [(org.agent("ivo"), "publish".to_owned(), format!("people * v{version}"), vec![cto.clone()])]);

    // A person's own write isn't kept here.
    let ana = factory.app_viewer_of_for_test("ana-phone", org.person("ana"));
    let anas = surface_of(ana.open(factory, &open_people()));
    org.stand.wait_for(|line| line.starts_with(&format!("open {}", anas.surface_id))).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = org.stand.log().len();
    let ask = format!("publish people * {} {people}", org.people_version());
    assert!(matches!(ana.act(factory, &go(&anas.surface_id, json!({"ask": ask}))), Body::Ack(_)));
    let line = org.stand.wait_for_after(before, |line| line.starts_with(&format!("action {}", anas.surface_id))).await;
    assert!(line.contains("said: published "), "{line}");
    assert_eq!(factoryd::org::history::agent_writes_for_tests(factory).len(), 1);

    // And nothing kept is ever changed or deleted.
    assert!(!factoryd::org::history::agent_writes_changed_for_tests(factory));
    assert_eq!(factoryd::org::history::agent_writes_for_tests(factory), kept);

    // A write whose record can't be kept stands, and the admins are told.
    factoryd::org::history::refuse_agent_writes_for_tests(factory);
    let said = org.ask("ivo", &format!("publish people * {} {people}", org.people_version())).await;
    assert!(said.starts_with("published "), "{said}");
    assert_eq!(factoryd::org::history::agent_writes_for_tests(factory), kept);
    let alerts = factoryd::vault::org_share::alerts_for_tests(factory);
    assert!(alerts.iter().any(|alert| alert.starts_with("An agent's change to your organization wasn't recorded.")), "{alerts:?}");
}

/// A device listed in people gets a pass without proving who holds it, so
/// whoever drives a publish of people, a person included, lists no device
/// anywhere it wasn't listed and takes none off the revoked list; dropping
/// one, or revoking more, is theirs to do.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_one_lists_a_device_by_publishing_people() {
    let org = org().await;
    let factory = &org.claktory.factory;
    let key = |n: u8| public(&SigningKey::from_bytes(&[n; 32])).hex();
    let (phone, laptop, stolen) = (key(31), key(32), key(33));
    let ana = |devices: &[&str]| {
        json!({"email": "ana@urcompany.com", "sub": "g-ana", "devices": devices.iter().map(|key| json!({"key": key, "name": "A device"})).collect::<Vec<_>>()})
    };
    let bo = |devices: &[&str]| {
        json!({"email": "bo@urcompany.com", "sub": "g-bo", "devices": devices.iter().map(|key| json!({"key": key, "name": "A device"})).collect::<Vec<_>>()})
    };
    let listed = |people: Vec<Value>, revoked: &[&str]| json!({"people": people, "revoked_devices": revoked}).to_string();
    let start: Value = serde_json::from_str(&listed(vec![ana(&[&phone]), bo(&[])], &[&stolen])).unwrap();
    feed::publish(factory, "people", Scope::Everyone, start).expect("people");
    org.grant(&[
        json!({"who": org.agent("ivo"), "permission": "org.people.write"}),
        json!({"who": person("cto@urcompany.com", org.org), "bundle": "admin"}),
    ]);
    let devices = "NotGranted only a person's own sign-in or a decision on a waiting device lists a device";
    let revoked = "NotGranted a device the organization took back stays taken back";
    for (body, refusal) in [
        (listed(vec![ana(&[&phone, &laptop]), bo(&[])], &[&stolen]), devices),
        (listed(vec![ana(&[]), bo(&[&phone])], &[&stolen]), devices),
        (listed(vec![ana(&[&phone]), bo(&[])], &[]), revoked),
    ] {
        assert_eq!(org.ask("ivo", &format!("publish people * {} {body}", org.people_version())).await, refusal, "{body}");
    }

    // Not even a person, in an action of their own view.
    let cto = factory.app_viewer_of_for_test("cto-phone", org.person("cto"));
    let ctos = surface_of(cto.open(factory, &open_people()));
    org.stand.wait_for(|line| line.starts_with(&format!("open {}", ctos.surface_id))).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = org.stand.log().len();
    let ask = format!("publish people * {} {}", org.people_version(), listed(vec![ana(&[&phone, &laptop]), bo(&[])], &[&stolen]));
    assert!(matches!(cto.act(factory, &go(&ctos.surface_id, json!({"ask": ask}))), Body::Ack(_)));
    let line = org.stand.wait_for_after(before, |line| line.starts_with(&format!("action {}", ctos.surface_id))).await;
    assert!(line.contains(&format!("said: {devices}")), "{line}");

    // Taking a device off, and revoking it, is anyone's with the grant.
    let fewer = listed(vec![ana(&[]), bo(&[])], &[&stolen, &phone]);
    let said = org.ask("ivo", &format!("publish people * {} {fewer}", org.people_version())).await;
    assert!(said.starts_with("published "), "{said}");

    // No one pins anyone to a Google account by publishing people: no one
    // new, no account moved.
    let pinned = "NotGranted only a person's own first sign-in lists them, with their Google account";
    let newcomer = json!({"email": "cy@urcompany.com", "sub": "g-cy", "devices": []});
    let moved = json!({"email": "bo@urcompany.com", "sub": "g-not-bo", "devices": []});
    for body in [
        json!({"people": [ana(&[]), bo(&[]), newcomer], "revoked_devices": [stolen, phone]}),
        json!({"people": [ana(&[]), moved], "revoked_devices": [stolen, phone]}),
    ] {
        assert_eq!(org.ask("ivo", &format!("publish people * {} {body}", org.people_version())).await, pinned, "{body}");
    }

    // Someone removed comes back only by a person's doing.
    let removed = json!({"people": [ana(&[])], "revoked_devices": [stolen, phone], "removed": [{"email": "bo@urcompany.com", "at": 1}]});
    let said = org.ask("ivo", &format!("publish people * {} {removed}", org.people_version())).await;
    assert!(said.starts_with("published "), "removing is theirs: {said}");
    let back = json!({"people": [ana(&[])], "revoked_devices": [stolen, phone]});
    assert_eq!(
        org.ask("ivo", &format!("publish people * {} {back}", org.people_version())).await,
        "NotGranted only a person lets someone removed back in"
    );
    let before = org.stand.log().len();
    let ask = format!("publish people * {} {back}", org.people_version());
    assert!(matches!(cto.act(factory, &go(&ctos.surface_id, json!({"ask": ask}))), Body::Ack(_)));
    let line = org.stand.wait_for_after(before, |line| line.starts_with(&format!("action {}", ctos.surface_id))).await;
    assert!(line.contains("said: published "), "a person lets them back: {line}");
}
