//! Agents' commands on a Mac kept from what runs Claktory's browser: once
//! the browser is set up on this Mac,
//! every agent command (the shell's, background tasks', monitors') runs
//! under a Seatbelt profile that allows everything but Apple's container
//! tool (its services, `com.apple.container.*`) and its folder, where the
//! browser's VM and the volume that keeps its sessions are; the file tools
//! are denied that folder too (`denied`). factoryd itself, which runs the
//! VM, isn't under it.
//!
//! Defence in depth, not a wall: an agent's command can still have
//! something run outside it (launchd, another app, a shell rc file), which
//! only D's containment closes. Nothing claims otherwise.
//!
//! macOS refuses a program its own sandbox inside one, so while commands
//! run under the profile, Claktory's xcodebuild, xcrun and swift come first
//! on their PATH (`xcode_shim_path`): the same programs with Swift
//! packages' own sandbox off. The command stays under the profile.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::home::Home;

/// The program that applies a Seatbelt profile to what it runs.
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// Apple's container tool's folder for this person: its VMs, images and
/// volumes (the browser's among them), and its sockets.
pub(crate) fn data_root() -> Option<PathBuf> {
    let root = super::account_home()?.join("Library/Application Support/com.apple.container");
    Some(std::fs::canonicalize(&root).unwrap_or(root))
}

/// Whether Claktory's browser is set up on this Mac, for any Claktory of
/// this person's: a volume of its is there (`claktory-browser…`).
fn set_up(root: &Path) -> bool {
    std::fs::read_dir(root.join("volumes"))
        .map(|entries| entries.flatten().any(|entry| entry.file_name().to_string_lossy().starts_with("claktory-browser")))
        .unwrap_or(false)
}

