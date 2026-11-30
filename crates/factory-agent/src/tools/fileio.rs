//! How the file tools reach the disk: in this process,
//! or, while the agent's commands are contained, in a helper inside its
//! sandbox (`<exe> sandboxed … -- <exe> file-io OP PATH`), so the kernel
//! decides what they may open at the moment they open it, and nothing can
//! swap a path between a check and the open. Each call is one short
//! process; the helper does one operation and says how it went.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ExitCode, Stdio};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::sandbox::Contained;

/// Where a file tool's call does its reading and writing.
#[derive(Clone, Copy)]
pub enum Io<'a> {
    /// In this process.
    Here,
    /// In the helper, contained as the agent's commands are.
    Contained(&'a Contained),
}

/// A failed operation: which step (`open`, `stat`, `mkdir`, `rename`) and
/// the error, as the tool's message names them.
#[derive(Debug)]
pub struct Failed {
    pub step: &'static str,
    pub error: std::io::Error,
    /// The temp file a failed rename moved from, when it's known.
    pub from: Option<PathBuf>,
}

impl Failed {
    fn new(step: &'static str, error: std::io::Error) -> Failed {
        Failed { step, error, from: None }
    }
}

/// The file's bytes.
pub async fn read(io: Io<'_>, path: &Path) -> Result<Vec<u8>, Failed> {
    match io {
        Io::Here => tokio::fs::read(path).await.map_err(|error| Failed::new("open", error)),
        Io::Contained(contained) => helper(contained, "read", path, None).await,
    }
}

pub const OPENED_READ_MOST: u64 = 8 * 1024 * 1024;

pub async fn read_opened(io: Io<'_>, path: &Path) -> Result<zeroize::Zeroizing<Vec<u8>>, Failed> {
    match io {
        Io::Here => {
            let path = path.to_path_buf();
            tokio::task::spawn_blocking(move || read_opened_here(&path))
                .await
                .map_err(|error| Failed::new("open", std::io::Error::other(error)))?
        }
        Io::Contained(contained) => helper(contained, "read-opened", path, None).await.map(zeroize::Zeroizing::new),
    }
}

fn read_opened_here(path: &Path) -> Result<zeroize::Zeroizing<Vec<u8>>, Failed> {
    let failed = |error| Failed::new("open", error);
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(failed)?;
    let meta = file.metadata().map_err(failed)?;
    if !meta.is_file() {
        return Err(failed(std::io::Error::other("Not a regular file.")));
    }
    let too_large = || failed(std::io::Error::other("Over 8 MiB. Search on the computer holding the file instead."));
    if meta.len() > OPENED_READ_MOST {
        return Err(too_large());
    }
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    file.take(OPENED_READ_MOST + 1).read_to_end(&mut bytes).map_err(failed)?;
    if bytes.len() as u64 > OPENED_READ_MOST {
        return Err(too_large());
    }
    Ok(bytes)
}

/// Its size; Err when it isn't there or can't be looked at.
pub async fn size(io: Io<'_>, path: &Path) -> Result<u64, Failed> {
    match io {
        Io::Here => tokio::fs::metadata(path).await.map(|meta| meta.len()).map_err(|error| Failed::new("stat", error)),
        Io::Contained(contained) => {
            let said = helper(contained, "size", path, None).await?;
            String::from_utf8_lossy(&said).trim().parse().map_err(|_| Failed::new("stat", std::io::Error::other("no size")))
        }
    }
}

/// Writes it whole, through a new file renamed into place, its folders
/// made as needed.
pub async fn replace(io: Io<'_>, path: &Path, content: &[u8]) -> Result<(), Failed> {
    match io {
        Io::Here => {
            let (path, content) = (path.to_path_buf(), content.to_vec());
            tokio::task::spawn_blocking(move || replace_here(&path, &content))
                .await
                .map_err(|error| Failed::new("open", std::io::Error::other(error)))?
        }
        Io::Contained(contained) => helper(contained, "replace", path, Some(content)).await.map(drop),
    }
}

/// Writes it in place (an edit).
pub async fn overwrite(io: Io<'_>, path: &Path, content: &[u8]) -> Result<(), Failed> {
    match io {
        Io::Here => tokio::fs::write(path, content).await.map_err(|error| Failed::new("open", error)),
        Io::Contained(contained) => helper(contained, "overwrite", path, Some(content)).await.map(drop),
    }
}

