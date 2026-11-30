//! Whole Claktories on a host (interface 10 §2): the typed requests home
//! sends a computer joined as a host (`Op`), one family on the worker
//! link, which a worker refuses as a whole and a host answers alone. The
//! host builds every run from its own table (`host::run`), its rules
//! (`egress`) and the release's signed manifest, never from what a request
//! says beyond a name, a size, an image's id and a bootstrap file, and
//! keeps what it runs in its folder (`host/members.json`).
//!
//! Starting a member is always the same steps, whatever asked for it
//! (create, resize, unarchive, update, the host starting again): its
//! network's container, its rules loaded there and read back, then the
//! member in that network. A member whose rules can't be loaded isn't
//! started, and the host says why.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use iroh::endpoint::SendStream;
use serde::{Deserialize, Serialize};

use super::egress::{self, Egress, Ports};
use super::host::{self, Found, Member, Names, Size};
use super::wire;
use crate::factory::Factory;

/// What home asks a host to do with the Claktories it runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", content = "body", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Op {
    /// Makes one: its volume, the bootstrap file written into it, its
    /// network and rules, then it, started. Answered with `Done::Created`.
    Create { name: String, image: Image, size: String, bootstrap: String },
    /// New limits; it's started again with them on the same volume.
    Resize { id: String, size: String },
    /// Its name on the host; nothing in it changes.
    Rename { id: String, name: String },
    /// Stops it, keeping its volume: never a delete.
    Archive { id: String },
    /// Starts it again from its volume.
    Unarchive { id: String },
    /// Another image on the same volume; the one before comes back if the
    /// new one doesn't start.
    Update { id: String, image: Image },
    /// What it runs: answered with `Done::Listed`.
    List,
    /// The organization's Claktories' addresses, which its members may
    /// reach: every running member's rules swapped for ones with them.
    Directory { entries: Vec<SocketAddr> },
    /// The state of the door of the Claktory `id` runs, and its endpoint,
    /// as it wrote them in its home (`door-state`, `endpoint`), and nothing
    /// else of its volume: answered with `Done::Status`.
    Status { id: String },
    /// This host's home becomes the Claktory at `endpoint` (hex), reached
    /// through `relays`, once its hello there is welcomed with this host's
    /// own key; then this home's key is refused. Only a Claktory this host
    /// runs, by the endpoint it wrote in its home. Answered with `Done::Ok`
    /// once its new home is kept.
    Rehome { endpoint: String, relays: Vec<String> },
}

/// The state of an organization's door, as its Claktory says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Door {
    /// Not claimed yet: it's trying.
    None,
    ClaimedOk,
    /// Another key holds the door.
    ClaimedByOther,
    /// The claim went unused too long.
    Expired,
    /// It said nothing this host could read as one of the others.
    Unknown,
}

impl Door {
    /// What the file says, at most `DOOR_MOST` bytes and exactly one word;
    /// Unknown for anything else.
    fn read(said: &str) -> Door {
        if said.len() > DOOR_MOST {
            return Door::Unknown;
        }
        match said {
            "none" => Door::None,
            "claimed_ok" => Door::ClaimedOk,
            "claimed_by_other" => Door::ClaimedByOther,
            "expired" => Door::Expired,
            _ => Door::Unknown,
        }
    }
}

/// The most of `door-state` a host reads.
const DOOR_MOST: usize = 64;

/// What a member wrote as its endpoint, when it reads as one.
fn endpoint_read(said: &str) -> Option<&str> {
    (said.len() == 64 && said.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))).then_some(said)
}

/// Claktory's image for one release: its version, whose signed manifest
/// the host reads, and the id that manifest names for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Image {
    pub version: String,
    pub id: String,
}

/// A host's answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "body", rename_all = "snake_case")]
pub(crate) enum Done {
    Created { id: String, address: SocketAddr },
    Ok,
    Listed(Vec<Listed>),
    /// Its door's state, and its endpoint (64 lower-case hex), empty while
    /// it hasn't written one that reads as one.
    Status { door: Door, endpoint: String },
    /// Not done, and why, in words to show.
    Refused(String),
}

/// One Claktory a host runs, as `List` answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Listed {
    pub id: String,
    pub name: String,
    pub size: String,
    pub state: State,
    /// Its image's id.
    pub image: String,
    pub address: SocketAddr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    Running,
    /// Not running, though it should be: it stopped, or couldn't start.
    Stopped,
    Archived,
}

/// The longest name a member may have on the host.
const NAME_MOST: usize = 64;

/// The largest bootstrap file a host takes.
const BOOTSTRAP_MOST: usize = 64 * 1024;

/// How long home waits for a host's answer: a create may fetch an image.
const ANSWER_WITHIN: Duration = Duration::from_secs(20 * 60);

/// How long home waits for a host's list.
const LIST_WITHIN: Duration = Duration::from_secs(30);

/// How long a new image has to come up before the old one comes back.
const UPDATE_UP_WITHIN: Duration = Duration::from_secs(120);

/// Where the host writes a member's bootstrap file, in its home, and
/// tells it so (`FACTORY_BOOTSTRAP`).
pub(crate) const BOOTSTRAP_INSIDE: &str = "/home/claktory/bootstrap.json";

// Home.

/// Sends `op` to `computer`, a host, and its answer.
pub(crate) async fn ask(factory: &Factory, computer: &str, op: &Op) -> Result<Done, String> {
    ask_telling(factory, computer, op).await.map_err(|failed| match failed {
        Failed::Refused(why) | Failed::Lost(why) => why,
    })
}

/// Why a host's answer isn't `Done`: whether what was asked surely didn't
/// happen, or may have.
#[derive(Debug)]
pub(crate) enum Failed {
    /// It didn't happen: the host refused, or wasn't asked.
    Refused(String),
    /// No answer came, so it may have happened there.
    Lost(String),
}

/// `ask`, telling a refusal from an answer that never came.
pub(crate) async fn ask_telling(factory: &Factory, computer: &str, op: &Op) -> Result<Done, Failed> {
    let name = factory.computers.computer(factory, computer).map(|there| there.name).unwrap_or_else(|| computer.to_owned());
    if factory.computers.role(factory, computer) != Some(factory_protocol::v1::ComputerRole::Host) {
        return Err(Failed::Refused(format!("{name} isn't a host, so it runs no Claktories.")));
    }
    // A host's Claktory ops start no agent's command there, so whether it
    // can contain them doesn't matter to them.
    let Ok(connection) = factory.computers.link_for_person(factory, computer) else {
        return Err(Failed::Refused(format!("{name} is offline, so it can't be asked now.")));
    };
    let request = wire::Request::Claktory(Box::new(op.clone()));
    match tokio::time::timeout(ANSWER_WITHIN, connection.ask::<Done>(&request, wire::SMALL)).await {
        Ok(Ok(Done::Refused(why))) => Err(Failed::Refused(why)),
        Ok(Ok(done)) => Ok(done),
        Ok(Err(_)) | Err(_) => Err(Failed::Lost(format!("{name} didn't answer, so this may not have happened there. Look before trying again."))),
    }
}

/// What `computer`, a host, runs now, as it says.
pub(crate) async fn listed(factory: &Factory, computer: &str) -> Result<Vec<Listed>, String> {
    match ask(factory, computer, &Op::List).await? {
        Done::Listed(listed) => Ok(listed),
        _ => Err("The host answered something else.".to_owned()),
    }
}

