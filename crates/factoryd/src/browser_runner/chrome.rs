//! Claktory's Chrome on the private screen (agent-browser.md R1, §3.1, §5.1):
//! branded Google Chrome on the kept profile, driven over its DevTools pipe
//! (fds 3 and 4, never a port) or undriven, with no pipe at all, for the
//! person's turn. Its argument list is fixed here; the only thing from
//! outside is the page to open, which must be an http or https address and
//! goes after `--`, so it can never read as a flag (Fugo 36597).

use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use super::Event;
use super::wire::{MAX_CDP, Mode, Screen};
use super::xvfb::{Display, above_stdio, pipe};

/// The PATH the screen and Chrome run with.
#[cfg(not(target_os = "macos"))]
pub(crate) const PATH: &str = "/usr/bin:/bin:/run/current-system/sw/bin";
#[cfg(target_os = "macos")]
pub(crate) const PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// Chrome's managed policy: pages kept off the local network, no sign-in
/// to Chrome itself or sync, so a site's sign-in stays that site's
/// cookies, no warning bar for the runner's fixed flags, and Chrome never
/// filling or saving a card or an address itself, nor saving a password
/// into the profile (logins live only in the vault), and Safe Browsing on
/// with no way past its warning (a flagged page is only ever Chrome's
/// error page). No page records from the microphone or camera, whatever
/// the profile says: Chrome's silent speaker and microphone are there only
/// to be listed, as a person's computer lists its own. Third-party cookies
/// are left as Chrome has them by default, on: a browser that blocks them
/// stands out, and sign-ins that go through another site's frame need
/// them; each agent's profile holds only its own sign-ins.
/// LocalNetworkAccessRestrictionsEnabled is for Chromes before 158, which
/// call it unknown. On Linux the runner writes it in its own mount
/// namespace; on a Mac the browser's daemon writes it as the browser
/// user's managed preferences, and the runner checks it's forced before
/// every start.
pub(crate) const POLICY: &str = r#"{"LocalNetworkAccessRestrictionsEnabled": true, "LocalNetworkAccessBlockedForUrls": ["*"], "BrowserSignin": 0, "SyncDisabled": true, "CommandLineFlagSecurityWarningsEnabled": false, "AutofillCreditCardEnabled": false, "AutofillAddressEnabled": false, "PasswordManagerEnabled": false, "SafeBrowsingProtectionLevel": 1, "DisableSafeBrowsingProceedAnyway": true, "AudioCaptureAllowed": false, "VideoCaptureAllowed": false}"#;

/// The Mac's policy: `POLICY`, and Chrome's own DNS client off, so it
/// resolves names through the system (mDNSResponder, root's) and the
/// browser user needs no DNS of its own, the router's included.
#[cfg(target_os = "macos")]
pub(crate) fn mac_policy() -> serde_json::Map<String, serde_json::Value> {
    let mut policy: serde_json::Map<String, serde_json::Value> = serde_json::from_str(POLICY).unwrap_or_default();
    policy.insert("BuiltInDnsClientEnabled".to_owned(), serde_json::Value::Bool(false));
    policy
}

/// Where the browser's daemon installs Google Chrome on a Mac: root's, so
/// the browser's user can't change it.
#[cfg(target_os = "macos")]
pub(crate) const MAC_CHROME: &str = "/Library/Application Support/Claktory/Browser/Google Chrome.app/Contents/MacOS/Google Chrome";

/// How long Chrome has to quit when asked as a person would, then when
/// told to (SIGTERM), before it's killed.
const QUIT: Duration = Duration::from_secs(15);
const TERMINATED: Duration = Duration::from_secs(10);

/// The message that closes a driven Chrome, as its Quit does: its id the
/// highest, never one factoryd's own messages use.
const CLOSE: &[u8] = br#"{"id":2147483647,"method":"Browser.close"}"#;

/// Flags that must never reach Chrome: a debugging port, remote origins,
/// extensions loaded from a folder, no sandbox, or anything that weakens
/// the web's security (Fugo 41700). The managed policy hides Chrome's
/// warning bar for every flag (CommandLineFlagSecurityWarningsEnabled
/// false), so nothing would show one: this list and `ALLOWED` hold instead.
const NEVER: [&str; 15] = [
    "--remote-debugging-port",
    "--remote-debugging-address",
    "--remote-allow-origins",
    "--load-extension",
    "--enable-unsafe-extension-debugging",
    "--no-sandbox",
    "--disable-web-security",
    "--test-type",
    "--ignore-certificate-errors",
    "--allow-running-insecure-content",
    "--disable-site-isolation-trials",
    "--disable-features",
    "--enable-automation",
    "--disable-setuid-sandbox",
    "--single-process",
];

/// Every flag the runner gives Chrome, by its exact text or, ending in
/// `=`, its name (the value is the runner's own: the profile, the window,
/// the language). `arguments` refuses anything else.
const ALLOWED: [&str; 19] = [
    "--user-data-dir=",
    "--disk-cache-dir=",
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-sync",
    "--password-store=basic",
    "--lang=",
    "--window-position=",
    "--window-size=",
    "--start-maximized",
    SPEAKERS,
    MICROPHONE,
    NO_PROMPTS,
    "--remote-debugging-pipe",
    AUTOMATION_HIDDEN,
    HEADLESS,
    MOCK_KEYCHAIN,
    "--user-agent=",
    "--screen-info=",
];

/// On a Mac, Chrome runs in its own headless mode: no window, Dock icon or
/// focus, and no session on the screen at all, so the browser's user never
/// touches the person's. It's the same Chrome as a windowed one, rendering
/// on the Mac's own graphics.
const HEADLESS: &str = "--headless=new";
/// A headless Chrome's user agent: the one Chrome on a Mac sends in a
/// window, from its own major version. Headless, Chrome names itself
/// HeadlessChrome there, which sites read as a bot. This flag empties its
/// client hints, which the runner fills on every page and worker over
/// DevTools (`hints`); it stays as what any request outside them says (a
/// service worker's script, one made before a page is held).
fn user_agent(version: &str) -> Result<String, String> {
    let major = version.split('.').next().filter(|major| !major.is_empty() && major.len() <= 4 && major.bytes().all(|byte| byte.is_ascii_digit()));
    let major = major.ok_or_else(|| format!("couldn't read Chrome's version ({version:?}), so it didn't start"))?;
    Ok(format!("--user-agent=Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36"))
}

