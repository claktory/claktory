//! What home and a worker say on `claktory-worker/1`: one request on a
//! stream of its own, JSON after its length (4 bytes, big-endian), answered
//! the same way. The worker opens the first stream (its hello); after that
//! either side opens one per request.

use std::path::PathBuf;

use iroh::endpoint::{RecvStream, SendStream};
use serde::de::DeserializeOwned;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// The worker link's ALPN, a worker's only one: never a device's.
pub const ALPN: &[u8] = b"claktory-worker/1";

/// How home closes a worker's link when its computer is removed: the worker
/// forgets where home is and stops.
pub const REMOVED: u32 = 2;

/// How home closes a host's link once the host moved to another home
/// (`Op::Rehome`): it keeps where its new home is.
pub const HANDED_OVER: u32 = 3;

/// What a worker joins as.
pub const ROLE_WORKER: &str = "worker";

/// What a host joins as: it runs whole Claktories, never agents' tools.
pub const ROLE_HOST: &str = "host";

/// At most this big, a frame either way in this version: a tool's result,
/// an image read with read_image included.
pub(crate) const MOST: usize = 32 * 1024 * 1024;

/// At most this big, a frame that isn't a tool's result or update.
pub(crate) const SMALL: usize = 256 * 1024;

/// The worker's first frame, each time it connects.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Hello {
    /// Its version (`update::VERSION` there).
    pub version: String,
    pub role: String,
    pub os: String,
    pub host_name: String,
    /// Where it keeps its agents' folders.
    pub root: String,
    pub disk_free: u64,
    /// A host's container runtime and disk mode ("podman, quota"); empty
    /// for a worker, or a host with none it can use.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub runtime: String,
    /// Only when it joins: the computer and its join code's token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join: Option<Join>,
    /// It updates itself to home's version (`computers::update`); workers
    /// from before that don't say, and are updated by the person.
    #[serde(default)]
    pub updates: bool,
    /// It's a new worker tried before it's used (`update::trial`): let in,
    /// but never this computer's link.
    #[serde(default)]
    pub trial: bool,
    /// The file operations it takes (`ops::FILES`); 0 from workers before
    /// them.
    #[serde(default)]
    pub files: u32,
    /// What it does with home's branches (`repos::BRANCHES`); 0 from
    /// workers that keep only main.
    #[serde(default)]
    pub git: u32,
    /// Whether it can contain its agents' commands; one that doesn't say
    /// can't.
    #[serde(default)]
    pub containing: Containing,
}

/// Whether a worker can contain its agents' commands now
/// (`sandbox::worker_availability`): if not, why, and the command that
/// would make it able to, when one would.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Containing {
    pub able: bool,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub setup: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Join {
    pub computer: String,
    pub token: String,
}

/// Home's answer to a hello.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Welcome {
    /// In, as this computer. `update_to`: home's version, when the worker's
    /// differs; nothing else changes its version.
    /// `contain`: whether home contains its agents' commands now
    /// (`Request::Contain` says when that changes).
    Joined {
        computer: String,
        name: String,
        version: String,
        update_to: Option<String>,
        #[serde(default)]
        contain: bool,
    },
    /// Not let in; the connection closes. `removed`: its key was a
    /// computer's that was removed, so it stops for good.
    Refused { why: String, removed: bool },
}

/// What the worker tells home, a stream each, answered with `{}`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "body", rename_all = "snake_case")]
pub(crate) enum Report {
    /// How it is, now and then.
    Status {
        disk_free: u64,
        #[serde(default)]
        containing: Containing,
    },
    /// A background task of an agent placed there ended.
    TaskFinished { agent: String, finished: Finished },
    /// It's updating itself to home's version (`computers::update`).
    Updating { version: String },
    /// Its update to `version` didn't take, and why: it carries on as it
    /// was, and doesn't try that version again.
    UpdateFailed { version: String, why: String },
}

