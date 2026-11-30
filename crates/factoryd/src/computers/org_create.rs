//! An admin agent asks to create an organization (org_create, the
//! Computers extension's tool for admin agents): a card in its
//! conversation (`v1::OrgCreateRequest`) that does exactly what it shows
//! once the person approves it (DecideOrgCreate, person only), and nothing
//! before.
//!
//! - The organization comes from a starter file its door's provider made.
//!   The agent names only its path; this Claktory reads it, never through
//!   a link, a regular file with one link of at most 64 KiB that parses
//!   fully as one. Anything else makes no card and says one fixed thing,
//!   with nothing of what was read, so an agent steered to name another
//!   file learns nothing of it and has nothing imported or deleted. The
//!   person may choose another file on a device (CHOOSE_STARTER): its
//!   bytes come only inside that request, and the card is redrawn from it.
//! - The door's claim in it never shows: not on the card, in an event, a
//!   transcript or a log. The card's digest covers the file's contents.
//! - Every server gets computers_add's rows (where the person's ssh
//!   resolves it, the keys and agent it would use, the host's key, known
//!   or new); a key that conflicts with the person's known_hosts makes no
//!   card.
//! - At approval everything is worked out again, the file read again: if
//!   anything differs, the card shows what it is now and the approval is
//!   refused ("This changed since you read it"). Then the starter file
//!   goes into the vault, held by no agent, and only then is the agent's
//!   file deleted, if it's still the same file (device and inode) that was
//!   read; a failed import leaves it. A file chosen on a device deletes
//!   nothing, and the agent's is left where it was. It's kept only in
//!   memory, never in factory.db, until the card stops waiting; after a
//!   restart the card is worked out from the agent's file again.
//! - One card waits per asker: asking again replaces it (REPLACED).
//! - One server: more join later from the organization's Claktory itself,
//!   so no host ever moves to an endpoint it didn't see written.
//! - Approved, the run (`run`) joins the server as a host, starts the
//!   organization's Claktory, waits for its door and hands the server
//!   over, each step on the card.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use claktory_link::{Key, Principal};
use factory_agent::ToolResult;
use factory_protocol::v1::{
    self, DecideOrgCreateAction as Action, OrgCreateFailure as Failure, OrgCreateState as State, OrgCreateStepKind as StepKind,
    OrgCreateStepState as StepState,
};
use prost::Message as _;
use rusqlite::{OptionalExtension as _, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use super::hostkeys::{self, Status};
use crate::factory::{Factory, RequestError, host_event};
use crate::store::Store;
use crate::transcript::now_ms;

pub(crate) const SCHEMA: &str = "
-- Admin agents' requests to create an organization (org_create): the card
-- in the asker's conversation, and how its run goes once approved.
CREATE TABLE org_create_requests (
    id TEXT PRIMARY KEY,
    -- The agent that asked, whose conversation shows it.
    agent TEXT NOT NULL,
    -- JSON array: the servers' ssh targets as the agent gave them.
    servers TEXT NOT NULL,
    -- The starter file's path as the agent named it.
    path TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    -- The card as shown (v1.OrgCreateRequest, protobuf).
    card BLOB NOT NULL,
    -- JSON: what binds it beyond the card (`Bound`).
    bound TEXT NOT NULL DEFAULT '{}',
    -- pending, approved (under way), done, failed, declined, replaced, or
    -- cleared (/clear closed it unseen; shown as declined)
    state TEXT NOT NULL,
    created INTEGER NOT NULL,
    decided INTEGER,
    comment TEXT NOT NULL DEFAULT '',
    error TEXT NOT NULL DEFAULT '',
    replied INTEGER NOT NULL DEFAULT 0,
    -- The first admin the person gave, when the starter file named none.
    first_admin TEXT NOT NULL DEFAULT '',
    -- Approved: the vault's secret that holds the starter file.
    secret TEXT NOT NULL DEFAULT '',
    -- Once started: the organization's Claktory on the first server, by
    -- its id there.
    member TEXT NOT NULL DEFAULT ''
);
CREATE INDEX org_create_requests_by_agent ON org_create_requests (agent, created);
";

pub(crate) const TOOL: &str = "org_create";

/// The one thing said of a file that isn't a starter file, whatever's
/// wrong with it.
pub(crate) const NOT_STARTER: &str = "That isn't a starter file.";
/// The most a starter file holds.
const MOST: usize = 64 * 1024;
/// Why a request names one server: the others join from the
/// organization's Claktory itself once it runs, never moved from here.
pub(crate) const ONE_SERVER: &str = "Start with one server; add the others from the organization once it runs.";
/// The most characters of the organization's name.
const MOST_NAME: usize = 64;
/// What the organization's Claktory starts as.
const ORG_SIZE: &str = "standard";
/// What a starter file says it is.
const STARTER_KIND: &str = "claktory org starter";

/// A starter file (interface 10 §5), exactly.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Starter {
    pub v: u32,
    pub kind: String,
    pub name: String,
    pub door: Door,
    pub google: crate::org::enroll::Google,
    #[serde(default)]
    pub admins: Vec<String>,
    #[serde(default)]
    pub admission: Admits,
}

/// The door grant from whoever provides the organization's door
/// (interface 06 §A), copied unchanged into its bootstrap file.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Door {
    pub v: u32,
    pub link: String,
    pub relays: Vec<String>,
    pub lookup: String,
    pub door: String,
    pub claim: String,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Admits {
    #[serde(default)]
    pub emails: Vec<String>,
    #[serde(default)]
    pub domains: Vec<String>,
}

fn email(text: &str) -> bool {
    Principal::org_person(text, Key([0; 32])).is_ok()
}

fn https(text: &str) -> bool {
    text.parse::<url::Url>().is_ok_and(|url| claktory_lookup::allowed(&url) && url.host_str().is_some())
}

fn host_of(text: &str) -> String {
    text.parse::<url::Url>().ok().and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_default()
}

fn domain(text: &str) -> bool {
    let text = text.trim();
    !text.is_empty() && text.contains('.') && text.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-'))
}

/// `bytes` as a starter file, every field as it must be; None for anything
/// else, whatever's wrong.
pub(crate) fn parse(bytes: &[u8]) -> Option<Starter> {
    if bytes.len() > MOST {
        return None;
    }
    let starter: Starter = serde_json::from_slice(bytes).ok()?;
    let door = &starter.door;
    let name = starter.name.trim();
    let good = starter.v == 1
        && starter.kind == STARTER_KIND
        && !name.is_empty()
        && name.chars().count() <= MOST_NAME
        && !name.chars().any(|c| c.is_control() || super::shown_badly(c))
        && door.v == 1
        && https(&door.link)
        && https(&door.lookup)
        && https(&door.door)
        && door.relays.iter().all(|relay| https(relay))
        && !door.claim.trim().is_empty()
        && !starter.google.client_ids.is_empty()
        && starter.google.client_ids.iter().all(|id| !id.trim().is_empty())
        && starter.admins.iter().all(|admin| email(admin))
        && starter.admission.emails.iter().all(|admitted| email(admitted))
        && starter.admission.domains.iter().all(|admitted| domain(admitted));
    good.then_some(starter)
}

