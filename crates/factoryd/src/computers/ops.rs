//! File operations on the computer that holds the files: home asks them of
//! a worker for an agent, with that agent's places there (`Places`, what
//! home's resolver gives it), and the worker checks them again against its
//! agents' folders before it runs them. Only results come back: a search
//! runs here, and the files it reads never cross the link.

use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use factory_agent::tools::{Denied, Placed, ToolKind};
use factory_agent::types::ToolResult;
use iroh::endpoint::SendStream;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::wire;
use crate::factory::Factory;

/// The operations this build's worker takes, as its hello says
/// (`wire::Hello::files`): a worker that says less gets `Unsupported`.
pub(crate) const FILES: u32 = TOOL_READ_OPENED;
pub(super) const TOOL_READ_OPENED: u32 = 3;
const OPENED_FILE: u32 = 2;

/// The most a listing, a search and the text of an answer hold.
pub(crate) const LIST_MOST: u32 = 5_000;
pub(crate) const MATCHES_MOST: u32 = 2_000;
const READ_MOST: u64 = 8 * 1024 * 1024;
const READ_FRAME_MOST: usize = (READ_MOST as usize).div_ceil(3) * 4 + 4096;
const TAIL_MOST: u64 = 64 * 1024;
const LINE_MOST: usize = 400;
const DEPTH_MOST: u8 = 4;
/// How long a search or a count may run there, at most.
const WITHIN_MOST: Duration = Duration::from_secs(30);
/// How long home waits for an answer beyond that.
const ANSWER_WITHIN: Duration = Duration::from_secs(45);

/// Where an agent may read and write on the computer an operation runs on,
/// as its coding tools there are given them (`tools::Placed`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Places {
    pub cwd: PathBuf,
    /// Writable, besides `cwd`.
    pub extra_dirs: Vec<PathBuf>,
    pub read_only: Vec<PathBuf>,
    pub denied: Vec<Denied>,
}

impl Places {
    fn placed(&self, kind: ToolKind) -> Placed {
        Placed {
            kind,
            cwd: self.cwd.clone(),
            extra_dirs: self.extra_dirs.clone(),
            read_only: self.read_only.clone(),
            denied: self.denied.clone(),
        }
    }

    fn roots(&self) -> impl Iterator<Item = &PathBuf> {
        std::iter::once(&self.cwd).chain(&self.extra_dirs).chain(&self.read_only)
    }

    /// Whether `path`, absolute and plain, is in a place it may read.
    fn readable(&self, path: &Path) -> bool {
        plain(path) && self.roots().any(|root| path.starts_with(root)) && !self.denied.iter().any(|denied| path.starts_with(&denied.dir))
    }
}

/// One operation, asked for `asker` (an agent's id).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct FilesCall {
    pub asker: String,
    pub places: Places,
    pub op: FileOp,
}

/// What to do. Paths are absolute, as home resolved them.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(crate) enum FileOp {
    /// One of the file tools (`ReadFile`, `ReadImage`, `WriteFile`,
    /// `EditFile`), with its own arguments: run here as that tool runs, so
    /// its limits, matching and errors are its own.
    Tool { kind: ToolKind, args: serde_json::Value },
    ReadOpened { path: PathBuf },
    /// What's at `path`.
    Stat { path: PathBuf },
    /// What a folder holds, `depth` levels down.
    List { path: PathBuf, depth: u8, most: u32 },
    /// The end of a file.
    Tail { path: PathBuf, bytes: u64 },
    /// How much a folder holds.
    Du { path: PathBuf, most_files: u32 },
    /// Lines matching `pattern` in files under `roots` (ripgrep's syntax),
    /// or, with `files_only`, the files `globs` name.
    Search {
        roots: Vec<PathBuf>,
        pattern: String,
        #[serde(default)]
        fixed: bool,
        #[serde(default)]
        ignore_case: bool,
        #[serde(default)]
        globs: Vec<String>,
        #[serde(default)]
        files_only: bool,
        most: u32,
        within_ms: u32,
    },
}

impl FileOp {
    fn worker_version(&self) -> u32 {
        match self {
            FileOp::ReadOpened { .. } => OPENED_FILE,
            _ => 1,
        }
    }

