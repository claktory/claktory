//! The files of an agent on another computer, as the person sees them:
//! read for a viewer (ReadFile with a computer), the paths it names
//! (ResolveAgentPaths), what a review card's file holds, and the files the
//! person attaches to its messages, copied there; and the change the person
//! accepts in a comment's suggestion, written there.
//!
//! The worker reads only plain files in its agents' areas (`AREAS`): it
//! checks the file it opened, not the path it was given, so a link swapped
//! in meanwhile, or a second link to its key, reads nothing. Home takes what
//! comes back as the worker's word: bytes checked against their hash and
//! the sizes asked for, text cleaned, never written to its own disk.

use std::fs::{File, Metadata};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use factory_agent::own_files::OwnFolder;
use factory_protocol::v1;
use iroh::endpoint::{RecvStream, SendStream};
use prost::Message as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::wire;
use crate::factory::Factory;
use crate::locking::lock;

/// The worker's folders the person may read from: its agents' own.
pub(super) const AREAS: [&str; 5] = ["workspace", "projects", "folders", "trees", "agents"];

/// Text is read up to 2 MB, images up to 20 MB, and ranges 8 MB at a time
/// (`viewer::read_file`); files over 2 GB aren't hashed.
const DATA_MOST: u64 = 20_000_000;
const RANGE_MOST: u64 = 8 * 1024 * 1024;
const HASH_MOST: u64 = 2 * 1024 * 1024 * 1024;
/// The most of an attachment copied there.
const PUT_MOST: u64 = 4 * 1024 * 1024 * 1024;

/// The most a file there is written with: a text file comments are left on
/// (2 MB) with a suggested change in it.
pub(crate) const WRITE_MOST: usize = 4_000_000;

/// How long home waits for a read, and for anything else.
const READ_WITHIN: Duration = Duration::from_secs(60);
/// …and for a read that may make a sound file's waveform or copy, or a
/// video's still, there.
const SOUND_WITHIN: Duration = Duration::from_secs(12 * 60);
const ASK_WITHIN: Duration = Duration::from_secs(15);

/// The most rows of a checkout's listing taken from a worker.
const ROWS_MOST: usize = 20_000;
/// How long the explorer waits for a worker's listing.
const LIST_WITHIN: Duration = Duration::from_secs(5);

/// A row of a checkout's listing there (`v1::FileEntry`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Row {
    pub path: String,
    pub name: String,
    pub depth: u32,
    pub is_dir: bool,
    pub expanded: bool,
    pub hidden: bool,
}

/// A checkout's listing there, or why it can't be read.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Listing {
    pub rows: Vec<Row>,
    pub error: String,
}

/// ReadFile there: what of `v1::ReadFile` a worker reads with.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct FileRead {
    pub path: String,
    pub max_bytes: u64,
    pub offset: u64,
    pub expected_sha256: String,
    pub unless_sha256: String,
    /// A sound file's copy that plays everywhere, and its waveform
    /// (ReadFile.playable and waveform); left out by homes from before them.
    #[serde(default)]
    pub playable: bool,
    #[serde(default)]
    pub waveform: bool,
    /// A video's still, fitting this screen (ReadFile.still and
    /// preview_width/height); left out by homes from before it.
    #[serde(default)]
    pub still: bool,
    #[serde(default)]
    pub preview_width: u32,
    #[serde(default)]
    pub preview_height: u32,
}

// Worker.

/// Whether `real`, a path with every link resolved, is in an agent's area
/// of the worker's folder `dir`.
fn within(dir: &Path, real: &Path) -> bool {
    AREAS.iter().any(|area| real.starts_with(dir.join(area)))
}

/// Opens `path` there for reading, only when what it opened is a plain
/// file, linked once, in an agent's area.
pub(super) fn open(dir: &Path, path: &Path) -> Result<(File, Metadata), String> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let file = options.open(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => format!("No such file: {}", path.display()),
        #[cfg(unix)]
        _ if error.raw_os_error() == Some(libc::ELOOP) => {
            format!("{} is a link to another file, so Claktory doesn't read it.", path.display())
        }
        _ => format!("Can't read {}: {}", path.display(), crate::extensions::viewer::plain(&error)),
    })?;
    let outside = || format!("{} isn't in a folder of this computer's agents, so Claktory doesn't read it.", path.display());
    let real = real_path(&file).ok_or_else(outside)?;
    if !within(dir, &real) {
        return Err(outside());
    }
    let metadata = file.metadata().map_err(|error| format!("Can't read {}: {error}", path.display()))?;
    if metadata.is_dir() {
        return Err(format!("{} is a folder", path.display()));
    }
    if !metadata.is_file() {
        return Err(format!("{} isn't a file", path.display()));
    }
    if links(&metadata) != 1 {
        return Err(format!("{} has other links to it, so Claktory doesn't read it.", path.display()));
    }
    Ok((file, metadata))
}

#[cfg(unix)]
fn links(metadata: &Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::nlink(metadata)
}

#[cfg(not(unix))]
fn links(_: &Metadata) -> u64 {
    0
}

/// Where the open `file` really is.
#[cfg(target_os = "macos")]
pub(super) fn real_path(file: &File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStringExt;
    let mut buffer = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: F_GETPATH writes at most PATH_MAX bytes, ending with a NUL, into
    // the buffer it's given, of that size.
    let done = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buffer.as_mut_ptr()) };
    if done == -1 {
        return None;
    }
    let end = buffer.iter().position(|byte| *byte == 0)?;
    buffer.truncate(end);
    Some(PathBuf::from(std::ffi::OsString::from_vec(buffer)))
}

/// Where the open `file` really is.
#[cfg(target_os = "linux")]
pub(super) fn real_path(file: &File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn real_path(_: &File) -> Option<PathBuf> {
    None
}

/// Whole files' hashes there, by where they are, size and change time.
type Stamp = (PathBuf, u64, Option<std::time::SystemTime>);
static HASHES: Mutex<Vec<(Stamp, String)>> = Mutex::new(Vec::new());
const HASHES_KEPT: usize = 16;

/// The open file's whole SHA-256, read from it without moving where it
/// reads (so it's the file read, whatever its path is now).
fn whole_sha256(file: &File, metadata: &Metadata) -> std::io::Result<String> {
    if metadata.len() > HASH_MOST {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "over 2 GB"));
    }
    let stamp = real_path(file).map(|real| (real, metadata.len(), metadata.modified().ok()));
    if let Some(stamp) = &stamp
        && let Some((_, sha)) = lock(&HASHES).iter().find(|(kept, _)| kept == stamp)
    {
        return Ok(sha.clone());
    }
    let sha = hashed(file)?;
    if let Some(stamp) = stamp {
        let mut hashes = lock(&HASHES);
        if hashes.len() >= HASHES_KEPT {
            hashes.remove(0);
        }
        hashes.push((stamp, sha.clone()));
    }
    Ok(sha)
}