/// The starter file as read from the agent's path: its bytes, and which
/// file it was, so only that file is deleted: the folder it's in, and the
/// file itself by more than its inode, which Linux gives the next file
/// made as soon as one is deleted.
struct Read {
    bytes: Zeroizing<Vec<u8>>,
    /// The folder it's in, with no link in its path, and which folder it
    /// was: (device, inode).
    folder_path: PathBuf,
    folder: (u64, u64),
    /// The file: device, inode, size, and when its contents and its inode
    /// last changed (seconds and nanoseconds).
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

/// The agent's path, absolute: `~/` is the person's home.
fn path_of(named: &str) -> Option<PathBuf> {
    let named = named.trim();
    let path = match named.strip_prefix("~/") {
        Some(rest) => std::env::home_dir()?.join(rest),
        None => PathBuf::from(named),
    };
    path.is_absolute().then_some(path)
}

/// The file's name in the path the agent gave.
#[cfg(unix)]
fn name_of(path: &Path) -> Option<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt as _;
    std::ffi::CString::new(path.file_name()?.as_bytes()).ok()
}

/// The folder at `path`, opened from the root one folder at a time without
/// following a link at any step, so no folder on the way can have become a
/// link to somewhere else. None for a path with `.` or `..` in it.
#[cfg(unix)]
fn open_folder(path: &Path) -> Option<std::os::fd::OwnedFd> {
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    use std::os::unix::ffi::OsStrExt as _;
    use std::path::Component;
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let root = std::ffi::CString::new("/").ok()?;
    // SAFETY: a NUL-terminated path; the descriptor is owned from here.
    let fd = unsafe { libc::open(root.as_ptr(), flags) };
    if fd < 0 {
        return None;
    }
    // SAFETY: `fd` was just opened and nothing else owns it.
    let mut folder = unsafe { OwnedFd::from_raw_fd(fd) };
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(part) => {
                let part = std::ffi::CString::new(part.as_bytes()).ok()?;
                // SAFETY: an open folder and a NUL-terminated name.
                let fd = unsafe { libc::openat(folder.as_raw_fd(), part.as_ptr(), flags) };
                if fd < 0 {
                    return None;
                }
                // SAFETY: as above.
                folder = unsafe { OwnedFd::from_raw_fd(fd) };
            }
            _ => return None,
        }
    }
    Some(folder)
}

/// The file `name` in `folder`, opened without following a link (nor
/// waiting on a pipe): the file, and what it is.
#[cfg(unix)]
fn open_in(folder: &std::os::fd::OwnedFd, name: &std::ffi::CStr) -> Option<(std::fs::File, std::fs::Metadata)> {
    use std::os::fd::{AsRawFd as _, FromRawFd as _};
    let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
    // SAFETY: an open folder and a NUL-terminated name.
    let fd = unsafe { libc::openat(folder.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return None;
    }
    // SAFETY: `fd` was just opened and nothing else owns it.
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    let metadata = file.metadata().ok()?;
    Some((file, metadata))
}

/// At most `MOST` bytes of `file`; None for more.
#[cfg(unix)]
fn bytes_of(file: std::fs::File) -> Option<Zeroizing<Vec<u8>>> {
    use std::io::Read as _;
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MOST as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= MOST).then_some(bytes)
}

/// The file at `path` as a starter file is read: never through a link (nor
/// waiting on a pipe), a regular file with one link, at most `MOST`. The
/// folder it's in is found as the person laid it out, links and all
/// (macOS's `/tmp` is one), and from then on reached by that folder's own
/// path, with no link in it.
#[cfg(unix)]
fn read_path(path: &Path) -> Option<Read> {
    use std::os::unix::fs::MetadataExt as _;
    let name = name_of(path)?;
    let folder_path = std::fs::canonicalize(path.parent()?).ok()?;
    let folder = open_folder(&folder_path)?;
    let folder_is = std::fs::File::from(folder.try_clone().ok()?).metadata().ok()?;
    let (file, metadata) = open_in(&folder, &name)?;
    if !metadata.is_file() || metadata.nlink() != 1 || metadata.len() > MOST as u64 {
        return None;
    }
    let bytes = bytes_of(file)?;
    Some(Read {
        bytes,
        folder_path,
        folder: (folder_is.dev(), folder_is.ino()),
        device: metadata.dev(),
        inode: metadata.ino(),
        size: metadata.len(),
        modified: (metadata.mtime(), metadata.mtime_nsec()),
        changed: (metadata.ctime(), metadata.ctime_nsec()),
    })
}

/// No starter file is read from a path where a link and a file can't be
/// told apart as surely: the person chooses it on a device instead.
#[cfg(not(unix))]
fn read_path(_path: &Path) -> Option<Read> {
    None
}

/// Deletes the file named as `path`'s in the folder `read` was in if it's
/// still the one `read` was: the same folder, reached without a link, the
/// same file by device, inode, size and times, with the same bytes; the
/// name itself goes, never what a link points to.
#[cfg(unix)]
fn delete_read(path: &Path, read: &Read) -> bool {
    use std::os::fd::AsRawFd as _;
    use std::os::unix::fs::MetadataExt as _;
    let Some(name) = name_of(path) else { return false };
    let Some(folder) = open_folder(&read.folder_path) else { return false };
    let same_folder = folder
        .try_clone()
        .ok()
        .and_then(|clone| std::fs::File::from(clone).metadata().ok())
        .is_some_and(|folder_is| (folder_is.dev(), folder_is.ino()) == read.folder);
    if !same_folder {
        return false;
    }
    let Some((file, metadata)) = open_in(&folder, &name) else { return false };
    let same = |metadata: &std::fs::Metadata| {
        metadata.is_file()
            && metadata.nlink() == 1
            && metadata.dev() == read.device
            && metadata.ino() == read.inode
            && metadata.len() == read.size
            && (metadata.mtime(), metadata.mtime_nsec()) == read.modified
            && (metadata.ctime(), metadata.ctime_nsec()) == read.changed
    };
    if !same(&metadata) || bytes_of(file).is_none_or(|bytes| bytes != read.bytes) {
        return false;
    }
    // The name still the file checked, just before it goes.
    let Some((_, again)) = open_in(&folder, &name) else { return false };
    // SAFETY: an open folder and a NUL-terminated name; flags 0 removes a
    // file, never a folder, and never follows a link.
    same(&again) && unsafe { libc::unlinkat(folder.as_raw_fd(), name.as_ptr(), 0) } == 0
}