/// A headless Chrome's screen: the person's display, in pixels as
/// `--screen-info` takes its size and work area.
fn screen_info(screen: &Screen) -> String {
    let pixels = |points: u16| u32::from(points) * u32::from(screen.scale);
    format!(
        "--screen-info={{{}x{} devicePixelRatio={} colorDepth={} isInternal={} workAreaTop={} workAreaLeft={} workAreaBottom={} workAreaRight={}}}",
        pixels(screen.width),
        pixels(screen.height),
        screen.scale,
        screen.color_depth,
        screen.internal,
        pixels(screen.work_top),
        pixels(screen.work_left),
        pixels(screen.work_bottom),
        pixels(screen.work_right),
    )
}

/// The browser's user has no login keychain unlocked (it never logs in):
/// Chrome keeps its passwords' key in its profile instead of asking for one.
const MOCK_KEYCHAIN: &str = "--use-mock-keychain";

/// A speaker and a microphone, both ALSA's null device: whatever plays
/// goes nowhere and the microphone records only silence. With no sound
/// card (a server, the Mac's VM) Chrome lists no media devices at all,
/// which a person's computer never does and bot checks count; with these
/// it lists one output and one input, unnamed, as it does on a person's
/// computer before they allow a site the microphone. Pages still can't
/// record: the profile blocks the microphone and camera.
const SPEAKERS: &str = "--alsa-output-device=null";
const MICROPHONE: &str = "--alsa-input-device=null";

/// Every permission a page asks for is refused at once, with no prompt:
/// a prompt is Chrome's own, in the window the live view shows, where a
/// page could time one to land under the person's click. So notifications
/// can be left to ask, as a person's Chrome leaves them (a page reads
/// "default"), and still nothing can be allowed.
pub(crate) const NO_PROMPTS: &str = "--deny-permission-prompts";

/// Driven, pages don't see `navigator.webdriver` (R11; Matt's decision,
/// Fugo 41700): the debugging pipe turns Blink's AutomationControlled on,
/// and only this flag turns it off (Emulation.setAutomationOverride can
/// only turn it on: measured on Chrome 158, Ghiaccio 41672). Its warning
/// bar is hidden by the managed policy, never by --test-type.
const AUTOMATION_HIDDEN: &str = "--disable-blink-features=AutomationControlled";

