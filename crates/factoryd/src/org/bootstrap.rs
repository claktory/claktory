//! A Claktory's first start in an organization, from its bootstrap file:
//! what whoever deploys it writes for it and names in `FACTORY_BOOTSTRAP`,
//! read only by a Claktory in no organization that hasn't started from one.
//!
//! - **The org Claktory's** (`"role":"org"`) names the organization, its
//!   first admins, whom it admits, its Google client ids, its device
//!   rules, the door grant from whoever provides its door, and the host
//!   computers it may take on. At its first start it makes the vault and
//!   the organization's key in it, pins itself as the organization's own
//!   Claktory, signs its first documents (admission, grants making each
//!   first admin one, the directory with the door's link, relays and
//!   lookup, and no people yet), and puts the door grant in place, so its
//!   first push claims the door. Once the door took the claim, the claim
//!   is erased from the file.
//! - **A member's** (`"role":"member"`) names the organization's key, its
//!   org Claktory and where it's reached, and carries a deploy token
//!   (`claktory_link::deploy`). The member pins the organization, makes
//!   its own key, and shows the token with its first pull; the org
//!   Claktory lists it in the directory and takes the token, once. Then
//!   the token is erased from the file and from the home.
//! - **The chat Claktory's** (`"role":"chat"`) is a member's whose deploy
//!   token says chat: it hosts the organization's rooms (`rooms.host` on),
//!   and the org Claktory lists it as the organization's chat Claktory, at
//!   most one, whose visitors are its admins (`super::chat`).
//!
//! A file that isn't one (not a regular file of this user's alone, over
//! 64 KiB, or not exactly one of these) stops the Claktory before it does
//! anything, and so does a first start that doesn't finish: it's tried
//! again from the file at the next start, never skipped. Later starts
//! ignore the file: the home holds what came of it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use claktory_link::deploy::{DeployToken, Deploys};
use claktory_link::document::Scope;
use claktory_link::{Key, Place, Principal};
use rusqlite::OptionalExtension;
use serde::Deserialize;

use crate::factory::Factory;
use crate::feed::{self, Membership, Role};
use crate::link::Refusal;

pub(crate) const SCHEMA: &str = "
-- The bootstrap file this Claktory first started from, one row at most:
-- where it is, so what's good once (the door's claim, a deploy token) is
-- erased from it once used; and when the first start from it finished
-- (Unix seconds), NULL while it hasn't.
CREATE TABLE org_bootstrap (
    one INTEGER PRIMARY KEY CHECK (one = 1),
    path TEXT NOT NULL,
    done INTEGER
);
-- On the org Claktory: the host computers its bootstrap named, by worker
-- key (hex), each taken on as a host once, and only until `until` (Unix
-- seconds); `joined` once it was.
CREATE TABLE org_hosts_named (
    key TEXT PRIMARY KEY,
    until INTEGER NOT NULL,
    joined INTEGER
);
-- On the org Claktory: the deploy tokens it made, by their random part:
-- the Claktory each deploys and its addresses (a JSON array), when it's
-- no good (Unix seconds), and the endpoint (hex) that took it.
CREATE TABLE org_deploy_tokens (
    token TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    addresses TEXT NOT NULL,
    exp INTEGER NOT NULL,
    taken_by TEXT
);
-- On a member: its deploy token as signed, until its first pull is
-- answered.
CREATE TABLE org_deploy_held (
    one INTEGER PRIMARY KEY CHECK (one = 1),
    token TEXT NOT NULL
);
-- On the org Claktory: when the door said its claim had expired unused
-- (Unix seconds).
ALTER TABLE org_door ADD COLUMN expired INTEGER;
";

pub(crate) const CHAT: &str = "
-- On the org Claktory: what each deploy token deploys (member or chat),
-- and who made it (a principal), who drives what's done for it once
-- it's taken.
ALTER TABLE org_deploy_tokens ADD COLUMN role TEXT NOT NULL DEFAULT 'member';
ALTER TABLE org_deploy_tokens ADD COLUMN made_by TEXT;
-- What the bootstrap file made this Claktory: org, member or chat.
ALTER TABLE org_bootstrap ADD COLUMN role TEXT;
";

