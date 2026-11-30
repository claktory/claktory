//! Installing an app from a GitHub release: the person pastes a link in
//! Marketplace → Apps (InstallLocalApp.link), or Rivet gives one to
//! apps_inspect or apps_install.
//!
//! - Only `https://github.com/<owner>/<repo>`, optionally
//!   `/releases/latest` or `/releases/tag/<tag>`, optionally ending
//!   `#key=<the publisher's key>`. Nothing else: no other host, no http,
//!   no asset's own address.
//! - Claktory reads the repository (its numeric id, name now, public) and
//!   the release from GitHub's API, takes its one `.clapp` (16 MB at most),
//!   downloads it from github.com or *.githubusercontent.com only, over
//!   https, without credentials, cookies or Claktory's own headers, and
//!   checks it is what GitHub says it is (its digest: transport, not trust).
//!   Then it's read as any bundle, and its version must be the tag's.
//! - It's kept for an hour (`stage`), by its SHA-256, with what GitHub said;
//!   an approval installs that kept file and never downloads again.
//! - What GitHub says (the repository's name, the tag) and what the
//!   manifest says (its publisher) are other people's words: Claktory shows
//!   them as theirs, and fences them for agents.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use factory_protocol::v1;

use super::bundle;
use crate::factory::Factory;

/// How long a downloaded app waits for its approval.
const STAGED_FOR_MS: i64 = 60 * 60 * 1000;
/// How long GitHub may take to answer, and to send an app.
const ASK_WITHIN: Duration = Duration::from_secs(20);
const DOWNLOAD_WITHIN: Duration = Duration::from_secs(120);
/// The most redirects a download may take.
const MOST_REDIRECTS: usize = 5;

/// A link as Claktory reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Link {
    pub owner: String,
    pub repo: String,
    /// The release's tag, when the link names one; the latest otherwise.
    pub tag: Option<String>,
    /// The publisher's key the link names (base64, 32 bytes), if any.
    pub key: Option<String>,
}

impl Link {
    /// The link without its tag: where newer releases are looked for.
    pub(crate) fn repository(&self) -> String {
        let key = self.key.as_ref().map(|key| format!("#key={key}")).unwrap_or_default();
        format!("https://github.com/{}/{}{key}", self.owner, self.repo)
    }

    /// The link to this release.
    pub(crate) fn at(&self, tag: &str) -> String {
        let key = self.key.as_ref().map(|key| format!("#key={key}")).unwrap_or_default();
        format!("https://github.com/{}/{}/releases/tag/{tag}{key}", self.owner, self.repo)
    }
}

const ONLY: &str = "Paste a link to a GitHub repository or one of its releases, such as https://github.com/owner/app or https://github.com/owner/app/releases/tag/v1.0.0. Nothing else is accepted.";

/// Reads `text` as a link to a GitHub repository or release; why not, in a
/// sentence for the person.
pub(crate) fn parse(text: &str) -> Result<Link, String> {
    let text = text.trim();
    let Some(rest) = text.strip_prefix("https://github.com/") else { return Err(ONLY.to_owned()) };
    let (path, fragment) = match rest.split_once('#') {
        Some((path, fragment)) => (path, Some(fragment)),
        None => (rest, None),
    };
    if path.contains('?') || path.contains('%') || path.contains('\\') {
        return Err(ONLY.to_owned());
    }
    let key = match fragment {
        None => None,
        Some(fragment) => {
            let Some(key) = fragment.strip_prefix("key=") else {
                return Err("The only thing a link may say after # is the publisher's key: #key=…".to_owned());
            };
            match STANDARD.decode(key) {
                Ok(bytes) if bytes.len() == 32 => Some(key.to_owned()),
                _ => {
                    return Err(
                        "The key in the link isn't a publisher's key: 44 characters of base64, as its signature file has it.".to_owned()
                    );
                }
            }
        }
    };
    let parts: Vec<&str> = path.trim_end_matches('/').split('/').collect();
    let named = |part: &str| {
        !part.is_empty()
            && part.len() <= 100
            && part != "."
            && part != ".."
            && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    let tag_ok = |tag: &str| {
        !tag.is_empty() && tag.len() <= 100 && tag.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+'))
    };
    let (owner, repo, tag) = match parts.as_slice() {
        [owner, repo] => (*owner, *repo, None),
        [owner, repo, "releases", "latest"] => (*owner, *repo, None),
        [owner, repo, "releases", "tag", tag] if tag_ok(tag) => (*owner, *repo, Some((*tag).to_owned())),
        _ => return Err(ONLY.to_owned()),
    };
    if !named(owner) || !named(repo) {
        return Err(ONLY.to_owned());
    }
    Ok(Link { owner: owner.to_owned(), repo: repo.to_owned(), tag, key })
}

/// What GitHub said about the release, as kept with the file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Release {
    /// The repository's numeric id, and its name now ("owner/repo").
    pub repo_id: u64,
    pub full_name: String,
    pub tag: String,
    pub release_id: u64,
    pub published_ms: i64,
    pub immutable: bool,
    pub asset_id: u64,
    /// The file's SHA-256, hex.
    pub sha256: String,
    /// The link as Claktory read it (`Link::at`, the tag it found).
    pub link: String,
    /// The key the link named, if any.
    #[serde(default)]
    pub key_in_link: Option<String>,
    /// When it was kept, ms since 1970.
    pub staged_ms: i64,
    /// The repository as the link asked for it ("owner/repo", lowercase),
    /// which GitHub may call something else now.
    #[serde(default)]
    pub asked: String,
}

