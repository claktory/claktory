//! What waits for an admin on the org Claktory, in Needs you
//! (Workspace.org_requests): devices waiting, another Google account's,
//! the door's notices and people who joined with no Claktory yet, each
//! shown to whoever may act on it, answered with DecideOrgRequest through
//! the org app's own decision, and kept for History.

use std::time::Duration;

use claktory_link::document::Scope;
use claktory_link::{Key, Place, Principal};
use factory_protocol::v1::{self, ErrorCode, OrgRequestAnswer as Answer, OrgRequestKind as Kind, client_message::Body as Request};
use factoryd::feed;
use factoryd::org::door::DoorState;
use serde_json::json;

use crate::common::{Client, View};
use crate::members::{claktory, person};

const NOTICE: &str = "bo@outside.example.test was turned away: not on the list";

fn kinds(workspace: &v1::Workspace) -> Vec<Kind> {
    let mut kinds: Vec<Kind> = workspace.org_requests.iter().map(v1::OrgRequest::kind).collect();
    kinds.sort_by_key(|kind| *kind as i32);
    kinds
}

fn find(workspace: &v1::Workspace, kind: Kind) -> v1::OrgRequest {
    workspace.org_requests.iter().find(|request| request.kind() == kind).cloned().unwrap_or_else(|| panic!("no {kind:?}"))
}

async fn decide(client: &mut Client, id: &str, answer: Answer) -> v1::server_message::Body {
    client.request(Request::DecideOrgRequest(v1::DecideOrgRequest { id: id.into(), answer: answer.into() })).await.body
}