/// Where the bootstrap file is named.
pub const ENV: &str = "FACTORY_BOOTSTRAP";
/// The most a bootstrap file holds.
const MOST: u64 = 64 * 1024;
/// How long after the org Claktory's first start the hosts its bootstrap
/// names may be taken on.
const HOSTS_WITHIN_SECS: i64 = 24 * 60 * 60;
/// The most characters of the organization's name, and of a Claktory's.
const MOST_NAME_CHARS: usize = 64;

/// What every refusal to read a bootstrap file says: nothing of what's in
/// it.
const NOT_ONE: &str = "The bootstrap file isn't one Claktory can start from.";

/// The bootstrap file named, if any: `at_start` reads it only for a
/// Claktory that hasn't started from one and is in no organization.
pub fn wanted() -> Option<PathBuf> {
    std::env::var_os(ENV).filter(|named| !named.is_empty()).map(PathBuf::from)
}

/// The org Claktory's bootstrap file.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OrgFile {
    v: u32,
    name: String,
    #[serde(default)]
    door: Option<DoorGrant>,
    admins: Vec<String>,
    #[serde(default)]
    admission: Admits,
    google: super::enroll::Google,
    devices: super::enroll::Devices,
    #[serde(default)]
    hosts: Vec<String>,
}

/// The door grant (interface 06 §A), exactly.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DoorGrant {
    v: u32,
    link: String,
    relays: Vec<String>,
    lookup: String,
    door: String,
    claim: String,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Admits {
    #[serde(default)]
    emails: Vec<String>,
    #[serde(default)]
    domains: Vec<String>,
}

/// A member Claktory's bootstrap file.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MemberFile {
    v: u32,
    org: String,
    org_claktory: String,
    #[serde(default)]
    addresses: Vec<String>,
    #[serde(default)]
    relays: Vec<String>,
    deploy_token: String,
}

enum File {
    Org(OrgFile),
    Member(MemberFile, Deploys),
}

/// The file at `path`, read as Claktory reads one: never through a link,
/// a regular file of this user's that no one else may read, at most
/// `MOST`.
fn read(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW);
    let file = options.open(path).map_err(|_| NOT_ONE.to_owned())?;
    let metadata = file.metadata().map_err(|_| NOT_ONE.to_owned())?;
    if !metadata.is_file() || metadata.len() > MOST {
        return Err(NOT_ONE.to_owned());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        // SAFETY: geteuid only reads this process's effective user id.
        let me = unsafe { libc::geteuid() };
        if metadata.uid() != me || metadata.mode() & 0o077 != 0 {
            return Err("The bootstrap file must be this user's alone (0600).".to_owned());
        }
    }
    let mut bytes = Vec::new();
    file.take(MOST + 1).read_to_end(&mut bytes).map_err(|_| NOT_ONE.to_owned())?;
    if bytes.len() as u64 > MOST {
        return Err(NOT_ONE.to_owned());
    }
    Ok(bytes)
}

/// `bytes` as a bootstrap file, every field as it must be.
fn parse(bytes: &[u8]) -> Result<File, String> {
    let not_one = || NOT_ONE.to_owned();
    let mut value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| not_one())?;
    let object = value.as_object_mut().ok_or_else(not_one)?;
    let role = object.remove("role").ok_or_else(not_one)?;
    let file = match role.as_str() {
        Some("org") => File::Org(serde_json::from_value(value).map_err(|_| not_one())?),
        Some("member") => File::Member(serde_json::from_value(value).map_err(|_| not_one())?, Deploys::Member),
        Some("chat") => File::Member(serde_json::from_value(value).map_err(|_| not_one())?, Deploys::Chat),
        _ => return Err(not_one()),
    };
    match &file {
        File::Org(org) => check_org(org)?,
        File::Member(member, role) => check_member(member, *role)?,
    }
    Ok(file)
}

fn named(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= MOST_NAME_CHARS && !name.chars().any(char::is_control)
}

fn url(text: &str) -> bool {
    text.parse::<url::Url>().is_ok_and(|url| claktory_lookup::allowed(&url))
}

fn endpoint(text: &str) -> Option<Key> {
    Key::from_hex(text).filter(|key| key.hex() == text)
}