/// Claktory's image for a host whose processor is `arch` ("x86_64",
/// "aarch64"), at this Claktory's version: the id its release's signed
/// manifest names.
pub(crate) async fn image_for(home: &Path, arch: &str) -> Result<Image, String> {
    let mut version = crate::update::VERSION.to_owned();
    #[cfg(any(test, feature = "test-hooks"))]
    let testing = crate::locking::lock(&PROGRAM).is_some();
    #[cfg(not(any(test, feature = "test-hooks")))]
    let testing = false;
    if !testing && !crate::update::plain(&version) {
        return Err("This Claktory wasn't built as a release, so there's no image of it for a host to run.".to_owned());
    }
    let source = source(&version)?;
    let mut channel = crate::channel::Channel::new(crate::home::Home::new(home.to_path_buf()), source.url.clone());
    if let Some(keys) = source.keys {
        channel = channel.signed_by(keys);
    }
    let manifest = channel.manifest().await.map_err(|error| format!("Claktory {version}'s release couldn't be read: {error}"))?;
    if testing {
        version = manifest.version.clone();
    }
    if manifest.version != version {
        return Err(format!("The release read for Claktory {version} is another version's."));
    }
    let key = format!("linux-{arch}");
    let named = manifest.image.get(&key).ok_or_else(|| format!("Claktory {version} has no image for {key}."))?;
    Ok(Image { version, id: named.id.clone() })
}

// Host.

/// What a host answers when it has no container runtime.
pub(crate) const NO_RUNTIME: &str = "This host has no container runtime it can use: install Podman or Docker there.";

/// The host's own settings, written by `install.sh --host` beside its key
/// (`host.json`): each found on the host when left out.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Settings {
    /// Its address on the organization's private network, and the
    /// network's prefix length.
    #[serde(default)]
    private_address: Option<IpAddr>,
    #[serde(default)]
    private_prefix: Option<u8>,
    /// The resolver its members ask.
    #[serde(default)]
    resolver: Option<IpAddr>,
    /// The ports it gives its members, first and last.
    #[serde(default)]
    ports: Option<(u16, u16)>,
}

/// The ports a host gives its members unless its settings say others.
const PORTS: Ports = Ports { first: 7501, last: 7999 };

/// What the host keeps of the members it runs.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Records {
    members: Vec<Record>,
    /// The organization's Claktories' addresses, as home last sent them.
    #[serde(default)]
    directory: Vec<SocketAddr>,
    /// Claktory's images, in a store that names them by another id than
    /// the config digest a release signs (Docker's containerd store).
    #[serde(default)]
    images: Vec<Pinned>,
}

/// An image a release signs by its config digest (`config`), as this
/// host's store names it (`local`), kept once the store's saved copy of
/// `local` showed that config.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Pinned {
    version: String,
    config: String,
    local: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    id: String,
    name: String,
    size: String,
    image: String,
    port: u16,
    #[serde(default)]
    archived: bool,
}

/// One request at a time on a host: each reads and writes its records and
/// starts and stops containers by name.
static BUSY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn records_path(dir: &Path) -> PathBuf {
    dir.join("host").join("members.json")
}

fn read_records(dir: &Path) -> Records {
    std::fs::read(records_path(dir)).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

fn write_records(dir: &Path, records: &Records) -> Result<(), String> {
    let path = records_path(dir);
    std::fs::create_dir_all(path.parent().unwrap_or(dir)).map_err(|error| error.to_string())?;
    let json = serde_json::to_vec_pretty(records).map_err(|error| error.to_string())?;
    crate::remote::write_private(&path, &json).map_err(|error| format!("The host couldn't keep what it runs: {error}"))
}

/// Serves one request from home, on a host.
pub(super) async fn serve(here: &Arc<super::runs::Here>, op: Op, mut send: SendStream) {
    if let Op::Rehome { endpoint, relays } = op {
        let busy = BUSY.lock().await;
        let done = match runs_one(&here.dir, &endpoint).await {
            Ok(()) => super::worker::rehome(&here.dir, &endpoint, &relays).await,
            Err(why) => Done::Refused(why),
        };
        drop(busy);
        let moved = done == Done::Ok;
        let _ = wire::write(&mut send, &done).await;
        let _ = send.finish();
        if moved {
            // Home has the answer, or it's on its way: the link to it ends,
            // and the worker starts again with its new home.
            let _ = tokio::time::timeout(Duration::from_secs(5), send.stopped()).await;
            here.rehomed();
        }
        return;
    }
    let done = answer(&here.dir, op).await;
    let _ = wire::write(&mut send, &done).await;
    let _ = send.finish();
}

async fn answer(dir: &Path, op: Op) -> Done {
    // Listing and a door's state only read, so they never wait behind a
    // create's download.
    let reads = matches!(op, Op::List | Op::Status { .. });
    let _busy = if reads { None } else { Some(BUSY.lock().await) };
    let Some(engine) = Engine::here().await else {
        return Done::Refused(NO_RUNTIME.to_owned());
    };
    let outcome = match op {
        Op::Create { name, image, size, bootstrap } => create(dir, &engine, &name, &image, &size, &bootstrap).await,
        Op::Resize { id, size } => resize(dir, &engine, &id, &size).await,
        Op::Rename { id, name } => rename(dir, &id, &name),
        Op::Archive { id } => archive(dir, &engine, &id).await,
        Op::Unarchive { id } => unarchive(dir, &engine, &id).await,
        Op::Update { id, image } => update(dir, &engine, &id, &image).await,
        Op::List => list(dir, &engine).await,
        Op::Directory { entries } => directory(dir, &engine, entries).await,
        Op::Status { id } => door(dir, &engine, &id).await,
        Op::Rehome { .. } => Err("A host moves to another home only on its own link.".to_owned()),
    };
    outcome.unwrap_or_else(Done::Refused)
}

/// Starts again, once the host's worker starts, every member that should
/// be running and isn't, each with its rules first: nothing restarts one
/// on its own (`--restart=no`).
pub(crate) async fn resume(dir: PathBuf) {
    let dir = dir.as_path();
    let _busy = BUSY.lock().await;
    let Some(engine) = Engine::here().await else { return };
    let records = read_records(dir);
    for record in records.members.iter().filter(|record| !record.archived) {
        let names = host::names(&record.id);
        if engine.running(&names.member).await && engine.running(&names.pause).await {
            continue;
        }
        engine.remove(&names).await;
        if let Err(why) = start(dir, &engine, record, &records.directory).await {
            tracing::warn!(member = %record.id, why, "a Claktory this host runs didn't start again");
        }
    }
}

pub(crate) fn named(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > NAME_MOST || name.chars().any(char::is_control) {
        return Err(format!("A Claktory's name on a host is 1 to {NAME_MOST} characters, with no line breaks."));
    }
    Ok(name.to_owned())
}

fn size_of(size: &str) -> Result<Size, String> {
    Size::named(size).ok_or_else(|| format!("\"{size}\" isn't a size: light, standard or large."))
}

/// A new member's id: its name's letters and digits, then a random part.
fn new_id(name: &str, taken: &[Record]) -> String {
    let stem: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let stem: String = stem.chars().take(24).collect::<String>().trim_end_matches('-').to_owned();
    loop {
        let mut bytes = [0u8; 4];
        getrandom::fill(&mut bytes).expect("the system's random source");
        let random = crate::encoding::hex(&bytes);
        let id = if stem.is_empty() { format!("c-{random}") } else { format!("{stem}-{random}") };
        if !taken.iter().any(|record| record.id == id) {
            return id;
        }
    }
}

fn find<'a>(records: &'a mut Records, id: &str) -> Result<&'a mut Record, String> {
    records.members.iter_mut().find(|record| record.id == id).ok_or_else(|| format!("This host runs no Claktory {id}."))
}

