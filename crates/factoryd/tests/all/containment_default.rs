//! Containment on by default: until the person chooses, agents' commands
//! are contained wherever this computer can contain them, and wherever it
//! ever did; elsewhere they run as before, until it can. One alert says so,
//! once, with no answer to give.

use std::path::Path;
use std::sync::Arc;

use factory_protocol::v1::{self, client_message, server_message::Body};

use crate::common::{Client, Scripted, View, apply_request, home, temp_dir};

async fn open(dir: &Path) -> (Arc<factoryd::Factory>, Client, View) {
    factoryd::sandbox::executable_before_open_for_test(home(dir).root(), env!("CARGO_BIN_EXE_factoryd"));
    let factory = factoryd::Factory::open(home(dir), Arc::new(Scripted::signed_in())).await.expect("open");
    let (client, view) = crate::accounts::serve(&factory, dir).await;
    (factory, client, view)
}

fn settings(view: &View) -> v1::Settings {
    view.workspace.settings.clone().unwrap_or_default()
}

/// Whether this computer can contain agents' commands, as Settings says:
/// where a run says it must (CLAKTORY_EXPECT_CONTAINMENT, a VM's), a test
/// that can't is a failure, never a skip.
fn can_contain(view: &View) -> bool {
    let settings = settings(view);
    let expected = std::env::var_os("CLAKTORY_EXPECT_CONTAINMENT").is_some();
    assert!(
        settings.command_containment_available || !expected,
        "this computer was to contain agents' commands: {}",
        settings.command_containment_unavailable
    );
    settings.command_containment_available
}

fn notices(view: &View) -> Vec<v1::Alert> {
    view.workspace.alerts.iter().filter(|alert| alert.containment_notice != 0).cloned().collect()
}

