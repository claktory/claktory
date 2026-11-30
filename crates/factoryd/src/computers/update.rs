//! A worker updates itself on its home's word: home names its own version
//! (`Welcome::Joined.update_to`), and nothing else. The worker fetches that
//! release itself from the channel it was built with (or its service's own
//! `FACTORY_UPDATE_URL`), checked as home's updater checks one
//! (`crate::channel`): the manifest signed by a pinned release key, the
//! version the one home named and newer than its own, the tarball's size
//! and SHA-256, and on a Mac its code signatures. It never takes an
//! address, a key or a program from home.
//!
//! Then it tries the new worker before using it: it lets its own link go,
//! and runs the new one once (`factoryd worker --trial`), which connects to
//! home and ends. Only once that worked does it point `bin/` at the new
//! release and stop, for its service to start it again on the new one. A
//! release that fails its checks or its trial is kept from being tried
//! again (`REFUSED`), home is told why, and the worker carries on as it
//! was; one its channel doesn't have yet (home updated before it was
//! published) is looked for again, at every connection and every `RETRY`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ed25519_dalek::VerifyingKey;

use crate::channel::{Channel, Checked, Found};
use crate::home::Home;
use crate::update::{VERSION, newer, plain};

/// Where a worker keeps the release it wouldn't update to, and why.
const REFUSED: &str = "update-refused";

/// How long a new worker has to connect to home in its trial.
pub(crate) const TRIAL: Duration = Duration::from_secs(90);

/// Where a worker's releases come from, and the keys their manifest must be
/// signed by.
pub(crate) struct Source {
    pub(crate) url: String,
    pub(crate) keys: Option<Vec<(String, VerifyingKey)>>,
}

impl Source {
    /// The channel this worker came from, at `version`'s own manifest: the
    /// one it was built with, or its service's `FACTORY_UPDATE_URL`, signed
    /// by the pinned release keys as `channel::needs_release_keys` says.
    pub(crate) fn pinned(version: &str) -> Result<Source, String> {
        let Some(url) = crate::channel::url() else {
            return Err("This worker wasn't installed from a release channel, so it can't update itself.".to_owned());
        };
        let url = url.replace("/releases/latest/download/", &format!("/releases/download/{version}/"));
        let keys = crate::channel::needs_release_keys(&url).then(crate::channel::release_keys);
        Ok(Source { url, keys })
    }
}

/// Whether to update to `version`, home's, from `running`: a release newer
/// than it, which this worker didn't refuse already.
pub(crate) fn wanted(dir: &Path, version: &str, running: &str) -> bool {
    plain(version) && running != "dev" && newer(version, running) && refused(dir).is_none_or(|(refused, _)| refused != version)
}

/// The release this worker wouldn't update to, and why.
pub(crate) fn refused(dir: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(dir.join(REFUSED)).ok()?;
    let (version, why) = text.split_once('\n').unwrap_or((text.as_str(), ""));
    Some((version.trim().to_owned(), why.trim().to_owned()))
}

/// Keeps `version` from being tried again, and why.
pub(crate) fn refuse(dir: &Path, version: &str, why: &str) {
    if let Err(error) = crate::remote::write_private(&dir.join(REFUSED), format!("{version}\n{why}\n").as_bytes()) {
        tracing::warn!(%error, "could not keep which release the worker wouldn't update to");
    }
}

/// How often a worker looks again for a release home named that its
/// channel didn't have yet, while it stays connected.
pub(crate) const RETRY: Duration = Duration::from_secs(60 * 60);

/// Why a release wasn't fetched.
#[derive(Debug, PartialEq)]
pub(crate) enum Unfetched {
    /// Not on the channel yet (home updated before it was published), or
    /// out of reach for now: looked for again later, never refused.
    Later(String),
    /// The release, or this worker's folder, is wrong: refused.
    Refused(String),
}

