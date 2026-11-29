//! The browser users: one hidden macOS user for each person on this Mac
//! who sets the browser up, `claktory-browser-<their uid>`, with a group of
//! its own (never staff), no shell, no password and its home at
//! `MAC_HOMES/<their uid>` (0700, its own), so one person's browser never
//! reads another's. Each person's home folder denies their browser user
//! listing or going through it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::super::MAC_HOMES;

/// The ids a browser user may take: the hidden range, below 500, past
/// what macOS's own services use most.
const IDS: std::ops::RangeInclusive<u32> = 440..=499;

/// What the person's home denies their browser user.
const DENIED: &str = "deny list,search,readattr,readextattr,readsecurity";

/// The browser user of the person with `person`'s uid.
pub(crate) fn name(person: u32) -> String {
    format!("claktory-browser-{person}")
}

/// Its home.
pub(crate) fn home(person: u32) -> PathBuf {
    Path::new(MAC_HOMES).join(person.to_string())
}

/// The browser users there are now: (their person's uid, their own uid).
pub(crate) fn all() -> Vec<(u32, u32)> {
    parse_users(&dscl(&[".", "-list", "/Users", "UniqueID"]).unwrap_or_default())
}

/// The uid of `person`'s browser user, if there is one.
pub(crate) fn of(person: u32) -> Option<u32> {
    all().into_iter().find(|(whose, _)| *whose == person).map(|(_, uid)| uid)
}

fn parse_users(listed: &str) -> Vec<(u32, u32)> {
    listed
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let (name, uid) = (words.next()?, words.next()?.parse::<u32>().ok()?);
            let person = name.strip_prefix("claktory-browser-")?.parse::<u32>().ok()?;
            Some((person, uid))
        })
        .collect()
}

/// The lowest id free as both a uid and a gid.
fn free_id() -> Result<u32, String> {
    let taken = |listed: String| -> Vec<u32> { listed.lines().filter_map(|line| line.split_whitespace().nth(1)?.parse().ok()).collect() };
    let users = taken(dscl(&[".", "-list", "/Users", "UniqueID"])?);
    let groups = taken(dscl(&[".", "-list", "/Groups", "PrimaryGroupID"])?);
    IDS.clone().find(|id| !users.contains(id) && !groups.contains(id)).ok_or_else(|| "no id is free for the browser's hidden user".to_owned())
}

/// Makes `person`'s browser user, its group and home, and denies it their
/// home folder; what's there already is kept. Its uid.
pub(crate) fn make(person: u32, person_home: &Path) -> Result<u32, String> {
    let name = name(person);
    let uid = match of(person) {
        Some(uid) => uid,
        None => {
            let id = free_id()?;
            let group = format!("/Groups/{name}");
            let user = format!("/Users/{name}");
            let id_text = id.to_string();
            let home = home(person);
            let home_text = home.to_string_lossy().into_owned();
            for step in [
                vec![".", "-create", &group],
                vec![".", "-create", &group, "PrimaryGroupID", &id_text],
                vec![".", "-create", &group, "RealName", "Claktory Browser"],
                vec![".", "-create", &group, "Password", "*"],
                vec![".", "-create", &user],
                vec![".", "-create", &user, "UniqueID", &id_text],
                vec![".", "-create", &user, "PrimaryGroupID", &id_text],
                vec![".", "-create", &user, "UserShell", "/usr/bin/false"],
                vec![".", "-create", &user, "NFSHomeDirectory", &home_text],
                vec![".", "-create", &user, "RealName", "Claktory Browser"],
                vec![".", "-create", &user, "IsHidden", "1"],
                vec![".", "-create", &user, "Password", "*"],
            ] {
                dscl(&step)?;
            }
            id
        }
    };
    folders(person, uid)?;
    deny(&name, person_home)?;
    Ok(uid)
}

/// MAC_HOMES (root's, 0755) and the user's home in it with its folders
/// (its own, 0700).
fn folders(person: u32, uid: u32) -> Result<(), String> {
    let made = |error: std::io::Error| format!("couldn't make the browser's home: {error}");
    super::owned_folder(Path::new(MAC_HOMES), (0, 0), 0o755).map_err(made)?;
    let home = home(person);
    for folder in [home.clone(), home.join("profiles"), home.join("tmp")] {
        super::owned_folder(&folder, (uid, uid), 0o700).map_err(made)?;
    }
    Ok(())
}

/// The person's home denies their browser user listing it or going
/// through it, once.
fn deny(name: &str, person_home: &Path) -> Result<(), String> {
    let entry = format!("{name} {DENIED}");
    let listed = Command::new("/bin/ls").arg("-led").arg(person_home).env_clear().stderr(Stdio::null()).output();
    let listed = listed.map(|said| String::from_utf8_lossy(&said.stdout).into_owned()).unwrap_or_default();
    if listed.lines().any(|line| line.contains(&format!("user:{name} deny"))) {
        return Ok(());
    }
    let added = Command::new("/bin/chmod").arg("+a").arg(&entry).arg(person_home).env_clear().stderr(Stdio::piped()).output();
    match added {
        Ok(said) if said.status.success() => Ok(()),
        Ok(said) => Err(format!("couldn't keep the browser out of your home folder: {}", String::from_utf8_lossy(&said.stderr).trim())),
        Err(error) => Err(format!("couldn't keep the browser out of your home folder: {error}")),
    }
}

/// Removes `person`'s browser user: its processes ended, the deny taken
/// off their home, the user, its group and its home deleted. What it
/// couldn't remove, said.
pub(crate) fn remove(person: u32, person_home: &Path) -> Result<(), String> {
    let name = name(person);
    if let Some(uid) = of(person) {
        let _ = Command::new("/usr/bin/pkill").args(["-KILL", "-u", &uid.to_string()]).env_clear().status();
    }
    let _ = Command::new("/bin/chmod").arg("-a").arg(format!("{name} {DENIED}")).arg(person_home).env_clear().stderr(Stdio::null()).status();
    let mut left = Vec::new();
    for record in [format!("/Users/{name}"), format!("/Groups/{name}")] {
        if dscl(&[".", "-read", &record]).is_ok() && dscl(&[".", "-delete", &record]).is_err() {
            left.push(record);
        }
    }
    let home = home(person);
    if home.exists() && std::fs::remove_dir_all(&home).is_err() {
        left.push(home.display().to_string());
    }
    if left.is_empty() { Ok(()) } else { Err(format!("couldn't remove {}", left.join(", "))) }
}

fn dscl(arguments: &[&str]) -> Result<String, String> {
    let said = Command::new("/usr/bin/dscl").args(arguments).env_clear().stderr(Stdio::piped()).output().map_err(|error| format!("couldn't run dscl: {error}"))?;
    if !said.status.success() {
        return Err(format!("dscl {}: {}", arguments.get(1).unwrap_or(&""), String::from_utf8_lossy(&said.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&said.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_browser_users_are_read_with_their_persons_uid() {
        let listed = "_oahd 441\nclaktory-browser-501 451\nmatt 501\nclaktory-browser-502 452\nclaktory-browser-x 453\nclaktory-browserX 454\n";
        assert_eq!(parse_users(listed), vec![(501, 451), (502, 452)]);
        assert_eq!(name(501), "claktory-browser-501");
        assert_eq!(home(501), Path::new("/private/var/claktory-browser/501"));
    }
}