/// The SHA-256 of what `file` holds now, read whole.
fn hashed(file: &File) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    let mut at = 0u64;
    loop {
        let read = read_at(file, &mut buffer, at)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        at += read as u64;
    }
    Ok(crate::encoding::hex(&hasher.finalize()))
}

#[cfg(unix)]
fn read_at(file: &File, buffer: &mut [u8], at: u64) -> std::io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buffer, at)
}

#[cfg(windows)]
fn read_at(file: &File, buffer: &mut [u8], at: u64) -> std::io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buffer, at)
}

/// ReadFile there, as `viewer::read_requested` and its unchanged check
/// read here, from the file opened.
pub(super) fn read(dir: &Path, request: &FileRead) -> v1::FileContent {
    let named = crate::extensions::viewer::expand(request.path.trim());
    let failed = |error: String| v1::FileContent { path: named.display().to_string(), error, ..v1::FileContent::default() };
    if !named.is_absolute() {
        return failed(format!("{} isn't a full path: start it with / or ~", named.display()));
    }
    let (file, metadata) = match open(dir, &named) {
        Ok(opened) => opened,
        Err(error) => return failed(error),
    };
    let whole = || whole_sha256(&file, &metadata);
    let kept = request.unless_sha256.trim();
    if !kept.is_empty()
        && let Ok(sha) = whole()
        && sha.eq_ignore_ascii_case(kept)
    {
        let Ok(start) = file.try_clone() else { return failed(format!("Can't read {}", named.display())) };
        let start = crate::extensions::viewer::read_open(start, &metadata, &named, 0, 1, None);
        let mut unchanged = v1::FileContent {
            path: start.path,
            mime: start.mime,
            size: start.size,
            modified_ms: start.modified_ms,
            sha256: sha,
            unchanged: true,
            error: start.error,
            ..v1::FileContent::default()
        };
        if request.waveform && unchanged.error.is_empty() && crate::extensions::viewer::is_audio(&unchanged.mime) {
            sound(&file, &metadata, &unchanged.clone(), |source| crate::previews::audio::add_waveform(dir, source, &mut unchanged));
        }
        return unchanged;
    }
    if request.still
        && let Some(content) = still(dir, request, &file, &metadata, &named)
    {
        return content;
    }
    let Ok(reading) = file.try_clone() else { return failed(format!("Can't read {}", named.display())) };
    let mut content = crate::extensions::viewer::read_open(reading, &metadata, &named, request.offset, request.max_bytes, Some(&whole));
    if (request.playable || request.waveform) && content.error.is_empty() && crate::extensions::viewer::is_audio(&content.mime) {
        let ask = crate::previews::audio::Ask {
            playable: request.playable,
            waveform: request.waveform,
            offset: request.offset,
            max_bytes: request.max_bytes,
        };
        let original = content.clone();
        let mut found = None;
        sound(&file, &metadata, &original, |source| found = Some(crate::previews::audio::answer(dir, ask, source, &|| original.clone())));
        content = found.unwrap_or(content);
    }
    let expected = request.expected_sha256.trim();
    if content.error.is_empty() && content.sha256.is_empty() && !kept.is_empty() {
        content.sha256 = whole().unwrap_or_default();
    }
    if !expected.is_empty() && content.error.is_empty() {
        let now = if content.sha256.is_empty() { whole().unwrap_or_default() } else { content.sha256.clone() };
        if !now.eq_ignore_ascii_case(expected) {
            return failed("changed".to_owned());
        }
    }
    content
}

/// A video's still there (FileRead.still), as `previews::video::still`
/// makes one here, from the file opened and checked; None when it isn't a
/// video, which reads as asked.
fn still(dir: &Path, request: &FileRead, file: &File, metadata: &Metadata, named: &Path) -> Option<v1::FileContent> {
    let start = crate::extensions::viewer::read_open(file.try_clone().ok()?, metadata, named, 0, 512, None);
    // Its clone shares where it reads: back to the start for a read as
    // asked.
    std::io::Seek::rewind(&mut &*file).ok()?;
    if !start.error.is_empty() || !crate::previews::video::is_video(&start.mime) {
        return None;
    }
    let sha = whole_sha256(file, metadata).ok()?;
    let expected = request.expected_sha256.trim();
    if !expected.is_empty() && !sha.eq_ignore_ascii_case(expected) {
        return Some(v1::FileContent { path: start.path, error: "changed".to_owned(), ..v1::FileContent::default() });
    }
    let open = || {
        let mut again = file.try_clone()?;
        std::io::Seek::seek(&mut again, std::io::SeekFrom::Start(0))?;
        Ok(again)
    };
    let video = crate::previews::video::Video {
        here: None,
        open: &open,
        path: &start.path,
        sha: &sha,
        mime: &start.mime,
        size: metadata.len(),
        modified_ms: start.modified_ms,
        sha_now: &|| hashed(file).ok(),
    };
    Some(crate::previews::video::still(dir, &video, request.preview_width, request.preview_height))
}

/// A sound file there, read as `content` says, as `previews::audio` reads
/// it: always from the file opened and checked, whatever its path is now.
fn sound(file: &File, metadata: &Metadata, content: &v1::FileContent, with: impl FnOnce(&crate::previews::audio::Source)) {
    let Ok(sha) = whole_sha256(file, metadata) else { return };
    let mut first = vec![0; 512];
    let Ok(read) = read_at(file, &mut first, 0) else { return };
    first.truncate(read);
    let open = || {
        let mut again = file.try_clone()?;
        std::io::Seek::seek(&mut again, std::io::SeekFrom::Start(0))?;
        Ok(again)
    };
    let source = crate::previews::audio::Source {
        open: &open,
        path: &content.path,
        sha: &sha,
        mime: &content.mime,
        size: metadata.len(),
        modified_ms: content.modified_ms,
        start: &first,
        sha_now: &|| hashed(file).ok(),
    };
    with(&source);
}

/// ReadFile: the worker's answer, as its bytes, then the end of the stream.
pub(super) async fn serve_read(dir: &Path, request: FileRead, send: &mut SendStream) {
    let dir = dir.to_path_buf();
    let content = tokio::task::spawn_blocking(move || read(&dir, &request)).await.unwrap_or_default();
    let _ = send.write_all(&content.encode_to_vec()).await;
    let _ = send.finish();
}