impl Release {
    /// Whether it's what `link` asks for: the same repository (by the
    /// name asked for or GitHub's name now), the same tag when the link
    /// names one, and the same key.
    pub(crate) fn answers(&self, link: &Link) -> bool {
        let asked = format!("{}/{}", link.owner, link.repo).to_ascii_lowercase();
        (asked == self.asked || asked == self.full_name.to_ascii_lowercase())
            && link.tag.as_ref().is_none_or(|tag| *tag == self.tag)
            && link.key == self.key_in_link
            && !self.full_name.is_empty()
    }
}

/// Tests: GitHub's API and downloads at `base` (an http address of the
/// test's own) instead. Never in a release build, which has no switch that
/// sends app downloads anywhere but GitHub.
#[cfg(any(test, feature = "test-hooks"))]
static GITHUB_FOR_TEST: Mutex<Option<String>> = Mutex::new(None);

#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub fn set_github_for_test(base: Option<String>) {
    *crate::locking::lock(&GITHUB_FOR_TEST) = base;
}

/// Tests: the next look at the releases runs whenever asked, as if the
/// last were long ago.
#[cfg(any(test, feature = "test-hooks"))]
pub fn look_again_for_test(factory: &Factory) {
    factory.apps.links.state().last = 0;
}

#[cfg(any(test, feature = "test-hooks"))]
fn test_base() -> Option<String> {
    crate::locking::lock(&GITHUB_FOR_TEST).clone()
}

#[cfg(not(any(test, feature = "test-hooks")))]
fn test_base() -> Option<String> {
    None
}

fn api_base() -> String {
    test_base().unwrap_or_else(|| "https://api.github.com".to_owned())
}

/// Whether a download may go to `url`: GitHub's own hosts, over https.
fn may_fetch(url: &reqwest::Url) -> bool {
    if let Some(base) = test_base()
        && url.as_str().starts_with(&base)
    {
        return true;
    }
    let Some(host) = url.host_str() else { return false };
    url.scheme() == "https"
        && url.port().is_none()
        && (host == "github.com" || host == "api.github.com" || host.ends_with(".githubusercontent.com"))
}

/// A client that carries nothing of the person's: no credentials, no
/// cookies, only a plain User-Agent; redirects only to GitHub's hosts.
fn client(within: Duration) -> Result<reqwest::Client, String> {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= MOST_REDIRECTS {
            attempt.error("too many redirects")
        } else if may_fetch(attempt.url()) {
            attempt.follow()
        } else {
            attempt.error("a redirect off GitHub")
        }
    });
    reqwest::Client::builder()
        .user_agent("Claktory")
        .connect_timeout(Duration::from_secs(10))
        .timeout(within)
        .redirect(policy)
        .build()
        .map_err(|error| format!("Couldn't reach GitHub: {error}"))
}

#[derive(Deserialize)]
struct Repository {
    id: u64,
    full_name: String,
    #[serde(default)]
    private: bool,
}

