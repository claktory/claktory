//! Device activity: what each of the person's devices did on this Claktory,
//! recorded by the backend from the connection it came on, with the
//! backend's time; refused attempts too. Only the person reads it.

use factory_protocol::PROTOCOL_VERSION;
use factory_protocol::v1::{self, client_message::Body as Request, server_message::Body};

use crate::common::{Client, MODEL, create_agent, home_of, send_message, start, temp_dir};
use crate::remote::{another_device, dial, hello, local_pairing, new_device, next, open, parse};

/// A tool connection on `addr`, as an agent's command makes one.
async fn tool_client(addr: std::net::SocketAddr) -> Client {
    let mut tool = Client::open(addr).await;
    let hello = v1::Hello {
        protocol_version: PROTOCOL_VERSION,
        client_version: "factoryd-cli test".into(),
        token: crate::common::tool_token(addr),
        ..Default::default()
    };
    tool.send(v1::ClientMessage { id: 1, body: Some(Request::Hello(hello)) }).await;
    tool.welcomed().await;
    tool
}

async fn list(client: &mut Client, request: v1::ListDeviceActivity) -> v1::DeviceActivity {
    match client.request(Request::ListDeviceActivity(request)).await.body {
        Body::DeviceActivity(activity) => activity,
        other => panic!("expected Device activity, got {other:?}"),
    }
}

fn effort(level: &str) -> Request {
    Request::UpdateAgent(v1::UpdateAgent { agent_id: "rivet".into(), effort: Some(level.into()), ..Default::default() })
}

/// A paired device's actions are rows under its own id and name, counted
/// when repeated, in a session that says how it connected and what it
/// opened; the person's app sees them, live while it watches.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_devices_actions_are_its_rows_in_its_session() {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut ipad, workspace) = another_device(addr, "Lisa's iPad").await;
    assert!(workspace.device_activity, "the backend keeps Device activity");
    ipad.request(Request::SelectAgent(v1::SelectAgent { agent_id: "rivet".into() })).await;
    ipad.ok(effort("low")).await;
    ipad.ok(effort("high")).await;

    let (mut mac, _, _) = Client::connect(addr).await;
    let all = list(&mut mac, v1::ListDeviceActivity::default()).await;
    let device = all.devices.iter().find(|device| device.name == "Lisa's iPad").expect("the iPad among the devices").clone();
    let this_computer = all.devices.iter().find(|device| device.this_computer).expect("this computer");
    assert!(!this_computer.name.is_empty(), "this computer by its name: {this_computer:?}");
    assert!(all.devices.iter().any(|device| device.commands), "{:?}", all.devices);

    let mine = list(&mut mac, v1::ListDeviceActivity { device_id: device.id.clone(), ..Default::default() }).await;
    let [row] = mine.rows.as_slice() else { panic!("one row, counted: {:?}", mine.rows) };
    assert_eq!((row.text.as_str(), row.count, row.outcome()), ("Changed Rivet's effort 2 times", 2, v1::ActivityOutcome::Done), "{row:?}");
    assert_eq!((row.device_id.as_str(), row.device_name.as_str()), (device.id.as_str(), "Lisa's iPad"));
    let [session] = mine.sessions.as_slice() else { panic!("its session: {:?}", mine.sessions) };
    assert_eq!(session.id, row.session_id);
    assert_eq!(session.path(), v1::SessionPath::ThisComputer, "the tunnel from this computer's loopback");
    assert_eq!(session.until_ms, 0, "still connected");
    assert!(session.opened.iter().any(|opened| opened.id == "rivet" && opened.name == "Rivet"), "{:?}", session.opened);

    // Watching: what the iPad does next comes without asking again.
    let watched = list(&mut mac, v1::ListDeviceActivity { device_id: device.id.clone(), watch: true, ..Default::default() }).await;
    assert_eq!(watched.rows.len(), 1);
    ipad.ok(Request::StopAgent(v1::StopAgent { agent_id: "rivet".into() })).await;
    let live = mac
        .wait_for(|body| match body {
            Body::DeviceActivity(activity) if activity.live && activity.rows.iter().any(|row| row.text == "Stopped Rivet") => {
                Some(activity.clone())
            }
            _ => None,
        })
        .await;
    assert!(live.rows.iter().all(|row| row.device_id == device.id), "{:?}", live.rows);

    // A session ends when its connection does.
    let (other, _, _) = Client::connect(addr).await;
    drop(other);
    let mut ended = None;
    for _ in 0..100 {
        let now = list(&mut mac, v1::ListDeviceActivity { device_id: "local".into(), ..Default::default() }).await;
        if let Some(session) = now.sessions.iter().find(|found| found.until_ms != 0) {
            ended = Some(session.clone());
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let ended = ended.expect("the session ended");
    assert!(ended.until_ms >= ended.from_ms);
    drop(ipad);
}

/// A request turned away is a row too, NOT_ALLOWED; an agent's commands are
/// "commands", in no session; and only the person reads the log.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refused_attempts_are_rows_and_only_the_person_reads_them() {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let mut tool = tool_client(addr).await;
    let refused = tool.request(Request::SetKeepAwake(v1::SetKeepAwake { on: true })).await.body;
    assert!(matches!(&refused, Body::Error(error) if error.code() == v1::ErrorCode::PersonOnly), "{refused:?}");
    let read = tool.request(Request::ListDeviceActivity(v1::ListDeviceActivity::default())).await.body;
    assert!(matches!(&read, Body::Error(error) if error.code() == v1::ErrorCode::PersonOnly), "{read:?}");

    let (mut mac, _, _) = Client::connect(addr).await;
    let commands = list(&mut mac, v1::ListDeviceActivity { device_id: "local:commands".into(), ..Default::default() }).await;
    let [row] = commands.rows.as_slice() else { panic!("the attempt: {:?}", commands.rows) };
    assert_eq!((row.text.as_str(), row.outcome(), row.session_id), ("Turned on Keep awake", v1::ActivityOutcome::NotAllowed, 0), "{row:?}");

    // Searching finds it by any of its words.
    let found = list(&mut mac, v1::ListDeviceActivity { search: "keep TURNED".into(), ..Default::default() }).await;
    assert_eq!(found.rows.iter().map(|row| row.id).collect::<Vec<_>>(), [row.id]);
    let none = list(&mut mac, v1::ListDeviceActivity { search: "keep sleeping".into(), ..Default::default() }).await;
    assert!(none.rows.is_empty(), "{:?}", none.rows);

    // Opening Device activity is noted in this computer's session.
    let this_computer = list(&mut mac, v1::ListDeviceActivity { device_id: "local".into(), ..Default::default() }).await;
    assert!(
        this_computer.sessions.iter().any(|session| session.opened.iter().any(|opened| opened.id == "activity")),
        "{:?}",
        this_computer.sessions
    );
}