async fn create(dir: &Path, engine: &Engine, name: &str, image: &Image, size: &str, bootstrap: &str) -> Result<Done, String> {
    let name = named(name)?;
    size_of(size)?;
    if bootstrap.len() > BOOTSTRAP_MOST || !serde_json::from_str::<serde_json::Value>(bootstrap).is_ok_and(|value| value.is_object()) {
        return Err(format!("A bootstrap file is a JSON object of at most {} KB.", BOOTSTRAP_MOST / 1024));
    }
    let mut records = read_records(dir);
    let settings = settings(dir);
    let ports = settings.ports.map_or(PORTS, |(first, last)| Ports { first, last });
    let Some(port) = (ports.first..=ports.last).find(|port| !records.members.iter().any(|record| record.port == *port)) else {
        return Err("This host has no port left for another Claktory.".to_owned());
    };
    // Everything its rules need, before anything is made for it.
    egress_of(dir, &records.directory)?;
    let local = engine.image(dir, &mut records, image).await?;
    let record = Record { id: new_id(&name, &records.members), name, size: size.to_owned(), image: image.id.clone(), port, archived: false };
    let names = host::names(&record.id);
    let member = member_of(dir, &record, &local)?;
    let run = host::run(engine.found, &member)?;
    engine.run(&run.volume).await.map_err(|why| format!("The host couldn't make its volume: {why}"))?;
    let made = async {
        engine.write_bootstrap(&names.volume, &local, bootstrap).await?;
        start(dir, engine, &record, &records.directory).await
    }
    .await;
    if let Err(why) = made {
        engine.remove(&names).await;
        let _ = engine.run(&["volume".to_owned(), "rm".to_owned(), names.volume.clone()]).await;
        return Err(why);
    }
    tracing::info!(member = %record.id, "wrote a Claktory's bootstrap file into its volume");
    let created = Done::Created { id: record.id.clone(), address: member.address };
    records.members.push(record);
    write_records(dir, &records)?;
    // The others' rules again, so a directory entry naming the new one on
    // this host's own address reaches it.
    if records.members.len() > 1 {
        directory(dir, engine, records.directory.clone()).await?;
    }
    Ok(created)
}

async fn resize(dir: &Path, engine: &Engine, id: &str, size: &str) -> Result<Done, String> {
    size_of(size)?;
    let mut records = read_records(dir);
    let directory = records.directory.clone();
    let record = find(&mut records, id)?;
    let before = record.size.clone();
    record.size = size.to_owned();
    if !record.archived {
        let restarted = record.clone();
        engine.remove(&host::names(id)).await;
        if let Err(why) = start(dir, engine, &restarted, &directory).await {
            let mut back = restarted;
            back.size = before;
            engine.remove(&host::names(id)).await;
            let again = start(dir, engine, &back, &directory).await;
            return Err(match again {
                Ok(()) => format!("It didn't start at its new size, so it runs at its old one again: {why}"),
                Err(also) => format!("It didn't start at its new size ({why}), nor again at its old one ({also})."),
            });
        }
    }
    write_records(dir, &records)?;
    Ok(Done::Ok)
}

fn rename(dir: &Path, id: &str, name: &str) -> Result<Done, String> {
    let name = named(name)?;
    let mut records = read_records(dir);
    find(&mut records, id)?.name = name;
    write_records(dir, &records)?;
    Ok(Done::Ok)
}

async fn archive(dir: &Path, engine: &Engine, id: &str) -> Result<Done, String> {
    let mut records = read_records(dir);
    let record = find(&mut records, id)?;
    engine.remove(&host::names(id)).await;
    record.archived = true;
    write_records(dir, &records)?;
    Ok(Done::Ok)
}

async fn unarchive(dir: &Path, engine: &Engine, id: &str) -> Result<Done, String> {
    let mut records = read_records(dir);
    let directory = records.directory.clone();
    let record = find(&mut records, id)?;
    let restarted = Record { archived: false, ..record.clone() };
    engine.remove(&host::names(id)).await;
    start(dir, engine, &restarted, &directory).await?;
    record.archived = false;
    write_records(dir, &records)?;
    Ok(Done::Ok)
}

async fn update(dir: &Path, engine: &Engine, id: &str, image: &Image) -> Result<Done, String> {
    let mut records = read_records(dir);
    let directory = records.directory.clone();
    let old = find(&mut records, id)?.clone();
    if old.archived {
        return Err("It's archived: bring it back before updating it.".to_owned());
    }
    engine.image(dir, &mut records, image).await?;
    let new = Record { image: image.id.clone(), ..old.clone() };
    let names = host::names(id);
    engine.remove(&names).await;
    let came_up = match start(dir, engine, &new, &directory).await {
        Ok(()) => engine.stays_up(&names.member, up_within()).await,
        Err(why) => Err(why),
    };
    if let Err(why) = came_up {
        engine.remove(&names).await;
        let back = start(dir, engine, &old, &directory).await;
        return Err(match back {
            Ok(()) => format!("The new version didn't start, so it runs its old one again: {why}"),
            Err(also) => format!("The new version didn't start ({why}), nor the old one again ({also})."),
        });
    }
    find(&mut records, id)?.image = image.id.clone();
    write_records(dir, &records)?;
    Ok(Done::Ok)
}

async fn list(dir: &Path, engine: &Engine) -> Result<Done, String> {
    let records = read_records(dir);
    let mut listed = Vec::new();
    for record in &records.members {
        let state = if record.archived {
            State::Archived
        } else if engine.running(&host::names(&record.id).member).await {
            State::Running
        } else {
            State::Stopped
        };
        listed.push(Listed {
            id: record.id.clone(),
            name: record.name.clone(),
            size: record.size.clone(),
            state,
            image: record.image.clone(),
            address: address(dir, record.port)?,
        });
    }
    Ok(Done::Listed(listed))
}

async fn directory(dir: &Path, engine: &Engine, entries: Vec<SocketAddr>) -> Result<Done, String> {
    let mut records = read_records(dir);
    records.directory = entries;
    write_records(dir, &records)?;
    let mut failed = Vec::new();
    let egress = egress_of(dir, &records.directory);
    for record in records.members.iter().filter(|record| !record.archived) {
        let names = host::names(&record.id);
        let (member, pause) = (engine.running(&names.member).await, engine.running(&names.pause).await);
        if !member && !pause {
            continue;
        }
        let loaded = match (&egress, pause) {
            (Ok(egress), true) => engine.swap_rules(dir, record, egress).await,
            (Err(why), _) => Err(why.clone()),
            (_, false) => Err("its network isn't running".to_owned()),
        };
        if let Err(why) = loaded {
            // Its rules may be the old ones or none: it doesn't run on.
            engine.remove(&names).await;
            failed.push(format!("{}: {why}", record.name));
        }
    }
    if failed.is_empty() { Ok(Done::Ok) } else { Err(format!("These were stopped, since their rules couldn't be changed: {}", failed.join("; "))) }
}

/// Where a member's Claktory writes its own endpoint, beside its key.
const ENDPOINT_FILE: &str = "remote/endpoint";

/// The door state and endpoint the member `id` wrote.
async fn door(dir: &Path, engine: &Engine, id: &str) -> Result<Done, String> {
    let records = read_records(dir);
    let record = records.members.iter().find(|record| record.id == id).ok_or_else(|| format!("This host runs no Claktory {id}."))?;
    let door = match engine.home_file(dir, record, "door-state", DOOR_MOST).await {
        Some(said) => Door::read(&said),
        None => Door::Unknown,
    };
    let endpoint = engine.home_file(dir, record, ENDPOINT_FILE, 64).await.as_deref().and_then(endpoint_read).unwrap_or_default().to_owned();
    Ok(Done::Status { door, endpoint })
}

/// A host moves only to a Claktory it runs itself: one of its members
/// that's running wrote `endpoint` as its own.
async fn runs_one(dir: &Path, endpoint: &str) -> Result<(), String> {
    let refused = || "it doesn't run that Claktory.".to_owned();
    let engine = Engine::here().await.ok_or_else(refused)?;
    for record in read_records(dir).members.iter().filter(|record| !record.archived) {
        if !engine.running(&host::names(&record.id).member).await {
            continue;
        }
        if engine.home_file(dir, record, ENDPOINT_FILE, 64).await.as_deref().and_then(endpoint_read) == Some(endpoint) {
            return Ok(());
        }
    }
    Err(refused())
}