/// Fetches `version` into `<dir>/releases/<version>`, checked: its folder.
pub(crate) async fn fetch(dir: &Path, version: &str, running: &str, source: Source) -> Result<PathBuf, Unfetched> {
    use Unfetched::{Later, Refused};
    if !plain(version) || running == "dev" || !newer(version, running) {
        return Err(Refused(format!("{version} isn't newer than this worker's {running}.")));
    }
    for part in [dir.join("releases"), dir.join("bin")] {
        if std::fs::symlink_metadata(&part).is_ok_and(|metadata| !metadata.is_dir()) {
            return Err(Refused(format!("{} isn't a folder, so the worker won't update there.", part.display())));
        }
    }
    let home = Home::new(dir.to_path_buf());
    let mut channel = Channel::new(home, source.url.clone());
    if let Some(keys) = source.keys {
        channel = channel.signed_by(keys);
    }
    // Only a release found wrong is refused; a channel that can't be read
    // now, or isn't signed yet, may be mid-publish.
    let unusable = |error: crate::channel::ChannelError| {
        let why = format!("Claktory {version} couldn't be fetched: {error}");
        if matches!(error, crate::channel::ChannelError::Rejected { .. }) { Refused(why) } else { Later(why) }
    };
    // Fetched before, by a worker that stopped before using it: fetched
    // and checked again, never taken as it lies.
    let latest = dir.join("releases").join("latest");
    if std::fs::read_to_string(&latest).is_ok_and(|named| named.trim() == version) {
        let _ = std::fs::remove_file(&latest);
    }
    let (manifest, tarball) = match channel.find().await.map_err(unusable)? {
        Found::Newer(manifest, tarball) if manifest.version == version => (manifest, tarball),
        Found::Newer(manifest, _) => return Err(Later(format!("The channel offers {}, not {version}.", manifest.version))),
        Found::UpToDate => return Err(Later(format!("The channel doesn't offer {version}."))),
        Found::Skipped { why, .. } => return Err(Refused(format!("Claktory {version} can't run here: {why}."))),
    };
    match channel.fetch(&manifest, &tarball).await.map_err(unusable)? {
        Checked::Downloaded(got) if got == version => {}
        _ => return Err(Later(format!("Claktory {version} couldn't be fetched."))),
    }
    let release = dir.join("releases").join(version);
    if !release.join("factoryd").is_file() || !release.join("tools").is_dir() {
        return Err(Refused(format!("Claktory {version} has no worker in it.")));
    }
    Ok(release)
}

/// Fetches `version` as `fetch` does, looking again every `every` while
/// it isn't there yet: its folder, or why it's refused.
pub(crate) async fn fetch_when_there(
    dir: &Path,
    version: &str,
    running: &str,
    source: impl Fn() -> Result<Source, String>,
    every: Duration,
) -> Result<PathBuf, String> {
    loop {
        match fetch(dir, version, running, source()?).await {
            Ok(release) => return Ok(release),
            Err(Unfetched::Refused(why)) => return Err(why),
            Err(Unfetched::Later(why)) => tracing::info!(%version, %why, "home's release isn't there yet: looking again later"),
        }
        tokio::time::sleep(every).await;
    }
}

/// Runs the new worker in `release` once (`factoryd worker --trial`): Ok
/// once it connected to home, Err why not.
pub(crate) async fn trial(dir: &Path, release: &Path, within: Duration) -> Result<(), String> {
    let mut child = tokio::process::Command::new(release.join("factoryd"))
        .args(["worker", "--trial"])
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("The new worker didn't start: {error}"))?;
    let stderr = child.stderr.take();
    let said = tokio::spawn(async move {
        let mut text = String::new();
        if let Some(mut stderr) = stderr {
            let _ = tokio::io::AsyncReadExt::read_to_string(&mut tokio::io::AsyncReadExt::take(&mut stderr, 64 * 1024), &mut text).await;
        }
        text
    });
    let ended = tokio::time::timeout(within, child.wait()).await;
    let last = |text: String| {
        text.lines().rev().find(|line| !line.trim().is_empty()).map(|line| line.trim().chars().take(300).collect::<String>())
    };
    match ended {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => {
            let why = last(said.await.unwrap_or_default()).unwrap_or_else(|| status.to_string());
            Err(format!("The new worker didn't connect: {why}"))
        }
        Ok(Err(error)) => Err(format!("The new worker didn't run: {error}")),
        Err(_) => {
            let _ = child.kill().await;
            Err(format!("The new worker didn't connect within {} seconds.", within.as_secs()))
        }
    }
}