#[cfg(not(unix))]
fn delete_read(_path: &Path, _read: &Read) -> bool {
    false
}

/// What binds an approval beyond what the card shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Bound {
    /// The starter file's SHA-256 (hex); empty with none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    starter: String,
    /// Each server's host key, as "kind blob", in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    host_keys: Vec<String>,
}

/// What an agent asked for, as kept, with the file the person chose:
/// enough to work the card out again.
#[derive(Clone)]
struct Asked {
    asker: String,
    servers: Vec<String>,
    path: String,
    reason: String,
    chosen: Option<(Zeroizing<Vec<u8>>, String)>,
}

/// A card worked out from what was asked, as things are now.
struct Worked {
    card: v1::OrgCreateRequest,
    bound: Bound,
    /// The starter file's bytes, and the agent's file it came from (None
    /// when it was chosen on a device); None when there's none to use.
    starter: Option<(Zeroizing<Vec<u8>>, Option<Read>)>,
    /// What approving trusts, for each server.
    pins: Vec<(hostkeys::Resolved, hostkeys::HostKey)>,
}

struct Row {
    id: String,
    asked: Asked,
    card: v1::OrgCreateRequest,
    state: String,
    decided: Option<i64>,
    comment: String,
    error: String,
    replied: bool,
    first_admin: String,
    secret: String,
}

const COLUMNS: &str = "id, agent, servers, path, reason, card, state, decided, comment, error, replied, first_admin, secret";

/// A starter file the person chose on a device for a waiting card, with
/// its name as picked.
struct Chosen {
    card: String,
    bytes: Zeroizing<Vec<u8>>,
    name: String,
}

static CHOSEN: std::sync::Mutex<Vec<Chosen>> = std::sync::Mutex::new(Vec::new());

fn chosen_for(id: &str) -> Option<(Zeroizing<Vec<u8>>, String)> {
    let chosen = CHOSEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    chosen.iter().find(|chosen| chosen.card == id).map(|chosen| (chosen.bytes.clone(), chosen.name.clone()))
}

fn choose_for(id: &str, bytes: &[u8], name: &str) {
    let mut chosen = CHOSEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    chosen.retain(|chosen| chosen.card != id);
    chosen.push(Chosen { card: id.to_owned(), bytes: Zeroizing::new(bytes.to_vec()), name: name.to_owned() });
}

/// Forgets the files chosen for `ids`, cards that no longer wait.
fn unchoose(ids: &[String]) {
    CHOSEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner).retain(|chosen| !ids.contains(&chosen.card));
}

/// The ids of the agent's cards made since `since`.
fn ids_of(store: &Store, agent: &str, since: i64) -> rusqlite::Result<Vec<String>> {
    let db = store.db();
    let mut statement = db.prepare("SELECT id FROM org_create_requests WHERE agent = ?1 AND created >= ?2")?;
    let ids = statement.query_map(params![agent, since], |row| row.get::<_, String>(0))?;
    ids.collect()
}

impl Row {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
        let id: String = row.get(0)?;
        let servers: String = row.get(2)?;
        let card: Vec<u8> = row.get(5)?;
        let state: String = row.get(6)?;
        Ok(Row {
            asked: Asked {
                asker: row.get(1)?,
                servers: serde_json::from_str(&servers).unwrap_or_default(),
                path: row.get(3)?,
                reason: row.get(4)?,
                chosen: if state == "pending" { chosen_for(&id) } else { None },
            },
            id,
            card: v1::OrgCreateRequest::decode(card.as_slice()).unwrap_or_default(),
            state,
            decided: row.get(7)?,
            comment: row.get(8)?,
            error: row.get(9)?,
            replied: row.get(10)?,
            first_admin: row.get(11)?,
            secret: row.get(12)?,
        })
    }

    fn state(&self) -> State {
        state_of(&self.state)
    }

    /// The card as it is now.
    fn to_proto(&self) -> v1::OrgCreateRequest {
        let first_admin = if self.card.first_admin.is_empty() { self.first_admin.clone() } else { self.card.first_admin.clone() };
        v1::OrgCreateRequest {
            state: self.state().into(),
            decided_ms: self.decided.unwrap_or_default(),
            comment: self.comment.clone(),
            error: self.error.clone(),
            replied: self.replied,
            first_admin,
            ..self.card.clone()
        }
    }
}

fn state_of(word: &str) -> State {
    match word {
        "pending" => State::Pending,
        "approved" => State::Approved,
        "done" => State::Done,
        "failed" => State::Failed,
        "replaced" => State::Replaced,
        _ => State::Declined,
    }
}

fn row(store: &Store, id: &str) -> Option<Row> {
    store.db().query_row(&format!("SELECT {COLUMNS} FROM org_create_requests WHERE id = ?1"), [id], Row::read).optional().ok().flatten()
}

/// What an approval binds to: everything the card shows of the request,
/// and `bound`; hex SHA-256.
fn digest(card: &v1::OrgCreateRequest, bound: &Bound) -> String {
    let shown = v1::OrgCreateRequest {
        id: card.id.clone(),
        digest: String::new(),
        state: State::Unspecified.into(),
        created_ms: 0,
        ..card.clone()
    };
    let mut hash = Sha256::new();
    hash.update(shown.encode_to_vec());
    hash.update(serde_json::to_vec(bound).unwrap_or_default());
    crate::encoding::hex(&hash.finalize())
}

fn sha256_hex(bytes: &[u8]) -> String {
    crate::encoding::hex(&Sha256::digest(bytes))
}

/// The server as asked: one, an ssh target Claktory can use.
fn servers_of(servers: &[String]) -> Result<Vec<String>, String> {
    let servers: Vec<String> = servers.iter().map(|server| server.trim().to_owned()).filter(|server| !server.is_empty()).collect();
    let [server] = servers.as_slice() else {
        if servers.is_empty() {
            return Err("Name the server, as an ssh address (user@host, or an alias from the person's ssh config).".to_owned());
        }
        return Err(ONE_SERVER.to_owned());
    };
    if super::ssh::parse(server).is_none() || super::ssh_target(server).is_none() {
        return Err(format!("{server} isn't an ssh address Claktory can use: give it as user@host, or host, with :port if it needs one."));
    }
    Ok(servers)
}

