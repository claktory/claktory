//! The supervisor keeps Factory running through updates and undoes one whose
//! backend doesn't start. Runs the real factoryd in a temporary home on a
//! free port.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::common::{Client, View, apply_request, serves, temp_dir};
use factory_protocol::v1::{self, client_message, server_message::Body};

/// The factoryd under test: this build, or FACTORYD_UNDER_TEST's (a copy
/// signed with the Developer ID, say, to check that the supervisor and its
/// rollback work with signed builds). FACTORYD_UPDATE names the backend the
/// good update brings, by default the same.
pub(crate) fn factoryd(variable: &str) -> PathBuf {
    std::env::var_os(variable).map_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_factoryd")), PathBuf::from)
}

/// Stops the supervisor (and so its backend) when the test ends.
pub(crate) struct Supervisor(Child);

impl Drop for Supervisor {
    fn drop(&mut self) {
        #[cfg(unix)]
        let _ = Command::new("kill").arg(self.0.id().to_string()).status();
        // Its stop event, which it passes on to its backend, as SIGTERM.
        #[cfg(windows)]
        if factoryd::windows::stop::ask_to_stop(self.0.id()).is_err() {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

pub(crate) fn supervise(home: &Path, port: u16) -> Supervisor {
    supervise_with(home, port, &[])
}

fn supervise_with(home: &Path, port: u16, env: &[(&str, &str)]) -> Supervisor {
    let log = std::fs::File::create(home.join("factoryd.log")).expect("log");
    let child = Command::new(factoryd("FACTORYD_UNDER_TEST"))
        .arg("supervise")
        .envs(env.iter().copied())
        .env("FACTORY_HOME", home)
        .env("FACTORY_PORT", port.to_string())
        // The tests' person token for this home, as its backend's.
        .env("FACTORY_TEST_PERSON_TOKEN", factoryd::authority::person_token_for_test(home))
        .stdout(Stdio::from(log.try_clone().expect("log")))
        .stderr(Stdio::from(log))
        .spawn()
        .expect("start supervisor");
    Supervisor(child)
}

/// A hang guard, not a speed check: under load a restart can take many seconds.
const HANG: Duration = Duration::from_secs(90);

/// Connects and reads the state, or None when no backend serves now: one
/// that's going down (it may still accept the connection and then close it)
/// or not up yet.
async fn try_connect(addr: SocketAddr) -> Option<(Client, v1::Workspace)> {
    tokio::net::TcpStream::connect(addr).await.ok()?;
    // The test client panics on a refused or closed connection; here that's
    // "not now".
    let connecting = tokio::spawn(async move {
        let (client, workspace, _) = Client::connect(addr).await;
        (client, workspace)
    });
    connecting.await.ok()
}

/// Connects once the backend is up again, and waits for its state to pass `until`.
pub(crate) async fn reconnect(addr: SocketAddr, until: impl Fn(&v1::Workspace) -> bool) -> (Client, View) {
    let deadline = tokio::time::Instant::now() + HANG;
    while tokio::time::Instant::now() < deadline {
        if let Some((client, workspace)) = try_connect(addr).await
            && until(&workspace)
        {
            return (client, View { workspace, ..View::default() });
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the backend didn't come back as expected");
}

pub(crate) fn publish(home: &Path, version: &str, backend: &[u8]) {
    let release = home.join("releases").join(version);
    std::fs::create_dir_all(&release).expect("mkdir");
    std::fs::write(release.join(factoryd::home::program("factoryd")), backend).expect("write");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(release.join(factoryd::home::program("factoryd")), std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    std::fs::write(home.join("releases/latest"), version).expect("write");
}

pub(crate) fn install() -> client_message::Body {
    client_message::Body::InstallUpdate(v1::InstallUpdate { app_path: String::new() })
}

#[tokio::test]
async fn a_backend_update_that_does_not_start_is_undone_and_a_good_one_sticks() {
    let home = temp_dir().join("home");
    std::fs::create_dir_all(home.join("bin")).expect("mkdir");
    let original = std::fs::read(factoryd("FACTORYD_UNDER_TEST")).expect("read factoryd");
    let update = std::fs::read(factoryd("FACTORYD_UPDATE")).expect("read the update");
    // As the installer puts it: `bin/factoryd` (`factoryd.exe` on Windows).
    let installed = factoryd::home::Home::new(home.clone()).backend();
    std::fs::write(&installed, &original).expect("install");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&installed, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let port = std::net::TcpListener::bind("127.0.0.1:0").expect("bind").local_addr().expect("addr").port();
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    serves(addr, factoryd::home::Home::new(home.clone()));
    let _supervisor = supervise(&home, port);
    let (mut client, mut view) = reconnect(addr, |_| true).await;
    assert_eq!(view.workspace.version, "dev");
    // A vault with no key on disk: open only while a backend holds its key,
    // which each hands to the next.
    let recovery = client_message::Body::NewRecoveryKey(v1::NewRecoveryKey { proof: None, ..Default::default() });
    assert!(matches!(apply_request(&mut client, &mut view, recovery).await, Body::RecoveryKey(_)));
    let locked = client_message::Body::SetVaultLockedMode(v1::SetVaultLockedMode { locked_mode: true, proof: None });
    apply_request(&mut client, &mut view, locked).await;
    assert!(!home.join("vault/auto.key").exists());
    let open = |view: &View| view.workspace.vault.as_ref().is_some_and(|vault| vault.unlocked);

    // A release whose backend can't even run: one that exits at once, or on
    // Windows, where a script isn't a program, one that isn't a program.
    let broken: &[u8] = if cfg!(windows) { b"not a program" } else { b"#!/bin/sh\nexit 3\n" };
    publish(&home, "2099.01.01-0000", broken);
    drop((client, view));
    let (mut client, mut view) = reconnect(addr, |workspace| workspace.latest_release == "2099.01.01-0000").await;
    assert!(matches!(apply_request(&mut client, &mut view, install()).await, Body::Ack(_)));

    // The previous backend comes back and says what happened.
    let (_client, view) = reconnect(addr, |workspace| !workspace.update_error.is_empty()).await;
    assert_eq!(view.workspace.version, "dev");
    let said = &view.workspace.update_error;
    let (went_back, why) = said.split_once(" went back to the version before. ").expect(said);
    assert!(went_back.starts_with("2099.01.01-0000 didn't start, so ") && !said.contains("backend"), "{said}");
    assert!(why.starts_with(if cfg!(windows) { "It couldn't be started" } else { "It stopped" }), "{said}");
    assert_eq!(std::fs::read(&installed).expect("read"), original, "the previous backend is back");
    assert!(!home.join("bin/trial.json").exists());
    assert!(open(&view), "the vault's key came back with it");

    // A release with a working backend passes its trial once it serves the app.
    publish(&home, "2099.01.01-0001", &update);
    let (mut client, mut view) = reconnect(addr, |workspace| workspace.latest_release == "2099.01.01-0001").await;
    assert!(view.workspace.update_error.is_empty(), "a new release clears the old failure");
    assert!(matches!(apply_request(&mut client, &mut view, install()).await, Body::Ack(_)));
    // Every device hears it's restarting for the update before it goes.
    view.follow(&mut client, |view| view.workspace.update_restart.is_some()).await;
    let restart = view.workspace.update_restart.clone().expect("restart");
    assert_eq!((restart.from.as_str(), restart.to.as_str()), ("dev", "2099.01.01-0001"));
    assert!(!restart.by.is_empty() && restart.at_ms > 0, "{restart:?}");
    drop((client, view));
    // On trial from the ack on: it passes once the new backend serves an app,
    // which connecting does.
    assert!(home.join("bin/trial.json").exists(), "the update is on trial");
    let deadline = tokio::time::Instant::now() + HANG;
    while home.join("bin/trial.json").exists() {
        assert!(tokio::time::Instant::now() < deadline, "the trial never passed");
        drop(try_connect(addr).await);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Who updated, from what to what, and when it was done.
    let (_client, view) = reconnect(addr, |workspace| workspace.last_update.as_ref().is_some_and(|last| last.done_ms > 0)).await;
    assert!(view.workspace.update_error.is_empty());
    let last = view.workspace.last_update.clone().expect("last update");
    assert_eq!((last.from.as_str(), last.to.as_str(), last.by.as_str()), ("dev", "2099.01.01-0001", restart.by.as_str()));
    assert!(last.started_ms > 0 && last.done_ms >= last.started_ms, "{last:?}");
    assert!(view.workspace.update_restart.is_none(), "the restart is over");
    assert!(open(&view), "the vault stays open across the update");
    assert!(home.join("bin/factoryd.previous").exists(), "the one before is kept to go back to");
    // Byte for byte, so a signed build's signature stays whole.
    assert_eq!(std::fs::read(&installed).expect("read"), update, "the update is in place");
    assert_eq!(std::fs::read(home.join("bin/factoryd.previous")).expect("read"), original);

    // A client turned away (another user's, say) isn't an app that couldn't
    // be served: with no app, the trial passes when its time is up.
    publish(&home, "2099.01.01-0002", &update);
    let (mut client, mut view) = reconnect(addr, |workspace| workspace.latest_release == "2099.01.01-0002").await;
    assert!(matches!(apply_request(&mut client, &mut view, install()).await, Body::Ack(_)));
    drop((client, view));
    let deadline = tokio::time::Instant::now() + HANG;
    while home.join("bin/trial.json").exists() {
        assert!(tokio::time::Instant::now() < deadline, "the trial never ended");
        if let Ok(tcp) = tokio::net::TcpStream::connect(addr).await
            && let Ok((mut socket, _)) = tokio_tungstenite::client_async(format!("ws://{addr}/"), tcp).await
        {
            let hello = v1::Hello {
                protocol_version: factory_protocol::PROTOCOL_VERSION,
                client_version: "stranger".into(),
                token: "0".repeat(64),
                ..Default::default()
            };
            let message = v1::ClientMessage { id: 1, body: Some(client_message::Body::Hello(hello)) };
            use futures_util::SinkExt;
            use prost::Message as _;
            let _ = socket.send(tokio_tungstenite::tungstenite::Message::Binary(message.encode_to_vec().into())).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let (_client, view) = reconnect(addr, |_| true).await;
    assert!(view.workspace.update_error.is_empty(), "{}", view.workspace.update_error);
}

/// A port something else holds isn't the backend failing: the supervisor
/// waits for it and starts the backend again, however long it takes, never
/// going back to the one before, and logs what holds it.
#[tokio::test]
async fn a_held_port_is_waited_for_never_taken_for_a_broken_backend() {
    let home = temp_dir().join("home");
    std::fs::create_dir_all(home.join("bin")).expect("mkdir");
    let original = std::fs::read(factoryd("FACTORYD_UNDER_TEST")).expect("read factoryd");
    let paths = factoryd::home::Home::new(home.clone());
    let (installed, previous) = (paths.backend(), paths.previous_backend());
    let broken: &[u8] = if cfg!(windows) { b"not a program" } else { b"#!/bin/sh\nexit 3\n" };
    std::fs::write(&installed, &original).expect("install");
    std::fs::write(&previous, broken).expect("the one before");
    #[cfg(unix)]
    for program in [&installed, &previous] {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let held = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = held.local_addr().expect("addr");
    serves(addr, paths);
    let _supervisor = supervise(&home, addr.port());
    // Longer than five quick failures in a row take, after which a
    // backend that keeps stopping is replaced by the one before.
    tokio::time::sleep(Duration::from_secs(20)).await;
    drop(held);

    let (_client, view) = reconnect(addr, |_| true).await;
    assert_eq!(view.workspace.version, "dev");
    assert!(view.workspace.update_error.is_empty(), "{}", view.workspace.update_error);
    assert_eq!(std::fs::read(&installed).expect("read"), original, "still the backend installed");
    assert_eq!(std::fs::read(&previous).expect("read"), broken);
    let log = std::fs::read_to_string(home.join("factoryd.log")).expect("the log");
    assert!(log.contains("the backend's port is held"), "{log}");
    assert!(!log.contains("went back to the previous one"), "{log}");
}

/// A backend that says its port is held when it isn't is a failing one:
/// the supervisor checks the port itself, and goes back to the backend
/// before as for any backend that keeps stopping.
#[cfg(unix)]
#[tokio::test]
async fn a_backend_saying_its_port_is_held_when_it_is_free_is_gone_back_from() {
    use std::os::unix::fs::PermissionsExt;

    let home = temp_dir().join("home");
    std::fs::create_dir_all(home.join("bin")).expect("mkdir");
    let good = std::fs::read(factoryd("FACTORYD_UNDER_TEST")).expect("read factoryd");
    let paths = factoryd::home::Home::new(home.clone());
    let (installed, previous) = (paths.backend(), paths.previous_backend());
    std::fs::write(&installed, format!("#!/bin/sh\nexit {}\n", factoryd::update::PORT_IN_USE)).expect("install");
    std::fs::write(&previous, &good).expect("the one before");
    for program in [&installed, &previous] {
        std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let port = std::net::TcpListener::bind("127.0.0.1:0").expect("bind").local_addr().expect("addr").port();
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    serves(addr, paths);
    let _supervisor = supervise(&home, port);

    let (_client, view) = reconnect(addr, |workspace| !workspace.update_error.is_empty()).await;
    let said = &view.workspace.update_error;
    assert!(
        said.starts_with("Claktory on ")
            && said.ends_with(" kept stopping, so it went back to the version before. It said its port was busy, but it wasn't.")
            && !said.contains("backend"),
        "{said}"
    );
    assert_eq!(std::fs::read(&installed).expect("read"), good, "the backend before is back");
}

/// A backend that stops answering (stuck on its own locks, say) is stopped
/// and started again by the supervisor, as it is: a restart, never a step
/// back to the backend before.
#[tokio::test]
async fn a_backend_that_stops_answering_is_started_again_as_it_is() {
    let home = temp_dir().join("home");
    std::fs::create_dir_all(home.join("bin")).expect("mkdir");
    let original = std::fs::read(factoryd("FACTORYD_UNDER_TEST")).expect("read factoryd");
    let paths = factoryd::home::Home::new(home.clone());
    let (installed, previous) = (paths.backend(), paths.previous_backend());
    let broken: &[u8] = if cfg!(windows) { b"not a program" } else { b"#!/bin/sh\nexit 3\n" };
    std::fs::write(&installed, &original).expect("install");
    std::fs::write(&previous, broken).expect("the one before");
    #[cfg(unix)]
    for program in [&installed, &previous] {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    // The first backend holds the workspace for ever once it's up.
    std::fs::write(home.join("stall-once"), "").expect("stall");
    let port = std::net::TcpListener::bind("127.0.0.1:0").expect("bind").local_addr().expect("addr").port();
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    serves(addr, paths);
    // Checked every 0.3 s, each answer awaited 0.3 s.
    let _supervisor = supervise_with(&home, port, &[("FACTORY_SUPERVISOR_CHECKS", "300,300")]);

    let log = || std::fs::read_to_string(home.join("factoryd.log")).unwrap_or_default();
    let deadline = tokio::time::Instant::now() + HANG;
    while !log().contains("the backend stopped answering") {
        assert!(tokio::time::Instant::now() < deadline, "the supervisor never saw it stuck: {}", log());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!home.join("stall-once").exists(), "the first backend stalled: {}", log());
    let (_client, view) = reconnect(addr, |_| true).await;
    assert_eq!(view.workspace.version, "dev");
    assert!(view.workspace.update_error.is_empty(), "{}", view.workspace.update_error);
    assert_eq!(std::fs::read(&installed).expect("read"), original, "still the backend installed");
    let log = log();
    assert!(log.contains("It stopped answering (no Workspace within"), "{log}");
    assert!(!log.contains("went back to the previous one"), "{log}");
}