fn check_org(file: &OrgFile) -> Result<(), String> {
    let wrong = |what: &str| Err(format!("{NOT_ONE} {what}"));
    if file.v != 1 {
        return wrong("It's from a newer Claktory.");
    }
    if !named(&file.name) {
        return wrong("The organization needs a name of at most 64 characters.");
    }
    let email = |email: &String| Principal::org_person(email, Key([0; 32])).is_ok();
    if file.admins.is_empty() || !file.admins.iter().all(email) {
        return wrong("It needs at least one admin, each an email.");
    }
    if !file.admission.emails.iter().all(email) || file.admission.domains.iter().any(|domain| domain.trim().is_empty()) {
        return wrong("Whom it admits must be emails and domains.");
    }
    if file.google.client_ids.is_empty() || file.google.client_ids.iter().any(|id| id.trim().is_empty()) {
        return wrong("It needs the organization's Google client ids.");
    }
    if file.devices.per_person == 0 {
        return wrong("Each person needs at least one device.");
    }
    if !file.hosts.iter().all(|host| endpoint(host).is_some()) {
        return wrong("Each host is named by its worker's key.");
    }
    if let Some(door) = &file.door
        && (door.v != 1
            || !url(&door.link)
            || !url(&door.lookup)
            || !url(&door.door)
            || door.relays.iter().any(|relay| !url(relay))
            || door.claim.trim().is_empty())
    {
        return wrong("Its door grant isn't one.");
    }
    Ok(())
}

fn check_member(file: &MemberFile, role: Deploys) -> Result<(), String> {
    let wrong = |what: &str| Err(format!("{NOT_ONE} {what}"));
    if file.v != 1 {
        return wrong("It's from a newer Claktory.");
    }
    let Some(org) = Key::from_b64(&file.org) else { return wrong("It doesn't name the organization's key.") };
    if endpoint(&file.org_claktory).is_none() {
        return wrong("It doesn't name the organization's Claktory.");
    }
    if file.relays.iter().any(|relay| !url(relay)) {
        return wrong("Its relays must be https addresses.");
    }
    // Only the organization's own token: checked for its time by the org
    // Claktory, which also knows whether it was taken.
    let Some(token) = DeployToken::open(&file.deploy_token, &org, i64::MIN) else {
        return wrong("Its deploy token isn't the organization's.");
    };
    if token.role != role {
        return wrong("Its deploy token deploys another kind of Claktory.");
    }
    Ok(())
}

fn now() -> i64 {
    crate::transcript::now_ms() / 1000
}