#[derive(Deserialize)]
struct GitHubRelease {
    id: u64,
    tag_name: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    immutable: bool,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    id: u64,
    name: String,
    size: u64,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

async fn get_json<T: serde::de::DeserializeOwned>(client: &reqwest::Client, url: &str, what: &str) -> Result<T, String> {
    let (got, _) = get_json_unless(client, url, what, None).await?.ok_or_else(|| format!("GitHub's answer about {what} can't be read."))?;
    Ok(got)
}

/// `get_json`, unless GitHub's answer is still `etag`'s (None then, which
/// GitHub doesn't count against how often Claktory may ask); with the
/// answer's own ETag.
async fn get_json_unless<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    url: &str,
    what: &str,
    etag: Option<&str>,
) -> Result<Option<(T, Option<String>)>, String> {
    let mut request = client.get(url).header(reqwest::header::ACCEPT, "application/vnd.github+json");
    if let Some(etag) = etag {
        request = request.header(reqwest::header::IF_NONE_MATCH, etag);
    }
    let response = request.send().await.map_err(|error| format!("Couldn't reach GitHub: {}", error.without_url()))?;
    let tag = response.headers().get(reqwest::header::ETAG).and_then(|tag| tag.to_str().ok()).map(str::to_owned);
    match response.status().as_u16() {
        200 => {
            let got = response.json().await.map_err(|_| format!("GitHub's answer about {what} can't be read."))?;
            Ok(Some((got, tag)))
        }
        304 if etag.is_some() => Ok(None),
        404 => Err(format!("GitHub has no {what} there: check the link. A private repository can't be installed from.")),
        403 | 429 => Err("GitHub is limiting how often Claktory can ask: try again in a while.".to_owned()),
        status => Err(format!("GitHub answered {status} about {what}.")),
    }
}

/// The release the link names, downloaded and checked: what GitHub said,
/// and the file. Nothing is kept yet.
pub(crate) async fn fetch(link: &Link) -> Result<(Release, Vec<u8>), String> {
    let api = client(ASK_WITHIN)?;
    let base = api_base();
    let (owner, repo) = (&link.owner, &link.repo);
    let repository: Repository = get_json(&api, &format!("{base}/repos/{owner}/{repo}"), "repository").await?;
    fetch_from(&api, repository, link).await
}

/// What the latest release of an installed app's repository is.
pub(crate) enum Latest {
    /// The same answer as last time (its ETag), or no newer version than
    /// `installed`: nothing downloaded.
    Nothing { etag: Option<String> },
    /// A newer version, downloaded and checked as `fetch` does.
    Newer { release: Box<Release>, bytes: Vec<u8>, etag: Option<String> },
}

/// The latest release of the repository with this numeric id (an
/// installed app's, whatever it's called now): downloaded only when its
/// tag is a newer version than `installed`, and only asked again in full
/// when GitHub's answer changed since `etag`.
pub(crate) async fn fetch_latest(repo_id: u64, key: Option<String>, installed: &str, etag: Option<&str>) -> Result<Latest, String> {
    let api = client(ASK_WITHIN)?;
    let base = api_base();
    let url = format!("{base}/repositories/{repo_id}/releases/latest");
    let Some((release, etag)) = get_json_unless::<GitHubRelease>(&api, &url, "release", etag).await? else {
        return Ok(Latest::Nothing { etag: etag.map(str::to_owned) });
    };
    let version = release.tag_name.strip_prefix(['v', 'V']).unwrap_or(&release.tag_name);
    if !super::bundled::newer(version, installed) {
        return Ok(Latest::Nothing { etag });
    }
    let repository: Repository = get_json(&api, &format!("{base}/repositories/{repo_id}"), "repository").await?;
    let (owner, repo) = repository.full_name.split_once('/').unwrap_or((&repository.full_name, ""));
    let link = Link { owner: owner.to_owned(), repo: repo.to_owned(), tag: None, key };
    let (release, bytes) = fetch_release(repository, release, &link).await?;
    Ok(Latest::Newer { release: Box::new(release), bytes, etag })
}

async fn fetch_from(api: &reqwest::Client, repository: Repository, link: &Link) -> Result<(Release, Vec<u8>), String> {
    let base = api_base();
    if repository.private {
        return Err("That repository is private: an app installs only from a public one.".to_owned());
    }
    // By the repository's id from here on, so a rename meanwhile is still it.
    let id = repository.id;
    let release: GitHubRelease = match &link.tag {
        Some(tag) => get_json(api, &format!("{base}/repositories/{id}/releases/tags/{tag}"), "release with that tag").await?,
        None => get_json(api, &format!("{base}/repositories/{id}/releases/latest"), "release").await?,
    };
    fetch_release(repository, release, link).await
}