impl Engine {
    /// The file `name` in a member's Claktory home, at most `most` bytes,
    /// read by a container of its image with no network and no capability,
    /// as its own user, its volume read-only: that one file, never
    /// anything else of it. None when it can't be read, or is longer.
    async fn home_file(&self, dir: &Path, record: &Record, name: &str, most: usize) -> Option<String> {
        let names = host::names(&record.id);
        let local = self.local_image(dir, &record.image).await.ok()?;
        let args: Vec<String> = ["run", "--rm", "--network", "none", "--cap-drop=ALL", "--security-opt", "no-new-privileges", "--read-only", "--user", "1000:1000"]
            .into_iter()
            .map(str::to_owned)
            .chain([
                "--mount".to_owned(),
                format!("type=volume,source={},target={},readonly", names.volume, host::HOME_INSIDE),
                "--entrypoint".to_owned(),
                "/usr/bin/head".to_owned(),
                local,
                "-c".to_owned(),
                (most + 1).to_string(),
                format!("{}/.factory/{name}", host::HOME_INSIDE),
            ])
            .collect();
        let said = self.run(&args).await.ok()?;
        (said.len() <= most).then_some(said)
    }
}

/// Starts `record`: its network's container, its rules there, read back,
/// then it. Nothing of it runs before its rules are in place, and it isn't
/// left running if its network's container started again meanwhile:
/// Podman starts a stopped container a new one joins, in a new namespace
/// with no rules.
async fn start(dir: &Path, engine: &Engine, record: &Record, directory: &[SocketAddr]) -> Result<(), String> {
    let local = engine.local_image(dir, &record.image).await?;
    let member = member_of(dir, record, &local)?;
    let run = host::run(engine.found, &member)?;
    let names = host::names(&record.id);
    let mut pause = run.pause.clone();
    let egress = egress_of(dir, directory)?;
    engine.pause_options(&mut pause, egress.resolver)?;
    let mut args = run.member.clone();
    engine.member_options(&mut args)?;
    engine.run(&pause).await.map_err(|why| format!("Its network didn't start: {why}"))?;
    let Some(network) = engine.incarnation(&names.pause).await else {
        engine.remove(&names).await;
        return Err("Its network stopped as it started, so it wasn't started.".to_owned());
    };
    if let Err(why) = engine.load_rules(&record.id, &local, &egress).await {
        engine.remove(&names).await;
        return Err(format!("Its network's rules couldn't be put in place, so it wasn't started: {why}"));
    }
    // The rules are in this run of its network's container: the member
    // starts only in it, and counts as started in it only when that run
    // is still the one after (the same process, so the namespace it
    // joined is the one the rules went into).
    if engine.incarnation(&names.pause).await.as_ref() != Some(&network) {
        engine.remove(&names).await;
        return Err("Its network started again while its rules were put in place, so it wasn't started.".to_owned());
    }
    if let Err(why) = engine.run(&args).await {
        engine.remove(&names).await;
        return Err(format!("It didn't start: {why}"));
    }
    if engine.incarnation(&names.pause).await.as_ref() != Some(&network) {
        engine.remove(&names).await;
        return Err(NETWORK_AGAIN.to_owned());
    }
    Ok(())
}

/// Why a member whose network's container started again under it was
/// stopped.
const NETWORK_AGAIN: &str = "Its network started again while its rules were put in place, so it may have none: it was stopped.";

/// `record` as the host runs it, its image by the id this host's runtime
/// has it under (`local`).
fn member_of<'a>(dir: &Path, record: &'a Record, local: &'a str) -> Result<Member<'a>, String> {
    Ok(Member { id: &record.id, image: local, size: size_of(&record.size)?, address: address(dir, record.port)? })
}