/// At start: a Claktory in no organization given a bootstrap file
/// (`given`), or whose first start from one didn't finish, starts from
/// that file. Err stops the Claktory: it never starts as anything else.
pub async fn at_start(factory: &Arc<Factory>, given: Option<PathBuf>) -> Result<(), String> {
    let started: Option<(String, Option<i64>)> = factory
        .store
        .db()
        .query_row("SELECT path, done FROM org_bootstrap", [], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()
        .map_err(|error| error.to_string())?;
    let path = match (started, given) {
        (Some((_, Some(_))), _) | (None, None) => return Ok(()),
        (Some((unfinished, None)), _) => PathBuf::from(unfinished),
        (None, Some(_)) if feed::membership(factory).is_some() => {
            tracing::warn!("a bootstrap file was given to a Claktory already in an organization: it's left alone");
            return Ok(());
        }
        (None, Some(given)) => given,
    };
    factory
        .store
        .db()
        .execute("INSERT INTO org_bootstrap (one, path) VALUES (1, ?1) ON CONFLICT (one) DO NOTHING", [path.to_string_lossy()])
        .map_err(|error| error.to_string())?;
    let file = parse(&read(&path)?)?;
    let role = match &file {
        File::Org(_) => "org",
        File::Member(_, role) => role_name(*role),
    };
    factory.store.db().execute("UPDATE org_bootstrap SET role = ?1", [role]).map_err(|error| error.to_string())?;
    turn_organizations_on(factory).await?;
    match file {
        File::Org(file) => found(factory, file)?,
        File::Member(file, role) => {
            if role == Deploys::Chat {
                host_rooms(factory).await?;
            }
            join(factory, file)?;
        }
    }
    factory.store.db().execute("UPDATE org_bootstrap SET done = ?1", [now()]).map_err(|error| error.to_string())?;
    tracing::info!("started in the organization from its bootstrap file");
    Ok(())
}

/// A file that passed the strict read is the deployer's choice that this
/// Claktory is an organization's: `org.enabled` goes on in config.json,
/// as a person's change in Settings would, before anything is pinned.
async fn turn_organizations_on(factory: &Arc<Factory>) -> Result<(), String> {
    if factory.lock().config.org.enabled {
        return Ok(());
    }
    factory
        .edit_config(|config| {
            config.org.enabled = true;
            Ok(())
        })
        .await
        .map_err(|error| format!("Organizations couldn't be turned on: {error}"))
}

/// The chat Claktory hosts the organization's rooms: `rooms.host` on in
/// config.json, as `org.enabled` is.
async fn host_rooms(factory: &Arc<Factory>) -> Result<(), String> {
    if factory.lock().config.rooms.host {
        return Ok(());
    }
    factory
        .edit_config(|config| {
            config.rooms.host = true;
            Ok(())
        })
        .await
        .map_err(|error| format!("Rooms couldn't be turned on: {error}"))
}

/// The org Claktory's first start.
fn found(factory: &Arc<Factory>, file: OrgFile) -> Result<(), String> {
    if !factory.vault.exists() {
        factory.vault.create(None, false).map_err(|error| error.to_string())?;
    }
    let key = factory.vault.organization_key().map_err(|_| "The organization's key waits until your secrets are unlocked.".to_owned())?;
    let org = claktory_link::signed::public(&key);
    let here = crate::link::here(factory).ok_or("This Claktory has no endpoint yet.")?;
    let relays = file.door.as_ref().map(|door| door.relays.clone()).unwrap_or_default();
    match feed::membership(factory) {
        Some(pinned) if pinned.org == org && pinned.role == Role::Org => {}
        Some(_) => return Err("This Claktory already belongs to an organization.".to_owned()),
        None => feed::pin(factory, &Membership { org, role: Role::Org, publisher: here, addresses: Vec::new(), relays: relays.clone() })?,
    }
    feed::start_following(factory);
    let at_home = Scope::Place(Place::Claktory(here));
    let domains = file.admission.domains.clone();
    let admission = super::enroll::Admission {
        emails: file.admission.emails,
        domains: file.admission.domains,
        google: file.google,
        devices: file.devices,
    };
    feed::publish(factory, "admission", at_home.clone(), serde_json::to_value(admission).map_err(|error| error.to_string())?)?;
    let place = format!("claktory:{}", here.hex());
    let mut grants = Vec::new();
    for admin in &file.admins {
        let who = Principal::org_person(admin, org).map_err(|_| NOT_ONE.to_owned())?.to_string();
        grants.push(serde_json::json!({"who": who, "bundle": "admin", "place": place}));
    }
    feed::publish(factory, "grants", at_home, serde_json::json!({ "grants": grants }))?;
    let door = file.door.as_ref();
    let directory = feed::Directory {
        name: file.name.clone(),
        domains,
        places: vec![feed::Listed { id: here.hex(), name: file.name, role: feed::ListedRole::Org, addresses: Vec::new(), archived: false }],
        relays,
        lookup: door.map(|door| door.lookup.clone()),
        link: door.map(|door| door.link.clone()),
    };
    feed::publish(factory, "directory", Scope::Everyone, serde_json::to_value(directory).map_err(|error| error.to_string())?)?;
    feed::publish(factory, "people", Scope::Everyone, serde_json::json!({ "people": [] }))?;
    {
        let until = now() + HOSTS_WITHIN_SECS;
        let db = factory.store.db();
        for host in &file.hosts {
            db.execute(
                "INSERT INTO org_hosts_named (key, until) VALUES (?1, ?2) ON CONFLICT (key) DO NOTHING",
                rusqlite::params![host, until],
            )
            .map_err(|error| error.to_string())?;
        }
    }
    if let Some(door) = file.door {
        let grant = super::door::Grant { v: door.v, door: door.door, claim: door.claim, rest: serde_json::Map::new() };
        super::door::set_grant(factory, &grant)?;
    }
    Ok(())
}

/// A member's first start.
fn join(factory: &Arc<Factory>, file: MemberFile) -> Result<(), String> {
    let org = Key::from_b64(&file.org).ok_or(NOT_ONE)?;
    let publisher = endpoint(&file.org_claktory).ok_or(NOT_ONE)?;
    match feed::membership(factory) {
        Some(pinned) if pinned.org == org && pinned.role == Role::Member => {}
        Some(_) => return Err("This Claktory already belongs to an organization.".to_owned()),
        None => {
            factory
                .store
                .db()
                .execute("INSERT OR REPLACE INTO org_deploy_held (one, token) VALUES (1, ?1)", [&file.deploy_token])
                .map_err(|error| error.to_string())?;
            feed::pin(factory, &Membership { org, role: Role::Member, publisher, addresses: file.addresses, relays: file.relays })?;
        }
    }
    feed::start_following(factory);
    Ok(())
}

/// `factoryd bootstrap check FILE`: whether `path` is a bootstrap file
/// this factoryd starts from, read exactly as a first start reads it,
/// with nothing started or written; its role when it is. The error says
/// nothing of what the file holds.
pub fn check(path: &Path) -> Result<&'static str, String> {
    Ok(match parse(&read(path)?)? {
        File::Org(_) => "org",
        File::Member(_, Deploys::Member) => "member",
        File::Member(_, Deploys::Chat) => "chat",
    })
}