/// Works out the card for what was asked, as things are now; why it can't
/// be, in words for the agent (or the person, at approval), when it can't.
async fn work_out(factory: &Arc<Factory>, asked: &Asked) -> Result<Worked, String> {
    let mut servers = Vec::new();
    let mut host_keys = Vec::new();
    let mut pins = Vec::new();
    for target in &asked.servers {
        let Some((destination, port)) = super::ssh::parse(target) else {
            return Err(format!("{target} isn't an ssh address Claktory can use."));
        };
        let resolved = hostkeys::resolve(factory, &destination, port).await?;
        let key = hostkeys::host_key(factory, &resolved).await?;
        servers.push(v1::OrgCreateServer {
            target: target.clone(),
            ssh_host: super::requests::shown(&resolved.host),
            ssh_user: super::requests::shown(&resolved.user),
            ssh_port: u32::from(resolved.port),
            ssh_proxy: super::requests::shown(&resolved.proxy),
            ssh_identities: resolved.identities.iter().map(|file| super::requests::shown(file)).collect(),
            ssh_agent: resolved.agent,
            host_key_type: key.kind.clone(),
            host_key_fingerprint: key.fingerprint(),
            host_key: match key.status {
                Status::Known => v1::ComputerHostKey::Known,
                Status::New => v1::ComputerHostKey::New,
            }
            .into(),
            ..Default::default()
        });
        host_keys.push(format!("{} {}", key.kind, key.blob));
        pins.push((resolved, key));
    }
    let path = path_of(&asked.path);
    let (bytes, read, file_name) = match &asked.chosen {
        Some((bytes, name)) => (Some(bytes.clone()), None, name.clone()),
        None => {
            let read = path.as_deref().and_then(read_path);
            let name = path.as_deref().and_then(Path::file_name).map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            (read.as_ref().map(|read| read.bytes.clone()), read, name)
        }
    };
    let starter = bytes.as_deref().and_then(|bytes| parse(bytes));
    let mut card = v1::OrgCreateRequest {
        asker_id: asked.asker.clone(),
        reason: asked.reason.clone(),
        starter_path: super::requests::shown(&asked.path),
        starter_machine: crate::remote::machine_name().to_owned(),
        starter_missing: starter.is_none(),
        starter_from_device: asked.chosen.is_some(),
        starter_file_name: super::requests::shown(&file_name),
        org_server: servers.first().map(|server| server.target.clone()).unwrap_or_default(),
        org_size: ORG_SIZE.to_owned(),
        servers,
        ..Default::default()
    };
    let mut bound = Bound { host_keys, ..Bound::default() };
    let starter = match (starter, bytes) {
        (Some(starter), Some(bytes)) => {
            card.org_name = starter.name.trim().to_owned();
            card.link_host = host_of(&starter.door.link);
            card.door_host = host_of(&starter.door.door);
            card.relay_hosts = starter.door.relays.iter().map(|relay| host_of(relay)).collect();
            card.lookup_host = host_of(&starter.door.lookup);
            card.first_admin = starter.admins.first().map(|admin| admin.to_ascii_lowercase()).unwrap_or_default();
            card.admission_domains = starter.admission.domains.iter().map(|domain| domain.trim().to_ascii_lowercase()).collect();
            card.admission_emails = starter.admission.emails.iter().map(|email| email.to_ascii_lowercase()).collect();
            bound.starter = sha256_hex(&bytes);
            Some((bytes, read))
        }
        _ => None,
    };
    Ok(Worked { card, bound, starter, pins })
}

/// Keeps a new card for what was asked, replacing the one of the asker's
/// that waits; the card, to show after the call.
fn keep(factory: &Factory, asked: &Asked, worked: Worked) -> Result<v1::OrgCreateRequest, String> {
    let mut card = worked.card;
    card.id = format!("o{}", crate::encoding::hex(&crate::vault::crypto::random::<6>()));
    card.state = State::Pending.into();
    card.created_ms = now_ms();
    card.digest = digest(&card, &worked.bound);
    let replaced: Vec<String> = {
        let db = factory.store.db();
        let mut statement =
            db.prepare("SELECT id FROM org_create_requests WHERE agent = ?1 AND state = 'pending'").map_err(|error| error.to_string())?;
        let ids = statement.query_map([&asked.asker], |row| row.get::<_, String>(0)).map_err(|error| error.to_string())?;
        ids.flatten().collect()
    };
    for id in replaced {
        end(factory, &id, State::Replaced, "", "", false);
    }
    factory
        .store
        .db()
        .execute(
            "INSERT INTO org_create_requests (id, agent, servers, path, reason, card, bound, state, created)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending', ?8)",
            params![
                card.id,
                asked.asker,
                serde_json::to_string(&asked.servers).unwrap_or_default(),
                asked.path,
                asked.reason,
                card.encode_to_vec(),
                serde_json::to_string(&worked.bound).unwrap_or_default(),
                card.created_ms,
            ],
        )
        .map_err(|error| format!("Couldn't keep the request: {error}"))?;
    Ok(card)
}

/// org_create: a card asking the person to create an organization on
/// `servers` from the starter file at `path`. The result says only that
/// the card is open: nothing of the file.
pub(crate) async fn ask(factory: &Arc<Factory>, asker: &str, servers: &[String], path: &str, reason: &str) -> Result<ToolResult, String> {
    let admin = factory.lock().config.agent(asker).is_some_and(crate::proposals::is_admin);
    if !admin {
        return Err("Only an admin agent can ask to create an organization.".to_owned());
    }
    let servers = servers_of(servers)?;
    if path_of(path).is_none() {
        return Err("Give the starter file's full path, such as ~/Downloads/acme-claktory-starter.json.".to_owned());
    }
    let asked = Asked { asker: asker.to_owned(), servers, path: path.trim().to_owned(), reason: super::requests::reason_of(reason)?, chosen: None };
    let worked = work_out(factory, &asked).await?;
    if worked.starter.is_none() {
        return Err(NOT_STARTER.to_owned());
    }
    let card = keep(factory, &asked, worked)?;
    let person = factory.person_capitalized();
    let text = format!(
        "Asked {person} in a request in your conversation to create the organization from that starter file. Nothing happens unless {person} approves it; you're told when they decide."
    );
    Ok(ToolResult::text(text, json!({ "org_create_request": STANDARD.encode(card.encode_to_vec()) })))
}

/// The card an org_create result shows (called directly, or through
/// extension_call), waiting; None for any other.
pub(crate) fn proposed(tool: &str, is_error: bool, details: &serde_json::Value) -> Option<v1::OrgCreateRequest> {
    if !matches!(tool, TOOL | "extension_call") || is_error {
        return None;
    }
    let bytes = STANDARD.decode(details.get("org_create_request")?.as_str()?).ok()?;
    v1::OrgCreateRequest::decode(bytes.as_slice()).ok()
}