/// What home asks of the worker, a stream each.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "body", rename_all = "snake_case")]
pub(crate) enum Request {
    /// Runs one call of an agent's coding tool; the stream then carries
    /// `Control` home's way and `Reply` frames back until `Reply::Done`.
    Tool(Box<ToolCall>),
    /// Stops an agent's background task; answered with `{}`.
    StopTask { agent: String, task: String },
    /// Where a repository there stands: answered with `RepoState`.
    RepoState { repo: String, main: String, branch: String },
    /// Brings a repository there up to date with home's main branch: a
    /// bundle of it follows, the stream's bytes to its end. Answered with
    /// `Answer`.
    RepoSync { repo: String, main: String },
    /// Sets the repository's `refs/remotes/home/*` there to `heads`, home's
    /// branches of those names, and no others; when `bundle`, a bundle of
    /// what it lacks follows, the stream's bytes to its end. Answered with
    /// `Answer`.
    RepoHeads { repo: String, heads: Vec<Head>, bundle: bool },
    /// Makes an agent's own checkout there, on its branch from main if the
    /// branch is new. Answered with `Answer`.
    Worktree { repo: String, agent: String, name: String, branch: String, main: String },
    /// A bundle of a branch there, and of the branches `also`, without
    /// what `not` holds: answered with `Answer`, then, when it's Ok, the
    /// bundle's bytes to the stream's end.
    Bundle {
        repo: String,
        branch: String,
        not: Vec<String>,
        #[serde(default)]
        also: Vec<String>,
    },
    /// An agent's checkout moving there: a bundle of its branch, and of its
    /// work not committed when `work` names that commit, follows, the
    /// stream's bytes to its end. Answered with `Answer`.
    Arrive { repo: String, agent: String, name: String, branch: String, work: Option<String> },
    /// An agent's checkout moving away: answered with `Answer`, then, when
    /// it's Ok, a bundle of its branch and its work not committed, without
    /// what `not` holds, to the stream's end.
    Depart { repo: String, agent: String, name: String, branch: String, not: Vec<String> },
    /// Removes an agent's checkout there and its branch, once they came
    /// home. Answered with `Answer`.
    Forget { repo: String, agent: String, name: String, branch: String },
    /// Rebases an agent's checkout there onto main, or home's branch
    /// `onto` there, and runs the project's check in it, stopped when home
    /// stops reading. Answered with `trees::queue::Prepared`.
    Prepare { repo: String, agent: String, name: String, main: String, onto: Option<String>, check: Option<crate::trees::queue::Check> },
    /// An agent's next task there comes after task-`after`. Answered with
    /// `Answer`.
    TasksAfter { agent: String, after: u64 },
    /// Runs a monitor's check: its command in `folder`, with the secrets it
    /// named. Answered with `CheckDone`.
    Check(Box<CheckCall>),
    /// The files under `paths` and how they are (a files monitor): answered
    /// with a map of path to (size, modified ms).
    Snapshot { paths: Vec<String>, glob: Option<String> },
    /// A watch monitor's process there: started when `start` and it isn't
    /// running, and its log's whole lines from byte `from`. Answered with
    /// `WatchState`.
    WatchPoll { agent: String, monitor: u32, command: String, folder: PathBuf, start: bool, from: u64 },
    /// Stops a watch monitor's process there; answered with `{}`.
    StopWatch { agent: String, monitor: u32 },
    /// Whether the worker is there; answered with `{}`.
    Ping,
    /// Reads a file there for the person's viewer; answered with the
    /// FileContent's protobuf bytes, then the end of the stream.
    ReadFile(Box<super::files::FileRead>),
    /// Where the paths an agent wrote are from its `folder` there, and
    /// what's there; answered with (path, AgentPathKind) each.
    Resolve { folder: PathBuf, paths: Vec<String> },
    /// What a review card's file holds: "<size>:<sha256>", '' unread.
    Fingerprint { path: PathBuf },
    /// A file operation for an agent (`ops`): answered with `FilesReply`.
    Files(Box<super::ops::FilesCall>),
    /// Review cards' files' sizes and change times, None each unread.
    Stamps { paths: Vec<PathBuf> },
    /// An agent's checkout at `root` there, listed for the explorer;
    /// answered with `files::Listing`.
    List { root: PathBuf, view: crate::config::FolderView },
    /// Writes the person's accepted change to a text file there, if it
    /// still holds the version `expected_sha256`; answered with
    /// Result<new SHA-256, why not>.
    Write { path: PathBuf, expected_sha256: String, text: String },
    /// Copies an attachment into the agent's uploads folder there, from
    /// the rest of the stream; answered with `Placed`.
    Put { agent: String, date: String, name: String },
    /// This computer's numbers for Resources (`resources::serve`).
    Sample,
    /// Runs a command card's command there (`cards::serve`).
    Card(Box<super::cards::CardCall>),
    /// Home contains its agents' commands from now on, or not: what runs
    /// there uncontained stops when it turns on. Answered with `{}`, then
    /// a `Report::Status` saying whether it can.
    Contain { on: bool },
    /// What a host does with the Claktories it runs (`deploy`): the one
    /// request a host answers besides Ping, and one a worker never does.
    Claktory(Box<super::deploy::Op>),
    /// How many heavy jobs its agents run at once, 0 for automatic;
    /// answered with `{}`.
    HeavySlots { slots: u32 },
}