/// An agent's checkout there, listed for the explorer as one here is
/// (`explorer::listed`, with its `.factoryignore`), opened as `view` says;
/// only inside its agents' areas: a linked folder that leads out of them
/// shows, but doesn't open.
pub(super) fn list(dir: &Path, root: &Path, view: &crate::config::FolderView) -> Listing {
    static RULES: std::sync::LazyLock<crate::explorer::Rules> = std::sync::LazyLock::new(Default::default);
    let inside = |path: &Path| std::fs::canonicalize(path).is_ok_and(|real| within(dir, &real));
    if !inside(root) {
        return Listing { rows: Vec::new(), error: format!("Can't read {}: it isn't an agent's folder there.", root.display()) };
    }
    let view = crate::config::FolderView {
        expanded: view.expanded.iter().filter(|open| inside(&root.join(open.as_str()))).cloned().collect(),
        show_all: view.show_all,
    };
    let (entries, error) = crate::explorer::listed(root, &view, &[], &RULES, &mut crate::explorer_watch::Listed::default());
    let rows = entries
        .into_iter()
        .take(ROWS_MOST)
        .map(|entry| Row {
            path: entry.path,
            name: entry.name,
            depth: entry.depth,
            is_dir: entry.is_dir,
            expanded: entry.expanded,
            hidden: entry.hidden,
        })
        .collect();
    Listing { rows, error }
}

/// ResolveAgentPaths there: each path where the agent's tools find it from
/// `folder`, and what's there; nothing outside its agents' areas.
pub(super) fn resolve(dir: &Path, folder: &Path, paths: &[String]) -> Vec<(String, i32)> {
    let home = std::env::home_dir();
    paths
        .iter()
        .map(|written| {
            let (path, kind) = crate::agent_paths::found(folder, home.as_deref(), written);
            let inside = std::fs::canonicalize(&path).is_ok_and(|real| within(dir, &real));
            let readable = kind != v1::AgentPathKind::File || open(dir, Path::new(&path)).is_ok();
            if path.is_empty() || !inside || !readable { (String::new(), v1::AgentPathKind::Missing as i32) } else { (path, kind as i32) }
        })
        .collect()
}

/// A review card's file there: its size and SHA-256 ("<size>:<hex>", as
/// `review_watch::fingerprint` makes them), '' when it can't be read.
pub(super) fn fingerprint(dir: &Path, path: &Path) -> String {
    let Ok((file, metadata)) = open(dir, path) else { return String::new() };
    whole_sha256(&file, &metadata).map_or_else(|_| String::new(), |sha| format!("{}:{sha}", metadata.len()))
}

/// Review cards' files there: each one's size and change time (ms), None
/// when it can't be read.
pub(super) fn stamps(dir: &Path, paths: &[PathBuf]) -> Vec<Option<(u64, i64)>> {
    paths
        .iter()
        .map(|path| {
            let (_, metadata) = open(dir, path).ok()?;
            let modified = metadata.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
            Some((metadata.len(), i64::try_from(modified.as_millis()).unwrap_or(i64::MAX)))
        })
        .collect()
}

/// A name a file can have in a folder: one plain part.
fn plain_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 255 && name != "." && name != ".." && !name.chars().any(|c| c == '/' || c == '\\' || c.is_control())
}

/// An agent's id, as Claktory makes them.
fn plain_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// Write there: the person accepted a change to `path`, a text file in its
/// agents' areas that still holds the version `expected` (its SHA-256).
/// Everything happens through its folder as opened, so a folder swapped
/// for a link meanwhile writes nothing elsewhere: the folder, then the
/// file in it, checked, and the new text written beside it and renamed
/// over it. The new text's SHA-256.
#[cfg(unix)]
pub(super) fn write(dir: &Path, path: &Path, expected: &str, text: &[u8]) -> Result<String, String> {
    use std::ffi::CString;
    use std::io::{Read as _, Write as _};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;

    let shown = path.display();
    let outside = || format!("{shown} isn't in a folder of this computer's agents, so Claktory doesn't write it.");
    if text.len() > WRITE_MOST {
        return Err(format!("The change would make {shown} too big to write there."));
    }
    if text.contains(&0) || std::str::from_utf8(text).is_err() {
        return Err(format!("The change to {shown} isn't text."));
    }
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else { return Err(outside()) };
    if !path.is_absolute() {
        return Err(outside());
    }
    let c = |part: &std::ffi::OsStr| CString::new(part.as_bytes()).map_err(|_| outside());
    let (folder_name, name_c) = (c(folder.as_os_str())?, c(name)?);
    let failed = |what: &str| format!("Can't {what} {shown}: {}", crate::extensions::viewer::plain(&std::io::Error::last_os_error()));
    // SAFETY: open reads the C string it's given; the descriptor it returns
    // is owned by the File made from it, and by nothing else.
    let folder = unsafe {
        let fd = libc::open(folder_name.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC);
        if fd == -1 {
            return Err(failed("write"));
        }
        File::from_raw_fd(fd)
    };
    if !real_path(&folder).is_some_and(|real| within(dir, &real) && real != dir.join("agents")) {
        return Err(outside());
    }
    let at = folder.as_raw_fd();
    // SAFETY: as above, relative to the folder's descriptor, which lives
    // until the end of this function.
    let file = unsafe {
        let fd = libc::openat(at, name_c.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
        if fd == -1 {
            return Err(match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::ELOOP) => format!("{shown} is a link to another file, so Claktory doesn't write it."),
                Some(libc::ENOENT) => format!("No such file: {shown}"),
                _ => failed("write"),
            });
        }
        File::from_raw_fd(fd)
    };
    let metadata = file.metadata().map_err(|_| failed("write"))?;
    if !metadata.is_file() {
        return Err(format!("{shown} isn't a file"));
    }
    if links(&metadata) != 1 {
        return Err(format!("{shown} has other links to it, so Claktory doesn't write it."));
    }
    if metadata.len() > WRITE_MOST as u64 {
        return Err(format!("{shown} is too big to change there."));
    }
    let mut before = Vec::new();
    file.take(WRITE_MOST as u64 + 1)
        .read_to_end(&mut before)
        .map_err(|error| format!("Can't read {shown}: {}", crate::extensions::viewer::plain(&error)))?;
    if before.len() > WRITE_MOST || before.contains(&0) || std::str::from_utf8(&before).is_err() {
        return Err(format!("{shown} isn't a text file Claktory can change there."));
    }
    if !crate::encoding::hex(&Sha256::digest(&before)).eq_ignore_ascii_case(expected) {
        return Err("changed".to_owned());
    }
    let temporary = format!(".{}.claktory-{}-{}", name.to_string_lossy(), std::process::id(), crate::transcript::now_ms());
    let temporary_c = CString::new(temporary).map_err(|_| outside())?;
    let mode = metadata.permissions().mode() & 0o777;
    // SAFETY: as above; O_EXCL makes it a new file, never one there before.
    let mut new = unsafe {
        let fd = libc::openat(
            at,
            temporary_c.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode as libc::c_uint,
        );
        if fd == -1 {
            return Err(failed("write"));
        }
        File::from_raw_fd(fd)
    };
    let forget = || {
        // SAFETY: unlinkat reads the C string it's given, relative to the folder's descriptor.
        unsafe { libc::unlinkat(at, temporary_c.as_ptr(), 0) };
    };
    if let Err(error) =
        new.write_all(text).and_then(|()| new.set_permissions(std::fs::Permissions::from_mode(mode))).and_then(|()| new.sync_all())
    {
        forget();
        return Err(format!("Can't write {shown}: {}", crate::extensions::viewer::plain(&error)));
    }
    // SAFETY: renameat reads the two C strings it's given, each relative to
    // the folder's descriptor.
    if unsafe { libc::renameat(at, temporary_c.as_ptr(), at, name_c.as_ptr()) } == -1 {
        let error = failed("write");
        forget();
        return Err(error);
    }
    if let Err(error) = folder.sync_all() {
        tracing::warn!(%error, "the suggested change was written, but its folder couldn't be synced");
    }
    Ok(crate::encoding::hex(&Sha256::digest(text)))
}