/// The release's one app file, downloaded from GitHub and checked against
/// its checksum.
async fn fetch_release(repository: Repository, release: GitHubRelease, link: &Link) -> Result<(Release, Vec<u8>), String> {
    if repository.private {
        return Err("That repository is private: an app installs only from a public one.".to_owned());
    }
    let id = repository.id;
    if release.draft {
        return Err("That release is a draft: it isn't published yet.".to_owned());
    }
    let clapps: Vec<&Asset> = release.assets.iter().filter(|asset| asset.name.to_ascii_lowercase().ends_with(".clapp")).collect();
    let asset = match clapps.as_slice() {
        [asset] => *asset,
        [] => return Err(format!("Release {} has no app file (.clapp).", release.tag_name)),
        _ => {
            return Err(format!(
                "Release {} has more than one app file (.clapp), so Claktory can't tell which to install.",
                release.tag_name
            ));
        }
    };
    let most = bundle::MAX_BYTES as u64;
    if asset.size > most {
        return Err(format!("Its app file is too big for an app (over {} MB).", most / 1024 / 1024));
    }
    let Some(digest) = asset.digest.as_deref().and_then(|digest| digest.strip_prefix("sha256:")).map(str::to_ascii_lowercase) else {
        return Err(
            "GitHub doesn't give a checksum for this app file, so Claktory can't check what arrived. Its developer can publish it again."
                .to_owned(),
        );
    };
    let url = reqwest::Url::parse(&asset.browser_download_url).map_err(|_| "Its app file's address can't be read.".to_owned())?;
    if !may_fetch(&url) {
        return Err("Its app file isn't on GitHub, so it isn't downloaded.".to_owned());
    }
    let bytes = download(url, asset.size.min(most)).await?;
    let sha256 = crate::encoding::hex(&Sha256::digest(&bytes));
    if sha256 != digest {
        return Err("The app file that arrived isn't the one GitHub lists. Try again.".to_owned());
    }
    let published_ms =
        release.published_at.as_deref().and_then(|at| at.parse::<jiff::Timestamp>().ok()).map(|at| at.as_millisecond()).unwrap_or_default();
    let (owner, repo) = repository.full_name.split_once('/').unwrap_or((&repository.full_name, ""));
    let named_now = Link { owner: owner.to_owned(), repo: repo.to_owned(), tag: None, key: link.key.clone() };
    let kept = Release {
        repo_id: id,
        full_name: repository.full_name.clone(),
        link: named_now.at(&release.tag_name),
        tag: release.tag_name,
        release_id: release.id,
        published_ms,
        immutable: release.immutable,
        asset_id: asset.id,
        sha256,
        key_in_link: link.key.clone(),
        staged_ms: crate::transcript::now_ms(),
        asked: format!("{}/{}", link.owner, link.repo).to_ascii_lowercase(),
    };
    Ok((kept, bytes))
}

/// The file, `size` bytes at most.
async fn download(url: reqwest::Url, size: u64) -> Result<Vec<u8>, String> {
    use futures_util::StreamExt as _;
    let response = client(DOWNLOAD_WITHIN)?
        .get(url)
        .header(reqwest::header::ACCEPT, "application/octet-stream")
        .send()
        .await
        .map_err(|error| format!("Couldn't download its app file: {}", error.without_url()))?;
    if !response.status().is_success() {
        return Err(format!("GitHub answered {} for its app file.", response.status().as_u16()));
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| format!("Its app file stopped arriving: {}", error.without_url()))?;
        bytes.extend_from_slice(&chunk);
        if bytes.len() as u64 > size {
            return Err("Its app file is bigger than GitHub says. Nothing was kept.".to_owned());
        }
    }
    Ok(bytes)
}

/// Whether a version is the tag's: "1.2.0" is "v1.2.0" or "1.2.0".
pub(crate) fn is_tag_of(version: &str, tag: &str) -> bool {
    tag.strip_prefix(['v', 'V']).unwrap_or(tag) == version
}

/// The publisher key's fingerprint: the first 16 hex digits of its
/// SHA-256, in groups of four.
pub(crate) fn fingerprint(key: &str) -> String {
    let bytes = STANDARD.decode(key).unwrap_or_else(|_| key.as_bytes().to_vec());
    let hex = crate::encoding::hex(&Sha256::digest(&bytes));
    hex.as_bytes()[..16].chunks(4).map(|chunk| String::from_utf8_lossy(chunk).into_owned()).collect::<Vec<_>>().join(" ")
}