/// Shows the agent's cards as they are in its just-loaded conversation.
pub(crate) fn restore(store: &Store, agent: &str, transcript: &mut crate::transcript::Transcript) -> rusqlite::Result<()> {
    let db = store.db();
    let mut statement = db.prepare(&format!("SELECT {COLUMNS} FROM org_create_requests WHERE agent = ?1 ORDER BY created"))?;
    for row in statement.query_map([agent], Row::read)? {
        transcript.set_org_create_request(row?.to_proto());
    }
    Ok(())
}

/// Whether a card of the agent's waits for the person.
pub(crate) fn pending_of(store: &Store, agent: &str) -> bool {
    store
        .db()
        .query_row("SELECT EXISTS (SELECT 1 FROM org_create_requests WHERE agent = ?1 AND state = 'pending')", [agent], |row| row.get(0))
        .unwrap_or(false)
}

/// The agent's conversation was cleared: its waiting cards can't be seen
/// any more, so they close as 'cleared' (shown as declined; Needs
/// you's history lists them withdrawn, saying why from `closed`), without
/// telling it.
pub(crate) fn cleared(store: &Store, agent: &str) -> rusqlite::Result<()> {
    let ids = ids_of(store, agent, 0)?;
    store.db().execute(
        "UPDATE org_create_requests SET state = 'cleared', decided = ?2, closed = 'cleared' WHERE agent = ?1 AND state = 'pending'",
        params![agent, now_ms()],
    )?;
    unchoose(&ids);
    Ok(())
}

/// The agent's conversation went back to before `since` (`crate::fork`):
/// its cards made since then close as /clear's do.
pub(crate) fn cleared_since(store: &Store, agent: &str, since: i64) -> rusqlite::Result<()> {
    let ids = ids_of(store, agent, since)?;
    store.db().execute(
        "UPDATE org_create_requests SET state = 'cleared', decided = ?3, closed = 'went_back' WHERE agent = ?1 AND state = 'pending' AND created >= ?2",
        params![agent, since, now_ms()],
    )?;
    unchoose(&ids);
    Ok(())
}

/// The agent is deleted: its cards go with its conversation.
pub(crate) fn forget(store: &Store, agent: &str) -> rusqlite::Result<()> {
    let ids = ids_of(store, agent, 0)?;
    store.db().execute("DELETE FROM org_create_requests WHERE agent = ?1", [agent])?;
    unchoose(&ids);
    Ok(())
}

/// Shows a card as it is now in its asker's conversation.
fn reshow(factory: &Factory, row: &Row) {
    let mut inner = factory.lock();
    let entry = inner
        .agents
        .get_mut(&row.asked.asker)
        .and_then(|runtime| runtime.transcript.as_mut())
        .and_then(|transcript| transcript.set_org_create_request(row.to_proto()));
    if let Some(entry) = entry {
        factory.send_change(&inner, &row.asked.asker, crate::transcript::Change::Entry(entry));
        // Whether it waits shows with the agent.
        factory.broadcast_workspace(&inner);
    }
}

fn word(state: State) -> &'static str {
    match state {
        State::Approved => "approved",
        State::Done => "done",
        State::Failed => "failed",
        State::Replaced => "replaced",
        _ => "declined",
    }
}

/// Ends a waiting card, shows it as it is now, and returns it; None if it
/// wasn't waiting. A file chosen on a device goes with the wait.
fn end(factory: &Factory, id: &str, state: State, comment: &str, error: &str, replied: bool) -> Option<Row> {
    let changed = factory
        .store
        .db()
        .execute(
            "UPDATE org_create_requests SET state = ?2, decided = ?3, comment = ?4, error = ?5, replied = ?6
             WHERE id = ?1 AND state = 'pending'",
            params![id, word(state), now_ms(), comment, error, replied],
        )
        .unwrap_or(0);
    if changed == 0 {
        return None;
    }
    unchoose(&[id.to_owned()]);
    let row = row(&factory.store, id)?;
    reshow(factory, &row);
    Some(row)
}

/// Changes an approved card as its run goes, and shows it.
pub(super) fn update(factory: &Factory, id: &str, change: impl FnOnce(&mut v1::OrgCreateRequest)) -> Option<v1::OrgCreateRequest> {
    let mut found = row(&factory.store, id)?;
    change(&mut found.card);
    factory.store.db().execute("UPDATE org_create_requests SET card = ?2 WHERE id = ?1", params![id, found.card.encode_to_vec()]).ok()?;
    reshow(factory, &found);
    Some(found.card)
}

/// Ends an approved card's run: DONE, or FAILED with what failed. Tells
/// its asker.
pub(super) fn finish(factory: &Arc<Factory>, id: &str, failure: Failure, error: &str) {
    let state = if failure == Failure::None { State::Done } else { State::Failed };
    let Some(mut found) = row(&factory.store, id).filter(|row| row.state() == State::Approved) else { return };
    found.card.failure = failure.into();
    let written = factory.store.db().execute(
        "UPDATE org_create_requests SET state = ?2, error = ?3, card = ?4 WHERE id = ?1 AND state = 'approved'",
        params![id, word(state), error, found.card.encode_to_vec()],
    );
    if !matches!(written, Ok(1)) {
        return;
    }
    let Some(found) = row(&factory.store, id) else { return };
    reshow(factory, &found);
    tell(factory, &found, "");
}

/// An approved card as its run left it: the card, and the organization's
/// Claktory once started (its id on the first server); None unless it's
/// under way.
pub(super) fn under_way(factory: &Factory, id: &str) -> Option<(v1::OrgCreateRequest, String)> {
    let found = row(&factory.store, id).filter(|row| row.state() == State::Approved)?;
    let member: String = factory.store.db().query_row("SELECT member FROM org_create_requests WHERE id = ?1", [id], |row| row.get(0)).ok()?;
    Some((found.to_proto(), member))
}

/// Keeps which Claktory the run started, so a run taken up again after a
/// restart doesn't start another.
pub(super) fn set_member(factory: &Factory, id: &str, member: &str) -> rusqlite::Result<()> {
    factory.store.db().execute("UPDATE org_create_requests SET member = ?2 WHERE id = ?1", params![id, member])?;
    Ok(())
}