/// Points `<dir>/bin` at `version`'s worker and tools, each link swapped in
/// one rename.
#[cfg(unix)]
pub(crate) fn swap(dir: &Path, version: &str) -> std::io::Result<()> {
    let bin = dir.join("bin");
    if !std::fs::symlink_metadata(&bin)?.is_dir() {
        return Err(std::io::Error::other("bin isn't a folder"));
    }
    for name in ["factoryd", "tools"] {
        let next = bin.join(format!(".{name}.next"));
        let _ = std::fs::remove_file(&next);
        std::os::unix::fs::symlink(format!("../releases/{version}/{name}"), &next)?;
        std::fs::rename(&next, bin.join(name))?;
    }
    std::fs::File::open(&bin)?.sync_all()
}

/// The version this worker updates to, if home named one it should.
pub(crate) fn to_take(dir: &Path, update_to: Option<&str>) -> Option<String> {
    update_to.filter(|version| wanted(dir, version, VERSION)).map(str::to_owned)
}

#[cfg(all(test, unix))]
mod tests {
    use std::process::Command;

    use base64::Engine as _;
    use ed25519_dalek::{Signer, SigningKey};
    use sha2::{Digest, Sha256};

    use super::*;

    fn run(command: &mut Command) {
        assert!(command.status().expect("run").success(), "{command:?}");
    }

    fn tar() -> Command {
        Command::new(if cfg!(target_os = "macos") { "/usr/bin/tar" } else { "tar" })
    }