    /// It changes files.
    fn writes(&self) -> bool {
        matches!(self, FileOp::Tool { kind, .. } if !matches!(kind, ToolKind::ReadFile | ToolKind::ReadImage))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    File,
    Folder,
    Link,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub path: PathBuf,
    pub kind: Kind,
    pub size: u64,
    pub modified_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Match {
    pub path: PathBuf,
    pub line: u64,
    pub text: String,
}

/// The answer.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub(crate) enum FilesReply {
    /// The file tool's result.
    Done {
        result: ToolResult,
    },
    Opened {
        file: OpenedFile,
    },
    Stat {
        entry: Entry,
    },
    Listed {
        entries: Vec<Entry>,
        truncated: bool,
    },
    Text {
        text: String,
        truncated: bool,
    },
    Usage {
        bytes: u64,
        files: u64,
        truncated: bool,
    },
    Matches {
        matches: Vec<Match>,
        files: Vec<PathBuf>,
        truncated: bool,
        timed_out: bool,
    },
    Failed {
        error: FileError,
    },
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct OpenedFile(String);

impl std::fmt::Debug for OpenedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OpenedFile([withheld])")
    }
}

impl OpenedFile {
    pub(super) fn decode(self) -> Option<Vec<u8>> {
        if self.0.len() > (READ_MOST as usize).div_ceil(3) * 4 {
            return None;
        }
        let bytes = STANDARD.decode(self.0).ok()?;
        (bytes.len() as u64 <= READ_MOST).then_some(bytes)
    }
}

/// Why it didn't run, or failed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "error", content = "why", rename_all = "snake_case")]
pub(crate) enum FileError {
    /// Its computer isn't connected now (home's word, never a worker's).
    Offline(String),
    /// Its worker is too old for it.
    Unsupported(String),
    /// Not one of the asker's places there.
    Denied(String),
    Missing(String),
    Failed(String),
}

impl FilesReply {
    fn failed(error: FileError) -> FilesReply {
        FilesReply::Failed { error }
    }
}

// Home.

/// Runs `call` on `computer`, as its worker answers; Offline or
/// Unsupported without asking when it can't.
pub(crate) async fn ask(factory: &Factory, computer: &str, call: &FilesCall) -> FilesReply {
    let name = factory.computers.computer(factory, computer).map(|there| there.name).unwrap_or_else(|| computer.to_owned());
    // Only an agent placed there changes files there: any other only reads.
    let placed_there = factory.computers.there(factory, &call.asker).is_some_and(|there| there.computer == computer);
    if call.op.writes() && !placed_there {
        return FilesReply::failed(FileError::Denied(format!("Files on {name} are read-only to agents that don't work there.")));
    }
    if !placed_there && matches!(&call.op, FileOp::Tool { kind: ToolKind::ReadFile, .. }) {
        return FilesReply::failed(FileError::Denied("A cross-computer text read needs the opened-file operation.".to_owned()));
    }
    let Ok(connection) = factory.computers.link(factory, computer) else {
        return FilesReply::failed(FileError::Offline(format!("{name} is offline, so its files can't be reached now.")));
    };
    if factory.computers.files_there(factory, computer) < call.op.worker_version() {
        return FilesReply::failed(FileError::Unsupported(format!(
            "{name} runs an older Claktory, which can't do this: update it (Settings → Computers), then try again."
        )));
    }
    let most = if matches!(&call.op, FileOp::ReadOpened { .. }) { READ_FRAME_MOST } else { wire::MOST };
    let request = wire::Request::Files(Box::new(call.clone()));
    match tokio::time::timeout(ANSWER_WITHIN, connection.ask::<FilesReply>(&request, most)).await {
        Ok(Ok(reply)) => reply,
        Ok(Err(_)) | Err(_) => FilesReply::failed(FileError::Offline(format!(
            "{name} didn't answer, so this may not have run there. Look before trying again."
        ))),
    }
}

// Worker.

/// One operation from home, answered on `send`: a file tool contained as
/// the agent's tools there are (`runs::contain`), with `contain` what the
/// request asked.
pub(super) async fn serve(here: &std::sync::Arc<super::runs::Here>, call: FilesCall, contain: bool, mut send: SendStream) {
    let contained = match &call.op {
        FileOp::Tool { kind, .. } if super::runs::plain_id(&call.asker) => {
            Some(super::runs::contain(here, &call.asker, &call.places.placed(*kind), contain).0)
        }
        _ => None,
    };
    let reply = run(&here.dir, call, contained).await;
    let _ = wire::write(&mut send, &reply).await;
    let _ = send.finish();
}

