//! Homebrew run by Claktory for an agent, outside its containment
//! (`factoryd::capabilities::homebrew`): only once the person lets that
//! agent, only for its own command (its key), only what the broker allows,
//! in Claktory's own environment; what it installed is all it may upgrade
//! or uninstall.

use std::path::{Path, PathBuf};

use factory_protocol::v1::{self, ErrorCode, client_message::Body as Request, server_message::Body};
use factoryd::capabilities::homebrew;

use crate::common::{Client, View, apply_request, create_agent, create_project, home, start, temp_dir};

/// A brew that keeps what's installed in a file beside it, and writes its
/// arguments (one run a line) and its environment there too.
fn fake_brew(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let folder = dir.join("brew");
    std::fs::create_dir_all(&folder).expect("its folder");
    std::fs::write(folder.join("installed"), "git\n").expect("the person's own git");
    let brew = folder.join("brew");
    std::fs::write(
        &brew,
        r#"#!/bin/sh
dir=$(dirname "$0")
echo "$*" >> "$dir/argv"
env | sort > "$dir/env"
verb=$1
shift
for name in "$@"; do
  case "$name" in -*) continue;; esac
  case "$verb" in
    list) grep -qx "$name" "$dir/installed"; exit $?;;
    install) echo "$name" >> "$dir/installed"; echo "installed $name";;
    upgrade) echo "upgraded $name";;
    uninstall) grep -vx "$name" "$dir/installed" > "$dir/installed.new"; mv "$dir/installed.new" "$dir/installed"; echo "uninstalled $name";;
  esac
done
"#,
    )
    .expect("brew");
    std::fs::set_permissions(&brew, std::fs::Permissions::from_mode(0o755)).expect("executable");
    brew
}

/// What brew was run with, but its checks of what's installed.
fn runs(brew: &Path) -> Vec<String> {
    let argv = std::fs::read_to_string(brew.with_file_name("argv")).unwrap_or_default();
    argv.lines().filter(|line| !line.starts_with("list --versions")).map(str::to_owned).collect()
}

/// A connection as an agent's command makes it: with the tool token.
async fn command(addr: std::net::SocketAddr) -> Client {
    let mut client = Client::open(addr).await;
    let hello = v1::Hello {
        protocol_version: factory_protocol::PROTOCOL_VERSION,
        client_version: "factoryd-cli 0.1.0".into(),
        token: crate::common::tool_token(addr),
        ..Default::default()
    };
    client.send(v1::ClientMessage { id: 1, body: Some(Request::Hello(hello)) }).await;
    client.welcomed().await;
    client
}

async fn brew(client: &mut Client, key: &str, args: &str) -> v1::BrokerResult {
    let run = v1::BrokerRun { key: key.into(), program: "brew".into(), args: args.split_whitespace().map(str::to_owned).collect() };
    match client.request(Request::BrokerRun(run)).await.body {
        Body::BrokerResult(result) => result,
        other => panic!("expected a result, got {other:?}"),
    }
}

fn homebrew(on: Option<bool>, casks: Option<bool>) -> Request {
    let extension = v1::ExtensionChange {
        id: homebrew::CAPABILITY.into(),
        enabled: on,
        option_id: if casks.is_some() { "casks".into() } else { String::new() },
        value: casks.map(|on| v1::OptionValue { on, ..Default::default() }),
    };
    Request::UpdateAgent(v1::UpdateAgent { agent_id: "builder".into(), extension: Some(extension), ..Default::default() })
}

