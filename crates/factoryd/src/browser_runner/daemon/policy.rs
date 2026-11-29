//! Chrome's policy for a browser user: the runner's own policy
//! (`chrome::mac_policy`), written as that user's managed preferences, root's,
//! which CFPreferences reads as forced and only root can write. The
//! person's own Chrome never reads it: it's for the browser user alone.

use std::path::{Path, PathBuf};

/// Where macOS keeps each user's managed preferences.
const MANAGED: &str = "/Library/Managed Preferences";

/// The policy's file for the browser user `name`.
pub(crate) fn file(name: &str) -> PathBuf {
    Path::new(MANAGED).join(name).join("com.google.Chrome.plist")
}

/// Writes the policy for `name`: its folders root's and 0755 before
/// anything is written in them, the file root's and 0644, new beside and
/// renamed over, so Chrome never reads half of it.
pub(crate) fn write(name: &str) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("couldn't write Chrome's settings: {error}");
    let path = file(name);
    let folder = path.parent().unwrap_or(Path::new(MANAGED));
    for each in [Path::new(MANAGED), folder] {
        super::owned_folder(each, (0, 0), 0o755).map_err(failed)?;
    }
    let staged = path.with_extension("new");
    let _ = std::fs::remove_file(&staged);
    super::new_root_file(&staged, plist()?.as_bytes(), 0o644).map_err(failed)?;
    std::fs::rename(&staged, &path).map_err(failed)
}

/// Removes `name`'s policy folder.
pub(crate) fn remove(name: &str) -> Result<(), String> {
    let folder = Path::new(MANAGED).join(name);
    match std::fs::remove_dir_all(&folder) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(format!("couldn't remove Chrome's settings: {error}")),
        _ => Ok(()),
    }
}

/// The policy as a property list.
fn plist() -> Result<String, String> {
    let policy = super::super::chrome::mac_policy();
    let mut text = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n",
    );
    for (key, value) in &policy {
        text.push_str(&format!("  <key>{}</key>\n  {}\n", escaped(key), value_xml(value)?));
    }
    text.push_str("</dict>\n</plist>\n");
    Ok(text)
}

fn value_xml(value: &serde_json::Value) -> Result<String, String> {
    Ok(match value {
        serde_json::Value::Bool(true) => "<true/>".to_owned(),
        serde_json::Value::Bool(false) => "<false/>".to_owned(),
        serde_json::Value::Number(number) => format!("<integer>{}</integer>", number.as_i64().ok_or("a policy number isn't whole")?),
        serde_json::Value::String(text) => format!("<string>{}</string>", escaped(text)),
        serde_json::Value::Array(items) => format!("<array>{}</array>", items.iter().map(value_xml).collect::<Result<Vec<_>, _>>()?.join("")),
        _ => return Err("a policy value isn't one a plist takes here".to_owned()),
    })
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The plist macOS reads back holds every key of the runner's policy,
    /// with its value, as the runner checks it before each start.
    #[test]
    fn the_policy_is_written_as_a_plist_macos_reads_back_whole() {
        let dir = std::env::temp_dir().join(format!("claktory-policy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("com.google.Chrome.plist");
        std::fs::write(&file, plist().unwrap()).unwrap();
        let read = std::process::Command::new("/usr/bin/plutil").args(["-convert", "json", "-o", "-"]).arg(&file).output().unwrap();
        assert!(read.status.success(), "{}", String::from_utf8_lossy(&read.stderr));
        let read: serde_json::Value = serde_json::from_slice(&read.stdout).unwrap();
        let wanted = serde_json::Value::Object(super::super::super::chrome::mac_policy());
        assert_eq!(read, wanted);
        assert_eq!(read["BuiltInDnsClientEnabled"], false, "names resolve through the system, not Chrome's own DNS");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(super::file("claktory-browser-501"), Path::new("/Library/Managed Preferences/claktory-browser-501/com.google.Chrome.plist"));
    }
}