async fn run(dir: &Path, call: FilesCall, contain: Option<factory_agent::sandbox::Contain>) -> FilesReply {
    if !super::runs::plain_id(&call.asker) {
        return FilesReply::failed(FileError::Denied("That isn't an agent of Claktory's.".to_owned()));
    }
    if let Some(outside) = call.places.roots().find(|root| !in_areas(dir, root)) {
        return FilesReply::failed(FileError::Denied(format!("{} isn't one of this computer's agents' folders.", outside.display())));
    }
    match call.op {
        FileOp::ReadOpened { path } => {
            let dir = dir.to_owned();
            tokio::task::spawn_blocking(move || read_opened(&dir, &call.places, &path))
                .await
                .unwrap_or_else(|_| FilesReply::failed(FileError::Failed("The read stopped.".to_owned())))
        }
        FileOp::Tool { kind, args } => tool(call.places.placed(kind), args, contain).await,
        FileOp::Stat { path } => checked(&call.places, &path, || stat(&path)),
        FileOp::List { path, depth, most } => checked(&call.places, &path, || list(&path, depth, most)),
        FileOp::Tail { path, bytes } => checked(&call.places, &path, || tail(&path, bytes)),
        FileOp::Du { path, most_files } => {
            let places = call.places.clone();
            let counted = tokio::task::spawn_blocking(move || checked(&places, &path, || du(&path, most_files)));
            counted.await.unwrap_or_else(|_| FilesReply::failed(FileError::Failed("The count stopped.".to_owned())))
        }
        FileOp::Search { roots, pattern, fixed, ignore_case, globs, files_only, most, within_ms } => {
            if roots.is_empty() {
                return FilesReply::failed(FileError::Denied("Name a folder to search.".to_owned()));
            }
            if let Some(root) = roots.iter().find(|root| !call.places.readable(root)) {
                return denied(root);
            }
            let search = Search { roots, pattern, fixed, ignore_case, globs, files_only, most, within_ms };
            search.run(dir).await
        }
    }
}

/// Whether `root` is in one of the worker's agents' folders (its key, its
/// records and its releases never are).
fn in_areas(dir: &Path, root: &Path) -> bool {
    plain(root) && super::files::AREAS.iter().any(|area| root.starts_with(dir.join(area)))
}

/// An absolute path without `.` or `..`.
fn plain(path: &Path) -> bool {
    path.is_absolute() && path.components().all(|part| matches!(part, Component::RootDir | Component::Normal(_)))
}

fn denied(path: &Path) -> FilesReply {
    FilesReply::failed(FileError::Denied(format!("{} isn't in a folder this agent may read.", path.display())))
}

/// `then`, when `path` is readable for these places and, with every link
/// in it resolved, still is.
fn checked(places: &Places, path: &Path, then: impl FnOnce() -> FilesReply) -> FilesReply {
    if !places.readable(path) {
        return denied(path);
    }
    match std::fs::canonicalize(path) {
        Ok(real) if places.readable(&real) => then(),
        Ok(_) => denied(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            FilesReply::failed(FileError::Missing(format!("{} isn't there.", path.display())))
        }
        Err(error) => FilesReply::failed(FileError::Failed(format!("Can't open {}: {error}", path.display()))),
    }
}

fn read_opened(dir: &Path, places: &Places, path: &Path) -> FilesReply {
    if !in_areas(dir, path) || !places.readable(path) {
        return denied(path);
    }
    let (file, metadata) = match super::files::open(dir, path) {
        Ok(opened) => opened,
        Err(why) if why.starts_with("No such file:") => return FilesReply::failed(FileError::Missing(why)),
        Err(why) => return FilesReply::failed(FileError::Denied(why)),
    };
    if !super::files::real_path(&file).is_some_and(|real| in_areas(dir, &real) && places.readable(&real)) {
        return denied(path);
    }
    let too_big = || {
        FilesReply::failed(FileError::Failed(format!(
            "{} is too large to read through this tool (over 8 MiB). Search on its computer instead.",
            path.display()
        )))
    };
    if metadata.len() > READ_MOST {
        return too_big();
    }
    let mut bytes = Vec::new();
    if let Err(error) = file.take(READ_MOST + 1).read_to_end(&mut bytes) {
        return FilesReply::failed(FileError::Failed(format!("Can't read {}: {error}", path.display())));
    }
    if bytes.len() as u64 > READ_MOST {
        return too_big();
    }
    FilesReply::Opened { file: OpenedFile(STANDARD.encode(bytes)) }
}