/// Whether two keys (base64) are the same key.
pub(crate) fn same_key(one: &str, other: &str) -> bool {
    match (STANDARD.decode(one), STANDARD.decode(other)) {
        (Ok(one), Ok(other)) => one == other,
        _ => false,
    }
}

// ---- Checked, and kept with the installed app ----

/// Where an installed app came from (config.json's `origin`): the
/// repository, by its numeric id and the name it had, the link to look for
/// newer releases at (with the key, when the link named one), and the
/// release installed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Origin {
    pub github: GitHub,
    pub link: String,
    pub tag: String,
    #[serde(default)]
    pub published_ms: i64,
    #[serde(default)]
    pub immutable: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GitHub {
    pub repo_id: u64,
    pub full_name: String,
}

impl Origin {
    pub(crate) fn of(release: &Release) -> Origin {
        let (owner, repo) = release.full_name.split_once('/').unwrap_or((&release.full_name, ""));
        let link = Link { owner: owner.to_owned(), repo: repo.to_owned(), tag: None, key: release.key_in_link.clone() };
        Origin {
            github: GitHub { repo_id: release.repo_id, full_name: release.full_name.clone() },
            link: link.repository(),
            tag: release.tag.clone(),
            published_ms: release.published_ms,
            immutable: release.immutable,
        }
    }

    /// For the installed app's row.
    pub(crate) fn info(&self, key: &str, manifest: &bundle::Manifest) -> v1::AppOrigin {
        v1::AppOrigin {
            repository: self.github.full_name.clone(),
            moved_from: String::new(),
            tag: self.tag.clone(),
            published_ms: self.published_ms,
            immutable: self.immutable,
            key_fingerprint: fingerprint(key),
            key: key.to_owned(),
            key_match: v1::AppKeyMatch::Unspecified.into(),
            link: self.link.clone(),
            says_by: manifest.publisher.clone(),
        }
    }
}

/// What Claktory does with the app's newer releases.
pub(crate) fn updates_of(app: &super::AppConfig) -> v1::AppUpdates {
    match (&app.origin, app.updates.as_str()) {
        (None, _) => v1::AppUpdates::Unspecified,
        (Some(_), "nothing_new") => v1::AppUpdates::NothingNew,
        (Some(_), _) => v1::AppUpdates::Ask,
    }
}

/// Whether the release's app may be installed, over what's installed:
/// its version is its tag, its key the one the link named, and it comes
/// from the repository the installed one did; and where it's from, for
/// the review.
pub(crate) fn checked(release: &Release, bundle: &bundle::Bundle, installed: Option<&super::AppConfig>) -> Result<v1::AppOrigin, String> {
    let manifest = &bundle.manifest;
    if !is_tag_of(&manifest.version, &release.tag) {
        return Err(format!(
            "This release is tagged {}, but its app file says it's version {}, so Claktory can't tell which it is. Nothing was installed.",
            release.tag, manifest.version
        ));
    }
    if let Some(key) = &release.key_in_link
        && !same_key(key, &bundle.key)
    {
        return Err(
            "This app is signed with a different key from the one in your link, so it wasn't installed. Check the link with its developer."
                .to_owned(),
        );
    }
    let from = installed.and_then(|installed| installed.origin.as_ref());
    if let Some(from) = from
        && from.github.repo_id != release.repo_id
    {
        return Err(format!(
            "{} was installed from another GitHub repository ({}), so it isn't updated from this one.",
            manifest.name, from.github.full_name
        ));
    }
    let key_match = if release.key_in_link.is_some() {
        v1::AppKeyMatch::Link
    } else if installed.is_some() {
        v1::AppKeyMatch::Installed
    } else {
        v1::AppKeyMatch::None
    };
    Ok(v1::AppOrigin {
        repository: release.full_name.clone(),
        moved_from: from
            .filter(|from| from.github.full_name != release.full_name)
            .map(|from| from.github.full_name.clone())
            .unwrap_or_default(),
        tag: release.tag.clone(),
        published_ms: release.published_ms,
        immutable: release.immutable,
        key_fingerprint: fingerprint(&bundle.key),
        key: bundle.key.clone(),
        key_match: key_match.into(),
        link: release.link.clone(),
        says_by: manifest.publisher.clone(),
    })
}

// ---- Newer releases ----

/// How often each installed app's repository is looked at.
const CHECK_EVERY_MS: i64 = 24 * 60 * 60 * 1000;
/// How often asking (Apps opened, apps_list's check) looks again.
const ASKED_EVERY_MS: i64 = 5 * 60 * 1000;