/// What the records in `home` say of its organization, for `factoryd
/// status`: whether a first start from a bootstrap file finished, and
/// its role ("org", "member", or "chat" for the member its bootstrap file
/// made the chat Claktory) once pinned. Read only, beside the running backend; a home from before
/// organizations has neither.
pub fn seen(home: &crate::home::Home) -> Seen {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(db) = rusqlite::Connection::open_with_flags(home.db_path(), flags) else { return Seen::default() };
    let done = db.query_row("SELECT done FROM org_bootstrap", [], |row| row.get::<_, Option<i64>>(0)).ok().flatten().is_some();
    let role: Option<String> = db.query_row("SELECT role FROM org_membership", [], |row| row.get(0)).ok();
    let made: Option<String> = db.query_row("SELECT role FROM org_bootstrap", [], |row| row.get(0)).ok().flatten();
    let role = match role {
        Some(role) if role == "member" && made.as_deref() == Some("chat") => Some("chat".to_owned()),
        role => role,
    };
    Seen { bootstrapped: done, role }
}

#[derive(Debug, Default, PartialEq)]
pub struct Seen {
    pub bootstrapped: bool,
    pub role: Option<String>,
}

/// What's good once, used: erased from the bootstrap file.
#[derive(Clone, Copy)]
pub(crate) enum Used {
    /// The door took the claim.
    Claim,
    /// The org Claktory took the deploy token.
    DeployToken,
}

/// Erases what `used` names from the bootstrap file this Claktory started
/// from, if it did, and, for a deploy token, from the home.
pub(crate) fn used(factory: &Factory, used: Used) {
    let path: Option<String> =
        factory.store.db().query_row("SELECT path FROM org_bootstrap", [], |row| row.get(0)).optional().ok().flatten();
    if let Some(path) = path.map(PathBuf::from) {
        match erase(&path, used) {
            Ok(()) => tracing::info!("erased from the bootstrap file what it held once"),
            Err(error) => tracing::warn!(%error, path = %path.display(), "could not erase from the bootstrap file what it held once"),
        }
    }
    if matches!(used, Used::DeployToken)
        && let Err(error) = factory.store.db().execute("DELETE FROM org_deploy_held", [])
    {
        tracing::error!(%error, "could not forget the deploy token");
    }
}