fn settings(dir: &Path) -> Settings {
    std::fs::read(dir.join("host.json")).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// The host's private address and network's prefix: its settings', else
/// its first interface on a private network.
fn private(dir: &Path) -> Option<(IpAddr, u8)> {
    let settings = settings(dir);
    match settings.private_address {
        Some(ip) => Some((ip, settings.private_prefix.unwrap_or(if ip.is_ipv4() { 24 } else { 64 }))),
        None => egress::private_here(&ip_addresses()),
    }
}

fn address(dir: &Path, port: u16) -> Result<SocketAddr, String> {
    let (ip, _) = private(dir).ok_or_else(|| {
        "This host has no address on a private network: connect it to the organization's private network, or name its address in host.json.".to_owned()
    })?;
    Ok(SocketAddr::new(ip, port))
}

fn egress_of(dir: &Path, directory: &[SocketAddr]) -> Result<Egress, String> {
    let settings = settings(dir);
    let own_ports = read_records(dir).members.iter().map(|record| record.port).collect();
    let resolver = settings
        .resolver
        .or_else(egress::resolver_here)
        .ok_or_else(|| "This host has no resolver its Claktories can ask: name one in host.json.".to_owned())?;
    Ok(Egress {
        resolver,
        directory: directory.to_vec(),
        host: host_addresses()?,
        own_ports,
        private: private(dir),
        ports: settings.ports.map_or(PORTS, |(first, last)| Ports { first, last }),
    })
}

/// `ip -j addr`'s output, or empty when it can't be read.
fn ip_addresses() -> String {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(said) = crate::locking::lock(&PROGRAM).as_ref().and_then(|test| test.ip_json.clone()) {
        return said;
    }
    std::process::Command::new("ip")
        .args(["-j", "addr"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default()
}

/// Every address the host has, with its prefix: Err when they can't be
/// read, so no member starts without the rules that keep it off them.
fn host_addresses() -> Result<Vec<(IpAddr, u8)>, String> {
    let host: Vec<(IpAddr, u8)> = egress::addresses(&ip_addresses());
    if !host.iter().any(|(ip, _)| !ip.is_loopback()) {
        return Err("This host's own addresses couldn't be read (ip -j addr), so no Claktory starts there: install iproute2.".to_owned());
    }
    Ok(host)
}

/// The container runtime as the host runs it.
struct Engine {
    found: Found,
    program: PathBuf,
    /// Podman without root: its network is pasta's or slirp4netns's.
    rootless: bool,
}

/// Tests: the program run in place of Podman or Docker.
#[cfg(any(test, feature = "test-hooks"))]
static PROGRAM: std::sync::Mutex<Option<TestRuntime>> = std::sync::Mutex::new(None);

#[cfg(any(test, feature = "test-hooks"))]
#[derive(Clone)]
struct TestRuntime {
    /// The program run in place of Podman or Docker; None: the host's own,
    /// found, rootless or not, and its AppArmor, as a release finds them.
    stand_in: Option<StandIn>,
    seccomp: PathBuf,
    /// The channel images come from, in place of the release's.
    channel: String,
    /// How long an updated member has to stay up.
    up_within: Duration,
    /// What `ip -j addr` says; None: what the host's own says.
    ip_json: Option<String>,
}

#[cfg(any(test, feature = "test-hooks"))]
#[derive(Clone)]
struct StandIn {
    program: PathBuf,
    found: Found,
    rootless: bool,
    /// AppArmor: off, or on with Claktory's profile loaded or not.
    apparmor: Option<bool>,
}

/// Tests: `program` runs in place of Podman, with `seccomp` as the
/// profile it's given, images come from the channel at `channel` (a
/// folder's `latest.json`), an updated member has `up_within` to stay up,
/// and `ip -j addr` says `ip_json`.
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub fn set_runtime_for_test(program: PathBuf, seccomp: PathBuf, channel: String, up_within: Duration, ip_json: &str) {
    let found = Found { runtime: host::Runtime::Podman, disk: host::Disk::Measured };
    let stand_in = StandIn { program, found, rootless: false, apparmor: None };
    *crate::locking::lock(&PROGRAM) = Some(TestRuntime { stand_in: Some(stand_in), seccomp, channel, up_within, ip_json: Some(ip_json.to_owned()) });
}

/// Tests on a real host: its own Podman or Docker, as a release finds
/// them, with `seccomp` as the profile (refused unless it's the one
/// Claktory ships), images from the channel at `channel`, and `ip -j addr`
/// as the host says it unless `ip_json` says otherwise.
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub fn set_real_runtime_for_test(seccomp: PathBuf, channel: String, ip_json: Option<&str>) {
    *crate::locking::lock(&PROGRAM) =
        Some(TestRuntime { stand_in: None, seccomp, channel, up_within: UPDATE_UP_WITHIN, ip_json: ip_json.map(str::to_owned) });
}

/// Tests: the stand-in is Docker from now on, on a host whose AppArmor is
/// off (None), or on with Claktory's profile loaded or not.
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub fn set_docker_for_test(apparmor: Option<bool>) {
    if let Some(stand_in) = crate::locking::lock(&PROGRAM).as_mut().and_then(|test| test.stand_in.as_mut()) {
        stand_in.found.runtime = host::Runtime::Docker;
        stand_in.apparmor = apparmor;
    }
}

/// Tests: sends `op`, as JSON, to the host `computer`, and its answer as
/// JSON.
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub async fn ask_for_test(factory: &Factory, computer: &str, op: serde_json::Value) -> Result<serde_json::Value, String> {
    let op: Op = serde_json::from_value(op).map_err(|error| error.to_string())?;
    let done = ask(factory, computer, &op).await?;
    serde_json::to_value(done).map_err(|error| error.to_string())
}

/// Tests: what every host runs, asked now (`list_all`).
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub async fn list_all_for_test(factory: Arc<Factory>) {
    list_all(factory).await;
}

/// How long an updated member has to stay up before it counts as started.
fn up_within() -> Duration {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(test) = crate::locking::lock(&PROGRAM).clone() {
        return test.up_within;
    }
    UPDATE_UP_WITHIN
}

/// The release channel `version`'s manifest is read from: the one this
/// host's worker updates from.
fn source(version: &str) -> Result<super::update::Source, String> {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(test) = crate::locking::lock(&PROGRAM).clone() {
        return Ok(super::update::Source { url: test.channel, keys: None });
    }
    super::update::Source::pinned(version)
}

impl Engine {
    async fn here() -> Option<Engine> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(test) = crate::locking::lock(&PROGRAM).clone().and_then(|test| test.stand_in) {
            return Some(Engine { found: test.found, program: test.program, rootless: test.rootless });
        }
        let found = host::found().await?;
        let program = PathBuf::from(found.runtime.program());
        let rootless = match found.runtime {
            host::Runtime::Podman => output(&program, &["info", "--format", "{{.Host.Security.Rootless}}"]).await.is_ok_and(|out| out.trim() == "true"),
            host::Runtime::Docker => false,
        };
        Some(Engine { found, program, rootless })
    }

    async fn run(&self, args: &[String]) -> Result<String, String> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        output(&self.program, &args).await
    }

    async fn running(&self, container: &str) -> bool {
        self.run(&["container".into(), "inspect".into(), "--format".into(), "{{.State.Running}}".into(), container.into()])
            .await
            .is_ok_and(|out| out.trim() == "true")
    }

    /// Stops and removes a member's containers, never its volume.
    async fn remove(&self, names: &Names) {
        for container in [&names.member, &names.pause] {
            let _ = self.run(&["rm".into(), "--force".into(), container.clone()]).await;
        }
    }

    /// Ok once `container` has run for `within` and still does.
    async fn stays_up(&self, container: &str, within: Duration) -> Result<(), String> {
        let started = tokio::time::Instant::now();
        while started.elapsed() < within {
            if !self.running(container).await {
                return Err("it stopped as it started".to_owned());
            }
            tokio::time::sleep((within / 10).min(Duration::from_secs(5))).await;
        }
        Ok(())
    }

    /// The pause container's: the resolver its members ask, under rootless
    /// Podman pasta without a way back to the host's loopback or its
    /// gateway, and the seccomp profile Claktory ships.
    fn pause_options(&self, args: &mut Vec<String>, resolver: IpAddr) -> Result<(), String> {
        let mut options = vec!["--dns".to_owned(), resolver.to_string()];
        options.extend(["--security-opt".to_owned(), format!("seccomp={}", seccomp_profile()?.display())]);
        if self.found.runtime == host::Runtime::Podman && self.rootless {
            options.extend(["--network".to_owned(), "pasta:--no-map-gw,-T,none,-U,none".to_owned()]);
        }
        let at = args.iter().position(|arg| arg == "--entrypoint").unwrap_or(args.len());
        args.splice(at..at, options);
        Ok(())
    }

    /// The member's: where its bootstrap file is, the seccomp profile
    /// Claktory ships (checked against the pinned one), and under Docker
    /// where AppArmor is on, Claktory's AppArmor profile: without them it
    /// doesn't run, never on the runtime's defaults.
    fn member_options(&self, args: &mut Vec<String>) -> Result<(), String> {
        let mut options = vec!["--env".to_owned(), format!("FACTORY_BOOTSTRAP={BOOTSTRAP_INSIDE}")];
        let profile = seccomp_profile()?;
        options.extend(["--security-opt".to_owned(), format!("seccomp={}", profile.display())]);
        if self.found.runtime == host::Runtime::Docker && apparmor_on() {
            match apparmor_profile() {
                Profile::Enforced => {}
                Profile::Missing => {
                    return Err(format!(
                        "AppArmor is on here, and Claktory's profile for its Claktories ({APPARMOR_PROFILE}) isn't loaded, so none runs: install Claktory's host again."
                    ));
                }
                Profile::NotEnforced(mode) => {
                    return Err(format!(
                        "AppArmor is on here, and Claktory's profile for its Claktories ({APPARMOR_PROFILE}) is in {mode} mode, which denies nothing, so none runs: load it in enforce mode, or install Claktory's host again."
                    ));
                }
            }
            options.extend(["--security-opt".to_owned(), format!("apparmor={APPARMOR_PROFILE}")]);
        }
        let at = args.len().saturating_sub(1);
        args.splice(at..at, options);
        Ok(())
    }

    /// Writes the bootstrap file into the volume, 0600 and the member's, by
    /// a container of its image that has no network and no capability,
    /// from its input: never in an argument, a variable or a label.
    async fn write_bootstrap(&self, volume: &str, image: &str, bootstrap: &str) -> Result<(), String> {
        let args: Vec<String> = [
            "run",
            "--rm",
            "--interactive",
            "--network",
            "none",
            "--cap-drop=ALL",
            "--security-opt",
            "no-new-privileges",
            "--read-only",
            "--user",
            "1000:1000",
        ]
        .into_iter()
        .map(str::to_owned)
        .chain([
            "--mount".to_owned(),
            format!("type=volume,source={volume},target={}", host::HOME_INSIDE),
            "--entrypoint".to_owned(),
            "/bin/sh".to_owned(),
            image.to_owned(),
            "-c".to_owned(),
            format!("umask 077 && cat > {BOOTSTRAP_INSIDE}"),
        ])
        .collect();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        fed(&self.program, &args, bootstrap.as_bytes()).await.map(|_| ()).map_err(|why| format!("The host couldn't write its bootstrap file: {why}"))
    }

    /// `egress`'s rules in place of the ones running `record` has, in the
    /// same run of its network's container (`incarnation`): Err when that
    /// container started again meanwhile, its rules then unknown.
    async fn swap_rules(&self, dir: &Path, record: &Record, egress: &Egress) -> Result<(), String> {
        let local = self.local_image(dir, &record.image).await?;
        let pause = host::names(&record.id).pause;
        let before = self.incarnation(&pause).await.ok_or_else(|| "its network isn't running".to_owned())?;
        self.load_rules(&record.id, &local, egress).await?;
        if self.incarnation(&pause).await.as_ref() == Some(&before) { Ok(()) } else { Err(NETWORK_AGAIN.to_owned()) }
    }

    /// Which run of `container` this is, while it runs: its process and
    /// when it started, as the runtime says; None when it isn't running or
    /// the runtime can't say.
    async fn incarnation(&self, container: &str) -> Option<String> {
        let format = "{{.State.Running}} {{.State.Pid}} {{.State.StartedAt}}";
        let said = self.run(&["container".into(), "inspect".into(), "--format".into(), format.into(), container.into()]).await.ok()?;
        let run = said.trim().strip_prefix("true ")?;
        (!run.trim().is_empty() && !run.starts_with("0 ")).then(|| run.to_owned())
    }

    /// Loads `egress`'s rules into the namespace member `id`'s network's
    /// container holds, by a container of the image with only
    /// CAP_NET_ADMIN in that namespace, then reads the table back: Err
    /// unless it holds them. Both are labelled `claktory.rules=<id>` and
    /// `claktory.rules.step=load` or `read`, so the runtime's events say
    /// whose rules each was and which step.
    async fn load_rules(&self, id: &str, image: &str, egress: &Egress) -> Result<(), String> {
        let pause = host::names(id).pause;
        let nft = |step: &str, more: &[&str]| -> Vec<String> {
            ["run", "--rm", "--interactive", "--network"]
                .into_iter()
                .map(str::to_owned)
                .chain([
                    format!("container:{pause}"),
                    "--label".to_owned(),
                    format!("claktory.rules={id}"),
                    "--label".to_owned(),
                    format!("claktory.rules.step={step}"),
                    "--cap-drop=ALL".to_owned(),
                    "--cap-add=NET_ADMIN".to_owned(),
                    "--security-opt".to_owned(),
                    "no-new-privileges".to_owned(),
                    "--read-only".to_owned(),
                    "--user".to_owned(),
                    "0:0".to_owned(),
                    "--entrypoint".to_owned(),
                    "/usr/sbin/nft".to_owned(),
                    image.to_owned(),
                ])
                .chain(more.iter().map(|arg| (*arg).to_owned()))
                .collect()
        };
        let load = nft("load", &["-f", "-"]);
        let load: Vec<&str> = load.iter().map(String::as_str).collect();
        fed(&self.program, &load, egress::script(egress).as_bytes()).await?;
        let list = nft("read", &["list", "table", "inet", egress::TABLE]);
        let listed = self.run(&list).await?;
        if egress::holds(&listed, egress) { Ok(()) } else { Err("the rules read back aren't the ones loaded".to_owned()) }
    }

    /// Makes sure the image `image.id` is here, as its release's signed
    /// manifest names it: the manifest read and checked every time, and
    /// the image fetched, checked and loaded only when it isn't here yet.
    /// The id this host runs it by (`local_image`), kept in `records`, and
    /// written, when the store names it otherwise.
    async fn image(&self, dir: &Path, records: &mut Records, image: &Image) -> Result<String, String> {
        if !host::image_id(&image.id) || !crate::update::plain(&image.version) {
            return Err("An image is named by its release's version and its id (sha256:…).".to_owned());
        }
        let source = source(&image.version)?;
        let mut channel = crate::channel::Channel::new(crate::home::Home::new(dir.to_path_buf()), source.url.clone());
        if let Some(keys) = source.keys {
            channel = channel.signed_by(keys);
        }
        let manifest = channel.manifest().await.map_err(|error| format!("Claktory {}'s release couldn't be read: {error}", image.version))?;
        if manifest.version != image.version {
            return Err(format!("The release read for Claktory {} is another version's.", image.version));
        }
        let key = format!("linux-{}", std::env::consts::ARCH);
        let Some(named) = manifest.image.get(&key) else {
            return Err(format!("Claktory {} has no image for {key}.", image.version));
        };
        if named.id != image.id {
            return Err(format!("Claktory {}'s release names another image than the one asked for.", image.version));
        }
        if let Ok(local) = self.local_image(dir, &image.id).await {
            return Ok(local);
        }
        let folder = dir.join("host").join("images");
        std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        let tarball = folder.join(format!(".download-{}.tar.xz", image.version));
        let _ = std::fs::remove_file(&tarball);
        let expected = crate::channel::Tarball { url: named.url.clone(), sha256: named.sha256.clone(), size: named.size };
        let checked = crate::channel::download_checked(&expected, &tarball).await;
        let loaded = match checked {
            Ok(Ok(())) => self.run(&["load".into(), "--input".into(), tarball.display().to_string()]).await,
            Ok(Err(why)) => Err(format!("Claktory {}'s image isn't what its release says: {why}", image.version)),
            Err(error) => Err(format!("Claktory {}'s image couldn't be fetched: {error}", image.version)),
        };
        let _ = std::fs::remove_file(&tarball);
        let said = loaded?;
        let refused = || format!("Claktory {}'s image didn't load as the one its release names.", image.version);
        let here = self.image_id_of(&image.id).await;
        if here.as_deref() == Some(image.id.as_str()) {
            return Ok(image.id.clone());
        }
        // A store that names it otherwise: each image the load said it
        // made, or the one the store finds by the signed id, counts only
        // once its saved config is the signed one.
        let mut candidates = Vec::new();
        for line in said.lines() {
            let named = line.strip_prefix("Loaded image ID:").or_else(|| line.strip_prefix("Loaded image:")).map(str::trim);
            if let Some(id) = match named {
                Some(named) => self.image_id_of(named).await,
                None => None,
            } {
                candidates.push(id);
            }
        }
        candidates.extend(here);
        for local in candidates {
            if self.saved_config(&local).await.as_deref() == Ok(image.id.as_str()) {
                records.images.retain(|pinned| pinned.config != image.id);
                records.images.push(Pinned { version: image.version.clone(), config: image.id.clone(), local: local.clone() });
                write_records(dir, records)?;
                return Ok(local);
            }
        }
        Err(refused())
    }

    /// The id this host's runtime runs Claktory's image `config` (the config
    /// digest a release signs) by: that id itself in a store that names
    /// images by their config (Podman's, Docker's classic store), else the
    /// one kept for it once its saved config was the signed one, while the
    /// store still has it under that id.
    async fn local_image(&self, dir: &Path, config: &str) -> Result<String, String> {
        if self.image_id_of(config).await.as_deref() == Some(config) {
            return Ok(config.to_owned());
        }
        let gone = || "Claktory's image isn't on this host as its release names it: update this Claktory to load it again.".to_owned();
        let pinned = read_records(dir).images.into_iter().find(|pinned| pinned.config == config).ok_or_else(gone)?;
        if self.image_id_of(&pinned.local).await.as_deref() == Some(pinned.local.as_str()) { Ok(pinned.local) } else { Err(gone()) }
    }

    /// The id the runtime gives the image `reference` (`sha256:<hex>`);
    /// None when it has none by that reference.
    async fn image_id_of(&self, reference: &str) -> Option<String> {
        let said = self.run(&["image".into(), "inspect".into(), "--format".into(), "{{.Id}}".into(), reference.to_owned()]).await.ok()?;
        let said = said.trim();
        let id = if said.starts_with("sha256:") { said.to_owned() } else { format!("sha256:{said}") };
        host::image_id(&id).then_some(id)
    }

    /// The config digest of the image the runtime holds as `local`, from
    /// its own saved copy (`save`), its config's bytes hashed.
    async fn saved_config(&self, local: &str) -> Result<String, String> {
        let (program, local) = (self.program.clone(), local.to_owned());
        tokio::task::spawn_blocking(move || {
            let mut child = std::process::Command::new(&program)
                .args(["save", &local])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|error| format!("{} didn't run: {error}", program.display()))?;
            let mut out = child.stdout.take().ok_or_else(|| "no output".to_owned())?;
            let read = config_of_save(&mut out);
            if read.is_ok() {
                let _ = std::io::copy(&mut out, &mut std::io::sink());
            } else {
                let _ = child.kill();
            }
            let ended = child.wait().map_err(|error| error.to_string())?;
            match read {
                Ok(config) if ended.success() => Ok(config),
                Ok(_) => Err(format!("the runtime's save of {local} failed")),
                Err(why) => Err(why),
            }
        })
        .await
        .map_err(|error| error.to_string())?
    }
}