#[cfg(not(unix))]
pub(super) fn write(_: &Path, path: &Path, _: &str, _: &[u8]) -> Result<String, String> {
    Err(format!("Claktory can't write {} on this computer yet.", path.display()))
}

/// An attachment copied there: the rest of the stream, into the agent's
/// uploads folder for `date`, under its name or a free one beside it.
/// Where it is.
pub(super) async fn put(dir: &Path, agent: &str, date: &str, name: &str, receive: &mut RecvStream) -> Result<String, String> {
    let plain_date = date.len() == 10 && date.bytes().all(|byte| byte.is_ascii_digit() || byte == b'-');
    if !plain_id(agent) || !plain_name(name) || !plain_date {
        return Err("That isn't a file Claktory copies here.".to_owned());
    }
    let own = OwnFolder::new(dir.join("agents").join(agent));
    let folder = own.root().join("uploads").join(date);
    own.create_dir_all(&folder).map_err(|error| format!("Can't make {}: {error}", folder.display()))?;
    let path = crate::uploads::free_path(&folder, name);
    let file = own.create_new(&path, 0o600).map_err(|error| format!("Can't make {}: {error}", path.display()))?;
    if let Err(error) = wire::receive_into(receive, tokio::fs::File::from_std(file), PUT_MOST).await {
        let _ = own.remove_file(&path);
        return Err(error);
    }
    Ok(path.display().to_string())
}

// Home.

/// ReadFile for a file on `computer`: its worker's answer, checked.
pub(crate) async fn read_there(factory: &Factory, computer: &str, request: &v1::ReadFile) -> v1::FileContent {
    asked_there(factory, computer, request).await.unwrap_or_else(|error| v1::FileContent {
        path: request.path.clone(),
        error,
        ..v1::FileContent::default()
    })
}

/// ReadFile there: the worker's answer, checked (which may say the file
/// can't be read), or why there's none (offline, say).
async fn asked_there(factory: &Factory, computer: &str, request: &v1::ReadFile) -> Result<v1::FileContent, String> {
    let Some(name) = factory.computers.computer(factory, computer).map(|there| there.name) else {
        return Err(format!("There's no computer \"{computer}\" in Claktory."));
    };
    let Ok(connection) = factory.computers.link_for_person(factory, computer) else {
        return Err(format!("{name} is offline, so this file can't be read now."));
    };
    let asked = FileRead {
        path: request.path.clone(),
        max_bytes: request.max_bytes,
        offset: request.offset,
        expected_sha256: request.expected_sha256.clone(),
        unless_sha256: request.unless_sha256.clone(),
        playable: request.playable,
        waveform: request.waveform,
        still: request.still,
        preview_width: request.preview_width,
        preview_height: request.preview_height,
    };
    let within = if request.playable || request.waveform || request.still { SOUND_WITHIN } else { READ_WITHIN };
    let read = async {
        let (mut send, mut receive) = connection.open(&wire::Request::ReadFile(Box::new(asked))).await?;
        let _ = send.finish();
        let bytes = receive.read_to_end(DATA_MOST as usize + 1024 * 1024).await.map_err(|error| error.to_string())?;
        v1::FileContent::decode(bytes.as_slice()).map_err(|error| error.to_string())
    };
    let content = match tokio::time::timeout(within, read).await {
        Ok(Ok(content)) => content,
        Ok(Err(_)) | Err(_) => return Err(format!("{name} didn't answer, so this file can't be read now.")),
    };
    checked(&factory.redaction.current(), request, content).ok_or_else(|| format!("{name} sent something that isn't this file."))
}

/// A file there as comments on it read it: its SHA-256, and its bytes
/// while it has at most `most`.
pub(crate) struct Whole {
    pub sha: String,
    pub data: Option<Vec<u8>>,
}

/// A file there, read whole for comments: Err while its computer can't
/// answer (offline, say), with why; None when there's no such file to
/// read. Blocks.
pub(crate) fn whole_there(factory: &Factory, computer: &str, path: &str, most: u64) -> Result<Option<Whole>, String> {
    let request = v1::ReadFile { path: path.to_owned(), max_bytes: most, ..v1::ReadFile::default() };
    let asked = blocking(asked_there(factory, computer, &request))
        .unwrap_or_else(|| Err("Claktory can't read that computer's files from here.".to_owned()))?;
    if !asked.error.is_empty() {
        return Ok(None);
    }
    if !asked.truncated && !asked.sha256.is_empty() {
        return Ok(Some(Whole { sha: asked.sha256, data: Some(asked.data) }));
    }
    let print = fingerprint_there(factory, computer, path);
    Ok(print.split_once(':').map(|(_, sha)| Whole { sha: sha.to_owned(), data: None }))
}

