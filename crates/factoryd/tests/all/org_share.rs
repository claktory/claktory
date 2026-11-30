//! Vault halves over the feed (`vault.share`): a member's vault opens only
//! with its own disk and its org Claktory's share, which the org Claktory
//! gives only to that Claktory, once a minute, for its current epoch or the
//! one before.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use claktory_account::protocol::{Ephemeral, Share, ShareRequest};
use claktory_link::document::Scope;
use claktory_link::envelope::Status;
use claktory_link::Key;
use factory_protocol::v1::{self, client_message::Body as ClientRequest};
use factoryd::Factory;
use factoryd::config::Config;
use factoryd::vault::org_share;
use factoryd::{feed, link};

use crate::common::{Client, View, apply_request, start, temp_dir};

/// A Claktory with organizations on and its tunnel answering: where it's
/// served, it, its endpoint and its folder (its home is `home` in it).
async fn claktory() -> (std::net::SocketAddr, Arc<Factory>, Key, PathBuf) {
    let dir = temp_dir();
    let mut config = Config::default();
    config.org.enabled = true;
    std::fs::create_dir_all(dir.join("home")).expect("home");
    std::fs::write(dir.join("home/config.json"), config.to_json(&dir.join("home")).expect("json")).expect("config");
    let (addr, factory) = started(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let relays = v1::SetRemoteAccess { relays: vec!["http://127.0.0.1:9/".into()], set_relays: true, ..Default::default() };
    apply_request(&mut client, &mut view, ClientRequest::SetRemoteAccess(relays)).await;
    let key = factoryd::remote::secret_key(factory.home()).expect("key");
    (addr, factory, Key(*key.public().as_bytes()), dir)
}

/// The Claktory in `dir`, started (again).
async fn started(dir: &Path) -> (std::net::SocketAddr, Arc<Factory>) {
    let (addr, factory) = start(dir).await;
    factory.set_tunnel_online_wait(Duration::from_millis(100));
    (addr, factory)
}

async fn reached(factory: &Arc<Factory>) -> Vec<String> {
    for _ in 0..300 {
        let (_, addresses) = link::reached_for_tests(factory);
        if !addresses.is_empty() {
            return addresses;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the tunnel never said where it is");
}

/// Founds an organization on `org_claktory`, lists `members` in its
/// directory and has each join it; once each holds the directory.
async fn organization(org_claktory: &Arc<Factory>, org_endpoint: Key, members: &[(&Arc<Factory>, Key)]) -> Key {
    let org = feed::found_for_tests(org_claktory).expect("founded");
    let org_addresses = reached(org_claktory).await;
    let mut places = vec![serde_json::json!({"id": org_endpoint.hex(), "role": "org", "addresses": org_addresses})];
    for (member, endpoint) in members {
        feed::join_for_tests(member, org, org_endpoint, org_addresses.clone()).expect("joined");
        places.push(serde_json::json!({"id": endpoint.hex(), "name": "Build server", "role": "member", "addresses": reached(member).await}));
    }
    feed::publish(org_claktory, "directory", Scope::Everyone, serde_json::json!({ "places": places })).expect("published");
    for (member, _) in members {
        for _ in 0..200 {
            if feed::held_for_tests(member).iter().any(|(topic, _, _)| topic == "directory") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    org
}

/// The org Claktory's clock moves on a minute, as far as the shares it
/// gave are concerned.
fn a_minute_later(org_dir: &Path) {
    let db = rusqlite::Connection::open(org_dir.join("home/factory.db")).expect("factory.db");
    db.execute("UPDATE org_shares SET released_at = released_at - 61, retired_asked_at = retired_asked_at - 61", []).expect("earlier");
}

/// Whether `factory`'s vault is open, once it's as `open` says or 90
/// seconds have passed.
async fn vault_open(factory: &Factory, open: bool) -> bool {
    for _ in 0..900 {
        if org_share::vault_open_for_tests(factory) == open {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    org_share::vault_open_for_tests(factory)
}

/// A copy of the Claktory in `dir` as its disk holds it now, in a folder
/// of its own: its databases copied whole (VACUUM INTO), the rest as is.
fn copy_of(dir: &Path) -> PathBuf {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).expect("folder");
        for entry in std::fs::read_dir(from).expect("read") {
            let entry = entry.expect("entry");
            let (path, name) = (entry.path(), entry.file_name());
            let target = to.join(&name);
            let name = name.to_string_lossy();
            if entry.file_type().expect("type").is_dir() {
                copy(&path, &target);
            } else if name.ends_with(".db") {
                let db = rusqlite::Connection::open(&path).expect("db");
                db.execute("VACUUM INTO ?1", [target.to_string_lossy()]).expect("copied");
            } else if !name.ends_with("-wal") && !name.ends_with("-shm") && !name.ends_with(".sock") {
                let _ = std::fs::copy(&path, &target);
            }
        }
    }
    let to = temp_dir();
    copy(&dir.join("home"), &to.join("home"));
    to
}

/// Waits until the organization protects `factory`'s vault at `epoch`.
async fn protected(factory: &Factory, epoch: u64) {
    for _ in 0..600 {
        if org_share::protected_for_tests(factory) == Some(epoch) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("never protected at epoch {epoch}: {:?}", org_share::protected_for_tests(factory));
}

/// The kinds of the protectors of the vault in `dir`'s home.
fn protectors(dir: &Path) -> Vec<String> {
    let db = rusqlite::Connection::open(dir.join("home/vault/vault.db")).expect("vault.db");
    let mut statement = db.prepare("SELECT kind FROM protectors ORDER BY kind").expect("protectors");
    statement.query_map([], |row| row.get(0)).expect("rows").collect::<Result<_, _>>().expect("read")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_protects_its_vault_with_its_organization_and_opens_it_after_a_restart_once_the_org_claktory_answers() {
    let (_, org_claktory, org_endpoint, org_dir) = claktory().await;
    let (member_addr, member, member_endpoint, member_dir) = claktory().await;
    // Its own vault from before, with a key on its disk and a recovery key.
    let (mut client, _, _) = Client::connect(member_addr).await;
    let made = client.request(ClientRequest::NewRecoveryKey(v1::NewRecoveryKey::default())).await;
    assert!(matches!(made.body, v1::server_message::Body::RecoveryKey(_)), "{:?}", made.body);
    assert!(member_dir.join("home/vault/auto.key").exists());

    // Pinned and listed, it's protected by its organization without anyone
    // asking: no key on its disk and no recovery key open it any more.
    let org = organization(&org_claktory, org_endpoint, &[(&member, member_endpoint)]).await;
    protected(&member, 1).await;
    assert!(!member_dir.join("home/vault/auto.key").exists(), "no key on its disk opens it");
    assert_eq!(protectors(&member_dir), [format!("organization:{}", org.b64())], "nothing else opens it");
    assert!(vault_open(&member, true).await);

    // Both stop; the member starts again while its org Claktory is down,
    // and its vault stays locked.
    org_claktory.close_tunnel(Duration::from_secs(2)).await;
    member.close_tunnel(Duration::from_secs(2)).await;
    drop(member);
    a_minute_later(&org_dir);
    let (_, member) = started(&member_dir).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!vault_open(&member, false).await, "locked while the organization's Claktory is down");

    // Back, it answers the member's next try.
    let (_, _org_claktory) = started(&org_dir).await;
    assert!(vault_open(&member, true).await, "opened with the organization's share");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_claktory_gets_only_its_own_share_once_a_minute_for_its_current_or_last_epoch() {
    let (_, org_claktory, org_endpoint, org_dir) = claktory().await;
    let (_, ana, ana_endpoint, ana_dir) = claktory().await;
    let (_, ben, ben_endpoint, _) = claktory().await;
    let (_, stranger, _, _) = claktory().await;
    organization(&org_claktory, org_endpoint, &[(&ana, ana_endpoint), (&ben, ben_endpoint)]).await;
    protected(&ana, 1).await;
    protected(&ben, 1).await;

    a_minute_later(&org_dir);
    assert_eq!(org_share::ask_for_tests(&ana, None).await, Ok(1));
    assert_eq!(org_share::ask_for_tests(&ana, None).await, Err("rate_limited".to_owned()), "once a minute");
    assert_eq!(org_share::ask_for_tests(&ben, None).await, Ok(1), "each Claktory's minute is its own");

    // Ben's share is sealed for Ben: it opens with no other Claktory's
    // label, and a Claktory the organization doesn't list gets none.
    a_minute_later(&org_dir);
    let ephemeral = Ephemeral::new();
    let body = serde_json::to_vec(&ShareRequest { eph_pub: ephemeral.public_b64(), epoch: None }).expect("json");
    let (relays, addresses) = (Vec::<String>::new(), reached(&org_claktory).await);
    let answer = link::call(&ben, org_endpoint, &relays, &addresses, "vault.share", &body).await.expect("answered");
    assert_eq!(answer.header.status, Status::Ok, "{:?}", answer.header);
    let share: Share = serde_json::from_slice(&answer.body).expect("a share");
    assert!(ephemeral.open(&share.sealed_share, &ben_endpoint.hex(), share.epoch).is_some());
    assert!(ephemeral.open(&share.sealed_share, &ana_endpoint.hex(), share.epoch).is_none(), "bound to Ben");
    let refused = link::call(&stranger, org_endpoint, &relays, &addresses, "vault.share", &body).await;
    assert!(refused.is_err() || refused.as_ref().is_ok_and(|answer| answer.header.status != Status::Ok), "{refused:?}");

    // Taken out of the directory, Ben gets no share any more.
    let places = serde_json::json!({"places": [
        {"id": org_endpoint.hex(), "role": "org", "addresses": addresses},
        {"id": ana_endpoint.hex(), "name": "Build server", "role": "member", "addresses": reached(&ana).await},
        {"id": ben_endpoint.hex(), "role": "member", "archived": true}
    ]});
    let version = feed::publish(&org_claktory, "directory", Scope::Everyone, places).expect("published");
    for _ in 0..200 {
        if feed::held_for_tests(&ana).contains(&("directory".to_owned(), "*".to_owned(), version)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    a_minute_later(&org_dir);
    let removed = org_share::ask_for_tests(&ben, None).await;
    assert!(removed.is_err(), "{removed:?}");

    // A new epoch. Until Ana confirms she holds it, the one before still
    // opens her vault; told, she seals it under the new one and confirms,
    // and from then on the one before is refused and the admin alerted: a
    // copy of her disk from before opens nothing.
    assert_eq!(org_share::next_epoch_for_tests(&org_claktory, &ana_endpoint), Ok(2));
    let again = org_share::next_epoch_for_tests(&org_claktory, &ana_endpoint);
    assert!(again.is_err(), "one move at a time, until she confirms: {again:?}");
    for wrong in [0, 3, u64::MAX] {
        assert_eq!(org_share::ask_for_tests(&ana, Some(wrong)).await, Err("invalid_request".to_owned()), "epoch {wrong}");
    }
    a_minute_later(&org_dir);
    assert_eq!(org_share::ask_for_tests(&ana, Some(1)).await, Ok(1), "the one before, until she confirms");
    let before = copy_of(&ana_dir);
    a_minute_later(&org_dir);
    org_share::tell_moved_for_tests(&org_claktory, &ana_endpoint).await;
    protected(&ana, 2).await;
    for _ in 0..300 {
        if org_share::retired_for_tests(&org_claktory, &ana_endpoint) == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(org_share::retired_for_tests(&org_claktory, &ana_endpoint), 1, "confirmed");

    ana.close_tunnel(Duration::from_secs(2)).await;
    drop(ana);
    a_minute_later(&org_dir);
    let (_, copy) = started(&before).await;
    let unusual = || -> Vec<String> {
        let db = rusqlite::Connection::open(org_dir.join("home/vault/vault.db")).expect("vault.db");
        let mut statement = db.prepare("SELECT detail FROM uses WHERE kind = 'share'").expect("uses");
        statement.query_map([], |row| row.get(0)).expect("rows").collect::<Result<_, _>>().expect("read")
    };
    for _ in 0..300 {
        if unusual().iter().any(|detail| detail.contains("it replaced")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let shown = unusual();
    assert!(shown.iter().any(|detail| detail.starts_with("Build server (") && detail.contains("it replaced")), "{shown:?}");
    let alerted = org_share::alerts_for_tests(&org_claktory);
    assert!(alerted.iter().any(|title| title.contains("asked for an old share of its secrets")), "{alerted:?}");
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!vault_open(&copy, false).await, "the copy of her disk from before stays locked");

    // Asked again: once a minute, each in History, the admin alerted once
    // an hour.
    assert_eq!(org_share::ask_for_tests(&copy, Some(1)).await, Err("rate_limited".to_owned()));
    a_minute_later(&org_dir);
    assert_eq!(org_share::ask_for_tests(&copy, Some(1)).await, Err("retired".to_owned()));
    assert_eq!(unusual().iter().filter(|detail| detail.contains("it replaced, and was refused")).count(), 2, "{:?}", unusual());
    let alerted = org_share::alerts_for_tests(&org_claktory);
    assert_eq!(alerted.iter().filter(|title| title.contains("asked for an old share of its secrets")).count(), 1, "{alerted:?}");

    // An admin lets it open with the one before once (a Claktory a copy of
    // its disk got ahead of): given once, then refused again.
    // Unused within the hour, it lapses.
    org_share::allow_previous_once(&org_claktory, &ana_endpoint, "Noor").expect("allowed");
    let db = rusqlite::Connection::open(org_dir.join("home/factory.db")).expect("factory.db");
    db.execute("UPDATE org_shares SET once = once - 3601", []).expect("an hour later");
    a_minute_later(&org_dir);
    assert_eq!(org_share::ask_for_tests(&copy, Some(1)).await, Err("retired".to_owned()));
    org_share::allow_previous_once(&org_claktory, &ana_endpoint, "Noor").expect("allowed");
    a_minute_later(&org_dir);
    assert_eq!(org_share::ask_for_tests(&copy, Some(1)).await, Ok(1));
    a_minute_later(&org_dir);
    assert_eq!(org_share::ask_for_tests(&copy, Some(1)).await, Err("retired".to_owned()));
    let shown = unusual();
    assert!(shown.iter().any(|detail| detail.starts_with("Noor let Build server (") && detail.ends_with("once.")), "{shown:?}");
    assert!(shown.iter().any(|detail| detail.contains("opened with the share of its secrets it replaced, once")), "{shown:?}");

    // K_share changed on the org Claktory's disk: refused, never a new one.
    let db = rusqlite::Connection::open(org_dir.join("home/vault/vault.db")).expect("vault.db");
    db.execute("UPDATE kept SET sealed = zeroblob(length(sealed)) WHERE name = 'organization-share-key'", []).expect("changed");
    a_minute_later(&org_dir);
    let refused = org_share::ask_for_tests(&copy, None).await;
    assert!(refused.as_ref().is_err_and(|why| why.contains("unavailable")), "{refused:?}");
}