/// What's known of the installed apps' newer releases.
#[derive(Default)]
pub(crate) struct Checks {
    state: Mutex<CheckState>,
}

#[derive(Default)]
struct CheckState {
    /// When every app was last looked at, ms; 0 before the first time.
    last: i64,
    running: bool,
    /// By app id: the newer version waiting for the person, and the
    /// releases signed by another key the person was told of.
    available: std::collections::BTreeMap<String, String>,
    told_key: std::collections::BTreeSet<String>,
    /// By app id: GitHub's ETag for its latest release, as last answered.
    etags: std::collections::BTreeMap<String, String>,
}

impl Checks {
    fn state(&self) -> std::sync::MutexGuard<'_, CheckState> {
        crate::locking::lock(&self.state)
    }

    /// The newer version waiting for the person, '' for none.
    pub(crate) fn available(&self, app: &str) -> String {
        self.state().available.get(app).cloned().unwrap_or_default()
    }

    /// A version of it was installed: nothing newer waits until looked at.
    pub(crate) fn installed(&self, app: &str) {
        self.state().available.remove(app);
    }

    fn etag(&self, app: &str, etag: Option<String>) {
        let mut state = self.state();
        match etag {
            Some(etag) => state.etags.insert(app.to_owned(), etag),
            None => state.etags.remove(app),
        };
    }

    /// Whether it's time to look, and if so, that a look runs now.
    fn start(&self, now: i64, asked: bool) -> bool {
        let mut state = self.state();
        let wait = if asked { ASKED_EVERY_MS } else { CHECK_EVERY_MS };
        if state.running || now - state.last < wait {
            return false;
        }
        state.running = true;
        true
    }

    fn done(&self, now: i64) {
        let mut state = self.state();
        state.running = false;
        state.last = now;
    }
}

/// Looks at each app installed from GitHub for a newer release, once a day
/// or when asked (`asked`: the Marketplace opened, apps_list's check): one
/// that asks for nothing new installs by itself when the person turned
/// that on for it; any other waits for them. One signed by another key is
/// never offered, and the person is told once. A repository gone keeps
/// the app as it is.
pub(crate) async fn check(factory: &std::sync::Arc<Factory>, asked: bool) {
    let now = crate::transcript::now_ms();
    if !factory.apps.available() || !factory.apps.links.start(now, asked) {
        return;
    }
    let apps: Vec<super::AppConfig> = factory.lock().config.apps.iter().filter(|app| app.origin.is_some()).cloned().collect();
    for app in apps {
        if let Err(why) = check_one(factory, &app).await {
            tracing::info!(app = %app.id, %why, "no newer release");
        }
    }
    factory.apps.links.done(crate::transcript::now_ms());
    factory.apps_changed();
}

async fn check_one(factory: &std::sync::Arc<Factory>, app: &super::AppConfig) -> Result<(), String> {
    let Some(origin) = &app.origin else { return Ok(()) };
    let key = parse(&origin.link).ok().and_then(|link| link.key);
    let etag = factory.apps.links.state().etags.get(&app.id).cloned();
    let latest = fetch_latest(origin.github.repo_id, key, &app.version, etag.as_deref()).await?;
    let (release, bytes) = match latest {
        Latest::Nothing { etag } => {
            factory.apps.links.etag(&app.id, etag);
            return Ok(());
        }
        Latest::Newer { release, bytes, etag } => {
            factory.apps.links.etag(&app.id, etag);
            (release, bytes)
        }
    };
    let bundle = bundle::Bundle::read(&bytes)?;
    let name = bundle.manifest.name.clone();
    if bundle.manifest.id != app.id || !is_tag_of(&bundle.manifest.version, &release.tag) {
        return Err("its latest release isn't a version of it".to_owned());
    }
    if !super::bundled::newer(&bundle.manifest.version, &app.version) {
        factory.apps.links.installed(&app.id);
        return Ok(());
    }
    if !same_key(&bundle.key, &app.key) {
        if first_told(factory, &app.id, &release.tag) {
            let title = format!("{name} {} is signed by another key", bundle.manifest.version);
            tell(
                factory,
                &title,
                "Its new release on GitHub isn't signed with the same key as the version you have, so Claktory won't offer it. Ask its developer why.",
            );
        }
        return Ok(());
    }
    stage(factory, &release, &bytes)?;
    let review = v1::InstallLocalApp { link: release.link.clone(), sha256: release.sha256.clone(), ..Default::default() };
    let permissions = factory.install_local_app(&review).await.map_err(|error| error.to_string())?.ok_or("not reviewed")?;
    if updates_of(app) == v1::AppUpdates::NothingNew && permissions.added.is_empty() {
        let install = v1::InstallLocalApp { approve: true, ..review };
        factory.install_local_app(&install).await.map_err(|error| error.to_string())?;
        let title = format!("{name} updated itself to {}", bundle.manifest.version);
        tell(factory, &title, "From its GitHub releases. It asks for nothing it didn't before.");
        return Ok(());
    }
    factory.apps.links.state().available.insert(app.id.clone(), bundle.manifest.version.clone());
    Ok(())
}