/// A request as home sends it (`Link`): with whether what it starts there
/// runs contained. Only `Link` makes one, so no request goes without.
#[derive(Serialize)]
struct Sent<'a> {
    contain: bool,
    request: &'a Request,
}

/// A request as the worker reads it (`Sent`).
#[derive(Deserialize)]
pub(crate) struct Received {
    pub contain: bool,
    pub request: Request,
}

/// A worker's link, as home asks things of it: each request says whether
/// to contain what it starts, as home's setting was when the link was
/// taken (`Computers::link`), the one place that's decided.
#[derive(Clone)]
pub(crate) struct Link {
    connection: iroh::endpoint::Connection,
    contain: bool,
}

impl Link {
    pub(crate) fn new(connection: iroh::endpoint::Connection, contain: bool) -> Link {
        Link { connection, contain }
    }

    /// A stream of its own for `request`, sent on it.
    pub(crate) async fn open(&self, request: &Request) -> Result<(SendStream, RecvStream), String> {
        let (mut send, receive) = self.connection.open_bi().await.map_err(|error| error.to_string())?;
        write(&mut send, &Sent { contain: self.contain, request }).await?;
        Ok((send, receive))
    }

    /// `request`, answered with one frame of at most `most` bytes.
    pub(crate) async fn ask<T: DeserializeOwned>(&self, request: &Request, most: usize) -> Result<T, String> {
        let (mut send, mut receive) = self.open(request).await?;
        let _ = send.finish();
        read::<T>(&mut receive, most).await
    }
}

impl std::ops::Deref for Link {
    type Target = iroh::endpoint::Connection;

    fn deref(&self) -> &iroh::endpoint::Connection {
        &self.connection
    }
}

/// Where an attachment was copied there, or why it wasn't.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Placed {
    pub path: Option<String>,
    pub error: Option<String>,
}

/// A monitor's check, run there.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct CheckCall {
    pub agent: String,
    pub folder: PathBuf,
    pub command: String,
    /// When the monitor last fired (or was set), in seconds since 1970.
    pub last_fired: i64,
    pub secrets: Vec<Secret>,
}

/// How a check ran there.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct CheckDone {
    pub code: Option<i32>,
    pub output: String,
    /// Why it couldn't run, or ran out of time.
    pub failed: Option<String>,
}

/// A watch monitor's process there, and what it wrote.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct WatchState {
    pub running: bool,
    /// Started by this poll.
    pub started: bool,
    /// Its log's size.
    pub size: u64,
    pub lines: Vec<String>,
    /// Where the lines read end, in its log.
    pub read_to: u64,
    /// Why it couldn't start.
    pub error: Option<String>,
}

/// Where a repository there stands.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RepoState {
    /// Its main branch's commit; None when there's no repository yet.
    pub main: Option<String>,
    /// The branch's commit, if it's there.
    pub branch: Option<String>,
    /// Home's branches as home last sent them (`refs/remotes/home/*`).
    #[serde(default)]
    pub home: Vec<Head>,
    /// Its own branches (`refs/heads/*`).
    #[serde(default)]
    pub local: Vec<Head>,
}

/// A branch and its commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Head {
    pub name: String,
    pub id: String,
}

/// Done, or why not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Answer {
    pub error: Option<String>,
}

impl Answer {
    pub(crate) fn of(result: Result<(), String>) -> Answer {
        Answer { error: result.err() }
    }

    pub(crate) fn into_result(self) -> Result<(), String> {
        self.error.map_or(Ok(()), Err)
    }
}

/// RepoSync's answer: an `Answer`, with the agents whose checkouts there
/// had main checked out and were detached for it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Synced {
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detached: Vec<String>,
}

/// One call of an agent's coding tool.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ToolCall {
    /// Home's id for the call, the same each time it's sent: a worker runs
    /// it once (see `Reply::Again`).
    #[serde(default)]
    pub id: String,
    pub agent: String,
    pub tool: factory_agent::tools::Placed,
    pub args: serde_json::Value,
    #[serde(default)]
    pub opened_read: bool,
    /// The secrets the command named and its agent was given, resolved at
    /// home for this call alone.
    #[serde(default)]
    pub secrets: Vec<Secret>,
    /// The heavy jobs the person set for this computer, 0 for automatic.
    #[serde(default)]
    pub heavy_slots: u32,
}