async fn tool(placed: Placed, args: serde_json::Value, contain: Option<factory_agent::sandbox::Contain>) -> FilesReply {
    if !matches!(placed.kind, ToolKind::ReadFile | ToolKind::ReadImage | ToolKind::WriteFile | ToolKind::EditFile) {
        return FilesReply::failed(FileError::Denied("Only the file tools run this way.".to_owned()));
    }
    let Some(tool) = factory_agent::tools::there(placed, None, contain) else {
        return FilesReply::failed(FileError::Failed("That tool doesn't run on another computer.".to_owned()));
    };
    let (cancel, detach) = (CancellationToken::new(), CancellationToken::new());
    match tool.execute_with(&args, &cancel, &detach, &|_| {}, None).await {
        Ok(result) => FilesReply::Done { result },
        Err(error) => FilesReply::failed(FileError::Failed(error.to_string())),
    }
}

fn entry(path: &Path, metadata: &std::fs::Metadata) -> Entry {
    let kind = if metadata.is_symlink() {
        Kind::Link
    } else if metadata.is_dir() {
        Kind::Folder
    } else if metadata.is_file() {
        Kind::File
    } else {
        Kind::Other
    };
    let modified_ms = metadata
        .modified()
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX));
    Entry { path: path.to_path_buf(), kind, size: if metadata.is_file() { metadata.len() } else { 0 }, modified_ms }
}

fn stat(path: &Path) -> FilesReply {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => FilesReply::Stat { entry: entry(path, &metadata) },
        Err(error) => FilesReply::failed(FileError::Failed(format!("Can't read {}: {error}", path.display()))),
    }
}

/// A folder's entries, breadth first, links listed but never followed.
fn list(path: &Path, depth: u8, most: u32) -> FilesReply {
    let (depth, most) = (depth.clamp(1, DEPTH_MOST), most.clamp(1, LIST_MOST) as usize);
    let mut entries = Vec::new();
    let mut level = vec![path.to_path_buf()];
    for _ in 0..depth {
        let mut next = Vec::new();
        for folder in level {
            let Ok(read) = std::fs::read_dir(&folder) else { continue };
            let mut found: Vec<_> = read.flatten().collect();
            found.sort_by_key(std::fs::DirEntry::file_name);
            for child in found {
                if entries.len() == most {
                    return FilesReply::Listed { entries, truncated: true };
                }
                let Ok(metadata) = std::fs::symlink_metadata(child.path()) else { continue };
                if metadata.is_dir() {
                    next.push(child.path());
                }
                entries.push(entry(&child.path(), &metadata));
            }
        }
        level = next;
    }
    FilesReply::Listed { entries, truncated: false }
}

fn tail(path: &Path, bytes: u64) -> FilesReply {
    let bytes = bytes.clamp(1, TAIL_MOST);
    let read = || -> std::io::Result<(String, bool)> {
        let mut file = std::fs::File::open(path)?;
        let size = file.metadata()?.len();
        let from = size.saturating_sub(bytes);
        std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(from))?;
        let mut buffer = Vec::new();
        file.take(bytes).read_to_end(&mut buffer)?;
        Ok((String::from_utf8_lossy(&buffer).into_owned(), from > 0))
    };
    match read() {
        Ok((text, truncated)) => FilesReply::Text { text, truncated },
        Err(error) => FilesReply::failed(FileError::Failed(format!("Can't read {}: {error}", path.display()))),
    }
}

/// The bytes and files under `path`, links not followed, up to
/// `most_files` files.
fn du(path: &Path, most_files: u32) -> FilesReply {
    let most = u64::from(most_files.max(1));
    let (mut bytes, mut files) = (0u64, 0u64);
    let mut folders = vec![path.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(read) = std::fs::read_dir(&folder) else { continue };
        for child in read.flatten() {
            let Ok(metadata) = std::fs::symlink_metadata(child.path()) else { continue };
            if metadata.is_dir() {
                folders.push(child.path());
            } else if metadata.is_file() {
                files += 1;
                bytes += metadata.len();
                if files >= most {
                    return FilesReply::Usage { bytes, files, truncated: true };
                }
            }
        }
    }
    FilesReply::Usage { bytes, files, truncated: false }
}

