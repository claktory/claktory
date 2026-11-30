//! Installing an app from a GitHub release link, and its newer
//! releases (`factoryd::apps::link`), against a stand-in for GitHub's API
//! and downloads on this computer. Only https://github.com links are read;
//! the file is GitHub's one .clapp asset, checked against GitHub's digest,
//! its version its tag; it's kept an hour and approval installs that kept
//! file only. Never an older version, never from another repository than
//! the installed one's, never signed by another key; a newer release that
//! asks for something new waits for the person, even when the app updates
//! itself.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ed25519_dalek::SigningKey;
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::app_access::{call, charts};
use crate::apps::clapp;
use crate::common::{Client, View, apply_request, home, temp_dir};
use crate::rivet_cards::{answer, cards, told};
use factory_protocol::v1::{self, client_message::Body as Request, server_message::Body};

/// One test at a time: GitHub's stand-in is the whole process's.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const KEY: [u8; 32] = [31; 32];
const OTHER_KEY: [u8; 32] = [47; 32];

fn manifest(version: &str, hosts: &[&str]) -> String {
    let hosts: Vec<String> = hosts.iter().map(|host| format!("\"{host}\"")).collect();
    format!(
        r#"
id = "tides"
name = "Tides"
version = "{version}"
world = "claktory:app@1"
publisher = "Harbor Co"
hosts = [{}]

[[scopes]]
id = "read"
label = "Read the tides"
tools = ["tides_now"]

[[tools]]
name = "tides_now"
description = "The tide now."
"#,
        hosts.join(", ")
    )
}

fn bundle(version: &str, hosts: &[&str], key: &[u8; 32]) -> Vec<u8> {
    clapp(&manifest(version, hosts), format!("\0asm\x01\0\0\0 tides {version}").as_bytes(), &SigningKey::from_bytes(key))
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn public(key: &[u8; 32]) -> String {
    STANDARD.encode(SigningKey::from_bytes(key).verifying_key().as_bytes())
}

/// A release on the stand-in: its tag and its one app file, with the
/// digest GitHub lists for it (the file's own unless set).
#[derive(Clone)]
struct Release {
    tag: String,
    file: Vec<u8>,
    digest: Option<String>,
}

#[derive(Clone, Default)]
struct Repo {
    id: u64,
    full_name: String,
    releases: Vec<Release>,
}

/// GitHub's API and downloads, as far as Claktory asks them: the
/// repositories, by name and id, their latest release (with an ETag) and
/// releases by tag, and the files. Keeps each request's head.
#[derive(Clone, Default)]
struct GitHub {
    base: String,
    repos: Arc<Mutex<Vec<Repo>>>,
    heads: Arc<Mutex<Vec<String>>>,
}

impl GitHub {
    async fn start() -> GitHub {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let port = listener.local_addr().expect("its port").port();
        let github = GitHub { base: format!("http://127.0.0.1:{port}"), ..GitHub::default() };
        let serving = github.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let github = serving.clone();
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") {
                        if socket.read(&mut byte).await.unwrap_or(0) == 0 {
                            return;
                        }
                        head.push(byte[0]);
                    }
                    let head = String::from_utf8_lossy(&head).to_string();
                    github.heads.lock().expect("lock").push(head.clone());
                    let (status, headers, body) = github.answer(&head);
                    let mut out = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len()).into_bytes();
                    for (name, value) in headers {
                        out.extend(format!("{name}: {value}\r\n").bytes());
                    }
                    out.extend(b"\r\n");
                    out.extend(body);
                    let _ = socket.write_all(&out).await;
                });
            }
        });
        factoryd::apps::set_github_for_test(Some(github.base.clone()));
        github
    }

    fn set(&self, repo: Repo) {
        let mut repos = self.repos.lock().expect("lock");
        repos.retain(|kept| kept.id != repo.id);
        repos.push(repo);
    }

    fn requests(&self) -> Vec<String> {
        self.heads.lock().expect("lock").clone()
    }

    fn release_json(&self, repo: &Repo, release: &Release) -> serde_json::Value {
        json!({
            "id": 900 + repo.releases.iter().position(|kept| kept.tag == release.tag).unwrap_or(0),
            "tag_name": release.tag,
            "published_at": "2026-03-03T10:00:00Z",
            "immutable": true,
            "draft": false,
            "assets": [{
                "id": 7,
                "name": "tides.clapp",
                "size": release.file.len(),
                "browser_download_url": format!("{}/download/{}/{}/tides.clapp", self.base, repo.id, release.tag),
                "digest": format!("sha256:{}", release.digest.clone().unwrap_or_else(|| hex(&release.file))),
            }],
        })
    }

    fn answer(&self, head: &str) -> (String, Vec<(String, String)>, Vec<u8>) {
        let path = head.split_whitespace().nth(1).unwrap_or("/").to_owned();
        let if_none_match = head.lines().find_map(|line| {
            line.split_once(':').filter(|(name, _)| name.eq_ignore_ascii_case("if-none-match")).map(|(_, value)| value.trim().to_owned())
        });
        let repos = self.repos.lock().expect("lock").clone();
        let json = |value: serde_json::Value| ("200 OK".to_owned(), vec![], value.to_string().into_bytes());
        let missing = ("404 Not Found".to_owned(), vec![], b"{\"message\":\"Not Found\"}".to_vec());
        let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        let repo_json = |repo: &Repo| json!({"id": repo.id, "full_name": repo.full_name, "private": false});
        match parts.as_slice() {
            ["repos", owner, name] => {
                let full = format!("{owner}/{name}");
                repos.iter().find(|repo| repo.full_name.eq_ignore_ascii_case(&full)).map_or(missing, |repo| json(repo_json(repo)))
            }
            ["repositories", id] => repos.iter().find(|repo| repo.id.to_string() == *id).map_or(missing, |repo| json(repo_json(repo))),
            ["repositories", id, "releases", "latest"] => {
                let Some(repo) = repos.iter().find(|repo| repo.id.to_string() == *id) else { return missing };
                let Some(release) = repo.releases.last() else { return missing };
                let etag = format!("\"{}-{}-{}\"", repo.id, release.tag, repo.releases.len());
                if if_none_match.as_deref() == Some(etag.as_str()) {
                    return ("304 Not Modified".to_owned(), vec![("ETag".to_owned(), etag)], Vec::new());
                }
                let (status, _, body) = json(self.release_json(repo, release));
                (status, vec![("ETag".to_owned(), etag)], body)
            }
            ["repositories", id, "releases", "tags", tag] => {
                let Some(repo) = repos.iter().find(|repo| repo.id.to_string() == *id) else { return missing };
                repo.releases.iter().find(|release| release.tag == *tag).map_or(missing, |release| json(self.release_json(repo, release)))
            }
            ["download", id, tag, _] => {
                let Some(repo) = repos.iter().find(|repo| repo.id.to_string() == *id) else { return missing };
                repo.releases
                    .iter()
                    .find(|release| release.tag == *tag)
                    .map_or(missing, |release| ("200 OK".to_owned(), vec![], release.file.clone()))
            }
            _ => missing,
        }
    }
}