/// `path` written again without what `used` names, in its place at once.
fn erase(path: &Path, used: Used) -> Result<(), String> {
    use std::io::Write as _;
    let mut value: serde_json::Value = serde_json::from_slice(&read(path)?).map_err(|_| NOT_ONE.to_owned())?;
    let removed = match used {
        Used::Claim => value.get_mut("door").and_then(serde_json::Value::as_object_mut).and_then(|door| door.remove("claim")),
        Used::DeployToken => value.as_object_mut().and_then(|file| file.remove("deploy_token")),
    };
    if removed.is_none() {
        return Ok(());
    }
    let text = serde_json::to_vec_pretty(&value).map_err(|error| error.to_string())?;
    let name = path.file_name().ok_or("no file name")?.to_string_lossy();
    let fresh = path.with_file_name(format!(".{name}.{}", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options.open(&fresh).and_then(|mut file| {
        file.write_all(&text)?;
        file.sync_all()
    });
    if let Err(error) = written.and_then(|()| std::fs::rename(&fresh, path)) {
        let _ = std::fs::remove_file(&fresh);
        return Err(error.to_string());
    }
    Ok(())
}

/// On a member, the deploy token its first pull shows, until it's taken.
pub(crate) fn held_deploy_token(factory: &Factory) -> Option<String> {
    factory.store.db().query_row("SELECT token FROM org_deploy_held", [], |row| row.get(0)).optional().ok().flatten()
}

pub(crate) fn role_name(role: Deploys) -> &'static str {
    match role {
        Deploys::Member => "member",
        Deploys::Chat => "chat",
    }
}

/// On the org Claktory, a deploy token for a Claktory named `name`, to be
/// `role`, reached at `addresses`, good for a day, made by `by`: signed,
/// for its bootstrap file. A chat Claktory only while the organization
/// has none, listed or on its way.
#[cfg_attr(not(feature = "test-hooks"), allow(dead_code, reason = "deploys mint with `mint`"))]
pub(crate) fn deploy_token(factory: &Factory, name: &str, role: Deploys, addresses: &[String], by: &Principal) -> Result<String, String> {
    mint(factory, name, role, addresses, by).map(|minted| minted.signed.to_string())
}

/// A deploy token just made: as signed, for the bootstrap file alone, and
/// which one it is (its random part), for the org Claktory's own records.
pub(crate) struct Minted {
    pub(crate) signed: zeroize::Zeroizing<String>,
    pub(crate) id: String,
}

/// `deploy_token`, with which token it is.
pub(crate) fn mint(factory: &Factory, name: &str, role: Deploys, addresses: &[String], by: &Principal) -> Result<Minted, String> {
    if !matches!(feed::membership(factory), Some(membership) if membership.role == Role::Org) {
        return Err("Only the organization's own Claktory deploys.".to_owned());
    }
    if !named(name) {
        return Err("A Claktory needs a name of at most 64 characters.".to_owned());
    }
    let key = factory.vault.organization_key().map_err(|_| "The organization's key waits until your secrets are unlocked.".to_owned())?;
    let _one_at_a_time = crate::locking::lock(&factory.org.deploying);
    if role == Deploys::Chat {
        let waiting: i64 = factory
            .store
            .db()
            .query_row("SELECT COUNT(*) FROM org_deploy_tokens WHERE role = 'chat' AND taken_by IS NULL AND exp >= ?1", [now()], |row| {
                row.get(0)
            })
            .map_err(|error| error.to_string())?;
        if waiting > 0 || feed::chat_claktory(factory).is_some() {
            return Err("The organization's groups already run on another Claktory.".to_owned());
        }
    }
    let token = DeployToken::new(&claktory_link::signed::public(&key), name, role, now(), crate::vault::crypto::random());
    factory
        .store
        .db()
        .execute(
            "INSERT INTO org_deploy_tokens (token, name, addresses, exp, role, made_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                token.token,
                token.name,
                serde_json::to_string(addresses).unwrap_or_default(),
                token.exp,
                role_name(role),
                by.to_string()
            ],
        )
        .map_err(|error| error.to_string())?;
    Ok(Minted { signed: zeroize::Zeroizing::new(token.sign(&key)), id: token.token })
}

/// On the org Claktory, the deploy token `id` not taken yet forgotten: the
/// Claktory it was for won't come.
pub(crate) fn forget(factory: &Factory, id: &str) {
    if let Err(error) = factory.store.db().execute("DELETE FROM org_deploy_tokens WHERE token = ?1 AND taken_by IS NULL", [id]) {
        tracing::error!(%error, "could not forget a deploy token");
    }
}

/// On the org Claktory, where the Claktory the deploy token `id` is for is
/// reached, as the directory will list it.
pub(crate) fn reached_at(factory: &Factory, id: &str, addresses: &[String]) {
    let addresses = serde_json::to_string(addresses).unwrap_or_default();
    if let Err(error) = factory.store.db().execute("UPDATE org_deploy_tokens SET addresses = ?2 WHERE token = ?1", [id, &addresses]) {
        tracing::error!(%error, "could not keep where a deployed Claktory is reached");
    }
}

/// A deploy token shown to the org Claktory, as it stands.
pub(crate) enum Shown {
    /// Shown for the first time: the Claktory it deploys, as the directory
    /// lists it once it's taken (`taken`).
    First { token: String, name: String, addresses: Vec<String>, role: Deploys, by: Option<Principal> },
    /// Shown again by the key that took it: nothing more is listed.
    Again,
}

