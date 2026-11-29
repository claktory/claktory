//! The browser users' Chrome: Google's own, downloaded by the daemon from
//! dl.google.com, checked as root (signed by Google's team, notarized, its
//! bundle id, never older than the one installed), and installed root's in
//! `MAC_CHROME`'s app, where no browser user can change it. Kept current:
//! a newer stable is installed within 48 hours of each check, and a Chrome
//! more than 7 days behind the current stable isn't run.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Google Chrome's stable package for every Mac.
const DOWNLOAD: &str = "https://dl.google.com/chrome/mac/universal/stable/GGRO/googlechrome.dmg";
/// Google's record of Chrome's stable releases for the Mac.
const RELEASES: &str = "https://versionhistory.googleapis.com/v1/chrome/platforms/mac/channels/stable/versions/all/releases?order_by=starttime%20desc&page_size=30";
/// What Google's Chrome is signed as.
const GOOGLE: &str = "anchor apple generic and certificate leaf[subject.OU] = \"EQHXZ8M8AV\" and identifier \"com.google.Chrome\"";
/// The most a download may be.
const MOST: u64 = 1024 * 1024 * 1024;
/// How far behind the current stable Chrome may be before it isn't run.
pub(crate) const BEHIND_MOST: Duration = Duration::from_secs(7 * 24 * 3600);

/// The installed app: `MAC_CHROME`'s, three folders up.
pub(crate) fn app() -> PathBuf {
    let binary = Path::new(super::super::chrome::MAC_CHROME);
    binary.ancestors().nth(3).map(Path::to_path_buf).unwrap_or_default()
}

/// A Chrome version's numbers ("158.0.8127.89"); None for anything else.
pub(crate) fn version(text: &str) -> Option<[u32; 4]> {
    let parts: Vec<u32> = text.trim().split('.').map(|part| part.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// The version of the app at `app`, from its Info.plist.
pub(crate) fn version_of(app: &Path) -> Option<[u32; 4]> {
    let said = Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
        .arg(app.join("Contents/Info.plist"))
        .env_clear()
        .stderr(Stdio::null())
        .output()
        .ok()?;
    version(&String::from_utf8_lossy(&said.stdout))
}

/// A stable release: its version and when it started being served, in
/// seconds since 1970.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Release {
    pub version: [u32; 4],
    pub since: i64,
}

/// Google's releases, from its answer.
pub(crate) fn parse_releases(answer: &serde_json::Value) -> Vec<Release> {
    answer["releases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|release| {
            let version = version(release["version"].as_str()?)?;
            let since = release["serving"]["startTime"].as_str()?.parse::<jiff::Timestamp>().ok()?.as_second();
            Some(Release { version, since })
        })
        .collect()
}

/// Where `installed` stands against `releases` at `now`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Standing {
    Current,
    /// A newer one is out: installed at the next chance.
    Behind,
    /// The first newer one came out more than BEHIND_MOST ago: not run.
    TooOld,
}

pub(crate) fn standing(installed: [u32; 4], releases: &[Release], now: i64) -> Standing {
    let first_newer = releases.iter().filter(|release| release.version > installed).map(|release| release.since).min();
    match first_newer {
        None => Standing::Current,
        Some(since) if now - since > BEHIND_MOST.as_secs() as i64 => Standing::TooOld,
        Some(_) => Standing::Behind,
    }
}

/// Google's releases now.
pub(crate) async fn releases(client: &reqwest::Client) -> Result<Vec<Release>, String> {
    let answer = client.get(RELEASES).send().await.and_then(reqwest::Response::error_for_status).map_err(|error| format!("couldn't ask Google for Chrome's releases: {error}"))?;
    let answer: serde_json::Value = answer.json().await.map_err(|error| format!("Google's releases don't read: {error}"))?;
    Ok(parse_releases(&answer))
}

/// What went wrong installing, for the person's sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failed {
    Download(String),
    Signature(String),
    Disk(String),
    Other(String),
}

/// Downloads Chrome into `work` (root's, 0700), telling `progress` the
/// bytes so far and in all, checks it, and installs it over the one there
/// unless that's as new. The version installed.
pub(crate) async fn install(client: &reqwest::Client, work: &Path, progress: impl Fn(u64, u64)) -> Result<[u32; 4], Failed> {
    use futures_util::StreamExt;
    use std::io::Write;
    let free = free_bytes(work).unwrap_or(u64::MAX);
    if free < MOST {
        return Err(Failed::Disk(format!("{free} bytes free")));
    }
    let dmg = work.join("googlechrome.dmg");
    let answer = client.get(DOWNLOAD).send().await.and_then(reqwest::Response::error_for_status).map_err(|error| Failed::Download(error.to_string()))?;
    let total = answer.content_length().unwrap_or(0);
    if total > MOST {
        return Err(Failed::Download(format!("{total} bytes is more than Chrome takes")));
    }
    let mut file = std::fs::File::create(&dmg).map_err(|error| Failed::Other(error.to_string()))?;
    let mut done = 0u64;
    let mut body = answer.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|error| Failed::Download(error.to_string()))?;
        done += chunk.len() as u64;
        if done > MOST {
            return Err(Failed::Download("the download went on past what Chrome takes".to_owned()));
        }
        file.write_all(&chunk).map_err(|error| Failed::Disk(error.to_string()))?;
        progress(done, total);
    }
    drop(file);
    let mount = work.join("mount");
    let _ = std::fs::create_dir(&mount);
    run("/usr/bin/hdiutil", &["attach", "-nobrowse", "-readonly", "-noautoopen", "-noverify", "-mountpoint"], Some(&mount), Some(&dmg)).map_err(Failed::Other)?;
    let installed = place(&mount.join("Google Chrome.app"), work);
    let _ = run("/usr/bin/hdiutil", &["detach", "-force"], Some(&mount), None);
    let _ = std::fs::remove_file(&dmg);
    installed
}