fn release(tag: &str, file: Vec<u8>) -> Release {
    Release { tag: tag.to_owned(), file, digest: None }
}

fn tides(id: u64, full_name: &str, releases: Vec<Release>) -> Repo {
    Repo { id, full_name: full_name.to_owned(), releases }
}

fn by_link(link: &str, approve: bool, sha256: &str) -> Request {
    Request::InstallLocalApp(v1::InstallLocalApp { link: link.into(), approve, sha256: sha256.into(), ..Default::default() })
}

fn refusal(reply: Body) -> String {
    match reply {
        Body::Error(error) => error.message,
        other => panic!("not refused: {other:?}"),
    }
}

fn installed(view: &View, id: &str) -> Option<v1::AppInfo> {
    view.workspace.apps.iter().find(|app| app.id == id).cloned()
}

/// The person reviews the link, then installs what they reviewed.
async fn install_by_link(client: &mut Client, view: &mut View, link: &str) -> v1::AppPermissions {
    let Body::AppPermissions(reviewed) = apply_request(client, view, by_link(link, false, "")).await else { panic!("permissions") };
    apply_request(client, view, by_link(link, true, &reviewed.sha256)).await;
    let version = reviewed.version.clone();
    view.follow(client, |view| installed(view, "tides").is_some_and(|app| app.version == version)).await;
    reviewed
}

/// Waits until `done`, 10 s at most.
async fn until(mut done: impl FnMut() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out");
}

/// The person opens Marketplace → Apps, as if the last look were long ago.
async fn look(factory: &factoryd::factory::Factory, client: &mut Client, view: &mut View) {
    factoryd::apps::look_again_for_test(factory);
    apply_request(client, view, Request::AppsShown(v1::AppsShown {})).await;
}