    /// A release with a worker (a script that runs as `program`) and its
    /// tools, as `scripts/publish.sh` packs one, in a channel in `dir`
    /// signed by `key`: the manifest's address.
    fn publish(dir: &Path, version: &str, program: &str, key: &SigningKey, sha256: Option<&str>) -> String {
        use std::os::unix::fs::PermissionsExt;
        let content = dir.join(format!("content-{version}"));
        std::fs::create_dir_all(content.join("tools")).unwrap();
        std::fs::write(content.join("factoryd"), program).unwrap();
        std::fs::set_permissions(content.join("factoryd"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(content.join("tools/rg"), "").unwrap();
        std::fs::write(content.join("backend-version"), format!("{version}\n")).unwrap();
        let mut files = vec!["factoryd", "tools", "backend-version"];
        if cfg!(target_os = "macos") {
            let app = content.join("Factory.app/Contents");
            std::fs::create_dir_all(app.join("MacOS")).unwrap();
            std::fs::write(app.join("MacOS/factory"), "#!/bin/sh\n").unwrap();
            std::fs::write(
                app.join("Info.plist"),
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>CFBundleExecutable</key><string>factory</string><key>CFBundleIdentifier</key><string>dev.factory.test</string></dict></plist>
"#,
            )
            .unwrap();
            run(Command::new("/usr/bin/codesign").args(["--force", "--sign", "-"]).arg(content.join("Factory.app")));
            files.push("Factory.app");
        }
        let tarball = dir.join(format!("factory-{version}.tar.gz"));
        run(tar().env("COPYFILE_DISABLE", "1").arg("-czf").arg(&tarball).arg("-C").arg(&content).args(&files));
        let bytes = std::fs::read(&tarball).unwrap();
        let hash = crate::encoding::hex(&Sha256::digest(&bytes));
        let here =
            serde_json::json!({ "url": format!("file://{}", tarball.display()), "sha256": sha256.unwrap_or(&hash), "size": bytes.len() });
        let mut manifest = here.clone();
        manifest["version"] = version.into();
        manifest["linux"] = serde_json::json!({ std::env::consts::ARCH: here });
        let text = manifest.to_string();
        let path = dir.join("latest.json");
        std::fs::write(&path, &text).unwrap();
        let signature = base64::engine::general_purpose::STANDARD.encode(key.sign(text.as_bytes()).to_bytes());
        std::fs::write(dir.join("latest.json.sig"), format!("test-key:{signature}")).unwrap();
        format!("file://{}", path.display())
    }

    fn source(url: &str, key: &SigningKey) -> Source {
        Source { url: url.to_owned(), keys: Some(vec![("test-key".to_owned(), key.verifying_key())]) }
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("worker-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("channel")).unwrap();
        std::fs::create_dir_all(dir.join("worker/bin")).unwrap();
        dir
    }

    #[tokio::test]
    async fn a_worker_takes_only_a_newer_release_signed_by_a_pinned_key_as_its_manifest_says() {
        let dir = folder("fetch");
        let (channel, worker) = (dir.join("channel"), dir.join("worker"));
        let key = SigningKey::from_bytes(&[7; 32]);
        let url = publish(&channel, "v0.1.40", "#!/bin/sh\nexit 0\n", &key, None);

        // Home names a version only: an older or the same one isn't taken,
        // nor one that isn't a version.
        for (version, running) in [("v0.1.39", "v0.1.39"), ("v0.1.38", "v0.1.39"), ("../../x", "v0.1.39"), ("v0.1.40", "dev")] {
            assert!(!wanted(&worker, version, running), "{version} from {running}");
            assert!(fetch(&worker, version, running, source(&url, &key)).await.is_err(), "{version} from {running}");
        }
        assert!(wanted(&worker, "v0.1.40", "v0.1.39"));

        // Another key's signature, or a manifest changed by one byte: refused.
        let other = SigningKey::from_bytes(&[8; 32]);
        // Nothing of it is used, and it's looked for again: it may be mid-publish.
        let unsigned = fetch(&worker, "v0.1.40", "v0.1.39", source(&url, &other)).await.unwrap_err();
        assert!(matches!(&unsigned, Unfetched::Later(why) if why.contains("signature")), "{unsigned:?}");
        let manifest = channel.join("latest.json");
        let text = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(&manifest, text.replacen("v0.1.40", "v0.1.41", 1)).unwrap();
        let changed = fetch(&worker, "v0.1.41", "v0.1.39", source(&url, &key)).await.unwrap_err();
        assert!(matches!(&changed, Unfetched::Later(why) if why.contains("signature")), "{changed:?}");
        std::fs::write(&manifest, &text).unwrap();

        // The version home named, and no other.
        let other = fetch(&worker, "v0.1.42", "v0.1.39", source(&url, &key)).await.unwrap_err();
        assert_eq!(other, Unfetched::Later("The channel offers v0.1.40, not v0.1.42.".to_owned()));

        // A tarball that isn't the manifest's: refused, nothing kept.
        let wrong = publish(&channel, "v0.1.40", "#!/bin/sh\nexit 0\n", &key, Some(&"0".repeat(64)));
        let refused = fetch(&worker, "v0.1.40", "v0.1.39", source(&wrong, &key)).await.unwrap_err();
        assert!(matches!(&refused, Unfetched::Refused(why) if why.contains("SHA-256")), "{refused:?}");
        assert!(!worker.join("releases/v0.1.40").exists());

        // As it says: kept in its own release folder.
        let url = publish(&channel, "v0.1.40", "#!/bin/sh\nexit 0\n", &key, None);
        let release = fetch(&worker, "v0.1.40", "v0.1.39", source(&url, &key)).await.expect("fetched");
        assert_eq!(release, worker.join("releases/v0.1.40"));
        assert!(release.join("factoryd").is_file() && release.join("tools/rg").is_file());

        // Its releases or bin made a link (by an agent, say): it won't update.
        std::fs::remove_dir_all(worker.join("releases")).unwrap();
        std::os::unix::fs::symlink(&channel, worker.join("releases")).unwrap();
        let refused = fetch(&worker, "v0.1.40", "v0.1.39", source(&url, &key)).await.unwrap_err();
        assert!(matches!(&refused, Unfetched::Refused(why) if why.contains("isn't a folder")), "{refused:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn a_release_home_names_before_its_channel_has_it_is_fetched_once_it_is_there() {
        let dir = folder("later");
        let (channel, worker) = (dir.join("channel"), dir.join("worker"));
        let key = SigningKey::from_bytes(&[7; 32]);
        let url = format!("file://{}", channel.join("latest.json").display());

        // Home is on v0.1.40 before it's published: the worker waits for it,
        // without refusing it.
        let looking = {
            let (worker, url, key) = (worker.clone(), url.clone(), key.clone());
            tokio::spawn(async move {
                fetch_when_there(&worker, "v0.1.40", "v0.1.39", || Ok(source(&url, &key)), Duration::from_millis(50)).await
            })
        };
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!looking.is_finished(), "it gave up on a release that isn't published yet");
        assert_eq!(refused(&worker), None);
        assert!(wanted(&worker, "v0.1.40", "v0.1.39"));

        // Published: it's fetched, with no restart.
        publish(&channel, "v0.1.40", "#!/bin/sh\nexit 0\n", &key, None);
        let release = tokio::time::timeout(Duration::from_secs(30), looking).await.expect("fetched in time").expect("ran");
        assert_eq!(release, Ok(worker.join("releases/v0.1.40")));

        // A release found wrong ends the wait at once, to be refused.
        let wrong = publish(&channel, "v0.1.41", "#!/bin/sh\nexit 0\n", &key, Some(&"0".repeat(64)));
        let refused =
            fetch_when_there(&worker, "v0.1.41", "v0.1.40", || Ok(source(&wrong, &key)), Duration::from_secs(3600)).await.unwrap_err();
        assert!(refused.contains("SHA-256"), "{refused}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn a_new_worker_is_used_only_once_its_trial_connected_and_one_that_fails_is_refused() {
        let dir = folder("trial");
        let worker = dir.join("worker");
        for (version, program) in [
            ("v0.1.40", "#!/bin/sh\nexit 0\n"),
            ("v0.1.41", "#!/bin/sh\necho 'no home' >&2\nexit 1\n"),
            ("v0.1.42", "#!/bin/sh\nsleep 30\n"),
        ] {
            let release = worker.join("releases").join(version);
            std::fs::create_dir_all(release.join("tools")).unwrap();
            std::fs::write(release.join("factoryd"), program).unwrap();
            std::fs::set_permissions(release.join("factoryd"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        }
        swap(&worker, "v0.1.39").unwrap();
        let link = |name: &str| std::fs::read_link(worker.join("bin").join(name)).unwrap().display().to_string();

        assert_eq!(trial(&worker, &worker.join("releases/v0.1.40"), TRIAL).await, Ok(()));
        swap(&worker, "v0.1.40").unwrap();
        assert_eq!((link("factoryd"), link("tools")), ("../releases/v0.1.40/factoryd".to_owned(), "../releases/v0.1.40/tools".to_owned()));

        let failed = trial(&worker, &worker.join("releases/v0.1.41"), TRIAL).await.unwrap_err();
        assert_eq!(failed, "The new worker didn't connect: no home");
        let hung = trial(&worker, &worker.join("releases/v0.1.42"), Duration::from_secs(2)).await.unwrap_err();
        assert_eq!(hung, "The new worker didn't connect within 2 seconds.");
        assert_eq!(link("factoryd"), "../releases/v0.1.40/factoryd", "a failed trial changes nothing");

        refuse(&worker, "v0.1.41", &failed);
        assert!(!wanted(&worker, "v0.1.41", "v0.1.40"), "not tried again");
        assert!(wanted(&worker, "v0.1.43", "v0.1.40"), "a later one is");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