/// The first of `names` on PATH, or at an absolute path.
pub(crate) fn find(names: &[&str]) -> Option<PathBuf> {
    for name in names {
        if name.starts_with('/') {
            if Path::new(name).is_file() {
                return Some(PathBuf::from(name));
            }
            continue;
        }
        for folder in PATH.split(':') {
            let path = Path::new(folder).join(name);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

/// Google Chrome where it's installed: Google's package first, then the
/// names it goes by on PATH (NixOS's), then Chromium. On a Mac, the copy
/// the browser's daemon installed, root's.
#[cfg(target_os = "macos")]
pub(crate) fn binary() -> Result<PathBuf, String> {
    // Uncontained, Google Chrome as the person installed it, the Chrome the
    // browser's daemon installs: Chrome for Testing puts a bar of its own
    // across every tab, which pages measure.
    if super::uncontained() {
        let installed = Path::new(crate::browser_host::setup::MAC_CHROME);
        if installed.is_file() {
            return Ok(installed.to_owned());
        }
        return crate::errands::cdp::find_chrome().ok_or_else(|| "no Chrome on this Mac to run uncontained".to_owned());
    }
    let binary = PathBuf::from(MAC_CHROME);
    if !binary.is_file() {
        return Err("Google Chrome isn't installed for Claktory's browser: set it up again".to_owned());
    }
    Ok(binary)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn binary() -> Result<PathBuf, String> {
    let found = find(&["/opt/google/chrome/chrome", "google-chrome-stable", "google-chrome", "chromium"])
        .ok_or_else(|| "Google Chrome isn't installed: run Claktory's browser setup".to_owned())?;
    std::fs::canonicalize(&found).map_err(|error| format!("couldn't find Chrome: {error}"))
}

/// Chrome's version, as `--version` says it ("158.0.8127.88").
pub(crate) fn version(binary: &Path) -> String {
    let said = Command::new(binary).arg("--version").env_clear().env("PATH", PATH).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let text = said.map(|output| String::from_utf8_lossy(&output.stdout).into_owned()).unwrap_or_default();
    text.split_whitespace().find(|word| word.chars().next().is_some_and(|first| first.is_ascii_digit())).unwrap_or("").chars().take(32).collect()
}

/// The page to open: an http or https address, as the URL parser spells
/// it; anything else is refused.
pub(crate) fn checked_url(url: &str) -> Result<String, String> {
    let parsed = url::Url::parse(url).map_err(|_| "the page to open isn't a web address".to_owned())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("the page to open must be an http or https address".to_owned());
    }
    Ok(parsed.to_string())
}

/// The person's time zone and languages, checked (agent-browser-checks.md
/// change 3): what their own browser would say, not a server's UTC and
/// en-US.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Person {
    /// An IANA name this computer has the data for.
    pub time_zone: String,
    /// The folder its data is in, when it isn't glibc's own
    /// (/usr/share/zoneinfo): NixOS's /etc/zoneinfo, for TZDIR.
    pub zone_folder: Option<PathBuf>,
    /// BCP 47 tags, the preferred first; never empty.
    pub languages: Vec<String>,
    /// Their main display, which a headless Chrome shows pages as its
    /// screen, its window inside the work area; None for Chrome's own.
    pub screen: Option<Screen>,
}

impl Default for Person {
    fn default() -> Person {
        Person { time_zone: "UTC".to_owned(), zone_folder: None, languages: vec!["en-US".to_owned(), "en".to_owned()], screen: None }
    }
}

/// Where the time zones' data is: Debian's and Ubuntu's, then NixOS's.
const ZONE_FOLDERS: [&str; 2] = ["/usr/share/zoneinfo", "/etc/zoneinfo"];

/// The folder holding `zone`'s data when it's a time zone's name (as
/// `wire::zone_name_ok` says) that this computer has a file for, inside
/// that folder once every link is followed (Fugo 37383): Some(None) for
/// glibc's own folder, Some(Some(folder)) for another; None otherwise.
pub(crate) fn zone_folder(zone: &str) -> Option<Option<PathBuf>> {
    if !super::wire::zone_name_ok(zone) {
        return None;
    }
    ZONE_FOLDERS.iter().enumerate().find_map(|(at, folder)| {
        let real = std::fs::canonicalize(folder).ok()?;
        let file = std::fs::canonicalize(Path::new(folder).join(zone)).ok()?;
        (file.starts_with(&real) && file.is_file()).then(|| (at > 0).then(|| PathBuf::from(folder)))
    })
}

/// Chrome's LANG: the person's first language as a POSIX locale
/// ("en-GB" → en_GB.UTF-8, "fr" → fr.UTF-8), which ICU, and so the page's
/// Intl, takes as its locale (with C.UTF-8 a page's dates would read en-US
/// whatever navigator.language says). Built only from a tag
/// `wire::language_ok` passed. glibc itself falls back to C where the
/// locale isn't generated, which Chrome doesn't need.
pub(crate) fn lang(person: &Person) -> String {
    let first = person.languages.first().map(String::as_str).unwrap_or("en-US");
    let mut parts = first.split('-');
    let language = parts.next().unwrap_or_default().to_ascii_lowercase();
    match parts.find(|part| part.len() == 2 && part.bytes().all(|byte| byte.is_ascii_alphabetic())) {
        Some(region) => format!("{language}_{}.UTF-8", region.to_ascii_uppercase()),
        None => format!("{language}.UTF-8"),
    }
}

/// Writes into the profile's Preferences before each launch, through
/// serde_json, never by joining text into the file (Fugo 37383):
/// - the person's languages (`intl.accept_languages` and
///   `intl.selected_languages`), what pages see in navigator.languages and
///   Accept-Language;
/// - that Chrome exited cleanly (`profile.exit_type`), so a Chrome that was
///   killed (its runner ended, the computer restarted) never opens a new
///   tab with "Restore pages?", which left a handoff on the wrong page (the
///   end-to-end run on the box, 26 Nov);
/// - what it opens at startup (`session.restore_on_startup`): driven, never
///   the pages it had (5, a new tab, and `about:blank` given), so no page's
///   script runs before the host has set the browser up (R11.2, Fugo 40318:
///   its sign-ins and cookies stay; the host goes back to the errand's page
///   itself); undriven, the pages it had (1);
/// - that the profile never signs in to Chrome itself (`signin.allowed`
///   and `allowed_on_next_startup` false), so a sign-in on
///   accounts.google.com stays the site's cookies and never becomes
///   Chrome's account or its sync (Giorno 41237, Fugo 41236; the policy
///   says so too: BrowserSignin 0, SyncDisabled).
///
/// The rest stays as Chrome left it.
pub(crate) fn prepare_preferences(profile: &Path, person: &Person, mode: Mode) -> std::io::Result<()> {
    let path = profile.join("Default").join("Preferences");
    let mut preferences: serde_json::Value = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|_| serde_json::json!({})),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(error) => return Err(error),
    };
    if !preferences.is_object() {
        preferences = serde_json::json!({});
    }
    let intl = preferences.as_object_mut().map(|all| all.entry("intl").or_insert_with(|| serde_json::json!({})));
    if let Some(intl) = intl {
        if !intl.is_object() {
            *intl = serde_json::json!({});
        }
        // Chrome writes selected_languages beside accept_languages once it has
        // run, and reads it first, so both say the person's languages.
        let languages = serde_json::Value::String(person.languages.join(","));
        intl["accept_languages"] = languages.clone();
        intl["selected_languages"] = languages;
    }
    let chrome_profile = preferences.as_object_mut().map(|all| all.entry("profile").or_insert_with(|| serde_json::json!({})));
    if let Some(chrome_profile) = chrome_profile {
        if !chrome_profile.is_object() {
            *chrome_profile = serde_json::json!({});
        }
        chrome_profile["exit_type"] = serde_json::Value::String("Normal".to_owned());
        chrome_profile["exited_cleanly"] = serde_json::Value::Bool(true);
        // Profiles from before NO_PROMPTS refused notifications outright,
        // which pages read as "denied", rare on a person's Chrome.
        if let Some(defaults) = chrome_profile.get_mut("default_content_setting_values").and_then(serde_json::Value::as_object_mut)
            && defaults.get("notifications") == Some(&serde_json::Value::from(BLOCK))
        {
            defaults.insert("notifications".to_owned(), serde_json::Value::from(ASK));
        }
    }
    let session = preferences.as_object_mut().map(|all| all.entry("session").or_insert_with(|| serde_json::json!({})));
    if let Some(session) = session {
        if !session.is_object() {
            *session = serde_json::json!({});
        }
        session["restore_on_startup"] = serde_json::Value::from(if mode == Mode::Driven { NO_RESTORE } else { RESTORE });
    }
    let signin = preferences.as_object_mut().map(|all| all.entry("signin").or_insert_with(|| serde_json::json!({})));
    if let Some(signin) = signin {
        if !signin.is_object() {
            *signin = serde_json::json!({});
        }
        // Chrome copies allowed_on_next_startup into allowed as it starts.
        signin["allowed"] = serde_json::Value::Bool(false);
        signin["allowed_on_next_startup"] = serde_json::Value::Bool(false);
    }
    // Private, as Chrome keeps it, and whole or not at all.
    let written = path.with_extension("claktory");
    let _ = std::fs::remove_file(&written);
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&written)?;
    file.write_all(preferences.to_string().as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&written, &path)
}

/// What a launch needs.
pub(crate) struct Launch<'a> {
    pub binary: &'a Path,
    /// Its version ("158.0.8127.88"), for a headless Chrome's user agent.
    pub version: &'a str,
    /// Chrome's user data folder, inside the kept profile.
    pub profile: &'a Path,
    /// The profile's HOME, for fontconfig's cache and the like.
    pub home: &'a Path,
    /// The runner's private folder (TMPDIR, the screen's cookie).
    pub tmp: &'a Path,
    /// The private screen; None for a headless Chrome (a Mac's).
    pub display: Option<&'a Display>,
    pub person: &'a Person,
    pub mode: Mode,
    pub url: Option<&'a str>,
    pub width: u16,
    pub height: u16,
    /// Landlock's rules, made beforehand: the child only applies them.
    pub fence: Option<&'a OwnedFd>,
}