/// As a Claktory with conversations from before containment was on by
/// default is marked when it updates.
fn from_before(dir: &Path) {
    let db = rusqlite::Connection::open(home(dir).db_path()).expect("factory.db");
    db.execute("INSERT OR IGNORE INTO sandbox_settings (name, value) VALUES ('before_default', 1)", []).expect("marked");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_claktory_that_never_chose_is_contained_wherever_it_can_be_and_told_once() {
    let dir = temp_dir();
    factoryd::sandbox::default_on_for_test(home(&dir).root());
    let (_new, _client, view) = open(&dir).await;
    can_contain(&view);
    let now = settings(&view);
    assert!(!now.command_containment_chosen);
    assert_eq!(now.command_containment, now.command_containment_available, "not the default: {now:?}");
    assert!(notices(&view).is_empty(), "a new Claktory told in its first minutes: {:?}", notices(&view));

    from_before(&dir);
    let (_updated, mut client, mut view) = open(&dir).await;
    let told = notices(&view);
    assert_eq!(told.len(), 1, "{told:?}");
    if now.command_containment_available {
        assert_eq!(told[0].containment_notice, v1::ContainmentNotice::TurnedOn as i32);
        assert_eq!(told[0].title, "Claktory now contains agents' commands");
        assert!(told[0].text.ends_with("Turn it off in Settings → Security."), "{told:?}");
    } else {
        assert_eq!(told[0].containment_notice, v1::ContainmentNotice::NotHere as i32);
        assert!(told[0].text.starts_with(&now.command_containment_unavailable), "it doesn't say why: {told:?}");
    }
    let (_again, _client, again) = open(&dir).await;
    assert_eq!(notices(&again).len(), 1, "told again at the next start");

    let off = client_message::Body::SetCommandContainment(v1::SetCommandContainment { on: false });
    assert!(matches!(apply_request(&mut client, &mut view, off).await, Body::Ack(_)));
    view.follow(&mut client, |view| settings(view).command_containment_chosen).await;
    assert!(!settings(&view).command_containment, "the person's choice didn't stand");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_computer_that_never_contained_runs_commands_as_before_until_it_can() {
    let dir = temp_dir();
    factoryd::sandbox::default_on_for_test(home(&dir).root());
    let (factory, mut client, mut view) = open(&dir).await;
    let could = can_contain(&view);
    factoryd::sandbox::set_namespace_refused_for_test(&factory);
    from_before(&dir);
    factoryd::sandbox::settle_for_test(&factory);
    view.follow(&mut client, |view| !notices(view).is_empty()).await;
    let now = settings(&view);
    assert!(!now.command_containment && !now.command_containment_available && !now.command_containment_chosen, "{now:?}");
    let told = notices(&view);
    assert_eq!(told[0].containment_notice, v1::ContainmentNotice::NotHere as i32, "{told:?}");
    assert!(told[0].text.starts_with(factoryd::sandbox::NO_NAMESPACE), "{told:?}");
    assert!(!view.workspace.alerts.iter().any(|alert| alert.containment), "commands refused where they never were contained");

    factoryd::sandbox::set_namespace_given_for_test(&factory);
    factoryd::sandbox::settle_for_test(&factory);
    if could {
        view.follow(&mut client, |view| settings(view).command_containment && notices(view).is_empty()).await;
        assert!(!settings(&view).command_containment_chosen, "it turned on as the person's choice");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_computer_that_contained_before_refuses_commands_once_it_cant() {
    let dir = temp_dir();
    factoryd::sandbox::default_on_for_test(home(&dir).root());
    let (factory, mut client, mut view) = open(&dir).await;
    if !can_contain(&view) {
        // Contained commands run only where this process may contain them.
        return;
    }
    factoryd::sandbox::set_executable_for_test(&factory, env!("CARGO_BIN_EXE_factoryd"));
    factoryd::sandbox::set_user_home_for_test(&factory, &dir.join("user"));
    std::fs::create_dir_all(dir.join("user")).expect("the person's home");
    apply_request(&mut client, &mut view, crate::common::create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, crate::common::create_agent("site", "Ana", "")).await;
    let ran =
        crate::pipes::call(&mut client, &mut view, "ana", "bash", &serde_json::json!({"command": "echo contained"}).to_string()).await;
    assert!(ran.contains("contained"), "{ran}");
    factoryd::sandbox::set_namespace_refused_for_test(&factory);
    factoryd::sandbox::settle_for_test(&factory);
    factoryd::sandbox::check_refused_for_test(&factory);
    view.follow(&mut client, |view| view.workspace.alerts.iter().any(|alert| alert.containment)).await;
    assert!(settings(&view).command_containment, "a computer that lost containment it had runs commands uncontained");
    let refused = crate::pipes::call(&mut client, &mut view, "ana", "bash", &serde_json::json!({"command": "echo ran"}).to_string()).await;
    assert!(!refused.lines().any(|line| line == "ran"), "{refused}");
}

/// Under the default, a gpg setting with another name (a hard link, which
/// no rule on its path keeps a command from writing through that name)
/// keeps containment off on this computer until the person makes it a file
/// of its own, the alert saying so, rather than every command refused; once
/// it is, the default turns on.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_gpg_setting_with_another_name_keeps_the_default_off_until_its_a_file_of_its_own() {
    if std::env::var_os("GNUPGHOME").is_some() {
        eprintln!("skipped: GNUPGHOME names gpg's folder elsewhere");
        return;
    }
    another_name_keeps_the_default_off(".gnupg/gpg-agent.conf").await;
}

/// The same for a shell rc file, which runs later as the person.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_startup_file_with_another_name_keeps_the_default_off_until_its_a_file_of_its_own() {
    another_name_keeps_the_default_off(".zshrc").await;
}

/// The person's file at `relative` in their home, with another name in a
/// dotfiles folder: containment's default stays off, commands run, the
/// alert says how to fix it; once fixed, the default turns on and commands
/// are contained.
#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn another_name_keeps_the_default_off(relative: &str) {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir();
    factoryd::sandbox::default_on_for_test(home(&dir).root());
    let (factory, mut client, mut view) = open(&dir).await;
    if !settings(&view).command_containment_available {
        assert!(std::env::var_os("CLAKTORY_EXPECT_CONTAINMENT").is_none(), "this computer was expected to contain commands");
        return;
    }
    let user = dir.join("user");
    let file = user.join(relative);
    let folder = file.parent().expect("its folder");
    std::fs::create_dir_all(folder).expect("the person's folder");
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).expect("its mode");
    let other = user.join("dotfiles").join(file.file_name().expect("its name"));
    std::fs::create_dir_all(other.parent().expect("the dotfiles")).expect("the person's dotfiles");
    std::fs::write(&other, "# the person's\n").expect("the person's file");
    std::fs::hard_link(&other, &file).expect("its other name in the home");
    factoryd::sandbox::set_executable_for_test(&factory, env!("CARGO_BIN_EXE_factoryd"));
    factoryd::sandbox::set_user_home_for_test(&factory, &user);
    apply_request(&mut client, &mut view, crate::common::create_project("Site", &dir.join("site"))).await;
    apply_request(&mut client, &mut view, crate::common::create_agent("site", "Ana", "")).await;
    from_before(&dir);
    factoryd::sandbox::settle_for_test(&factory);
    let not_here = |view: &View| notices(view).iter().any(|alert| alert.containment_notice == v1::ContainmentNotice::NotHere as i32);
    view.follow(&mut client, |view| !settings(view).command_containment && not_here(view)).await;
    let told = notices(&view);
    let ran = crate::pipes::call(&mut client, &mut view, "ana", "bash", &serde_json::json!({"command": "echo ran"}).to_string()).await;

    std::fs::remove_file(&file).expect("the person removes the other name");
    std::fs::write(&file, "# the person's\n").expect("and makes it a file of its own");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).expect("its mode");
    factoryd::sandbox::settle_for_test(&factory);
    view.follow(&mut client, |view| settings(view).command_containment && !not_here(view)).await;
    let script = format!("printf x >> '{}' 2>/dev/null && echo WROTE || echo DENIED", user.join(".bash_profile").display());
    let contained = crate::pipes::call(&mut client, &mut view, "ana", "bash", &serde_json::json!({"command": script}).to_string()).await;

    assert!(told.iter().any(|alert| alert.text.contains("file of its own")), "{relative}: the alert doesn't say how to fix it: {told:?}");
    assert!(!settings(&view).command_containment_chosen, "it turned on as the person's choice");
    assert!(ran.lines().any(|line| line == "ran"), "{relative}: commands were refused while containment couldn't apply here: {ran}");
    assert!(
        contained.contains("DENIED") && !contained.contains("WROTE"),
        "{relative}: the default turned on, but commands aren't contained: {contained}"
    );
}