/// Writes the person's accepted change to a file there, if it still holds
/// the version `expected`: the new text's SHA-256, or why not ("changed"
/// when it doesn't). Blocks.
pub(crate) fn write_there(
    factory: &Factory,
    agent: &str,
    computer: &str,
    path: &str,
    expected: &str,
    text: &str,
) -> Result<String, String> {
    if text.len() > WRITE_MOST {
        return Err(format!("The change would make {path} too big to write there."));
    }
    let name = factory.computers.computer(factory, computer).map_or_else(|| computer.to_owned(), |there| there.name);
    let Ok(connection) = factory.computers.link_for_person(factory, computer) else {
        return Err(format!("{name} is offline, so the change can't be made now. Try again once it's back online."));
    };
    let request = wire::Request::Write { path: PathBuf::from(path), expected_sha256: expected.to_owned(), text: text.to_owned() };
    let asked = async { tokio::time::timeout(ASK_WITHIN, connection.ask::<Result<String, String>>(&request, wire::SMALL)).await };
    let wanted = crate::encoding::hex(&Sha256::digest(text.as_bytes()));
    match blocking(asked) {
        Some(Ok(Ok(Ok(sha)))) if sha.eq_ignore_ascii_case(&wanted) => Ok(wanted),
        Some(Ok(Ok(Err(error)))) => Err(super::calls::from_worker(factory, agent, &error, 500)),
        _ => Err(format!("{name} didn't answer, so the change may not have been made. Look at the file before trying again.")),
    }
}

/// Whether `path` is one of the person's uploads here: an agent's on
/// another computer is kept here too, and its message shows it from here.
pub(crate) fn uploaded_here(factory: &Factory, path: &str) -> bool {
    let path = crate::extensions::viewer::expand(path.trim());
    let plain = path.is_absolute() && path.components().all(|part| !matches!(part, std::path::Component::ParentDir));
    let Ok(inside) = path.strip_prefix(factory.home.root().join("agents")) else { return false };
    let mut parts = inside.components();
    plain && parts.next().is_some() && parts.next().is_some_and(|part| part.as_os_str() == "uploads") && parts.next().is_some()
}

/// What a worker sent for `request`, as home answers with it: None when it
/// can't be the file asked for.
fn checked(hide: &factory_agent::secrets::Redactor, request: &v1::ReadFile, content: v1::FileContent) -> Option<v1::FileContent> {
    let clean = |text: &str, most: usize| -> String {
        let hidden = hide.redact(text).into_owned();
        hidden.chars().filter(|c| !(c.is_control() || super::shown_badly(*c))).take(most).collect()
    };
    let path = request.path.clone();
    if !content.error.is_empty() {
        return Some(v1::FileContent { path, error: clean(&content.error, 500), ..v1::FileContent::default() });
    }
    let hex = |sha: &str| sha.len() == 64 && sha.bytes().all(|byte| byte.is_ascii_hexdigit());
    if !content.sha256.is_empty() && !hex(&content.sha256) {
        return None;
    }
    let mime_ok = content.mime.len() <= 100 && content.mime.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"/.+-_;= ".contains(&byte));
    let mime = if mime_ok { content.mime } else { "application/octet-stream".to_owned() };
    // A sound file's copy (ReadFile.playable): only an M4A or WAV; a
    // video's still (ReadFile.still): only a JPEG, whole. Either's sha256
    // is the original's, not its own.
    let jpeg = mime == "image/jpeg" && content.data.starts_with(&[0xff, 0xd8]) && !content.truncated && content.offset == 0;
    let preview = match v1::FilePreview::try_from(content.preview).unwrap_or_default() {
        v1::FilePreview::Made if request.playable && matches!(mime.as_str(), "audio/mp4" | "audio/wav") && !content.unchanged => {
            v1::FilePreview::Made
        }
        v1::FilePreview::Made if request.still && jpeg && !content.unchanged => v1::FilePreview::Made,
        v1::FilePreview::Made => return None,
        v1::FilePreview::Unavailable if request.playable => v1::FilePreview::Unavailable,
        v1::FilePreview::Unavailable if request.still && content.data.is_empty() => v1::FilePreview::Unavailable,
        _ => v1::FilePreview::None,
    };
    let copy = preview == v1::FilePreview::Made;
    let still = copy && request.still && mime == "image/jpeg";
    if content.unchanged {
        if !content.data.is_empty() || !content.sha256.eq_ignore_ascii_case(request.unless_sha256.trim()) {
            return None;
        }
    } else {
        let most = match (request.max_bytes, request.offset > 0 || content.truncated || copy) {
            // A still comes whole, whatever max_bytes says.
            _ if still => DATA_MOST,
            (0, true) => RANGE_MOST,
            (0, false) => DATA_MOST,
            (asked, ranged) => asked.min(if ranged { RANGE_MOST } else { DATA_MOST }),
        };
        if content.data.len() as u64 > most || content.data.len() as u64 > content.size {
            return None;
        }
        // A video without a still has the video's sha256 and no data.
        let no_still = request.still && preview == v1::FilePreview::Unavailable;
        let whole = !content.truncated && request.offset == 0 && !copy && !no_still;
        if whole && !content.sha256.eq_ignore_ascii_case(&crate::encoding::hex(&Sha256::digest(&content.data))) {
            return None;
        }
        if (copy || no_still) && !hex(&content.sha256) {
            return None;
        }
    }
    let sound = request.playable || request.waveform;
    let waveform = if request.waveform && content.waveform.len() <= 1000 { content.waveform } else { Vec::new() };
    Some(v1::FileContent {
        path,
        mime,
        size: content.size,
        modified_ms: content.modified_ms,
        sha256: content.sha256.to_ascii_lowercase(),
        truncated: content.truncated,
        offset: if still { 0 } else { request.offset },
        unchanged: content.unchanged,
        data: content.data,
        preview: preview.into(),
        original_size: if copy { content.original_size } else { 0 },
        pixel_width: if still { content.pixel_width } else { 0 },
        pixel_height: if still { content.pixel_height } else { 0 },
        original_pixel_width: if still { content.original_pixel_width } else { 0 },
        original_pixel_height: if still { content.original_pixel_height } else { 0 },
        duration_ms: if sound || still { content.duration_ms } else { 0 },
        waveform,
        ..v1::FileContent::default()
    })
}

/// The start of a file on `computer` (up to `max_bytes`), as a tool checks
/// it before showing it or asking about it. Blocks.
pub(crate) fn read_blocking(factory: &Factory, computer: &str, path: &Path, max_bytes: u64) -> v1::FileContent {
    let request = v1::ReadFile { path: path.display().to_string(), max_bytes, ..v1::ReadFile::default() };
    blocking(read_there(factory, computer, &request)).unwrap_or_else(|| v1::FileContent {
        path: request.path.clone(),
        error: "Claktory can't read that computer's files from here.".to_owned(),
        ..v1::FileContent::default()
    })
}

