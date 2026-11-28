//! The sites each browser profile held cookies for when last read, in
//! `<home>/browser-sites.json` (this user's only, written whole), so they're
//! known while its browser is closed and across restarts: written whenever
//! the host reads them, and an agent's entry goes once its data is
//! deleted (the person's own reads as none then). A profile started but
//! never read holds `UNKNOWN`, as does one listed in `super::profiles`
//! without an entry, the person's own without one (it may be from before
//! this file), or either file that doesn't read: whoever asks takes it as
//! a sign-in.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

const FILE: &str = "browser-sites.json";

/// Its sites aren't known: it may be signed in anywhere.
pub(crate) const UNKNOWN: &str = "unknown";

/// The person's own browser's key (its agent is empty).
const PERSONS: &str = "";

/// One read, change and write at a time.
static WRITING: Mutex<()> = Mutex::new(());

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    /// By agent; the person's own browser under "".
    #[serde(default)]
    profiles: BTreeMap<String, Vec<String>>,
}

fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

/// What the file holds; Err when it's there and doesn't read.
fn read(home: &Path) -> Result<Saved, ()> {
    match std::fs::read(path(home)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| tracing::warn!(%error, "the sites of agents' browsers didn't read")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Saved::default()),
        Err(error) => {
            tracing::warn!(%error, "the sites of agents' browsers couldn't be read");
            Err(())
        }
    }
}

fn change(home: &Path, edit: impl FnOnce(&mut BTreeMap<String, Vec<String>>) -> bool) {
    let _writing = crate::locking::lock(&WRITING);
    // One that doesn't read is written afresh: what it held is lost, so
    // every browser reads as unknown until it's read again (the agents'
    // by their listing, the person's own by its entry).
    let mut saved = read(home).unwrap_or_else(|()| {
        let mut saved = Saved::default();
        saved.profiles.insert(PERSONS.to_owned(), vec![UNKNOWN.to_owned()]);
        saved
    });
    if !edit(&mut saved.profiles) {
        return;
    }
    let written = if saved.profiles.is_empty() {
        match std::fs::remove_file(path(home)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    } else {
        let text = serde_json::to_vec_pretty(&saved).unwrap_or_default();
        crate::remote::write_private(&path(home), &text)
    };
    if let Err(error) = written {
        tracing::warn!(%error, "the sites of agents' browsers weren't kept");
    }
}

/// `agent`'s browser starts: its sites are unknown until read, unless
/// they were read before. The person's own is never read, so it's unknown
/// from each start until its data is deleted.
pub(crate) fn started(home: &Path, agent: &str) {
    let unknown = vec![UNKNOWN.to_owned()];
    change(home, |profiles| match agent.is_empty() {
        true => profiles.insert(PERSONS.to_owned(), unknown.clone()).as_ref() != Some(&unknown),
        false if profiles.contains_key(agent) => false,
        false => profiles.insert(agent.to_owned(), unknown.clone()).is_none(),
    });
}

/// `agent`'s browser's sites as just read; None when the read didn't say.
pub(crate) fn read_now(home: &Path, agent: &str, sites: Option<&[String]>) {
    let now = sites.map_or_else(|| vec![UNKNOWN.to_owned()], <[String]>::to_vec);
    change(home, |profiles| profiles.insert(key(agent), now.clone()).as_ref() != Some(&now));
}

/// `agent`'s browser's data was deleted: nothing of it is kept. The
/// person's own is kept as signed in nowhere, since a missing entry may
/// be one from before this file.
pub(crate) fn deleted(home: &Path, agent: &str) {
    change(home, |profiles| match agent.is_empty() {
        true => profiles.insert(PERSONS.to_owned(), Vec::new()).is_none_or(|was| !was.is_empty()),
        false => profiles.remove(&key(agent)).is_some(),
    });
}

fn key(agent: &str) -> String {
    if agent.is_empty() { PERSONS.to_owned() } else { agent.to_owned() }
}

/// The sites every kept profile, the agents' and the person's own, held
/// cookies for when last read, each once, sorted; `UNKNOWN` among them when
/// any profile's aren't known.
pub(crate) fn kept_sites(home: &Path) -> Vec<String> {
    let Ok(saved) = read(home) else { return vec![UNKNOWN.to_owned()] };
    let mut sites: Vec<String> = saved.profiles.values().flatten().cloned().collect();
    let unlisted = super::profiles::listed(home).is_none_or(|agents| agents.iter().any(|agent| !saved.profiles.contains_key(agent)));
    if unlisted || !saved.profiles.contains_key(PERSONS) {
        sites.push(UNKNOWN.to_owned());
    }
    sites.sort();
    sites.dedup();
    sites
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profiles_sites_are_kept_until_its_data_goes_and_unknown_until_read() {
        let home = std::env::temp_dir().join(format!("claktory-browser-sites-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        // The person's own browser may be from before this file.
        assert_eq!(kept_sites(&home), [UNKNOWN]);
        deleted(&home, "");
        assert!(kept_sites(&home).is_empty(), "its data deleted, it's signed in nowhere");
        started(&home, "");
        assert_eq!(kept_sites(&home), [UNKNOWN], "the person may sign in anywhere once it starts");
        deleted(&home, "");

        // Started, not read yet: anything.
        started(&home, "yukako");
        assert_eq!(kept_sites(&home), [UNKNOWN]);
        read_now(&home, "yukako", Some(&["linkedin.com".to_owned()]));
        started(&home, "yukako");
        assert_eq!(kept_sites(&home), ["linkedin.com"], "a start doesn't forget what was read");
        // The person's own, and a read that didn't say.
        read_now(&home, "", Some(&["github.com".to_owned()]));
        read_now(&home, "koichi", None);
        assert_eq!(kept_sites(&home), ["github.com", "linkedin.com", UNKNOWN]);
        deleted(&home, "koichi");
        assert_eq!(kept_sites(&home), ["github.com", "linkedin.com"]);

        // A profile listed without an entry, or a list that doesn't read.
        super::super::profiles::add(&home, "josuke").unwrap();
        assert_eq!(kept_sites(&home), ["github.com", "linkedin.com", UNKNOWN]);
        super::super::profiles::remove(&home, "josuke").unwrap();
        std::fs::write(home.join("browser-profiles.json"), "{").unwrap();
        assert_eq!(kept_sites(&home), ["github.com", "linkedin.com", UNKNOWN]);
        std::fs::remove_file(home.join("browser-profiles.json")).unwrap();

        // A file that doesn't read, and one written afresh after it: the
        // person's own is unknown until read again.
        std::fs::write(path(&home), "{").unwrap();
        assert_eq!(kept_sites(&home), [UNKNOWN]);
        read_now(&home, "yukako", Some(&[]));
        assert_eq!(kept_sites(&home), [UNKNOWN]);
        deleted(&home, "");
        assert!(kept_sites(&home).is_empty());
        std::fs::remove_dir_all(&home).unwrap();
    }
}