/// Whether Chrome gets its DevTools pipe: driven, or headless, where the
/// runner itself shows the page and takes the person's input over it (and
/// passes nothing of factoryd's while undriven).
fn piped(launch: &Launch<'_>) -> bool {
    launch.mode == Mode::Driven || launch.display.is_none()
}

/// Whether `flag` is on the runner's list (`ALLOWED`).
fn allowed(flag: &str) -> bool {
    ALLOWED.iter().any(|known| if known.ends_with('=') { flag.starts_with(known) && flag.len() > known.len() } else { flag == *known })
}

/// `--disk-cache-dir=` and the runner's private folder's `cache`: Chrome's
/// HTTP cache never in the kept profile, so no stop, crash or restart
/// leaves a page it showed (recovery codes, say) on its disk (Fugo 50272,
/// row 1699). The folder goes with the session (`finish`), and on a Mac
/// with its VM.
fn cache_flag(tmp: &Path) -> OsString {
    let mut flag = OsString::from("--disk-cache-dir=");
    flag.push(tmp.join("cache"));
    flag
}

/// `--user-data-dir=` and `profile`.
fn profile_flag(profile: &Path) -> OsString {
    let mut flag = OsString::from("--user-data-dir=");
    flag.push(profile);
    flag
}

/// A content setting's value: a site is asked, or refused.
const ASK: i64 = 3;
const BLOCK: i64 = 2;

/// `session.restore_on_startup`: the pages it had, or a new tab.
const RESTORE: i64 = 1;
const NO_RESTORE: i64 = 5;

/// Chrome's arguments, all of them: fixed but for the window's size, the
/// profile, the pipe when driven, and the page after `--`: driven, always
/// `about:blank` (R11.2: the host takes it to a page once it has set the
/// browser up); undriven, the person's page, if any.
pub(crate) fn arguments(launch: &Launch<'_>) -> Result<Vec<OsString>, String> {
    let mut arguments: Vec<OsString> = vec![
        profile_flag(launch.profile),
        cache_flag(launch.tmp),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-sync".into(),
        "--password-store=basic".into(),
        format!("--lang={}", launch.person.languages.first().map(String::as_str).unwrap_or("en-US")).into(),
        "--window-position=0,0".into(),
        format!("--window-size={},{}", launch.width, launch.height).into(),
        "--start-maximized".into(),
        // No WebGL where Chrome reaches no GPU (a server has none, and
        // Landlock leaves out /dev/dri), as a person's own Chrome on such a
        // computer has none: scanners take that for a person, and
        // SwiftShader's renderer, which only a flag turns on, for a virtual
        // machine (fingerprint.com, deviceandbrowserinfo, rebrowser, against
        // a person's Chrome 158 on the same box).
        SPEAKERS.into(),
        MICROPHONE.into(),
        NO_PROMPTS.into(),
    ];
    if launch.display.is_none() {
        // A Mac's real graphics and sound: its own speakers and microphone,
        // refused to pages by the profile all the same.
        arguments.retain(|argument| ![SPEAKERS, MICROPHONE].iter().any(|flag| argument == flag));
        arguments.extend([HEADLESS.into(), MOCK_KEYCHAIN.into()]);
        arguments.push(user_agent(launch.version)?.into());
        if let Some(screen) = &launch.person.screen {
            arguments.push(screen_info(screen).into());
            let at = arguments.iter().position(|argument| argument == "--window-position=0,0");
            if let Some(at) = at {
                arguments[at] = format!("--window-position={},{}", screen.work_left, screen.work_top).into();
            }
        }
    }
    if piped(launch) {
        arguments.push("--remote-debugging-pipe".into());
        arguments.push(AUTOMATION_HIDDEN.into());
    }
    if launch.mode == Mode::Driven {
        arguments.push("--".into());
        arguments.push("about:blank".into());
    } else if let Some(url) = launch.url {
        arguments.push("--".into());
        arguments.push(checked_url(url)?.into());
    }
    if let Some(never) = arguments.iter().find(|argument| NEVER.iter().any(|flag| argument.to_string_lossy().starts_with(flag))) {
        return Err(format!("refused a flag Chrome must never get: {}", never.to_string_lossy()));
    }
    let flags = arguments.iter().take_while(|argument| *argument != "--");
    if let Some(other) = flags.clone().find(|argument| !allowed(&argument.to_string_lossy())) {
        return Err(format!("refused a flag that isn't on the runner's list: {}", other.to_string_lossy()));
    }
    // One profile, the runner's own.
    let profiles: Vec<&OsString> = flags.filter(|argument| argument.to_string_lossy().starts_with("--user-data-dir=")).collect();
    if profiles.len() != 1 || profiles[0].as_os_str() != profile_flag(launch.profile) {
        return Err("refused a profile other than the runner's".to_owned());
    }
    // One disk cache, in the runner's private folder.
    let caches: Vec<&OsString> =
        arguments.iter().take_while(|argument| *argument != "--").filter(|argument| argument.to_string_lossy().starts_with("--disk-cache-dir=")).collect();
    if caches.len() != 1 || caches[0].as_os_str() != cache_flag(launch.tmp) {
        return Err("refused a disk cache other than the runner's".to_owned());
    }
    Ok(arguments)
}

/// The Preferences a profile starts with, before its first launch only (a
/// kept profile keeps its own): sessions restored, no password manager,
/// autofill or sign-in to Chrome, downloads asked, camera, microphone and
/// location refused, notifications left to ask (and refused by NO_PROMPTS
/// when asked), and a colour of its own.
pub(crate) fn first_preferences(profile: &Path) -> std::io::Result<bool> {
    let default = profile.join("Default");
    let path = default.join("Preferences");
    if path.exists() {
        return Ok(false);
    }
    super::private_folder(&default)?;
    let preferences = serde_json::json!({
        "session": {"restore_on_startup": 1},
        "credentials_enable_service": false,
        "profile": {
            "password_manager_enabled": false,
            "default_content_setting_values": {"notifications": ASK, "geolocation": BLOCK, "media_stream_camera": BLOCK, "media_stream_mic": BLOCK},
        },
        "autofill": {"profile_enabled": false, "credit_card_enabled": false},
        "signin": {"allowed": false},
        "download": {"prompt_for_download": true},
        "browser": {"has_seen_welcome_page": true, "theme": {"user_color": -12434878}},
    });
    std::fs::write(&path, preferences.to_string())?;
    Ok(true)
}