/// The explorer's listing of an agent's checkout at `root` on `computer`:
/// its rows, or why there are none (offline, say).
pub(crate) async fn list_there(
    factory: &Factory,
    computer: &str,
    root: &Path,
    view: &crate::config::FolderView,
) -> (Vec<v1::FileEntry>, String) {
    let name = factory.computers.computer(factory, computer).map(|there| there.name).unwrap_or_else(|| computer.to_owned());
    let Ok(connection) = factory.computers.link_for_person(factory, computer) else {
        return (Vec::new(), format!("{name} is offline, so its files can't be listed now."));
    };
    let request = wire::Request::List { root: root.to_path_buf(), view: view.clone() };
    let listing = match tokio::time::timeout(LIST_WITHIN, connection.ask::<Listing>(&request, wire::MOST)).await {
        Ok(Ok(listing)) => listing,
        _ => return (Vec::new(), format!("{name} didn't answer, so its files can't be listed now.")),
    };
    let hide = factory.redaction.current();
    let clean = |text: &str, most: usize| -> String {
        let hidden = hide.redact(text).into_owned();
        hidden.chars().filter(|c| !(c.is_control() || super::shown_badly(*c))).take(most).collect()
    };
    let rows = listing
        .rows
        .into_iter()
        .take(ROWS_MOST)
        .filter(|row| row.depth <= 64 && !row.name.is_empty())
        .map(|row| v1::FileEntry {
            path: clean(&row.path, 4096),
            name: clean(&row.name, 255),
            depth: row.depth,
            is_dir: row.is_dir,
            expanded: row.expanded,
            hidden: row.hidden,
        })
        .collect();
    (rows, clean(&listing.error, 500))
}

/// ResolveAgentPaths for an agent on `computer`, working in `folder` there;
/// None while it's offline.
pub(crate) async fn resolve_there(
    factory: &Factory,
    computer: &str,
    agent: &str,
    folder: &Path,
    paths: Vec<String>,
) -> Option<Vec<v1::AgentPath>> {
    let connection = factory.computers.link_for_person(factory, computer).ok()?;
    let request = wire::Request::Resolve { folder: folder.to_path_buf(), paths: paths.clone() };
    let found: Vec<(String, i32)> = tokio::time::timeout(ASK_WITHIN, connection.ask(&request, wire::SMALL * 4)).await.ok()?.ok()?;
    let found = paths.into_iter().zip(found.into_iter().map(Some).chain(std::iter::repeat(None)));
    Some(
        found
            .map(|(written, there)| {
                let (path, kind) = there.unwrap_or_default();
                let path = super::calls::from_worker(factory, agent, &path, 4096);
                let kind = v1::AgentPathKind::try_from(kind).unwrap_or(v1::AgentPathKind::Missing);
                match kind {
                    _ if path.is_empty() => v1::AgentPath { written, path: String::new(), kind: v1::AgentPathKind::Missing.into() },
                    kind => v1::AgentPath { written, path, kind: kind.into() },
                }
            })
            .collect(),
    )
}

/// What a review card's file holds (`review_watch::fingerprint`), on the
/// computer `agent` works on if it's on another; '' when it can't be read
/// now. Blocks: called from code that does.
pub(crate) fn fingerprint_of(factory: &Factory, agent: &str, path: &str) -> String {
    let Some(there) = factory.computers.there(factory, agent) else { return crate::review_watch::fingerprint(path) };
    fingerprint_there(factory, &there.computer, path)
}

/// What a file on `computer` holds, "<size>:<sha256>"; '' unread. Blocks.
fn fingerprint_there(factory: &Factory, computer: &str, path: &str) -> String {
    let Ok(connection) = factory.computers.link_for_person(factory, computer) else { return String::new() };
    let request = wire::Request::Fingerprint { path: PathBuf::from(path) };
    let asked = async { tokio::time::timeout(ASK_WITHIN, connection.ask::<String>(&request, 1024)).await };
    let print = match blocking(asked) {
        Some(Ok(Ok(print))) => print,
        _ => return String::new(),
    };
    let fits = print.split_once(':').is_some_and(|(size, sha)| {
        size.bytes().all(|byte| byte.is_ascii_digit()) && sha.len() == 64 && sha.bytes().all(|byte| byte.is_ascii_hexdigit())
    });
    if fits { print } else { String::new() }
}

/// Review cards' files on `computer`: each one's size and change time, as
/// `stamps` reads them; None for all while it's offline. Blocks.
pub(crate) fn stamps_of(factory: &Factory, computer: &str, paths: &[PathBuf]) -> Option<Vec<Option<(u64, i64)>>> {
    let connection = factory.computers.link_for_person(factory, computer).ok()?;
    let request = wire::Request::Stamps { paths: paths.to_vec() };
    let asked = async { tokio::time::timeout(ASK_WITHIN, connection.ask::<Vec<Option<(u64, i64)>>>(&request, wire::SMALL)).await };
    let stamps = blocking(asked)?.ok()?.ok()?;
    (stamps.len() == paths.len()).then_some(stamps)
}

/// Runs `future` to its end from code that blocks: on a thread of the
/// runtime's that may block, or a blocking one. None where it can't block
/// (a runtime of one thread).
fn blocking<T>(future: impl Future<Output = T>) -> Option<T> {
    let handle = tokio::runtime::Handle::try_current().ok()?;
    match handle.runtime_flavor() {
        tokio::runtime::RuntimeFlavor::MultiThread => Some(tokio::task::block_in_place(|| handle.block_on(future))),
        _ => None,
    }
}

/// The files attached to a message for `agent`, copied to the computer it
/// works on if it's on another: each one's copy there is where the agent
/// reads it. One that can't be copied now keeps only its path here.
pub(crate) async fn copy_attachments(factory: &Arc<Factory>, agent: &str, attachments: &mut [factory_agent::Attachment]) {
    if attachments.iter().all(|attachment| !attachment.there.is_empty()) {
        return;
    }
    let Some(there) = factory.computers.there(factory, agent) else { return };
    let Ok(connection) = factory.computers.link_for_person(factory, &there.computer) else { return };
    let date = crate::uploads::today();
    for attachment in attachments.iter_mut().filter(|attachment| attachment.there.is_empty()) {
        let copy = async {
            let request = wire::Request::Put { agent: agent.to_owned(), date: date.clone(), name: attachment.name.clone() };
            let (mut send, mut receive) = connection.open(&request).await?;
            wire::send_file(&mut send, Path::new(&attachment.path)).await?;
            wire::read::<wire::Placed>(&mut receive, wire::SMALL).await
        };
        match tokio::time::timeout(PUT_WITHIN, copy).await {
            Ok(Ok(wire::Placed { path: Some(path), .. })) => {
                attachment.there = super::calls::from_worker(factory, agent, &path, 4096);
            }
            Ok(Ok(wire::Placed { error, .. })) => {
                tracing::warn!(agent, error = error.unwrap_or_default(), "an attachment couldn't be copied to the agent's computer");
            }
            Ok(Err(error)) => tracing::warn!(agent, error, "an attachment couldn't be copied to the agent's computer"),
            Err(_) => tracing::warn!(agent, "copying an attachment to the agent's computer took too long"),
        }
    }
}