/// The most of one entry of a saved image read to find its config: its
/// manifest and config, never its layers.
const SAVED_ENTRY_MOST: u64 = 1024 * 1024;

/// One image in a saved archive's `manifest.json`.
#[derive(Deserialize)]
struct Saved {
    #[serde(rename = "Config")]
    config: String,
}

/// The config digest (`sha256:<hex>`) of the one image in a runtime's
/// saved archive (`docker save`, either store's layout): the file its
/// `manifest.json` names as its config, whose bytes hash to the name it
/// has there.
fn config_of_save(archive: impl std::io::Read) -> Result<String, String> {
    use sha2::Digest as _;
    use std::io::Read as _;
    let mut small = HashMap::new();
    let mut archive = tar::Archive::new(archive);
    for entry in archive.entries().map_err(|error| format!("the saved image doesn't read: {error}"))? {
        let mut entry = entry.map_err(|error| format!("the saved image doesn't read: {error}"))?;
        if entry.size() > SAVED_ENTRY_MOST {
            continue;
        }
        let path = entry.path().map_err(|error| error.to_string())?.to_string_lossy().trim_start_matches("./").to_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(|error| format!("the saved image doesn't read: {error}"))?;
        small.insert(path, bytes);
    }
    let manifest = small.get("manifest.json").ok_or_else(|| "the saved image has no manifest.json".to_owned())?;
    let saved: Vec<Saved> = serde_json::from_slice(manifest).map_err(|error| format!("the saved image's manifest.json doesn't read: {error}"))?;
    let [saved] = saved.as_slice() else {
        return Err(format!("the saved archive holds {} images, not one", saved.len()));
    };
    let named = saved.config.rsplit('/').next().unwrap_or_default().trim_end_matches(".json");
    let bytes = small.get(saved.config.trim_start_matches("./")).ok_or_else(|| format!("the saved image has no config at {}", saved.config))?;
    let hashed = crate::encoding::hex(&sha2::Sha256::digest(bytes));
    if named != hashed {
        return Err(format!("the saved image's config is named {named} but hashes to {hashed}"));
    }
    Ok(format!("sha256:{hashed}"))
}