/// Whether the person wasn't told yet of this release of the app signed by
/// another key; noted as told. Kept across restarts
/// (apps/.staging/told.json), so they're told once.
fn first_told(factory: &Factory, app: &str, tag: &str) -> bool {
    let file = staging(factory).join("told.json");
    let mut told: std::collections::BTreeSet<String> =
        std::fs::read(&file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    let mut checks = factory.apps.links.state();
    told.extend(checks.told_key.iter().cloned());
    let first = told.insert(format!("{app}@{tag}"));
    checks.told_key.clone_from(&told);
    drop(checks);
    if first {
        let _ = std::fs::create_dir_all(staging(factory));
        let _ = serde_json::to_vec(&told).map(|bytes| std::fs::write(&file, bytes));
    }
    first
}

/// An alert in Needs you.
fn tell(factory: &Factory, title: &str, text: &str) {
    let config = factory.lock().config.clone();
    let settings = crate::notify::settings(factory);
    let note = crate::notify::Note::new(v1::NotifyKind::Alert, "host".to_owned(), config.claktory_name());
    let _ = crate::notify::alert(factory, &config, &settings, note, title, text);
    tracing::info!(title, "told the person about an app's release");
}

// ---- Kept for an hour ----

fn staging(factory: &Factory) -> PathBuf {
    factory.home.root().join("apps").join(".staging")
}

fn hex_only(sha256: &str) -> Option<&str> {
    (sha256.len() == 64 && sha256.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())).then_some(sha256)
}

/// Keeps the file and what GitHub said, by its SHA-256, for an hour;
/// those kept longer go.
pub(crate) fn stage(factory: &Factory, release: &Release, bytes: &[u8]) -> Result<(), String> {
    let dir = staging(factory);
    prune(&dir);
    std::fs::create_dir_all(&dir).map_err(|error| format!("Couldn't keep the app file: {error}"))?;
    let sha = hex_only(&release.sha256).ok_or("Couldn't keep the app file.")?;
    let file = dir.join(format!("{sha}.clapp"));
    let staged = dir.join(format!("{sha}.clapp.new"));
    std::fs::write(&staged, bytes)
        .and_then(|()| std::fs::rename(&staged, &file))
        .map_err(|error| format!("Couldn't keep the app file: {error}"))?;
    let about = serde_json::to_vec(release).map_err(|error| error.to_string())?;
    std::fs::write(dir.join(format!("{sha}.json")), about).map_err(|error| format!("Couldn't keep the app file: {error}"))?;
    Ok(())
}

/// The file kept by `sha256`, and what GitHub said: only while it's kept,
/// and only if it's still that file.
pub(crate) fn staged(factory: &Factory, sha256: &str) -> Result<(Release, Vec<u8>), String> {
    const GONE: &str = "The app file Claktory downloaded for this is gone (it's kept for an hour). Look at the link again.";
    let dir = staging(factory);
    prune(&dir);
    let sha = hex_only(sha256.trim()).ok_or(GONE)?;
    let about = std::fs::read(dir.join(format!("{sha}.json"))).map_err(|_| GONE.to_owned())?;
    let release: Release = serde_json::from_slice(&about).map_err(|_| GONE.to_owned())?;
    let bytes = std::fs::read(dir.join(format!("{sha}.clapp"))).map_err(|_| GONE.to_owned())?;
    if crate::encoding::hex(&Sha256::digest(&bytes)) != sha || release.sha256 != sha {
        let _ = forget(factory, sha);
        return Err("The app file Claktory downloaded changed on disk since, so it isn't installed. Look at the link again.".to_owned());
    }
    Ok((release, bytes))
}

