//! The files an agent sends through a pipe, as they were read and scanned.
//!
//! An outgoing file is read once, at pipe_send, through no link and only as
//! a regular file with no other name, so the agent can't have factoryd read
//! for it a file it couldn't read itself. Those bytes are kept here, in
//! Claktory's home and out of every agent's reach, until the message goes:
//! what's scanned, and what the person approves, is what goes.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use crate::home::Home;

/// The bytes of the file at `path`, opened as its folder resolves now
/// (`/tmp` is `/private/tmp`), then through no link in any folder or as the
/// file itself, even one put there after; a regular file with this one
/// name, of at most `most` bytes. Err: why not, for the agent.
pub(crate) fn read_own(path: &Path, most: u64) -> Result<Vec<u8>, String> {
    let resolved = match (path.parent().and_then(|folder| folder.canonicalize().ok()), path.file_name()) {
        (Some(folder), Some(name)) => folder.join(name),
        _ => path.to_path_buf(),
    };
    let file = crate::vault::import::open_walked(&resolved).map_err(|error| {
        if linked(&error) {
            format!("{} is a symbolic link, or is in a linked folder: send the file itself.", path.display())
        } else {
            format!("Can't read {}: {error}", path.display())
        }
    })?;
    if crate::sandbox::is_a_key(&file) {
        return Err(format!("{} is one of Claktory's keys: no agent reads it.", path.display()));
    }
    let meta = file.metadata().map_err(|error| format!("Can't read {}: {error}", path.display()))?;
    if !meta.file_type().is_file() {
        return Err(format!("{} isn't a file.", path.display()));
    }
    let (_, _, links) = crate::vault::import::identity(&file, &meta).map_err(|error| format!("Can't read {}: {error}", path.display()))?;
    if links != 1 {
        return Err(format!(
            "{} has other names on this computer (hard links): copy it to a file of its own and send that.",
            path.display()
        ));
    }
    if meta.len() > most {
        return Err(too_big(path));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    (&file).take(most + 1).read_to_end(&mut bytes).map_err(|error| format!("Can't read {}: {error}", path.display()))?;
    if bytes.len() as u64 > most {
        return Err(too_big(path));
    }
    Ok(bytes)
}

/// Opening failed because a name on the way is a link (O_NOFOLLOW's ELOOP).
#[cfg(unix)]
fn linked(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(libc::ELOOP)
}

#[cfg(not(unix))]
fn linked(_error: &std::io::Error) -> bool {
    false
}

fn too_big(path: &Path) -> String {
    format!("{} is bigger than a pipe takes (10 MB).", path.display())
}

/// Where message `msg_id`'s files wait on pipe `pipe`.
fn dir(home: &Home, pipe: &str, msg_id: &str) -> Option<PathBuf> {
    let plain = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    (plain(pipe) && plain(msg_id)).then(|| home.root().join("pipes").join("out").join(pipe).join(msg_id))
}

/// Keeps `contents`, in order, as message `msg_id`'s files.
pub(crate) fn keep(home: &Home, pipe: &str, msg_id: &str, contents: &[Vec<u8>]) -> Result<(), String> {
    if contents.is_empty() {
        return Ok(());
    }
    let dir = dir(home, pipe, msg_id).ok_or("Couldn't keep the files.")?;
    crate::remote::private_dir(&dir).map_err(|error| format!("Couldn't keep the files: {error}"))?;
    for (index, bytes) in contents.iter().enumerate() {
        crate::remote::write_private(&dir.join(index.to_string()), bytes).map_err(|error| format!("Couldn't keep the files: {error}"))?;
    }
    Ok(())
}

/// Message `msg_id`'s `count` files as kept, if they were.
pub(crate) fn kept(home: &Home, pipe: &str, msg_id: &str, count: usize) -> Option<Vec<Vec<u8>>> {
    let dir = dir(home, pipe, msg_id)?;
    (0..count).map(|index| std::fs::read(dir.join(index.to_string())).ok()).collect()
}

/// Message `msg_id`'s kept files go: it was sent, refused or discarded.
pub(crate) fn forget(home: &Home, pipe: &str, msg_id: &str) {
    if let Some(dir) = dir(home, pipe, msg_id) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// At start: the files of messages that no longer wait for the person go
/// (sent, refused or discarded while Claktory stopped, or their pipe gone).
pub(crate) fn prune(home: &Home, waiting: impl Fn(&str, &str) -> bool) {
    let root = home.root().join("pipes").join("out");
    for pipe in std::fs::read_dir(&root).into_iter().flatten().flatten() {
        let pipe_name = pipe.file_name().to_string_lossy().into_owned();
        for message in std::fs::read_dir(pipe.path()).into_iter().flatten().flatten() {
            if !waiting(&pipe_name, &message.file_name().to_string_lossy()) {
                let _ = std::fs::remove_dir_all(message.path());
            }
        }
        let _ = std::fs::remove_dir(pipe.path());
    }
}