struct Search {
    roots: Vec<PathBuf>,
    pattern: String,
    fixed: bool,
    ignore_case: bool,
    globs: Vec<String>,
    files_only: bool,
    most: u32,
    within_ms: u32,
}

impl Search {
    /// Runs ripgrep here (the worker's own, beside it), stopped at its
    /// time or once it found enough.
    async fn run(self, dir: &Path) -> FilesReply {
        let most = self.most.clamp(1, MATCHES_MOST) as usize;
        let within = Duration::from_millis(u64::from(self.within_ms)).min(WITHIN_MOST).max(Duration::from_millis(100));
        let rg = [dir.join("bin/tools/rg")].into_iter().find(|rg| rg.is_file()).unwrap_or_else(|| PathBuf::from("rg"));
        let mut command = tokio::process::Command::new(rg);
        command.args(["--no-config", "--no-follow", "--max-filesize", "10M", "--max-columns", "400", "--max-columns-preview"]);
        if self.files_only {
            command.arg("--files");
        } else {
            command.args(["--json", "--no-messages"]);
            if self.fixed {
                command.arg("--fixed-strings");
            }
            if self.ignore_case {
                command.arg("--ignore-case");
            }
        }
        for glob in &self.globs {
            command.arg("--glob").arg(glob);
        }
        if !self.files_only {
            command.arg("--regexp").arg(&self.pattern);
        }
        command.arg("--").args(&self.roots);
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let Ok(mut child) = command.spawn() else {
            return FilesReply::failed(FileError::Failed("ripgrep isn't there to search with.".to_owned()));
        };
        let Some(stdout) = child.stdout.take() else { return FilesReply::failed(FileError::Failed("ripgrep said nothing.".to_owned())) };
        let mut lines = tokio::io::AsyncBufReadExt::lines(tokio::io::BufReader::new(stdout));
        let (mut matches, mut files, mut truncated) = (Vec::new(), Vec::new(), false);
        let read = async {
            while let Ok(Some(line)) = lines.next_line().await {
                if matches.len() + files.len() == most {
                    truncated = true;
                    break;
                }
                if self.files_only {
                    files.push(PathBuf::from(line));
                } else if let Some(found) = matched(&line) {
                    matches.push(found);
                }
            }
        };
        let timed_out = tokio::time::timeout(within, read).await.is_err();
        let _ = child.start_kill();
        FilesReply::Matches { matches, files, truncated, timed_out }
    }
}