fn refused(body: &v1::server_message::Body, code: ErrorCode) -> String {
    match body {
        v1::server_message::Body::Error(error) if error.code() == code => error.message.clone(),
        other => panic!("expected {code:?}, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_admin_answers_what_waits_on_the_org_claktory_in_needs_you_and_history_keeps_it() {
    let claktory = claktory().await;
    let factory = claktory.factory.clone();
    let org = feed::found_for_tests(&factory).expect("founded");
    let here = Scope::Place(Place::Claktory(claktory.here));
    let admission = json!({"domains": ["urcompany.com"], "google": {"client_ids": ["test-client"]},
        "devices": {"per_person": 2, "approval": "after_first"}});
    feed::publish(&factory, "admission", here.clone(), admission).expect("admission");
    let people = json!({"people": [
        {"email": "ana@urcompany.com", "sub": "g-ana", "name": "Ana", "devices": [{"key": Key([21; 32]).hex(), "name": "iPhone"}]},
        {"email": "bo@urcompany.com", "sub": "g-bo", "name": "Bo", "devices": [{"key": Key([22; 32]).hex(), "name": "Pixel"}]}
    ], "revoked_devices": [Key([34; 32]).hex()]});
    feed::publish(&factory, "people", Scope::Everyone, people).expect("people");
    // This computer's own app is the organization's admin, and reads
    // History; Ana has a Claktory (the owner here), Bo none.
    let owner = Principal::owner_of(claktory.here).to_string();
    let place = format!("claktory:{}", claktory.here.hex());
    let grants = |owner_holds: &[serde_json::Value]| {
        let mut grants: Vec<serde_json::Value> = owner_holds.to_vec();
        for grant in &mut grants {
            grant["who"] = json!(owner);
        }
        grants.push(json!({"who": person("ana@urcompany.com", org), "bundle": "owner"}));
        grants.push(json!({"who": person("cto@urcompany.com", org), "bundle": "admin"}));
        for grant in &mut grants {
            grant["place"] = json!(place);
        }
        json!({"grants": grants})
    };
    feed::publish(&factory, "grants", here.clone(), grants(&[json!({"bundle": "admin"}), json!({"permission": "use"})])).expect("grants");

    // The door turns someone away and says so.
    let door = crate::org_door::stand_in(vec![(200, json!({"version": 1, "notices": [NOTICE, NOTICE]}))]).await;
    factoryd::org::door::set_grant_for_tests(&factory, crate::org_door::grant(&door.url)).expect("the grant");
    door.got(1).await;
    // Ana's second device, and one signed in with another Google account as her.
    let (laptop, stranger) = (Key([31; 32]), Key([32; 32]));
    assert!(factoryd::org::requests::wait_for_tests(&factory, laptop, "ana@urcompany.com", "g-ana", "Laptop", "macos"));
    assert!(factoryd::org::requests::wait_for_tests(&factory, stranger, "ana@urcompany.com", "g-other", "Desktop", "windows"));
    // One the organization revoked meanwhile waits for no one.
    assert!(factoryd::org::requests::wait_for_tests(&factory, Key([34; 32]), "dee@urcompany.com", "g-dee", "Tablet", "android"));

    let (mut client, workspace, _) = Client::connect(claktory.addr).await;
    let mut view = View { workspace, ..View::default() };
    view.follow_within(&mut client, Duration::from_secs(15), |view| view.workspace.org_requests.len() == 4).await;
    assert_eq!(kinds(&view.workspace), [Kind::Device, Kind::OtherAccount, Kind::DoorNotice, Kind::Joined]);
    let device = find(&view.workspace, Kind::Device);
    assert_eq!(device.id, format!("device:{}", laptop.hex()));
    assert_eq!(
        (device.email.as_str(), device.person_name.as_str(), device.device_name.as_str(), device.platform.as_str()),
        ("ana@urcompany.com", "Ana", "Laptop", "macos")
    );
    assert_eq!((device.device_number, device.per_person), (2, 2), "her second, of two allowed");
    assert!(device.since_ms > 0);
    let other = find(&view.workspace, Kind::OtherAccount);
    assert_eq!((other.device_number, other.per_person), (0, 0));
    let notice = find(&view.workspace, Kind::DoorNotice);
    assert_eq!((notice.notice.as_str(), notice.email.as_str()), (NOTICE, ""), "the door's words, once, about no one it names");
    assert!(notice.id.starts_with("notice:"));
    let joined = find(&view.workspace, Kind::Joined);
    assert_eq!((joined.id.as_str(), joined.person_name.as_str()), ("joined:bo@urcompany.com", "Bo"));
    assert!(joined.since_ms > 0, "a join sorts by when it was first seen");
    let times: Vec<i64> = view.workspace.org_requests.iter().map(|request| request.since_ms).collect();
    assert!(times.is_sorted(), "oldest first, joins included: {times:?}");

    // Answers that don't fit what's waiting, or what's gone.
    refused(&decide(&mut client, &other.id, Answer::Allow).await, ErrorCode::InvalidRequest);
    refused(&decide(&mut client, &notice.id, Answer::Allow).await, ErrorCode::InvalidRequest);
    refused(&decide(&mut client, &device.id, Answer::Dismiss).await, ErrorCode::InvalidRequest);
    let gone = refused(&decide(&mut client, "device:00", Answer::Deny).await, ErrorCode::InvalidRequest);
    assert_eq!(gone, "That's no longer waiting.");

    // Let in: listed under Ana, and it waits no more.
    assert!(matches!(decide(&mut client, &device.id, Answer::Allow).await, v1::server_message::Body::Ack(_)));
    let listed = feed::people_for_tests(&factory);
    let ana = listed.iter().find(|person| person.email == "ana@urcompany.com").expect("Ana");
    assert!(ana.devices.iter().any(|listed| listed.key == laptop.hex() && listed.name == "Laptop"), "{ana:?}");
    // Turned away, dismissed and dismissed.
    for (request, answer) in [(&other, Answer::Deny), (&notice, Answer::Dismiss), (&joined, Answer::Dismiss)] {
        assert!(matches!(decide(&mut client, &request.id, answer).await, v1::server_message::Body::Ack(_)), "{request:?}");
    }
    assert_eq!(feed::waiting_for_tests(&factory).len(), 1, "only the revoked one's row");
    view.follow_within(&mut client, Duration::from_secs(10), |view| view.workspace.org_requests.is_empty()).await;
    // Dismissed for good: the door saying it again, or another device,
    // doesn't bring them back.
    factoryd::org::door::wake_for_tests(&factory);
    let (_, again, _) = Client::connect(claktory.addr).await;
    assert!(again.org_requests.is_empty(), "{:?}", again.org_requests);

    // History keeps each, with where it was answered.
    let history = client.request(Request::ListNeedsYouHistory(v1::ListNeedsYouHistory { limit: 50, ..Default::default() })).await.body;
    let v1::server_message::Body::NeedsYouHistory(history) = history else { panic!("{history:?}") };
    let mut kept: Vec<(Kind, v1::NeedsYouOutcome)> = history
        .records
        .iter()
        .filter(|record| record.kind() == v1::NeedsYouRecordKind::OrgRequest)
        .map(|record| {
            assert!(record.answered_on.as_ref().is_some_and(|on| !on.device_id.is_empty()), "{record:?}");
            assert!(!record.title.is_empty());
            let request = record.org_request.as_ref().expect("the request");
            (request.kind(), record.outcome())
        })
        .collect();
    kept.sort_by_key(|(kind, _)| *kind as i32);
    assert_eq!(
        kept,
        [
            (Kind::Device, v1::NeedsYouOutcome::Approved),
            (Kind::OtherAccount, v1::NeedsYouOutcome::Denied),
            (Kind::DoorNotice, v1::NeedsYouOutcome::Dismissed),
            (Kind::Joined, v1::NeedsYouOutcome::Dismissed),
        ]
    );
    let device_record =
        history.records.iter().find(|record| record.org_request.as_ref().is_some_and(|request| request.kind() == Kind::Device));
    assert_eq!(device_record.map(|record| record.title.as_str()), Some("Let in Ana's Laptop"));

    // Someone who may only change the people sees only the notices and joins,
    // and can't decide on a device.
    let phone = Key([33; 32]);
    assert!(factoryd::org::requests::wait_for_tests(&factory, phone, "cy@urcompany.com", "g-cy", "Phone", "android"));
    feed::publish(
        &factory,
        "grants",
        here.clone(),
        grants(&[json!({"permission": "enter"}), json!({"permission": "use"}), json!({"permission": "org.people.write"})]),
    )
    .expect("grants");
    let (mut people_only, workspace, _) = Client::connect(claktory.addr).await;
    assert!(workspace.org_requests.is_empty(), "{:?}", workspace.org_requests);
    let decided = decide(&mut people_only, &format!("device:{}", phone.hex()), Answer::Allow).await;
    refused(&decided, ErrorCode::NoGrant);
    assert_eq!(feed::waiting_for_tests(&factory).len(), 2, "still waiting");
    let DoorState::Open { .. } = factoryd::org::door::state_for_tests(&factory) else { panic!("the door is open") };

    // History without `use`: each record shows to whoever holds the grant
    // its decision needed, so letting devices in shows the devices'.
    feed::publish(&factory, "grants", here.clone(), grants(&[json!({"permission": "enter"}), json!({"permission": "org.devices.write"})]))
        .expect("grants");
    let (mut devices_only, _, _) = Client::connect(claktory.addr).await;
    let history =
        devices_only.request(Request::ListNeedsYouHistory(v1::ListNeedsYouHistory { limit: 50, ..Default::default() })).await.body;
    let v1::server_message::Body::NeedsYouHistory(history) = history else { panic!("{history:?}") };
    let mut seen: Vec<Kind> = history
        .records
        .iter()
        .map(|record| {
            assert_eq!(record.kind(), v1::NeedsYouRecordKind::OrgRequest, "{record:?}");
            record.org_request.as_ref().expect("the request").kind()
        })
        .collect();
    seen.sort_by_key(|kind| *kind as i32);
    assert_eq!(seen, [Kind::Device, Kind::OtherAccount], "not the notices or joins, nor anything else");
    // With neither, History is no one's.
    feed::publish(&factory, "grants", here, grants(&[json!({"permission": "enter"})])).expect("grants");
    let (mut nothing, _, _) = Client::connect(claktory.addr).await;
    let refused_history = nothing.request(Request::ListNeedsYouHistory(v1::ListNeedsYouHistory::default())).await.body;
    refused(&refused_history, ErrorCode::NoGrant);
}