/// A Chrome that died (or ran in the VM before this one, with another
/// hostname) leaves its Singleton files, and Chrome then refuses the
/// profile as in use on another computer: the runner, one Chrome per
/// profile, clears them (spike finding 5).
fn clear_singletons(profile: &Path) {
    for name in ["SingletonLock", "SingletonSocket", "SingletonCookie"] {
        let _ = std::fs::remove_file(profile.join(name));
    }
}

/// Chrome, running.
pub(crate) struct Chrome {
    pub mode: Mode,
    pid: u32,
    /// The DevTools pipe's writing end; None undriven, where there's none.
    to_chrome: Option<File>,
    /// Its exit, once: the watcher's.
    exited: Receiver<Option<i32>>,
    done: bool,
}

impl Chrome {
    /// Starts Chrome, reporting what it says on its pipe and its end as
    /// `events` tagged `generation`.
    pub fn launch(launch: &Launch<'_>, events: Sender<Event>, generation: u64) -> Result<Chrome, String> {
        let mut arguments = arguments(launch)?;
        // Uncontained (a debug build's tests, inside agents' own sandbox,
        // where Chrome can't start its own), Chrome runs without it.
        if super::uncontained() {
            let at = arguments.iter().position(|argument| argument == "--").unwrap_or(arguments.len());
            arguments.insert(at, "--no-sandbox".into());
        }
        // Never a Chrome without the namespace's own policy (Fugo 49031).
        #[cfg(target_os = "linux")]
        super::namespace::policy_in_place()?;
        clear_singletons(launch.profile);
        // What an older runner, or a Chrome before the flag, cached in the
        // kept profile goes before Chrome starts (row 1699).
        let _ = std::fs::remove_dir_all(launch.profile.join("Default").join("Cache"));
        prepare_preferences(launch.profile, launch.person, launch.mode).map_err(|error| format!("couldn't prepare the browser's settings: {error}"))?;
        let log = File::create(launch.tmp.join("chrome.log")).map_err(|error| format!("couldn't make Chrome's log: {error}"))?;
        let log_too = log.try_clone().map_err(|error| format!("couldn't make Chrome's log: {error}"))?;
        let mut command = Command::new(launch.binary);
        command.args(&arguments).env_clear();
        if let Some(display) = launch.display {
            command.env("DISPLAY", display.name()).env("XAUTHORITY", &display.cookie_path);
        }
        command
            .env("HOME", launch.home)
            .env("TMPDIR", launch.tmp)
            .env("PATH", PATH)
            .env("LANG", lang(launch.person))
            .env("TZ", &launch.person.time_zone)
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(log_too);
        if let Some(folder) = &launch.person.zone_folder {
            command.env("TZDIR", folder);
        }
        // Piped: two pipes, Chrome's ends at 3 (it reads) and 4 (it
        // writes). Undriven on a screen: none, so nothing can drive it.
        let pipes = if piped(launch) {
            let (chrome_reads, we_write) = pipe()?;
            let (we_read, chrome_writes) = pipe()?;
            Some((above_stdio(chrome_reads)?, we_write, we_read, above_stdio(chrome_writes)?))
        } else {
            None
        };
        let ends = pipes.as_ref().map(|(reads, _, _, writes)| (reads.as_raw_fd(), writes.as_raw_fd()));
        let fence = launch.fence.map(AsRawFd::as_raw_fd);
        // SAFETY: between fork and exec, only async-signal-safe calls.
        unsafe {
            command.pre_exec(move || {
                if let Some((reads, writes)) = ends
                    && (libc::dup2(reads, 3) < 0 || libc::dup2(writes, 4) < 0)
                {
                    return Err(std::io::Error::last_os_error());
                }
                // Its own session, so the runner's signals stay the runner's.
                libc::setsid();
                super::die_with_parent();
                if let Some(fence) = fence {
                    super::fence_self(fence)?;
                }
                Ok(())
            });
        }
        let child = command.spawn().map_err(|error| format!("couldn't start Chrome: {error}"))?;
        let pid = child.id();
        let to_chrome = pipes.map(|(chrome_reads, we_write, we_read, chrome_writes)| {
            drop((chrome_reads, chrome_writes));
            let events = events.clone();
            std::thread::spawn(move || read_devtools(File::from(we_read), events, generation));
            File::from(we_write)
        });
        let (exit, exited) = mpsc::channel();
        std::thread::spawn(move || watch(child, exit, events, generation));
        Ok(Chrome { mode: launch.mode, pid, to_chrome, exited, done: false })
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Another handle on its DevTools pipe, for the runner's own calls (a
    /// headless Chrome's live view); None without a pipe.
    #[cfg(target_os = "macos")]
    pub fn pipe(&self) -> Option<File> {
        self.to_chrome.as_ref().and_then(|to_chrome| to_chrome.try_clone().ok())
    }

    /// One DevTools message to Chrome; Err when it's undriven or gone.
    pub fn send(&mut self, message: &[u8]) -> Result<(), String> {
        let Some(to_chrome) = &mut self.to_chrome else {
            return Err("Chrome isn't driven now".to_owned());
        };
        if message.contains(&0) {
            return Err("a DevTools message can't hold a NUL".to_owned());
        }
        to_chrome.write_all(message).and_then(|()| to_chrome.write_all(b"\0")).map_err(|error| format!("Chrome's pipe: {error}"))
    }

    /// Whether it ended (its watcher said so).
    pub fn ended(&mut self) -> bool {
        if !self.done && self.exited.try_recv().is_ok() {
            self.done = true;
        }
        self.done
    }

    /// Quits Chrome as a person would, so it writes its cookies first
    /// (SIGTERM loses the last 30 s of them; spike finding 8): driven, its
    /// Browser.close; undriven, each window asked to close, as its close
    /// button does, since there's no window manager to give a Quit
    /// shortcut focus. Then SIGTERM, then SIGKILL. Says which did it.
    pub fn quit(&mut self, display: Option<&Display>) -> &'static str {
        if self.ended() {
            return "ended";
        }
        if self.to_chrome.is_some() {
            if self.send(CLOSE).is_ok() && self.wait(QUIT) {
                return "quit";
            }
        } else if let Some(display) = display {
            // Asked again each second: a window that wasn't up yet (Chrome
            // just started) or a second one opened meanwhile closes too.
            let deadline = std::time::Instant::now() + QUIT;
            while std::time::Instant::now() < deadline {
                let _ = close_windows(display);
                if self.wait(Duration::from_secs(1)) {
                    return "quit";
                }
            }
        }
        self.signal(libc::SIGTERM);
        if self.wait(TERMINATED) {
            return "terminated";
        }
        self.signal(libc::SIGKILL);
        self.wait(Duration::from_secs(5));
        "killed"
    }