/// The SHA-256 of the seccomp profile Claktory ships for its Claktories
/// on a host (scripts/image/seccomp.json): a host uses no other.
const SECCOMP_SHA256: &str = "a94cd3b0f3a2e5a5f418c16484c8f4977dbc86a9eca639c986a0e8834eb25f77";

/// The AppArmor profile a member runs under on Docker where AppArmor is on.
const APPARMOR_PROFILE: &str = "claktory-member";

/// The seccomp profile shipped beside the host's own program, once its
/// SHA-256 is the pinned one.
fn seccomp_profile() -> Result<PathBuf, String> {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(test) = crate::locking::lock(&PROGRAM).clone() {
        return if test.stand_in.is_some() { Ok(test.seccomp) } else { shipped(test.seccomp) };
    }
    let profile = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("seccomp.json"))).ok_or_else(no_profile)?;
    shipped(profile)
}

fn no_profile() -> String {
    "This host has no seccomp profile from Claktory's release, so it runs no Claktories: install Claktory's host again.".to_owned()
}

/// `profile`, once its SHA-256 is the pinned one.
fn shipped(profile: PathBuf) -> Result<PathBuf, String> {
    let bytes = std::fs::read(&profile).map_err(|_| no_profile())?;
    use sha2::Digest;
    if crate::encoding::hex(&sha2::Sha256::digest(&bytes)) != SECCOMP_SHA256 {
        return Err("This host's seccomp profile isn't the one Claktory ships, so it runs no Claktories: install Claktory's host again.".to_owned());
    }
    Ok(profile)
}

fn apparmor_on() -> bool {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(test) = crate::locking::lock(&PROGRAM).clone().and_then(|test| test.stand_in) {
        return test.apparmor.is_some();
    }
    std::fs::read_to_string("/sys/module/apparmor/parameters/enabled").is_ok_and(|enabled| enabled.trim() == "Y")
}

/// Claktory's AppArmor profile as the kernel holds it.
#[derive(Debug, PartialEq, Eq)]
enum Profile {
    /// Loaded once, and enforced.
    Enforced,
    /// Loaded once, in another mode (complain: it denies nothing).
    NotEnforced(String),
    /// Not loaded, loaded more than once, or not readable.
    Missing,
}

fn apparmor_profile() -> Profile {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(test) = crate::locking::lock(&PROGRAM).clone().and_then(|test| test.stand_in) {
        return if test.apparmor == Some(true) { Profile::Enforced } else { Profile::Missing };
    }
    profile_in(Path::new("/sys/kernel/security/apparmor"))
}