/// What every agent's commands are kept from writing, as a broker of
/// Claktory's asks before it runs a program for them: nothing while
/// containment is off; while it's on, the person's startup files, where
/// their programs are installed, Homebrew's settings, Claktory's own
/// programs, the chats and other agents' folders, and never an agent's
/// project or its own folder.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_agents_commands_cant_write_is_known_while_they_are_contained() {
    let dir = temp_dir();
    let user = dir.join("user");
    std::fs::create_dir_all(user.join(".config")).expect("the person's home");
    let (factory, _client, _view) = open(&dir).await;
    factoryd::sandbox::set_user_home_for_test(&factory, &user);
    let mut kept = vec![
        user.join(".config/homebrew/brew.env"),
        user.join(".zshrc"),
        user.join(".netrc"),
        home(&dir).root().join("bin/factoryd"),
        home(&dir).agent_dir("bo").join("tasks/task-1.log"),
        home(&dir).root().join("chats/1/segment-0001.jsonl"),
    ];
    if cfg!(target_os = "macos") {
        kept.push(std::path::PathBuf::from("/usr/local/lib/libplanted.dylib"));
        kept.push(std::path::PathBuf::from("/opt/homebrew/Cellar/git/2.0/bin/git"));
    }
    std::fs::create_dir_all(home(&dir).agent_dir("ana").join("tasks")).expect("ana's folder");
    let free = [dir.join("site/notes.txt"), home(&dir).agent_dir("ana").join("tasks/task-1.status")];
    let denied = |path: &std::path::PathBuf| factoryd::sandbox::writes_denied(&factory, Some("ana"), path);

    let while_off: Vec<&std::path::PathBuf> = kept.iter().filter(|path| denied(path)).collect();
    let db = rusqlite::Connection::open(home(&dir).db_path()).expect("factory.db");
    db.execute("INSERT OR REPLACE INTO sandbox_settings (name, value) VALUES ('contain', 1)", []).expect("turned on");
    let written: Vec<&std::path::PathBuf> = kept.iter().filter(|path| !denied(path)).collect();
    let refused: Vec<&std::path::PathBuf> = free.iter().filter(|path| denied(path)).collect();

    assert!(while_off.is_empty(), "denied while containment is off: {while_off:?}");
    assert!(written.is_empty(), "agents' commands could write these: {written:?}");
    assert!(refused.is_empty(), "an agent's project or its own folder: {refused:?}");
    assert!(
        factoryd::sandbox::writes_denied(&factory, None, &free[1]),
        "an agent's folder, for what every agent's commands can't write"
    );
}