/// A run that stopped for servers with no runtime goes on, from the check;
/// one that stopped at the hand-over, after the organization's Claktory
/// started and took its door, goes on with the hand-over alone: the
/// servers it joined, the Claktory it started and the starter file it kept
/// are what the run uses. False unless it stopped one of those ways.
pub(super) fn reopen(factory: &Factory, id: &str) -> bool {
    let Some(mut found) = row(&factory.store, id).filter(|row| row.state() == State::Failed) else { return false };
    let member: String =
        factory.store.db().query_row("SELECT member FROM org_create_requests WHERE id = ?1", [id], |row| row.get(0)).unwrap_or_default();
    let at = |kind: StepKind| found.card.steps.iter().find(|step| step.kind() == kind).map(|step| step.state());
    let stopped_at_hand_over = found.card.failure() == Failure::Other
        && !member.is_empty()
        && !found.secret.is_empty()
        && at(StepKind::Check) == Some(StepState::Done)
        && at(StepKind::Connect) == Some(StepState::Done)
        && at(StepKind::HandOver) == Some(StepState::Failed);
    if found.card.failure() != Failure::NoRuntime && !stopped_at_hand_over {
        return false;
    }
    found.card.failure = Failure::None.into();
    for server in &mut found.card.servers {
        server.no_runtime = false;
        server.install_command.clear();
    }
    let reopened = factory.store.db().execute(
        "UPDATE org_create_requests SET state = 'approved', error = '', card = ?2 WHERE id = ?1 AND state = 'failed'",
        params![id, found.card.encode_to_vec()],
    );
    if !matches!(reopened, Ok(1)) {
        return false;
    }
    if let Some(row) = row(&factory.store, id) {
        reshow(factory, &row);
    }
    true
}

