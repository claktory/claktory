//! `factoryd sandboxed` on Linux: a command in a namespace of its own,
//! under Landlock, on a Claktory home and a person's home of the test's.
//! Where this computer can't contain commands (no Landlock 3, or no
//! namespace), it says so and checks nothing.

#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};

use factory_agent::sandbox::Contained;

const FACTORYD: &str = env!("CARGO_BIN_EXE_factoryd");

/// Outside the temporary folder: a home in it would make it a folder above
/// what's denied, where no new entry can be made.
fn temp() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "claktory-landlock-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("time").as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::canonicalize(&dir).expect("real")
}

fn contained(dir: &Path, write_config: bool) -> Contained {
    let profile = serde_json::json!({
        "home": dir.join("user/.factory"),
        "user": dir.join("user"),
        "app_socket": dir.join("user/.factory/app.sock"),
        "write_config": write_config,
        "folders": [dir.join("user/site")],
        "agent_folder": dir.join("user/.factory/agents/ana"),
    });
    Contained { exe: FACTORYD.into(), profile: serde_json::to_vec(&profile).expect("json") }
}

/// Whether this computer contains commands at all: Landlock 3 or later
/// and a namespace (`factoryd sandboxed --probe`).
fn contains_here() -> bool {
    // SAFETY: LANDLOCK_CREATE_RULESET_VERSION with no attributes only asks.
    let abi = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<u8>(), 0usize, 1u32) };
    let probed = std::process::Command::new(FACTORYD).args(["sandboxed", "--probe"]).status().is_ok_and(|status| status.success());
    if abi < 3 || !probed {
        eprintln!("this computer can't contain commands (Landlock {abi}, namespace {probed}): nothing checked");
        return false;
    }
    true
}

fn runs(dir: &Path, write_config: bool, script: &str) -> bool {
    let output = factory_agent::sandbox::output("/bin/sh", Some(&contained(dir, write_config)), |command| {
        command.args(["-c", script]);
    })
    .expect("sandboxed");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(!said.contains(factory_agent::sandbox::REFUSED), "the command didn't run: {said}");
    output.status.success()
}

#[test]
fn a_contained_command_keeps_off_the_keys_and_what_claktory_keeps() {
    if !contains_here() {
        return;
    }
    let dir = temp();
    let (user, home) = (dir.join("user"), dir.join("user/.factory"));
    for folder in
        [home.join("remote"), home.join("vault"), home.join("bin"), home.join("agents/ana"), user.join("site"), user.join(".config/git")]
    {
        std::fs::create_dir_all(folder).expect("folders");
    }
    for (file, text) in [
        (home.join("remote/iroh.key"), "key"),
        (home.join("auth.json"), "{}"),
        (home.join("config.json"), "{}"),
        (home.join("factory.db"), "db"),
        (home.join("bin/factoryd"), "program"),
        (user.join(".bashrc"), "# rc"),
    ] {
        std::fs::write(file, text).expect("files");
    }
    let (h, u) = (home.display(), user.display());
    let run = |script: String| runs(&dir, false, &script);

    assert!(!run(format!("cat '{h}/remote/iroh.key'")), "read a key");
    assert!(!run(format!("cat '{h}/auth.json'")), "read the sign-ins");
    assert!(!run(format!("ln '{h}/remote/iroh.key' '{u}/site/k'")), "linked a key out");
    assert!(run(format!("cat '{h}/config.json' && ls '{u}' '{h}' >/dev/null")), "couldn't read config.json, or list the homes");
    assert!(!run(format!("printf x >> '{h}/config.json'")), "wrote config.json");
    assert!(!run(format!("truncate -s0 '{h}/factory.db'")), "emptied factory.db");
    assert!(!run(format!("truncate -s0 '{h}/config.json'")), "emptied config.json");
    assert!(!run(format!(": > '{h}/config.json.0a1b.tmp'")), "planted beside config.json");
    assert!(!run(format!("printf x > '{h}/bin/factoryd'")), "replaced factoryd");
    assert!(!run(format!("mv '{h}' '{u}/moved'")), "moved the home");
    assert!(!run(format!("printf x >> '{u}/.bashrc'")), "wrote .bashrc");
    assert!(!run(format!(": > '{u}/.profile'")), "made .profile");
    assert!(!run(format!("mkdir -p '{u}/.config/systemd/user'")), "made a systemd unit's folder");
    assert!(!run(format!("printf x > '{u}/.config/git/config'")), "wrote git's config");
    assert_eq!(std::fs::read_to_string(home.join("factory.db")).expect("db"), "db");
    assert_eq!(std::fs::read_to_string(home.join("config.json")).expect("config"), "{}");

    assert!(
        run(format!("printf x > '{u}/site/written' && mkdir -p '{h}/agents/ana/notes' && printf x > '{h}/agents/ana/notes/x'")),
        "couldn't write its own"
    );
    assert!(run(format!("mkdir -p '{u}/.cargo/bin' && mkdir -p '{u}/.cache/tool'")), "couldn't use the tool folders made for it");
    assert!(run("t=$(mktemp) && printf x > \"$t\" && rm \"$t\"".to_owned()), "couldn't use the temporary folder");
    assert!(!run(format!("mkdir '{u}/.newtool'")), "made a new entry directly in the home");

    assert!(runs(&dir, true, &format!("printf ' ' >> '{h}/config.json'")), "an admin couldn't write config.json");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_contained_command_cant_reach_the_users_systemd_or_a_container_engine() {
    if !contains_here() {
        return;
    }
    let dir = temp();
    std::fs::create_dir_all(dir.join("user/.factory")).expect("home");
    // SAFETY: getuid only reads this process's id.
    let uid = unsafe { libc::getuid() };
    let runtime = format!("/run/user/{uid}");
    let script = format!(
        "[ ! -e '{runtime}/bus' ] && [ ! -e '{runtime}/systemd/private' ] && [ ! -S /run/docker.sock ] && [ ! -S /var/run/docker.sock ]"
    );
    assert!(runs(&dir, false, &script), "a socket that runs commands outside is still there");
    assert!(!runs(&dir, false, "systemd-run --user --wait true 2>/dev/null"), "systemd-run --user ran");
    let _ = std::fs::remove_dir_all(&dir);
}