/// On the org Claktory, what the deploy token `text`, shown by `claktory`,
/// is: shown for the first time, or again by the key that took it; refused
/// otherwise (not the organization's, past its day, or taken by another
/// key).
pub(crate) fn shown_deploy_token(factory: &Factory, org: &Key, text: &str, claktory: &Key) -> Result<Shown, Refusal> {
    let refused = |message: &str| Refusal::refused("bad_deploy_token", message);
    let token = DeployToken::open(text, org, now()).ok_or_else(|| refused("This deploy token isn't good: ask for a new one."))?;
    struct Made {
        name: String,
        addresses: String,
        taken_by: Option<String>,
        role: String,
        by: Option<String>,
    }
    let made = factory
        .store
        .db()
        .query_row("SELECT name, addresses, taken_by, role, made_by FROM org_deploy_tokens WHERE token = ?1", [&token.token], |row| {
            Ok(Made { name: row.get(0)?, addresses: row.get(1)?, taken_by: row.get(2)?, role: row.get(3)?, by: row.get(4)? })
        })
        .optional()
        .map_err(|_| Refusal::refused("later", ""))?;
    let Some(Made { name, addresses, taken_by, role, by }) = made else {
        return Err(refused("This deploy token isn't good: ask for a new one."));
    };
    if role != role_name(token.role) {
        return Err(refused("This deploy token isn't good: ask for a new one."));
    }
    match taken_by {
        None => Ok(Shown::First {
            token: token.token,
            name,
            addresses: serde_json::from_str(&addresses).unwrap_or_default(),
            role: token.role,
            by: by.and_then(|by| by.parse().ok()),
        }),
        Some(taken_by) if taken_by == claktory.hex() => Ok(Shown::Again),
        Some(_) => Err(refused("This deploy token was already used.")),
    }
}

/// On the org Claktory, the deploy token `token` (its random part) taken
/// by `claktory`, once it's listed: false if another key took it first.
pub(crate) fn taken(factory: &Factory, token: &str, claktory: &Key) -> bool {
    factory
        .store
        .db()
        .execute(
            "UPDATE org_deploy_tokens SET taken_by = ?2 WHERE token = ?1 AND taken_by IS NULL",
            rusqlite::params![token, claktory.hex()],
        )
        .is_ok_and(|taken| taken == 1)
}

/// On the org Claktory, whether `key` is a host its bootstrap named that
/// may be taken on now; it may be once.
#[cfg_attr(not(feature = "test-hooks"), allow(dead_code, reason = "taken on as a host once hosts join the organization's Claktory"))]
pub(crate) fn take_named_host(factory: &Factory, key: &Key) -> bool {
    factory
        .store
        .db()
        .execute(
            "UPDATE org_hosts_named SET joined = ?2 WHERE key = ?1 AND joined IS NULL AND until >= ?2",
            rusqlite::params![key.hex(), now()],
        )
        .is_ok_and(|taken| taken == 1)
}

/// Tests: `deploy_token`.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn deploy_token_for_tests(
    factory: &Factory,
    name: &str,
    role: Deploys,
    addresses: &[String],
    by: &Principal,
) -> Result<String, String> {
    deploy_token(factory, name, role, addresses, by)
}

/// Tests: `take_named_host`.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn take_named_host_for_tests(factory: &Factory, key: &Key) -> bool {
    take_named_host(factory, key)
}