/// At start: runs that were under way go on where they were.
pub(crate) fn resume(factory: &Arc<Factory>) {
    let ids: Vec<String> = {
        let db = factory.store.db();
        let ids = db
            .prepare("SELECT id FROM org_create_requests WHERE state = 'approved'")
            .and_then(|mut statement| statement.query_map([], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>());
        ids.unwrap_or_default()
    };
    for id in ids {
        super::org_run::start(factory, &id);
    }
}

/// The starter file is spent, or no longer needed: the vault forgets it.
pub(super) fn forget_starter(factory: &Factory, id: &str) {
    let Some(secret) = row(&factory.store, id).map(|row| row.secret).filter(|secret| !secret.is_empty()) else { return };
    if let Err(error) = factory.vault.delete_secret(&secret) {
        tracing::warn!(%error, request = id, "could not delete an organization's starter file from the vault");
        return;
    }
    let _ = factory.store.db().execute("UPDATE org_create_requests SET secret = '' WHERE id = ?1", [id]);
}

/// The first admin an approved card names.
pub(super) fn first_admin_of(factory: &Factory, id: &str) -> Option<String> {
    row(&factory.store, id).map(|row| row.to_proto().first_admin).filter(|admin| !admin.is_empty())
}

/// Claktory's sentence for History: "Rivet asked to create Acme".
pub(crate) fn title(card: &v1::OrgCreateRequest, names: &std::collections::HashMap<String, String>) -> String {
    let asker = names.get(&card.asker_id).cloned().unwrap_or_else(|| card.asker_id.clone());
    if card.org_name.is_empty() { format!("{asker} asked to create an organization") } else { format!("{asker} asked to create {}", card.org_name) }
}

/// What the asker is told of the failure, in words that hold nothing from
/// the starter file but what the card shows the person.
fn failed_words(card: &v1::OrgCreateRequest, error: &str) -> String {
    let words = match card.failure() {
        Failure::Ssh => "a server couldn't be reached or joined over ssh. The reason is on the card.",
        Failure::NoRuntime => {
            "a server has neither Podman nor Docker. The card shows the command to install one there, for the person to run; then they choose Check again."
        }
        Failure::Claimed => {
            "the organization's door is held by another key already. Nothing more is tried: the person contacts the provider, and no one is invited yet."
        }
        Failure::ClaimExpired => "the starter file's claim expired unused. The person needs a new starter file from the provider.",
        Failure::StarterChanged => "the starter file changed since the person read the card, so nothing was done.",
        Failure::ImportFailed => "the starter file couldn't be kept in the vault, so it was left where it was and nothing was done.",
        Failure::Other | Failure::None => {
            tracing::warn!(error, "creating an organization stopped");
            "a step didn't finish. What happened is on the card, for the person to read."
        }
    };
    words.to_owned()
}

/// Tells the asker how the person decided, or how the run ended.
fn tell(factory: &Arc<Factory>, row: &Row, approved: &str) {
    let person = factory.person_capitalized();
    let about = "creating the organization";
    let note = crate::decisions::note(&person, &row.comment);
    let (summary, text) = match row.state() {
        State::Approved => {
            let summary = format!("{person} approved {about}");
            (summary.clone(), format!("{summary}: {approved}{note}"))
        }
        State::Done => {
            let summary = "The organization is created".to_owned();
            (summary.clone(), format!("{summary}: its Claktory runs on the servers now, and {person} can join it with its link."))
        }
        State::Declined if row.replied => {
            let summary = format!("{person} replied to your request about {about}");
            let text = format!("{summary}; nothing was done. They say:\n\n{}\n\nIf it still fits, ask again with that in mind.", row.comment);
            (summary, text)
        }
        State::Declined => {
            let summary = format!("{person} declined {about}");
            (summary.clone(), format!("{summary}. Nothing was done.{note}"))
        }
        _ => {
            let summary = "Creating the organization didn't finish".to_owned();
            (summary.clone(), format!("{summary}: {}", failed_words(&row.card, &row.error)))
        }
    };
    factory.deliver_event(&row.asked.asker, text, host_event(summary));
}

/// One decision at a time.
static BUSY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// DecideOrgCreate: the person approves the card at `seq`, which does
/// exactly what it shows, declines or replies to it, chooses another
/// starter file for it, or has a run that found no runtime check again.
pub(crate) async fn decide(factory: &Arc<Factory>, request: &v1::DecideOrgCreate) -> Result<(), RequestError> {
    let agent = request.agent_id.as_str();
    let comment = crate::decisions::comment(&request.comment)?;
    let action = request.action();
    if action == Action::Unspecified {
        return Err(RequestError::Proposal("Approve it, decline it, reply to it or choose a starter file for it.".to_owned()));
    }
    if action == Action::Reply && comment.is_empty() {
        return Err(RequestError::Proposal("Write a reply, or approve or decline it.".to_owned()));
    }
    factory.known_agent(agent)?;
    factory.ensure_loaded(agent).await?;
    let id = {
        let inner = factory.lock();
        let entry = inner
            .agents
            .get(agent)
            .and_then(|runtime| runtime.transcript.as_ref())
            .and_then(|transcript| transcript.entry(request.seq).cloned());
        match entry.and_then(|entry| entry.kind) {
            Some(v1::entry::Kind::OrgCreateRequest(card)) => card.id,
            _ => return Err(RequestError::Proposal("There's no such request in this conversation.".to_owned())),
        }
    };
    let _busy = BUSY.lock().await;
    let Some(found) = row(&factory.store, &id).filter(|row| row.asked.asker == agent) else {
        return Err(RequestError::Proposal("There's no such request.".to_owned()));
    };
    if action == Action::CheckAgain {
        return super::org_run::check_again(factory, &found.id);
    }
    if found.state() != State::Pending {
        // Decided meanwhile: the card catches up.
        reshow(factory, &found);
        return Ok(());
    }
    match action {
        Action::Decline | Action::Reply => {
            if let Some(row) = end(factory, &id, State::Declined, comment, "", action == Action::Reply) {
                tell(factory, &row, "");
            }
            Ok(())
        }
        Action::ChooseStarter => choose(factory, found, request).await,
        _ => approve(factory, found, request, comment).await,
    }
}

/// CHOOSE_STARTER: the card redrawn from a file the person chose on a
/// device, with a new digest for them to approve.
async fn choose(factory: &Arc<Factory>, found: Row, request: &v1::DecideOrgCreate) -> Result<(), RequestError> {
    if parse(&request.starter).is_none() {
        return Err(RequestError::Proposal(NOT_STARTER.to_owned()));
    }
    let name = Path::new(request.starter_name.trim()).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let asked = Asked { chosen: Some((Zeroizing::new(request.starter.clone()), name.clone())), ..found.asked.clone() };
    let worked = work_out(factory, &asked).await.map_err(RequestError::Proposal)?;
    let mut card = worked.card;
    card.id = found.card.id.clone();
    card.state = State::Pending.into();
    card.created_ms = found.card.created_ms;
    card.digest = digest(&card, &worked.bound);
    let changed = factory.store.db().execute(
        "UPDATE org_create_requests SET card = ?2, bound = ?3 WHERE id = ?1 AND state = 'pending'",
        params![found.id, card.encode_to_vec(), serde_json::to_string(&worked.bound).unwrap_or_default()],
    )?;
    if changed == 1 {
        choose_for(&found.id, &request.starter, &name);
    }
    if let Some(row) = row(&factory.store, &found.id) {
        reshow(factory, &row);
    }
    Ok(())
}

/// The first admin an approval names: the starter file's, or the one the
/// person gave.
fn first_admin(card: &v1::OrgCreateRequest, given: &str) -> Result<String, RequestError> {
    if !card.first_admin.is_empty() {
        return Ok(card.first_admin.clone());
    }
    let given = given.trim().to_ascii_lowercase();
    if given.is_empty() {
        return Err(RequestError::Proposal("Enter the first admin's email.".to_owned()));
    }
    if !email(&given) {
        return Err(RequestError::Proposal(format!("{given} isn't an email address.")));
    }
    Ok(given)
}

/// APPROVE: worked out again; the starter file into the vault, the
/// agent's deleted; the hosts' keys trusted; the run started.
async fn approve(factory: &Arc<Factory>, found: Row, request: &v1::DecideOrgCreate, comment: &str) -> Result<(), RequestError> {
    let id = found.id.clone();
    if request.digest != found.card.digest {
        reshow(factory, &found);
        return Err(RequestError::Proposal("This changed since you read it. Look at it again.".to_owned()));
    }
    if found.card.starter_missing {
        return Err(RequestError::Proposal("Choose the starter file first.".to_owned()));
    }
    let admin = first_admin(&found.card, &request.first_admin)?;
    if !factory.vault.is_open() {
        return Err(RequestError::Proposal("Unlock your secrets first: the starter file is kept there.".to_owned()));
    }
    let fail = |failure: Failure, why: String| {
        set_failure(factory, &id, failure);
        if let Some(row) = end(factory, &id, State::Failed, comment, &why, false) {
            tell(factory, &row, "");
        }
        Ok(())
    };
    let worked = match work_out(factory, &found.asked).await {
        Ok(worked) => worked,
        Err(why) => return fail(Failure::Ssh, why),
    };
    let mut now = worked.card.clone();
    now.id = found.card.id.clone();
    now.state = State::Pending.into();
    now.created_ms = found.card.created_ms;
    now.digest = digest(&now, &worked.bound);
    if now.digest != found.card.digest {
        factory.store.db().execute(
            "UPDATE org_create_requests SET card = ?2, bound = ?3 WHERE id = ?1 AND state = 'pending'",
            params![id, now.encode_to_vec(), serde_json::to_string(&worked.bound).unwrap_or_default()],
        )?;
        if let Some(row) = row(&factory.store, &id) {
            reshow(factory, &row);
        }
        return Err(RequestError::Proposal("This changed since you read it. Look at it again.".to_owned()));
    }
    let Some((bytes, read)) = worked.starter else {
        return Err(RequestError::Proposal("Choose the starter file first.".to_owned()));
    };
    for (resolved, key) in &worked.pins {
        if key.status == Status::New
            && let Err(error) = hostkeys::pin(&factory.home, resolved, key)
        {
            return fail(Failure::Other, format!("Claktory couldn't keep a server's host key: {error}"));
        }
    }
    let secret = match keep_starter(factory, &id, &bytes) {
        Ok(secret) => secret,
        Err(why) => return fail(Failure::ImportFailed, why),
    };
    let path = path_of(&found.asked.path);
    let (deleted, left) = match (&read, &path) {
        (Some(read), Some(path)) => {
            if !delete_read(path, read) {
                let _ = factory.vault.delete_secret(&secret);
                return fail(Failure::StarterChanged, String::new());
            }
            (true, false)
        }
        _ => (false, path.as_deref().is_some_and(|path| std::fs::symlink_metadata(path).is_ok())),
    };
    factory.store.db().execute(
        "UPDATE org_create_requests SET secret = ?2, first_admin = ?3 WHERE id = ?1",
        params![id, secret, admin],
    )?;
    let steps = [StepKind::Check, StepKind::Start, StepKind::Connect, StepKind::HandOver]
        .into_iter()
        .map(|kind| v1::OrgCreateStep { kind: kind.into(), state: StepState::Waiting.into() })
        .collect();
    let mut card = found.card.clone();
    card.starter_deleted = deleted;
    card.starter_left = left;
    card.steps = steps;
    factory.store.db().execute("UPDATE org_create_requests SET card = ?2 WHERE id = ?1", params![id, card.encode_to_vec()])?;
    tracing::info!(request = %id, "the person approved creating an organization an agent asked for");
    if let Some(row) = end(factory, &id, State::Approved, comment, "", false) {
        tell(factory, &row, "Claktory is setting it up on the servers now. You're told how it goes.");
    }
    super::org_run::start(factory, &id);
    Ok(())
}

/// Sets a waiting card's failure, before it ends.
fn set_failure(factory: &Factory, id: &str, failure: Failure) {
    let Some(mut found) = row(&factory.store, id) else { return };
    found.card.failure = failure.into();
    let written = factory
        .store
        .db()
        .execute("UPDATE org_create_requests SET card = ?2 WHERE id = ?1 AND state = 'pending'", params![id, found.card.encode_to_vec()]);
    if let Err(error) = written {
        tracing::warn!(%error, request = id, "couldn't keep why creating an organization failed");
    }
}

/// The variable an approved card's starter file is kept under: its own,
/// so Claktory reads it back without granting it to anyone.
pub(super) fn starter_variable(id: &str) -> String {
    format!("CLAKTORY_ORG_STARTER_{}", id.to_ascii_uppercase())
}

/// Keeps the starter file in the vault, granted to no one; the secret's id.
fn keep_starter(factory: &Factory, id: &str, bytes: &[u8]) -> Result<String, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| NOT_STARTER.to_owned())?;
    let value = crate::vault::Value {
        variable: starter_variable(id),
        value: Zeroizing::new(text.to_owned()),
        file: false,
        binary: false,
    };
    let name = format!("Organization starter {id}");
    let description = "The starter file for an organization you approved creating. Claktory uses it only for that; no agent is given it.";
    factory.vault.create_secret(&name, description, &[value], "").map_err(|error| error.to_string())
}