    fn wait(&mut self, within: Duration) -> bool {
        if self.done {
            return true;
        }
        match self.exited.recv_timeout(within) {
            Ok(_) | Err(RecvTimeoutError::Disconnected) => {
                self.done = true;
                true
            }
            Err(RecvTimeoutError::Timeout) => false,
        }
    }

    /// Chrome's whole session (its own process group), while it runs.
    fn signal(&mut self, signal: i32) {
        if !self.ended() {
            // SAFETY: a signal to the group Chrome leads, not yet reaped.
            unsafe { libc::kill(-(self.pid as i32), signal) };
        }
    }
}

/// Chrome's DevTools messages, NUL-separated, to the runner's events, each
/// at most MAX_CDP: a longer one is dropped whole, never cut.
fn read_devtools(mut from_chrome: File, events: Sender<Event>, generation: u64) {
    let mut pending: Vec<u8> = Vec::new();
    let mut dropping = false;
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let read = match from_chrome.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(read) => read,
        };
        for piece in chunk[..read].split_inclusive(|byte| *byte == 0) {
            let whole = piece.last() == Some(&0);
            let body = if whole { &piece[..piece.len() - 1] } else { piece };
            if !dropping {
                if pending.len() + body.len() > MAX_CDP {
                    pending.clear();
                    dropping = true;
                    let _ = events.send(Event::Oversized(generation));
                } else {
                    pending.extend_from_slice(body);
                }
            }
            if whole {
                if !dropping && events.send(Event::FromChrome(generation, std::mem::take(&mut pending))).is_err() {
                    return;
                }
                pending.clear();
                dropping = false;
            }
        }
    }
}

fn watch(mut child: Child, exit: Sender<Option<i32>>, events: Sender<Event>, generation: u64) {
    let code = child.wait().ok().and_then(|status| status.code());
    let _ = exit.send(code);
    let _ = events.send(Event::ChromeExited(generation, code));
}