/// Claktory's profile as AppArmor at `apparmor` (its securityfs folder)
/// holds it, matched by its exact name. The policy tree is read first,
/// since anyone may read it, where the kernel keeps the profiles list for
/// root (Ubuntu 24.04's); that list only where there's no tree. Anything in
/// the tree that can't be read makes it Missing.
fn profile_in(apparmor: &Path) -> Profile {
    let mode = |mode: &str| if mode == "enforce" { Profile::Enforced } else { Profile::NotEnforced(mode.to_owned()) };
    match std::fs::read_dir(apparmor.join("policy/profiles")) {
        Ok(profiles) => {
            let mut named = Vec::new();
            for profile in profiles {
                let Ok(profile) = profile else { return Profile::Missing };
                let Ok(name) = std::fs::read_to_string(profile.path().join("name")) else { return Profile::Missing };
                if name.trim() == APPARMOR_PROFILE {
                    named.push(profile.path());
                }
            }
            return match named.as_slice() {
                [profile] => std::fs::read_to_string(profile.join("mode")).map_or(Profile::Missing, |read| mode(read.trim())),
                _ => Profile::Missing,
            };
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Profile::Missing,
    }
    let listed: Vec<String> = std::fs::read_to_string(apparmor.join("profiles"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.strip_prefix(APPARMOR_PROFILE)?.strip_prefix(" (")?.strip_suffix(')').map(str::to_owned))
        .collect();
    match listed.as_slice() {
        [listed] => mode(listed),
        _ => Profile::Missing,
    }
}

/// Runs `program` with `args`: its output, or the last line it said why.
async fn output(program: &Path, args: &[&str]) -> Result<String, String> {
    fed(program, args, &[]).await
}

async fn fed(program: &Path, args: &[&str], input: &[u8]) -> Result<String, String> {
    use tokio::io::AsyncWriteExt;
    let mut child = tokio::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("{} didn't run: {error}", program.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input).await;
    }
    let out = child.wait_with_output().await.map_err(|error| error.to_string())?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    let last = said.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("it failed").trim();
    Err(last.chars().take(300).collect())
}

/// What home knows each host runs, as it last listed it.
#[derive(Default)]
pub(crate) struct Known(pub(crate) std::sync::Mutex<HashMap<String, Vec<Listed>>>);

/// What `computer`, a host, runs, as it last said: for the app.
pub(crate) fn shown(factory: &Factory, computer: &str) -> Vec<factory_protocol::v1::HostedClaktory> {
    use factory_protocol::v1::{HostedClaktory, HostedClaktoryState};
    let known = crate::locking::lock(&factory.computers.known.0);
    known
        .get(computer)
        .map(|listed| {
            listed
                .iter()
                .map(|listed| HostedClaktory {
                    id: listed.id.clone(),
                    name: listed.name.clone(),
                    size: listed.size.clone(),
                    state: match listed.state {
                        State::Running => HostedClaktoryState::Running,
                        State::Stopped => HostedClaktoryState::Stopped,
                        State::Archived => HostedClaktoryState::Archived,
                    }
                    .into(),
                    address: listed.address.to_string(),
                    image: listed.image.clone(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Home: asks every connected host what it runs, and keeps the answers.
pub(crate) async fn list_all(factory: Arc<Factory>) {
    let hosts: Vec<String> = factory
        .computers
        .view(&factory)
        .into_iter()
        .filter(|computer| computer.role() == factory_protocol::v1::ComputerRole::Host)
        .map(|computer| computer.id)
        .collect();
    let mut answers = HashMap::new();
    for computer in hosts {
        if let Ok(Ok(listed)) = tokio::time::timeout(LIST_WITHIN, listed(&factory, &computer)).await {
            answers.insert(computer, listed);
        }
    }
    let changed = {
        let mut known = crate::locking::lock(&factory.computers.known.0);
        let changed = *known != answers;
        *known = answers;
        changed
    };
    if changed {
        factory.broadcast_workspace(&factory.lock());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut archive = tar::Builder::new(Vec::new());
        for (path, bytes) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            archive.append_data(&mut header, path, *bytes).expect("entry");
        }
        archive.into_inner().expect("archive")
    }

    #[test]
    fn a_saved_image_s_config_counts_only_when_its_bytes_hash_to_its_name() {
        use sha2::Digest as _;
        let config: &[u8] = br#"{"rootfs":{"type":"layers","diff_ids":[]}}"#;
        let hex = crate::encoding::hex(&sha2::Sha256::digest(config));
        let layer = vec![0u8; SAVED_ENTRY_MOST as usize + 1];
        let classic = format!(r#"[{{"Config":"{hex}.json","Layers":["l/layer.tar"]}}]"#);
        let at_root = format!("{hex}.json");
        let read = config_of_save(&saved(&[("l/layer.tar", &layer), (&at_root, config), ("manifest.json", classic.as_bytes())])[..]);
        assert_eq!(read, Ok(format!("sha256:{hex}")), "the classic store's layout");
        let containerd = format!(r#"[{{"Config":"blobs/sha256/{hex}","Layers":[]}}]"#);
        let blob = format!("./blobs/sha256/{hex}");
        let read = config_of_save(&saved(&[("./manifest.json", containerd.as_bytes()), (&blob, config)])[..]);
        assert_eq!(read, Ok(format!("sha256:{hex}")), "the containerd store's layout, manifest first");

        let other = "0".repeat(64);
        let renamed = format!(r#"[{{"Config":"blobs/sha256/{other}"}}]"#);
        let wrong = format!("blobs/sha256/{other}");
        assert!(config_of_save(&saved(&[("manifest.json", renamed.as_bytes()), (&wrong, config)])[..]).is_err(), "named for another config");
        let two = format!(r#"[{{"Config":"{blob}"}},{{"Config":"{blob}"}}]"#);
        assert!(config_of_save(&saved(&[("manifest.json", two.as_bytes()), (&blob, config)])[..]).is_err(), "two images");
        assert!(config_of_save(&saved(&[("manifest.json", containerd.as_bytes())])[..]).is_err(), "no config");
        assert!(config_of_save(&saved(&[(&blob, config)])[..]).is_err(), "no manifest");
        assert!(config_of_save(&b"not a tar archive"[..]).is_err());
    }

    #[test]
    fn claktorys_apparmor_profile_counts_only_once_and_enforced() {
        let tree = |profiles: &[(&str, &str, &str)]| {
            let dir = crate::test_dir::create(&std::env::temp_dir());
            std::fs::create_dir_all(dir.join("policy/profiles")).expect("tree");
            for (folder, name, mode) in profiles {
                let profile = dir.join("policy/profiles").join(folder);
                std::fs::create_dir_all(&profile).expect("folder");
                std::fs::write(profile.join("name"), format!("{name}\n")).expect("name");
                std::fs::write(profile.join("mode"), format!("{mode}\n")).expect("mode");
            }
            dir
        };
        let enforce = [("docker-default.3", "docker-default", "enforce"), ("claktory-member.118", "claktory-member", "enforce")];
        assert_eq!(profile_in(&tree(&enforce)), Profile::Enforced);
        assert_eq!(profile_in(&tree(&[("claktory-member.118", "claktory-member", "complain")])), Profile::NotEnforced("complain".into()));
        assert_eq!(profile_in(&tree(&[("claktory-member.x.2", "claktory-member.x", "enforce")])), Profile::Missing, "another profile's name");
        assert_eq!(profile_in(&tree(&[])), Profile::Missing);
        let twice = [("claktory-member.1", "claktory-member", "enforce"), ("claktory-member.2", "claktory-member", "enforce")];
        assert_eq!(profile_in(&tree(&twice)), Profile::Missing, "two of that name");
        let unreadable = crate::test_dir::create(&std::env::temp_dir());
        assert_eq!(profile_in(&unreadable), Profile::Missing, "neither the tree nor the list readable");
        let nameless = tree(&enforce);
        std::fs::create_dir_all(nameless.join("policy/profiles/unreadable.4")).expect("an entry without its name");
        assert_eq!(profile_in(&nameless), Profile::Missing, "an entry whose name can't be read");
        let no_mode = tree(&enforce);
        std::fs::remove_file(no_mode.join("policy/profiles/claktory-member.118/mode")).expect("mode gone");
        assert_eq!(profile_in(&no_mode), Profile::Missing, "its mode unreadable");
        let tree_not_a_folder = crate::test_dir::create(&std::env::temp_dir());
        std::fs::create_dir_all(tree_not_a_folder.join("policy")).expect("policy");
        std::fs::write(tree_not_a_folder.join("policy/profiles"), "").expect("a file where the tree is");
        std::fs::write(tree_not_a_folder.join("profiles"), "claktory-member (enforce)\n").expect("list");
        assert_eq!(profile_in(&tree_not_a_folder), Profile::Missing, "a tree there but unreadable never falls back to the list");
        // No tree (older kernels): the list, which root reads.
        let list = |text: &str| {
            let dir = crate::test_dir::create(&std::env::temp_dir());
            std::fs::write(dir.join("profiles"), text).expect("list");
            dir
        };
        assert_eq!(profile_in(&list("docker-default (enforce)\nclaktory-member (enforce)\n")), Profile::Enforced);
        assert_eq!(profile_in(&list("claktory-member (complain)\n")), Profile::NotEnforced("complain".into()));
        assert_eq!(profile_in(&list("claktory-member.x (enforce)\n")), Profile::Missing);
    }

    #[test]
    fn a_create_with_anything_beyond_its_four_fields_is_refused() {
        let image = serde_json::json!({"version": "v0.1.40", "id": format!("sha256:{}", "a".repeat(64))});
        let good = serde_json::json!({"op": "create", "body": {"name": "Ana", "image": image, "size": "light", "bootstrap": "{}"}});
        assert!(serde_json::from_value::<Op>(good).is_ok());
        for (key, value) in [("privileged", serde_json::json!(true)), ("volume", serde_json::json!("/:/h")), ("port", serde_json::json!(80))] {
            let mut more = serde_json::json!({"name": "Ana", "image": image, "size": "light", "bootstrap": "{}"});
            more[key] = value;
            assert!(serde_json::from_value::<Op>(serde_json::json!({"op": "create", "body": more})).is_err(), "{key}");
        }
        let mut odd = image.clone();
        odd["registry"] = "evil.example".into();
        let with = serde_json::json!({"op": "create", "body": {"name": "Ana", "image": odd, "size": "light", "bootstrap": "{}"}});
        assert!(serde_json::from_value::<Op>(with).is_err(), "nor beyond an image's two");
    }

    #[test]
    fn a_new_member_is_named_from_its_name_and_never_takes_anothers_id() {
        let id = new_id("Ana's Claktory!", &[]);
        assert!(id.starts_with("ana-s-claktory-"), "{id}");
        assert!(host::run(Found { runtime: host::Runtime::Podman, disk: host::Disk::Measured }, &Member {
            id: &id,
            image: &format!("sha256:{}", "a".repeat(64)),
            size: Size::Light,
            address: "10.0.0.4:7501".parse().expect("address"),
        })
        .is_ok());
        assert!(new_id("日本", &[]).starts_with("c-"));
        assert!(new_id(&"x".repeat(80), &[]).len() <= 40);
        for name in ["", " ", "a\nb", &"n".repeat(65)] {
            assert!(named(name).is_err(), "{name:?}");
        }
    }
}