/// Checks the app at `found` and puts a copy of it in place, root's.
fn place(found: &Path, work: &Path) -> Result<[u32; 4], Failed> {
    claktory_browser_host::peer::satisfies(found, GOOGLE).map_err(Failed::Signature)?;
    let assessed = Command::new("/usr/sbin/spctl").args(["--assess", "--type", "execute"]).arg(found).env_clear().stdout(Stdio::null()).stderr(Stdio::null()).status();
    if !assessed.is_ok_and(|status| status.success()) {
        return Err(Failed::Signature("Gatekeeper didn't accept it as notarized".to_owned()));
    }
    let new = version_of(found).ok_or_else(|| Failed::Other("its version doesn't read".to_owned()))?;
    let target = app();
    if let Some(old) = version_of(&target)
        && old >= new
    {
        return Ok(old);
    }
    let staged = work.join("Google Chrome.app");
    let _ = std::fs::remove_dir_all(&staged);
    run("/usr/bin/ditto", &[], Some(found), Some(&staged)).map_err(Failed::Other)?;
    run("/usr/sbin/chown", &["-R", "root:wheel"], Some(&staged), None).map_err(Failed::Other)?;
    // What was copied is what was checked.
    claktory_browser_host::peer::satisfies(&staged, GOOGLE).map_err(Failed::Signature)?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|error| Failed::Other(error.to_string()))?;
    }
    let old = target.with_extension("old");
    let _ = std::fs::remove_dir_all(&old);
    if target.exists() {
        std::fs::rename(&target, &old).map_err(|error| Failed::Other(error.to_string()))?;
    }
    std::fs::rename(&staged, &target).map_err(|error| Failed::Other(error.to_string()))?;
    let _ = std::fs::remove_dir_all(&old);
    Ok(new)
}

fn run(program: &str, arguments: &[&str], first: Option<&Path>, second: Option<&Path>) -> Result<(), String> {
    let mut command = Command::new(program);
    command.args(arguments).env_clear().stdout(Stdio::null()).stderr(Stdio::piped());
    command.args(first).args(second);
    let said = command.output().map_err(|error| format!("couldn't run {program}: {error}"))?;
    if !said.status.success() {
        return Err(format!("{program}: {}", String::from_utf8_lossy(&said.stderr).trim()));
    }
    Ok(())
}

/// Free space on `folder`'s disk.
fn free_bytes(folder: &Path) -> Option<u64> {
    let path = std::ffi::CString::new(folder.as_os_str().as_encoded_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: statvfs into our own struct, with a C string that outlives it.
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    Some(stat.f_bavail as u64 * stat.f_frsize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chrome_behind_is_updated_and_one_a_week_behind_isnt_run() {
        let day = 24 * 3600;
        let now = 1_000 * day;
        let releases = vec![
            Release { version: version("158.0.8127.120").unwrap(), since: now - 2 * day },
            Release { version: version("158.0.8127.89").unwrap(), since: now - 9 * day },
            Release { version: version("158.0.8127.60").unwrap(), since: now - 20 * day },
        ];
        assert_eq!(standing(version("158.0.8127.120").unwrap(), &releases, now), Standing::Current);
        assert_eq!(standing(version("158.0.8127.89").unwrap(), &releases, now), Standing::Behind);
        // Its first newer release has been out nine days.
        assert_eq!(standing(version("158.0.8127.60").unwrap(), &releases, now), Standing::TooOld);
        // Versions compare as numbers, not text.
        assert!(version("158.0.8127.120").unwrap() > version("158.0.8127.89").unwrap());
        assert_eq!(version("158.0.8127"), None);
        assert_eq!(version("158.0.x.1"), None);
    }

    #[test]
    fn googles_releases_are_read_with_when_each_began() {
        let answer = serde_json::json!({"releases": [
            {"name": "x", "version": "143.0.7499.40", "serving": {"startTime": "2026-11-20T18:00:00Z"}},
            {"version": "not.a.version", "serving": {"startTime": "2026-11-20T18:00:00Z"}},
            {"version": "143.0.7499.10"},
        ]});
        assert_eq!(parse_releases(&answer), vec![Release { version: [143, 0, 7499, 40], since: 1_795_197_600 }]);
    }

    /// The installed app is the one whose binary the runner starts.
    #[test]
    fn the_app_is_the_runners_chromes() {
        assert!(app().join("Contents/MacOS/Google Chrome") == Path::new(super::super::super::chrome::MAC_CHROME));
    }
}
