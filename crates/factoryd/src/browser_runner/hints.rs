//! What a headless Chrome on a Mac tells pages about itself, made the same
//! as a windowed Chrome's on this Mac. Headless, Chrome changes one thing:
//! its user agent names it HeadlessChrome. Replacing the user agent with
//! `--user-agent` empties its client hints (`getHighEntropyValues`), which a
//! real Chrome always fills, so the runner sets both over DevTools on every
//! page and worker instead (`cast`): the user agent with "Headless" taken
//! out, and the client hints Chrome itself makes, by the same rules
//! (Chromium's `embedder_support::GetUserAgentMetadata`), from its own
//! version and this Mac's.

use serde_json::{Value, json};

use super::wire::Screen;

/// The characters and versions Chrome's made-up brand is drawn from.
const GREASE_CHARS: [&str; 11] = [" ", "(", ":", "-", ".", "/", ")", ";", "=", "?", "_"];
const GREASE_VERSIONS: [&str; 3] = ["8", "99", "24"];
/// The orders three brands are shuffled into.
const ORDERS: [[usize; 3]; 6] = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];

/// The parameters of `Emulation.setUserAgentOverride` (and
/// `Network.setUserAgentOverride`, for workers) for a headless Chrome of
/// `version` ("158.0.8127.37") on this Mac; None when the version doesn't
/// read.
pub(crate) fn user_agent_override(version: &str) -> Option<Value> {
    let os = os_version()?;
    let architecture = if cfg!(target_arch = "x86_64") { "x86" } else { "arm" };
    override_for(version, &os, architecture)
}

fn override_for(version: &str, os: &str, architecture: &str) -> Option<Value> {
    let major = major(version)?;
    let user_agent = format!("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36");
    let metadata = json!({
        "brands": brands(major, &major.to_string(), false),
        "fullVersionList": brands(major, version, true),
        "fullVersion": version,
        "platform": "macOS",
        "platformVersion": os,
        "architecture": architecture,
        "model": "",
        "mobile": false,
        "bitness": "64",
        "wow64": false,
        "formFactors": ["Desktop"],
    });
    Some(json!({"userAgent": user_agent, "userAgentMetadata": metadata}))
}

/// `Emulation.setEmulatedMedia`'s parameters for what a page reads of the
/// person's display beyond its screen (`--screen-info` gives the rest):
/// the P3 gamut, when it shows it. None when there's nothing to set.
pub(crate) fn media(screen: Option<&Screen>) -> Option<Value> {
    screen.filter(|screen| screen.p3).map(|_| json!({"features": [{"name": "color-gamut", "value": "p3"}]}))
}

/// The major version of `version`, if it reads as Chrome's.
fn major(version: &str) -> Option<u32> {
    let mut parts = version.split('.');
    let major = parts.next().filter(|major| !major.is_empty() && major.len() <= 4 && major.bytes().all(|byte| byte.is_ascii_digit()))?;
    if parts.count() != 3 || version.len() > 32 || !version.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.') {
        return None;
    }
    major.parse().ok()
}

/// Chrome's brand list for major version `seed`: its made-up brand,
/// Chromium and Google Chrome, each at `version` (the made-up one at its
/// own), in the order the version picks.
fn brands(seed: u32, version: &str, full: bool) -> Value {
    let seed = seed as usize;
    let grease = format!("Not{}A{}Brand", GREASE_CHARS[seed % GREASE_CHARS.len()], GREASE_CHARS[(seed + 1) % GREASE_CHARS.len()]);
    let grease_version = GREASE_VERSIONS[seed % GREASE_VERSIONS.len()];
    let grease_version = if full { format!("{grease_version}.0.0.0") } else { grease_version.to_owned() };
    let listed = [(grease, grease_version), ("Chromium".to_owned(), version.to_owned()), ("Google Chrome".to_owned(), version.to_owned())];
    let order = ORDERS[seed % ORDERS.len()];
    let mut shuffled = vec![Value::Null; listed.len()];
    for (at, (brand, version)) in order.iter().zip(listed) {
        shuffled[*at] = json!({"brand": brand, "version": version});
    }
    Value::Array(shuffled)
}