/// The profile: everything allowed but the container tool's services and
/// `root`.
///
/// macOS runs no set-uid program inside a sandbox, so `ps` and `top` would
/// fail under it: those two exact paths start outside it. Neither starts
/// another program or writes anything, and what they show a command under
/// the profile already reads through sysctl. Nothing else does: `crontab`
/// would leave a job that runs outside it, and `login` a shell. Only here,
/// never in the rules a contained command's profile carries.
pub(crate) fn profile(root: &Path) -> String {
    format!(
        "(version 1)
(allow default)
{}; Set-uid, so never run inside a sandbox: these two alone start outside it.
(allow process-exec (literal \"/bin/ps\") (with no-sandbox))
(allow process-exec (literal \"/usr/bin/top\") (with no-sandbox))
",
        rules(root)
    )
}

/// The rules that keep a command from the container tool's services and
/// `root`, for this profile and for the one agents' contained commands run
/// under. The path is quoted, so a folder named `") (allow default` can't
/// break out.
pub(crate) fn rules(root: &Path) -> String {
    let root = root.to_string_lossy();
    format!(
        "; Claktory's browser: Apple's container tool and its folder are Claktory's alone.
(deny mach-lookup (global-name-prefix \"com.apple.container.\"))
(deny file-read* file-write* (subpath {quoted}))
(deny network-outbound (remote unix-socket (path-regex {regex})))
",
        quoted = string(&root),
        regex = string(&format!("^{}/", literal_regex(&root))),
    )
}

/// The container tool's folder, canonical, once Claktory's browser is set
/// up on this Mac: what agents' commands are kept from.
pub(crate) fn set_up_root() -> Option<PathBuf> {
    let root = data_root().filter(|root| cfg!(target_os = "macos") && set_up(root))?;
    Some(std::fs::canonicalize(&root).unwrap_or(root))
}

/// `text` in quotes, with `\` and `"` escaped.
fn string(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for c in text.chars() {
        if matches!(c, '\\' | '"') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    quoted
}

/// `text` escaped for a regular expression, so every character matches
/// only itself.
fn literal_regex(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\^$.|?*+()[]{}".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// Claktory's wrappers for programs that start a sandbox of their own, by
/// name: the build scripts' (scripts/xcode-shim), so agents get what
/// Claktory's own developers do.
const XCODE_SHIM: [(&str, &str); 3] = [
    ("xcodebuild", include_str!("../../../../scripts/xcode-shim/xcodebuild")),
    ("xcrun", include_str!("../../../../scripts/xcode-shim/xcrun")),
    ("swift", include_str!("../../../../scripts/xcode-shim/swift")),
];

/// Puts the wrappers in `<home>/bin/xcode-shim`, as this Claktory has them;
/// the folder, or None if it couldn't (agents' commands then run without
/// them, and a refusal still explains itself).
pub(crate) fn xcode_shim_path(home: &Home) -> Option<PathBuf> {
    let dir = home.root().join("bin").join("xcode-shim");
    let made = (|| -> std::io::Result<()> {
        std::fs::create_dir_all(&dir)?;
        for (name, script) in XCODE_SHIM {
            let file = dir.join(name);
            if std::fs::read_to_string(&file).ok().as_deref() != Some(script) {
                let partial = dir.join(format!(".{name}.new"));
                std::fs::write(&partial, script)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o755))?;
                }
                std::fs::rename(&partial, &file)?;
            }
        }
        Ok(())
    })();
    match made {
        Ok(()) => Some(dir),
        Err(error) => {
            tracing::warn!(%error, "could not put Claktory's Xcode wrappers in place for agents' commands");
            None
        }
    }
}

/// What a wrapped command starts with after the profile: a shell that puts
/// `shim` first on the PATH the command was given, then runs it.
fn with_shim(shim: &Path) -> [OsString; 4] {
    ["/bin/sh".into(), "-c".into(), "PATH=\"$0:$PATH\"; export PATH; exec \"$@\"".into(), shim.as_os_str().to_owned()]
}

/// What an agent command starting now runs under: the profile, once the
/// browser is set up on this Mac, with `shim` first on its PATH; nothing
/// before, or without sandbox-exec (said once).
fn prefix(root: &Path, shim: Option<&Path>) -> Option<Vec<OsString>> {
    if !set_up(root) {
        return None;
    }
    if !Path::new(SANDBOX_EXEC).is_file() {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!("this Mac has no sandbox-exec, so agents' commands aren't kept from Claktory's browser's VM"));
        return None;
    }
    // Seatbelt matches real paths: canonical now that the folder is there,
    // even when it wasn't yet at start.
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut prefix = vec![SANDBOX_EXEC.into(), "-p".into(), profile(&root).into()];
    prefix.extend(shim.into_iter().flat_map(with_shim));
    Some(prefix)
}

/// From now on, agents' commands run under `prefix` (at start, where the
/// browser is on, on a Mac).
pub(crate) fn install(home: &Home) {
    let Some(root) = data_root() else { return };
    let shim = xcode_shim_path(home);
    factory_agent::tools::confine::set(Some(std::sync::Arc::new(move || prefix(&root, shim.as_deref()))));
}

/// The folders agents' file tools are denied: the container tool's, on a
/// Mac where the browser is on (set up or not: no agent's work reads it).
/// The refusal points an agent with the browser's tools (`browser_tools`)
/// to them.
pub(crate) fn denied(browser_tools: bool) -> Vec<factory_agent::tools::Denied> {
    if !(cfg!(target_os = "macos") && super::enabled()) {
        return Vec::new();
    }
    let why = if browser_tools {
        "holds Claktory's browser and its sign-ins, which no agent's tools can read or change. Use the browser tools instead."
    } else {
        "holds Claktory's browser and its sign-ins, which no agent's tools can read or change."
    };
    data_root().into_iter().map(|dir| factory_agent::tools::Denied { dir, why: Some(why.to_owned()) }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_profile_denies_only_the_container_tool_and_its_folder_and_quotes_it() {
        let profile = profile(Path::new("/Users/a b/Library/Application Support/com.apple.container\") (allow default"));
        assert!(profile.contains("(allow default)\n"), "{profile}");
        assert!(profile.contains("(deny mach-lookup (global-name-prefix \"com.apple.container.\"))"), "{profile}");
        assert!(
            profile.contains("(subpath \"/Users/a b/Library/Application Support/com.apple.container\\\") (allow default\")"),
            "{profile}"
        );
        assert!(profile.contains("(path-regex \"^/Users/a b/Library/Application Support/com\\\\.apple\\\\.container"), "{profile}");
        assert!(profile.contains("\n(allow process-exec (literal \"/bin/ps\") (with no-sandbox))\n"), "{profile}");
        assert!(profile.contains("\n(allow process-exec (literal \"/usr/bin/top\") (with no-sandbox))\n"), "{profile}");
        assert_eq!(profile.matches("no-sandbox").count(), 2, "{profile}");
        let rules = rules(Path::new("/Users/a/Library/Application Support/com.apple.container"));
        assert!(!rules.contains("no-sandbox"), "a contained command's profile carries these: {rules}");
    }

    #[test]
    fn it_applies_once_a_browser_volume_is_there() {
        let root = std::env::temp_dir().join(format!("claktory-confine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("volumes/someone-else")).unwrap();
        assert!(prefix(&root, None).is_none(), "no browser here yet");
        std::fs::create_dir_all(root.join("volumes/claktory-browser-0011223344556677")).unwrap();
        if Path::new(SANDBOX_EXEC).is_file() {
            let prefix = prefix(&root, None).expect("under the profile");
            assert_eq!(&prefix[..2], [OsString::from(SANDBOX_EXEC), OsString::from("-p")]);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A wrapped command finds Claktory's xcodebuild, xcrun and swift first
    /// on the PATH it was given, the rest after them; the wrappers are
    /// written again when they differ from this Claktory's.
    #[cfg(unix)]
    #[test]
    fn a_wrapped_command_finds_the_xcode_wrappers_first() {
        let dir = std::env::temp_dir().join(format!("claktory-xcode-shim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = Home::new(dir.clone());
        let shim = xcode_shim_path(&home).expect("written");
        std::fs::write(shim.join("swift"), "stale").unwrap();
        assert_eq!(xcode_shim_path(&home).as_deref(), Some(shim.as_path()));
        assert!(std::fs::read_to_string(shim.join("swift")).unwrap().contains("--disable-sandbox"), "rewritten");
        let [sh, flag, script, zero] = with_shim(&shim);
        let found = std::process::Command::new(sh)
            .args([flag, script, zero])
            .args(["/bin/bash", "-c", "command -v xcodebuild xcrun swift; command -v ls; echo \"$PATH\""])
            .env("PATH", "/usr/bin:/bin")
            .output()
            .expect("ran");
        let said = String::from_utf8_lossy(&found.stdout);
        let lines: Vec<&str> = said.lines().collect();
        let shim = shim.display();
        assert_eq!(&lines[..3], [format!("{shim}/xcodebuild"), format!("{shim}/xcrun"), format!("{shim}/swift")], "{said}");
        assert!(lines[3] == "/bin/ls" || lines[3] == "/usr/bin/ls", "{said}");
        assert_eq!(lines[4], format!("{shim}:/usr/bin:/bin"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The profile does what it says on this Mac: the folder and the
    /// container tool's services are out of reach, everything else works.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_command_under_it_reads_nothing_of_the_folder_and_runs_otherwise() {
        let root = std::env::temp_dir().join(format!("claktory-confine-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("volumes/claktory-browser-test")).unwrap();
        std::fs::write(root.join("volumes/claktory-browser-test/volume.img"), "cookies").unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        let run = |script: &str| {
            std::process::Command::new(SANDBOX_EXEC).args(["-p", &profile(&root), "/bin/bash", "-c", script]).output().expect("ran")
        };
        let read = run(&format!("cat '{}/volumes/claktory-browser-test/volume.img'", root.display()));
        assert!(!read.status.success() && !String::from_utf8_lossy(&read.stdout).contains("cookies"), "{read:?}");
        let listed = run(&format!("ls '{}'", root.display()));
        assert!(!listed.status.success(), "{listed:?}");
        let fine = run("echo fine > /dev/null && /usr/bin/true");
        assert!(fine.status.success(), "{fine:?}");
        // ps and top, set-uid, run; nothing else leaves the profile.
        let ps = run("/bin/ps aux");
        assert!(ps.status.success() && String::from_utf8_lossy(&ps.stdout).contains("PID"), "{ps:?}");
        let top = run("/usr/bin/top -l 1 -n 5");
        assert!(top.status.success() && String::from_utf8_lossy(&top.stdout).contains("PID"), "{top:?}");
        let crontab = run("/usr/bin/crontab -l");
        assert_eq!(crontab.status.code(), Some(126), "{crontab:?}");
        // A program named ps elsewhere stays under it.
        let elsewhere = run(&format!(
            "dir=$(mktemp -d) && cp /bin/cat \"$dir/ps\" && \"$dir/ps\" '{}/volumes/claktory-browser-test/volume.img'",
            root.display()
        ));
        assert!(!String::from_utf8_lossy(&elsewhere.stdout).contains("cookies"), "{elsewhere:?}");
        // The container tool's socket and its services stay out of reach.
        let socket = root.join("apiserver.sock");
        let _listening = std::os::unix::net::UnixListener::bind(&socket).expect("a socket");
        let reached = run(&format!("printf x | /usr/bin/nc -U -w 1 '{}' && echo REACHED", socket.display()));
        assert!(!String::from_utf8_lossy(&reached.stdout).contains("REACHED"), "{reached:?}");
        if let Some(container) = ["/opt/homebrew/bin/container", "/usr/local/bin/container"].into_iter().find(|path| Path::new(path).is_file()) {
            let listed = run(&format!("{container} list"));
            assert!(!listed.status.success(), "{listed:?}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
