//! `factoryd sandboxed` itself: what goes on into the program it
//! becomes.

#![cfg(target_os = "macos")]

use std::os::fd::AsRawFd;
use std::path::PathBuf;

use factory_agent::sandbox::Contained;

fn temp() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("claktory-sandboxed-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("time").as_nanos()));
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::canonicalize(&dir).expect("real")
}

fn contained(dir: &std::path::Path) -> Contained {
    let profile = serde_json::json!({
        "home": dir.join("home"),
        "user": dir.join("user"),
        "app_socket": dir.join("home/app.sock"),
        "write_config": false,
        "folders": [dir.join("site")],
    });
    Contained { exe: env!("CARGO_BIN_EXE_factoryd").into(), profile: serde_json::to_vec(&profile).expect("json") }
}

/// A descriptor factoryd had open without close-on-exec as the command
/// started doesn't reach the program.
#[test]
fn only_the_standard_three_descriptors_reach_the_program() {
    let dir = temp();
    let file = std::fs::File::create(dir.join("open")).expect("file");
    // A copy without close-on-exec, at 5 or above.
    // SAFETY: plain fcntl on a descriptor this test owns; closed below.
    let stray = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD, 5) };
    assert!(stray >= 5, "dup");
    let probe = format!("[ -e /dev/fd/{stray} ] && echo OPEN || echo CLOSED");
    let uncontained = factory_agent::sandbox::output("/bin/sh", None, |command| {
        command.args(["-c", &probe]);
    })
    .expect("sh");
    assert_eq!(String::from_utf8_lossy(&uncontained.stdout).trim(), "OPEN", "the test's own descriptor isn't inherited");
    let output = factory_agent::sandbox::output("/bin/sh", Some(&contained(&dir)), |command| {
        command.args(["-c", &probe]);
    })
    .expect("sandboxed");
    // SAFETY: closing the copy made above, once.
    unsafe { libc::close(stray) };
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "CLOSED");
    let _ = std::fs::remove_dir_all(&dir);
}