/// The rows of `device`, once one matches `found`.
async fn rows_until(mac: &mut Client, device: &str, found: impl Fn(&v1::DeviceActivityRow) -> bool) -> Vec<v1::DeviceActivityRow> {
    for _ in 0..200 {
        let rows = list(mac, v1::ListDeviceActivity { device_id: device.to_owned(), ..Default::default() }).await.rows;
        if rows.iter().any(&found) {
            return rows;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no such row of {device}");
}

/// What an agent changes through a tool, in a run a device's message
/// started, is a row on that device's log, asked from it; and the device
/// goes along with the agent's message to another agent, and with a
/// monitor it makes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_change_is_a_row_of_the_device_that_asked() {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut mac, _, _) = Client::connect(addr).await;
    let rivet = v1::UpdateAgent { agent_id: "rivet".into(), model: Some(MODEL.into()), effort: Some("off".into()), ..Default::default() };
    mac.ok(Request::UpdateAgent(rivet)).await;
    mac.request(create_agent("", "Bruno", "")).await;
    let (mut ipad, _) = another_device(addr, "Lisa's iPad").await;
    let device = list(&mut mac, v1::ListDeviceActivity::default())
        .await
        .devices
        .into_iter()
        .find(|device| device.name == "Lisa's iPad")
        .expect("the iPad");

    ipad.ok(send_message("rivet", r#"call settings {"diagnostics": true}"#)).await;
    let rows = rows_until(&mut mac, &device.id, |row| row.asked).await;
    let asked: Vec<_> = rows.iter().filter(|row| row.asked).collect();
    let [row] = asked.as_slice() else { panic!("one asked row: {rows:?}") };
    assert_eq!(
        (row.text.as_str(), row.device_name.as_str(), row.session_id),
        ("Rivet changed settings: diagnostics", "Lisa's iPad", 0),
        "{row:?}"
    );
    assert!(row.via.is_empty(), "Rivet did it itself: {row:?}");
    assert_eq!(row.bold, ["Rivet"]);

    // Its message to Bruno carries the iPad, via Rivet, and so does Bruno's run.
    ipad.ok(send_message("rivet", r#"call agents_send {"to":"bruno","text":"look at this"}"#)).await;
    let db = rusqlite::Connection::open(home_of(addr).db_path()).expect("factory.db");
    let expected = serde_json::json!({"device_id": device.id, "device_name": "Lisa's iPad", "via": ["Rivet"]});
    let mut origins = (None, None);
    for _ in 0..200 {
        let message: Option<String> = db
            .query_row("SELECT origin FROM messages WHERE agent = 'bruno' ORDER BY id DESC LIMIT 1", [], |row| row.get(0))
            .unwrap_or(None);
        let run: Option<String> =
            db.query_row("SELECT origin FROM runs WHERE agent = 'bruno' ORDER BY id DESC LIMIT 1", [], |row| row.get(0)).unwrap_or(None);
        if message.is_some() && run.is_some() {
            origins = (message, run);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let read = |text: Option<String>| text.map(|text| serde_json::from_str::<serde_json::Value>(&text).expect("json"));
    assert_eq!(read(origins.0), Some(expected.clone()), "Bruno's message");
    assert_eq!(read(origins.1), Some(expected), "Bruno's run");

    // A monitor Rivet makes in that run keeps the iPad.
    ipad.ok(send_message("rivet", r#"call monitors_add {"monitors": [{"name": "later", "prompt": "look", "when": {"in": "1h"}}]}"#)).await;
    let mut kept: Option<String> = None;
    for _ in 0..200 {
        kept = db.query_row("SELECT origin FROM monitors WHERE agent = 'rivet' AND name = 'later'", [], |row| row.get(0)).unwrap_or(None);
        if kept.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(read(kept), Some(serde_json::json!({"device_id": device.id, "device_name": "Lisa's iPad"})));

    // Run by the person on this computer's own app, its rows are this
    // computer's.
    mac.ok(send_message("rivet", r#"call settings {"diagnostics": false}"#)).await;
    let mine = rows_until(&mut mac, "local", |row| row.asked).await;
    assert!(mine.iter().any(|row| row.asked && row.text == "Rivet changed settings: diagnostics"), "{mine:?}");
}

/// A removed device that comes back is turned away, and its log says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_device_coming_back_is_a_row_on_its_log() {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let home = crate::common::home(&dir);
    let local = parse(&local_pairing(&dir).await);
    let (token, _) = factoryd::remote::pair(&home, "Lost phone").expect("paired");
    let phone = new_device().await;
    let connection = dial(&phone, &local, &local.addresses).await.expect("let in");
    let mut socket = open(&connection).await;
    let waiting = hello(&mut socket, &token).await;
    assert!(matches!(waiting, Body::PairingPending(_)), "{waiting:?}");
    factoryd::remote::approve(&home, "Lost phone").expect("allowed");
    let welcome = next(&mut socket).await;
    assert!(matches!(welcome, Some(Body::Welcome(_))), "{welcome:?}");
    drop(socket);
    factoryd::remote::unpair(&home, "Lost phone").expect("removed");

    let connection = dial(&phone, &local, &local.addresses).await.expect("this computer's end lets it reach its Hello");
    let mut socket = open(&connection).await;
    let refused = hello(&mut socket, &token).await;
    assert!(matches!(&refused, Body::Error(error) if error.code() == v1::ErrorCode::Unauthorized), "{refused:?}");

    let (mut mac, _, _) = Client::connect(addr).await;
    let devices = list(&mut mac, v1::ListDeviceActivity::default()).await.devices;
    let lost = devices.iter().find(|device| device.name == "Lost phone").expect("the removed phone is still listed");
    assert_ne!(lost.removed_ms, 0, "{lost:?}");
    let rows = rows_until(&mut mac, &lost.id, |row| row.text == "Tried to connect after it was removed").await;
    let row = rows.iter().find(|row| row.text == "Tried to connect after it was removed").expect("the row");
    assert_eq!(row.outcome(), v1::ActivityOutcome::NotAllowed);
}