fn recorded(dir: &Path) -> Vec<(String, bool)> {
    let db = rusqlite::Connection::open(home(dir).db_path()).expect("factory.db");
    let mut statement = db.prepare("SELECT name, cask FROM homebrew_installs WHERE agent = 'builder' ORDER BY name").expect("the installs");
    statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).expect("rows").map(|row| row.expect("a row")).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn homebrew_runs_for_an_agent_only_as_the_person_let_it() {
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    let (mut person, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut person, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut person, &mut view, create_agent("site", "Builder", "")).await;
    std::fs::create_dir_all(dir.join("user")).expect("the person's home");
    factoryd::sandbox::set_user_home_for_test(&factory, &dir.join("user"));
    let db = rusqlite::Connection::open(home(&dir).db_path()).expect("factory.db");
    db.execute("INSERT INTO sandbox_settings (name, value) VALUES ('contain', 1) ON CONFLICT (name) DO UPDATE SET value = 1", []).expect("contained");
    let fake = fake_brew(&dir);
    homebrew::set_brew_for_test(&factory, Some(fake.clone()));
    let key = factoryd::capabilities::key_for_test(&factory, "builder");
    let mut agent = command(addr).await;

    // Not let: the command runs brew itself, contained, as without Claktory.
    let not_yet = brew(&mut agent, &key, "install jq").await;
    assert!(not_yet.run_here, "{not_yet:?}");
    // A key Claktory didn't give is no one's.
    let forged = brew(&mut agent, &"0".repeat(64), "install jq").await;
    assert_eq!(forged.refused, homebrew::UNKNOWN_KEY);
    // Only the person lets it.
    let reply = agent.request(homebrew(Some(true), None)).await;
    assert!(matches!(reply.body, Body::Error(ref error) if error.code() == ErrorCode::PersonOnly), "{:?}", reply.body);
    assert!(runs(&fake).is_empty(), "brew ran before the person let it");

    apply_request(&mut person, &mut view, homebrew(Some(true), None)).await;
    let shown = view.agent("builder").extensions.iter().find(|extension| extension.id == homebrew::CAPABILITY).cloned().expect("shown");
    assert!(shown.enabled && !shown.options["casks"].on, "{shown:?}");

    let installed = brew(&mut agent, &key, "install -q jq").await;
    assert_eq!((installed.exit_code, installed.output.as_str(), installed.refused.as_str()), (0, "installed jq\n", ""), "{installed:?}");
    let environment = std::fs::read_to_string(fake.with_file_name("env")).expect("its environment");
    let mut names: Vec<&str> =
        environment.lines().filter_map(|line| line.split_once('=')).map(|(name, _)| name).filter(|name| !["PWD", "SHLVL", "_"].contains(name)).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "HOME",
            "HOMEBREW_CACHE",
            "HOMEBREW_FORBID_PACKAGES_FROM_PATHS",
            "HOMEBREW_LOGS",
            "HOMEBREW_NO_AUTO_UPDATE",
            "HOMEBREW_NO_ENV_HINTS",
            "HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK",
            "HOMEBREW_NO_INSTALL_CLEANUP",
            "HOMEBREW_NO_INSTALL_UPGRADE",
            "HOMEBREW_TEMP",
            "LANG",
            "PATH",
            "TMPDIR"
        ],
        "{environment}"
    );
    assert!(environment.contains(&format!("HOME={}\n", dir.join("user").display())), "{environment}");
    // brew's temporary folder is the person's alone, and nothing of a run stays there.
    let temporary = home(&dir).root().join("homebrew");
    assert!(environment.contains(&format!("HOMEBREW_TEMP={}\n", temporary.join("tmp").display())), "{environment}");
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&temporary).expect("its folder").permissions()) & 0o777, 0o700);
    assert!(std::fs::read_dir(&temporary).expect("its folder").next().is_none(), "a run's files stayed");

    // The person's own git: brew runs, but it isn't the agent's to remove.
    assert_eq!(brew(&mut agent, &key, "install git").await.exit_code, 0);
    let refused = brew(&mut agent, &key, "uninstall git").await;
    assert!(refused.refused.contains("didn't install git"), "{refused:?}");
    assert!(brew(&mut agent, &key, "upgrade python").await.refused.contains("didn't install python"));
    assert_eq!(recorded(&dir), [("jq".to_owned(), false)]);

    // Nothing outside what's allowed reaches brew.
    for asked in ["tap user/tools", "install user/tools/jq", "install --HEAD jq", "install --cask firefox", "--prefix"] {
        assert!(!brew(&mut agent, &key, asked).await.refused.is_empty(), "{asked}");
    }
    apply_request(&mut person, &mut view, homebrew(None, Some(true))).await;
    assert_eq!(brew(&mut agent, &key, "install --cask firefox").await.exit_code, 0);
    assert_eq!(brew(&mut agent, &key, "upgrade jq").await.output, "upgraded jq\n");
    assert_eq!(brew(&mut agent, &key, "rm jq").await.output, "uninstalled jq\n");
    assert_eq!(recorded(&dir), [("firefox".to_owned(), true)]);
    assert_eq!(runs(&fake), ["install -q --formula jq", "install --formula git", "install --cask firefox", "upgrade --formula jq", "uninstall --formula jq"]);

    // A command's own brew asks the same way.
    let ran = std::process::Command::new(env!("CARGO_BIN_EXE_factoryd"))
        .args(["brew", "--", "install", "ripgrep"])
        .env_clear()
        .env(factoryd::capabilities::KEY_VARIABLE, &key)
        .env(homebrew::HOME_VARIABLE, home(&dir).root())
        .env(homebrew::PORT_VARIABLE, addr.port().to_string())
        .output()
        .expect("factoryd brew");
    assert!(ran.status.success(), "{ran:?}");
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "installed ripgrep\n");

    // Turned off, it's as before.
    apply_request(&mut person, &mut view, homebrew(Some(false), None)).await;
    assert!(brew(&mut agent, &key, "install wget").await.run_here);
    let ran = std::process::Command::new(env!("CARGO_BIN_EXE_factoryd"))
        .args(["brew", "--", "install", "wget"])
        .env_clear()
        .env(factoryd::capabilities::KEY_VARIABLE, &key)
        .env(homebrew::HOME_VARIABLE, home(&dir).root())
        .env(homebrew::PORT_VARIABLE, addr.port().to_string())
        .output()
        .expect("factoryd brew");
    assert_eq!((ran.status.code(), String::from_utf8_lossy(&ran.stderr).trim()), (Some(1), homebrew::ASK));
}