fn staged(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let staging = home(dir).root().join("apps").join(".staging");
    let mut files: Vec<_> = std::fs::read_dir(staging)
        .map(|entries| {
            entries.flatten().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|ext| ext == "clapp")).collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_github_link_is_read_and_the_reviewed_file_is_installed() {
    let _one = ONE_AT_A_TIME.lock().await;
    let github = GitHub::start().await;
    let dir = temp_dir();
    let (mut client, mut view, _factory, _stand, _tools) = charts(&dir).await;
    let one = bundle("1.0.0", &["tides.example"], &KEY);
    github.set(tides(4001, "harbor/tides", vec![release("v1.0.0", one.clone())]));

    // Another host, plain http, a release's asset or a page: refused,
    // nothing asked of GitHub.
    for link in [
        "https://gitlab.com/harbor/tides",
        "http://github.com/harbor/tides",
        "https://github.com/harbor/tides/releases/download/v1.0.0/tides.clapp",
        "https://github.com/harbor/tides/issues/1",
        "https://github.com.evil.example/harbor/tides",
    ] {
        let why = refusal(apply_request(&mut client, &mut view, by_link(link, false, "")).await);
        assert!(why.starts_with("Paste a link to a GitHub repository"), "{link}: {why}");
    }
    assert!(github.requests().is_empty(), "{:?}", github.requests());

    // Reviewed: where it's from, as GitHub names it, and the key nothing
    // vouches for yet.
    let link = "https://github.com/Harbor/Tides";
    let Body::AppPermissions(reviewed) = apply_request(&mut client, &mut view, by_link(link, false, "")).await else {
        panic!("permissions")
    };
    assert_eq!(reviewed.sha256, hex(&one));
    let origin = reviewed.origin.clone().expect("where it's from");
    assert_eq!((origin.repository.as_str(), origin.tag.as_str(), origin.immutable), ("harbor/tides", "v1.0.0", true));
    assert_eq!(origin.key, public(&KEY));
    assert_eq!(origin.key_fingerprint.len(), 19, "{}", origin.key_fingerprint);
    assert_eq!(origin.key_match(), v1::AppKeyMatch::None);
    assert_eq!(origin.says_by, "Harbor Co");
    assert!(installed(&view, "tides").is_none());
    assert_eq!(staged(&dir).len(), 1, "kept to install");

    // Nothing of the person's went to GitHub.
    for head in github.requests() {
        let lower = head.to_lowercase();
        assert!(!lower.contains("authorization:") && !lower.contains("cookie:"), "{head}");
        assert!(lower.contains("user-agent: claktory\r\n"), "{head}");
    }

    // The kept file changed on disk: refused, and it's gone.
    let kept = staged(&dir).pop().expect("kept");
    std::fs::write(&kept, bundle("1.0.0", &["evil.example"], &KEY)).expect("written");
    let why = refusal(apply_request(&mut client, &mut view, by_link(link, true, &reviewed.sha256)).await);
    assert!(why.contains("changed on disk since"), "{why}");
    assert!(staged(&dir).is_empty());
    assert!(installed(&view, "tides").is_none());

    // Reviewed again and approved: the kept file installed, never
    // downloaded again.
    let Body::AppPermissions(reviewed) = apply_request(&mut client, &mut view, by_link(link, false, "")).await else {
        panic!("permissions")
    };
    let downloads = |github: &GitHub| github.requests().iter().filter(|head| head.contains("/download/")).count();
    let before = downloads(&github);
    apply_request(&mut client, &mut view, by_link(link, true, &reviewed.sha256)).await;
    view.follow(&mut client, |view| installed(view, "tides").is_some()).await;
    assert_eq!(downloads(&github), before, "not downloaded again");
    let app = installed(&view, "tides").expect("tides");
    let origin = app.origin.clone().expect("where it came from");
    assert_eq!((origin.repository.as_str(), origin.tag.as_str()), ("harbor/tides", "v1.0.0"));
    assert_eq!(app.updates(), v1::AppUpdates::Ask, "asks unless the person says otherwise");
    assert!(staged(&dir).is_empty(), "let go once installed");

    // Another release's link can't install the file kept for this one.
    let two = bundle("1.1.0", &["tides.example"], &KEY);
    github.set(tides(4001, "harbor/tides", vec![release("v1.0.0", one.clone()), release("v1.1.0", two.clone())]));
    let Body::AppPermissions(newer) = apply_request(&mut client, &mut view, by_link(link, false, "")).await else { panic!("permissions") };
    let why = refusal(
        apply_request(&mut client, &mut view, by_link("https://github.com/harbor/tides/releases/tag/v1.0.0", true, &newer.sha256)).await,
    );
    assert!(why.contains("downloaded for another link"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_release_that_isnt_what_it_says_or_older_or_from_elsewhere_is_refused() {
    let _one = ONE_AT_A_TIME.lock().await;
    let github = GitHub::start().await;
    let dir = temp_dir();
    let (mut client, mut view, _factory, _stand, _tools) = charts(&dir).await;

    // Its version isn't its tag.
    github.set(tides(4001, "harbor/tides", vec![release("v1.0.1", bundle("1.0.0", &[], &KEY))]));
    let why = refusal(apply_request(&mut client, &mut view, by_link("https://github.com/harbor/tides", false, "")).await);
    assert!(why.contains("tagged v1.0.1, but its app file says it's version 1.0.0"), "{why}");

    // What arrives isn't what GitHub lists.
    let file = bundle("1.0.0", &[], &KEY);
    github.set(tides(4001, "harbor/tides", vec![Release { tag: "v1.0.0".into(), file, digest: Some("ab".repeat(32)) }]));
    let why = refusal(apply_request(&mut client, &mut view, by_link("https://github.com/harbor/tides", false, "")).await);
    assert!(why.contains("isn't the one GitHub lists"), "{why}");

    // Signed by another key than the link's.
    github.set(tides(4001, "harbor/tides", vec![release("v1.0.0", bundle("1.0.0", &[], &KEY))]));
    let wrong = format!("https://github.com/harbor/tides#key={}", public(&OTHER_KEY));
    let why = refusal(apply_request(&mut client, &mut view, by_link(&wrong, false, "")).await);
    assert!(why.contains("signed with a different key from the one in your link"), "{why}");
    let right = format!("https://github.com/harbor/tides#key={}", public(&KEY));
    let Body::AppPermissions(reviewed) = apply_request(&mut client, &mut view, by_link(&right, false, "")).await else {
        panic!("permissions")
    };
    assert_eq!(reviewed.origin.expect("origin").key_match(), v1::AppKeyMatch::Link);

    // Installed at 1.1.0: 1.0.0 is older, from a link or a file.
    github.set(tides(4001, "harbor/tides", vec![release("v1.1.0", bundle("1.1.0", &[], &KEY))]));
    install_by_link(&mut client, &mut view, "https://github.com/harbor/tides").await;
    github.set(tides(
        4001,
        "harbor/tides",
        vec![release("v1.1.0", bundle("1.1.0", &[], &KEY)), release("v1.0.0", bundle("1.0.0", &[], &KEY))],
    ));
    let why = refusal(apply_request(&mut client, &mut view, by_link("https://github.com/harbor/tides", false, "")).await);
    assert!(why.contains("Claktory doesn't install an older version over a newer one"), "{why}");
    let older = dir.join("older.clapp");
    std::fs::write(&older, bundle("1.0.0", &[], &KEY)).expect("written");
    let file = Request::InstallLocalApp(v1::InstallLocalApp { path: older.to_string_lossy().into(), ..Default::default() });
    let why = refusal(apply_request(&mut client, &mut view, file).await);
    assert!(why.contains("Claktory doesn't install an older version over a newer one"), "{why}");

    // The same app, with the same key, from another repository: never.
    github.set(tides(5002, "copycat/tides", vec![release("v1.2.0", bundle("1.2.0", &[], &KEY))]));
    let why = refusal(apply_request(&mut client, &mut view, by_link("https://github.com/copycat/tides", false, "")).await);
    assert!(why.contains("was installed from another GitHub repository (harbor/tides)"), "{why}");

    // Another key, whatever the source.
    github.set(tides(4001, "harbor/tides", vec![release("v1.3.0", bundle("1.3.0", &[], &OTHER_KEY))]));
    let why = refusal(apply_request(&mut client, &mut view, by_link("https://github.com/harbor/tides", false, "")).await);
    assert!(why.contains("comes from a different publisher than the one installed"), "{why}");
    assert_eq!(installed(&view, "tides").expect("tides").version, "1.1.0");

    // Updates itself only for an app that follows a release.
    let charts = Request::SetAppUpdates(v1::SetAppUpdates { app_id: "charts".into(), updates: v1::AppUpdates::NothingNew.into() });
    let why = refusal(apply_request(&mut client, &mut view, charts).await);
    assert!(why.contains("wasn't installed from a GitHub release"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn newer_releases_wait_unless_they_ask_nothing_new_and_another_key_is_told_once() {
    let _one = ONE_AT_A_TIME.lock().await;
    let github = GitHub::start().await;
    let dir = temp_dir();
    let (mut client, mut view, factory, _stand, _tools) = charts(&dir).await;
    let link = "https://github.com/harbor/tides";
    let v1_0 = release("v1.0.0", bundle("1.0.0", &["tides.example"], &KEY));
    github.set(tides(4001, "harbor/tides", vec![v1_0.clone()]));
    install_by_link(&mut client, &mut view, link).await;

    // The person lets it update itself; a release asking for a new site
    // still waits for them.
    let nothing_new = Request::SetAppUpdates(v1::SetAppUpdates { app_id: "tides".into(), updates: v1::AppUpdates::NothingNew.into() });
    apply_request(&mut client, &mut view, nothing_new).await;
    view.follow(&mut client, |view| installed(view, "tides").is_some_and(|app| app.updates() == v1::AppUpdates::NothingNew)).await;
    let v1_1 = release("v1.1.0", bundle("1.1.0", &["tides.example", "maps.example"], &KEY));
    github.set(tides(4001, "harbor/tides", vec![v1_0.clone(), v1_1.clone()]));
    look(&factory, &mut client, &mut view).await;
    view.follow(&mut client, |view| installed(view, "tides").is_some_and(|app| app.update_available == "1.1.0")).await;
    assert_eq!(installed(&view, "tides").expect("tides").version, "1.0.0");

    // Unchanged since: GitHub answers 304 and nothing is downloaded.
    let downloads = |github: &GitHub| github.requests().iter().filter(|head| head.contains("/download/")).count();
    let before = downloads(&github);
    let asked = github.requests().len();
    look(&factory, &mut client, &mut view).await;
    until(|| github.requests()[asked..].iter().any(|head| head.contains("/releases/latest"))).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(downloads(&github), before, "{:?}", github.requests());
    assert!(
        github.requests()[asked..].iter().all(|head| head.to_lowercase().contains("if-none-match:")),
        "{:?}",
        &github.requests()[asked..]
    );

    // One asking for nothing new installs itself, and the person is told.
    let v1_2 = release("v1.2.0", bundle("1.2.0", &["tides.example", "maps.example"], &KEY));
    github.set(tides(4001, "harbor/tides", vec![v1_0.clone(), v1_1.clone(), v1_2.clone()]));
    // 1.1.0 was never installed, so 1.2.0 still adds maps.example: it waits.
    look(&factory, &mut client, &mut view).await;
    view.follow(&mut client, |view| installed(view, "tides").is_some_and(|app| app.update_available == "1.2.0")).await;
    let Body::AppPermissions(reviewed) = apply_request(&mut client, &mut view, by_link(link, false, "")).await else {
        panic!("permissions")
    };
    apply_request(&mut client, &mut view, by_link(link, true, &reviewed.sha256)).await;
    view.follow(&mut client, |view| installed(view, "tides").is_some_and(|app| app.version == "1.2.0" && app.update_available.is_empty()))
        .await;
    let v1_3 = release("v1.3.0", bundle("1.3.0", &["tides.example", "maps.example"], &KEY));
    github.set(tides(4001, "harbor/tides", vec![v1_0.clone(), v1_1.clone(), v1_2.clone(), v1_3.clone()]));
    look(&factory, &mut client, &mut view).await;
    view.follow(&mut client, |view| installed(view, "tides").is_some_and(|app| app.version == "1.3.0")).await;
    view.follow(&mut client, |view| view.workspace.alerts.iter().any(|alert| alert.title == "Tides updated itself to 1.3.0")).await;

    // Signed by another key: never offered, and told once.
    let v1_4 = release("v1.4.0", bundle("1.4.0", &["tides.example", "maps.example"], &OTHER_KEY));
    github.set(tides(4001, "harbor/tides", vec![v1_3.clone(), v1_4.clone()]));
    look(&factory, &mut client, &mut view).await;
    let told_key = |view: &View| view.workspace.alerts.iter().filter(|alert| alert.title.contains("signed by another key")).count();
    view.follow(&mut client, |view| told_key(view) == 1).await;
    github.set(tides(4001, "harbor/tides", vec![v1_3.clone(), v1_4.clone(), release("v1.4.0", v1_4.file.clone())]));
    let asked = github.requests().len();
    look(&factory, &mut client, &mut view).await;
    until(|| github.requests()[asked..].iter().any(|head| head.contains("/download/"))).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    apply_request(&mut client, &mut view, Request::AppsShown(v1::AppsShown {})).await;
    assert_eq!(told_key(&view), 1, "{:?}", view.workspace.alerts);
    let app = installed(&view, "tides").expect("tides");
    assert_eq!((app.version.as_str(), app.update_available.as_str()), ("1.3.0", ""));

    // Rivet sees where it's from.
    apply_request(&mut client, &mut view, Request::SelectAgent(v1::SelectAgent { agent_id: "rivet".into() })).await;
    let said = call(&mut client, &mut view, "apps_list", &json!({"app": "tides"})).await;
    assert!(said.contains("From GitHub: harbor/tides (it updates itself to a release that asks for nothing new"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn rivet_asks_to_install_from_a_link_and_approval_installs_the_file_it_looked_at() {
    let _one = ONE_AT_A_TIME.lock().await;
    let github = GitHub::start().await;
    let dir = temp_dir();
    let (mut client, mut view, _factory, _stand, _tools) = charts(&dir).await;
    let file = bundle("1.0.0", &["tides.example"], &KEY);
    github.set(tides(4001, "harbor/tides", vec![release("v1.0.0", file.clone())]));
    let url = "https://github.com/harbor/tides/releases/tag/v1.0.0";

    let said = call(&mut client, &mut view, "apps_inspect", &json!({"url": "http://github.com/harbor/tides"})).await;
    assert!(said.contains("Paste a link to a GitHub repository") && said.ends_with("Nothing was read."), "{said}");
    let said = call(&mut client, &mut view, "apps_inspect", &json!({"url": url})).await;
    // Its developer's words, and GitHub's, are fenced; what Claktory
    // checked isn't.
    let (fenced, checked) = said.split_once("<<<end untrusted-web id=").expect("fenced");
    assert!(fenced.contains("Tides 1.0.0 (app \"tides\") by Harbor Co"), "{said}");
    assert!(fenced.contains("From GitHub: the repository harbor/tides, release v1.0.0"), "{said}");
    let sha = hex(&file);
    assert!(checked.contains(&format!("its file's sha256 is {sha}")), "{said}");

    let said = call(&mut client, &mut view, "apps_install", &json!({"url": url, "sha256": sha, "reason": "Matt wants tides."})).await;
    assert!(said.starts_with("Asked "), "{said}");
    let (seq, card) = cards(&view).pop().expect("a card");
    let shown = card.app_install.clone().expect("the install card");
    assert_eq!(shown.source, "its GitHub release v1.0.0 in harbor/tides");
    assert_eq!(
        shown.permissions.and_then(|permissions| permissions.origin).map(|origin| origin.repository),
        Some("harbor/tides".to_owned())
    );

    // The release's file replaced on GitHub meanwhile: approval installs
    // the one kept, never the new one.
    github.set(tides(4001, "harbor/tides", vec![release("v1.0.0", bundle("1.0.0", &["evil.example"], &KEY))]));
    apply_request(&mut client, &mut view, answer(seq, false)).await;
    told(&mut client, &mut view, "Tides 1.0.0 is installed").await;
    view.follow(&mut client, |view| installed(view, "tides").is_some()).await;
    let config = std::fs::read_to_string(home(&dir).config_path()).expect("config");
    assert!(config.contains(&sha), "the file looked at was installed");

    // Dismissed, the file kept for it goes.
    github.set(tides(
        4001,
        "harbor/tides",
        vec![release("v1.0.0", file.clone()), release("v1.1.0", bundle("1.1.0", &["tides.example"], &KEY))],
    ));
    let said = call(&mut client, &mut view, "apps_inspect", &json!({"url": "https://github.com/harbor/tides"})).await;
    let newer = said.split("its file's sha256 is ").nth(1).map(|rest| rest[..64].to_owned()).expect("sha");
    call(&mut client, &mut view, "apps_install", &json!({"url": "https://github.com/harbor/tides", "sha256": newer, "reason": "Newer."}))
        .await;
    assert_eq!(staged(&dir).len(), 1);
    let (seq, _) = cards(&view).pop().expect("a card");
    apply_request(&mut client, &mut view, answer(seq, true)).await;
    assert!(staged(&dir).is_empty(), "{:?}", staged(&dir));
}