/// Asks each top-level window to close (WM_DELETE_WINDOW), as its close
/// button would.
fn close_windows(display: &Display) -> Result<(), String> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt, EventMask};
    let connection = display.connect()?;
    let fail = |error: &dyn std::fmt::Display| format!("couldn't ask Chrome's windows to close: {error}");
    let root = connection.setup().roots[0].root;
    let atom = |name: &[u8]| -> Result<u32, String> {
        Ok(connection.intern_atom(false, name).map_err(|e| fail(&e))?.reply().map_err(|e| fail(&e))?.atom)
    };
    let (protocols, delete) = (atom(b"WM_PROTOCOLS")?, atom(b"WM_DELETE_WINDOW")?);
    let windows = connection.query_tree(root).map_err(|e| fail(&e))?.reply().map_err(|e| fail(&e))?.children;
    for window in windows {
        let Ok(said) = connection.get_property(false, window, protocols, AtomEnum::ATOM, 0, 32).map_err(|e| fail(&e))?.reply() else {
            continue;
        };
        if said.value32().is_some_and(|mut atoms| atoms.any(|atom| atom == delete)) {
            let event = ClientMessageEvent::new(32, window, protocols, [delete, x11rb::CURRENT_TIME, 0, 0, 0]);
            connection.send_event(false, window, EventMask::NO_EVENT, event).map_err(|e| fail(&e))?;
        }
    }
    connection.flush().map_err(|e| fail(&e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch<'a>(display: &'a Display, mode: Mode, url: Option<&'a str>) -> Launch<'a> {
        Launch { display: Some(display), ..headless(mode, url) }
    }

    fn headless<'a>(mode: Mode, url: Option<&'a str>) -> Launch<'a> {
        Launch {
            binary: Path::new("/opt/google/chrome/chrome"),
            version: "158.0.8127.88",
            profile: Path::new("/var/lib/claktory-browser/profiles/u1000-claktory/chrome"),
            home: Path::new("/var/lib/claktory-browser/profiles/u1000-claktory/home"),
            tmp: Path::new("/tmp/claktory-browser-x"),
            display: None,
            person: Box::leak(Box::new(Person { languages: vec!["en-GB".into(), "en".into()], ..Person::default() })),
            mode,
            url,
            width: 1280,
            height: 800,
            fence: None,
        }
    }

    /// Row 1699: Chrome's HTTP cache is in the runner's private folder,
    /// never the kept profile, in both modes.
    #[test]
    fn chromes_disk_cache_is_the_runners_private_folders() {
        let display = Display { number: 10, cookie_path: PathBuf::from("/tmp/x/Xauthority"), cookie: [0; 16] };
        for mode in [Mode::Driven, Mode::Undriven] {
            let arguments: Vec<String> =
                arguments(&launch(&display, mode, None)).unwrap().iter().map(|argument| argument.to_string_lossy().into_owned()).collect();
            let caches: Vec<&String> = arguments.iter().filter(|argument| argument.starts_with("--disk-cache-dir=")).collect();
            assert_eq!(caches, ["--disk-cache-dir=/tmp/claktory-browser-x/cache"]);
        }
    }

    #[test]
    fn the_browser_takes_the_persons_zone_and_languages_and_nothing_else() {
        let display = Display { number: 10, cookie_path: PathBuf::from("/tmp/x/Xauthority"), cookie: [0; 16] };
        let arguments: Vec<String> =
            arguments(&launch(&display, Mode::Driven, None)).unwrap().iter().map(|argument| argument.to_string_lossy().into_owned()).collect();
        assert!(arguments.contains(&"--lang=en-GB".to_owned()) && !arguments.iter().any(|argument| argument == "--lang=en-US"));

        let with = |languages: &[&str]| Person { languages: languages.iter().map(|tag| (*tag).to_owned()).collect(), ..Person::default() };
        assert_eq!(lang(&Person::default()), "en_US.UTF-8");
        assert_eq!(lang(&with(&["de-DE", "de"])), "de_DE.UTF-8");
        assert_eq!(lang(&with(&["zh-Hant-TW"])), "zh_TW.UTF-8");
        assert_eq!(lang(&with(&["fr"])), "fr.UTF-8");

        // Never a path, wherever links lead.
        for zone in ["../../etc/passwd", "/etc/passwd", ":/etc/passwd", "Europe/../../../etc/passwd", "No/Such_Zone"] {
            assert_eq!(zone_folder(zone), None, "{zone}");
        }
        if Path::new("/usr/share/zoneinfo/UTC").exists() {
            assert_eq!(zone_folder("UTC"), Some(None));
        }

        // Written into Preferences as JSON, keeping what Chrome put there.
        let dir = std::env::temp_dir().join(format!("claktory-languages-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Default")).unwrap();
        std::fs::write(dir.join("Default/Preferences"), r#"{"session":{"restore_on_startup":1},"intl":{"selected_languages":"x","spellcheck":"y"},"profile":{"exit_type":"Crashed","name":"Person 1"}}"#).unwrap();
        prepare_preferences(&dir, &with(&["de-DE", "de"]), Mode::Undriven).unwrap();
        let read = || -> serde_json::Value { serde_json::from_slice(&std::fs::read(dir.join("Default/Preferences")).unwrap()).unwrap() };
        let written = read();
        assert_eq!((written["intl"]["accept_languages"].as_str(), written["intl"]["selected_languages"].as_str()), (Some("de-DE,de"), Some("de-DE,de")));
        assert_eq!((written["session"]["restore_on_startup"].as_i64(), written["intl"]["spellcheck"].as_str()), (Some(1), Some("y")));
        // A Chrome that was killed never asks to restore pages.
        assert_eq!((written["profile"]["exit_type"].as_str(), written["profile"]["name"].as_str()), (Some("Normal"), Some("Person 1")));
        // Driven, it restores no pages (R11.2), and undriven again it does.
        prepare_preferences(&dir, &with(&["de-DE", "de"]), Mode::Driven).unwrap();
        assert_eq!(read()["session"]["restore_on_startup"].as_i64(), Some(NO_RESTORE));
        prepare_preferences(&dir, &with(&["de-DE", "de"]), Mode::Undriven).unwrap();
        assert_eq!(read()["session"]["restore_on_startup"].as_i64(), Some(RESTORE));
        // Never signed in to Chrome itself, whatever a kept profile said.
        assert_eq!(written["signin"]["allowed"].as_bool(), Some(false));
        std::fs::write(dir.join("Default/Preferences"), r#"{"signin":{"allowed":true,"allowed_on_next_startup":true}}"#).unwrap();
        prepare_preferences(&dir, &with(&["en-US"]), Mode::Driven).unwrap();
        assert_eq!((read()["signin"]["allowed"].as_bool(), read()["signin"]["allowed_on_next_startup"].as_bool()), (Some(false), Some(false)));
        std::fs::write(dir.join("Default/Preferences"), r#"{"signin":"yes"}"#).unwrap();
        prepare_preferences(&dir, &with(&["en-US"]), Mode::Driven).unwrap();
        assert_eq!(read()["signin"]["allowed"].as_bool(), Some(false));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn notifications_are_left_to_ask_and_everything_else_stays_refused() {
        let dir = std::env::temp_dir().join(format!("claktory-notifications-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(first_preferences(&dir).unwrap());
        let read = || -> serde_json::Value { serde_json::from_slice(&std::fs::read(dir.join("Default/Preferences")).unwrap()).unwrap() };
        let refused = |preferences: &serde_json::Value| {
            let defaults = &preferences["profile"]["default_content_setting_values"];
            ["geolocation", "media_stream_camera", "media_stream_mic"].map(|name| defaults[name].as_i64())
        };
        assert_eq!(read()["profile"]["default_content_setting_values"]["notifications"].as_i64(), Some(ASK));
        assert_eq!(refused(&read()), [Some(BLOCK); 3]);
        // A profile kept from before asks too from its next start; the rest
        // it refused stays refused.
        let kept = r#"{"profile":{"default_content_setting_values":{"notifications":2,"geolocation":2,"media_stream_camera":2,"media_stream_mic":2}}}"#;
        std::fs::write(dir.join("Default/Preferences"), kept).unwrap();
        prepare_preferences(&dir, &Person::default(), Mode::Driven).unwrap();
        assert_eq!(read()["profile"]["default_content_setting_values"]["notifications"].as_i64(), Some(ASK));
        assert_eq!(refused(&read()), [Some(BLOCK); 3]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn chrome_never_gets_a_port_an_extension_or_no_sandbox_and_the_page_is_never_a_flag() {
        let display = Display { number: 10, cookie_path: PathBuf::from("/tmp/x/Xauthority"), cookie: [0; 16] };
        let driven = arguments(&launch(&display, Mode::Driven, Some("https://play.google.com/console"))).unwrap();
        let driven: Vec<String> = driven.iter().map(|argument| argument.to_string_lossy().into_owned()).collect();
        assert!(driven.contains(&"--remote-debugging-pipe".to_owned()));
        assert!(!driven.iter().any(|flag| flag.contains("swiftshader")), "no WebGL on the CPU, as a person's Chrome without a GPU has none");
        assert!(driven.contains(&SPEAKERS.to_owned()) && driven.contains(&MICROPHONE.to_owned()), "a silent speaker and microphone");
        // Driven, always a blank page first, whatever it was asked for (R11.2).
        assert_eq!(&driven[driven.len() - 2..], ["--", "about:blank"]);
        let undriven = arguments(&launch(&display, Mode::Undriven, Some("https://play.google.com/console"))).unwrap();
        let undriven_page: Vec<String> = undriven.iter().map(|argument| argument.to_string_lossy().into_owned()).collect();
        assert_eq!(&undriven_page[undriven_page.len() - 2..], ["--", "https://play.google.com/console"]);
        let undriven = arguments(&launch(&display, Mode::Undriven, None)).unwrap();
        assert!(!undriven.iter().any(|argument| argument.to_string_lossy().contains("remote-debugging")));
        for every in [&driven, &undriven_page] {
            assert!(every.contains(&NO_PROMPTS.to_owned()), "no permission prompt, driven or not");
            for flag in NEVER {
                assert!(!every.iter().any(|argument| argument.starts_with(flag)), "{flag}");
            }
            // Every flag is on the runner's list, and the profile is its own.
            for flag in every.iter().take_while(|argument| *argument != "--") {
                assert!(allowed(flag), "{flag}");
            }
            assert_eq!(every.iter().filter(|argument| argument.starts_with("--user-data-dir=")).count(), 1);
        }
        // Driven, pages don't see webdriver (R11); undriven, nothing hides it
        // since nothing turns it on.
        assert!(driven.contains(&AUTOMATION_HIDDEN.to_owned()));
        assert!(!undriven_page.contains(&AUTOMATION_HIDDEN.to_owned()));
        // Nothing on the list could weaken Chrome.
        for known in ALLOWED {
            assert!(!NEVER.iter().any(|never| known.starts_with(never)), "{known}");
        }
        for flag in ["--disable-web-security", "--test-type", "--disable-features=IsolateOrigins,site-per-process", "--no-sandbox", "--enable-automation", "--user-data-dir=/tmp/other", "--lang=", "--window-size", "--disable-blink-features=Other"] {
            assert!(!allowed(flag) || flag.starts_with("--user-data-dir="), "{flag}");
        }
        for url in [
            "--remote-debugging-port=9222",
            "--remote-allow-origins=*",
            "--load-extension=/tmp/x",
            "-x",
            "file:///etc/passwd",
            "chrome://settings",
            "javascript:alert(1)",
            "data:text/html,hi",
            "",
        ] {
            assert!(arguments(&launch(&display, Mode::Undriven, Some(url))).is_err(), "{url}");
        }
        assert_eq!(checked_url("HTTPS://Example.com").unwrap(), "https://example.com/");
    }

    /// A Mac's headless Chrome keeps its pipe in both modes (the runner
    /// shows the page and takes the person's input over it), hides
    /// webdriver in both, renders on the Mac's own graphics, and still
    /// opens only the page the person asked for.
    #[test]
    fn a_headless_chrome_is_always_piped_on_the_macs_own_graphics() {
        let strings = |launch: &Launch<'_>| -> Vec<String> { arguments(launch).unwrap().iter().map(|argument| argument.to_string_lossy().into_owned()).collect() };
        let driven = strings(&headless(Mode::Driven, Some("https://example.com/")));
        let undriven = strings(&headless(Mode::Undriven, Some("https://example.com/")));
        for every in [&driven, &undriven] {
            for flag in ["--remote-debugging-pipe", AUTOMATION_HIDDEN, HEADLESS, MOCK_KEYCHAIN, NO_PROMPTS] {
                assert!(every.contains(&flag.to_owned()), "{flag}");
            }
            for flag in [SPEAKERS, MICROPHONE] {
                assert!(!every.contains(&flag.to_owned()), "{flag}");
            }
            for flag in every.iter().take_while(|argument| *argument != "--") {
                assert!(allowed(flag), "{flag}");
            }
        }
        assert_eq!(&driven[driven.len() - 2..], ["--", "about:blank"]);
        assert_eq!(&undriven[undriven.len() - 2..], ["--", "https://example.com/"]);
        for every in [&driven, &undriven] {
            let agents: Vec<&String> = every.iter().filter(|flag| flag.starts_with("--user-agent=")).collect();
            assert_eq!(
                agents,
                ["--user-agent=Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36"],
                "a windowed Chrome's, never HeadlessChrome"
            );
        }
        let unknown = Launch { version: "", ..headless(Mode::Driven, None) };
        assert!(arguments(&unknown).is_err(), "no user agent it can't vouch for");
        // A screen's Chrome is neither.
        let display = Display { number: 10, cookie_path: PathBuf::from("/tmp/x/Xauthority"), cookie: [0; 16] };
        let screen = strings(&launch(&display, Mode::Driven, None));
        assert!(!screen.contains(&HEADLESS.to_owned()) && !screen.contains(&MOCK_KEYCHAIN.to_owned()));
        assert!(!screen.iter().any(|flag| flag.starts_with("--user-agent=")), "a windowed Chrome keeps its own");
    }

    /// A Mac's headless Chrome shows pages the person's display as its
    /// screen, its size and work area in pixels as `--screen-info` takes
    /// them, and puts its window at the work area's corner rather than over
    /// the menu bar; without a display, Chrome's own; a Linux screen is
    /// the window's own.
    #[test]
    fn a_headless_chrome_shows_pages_the_persons_display() {
        let strings = |launch: &Launch<'_>| -> Vec<String> { arguments(launch).unwrap().iter().map(|argument| argument.to_string_lossy().into_owned()).collect() };
        let screen = Screen { width: 1512, height: 982, scale: 2, work_top: 37, work_left: 0, work_bottom: 75, work_right: 0, color_depth: 30, p3: true, internal: true };
        let person = Person { screen: Some(screen), ..Person::default() };
        let laptop = strings(&Launch { person: &person, width: 1512, height: 870, ..headless(Mode::Driven, None) });
        assert!(
            laptop.contains(&"--screen-info={3024x1964 devicePixelRatio=2 colorDepth=30 isInternal=true workAreaTop=74 workAreaLeft=0 workAreaBottom=150 workAreaRight=0}".to_owned()),
            "{laptop:?}"
        );
        assert!(laptop.contains(&"--window-position=0,37".to_owned()) && laptop.contains(&"--window-size=1512,870".to_owned()), "{laptop:?}");
        for flag in laptop.iter().take_while(|argument| *argument != "--") {
            assert!(allowed(flag), "{flag}");
        }
        let unknown = strings(&headless(Mode::Driven, None));
        assert!(unknown.contains(&"--window-position=0,0".to_owned()) && !unknown.iter().any(|flag| flag.starts_with("--screen-info=")));
        let display = Display { number: 10, cookie_path: PathBuf::from("/tmp/x/Xauthority"), cookie: [0; 16] };
        let linux = strings(&Launch { display: Some(&display), ..Launch { person: &person, ..headless(Mode::Driven, None) } });
        assert!(linux.contains(&"--window-position=0,0".to_owned()) && !linux.iter().any(|flag| flag.starts_with("--screen-info=")));
    }
}