fn answer(agent: &str, seq: u64, dismiss: bool) -> Request {
    Request::AnswerAsk(v1::AnswerAsk { agent_id: agent.into(), seq, dismiss, ..Default::default() })
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_asks_for_homebrew_and_only_the_persons_approval_turns_it_on() {
    use crate::pipes::call;
    use crate::rivet_cards::cards;

    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut person, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut person, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut person, &mut view, create_agent("site", "Builder", "")).await;
    let on = |view: &View| view.agent("builder").extensions.iter().find(|extension| extension.id == homebrew::CAPABILITY).cloned().expect("shown");

    let said = call(&mut person, &mut view, "builder", "ask_for_homebrew", r#"{"reason": "The site needs jq."}"#).await;
    assert!(said.contains("doesn't contain agents' commands here"), "{said}");
    let db = rusqlite::Connection::open(home(&dir).db_path()).expect("factory.db");
    db.execute("INSERT INTO sandbox_settings (name, value) VALUES ('contain', 1) ON CONFLICT (name) DO UPDATE SET value = 1", []).expect("contained");

    // Dismissed: nothing is on, and it isn't asked again for a day.
    call(&mut person, &mut view, "builder", "ask_for_homebrew", r#"{"reason": "The site needs jq."}"#).await;
    let (seq, card) = cards(&view).pop().expect("a card");
    assert_eq!(card.title, "Builder asks to install with Homebrew");
    assert_eq!(card.action_reason, "The site needs jq.");
    let again = call(&mut person, &mut view, "builder", "ask_for_homebrew", r#"{"reason": "Still jq."}"#).await;
    assert!(again.contains("already waits"), "{again}");
    apply_request(&mut person, &mut view, Request::SelectAgent(v1::SelectAgent { agent_id: "builder".into() })).await;
    apply_request(&mut person, &mut view, answer("builder", seq, true)).await;
    assert!(!on(&view).enabled);
    let again = call(&mut person, &mut view, "builder", "ask_for_homebrew", r#"{"reason": "Still jq."}"#).await;
    assert!(again.contains("less than a day ago"), "{again}");
    db.execute("UPDATE asks SET decided = decided - 25 * 3600 * 1000 WHERE state = 'dismissed'", []).expect("a day later");

    // Approved: on for Builder, formulae only, as the card said.
    call(&mut person, &mut view, "builder", "ask_for_homebrew", r#"{"reason": "The site needs jq."}"#).await;
    let (seq, _) = cards(&view).pop().expect("a card");
    apply_request(&mut person, &mut view, Request::SelectAgent(v1::SelectAgent { agent_id: "builder".into() })).await;
    apply_request(&mut person, &mut view, answer("builder", seq, false)).await;
    view.follow(&mut person, |view| on(view).enabled).await;
    assert!(!on(&view).options["casks"].on);
    let again = call(&mut person, &mut view, "builder", "ask_for_homebrew", r#"{"reason": "jq"}"#).await;
    assert_eq!(again, "Homebrew is on for you already: run brew install.");

    // Apps too is a card of its own.
    call(&mut person, &mut view, "builder", "ask_for_homebrew", r#"{"reason": "Firefox for the tests.", "casks": true}"#).await;
    let (seq, card) = cards(&view).pop().expect("a card");
    assert_eq!(card.title, "Builder asks to install with Homebrew, apps too");
    apply_request(&mut person, &mut view, Request::SelectAgent(v1::SelectAgent { agent_id: "builder".into() })).await;
    apply_request(&mut person, &mut view, answer("builder", seq, false)).await;
    view.follow(&mut person, |view| on(view).options["casks"].on).await;
}

/// Builder, with Homebrew on (apps as `casks` says), contained, running the
/// fake brew: the person's connection, the command's, its key and brew.
async fn brewing(dir: &Path, casks: bool) -> (Client, View, Client, String, PathBuf) {
    let (addr, factory) = start(dir).await;
    let (mut person, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    apply_request(&mut person, &mut view, create_project("Site", &dir.join("site"))).await;
    apply_request(&mut person, &mut view, create_agent("site", "Builder", "")).await;
    std::fs::create_dir_all(dir.join("user")).expect("the person's home");
    factoryd::sandbox::set_user_home_for_test(&factory, &dir.join("user"));
    let db = rusqlite::Connection::open(home(dir).db_path()).expect("factory.db");
    db.execute("INSERT INTO sandbox_settings (name, value) VALUES ('contain', 1) ON CONFLICT (name) DO UPDATE SET value = 1", [])
        .expect("contained");
    let fake = fake_brew(dir);
    homebrew::set_brew_for_test(&factory, Some(fake.clone()));
    apply_request(&mut person, &mut view, homebrew(Some(true), None)).await;
    if casks {
        apply_request(&mut person, &mut view, homebrew(None, Some(true))).await;
    }
    let key = factoryd::capabilities::key_for_test(&factory, "builder");
    let agent = command(addr).await;
    (person, view, agent, key, fake)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_is_installed_only_once_the_person_turned_apps_on() {
    // brew takes a name that's only an app's as the app's, without --cask:
    // with apps off, every run that installs or changes says formulae.
    let dir = temp_dir();
    let (_person, _view, mut agent, key, fake) = brewing(&dir, false).await;
    assert_eq!(brew(&mut agent, &key, "install firefox").await.exit_code, 0);
    assert_eq!(brew(&mut agent, &key, "upgrade firefox").await.exit_code, 0);
    assert_eq!(brew(&mut agent, &key, "uninstall firefox").await.exit_code, 0);
    let ran = runs(&fake);
    assert_eq!(ran.len(), 3, "{ran:?}");
    assert!(ran.iter().all(|run| run.split_whitespace().any(|arg| arg == "--formula") && !run.contains("--cask")), "{ran:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn brew_never_works_in_a_folder_agents_commands_write() {
    // Where it unpacks, builds and stages: one the agent's commands could
    // write would let them change what brew builds or puts in its prefix
    // and /Applications, which run outside the sandbox.
    let dir = temp_dir();
    let (_person, _view, mut agent, key, fake) = brewing(&dir, false).await;
    assert_eq!(brew(&mut agent, &key, "install jq").await.exit_code, 0);
    let environment = std::fs::read_to_string(fake.with_file_name("env")).expect("its environment");
    let claktory = home(&dir).root().to_path_buf();
    let agents_own = [claktory.join("agents"), claktory.join("trees"), claktory.join("workspace")];
    for variable in ["HOMEBREW_TEMP", "TMPDIR"] {
        let place = environment
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{variable}=")))
            .map(PathBuf::from)
            .unwrap_or_else(|| panic!("{variable} isn't set, so brew works in the computer's shared temporary folder: {environment}"));
        assert!(place.starts_with(&claktory) && !agents_own.iter().any(|own| place.starts_with(own)), "{variable}={}", place.display());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_but_a_plain_brew_command_reaches_brew() {
    let dir = temp_dir();
    let (_person, _view, mut agent, key, fake) = brewing(&dir, false).await;
    let raw = |program: &str, args: &[&str]| v1::BrokerRun {
        key: key.clone(),
        program: program.into(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
    };
    for run in [
        raw("/opt/homebrew/bin/brew", &["install", "jq"]),
        raw("sh", &["-c", "id"]),
        raw("brew", &["install", "jq --HEAD"]),
        raw("brew", &["install", "jq\n--HEAD"]),
        raw("brew", &["install", "--HEAD=1", "jq"]),
        raw("brew", &["install", "--", "--HEAD"]),
        raw("brew", &["install", "--cask=firefox"]),
        raw("brew", &["install", "--casks", "firefox"]),
        raw("brew", &["install", "homebrew/cask/firefox"]),
        raw("brew", &["install", "file:///tmp/jq.rb"]),
        raw("brew", &["install", "/tmp/jq.rb"]),
        raw("brew", &["install", "../jq"]),
        raw("brew", &["install", "jq@1.7.rb"]),
        raw("brew", &["install", "JQ"]),
        raw("brew", &["install", "-v", "jq"]),
        raw("brew", &["install", "--debug", "jq"]),
        raw("brew", &["install", "--build-from-source", "jq"]),
        raw("brew", &["install", "--interactive", "jq"]),
        raw("brew", &["install", "--keep-tmp", "jq"]),
        raw("brew", &["install", "--overwrite", "jq"]),
        raw("brew", &["upgrade"]),
        raw("brew", &["services", "start", "jq"]),
        raw("brew", &["bundle", "--file=/tmp/Brewfile"]),
        raw("brew", &["link", "--overwrite", "jq"]),
        raw("brew", &["sh"]),
        raw("brew", &["ruby", "-e", "system('id')"]),
        raw("brew", &["install", "jq", "-e", "x"]),
        raw("brew", &["uninstall", "git"]),
        raw("brew", &["uninstall", "--force", "git"]),
    ] {
        let said = match agent.request(Request::BrokerRun(run.clone())).await.body {
            Body::BrokerResult(result) => result,
            other => panic!("expected a result, got {other:?}"),
        };
        assert!(!said.refused.is_empty() && !said.run_here, "{run:?}: {said:?}");
    }
    assert!(runs(&fake).is_empty(), "{:?}", runs(&fake));
}