/// The starter file an approved card kept in the vault.
pub(super) fn starter_kept(factory: &Factory, id: &str) -> Option<Starter> {
    let value = factory.vault.own_value(&[&starter_variable(id)])?;
    parse(value.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn starter() -> serde_json::Value {
        json!({
            "v": 1,
            "kind": "claktory org starter",
            "name": "Acme",
            "door": {"v": 1, "link": "https://acme.example/join", "relays": ["https://relay.example/"], "lookup": "https://door.example/o/1/pkarr", "door": "https://door.example/o/1/door/", "claim": "c2VjcmV0"},
            "google": {"client_ids": ["1.apps.googleusercontent.com"]},
            "admins": ["leo@acme.example"],
            "admission": {"emails": [], "domains": ["acme.example"]}
        })
    }

    fn parses(value: &serde_json::Value) -> bool {
        parse(&serde_json::to_vec(value).expect("json")).is_some()
    }

    #[test]
    fn a_starter_file_parses_only_whole_and_exact() {
        assert!(parses(&starter()));
        let mut without_optional = starter();
        without_optional.as_object_mut().expect("object").remove("admins");
        without_optional.as_object_mut().expect("object").remove("admission");
        assert!(parses(&without_optional));
        for (pointer, value) in [
            ("/v", json!(2)),
            ("/kind", json!("claktory bootstrap")),
            ("/name", json!(" ")),
            ("/door/link", json!("http://acme.example/join")),
            ("/door/claim", json!("")),
            ("/google/client_ids", json!([])),
            ("/admins", json!(["not an email"])),
            ("/admission/domains", json!(["no spaces allowed.example x"])),
        ] {
            let mut wrong = starter();
            *wrong.pointer_mut(pointer).expect("field") = value;
            assert!(!parses(&wrong), "{pointer} should be refused");
        }
        let mut extra = starter();
        extra.as_object_mut().expect("object").insert("role".into(), json!("org"));
        assert!(!parses(&extra));
        let mut extra_in_door = starter();
        extra_in_door.pointer_mut("/door").and_then(|door| door.as_object_mut()).expect("door").insert("key".into(), json!("x"));
        assert!(!parses(&extra_in_door));
        assert!(parse(b"-----BEGIN OPENSSH PRIVATE KEY-----").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn only_a_regular_file_with_one_link_is_read_and_only_that_file_is_deleted() {
        let dir = std::env::temp_dir().join(format!("org-starter-{}", crate::encoding::hex(&crate::vault::crypto::random::<8>())));
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("acme-claktory-starter.json");
        let bytes = serde_json::to_vec(&starter()).expect("json");
        std::fs::write(&file, &bytes).expect("write");
        let link = dir.join("link.json");
        std::os::unix::fs::symlink(&file, &link).expect("symlink");
        assert!(read_path(&link).is_none(), "a link is never followed");
        let hard = dir.join("hard.json");
        std::fs::hard_link(&file, &hard).expect("hard link");
        assert!(read_path(&file).is_none(), "a file with two links isn't read");
        std::fs::remove_file(&hard).expect("remove");
        let read = read_path(&file).expect("read");
        assert!(!delete_read(&link, &read), "the link isn't the file read");
        assert!(file.exists());

        // Put back at the path with other bytes, or the same ones: another
        // file, whatever inode Linux gives it.
        std::fs::remove_file(&file).expect("remove");
        std::fs::write(&file, b"{}").expect("another file at the same path");
        assert!(!delete_read(&file, &read), "a file with other bytes is left");
        assert!(file.exists());
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::remove_file(&file).expect("remove");
        std::fs::write(&file, &bytes).expect("the same bytes again");
        assert!(!delete_read(&file, &read), "the same bytes in a new file are left");
        assert!(file.exists());
        // The same file with the same bytes, changed since it was read.
        let read = read_path(&file).expect("read");
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o600)).expect("chmod");
        assert!(!delete_read(&file, &read), "the same bytes with a new change time are left");
        assert!(file.exists());
        let read = read_path(&file).expect("read");
        assert!(delete_read(&file, &read));
        assert!(!file.exists());

        // A folder on the way swapped for a link to another folder: nothing
        // there is deleted.
        let (inside, elsewhere) = (dir.join("inside"), dir.join("elsewhere"));
        std::fs::create_dir_all(&inside).expect("dir");
        std::fs::create_dir_all(&elsewhere).expect("dir");
        let in_file = inside.join("starter.json");
        std::fs::write(&in_file, &bytes).expect("write");
        let read = read_path(&in_file).expect("read");
        std::fs::rename(&inside, dir.join("moved")).expect("moved away");
        std::os::unix::fs::symlink(&elsewhere, &inside).expect("a link in its place");
        std::fs::write(elsewhere.join("starter.json"), &bytes).expect("a file there");
        assert!(!delete_read(&in_file, &read), "nothing is deleted through a link");
        assert!(elsewhere.join("starter.json").exists());
        assert!(dir.join("moved").join("starter.json").exists());
        std::fs::remove_dir_all(&dir).expect("clean up");
    }
}