/// One variable of a secret, for one command.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Secret {
    pub secret: String,
    pub variable: String,
    pub value: String,
    pub file: bool,
    pub public: bool,
    pub binary: bool,
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Secret").field("secret", &self.secret).field("variable", &self.variable).finish_non_exhaustive()
    }
}

impl From<&factory_agent::secrets::SecretVariable> for Secret {
    fn from(variable: &factory_agent::secrets::SecretVariable) -> Secret {
        Secret {
            secret: variable.secret.clone(),
            variable: variable.variable.clone(),
            value: variable.value.as_str().to_owned(),
            file: variable.file,
            public: variable.public,
            binary: variable.binary,
        }
    }
}

impl From<Secret> for factory_agent::secrets::SecretVariable {
    fn from(secret: Secret) -> factory_agent::secrets::SecretVariable {
        factory_agent::secrets::SecretVariable {
            secret: secret.secret,
            variable: secret.variable,
            value: zeroize::Zeroizing::new(secret.value),
            file: secret.file,
            public: secret.public,
            binary: secret.binary,
        }
    }
}

/// What home says during a tool call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Control {
    /// Move the command to the background, as its timeout would.
    Detach,
    /// Stop it.
    Cancel,
    /// What became of the output the worker sent to save (`Reply::Save`):
    /// the saved secret's record, or why nothing was saved.
    Saved { record: Option<String>, error: Option<String> },
}

/// What the worker says during a tool call.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "body", rename_all = "snake_case")]
pub(crate) enum Reply {
    /// The worker has the call, first of all: from here on it may run, so
    /// it's never sent again.
    Taken,
    /// The worker had this call already (it was sent again after its link
    /// dropped): it ran then, and isn't run again.
    Again,
    /// Its output so far.
    Update(factory_agent::types::ToolResult),
    /// The command ran with its secrets (for the vault's log).
    Used { secrets: Vec<String>, command: String, task: Option<String>, started: u64 },
    /// It went on in the background as this task.
    TaskStarted(Task),
    /// Its result, or why it failed.
    Done { result: Option<factory_agent::types::ToolResult>, error: Option<String> },
    OpenedText { path: std::path::PathBuf, bytes: Output },
    /// The command's whole output, to save as a new secret (its bash
    /// call's `save_as`): home saves it and answers with `Control::Saved`.
    Save(Output),
}

/// Private bytes on a tool stream, as hex, wiped on drop and never shown or logged.
#[derive(Clone)]
pub(crate) struct Output(pub Zeroizing<String>);

impl Output {
    pub(crate) fn of(bytes: &[u8]) -> Output {
        let mut hex = Zeroizing::new(String::with_capacity(bytes.len() * 2));
        for byte in bytes {
            hex.push(char::from(b"0123456789abcdef"[usize::from(byte >> 4)]));
            hex.push(char::from(b"0123456789abcdef"[usize::from(byte & 15)]));
        }
        Output(hex)
    }

    /// The output's bytes; None when it isn't hex.
    pub(crate) fn bytes(&self) -> Option<Zeroizing<Vec<u8>>> {
        let hex = self.0.as_bytes();
        if !hex.len().is_multiple_of(2) {
            return None;
        }
        let digit = |byte: u8| char::from(byte).to_digit(16).and_then(|digit| u8::try_from(digit).ok());
        let mut bytes = Zeroizing::new(Vec::with_capacity(hex.len() / 2));
        for pair in hex.chunks(2) {
            bytes.push((digit(pair[0])? << 4) | digit(pair[1])?);
        }
        Some(bytes)
    }
}

impl std::fmt::Debug for Output {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Output(…)")
    }
}

impl Serialize for Output {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Output {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Output, D::Error> {
        String::deserialize(deserializer).map(|hex| Output(Zeroizing::new(hex)))
    }
}

/// A background task, as `factory_agent::tools::bash::Task`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Task {
    pub id: String,
    pub command: String,
    pub pid: u32,
    pub log: std::path::PathBuf,
    pub started: u64,
    pub folder: std::path::PathBuf,
    pub deadline: u64,
}

impl From<&factory_agent::tools::bash::Task> for Task {
    fn from(task: &factory_agent::tools::bash::Task) -> Task {
        Task {
            id: task.id.clone(),
            command: task.command.clone(),
            pid: task.pid,
            log: task.log.clone(),
            started: task.started,
            folder: task.folder.clone(),
            deadline: task.deadline,
        }
    }
}

impl From<Task> for factory_agent::tools::bash::Task {
    fn from(task: Task) -> factory_agent::tools::bash::Task {
        factory_agent::tools::bash::Task {
            id: task.id,
            command: task.command,
            pid: task.pid,
            log: task.log,
            started: task.started,
            folder: task.folder,
            deadline: task.deadline,
        }
    }
}