/// `replace`, here: a temp name no one could guess, made new, so nothing
/// planted at it is written through.
fn replace_here(path: &Path, content: &[u8]) -> Result<(), Failed> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| Failed::new("mkdir", error))?;
    }
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    let temp = PathBuf::from(name);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .and_then(|mut file| file.write_all(content))
        .map_err(|error| Failed::new("open", error))
        .and_then(|()| std::fs::rename(&temp, path).map_err(|error| Failed { from: Some(temp.clone()), ..Failed::new("rename", error) }));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

/// Runs the helper for `op` on `path`, `input` on its stdin; what it
/// printed.
async fn helper(contained: &Contained, op: &str, path: &Path, input: Option<&[u8]>) -> Result<Vec<u8>, Failed> {
    let exe = contained.exe.to_string_lossy().into_owned();
    let spawned = crate::sandbox::spawn(&exe, Some(contained), |command| {
        command
            .arg(HELPER)
            .arg(op)
            .arg(path)
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
    });
    let mut child = spawned.map_err(|error| Failed::new("open", error))?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        let input = input.to_vec();
        tokio::spawn(async move {
            let _ = stdin.write_all(&input).await;
        });
    }
    let mut stdout = child.stdout.take().ok_or_else(|| Failed::new("open", std::io::Error::other("no output")))?;
    let mut said = Vec::new();
    let read = stdout.read_to_end(&mut said).await;
    let output = child.wait_with_output().await.map_err(|error| Failed::new("open", error))?;
    read.map_err(|error| Failed::new("open", error))?;
    if output.status.success() {
        return Ok(said);
    }
    Err(failure(&String::from_utf8_lossy(&output.stderr)))
}

/// The helper's subcommand.
pub const HELPER: &str = "file-io";

/// What the helper said went wrong (`<step> <errno> <message>`), as an
/// error; anything else (the sandbox refusing to start it) as it said it.
fn failure(said: &str) -> Failed {
    let line = said.lines().next().unwrap_or("").trim();
    let mut parts = line.splitn(3, ' ');
    let step = match parts.next() {
        Some("stat") => "stat",
        Some("mkdir") => "mkdir",
        Some("rename") => "rename",
        Some("open") => "open",
        _ => return Failed::new("open", std::io::Error::other(said.trim().to_owned())),
    };
    match parts.next().and_then(|errno| errno.parse::<i32>().ok()) {
        Some(errno) if errno > 0 => Failed::new(step, std::io::Error::from_raw_os_error(errno)),
        _ => Failed::new(step, std::io::Error::other(parts.next().unwrap_or("failed").to_owned())),
    }
}

/// The helper itself (`file-io OP PATH`), inside the sandbox: one
/// operation, its result on stdout, or `<step> <errno> <message>` on
/// stderr and exit 1.
pub fn serve(args: &[String]) -> ExitCode {
    let fail = |failed: Failed| {
        eprintln!("{} {} {}", failed.step, failed.error.raw_os_error().unwrap_or(-1), failed.error);
        ExitCode::from(1)
    };
    let [op, path] = args else { return fail(Failed::new("open", std::io::Error::other("usage: file-io OP PATH"))) };
    let path = Path::new(path);
    let input = || {
        let mut bytes = Vec::new();
        std::io::stdin().read_to_end(&mut bytes).map(|_| bytes).map_err(|error| Failed::new("open", error))
    };
    let done = match op.as_str() {
        "read" => std::fs::read(path)
            .map_err(|error| Failed::new("open", error))
            .and_then(|bytes| std::io::stdout().write_all(&bytes).map_err(|error| Failed::new("open", error))),
        "read-opened" => {
            read_opened_here(path).and_then(|bytes| std::io::stdout().write_all(&bytes).map_err(|error| Failed::new("open", error)))
        }
        "size" => std::fs::metadata(path).map_err(|error| Failed::new("stat", error)).map(|meta| println!("{}", meta.len())),
        "replace" => input().and_then(|bytes| replace_here(path, &bytes)),
        "overwrite" => input().and_then(|bytes| std::fs::write(path, bytes).map_err(|error| Failed::new("open", error))),
        _ => Err(Failed::new("open", std::io::Error::other(format!("no such operation: {op}")))),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(failed) => fail(failed),
    }
}