/// How long copying one attachment there may take.
const PUT_WITHIN: Duration = Duration::from_secs(600);

#[cfg(test)]
mod tests {
    use super::*;

    /// A worker's folder, its real path, with a key and an agent's file.
    #[cfg(unix)]
    fn worker() -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
        let dir = std::env::temp_dir().join(format!("worker-files-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(dir.join("workspace")).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        std::fs::write(dir.join("key"), "the worker's key").unwrap();
        std::fs::write(dir.join("workspace/notes.md"), "# Notes\n").unwrap();
        dir
    }

    #[cfg(unix)]
    fn read_at(dir: &Path, path: &Path) -> v1::FileContent {
        read(dir, &FileRead { path: path.display().to_string(), ..FileRead::default() })
    }

    #[cfg(unix)]
    #[test]
    fn the_worker_reads_only_plain_files_of_its_agents_linked_once() {
        let dir = worker();
        let notes = read_at(&dir, &dir.join("workspace/notes.md"));
        assert_eq!((notes.error.as_str(), notes.data.as_slice()), ("", b"# Notes\n".as_slice()));
        assert_eq!(notes.sha256, crate::encoding::hex(&Sha256::digest(b"# Notes\n")));

        let refused = |path: &Path, why: &str| {
            let content = read_at(&dir, path);
            assert!(content.data.is_empty() && content.error.contains(why), "{}: {content:?}", path.display());
        };
        refused(&dir.join("key"), "isn't in a folder of this computer's agents");
        std::os::unix::fs::symlink(dir.join("key"), dir.join("workspace/linked")).unwrap();
        refused(&dir.join("workspace/linked"), "is a link to another file");
        std::os::unix::fs::symlink(&dir, dir.join("workspace/up")).unwrap();
        refused(&dir.join("workspace/up/key"), "isn't in a folder of this computer's agents");
        std::fs::hard_link(dir.join("key"), dir.join("workspace/hard")).unwrap();
        refused(&dir.join("workspace/hard"), "has other links to it");
        refused(&dir.join("workspace"), "is a folder");
        refused(&dir.join("workspace/missing.md"), "No such file");

        let fifo = std::ffi::CString::new(dir.join("workspace/fifo").display().to_string()).unwrap();
        // SAFETY: mkfifo reads the C string it's given.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let started = std::time::Instant::now();
        refused(&dir.join("workspace/fifo"), "isn't a file");
        assert!(started.elapsed() < Duration::from_secs(2));

        // Asked with what the app kept, it says so without the bytes.
        let sha = notes.sha256.clone();
        let again = read(&dir, &FileRead { path: notes.path.clone(), unless_sha256: sha.clone(), ..FileRead::default() });
        assert!(again.unchanged && again.data.is_empty() && again.sha256 == sha, "{again:?}");
        let changed = read(&dir, &FileRead { path: notes.path.clone(), expected_sha256: "0".repeat(64), ..FileRead::default() });
        assert_eq!(changed.error, "changed");
        assert_eq!(fingerprint(&dir, &dir.join("workspace/notes.md")), format!("8:{sha}"));
        assert_eq!(fingerprint(&dir, &dir.join("workspace/hard")), "");

        // Only what it reads is named to the agent's viewer as a file.
        std::os::unix::fs::symlink(dir.join("workspace/notes.md"), dir.join("workspace/inner")).unwrap();
        let named = ["notes.md", "inner", "hard"].map(String::from);
        let file = (dir.join("workspace/notes.md").display().to_string(), v1::AgentPathKind::File as i32);
        let missing = (String::new(), v1::AgentPathKind::Missing as i32);
        assert_eq!(resolve(&dir, &dir.join("workspace"), &named), [file, missing.clone(), missing]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_worker_writes_a_change_only_over_the_version_it_was_made_from_in_its_agents_folders() {
        use std::os::unix::fs::PermissionsExt;
        let dir = worker();
        let sha = |text: &[u8]| crate::encoding::hex(&Sha256::digest(text));
        let notes = dir.join("workspace/notes.md");
        std::fs::set_permissions(&notes, std::fs::Permissions::from_mode(0o640)).unwrap();
        let written = write(&dir, &notes, &sha(b"# Notes\n"), b"# Notes\n\nMore.\n");
        assert_eq!(written, Ok(sha(b"# Notes\n\nMore.\n")));
        assert_eq!(std::fs::read(&notes).unwrap(), b"# Notes\n\nMore.\n");
        assert_eq!(std::fs::metadata(&notes).unwrap().permissions().mode() & 0o777, 0o640);
        let names: Vec<String> = std::fs::read_dir(dir.join("workspace"))
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["notes.md"], "nothing left beside it");

        // Not the version it was made from.
        assert_eq!(write(&dir, &notes, &sha(b"# Notes\n"), b"stale"), Err("changed".to_owned()));
        assert_eq!(std::fs::read(&notes).unwrap(), b"# Notes\n\nMore.\n");

        let bytes = b"text\0with binary data";
        let binary = dir.join("workspace/binary");
        std::fs::write(&binary, bytes).unwrap();
        assert!(write(&dir, &binary, &sha(bytes), b"new text").is_err());
        assert_eq!(std::fs::read(&binary).unwrap(), bytes);
        assert!(write(&dir, &notes, &sha(b"# Notes\n\nMore.\n"), bytes).is_err());
        assert_eq!(std::fs::read(&notes).unwrap(), b"# Notes\n\nMore.\n");
        let missing = dir.join("workspace/missing.md");
        assert!(write(&dir, &missing, &sha(b""), b"new text").is_err());
        assert!(!missing.exists());

        // Never anything outside its agents' folders, whatever leads there.
        let key = sha(b"the worker's key");
        let refused = |path: &Path, why: &str| {
            let error = write(&dir, path, &key, b"overwritten").expect_err("refused");
            assert!(error.contains(why), "{}: {error}", path.display());
            assert_eq!(std::fs::read(dir.join("key")).unwrap(), b"the worker's key");
        };
        refused(&dir.join("key"), "isn't in a folder of this computer's agents");
        std::os::unix::fs::symlink(&dir, dir.join("workspace/up")).unwrap();
        refused(&dir.join("workspace/up/key"), "Can't write");
        std::fs::create_dir(dir.join("workspace/sub")).unwrap();
        std::os::unix::fs::symlink(&dir, dir.join("workspace/sub/out")).unwrap();
        std::fs::create_dir(dir.join("deeper")).unwrap();
        std::fs::write(dir.join("deeper/key"), "the worker's key").unwrap();
        let error = write(&dir, &dir.join("workspace/sub/out/deeper/key"), &key, b"overwritten").expect_err("refused");
        assert!(error.contains("isn't in a folder of this computer's agents"), "{error}");
        assert_eq!(std::fs::read(dir.join("deeper/key")).unwrap(), b"the worker's key");
        std::os::unix::fs::symlink(dir.join("key"), dir.join("workspace/linked")).unwrap();
        refused(&dir.join("workspace/linked"), "is a link to another file");
        std::fs::hard_link(dir.join("key"), dir.join("workspace/hard")).unwrap();
        refused(&dir.join("workspace/hard"), "has other links to it");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn home_takes_a_file_from_a_worker_only_when_its_bytes_are_what_was_asked() {
        let hide = factory_agent::secrets::Redactor::new(&[]);
        let asked = v1::ReadFile { path: "/w/notes.md".into(), ..v1::ReadFile::default() };
        let data = b"# Notes\n".to_vec();
        let sent = v1::FileContent {
            path: "/elsewhere".into(),
            mime: "text/markdown".into(),
            size: data.len() as u64,
            sha256: crate::encoding::hex(&Sha256::digest(&data)),
            data: data.clone(),
            ..v1::FileContent::default()
        };
        let taken = checked(&hide, &asked, sent.clone()).expect("the file");
        assert_eq!((taken.path.as_str(), taken.data.as_slice()), ("/w/notes.md", data.as_slice()), "named as asked");
        let other = v1::FileContent { sha256: "0".repeat(64), ..sent.clone() };
        assert_eq!(checked(&hide, &asked, other), None, "bytes that aren't their hash");
        let small = v1::ReadFile { max_bytes: 4, ..asked.clone() };
        assert_eq!(checked(&hide, &small, sent.clone()), None, "more than was asked");
        let kept = v1::ReadFile { unless_sha256: sent.sha256.clone(), ..asked.clone() };
        assert_eq!(checked(&hide, &kept, v1::FileContent { unchanged: true, ..sent.clone() }), None, "unchanged, with bytes");
        let failed = v1::FileContent { error: "No such\u{202e} file\u{0007}".into(), ..v1::FileContent::default() };
        assert_eq!(checked(&hide, &asked, failed).expect("its error").error, "No such file");
    }

    /// A video's still (ReadFile.still) comes from a worker only as a whole
    /// JPEG, whatever max_bytes said, with the video's version.
    #[test]
    fn home_takes_a_videos_still_from_a_worker_only_as_a_whole_jpeg() {
        let hide = factory_agent::secrets::Redactor::new(&[]);
        let asked = v1::ReadFile { path: "/w/clip.mp4".into(), max_bytes: 64, still: true, ..v1::ReadFile::default() };
        let jpeg = [&[0xff, 0xd8, 0xff, 0xe0][..], &[7; 5000]].concat();
        let sent = v1::FileContent {
            path: "/w/clip.mp4".into(),
            mime: "image/jpeg".into(),
            size: jpeg.len() as u64,
            data: jpeg.clone(),
            sha256: "a".repeat(64),
            preview: v1::FilePreview::Made.into(),
            pixel_width: 320,
            pixel_height: 180,
            original_size: 9_000_000,
            original_pixel_width: 1920,
            original_pixel_height: 1080,
            duration_ms: 2000,
            ..v1::FileContent::default()
        };
        let taken = checked(&hide, &asked, sent.clone()).expect("the still");
        assert_eq!((taken.preview(), taken.data.len(), taken.offset, taken.truncated), (v1::FilePreview::Made, 5004, 0, false));
        assert_eq!((taken.pixel_width, taken.pixel_height, taken.original_pixel_width, taken.duration_ms), (320, 180, 1920, 2000));
        let plain = v1::ReadFile { still: false, ..asked.clone() };
        assert_eq!(checked(&hide, &plain, sent.clone()), None, "a preview no one asked for");
        let png = v1::FileContent { mime: "image/png".into(), ..sent.clone() };
        assert_eq!(checked(&hide, &asked, png), None, "not a JPEG");
        let piece = v1::FileContent { truncated: true, ..sent.clone() };
        assert_eq!(checked(&hide, &asked, piece), None, "not whole");
        let none = v1::FileContent {
            mime: "video/mp4".into(),
            size: 9_000_000,
            data: Vec::new(),
            preview: v1::FilePreview::Unavailable.into(),
            ..sent.clone()
        };
        let unavailable = checked(&hide, &asked, none).expect("there, without a still");
        assert_eq!((unavailable.preview(), unavailable.size, unavailable.pixel_width), (v1::FilePreview::Unavailable, 9_000_000, 0));
    }

    /// A worker makes a video's still from the file it opened, when ffmpeg
    /// is there.
    #[cfg(unix)]
    #[test]
    fn the_worker_makes_a_videos_still() {
        let Some(ffmpeg) = std::env::var_os("PATH")
            .into_iter()
            .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
            .map(|folder| folder.join("ffmpeg"))
            .find(|path| path.is_file())
        else {
            eprintln!("no ffmpeg here: skipped");
            return;
        };
        if std::env::var_os("FACTORY_VIDEO_PREVIEW").is_some() {
            return;
        }
        let dir = worker();
        let clip = dir.join("workspace/clip.mp4");
        let made = std::process::Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=640x360:rate=30", "-t", "1"])
            .args(["-pix_fmt", "yuv420p", "-c:v", "libx264"])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(made.success());
        let asked =
            FileRead { path: clip.display().to_string(), max_bytes: 64, still: true, preview_width: 180, preview_height: 320, ..FileRead::default() };
        let still = read(&dir, &asked);
        assert_eq!((still.error.as_str(), still.preview(), still.mime.as_str()), ("", v1::FilePreview::Made, "image/jpeg"));
        assert_eq!((still.pixel_width, still.pixel_height, still.original_pixel_width), (320, 180, 640));
        assert_eq!(still.sha256, crate::encoding::hex(&Sha256::digest(std::fs::read(&clip).unwrap())), "the video's version");
        let request = v1::ReadFile { path: asked.path.clone(), max_bytes: 64, still: true, ..v1::ReadFile::default() };
        let hide = factory_agent::secrets::Redactor::new(&[]);
        assert_eq!(checked(&hide, &request, still).map(|taken| taken.preview()), Some(v1::FilePreview::Made));
        // Not a video: read as asked.
        let notes = read(&dir, &FileRead { path: dir.join("workspace/notes.md").display().to_string(), ..asked });
        assert_eq!((notes.preview(), notes.data.as_slice()), (v1::FilePreview::None, b"# Notes\n".as_slice()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