/// A background task that ended, as `factory_agent::tools::bash::Finished`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Finished {
    pub id: String,
    pub command: String,
    pub log: std::path::PathBuf,
    pub status: String,
    pub tail: String,
    pub seconds: Option<f64>,
}

impl From<factory_agent::tools::bash::Finished> for Finished {
    fn from(done: factory_agent::tools::bash::Finished) -> Finished {
        Finished { id: done.id, command: done.command, log: done.log, status: done.status, tail: done.tail, seconds: done.seconds }
    }
}

/// Writes one frame.
pub(crate) async fn write<T: Serialize>(send: &mut SendStream, value: &T) -> Result<(), String> {
    write_within(send, value, 0).await
}

/// As `write`, made in a buffer of `room` bytes to start with, wiped when
/// it's dropped: room enough leaves no copy of a value behind.
pub(crate) async fn write_within<T: Serialize>(send: &mut SendStream, value: &T, room: usize) -> Result<(), String> {
    let mut body = Zeroizing::new(Vec::with_capacity(room));
    serde_json::to_writer(&mut *body, value).map_err(|error| error.to_string())?;
    if body.len() > MOST {
        return Err("a frame too big to send".to_owned());
    }
    send.write_all(&(body.len() as u32).to_be_bytes()).await.map_err(|error| error.to_string())?;
    send.write_all(&body).await.map_err(|error| error.to_string())
}

/// Whether the worker on `connection` is there: a Ping, which starts
/// nothing, answered with `{}`.
pub(crate) async fn ping(connection: &iroh::endpoint::Connection) -> Result<(), String> {
    Link::new(connection.clone(), false).ask::<serde_json::Value>(&Request::Ping, 1024).await.map(drop)
}

/// Copies the file at `path` to the stream, then finishes it.
pub(crate) async fn send_file(send: &mut SendStream, path: &std::path::Path) -> Result<(), String> {
    let mut file = tokio::fs::File::open(path).await.map_err(|error| error.to_string())?;
    tokio::io::copy(&mut file, send).await.map_err(|error| error.to_string())?;
    send.finish().map_err(|error| error.to_string())
}

/// Reads the rest of the stream into a new file at `path`, made 0600, of
/// at most `most` bytes.
pub(crate) async fn receive_file(receive: &mut RecvStream, path: &std::path::Path, most: u64) -> Result<(), String> {
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let file = options.open(path).await.map_err(|error| error.to_string())?;
    receive_into(receive, file, most).await
}

/// The rest of the stream into `file`, at most `most` bytes.
pub(crate) async fn receive_into(receive: &mut RecvStream, mut file: tokio::fs::File, most: u64) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;
    let mut total = 0u64;
    while let Some(chunk) = receive.read_chunk(64 * 1024).await.map_err(|error| error.to_string())? {
        total += chunk.len() as u64;
        if total > most {
            return Err(format!("more than {most} bytes"));
        }
        file.write_all(&chunk).await.map_err(|error| error.to_string())?;
    }
    file.flush().await.map_err(|error| error.to_string())
}

/// Reads one frame of at most `most` bytes; None when the stream ended
/// cleanly before it.
pub(crate) async fn next<T: DeserializeOwned>(receive: &mut RecvStream, most: usize) -> Result<Option<T>, String> {
    let mut length = [0u8; 4];
    match receive.read_exact(&mut length).await {
        Ok(()) => {}
        Err(iroh::endpoint::ReadExactError::FinishedEarly(0)) => return Ok(None),
        Err(error) => return Err(error.to_string()),
    }
    body(receive, u32::from_be_bytes(length) as usize, most).await.map(Some)
}

async fn body<T: DeserializeOwned>(receive: &mut RecvStream, length: usize, most: usize) -> Result<T, String> {
    if length > most.min(MOST) {
        return Err(format!("a frame of {length} bytes, more than {most}"));
    }
    let mut body = Zeroizing::new(vec![0u8; length]);
    receive.read_exact(&mut body).await.map_err(|error| error.to_string())?;
    serde_json::from_slice(&body).map_err(|error| format!("a frame that doesn't read: {error}"))
}

/// Reads one frame of at most `most` bytes.
pub(crate) async fn read<T: DeserializeOwned>(receive: &mut RecvStream, most: usize) -> Result<T, String> {
    let mut length = [0u8; 4];
    receive.read_exact(&mut length).await.map_err(|error| error.to_string())?;
    body(receive, u32::from_be_bytes(length) as usize, most).await
}