/// This Mac's version as Chrome gives it, "major.minor.bugfix".
fn os_version() -> Option<String> {
    let mut buffer = [0u8; 64];
    let mut length = buffer.len();
    // SAFETY: the name is a NUL-terminated string, and sysctlbyname writes
    // at most `length` bytes into `buffer`, saying how many in `length`.
    let read = unsafe { libc::sysctlbyname(c"kern.osproductversion".as_ptr(), buffer.as_mut_ptr().cast(), &mut length, std::ptr::null_mut(), 0) };
    if read != 0 {
        return None;
    }
    let said = std::str::from_utf8(&buffer[..length]).ok()?.trim_end_matches('\0');
    three_part(said)
}

/// `version` ("15.3", "27.2.1") as major.minor.bugfix, zeros added.
fn three_part(version: &str) -> Option<String> {
    let parts: Vec<u32> = version.split('.').map(|part| part.parse().ok()).collect::<Option<_>>()?;
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let part = |at: usize| parts.get(at).copied().unwrap_or(0);
    Some(format!("{}.{}.{}", part(0), part(1), part(2)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chrome_158_on_a_mac_says_what_a_windowed_chrome_158_says() {
        let made = override_for("158.0.8127.37", "27.2.1", "arm").expect("it reads");
        assert_eq!(
            made["userAgent"],
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36"
        );
        let metadata = &made["userAgentMetadata"];
        assert_eq!(
            metadata["brands"],
            json!([{"brand": "Chromium", "version": "158"}, {"brand": "Not.A/Brand", "version": "24"}, {"brand": "Google Chrome", "version": "158"}])
        );
        assert_eq!(
            metadata["fullVersionList"],
            json!([
                {"brand": "Chromium", "version": "158.0.8127.37"},
                {"brand": "Not.A/Brand", "version": "24.0.0.0"},
                {"brand": "Google Chrome", "version": "158.0.8127.37"}
            ])
        );
        assert_eq!((metadata["platform"].as_str(), metadata["platformVersion"].as_str()), (Some("macOS"), Some("27.2.1")));
        assert_eq!((metadata["architecture"].as_str(), metadata["bitness"].as_str()), (Some("arm"), Some("64")));
        assert_eq!(metadata["formFactors"], json!(["Desktop"]));
    }

    #[test]
    fn each_major_version_shuffles_its_brands_as_chrome_sent_them() {
        let said = |major: u32| -> Vec<(String, String)> {
            let listed = brands(major, &major.to_string(), false);
            listed.as_array().unwrap().iter().map(|brand| (brand["brand"].as_str().unwrap().to_owned(), brand["version"].as_str().unwrap().to_owned())).collect()
        };
        let pair = |brand: &str, version: &str| (brand.to_owned(), version.to_owned());
        assert_eq!(said(120), [pair("Not_A Brand", "8"), pair("Chromium", "120"), pair("Google Chrome", "120")]);
        assert_eq!(said(124), [pair("Chromium", "124"), pair("Google Chrome", "124"), pair("Not-A.Brand", "99")]);
    }

    #[test]
    fn a_version_that_doesnt_read_as_chromes_makes_nothing() {
        for version in ["", "158", "158.0.8127", "chrome 158.0.8127.37", "158.0.8127.37.1"] {
            assert!(override_for(version, "15.3.0", "arm").is_none(), "{version:?}");
        }
        assert_eq!(three_part("15.3").as_deref(), Some("15.3.0"));
        assert_eq!(three_part("27"), Some("27.0.0".to_owned()));
        assert_eq!(three_part("15.x"), None);
    }

    #[test]
    fn this_mac_has_a_version() {
        assert!(os_version().is_some_and(|version| version.split('.').count() == 3));
    }
}
