//! What the account page (claktory.com/account) asks a device to approve:
//! this Claktory rings the bell on the person's devices with the request's
//! id and action, nothing more, and notifies once per request in its own
//! words, never with a name, address or place.

use std::time::Duration;

use crate::claktory_account::{Instance, open, sign_in};
use crate::common::{Client, View, temp_dir};
use factory_protocol::v1::{self, server_message::Body};

/// Follows the Workspace until `done`, keeping the notifications on the way.
async fn follow(client: &mut Client, view: &mut View, notes: &mut Vec<v1::Notify>, mut done: impl FnMut(&View) -> bool) {
    let waited = tokio::time::timeout(Duration::from_secs(30), async {
        while !done(view) {
            let message = client.receive().await;
            let body = message.body.as_ref().expect("body");
            if let Body::Notify(notify) = body {
                notes.push(notify.clone());
            }
            view.apply(body);
        }
    })
    .await;
    assert!(waited.is_ok(), "still waiting: {:?}", view.workspace.account);
}

fn waiting(view: &View) -> Vec<(String, String)> {
    let account = view.workspace.account.as_ref();
    account
        .map(|account| account.page_approvals_waiting.iter().map(|asked| (asked.id.clone(), asked.action.clone())).collect())
        .unwrap_or_default()
}

/// The account page asks `account`'s devices to approve `action`, as the
/// service keeps it, from a browser at a place of its own.
fn ask(instance: &Instance, dir: &std::path::Path, id: &str, action: &str) {
    let text = std::fs::read_to_string(dir.join("home/account/account.json")).expect("account.json");
    let account = serde_json::from_str::<serde_json::Value>(&text).expect("json")["account_id"].as_str().expect("account_id").to_owned();
    let now = jiff::Timestamp::now().as_second();
    instance.sql(&format!(
        "INSERT INTO authorizations (id, kind, account_id, email, claktory_id, name, backend_key, version, platform, ip, network, place, started, expires, state, web_action)
         VALUES ('{id}', 'web', '{account}', 'matt@example.com', '', 'Build box 4417', 'key-{id}', '', '', '192.0.2.50', 'Evil Net', 'Rome, Italy', {now}, {}, 'waiting', '{action}')",
        now + 600
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_account_pages_requests_ring_the_bell_and_notify_once_in_claktorys_words() {
    let dir = temp_dir();
    let instance = Instance::start(&dir).await;
    let (addr, factory) = open(&dir, &instance.url).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    view.workspace = sign_in(&mut client, &instance, "matt@example.com").await;
    let machine = view.workspace.settings.clone().expect("settings").name;
    let mut notes = Vec::new();

    ask(&instance, &dir, "web-1", "remove_claktory");
    factoryd::ring_account_bell_for_tests(&factory);
    follow(&mut client, &mut view, &mut notes, |view| waiting(view) == [("web-1".to_owned(), "remove_claktory".to_owned())]).await;
    let asked: Vec<&v1::Notify> = notes.iter().filter(|note| !note.account_approval_id.is_empty()).collect();
    let [note] = asked[..] else { panic!("{notes:?}") };
    assert_eq!(note.kind(), v1::NotifyKind::NeedsYou);
    assert_eq!((note.title.as_str(), note.body.as_str()), (machine.as_str(), "Remove a Claktory from your account?"));
    assert_eq!(note.account_approval_id, "web-1");
    for private in ["4417", "Evil", "Rome", "192.0.2"] {
        assert!(!note.title.contains(private) && !note.body.contains(private), "{note:?}");
    }

    // Heard again, it doesn't notify again; a new one does, with its own words.
    ask(&instance, &dir, "web-2", "delete_account");
    instance.sql("UPDATE authorizations SET started = started - 1 WHERE id = 'web-1'");
    notes.clear();
    factoryd::ring_account_bell_for_tests(&factory);
    follow(&mut client, &mut view, &mut notes, |view| waiting(view).len() == 2).await;
    let asked: Vec<(&str, &str)> = notes
        .iter()
        .filter(|note| !note.account_approval_id.is_empty())
        .map(|note| (note.account_approval_id.as_str(), note.body.as_str()))
        .collect();
    assert_eq!(asked, [("web-2", "Delete your Claktory account?")]);

    // Answered on a device, it stops waiting.
    instance.sql("UPDATE authorizations SET state = 'declined' WHERE kind = 'web'");
    factoryd::ring_account_bell_for_tests(&factory);
    follow(&mut client, &mut view, &mut notes, |view| waiting(view).is_empty()).await;
}

/// The account is deleted while its page waits: the bell hears that this
/// Claktory is gone, nothing waits any more, and the account says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_waits_once_the_account_is_gone() {
    let dir = temp_dir();
    let instance = Instance::start(&dir).await;
    let (addr, factory) = open(&dir, &instance.url).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    view.workspace = sign_in(&mut client, &instance, "matt@example.com").await;
    let mut notes = Vec::new();
    ask(&instance, &dir, "web-1", "delete_account");
    factoryd::ring_account_bell_for_tests(&factory);
    follow(&mut client, &mut view, &mut notes, |view| waiting(view).len() == 1).await;

    instance.sql("DELETE FROM claktories");
    factoryd::ring_account_bell_for_tests(&factory);
    follow(&mut client, &mut view, &mut notes, |view| {
        waiting(view).is_empty() && view.workspace.account.as_ref().is_some_and(|account| !account.problem.is_empty())
    })
    .await;
}