/// Tests: whether a member still holds a deploy token.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn deploy_token_held_for_tests(factory: &Factory) -> bool {
    held_deploy_token(factory).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn org_file() -> serde_json::Value {
        serde_json::json!({"v": 1, "role": "org", "name": "Urcompany",
            "door": {"v": 1, "link": "https://urcompany.claktory.com/join", "relays": ["https://r1.example/"],
                "lookup": "https://r1.example/pkarr", "door": "https://r1.example/door/", "claim": "Y2xhaW0"},
            "admins": ["cto@urcompany.com"], "admission": {"emails": [], "domains": ["urcompany.com"]},
            "google": {"client_ids": ["client.apps.googleusercontent.com"]},
            "devices": {"per_person": 3, "approval": "after_first"}, "hosts": ["ab".repeat(32)]})
    }

    fn parses(value: &serde_json::Value) -> bool {
        parse(&serde_json::to_vec(value).unwrap()).is_ok()
    }

    #[test]
    fn only_a_whole_bootstrap_file_reads_and_its_refusal_shows_none_of_it() {
        assert!(parses(&org_file()));
        let mut without_door = org_file();
        without_door.as_object_mut().unwrap().remove("door");
        assert!(parses(&without_door), "an organization with its own relay has no door grant");

        let changed = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut file = org_file();
            change(&mut file);
            file
        };
        let wrong = [
            changed(&|file| file["v"] = 2.into()),
            changed(&|file| file["role"] = "boss".into()),
            changed(&|file| {
                file.as_object_mut().unwrap().remove("role");
            }),
            changed(&|file| file["extra"] = true.into()),
            changed(&|file| file["door"]["extra"] = true.into()),
            changed(&|file| file["admins"] = serde_json::json!([])),
            changed(&|file| file["admins"] = serde_json::json!(["not an email"])),
            changed(&|file| file["name"] = " ".into()),
            changed(&|file| file["name"] = "n".repeat(65).into()),
            changed(&|file| file["google"]["client_ids"] = serde_json::json!([])),
            changed(&|file| file["devices"]["per_person"] = 0.into()),
            changed(&|file| file["hosts"] = serde_json::json!(["AB".repeat(32)])),
            changed(&|file| file["door"]["door"] = "ftp://r1.example/door/".into()),
            changed(&|file| file["door"]["claim"] = "".into()),
            changed(&|file| {
                file.as_object_mut().unwrap().remove("google");
            }),
        ];
        for file in wrong {
            let refused = parse(&serde_json::to_vec(&file).unwrap()).err().unwrap_or_else(|| panic!("read: {file}"));
            assert!(refused.starts_with(NOT_ONE), "{refused}");
            assert!(!refused.contains("Y2xhaW0") && !refused.contains("urcompany"), "{refused}");
        }
        assert!(parse(b"{\"v\":1,\"role\":\"org\"").is_err(), "cut short");
        assert!(parse(b"[]").is_err());
    }

    #[test]
    fn a_member_file_reads_only_with_its_organizations_deploy_token() {
        let org = ed25519_dalek::SigningKey::from_bytes(&[1; 32]);
        let public = claktory_link::signed::public(&org);
        let token = DeployToken::new(&public, "Ana's Claktory", Deploys::Member, 0, [3; 16]).sign(&org);
        let file = |token: &str| {
            serde_json::json!({"v": 1, "role": "member", "org": public.b64(), "org_claktory": "cd".repeat(32),
                "addresses": ["10.0.0.4:7600"], "relays": ["https://r1.example/"], "deploy_token": token})
        };
        assert!(parses(&file(&token)), "past its day still reads: the org Claktory says it's too old");
        let another = ed25519_dalek::SigningKey::from_bytes(&[2; 32]);
        assert!(!parses(&file(&DeployToken::new(&public, "x", Deploys::Member, 0, [3; 16]).sign(&another))), "signed by another key");
        let mut wrong_claktory = file(&token);
        wrong_claktory["org_claktory"] = "CD".repeat(32).into();
        assert!(!parses(&wrong_claktory));
    }

    #[test]
    fn a_chat_file_reads_only_with_a_token_that_deploys_the_chat_claktory() {
        let org = ed25519_dalek::SigningKey::from_bytes(&[1; 32]);
        let public = claktory_link::signed::public(&org);
        let file = |role: &str, deploys: Deploys| {
            let token = DeployToken::new(&public, "Chat", deploys, 0, [3; 16]).sign(&org);
            serde_json::json!({"v": 1, "role": role, "org": public.b64(), "org_claktory": "cd".repeat(32), "deploy_token": token})
        };
        assert!(parses(&file("chat", Deploys::Chat)));
        assert!(!parses(&file("chat", Deploys::Member)), "a member's token doesn't make a chat Claktory");
        assert!(!parses(&file("member", Deploys::Chat)), "nor a chat token a member");
        assert!(!parses(&file("host", Deploys::Member)), "a role it doesn't know");
    }

    #[cfg(unix)]
    #[test]
    fn a_bootstrap_file_is_read_only_as_this_users_own_regular_file() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = crate::test_dir::create(&std::env::temp_dir());
        let path = dir.join("bootstrap.json");
        std::fs::write(&path, b"{}").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read(&path).unwrap(), b"{}");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert!(read(&path).is_err(), "others may read it");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let link = dir.join("link.json");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(read(&link).is_err(), "through a link");
        assert!(read(&dir).is_err(), "a folder");
        std::fs::write(&path, vec![b' '; MOST as usize + 1]).unwrap();
        assert!(read(&path).is_err(), "too long");
    }
}