/// A match from one line of ripgrep's JSON.
fn matched(line: &str) -> Option<Match> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    if value.get("type")?.as_str()? != "match" {
        return None;
    }
    let data = value.get("data")?;
    let path = data.get("path")?.get("text")?.as_str()?;
    let text = data.get("lines")?.get("text")?.as_str().unwrap_or_default();
    let text: String = text.trim_end_matches(['\n', '\r']).chars().take(LINE_MOST).collect();
    Some(Match { path: PathBuf::from(path), line: data.get("line_number")?.as_u64()?, text })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn places(dir: &Path) -> Places {
        Places { cwd: dir.join("workspace"), ..Places::default() }
    }

    #[tokio::test]
    async fn a_worker_runs_operations_only_in_its_agents_folders_and_sends_back_results() {
        let dir = std::env::temp_dir().join(format!("worker-ops-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp");
        let dir = std::fs::canonicalize(&dir).expect("real");
        let workspace = dir.join("workspace");
        std::fs::create_dir_all(workspace.join("notes")).expect("folders");
        std::fs::write(workspace.join("notes/a.md"), "alpha\nneedle here\n").expect("a");
        std::fs::write(workspace.join("notes/b.md"), "beta\n").expect("b");
        std::fs::write(dir.join("key"), "the worker's key").expect("key");
        std::os::unix::fs::symlink(dir.join("key"), workspace.join("key")).expect("a link to it");
        let ask = |op: FileOp| run(&dir, FilesCall { asker: "mei".into(), places: places(&dir), op }, None);

        // Its own folder: listed, counted, its end read, searched there.
        let FilesReply::Listed { entries, truncated: false } = ask(FileOp::List { path: workspace.clone(), depth: 2, most: 100 }).await
        else {
            panic!("listed")
        };
        let names: Vec<_> = entries.iter().map(|entry| entry.path.strip_prefix(&workspace).expect("inside").to_owned()).collect();
        assert_eq!(names, [PathBuf::from("key"), "notes".into(), "notes/a.md".into(), "notes/b.md".into()]);
        assert!(matches!(
            ask(FileOp::Du { path: workspace.join("notes"), most_files: 10 }).await,
            FilesReply::Usage { bytes: 23, files: 2, truncated: false }
        ));
        let FilesReply::Text { text, truncated: true } = ask(FileOp::Tail { path: workspace.join("notes/a.md"), bytes: 12 }).await else {
            panic!("tail")
        };
        assert_eq!(text, "needle here\n");
        let search = FileOp::Search {
            roots: vec![workspace.clone()],
            pattern: "needle".into(),
            fixed: true,
            ignore_case: false,
            globs: Vec::new(),
            files_only: false,
            most: 10,
            within_ms: 10_000,
        };
        match ask(search).await {
            FilesReply::Matches { matches, .. } => {
                assert_eq!(matches, [Match { path: workspace.join("notes/a.md"), line: 2, text: "needle here".into() }]);
            }
            FilesReply::Failed { error: FileError::Failed(why) } if why.contains("ripgrep") => {}
            other => panic!("{other:?}"),
        }
        let read = |path: &str| FileOp::ReadOpened { path: workspace.join(path) };
        let FilesReply::Opened { file } = ask(read("notes/b.md")).await else { panic!("file not read") };
        assert_eq!(file.decode().as_deref(), Some(&b"beta\n"[..]));
        let missing = ask(read("notes/missing.md")).await;
        assert!(matches!(missing, FilesReply::Failed { error: FileError::Missing(_) }), "{missing:?}");
        let denied_read = ask(read("key")).await;
        assert!(matches!(denied_read, FilesReply::Failed { error: FileError::Denied(_) }), "{denied_read:?}");
        let outside = ask(FileOp::ReadOpened { path: dir.join("key") }).await;
        assert!(matches!(outside, FilesReply::Failed { error: FileError::Denied(_) }), "{outside:?}");
        let private = dir.join("agents/peer");
        std::fs::create_dir_all(&private).expect("private folder");
        std::fs::write(private.join("file.txt"), "private text").expect("private file");
        std::os::unix::fs::symlink(&private, workspace.join("alias")).expect("a link to the private folder");
        let alias = ask(read("alias/file.txt")).await;
        assert!(matches!(alias, FilesReply::Failed { error: FileError::Denied(_) }), "{alias:?}");
        let large = workspace.join("large.txt");
        std::fs::write(&large, "first line\n").expect("large file");
        std::fs::OpenOptions::new().write(true).open(&large).expect("open large file").set_len(READ_MOST + 1).expect("grow it");
        let refused = ask(read("large.txt")).await;
        assert!(matches!(&refused, FilesReply::Failed { error: FileError::Failed(why) }
            if why.contains("over 8 MiB") && !why.contains("first line")), "{refused:?}");

        // Never its key, by name or through a link, nor a place outside
        // its agents' folders, whatever home says.
        assert!(matches!(
            ask(FileOp::Tail { path: dir.join("key"), bytes: 100 }).await,
            FilesReply::Failed { error: FileError::Denied(_) }
        ));
        assert!(matches!(
            ask(FileOp::Tail { path: workspace.join("key"), bytes: 100 }).await,
            FilesReply::Failed { error: FileError::Denied(_) }
        ));
        assert!(matches!(ask(FileOp::Stat { path: workspace.join("../key") }).await, FilesReply::Failed { error: FileError::Denied(_) }));
        let wide = Places { cwd: dir.clone(), ..Places::default() };
        let asked = run(&dir, FilesCall { asker: "mei".into(), places: wide, op: FileOp::Stat { path: dir.join("key") } }, None).await;
        assert!(matches!(asked, FilesReply::Failed { error: FileError::Denied(_) }), "{asked:?}");
        let tool = ask(FileOp::Tool { kind: ToolKind::Bash, args: serde_json::json!({"command": "cat ../key"}) }).await;
        assert!(matches!(tool, FilesReply::Failed { error: FileError::Denied(_) }), "{tool:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