/// Lets the kept file go (installed, or its request dismissed).
pub(crate) fn forget(factory: &Factory, sha256: &str) -> std::io::Result<()> {
    let Some(sha) = hex_only(sha256) else { return Ok(()) };
    let dir = staging(factory);
    let _ = std::fs::remove_file(dir.join(format!("{sha}.json")));
    std::fs::remove_file(dir.join(format!("{sha}.clapp")))
}

/// Those kept longer than an hour go.
fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let now = crate::transcript::now_ms();
    for entry in entries.flatten() {
        let path = entry.path();
        let kept = path.file_stem().and_then(|stem| stem.to_str()).and_then(hex_only).is_some();
        if !kept || path.extension().and_then(|extension| extension.to_str()) != Some("json") {
            continue;
        }
        let old = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Release>(&bytes).ok())
            .is_none_or(|release| now - release.staged_ms > STAGED_FOR_MS);
        if old {
            let _ = std::fs::remove_file(path.with_extension("clapp"));
            let _ = std::fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_github_repository_or_release_is_a_link() {
        let key = STANDARD.encode([7u8; 32]);
        let link = parse("https://github.com/sky-co/weather").expect("a repository");
        assert_eq!((link.owner.as_str(), link.repo.as_str(), link.tag, link.key), ("sky-co", "weather", None, None));
        assert_eq!(parse("https://github.com/sky-co/weather/releases/latest/").expect("latest").tag, None);
        let link = parse(&format!("https://github.com/sky-co/weather/releases/tag/v1.2.0#key={key}")).expect("a tag");
        assert_eq!((link.tag.as_deref(), link.key.as_deref()), (Some("v1.2.0"), Some(key.as_str())));
        assert_eq!(link.at("v1.3.0"), format!("https://github.com/sky-co/weather/releases/tag/v1.3.0#key={key}"));
        for refused in [
            "http://github.com/sky-co/weather",
            "https://gitlab.com/sky-co/weather",
            "https://github.com.evil.example/sky-co/weather",
            "https://github.com/sky-co/weather/releases/download/v1/weather.clapp",
            "https://objects.githubusercontent.com/x/weather.clapp",
            "https://github.com/sky-co",
            "https://github.com/sky-co/weather?tab=readme",
            "https://github.com/sky-co/weather/tree/main",
            "https://github.com/../weather",
            "https://github.com/sky-co/weather#readme",
            "https://github.com/sky-co/weather#key=short",
        ] {
            assert!(parse(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn pruning_keeps_what_the_person_was_told_and_fresh_files() {
        let dir = std::env::temp_dir().join(format!("claktory-prune-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        let kept = |sha: &str, staged_ms: i64| {
            let release = Release {
                repo_id: 1,
                full_name: "a/b".into(),
                tag: "v1".into(),
                release_id: 1,
                published_ms: 0,
                immutable: false,
                asset_id: 1,
                sha256: sha.into(),
                link: String::new(),
                key_in_link: None,
                staged_ms,
                asked: "a/b".into(),
            };
            std::fs::write(dir.join(format!("{sha}.json")), serde_json::to_vec(&release).expect("json")).expect("written");
            std::fs::write(dir.join(format!("{sha}.clapp")), b"x").expect("written");
        };
        let (old, fresh) = ("a".repeat(64), "b".repeat(64));
        kept(&old, 0);
        kept(&fresh, crate::transcript::now_ms());
        std::fs::write(dir.join("told.json"), b"[\"tides@v1.4.0\"]").expect("written");
        prune(&dir);
        assert!(!dir.join(format!("{old}.clapp")).exists() && !dir.join(format!("{old}.json")).exists());
        assert!(dir.join(format!("{fresh}.clapp")).exists());
        assert!(dir.join("told.json").exists(), "told once stays told");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_version_is_its_tag_and_a_key_has_a_short_fingerprint() {
        assert!(is_tag_of("1.2.0", "v1.2.0") && is_tag_of("1.2.0", "1.2.0"));
        assert!(!is_tag_of("1.2.0", "v1.2.1") && !is_tag_of("1.2", "v1.2.0"));
        let key = STANDARD.encode([7u8; 32]);
        let print = fingerprint(&key);
        assert_eq!(print.len(), 19, "{print}");
        assert_eq!(print.split(' ').count(), 4);
        assert!(same_key(&key, &STANDARD.encode([7u8; 32])) && !same_key(&key, &STANDARD.encode([8u8; 32])));
    }
}
