//! What an agent's request to add a computer over ssh shows the person,
//! and what approving it trusts: where the person's own ssh resolves the
//! target (`ssh -G`), which keys and agent it would sign in with, and the
//! host's key (`ssh-keyscan`), checked against the person's known_hosts and
//! Claktory's own.
//!
//! - Claktory never writes the person's known_hosts. A new host's key the
//!   person approves is kept in Claktory's own (`FILE`, 0600), which every
//!   join over ssh reads beside theirs, with StrictHostKeyChecking=yes and
//!   UpdateHostKeys=no, so ssh adds nothing anywhere either.
//! - A key that differs from one either file has for the host makes no
//!   card at all.
//! - A host reached through a proxy can't be scanned from here: only one
//!   whose key either file already has can be asked for.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use sha2::{Digest, Sha256};

use crate::factory::Factory;
use crate::home::Home;

/// Claktory's own known_hosts, under the home's computers folder.
const FILE: &str = "known_hosts";
/// How long the host may take to show its key.
const SCAN: Duration = Duration::from_secs(10);
/// How long `ssh -G` and `ssh-keygen -F` may take.
const QUICK: Duration = Duration::from_secs(10);

/// Where the person's ssh resolves a target to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Resolved {
    pub host: String,
    pub user: String,
    pub port: u16,
    /// ProxyJump, or ProxyCommand; empty for none.
    pub proxy: String,
    /// The identity files ssh would offer that exist.
    pub identities: Vec<String>,
    /// It would also ask the person's ssh-agent.
    pub agent: bool,
    /// The name known_hosts knows it by: "host", or "[host]:port".
    known_as: String,
    /// The known_hosts files ssh reads for it, the person's and the
    /// system's.
    files: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Known,
    New,
}

/// The key the host showed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostKey {
    /// "ssh-ed25519", say.
    pub kind: String,
    /// Its blob, base64.
    pub blob: String,
    pub status: Status,
}

impl HostKey {
    /// "SHA256:…", as ssh shows it.
    pub(crate) fn fingerprint(&self) -> String {
        fingerprint(&self.blob)
    }
}

fn fingerprint(blob: &str) -> String {
    match STANDARD.decode(blob) {
        Ok(bytes) => format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(&bytes))),
        Err(_) => String::new(),
    }
}

/// Claktory's own known_hosts.
pub(crate) fn file(home: &Home) -> PathBuf {
    home.root().join("computers").join(FILE)
}

/// What ssh is given on every join, so it reads Claktory's known_hosts
/// beside the person's and writes neither.
pub(crate) fn join_options(home: &Home, user_files: &[PathBuf]) -> Vec<OsString> {
    let mut files: Vec<PathBuf> = user_files.to_vec();
    files.push(file(home));
    let quoted: Vec<String> = files.iter().map(|path| format!("\"{}\"", path.display())).collect();
    vec!["-o".into(), format!("UserKnownHostsFile={}", quoted.join(" ")).into(), "-o".into(), "UpdateHostKeys=no".into()]
}

/// The person's own known_hosts files, as ssh resolves them for `target`;
/// `~/.ssh/known_hosts` when it can't say.
pub(crate) async fn user_files(factory: &Factory, destination: &str, port: Option<u16>) -> Vec<PathBuf> {
    match config(factory, destination, port).await {
        Ok(lines) => {
            let files = words(&lines, "userknownhostsfile");
            if files.is_empty() { default_user_files() } else { files.into_iter().map(|file| expand(&file)).collect() }
        }
        Err(_) => default_user_files(),
    }
}

fn default_user_files() -> Vec<PathBuf> {
    vec![expand("~/.ssh/known_hosts")]
}

fn expand(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => Path::new(&home).join(rest),
        _ => PathBuf::from(path),
    }
}

/// `ssh -G`'s lines for the destination, lowercase keyword first.
async fn config(factory: &Factory, destination: &str, port: Option<u16>) -> Result<Vec<(String, String)>, String> {
    let mut args: Vec<OsString> = vec!["-G".into()];
    if let Some(port) = port {
        args.extend(["-p".into(), port.to_string().into()]);
    }
    args.extend(["--".into(), destination.into()]);
    let said = run(factory, "ssh", args, QUICK).await.map_err(|why| format!("Claktory couldn't ask ssh where {destination} is: {why}"))?;
    Ok(said
        .lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(keyword, value)| (keyword.to_ascii_lowercase(), value.trim().to_owned()))
        .collect())
}

fn value(lines: &[(String, String)], keyword: &str) -> Option<String> {
    lines.iter().find(|(word, _)| word == keyword).map(|(_, value)| value.clone())
}

/// Every value of a keyword that can repeat or list several, split.
fn words(lines: &[(String, String)], keyword: &str) -> Vec<String> {
    lines.iter().filter(|(word, _)| word == keyword).flat_map(|(_, value)| value.split_whitespace().map(str::to_owned)).collect()
}

/// Where the person's ssh would go for `destination` (and `port`), as
/// `crate::computers::ssh::parse` gives them.
pub(crate) async fn resolve(factory: &Factory, destination: &str, port: Option<u16>) -> Result<Resolved, String> {
    let lines = config(factory, destination, port).await?;
    let host = value(&lines, "hostname").unwrap_or_default();
    let shown_ok = |text: &str| !text.is_empty() && !text.starts_with('-') && !text.chars().any(|c| c.is_control() || c.is_whitespace());
    if !shown_ok(&host) {
        return Err(format!("ssh doesn't resolve {destination} to a host Claktory can use."));
    }
    let port = value(&lines, "port").and_then(|port| port.parse::<u16>().ok()).unwrap_or(22);
    let user = value(&lines, "user").unwrap_or_default();
    let proxy = match (value(&lines, "proxyjump"), value(&lines, "proxycommand")) {
        (Some(jump), _) if jump != "none" => format!("ProxyJump {jump}"),
        (_, Some(command)) if command != "none" => format!("ProxyCommand {command}"),
        _ => String::new(),
    };
    let mut identities: Vec<String> = Vec::new();
    for file in words(&lines, "identityfile") {
        if expand(&file).is_file() && !identities.contains(&file) {
            identities.push(file);
        }
    }
    let agent_off = value(&lines, "identityagent").is_some_and(|agent| agent == "none");
    let agent = !agent_off && std::env::var_os("SSH_AUTH_SOCK").is_some_and(|socket| !socket.is_empty());
    let alias = value(&lines, "hostkeyalias").filter(|alias| alias != "none").unwrap_or_else(|| host.clone());
    if !one_name(&alias) {
        return Err(format!("ssh doesn't name a single host for {destination}, so Claktory can't keep its key."));
    }
    let known_as = if port == 22 { alias } else { format!("[{alias}]:{port}") };
    let mut files: Vec<PathBuf> = words(&lines, "userknownhostsfile").iter().map(|file| expand(file)).collect();
    if files.is_empty() {
        files = default_user_files();
    }
    files.extend(words(&lines, "globalknownhostsfile").iter().map(|file| expand(file)));
    Ok(Resolved { host, user, port, proxy, identities, agent, known_as, files })
}

/// Whether `name` can head a known_hosts line as one host and nothing else:
/// never a list, a pattern, a negation, a hashed name, a marker or a comment.
fn one_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '@', '|', '#'])
        && !name.chars().any(|c| c.is_control() || c.is_whitespace() || matches!(c, ',' | '*' | '?' | '!' | '[' | ']'))
}

/// A key a known_hosts file holds for the host.
struct Entry {
    kind: String,
    blob: String,
    revoked: bool,
}

/// What the person's known_hosts files and Claktory's hold for the host.
async fn known(factory: &Factory, resolved: &Resolved) -> Vec<Entry> {
    let mut found = Vec::new();
    let mut files = resolved.files.clone();
    files.push(file(&factory.home));
    for path in files.iter().filter(|path| path.is_file()) {
        let args: Vec<OsString> = vec!["-F".into(), resolved.known_as.clone().into(), "-f".into(), path.into()];
        let Ok(said) = run(factory, "ssh-keygen", args, QUICK).await else { continue };
        for line in said.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
            let mut fields = line.split_whitespace();
            let first = fields.next().unwrap_or_default();
            let (marker, kind) = if first.starts_with('@') {
                (first, fields.nth(1))
            } else {
                ("", fields.next())
            };
            let (Some(kind), Some(blob)) = (kind, fields.next()) else { continue };
            if marker == "@cert-authority" || !KINDS.contains(&kind) || STANDARD.decode(blob).is_err() {
                continue;
            }
            found.push(Entry { kind: kind.to_owned(), blob: blob.to_owned(), revoked: marker == "@revoked" });
        }
    }
    found
}

/// The kinds of key ssh itself uses for a host: a host that shows any
/// other gets no card.
const KINDS: [&str; 9] = [
    "ssh-ed25519",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "rsa-sha2-256",
    "rsa-sha2-512",
    "ssh-rsa",
    "sk-ssh-ed25519@openssh.com",
    "sk-ecdsa-sha2-nistp256@openssh.com",
];

/// Why a host key won't do: the words for the agent.
pub(crate) const CHANGED: &str = "This computer's ssh key changed since you last connected to it, so Claktory won't join it";

/// The host's key, and whether it's known; why not, when it can't be used.
pub(crate) async fn host_key(factory: &Factory, resolved: &Resolved) -> Result<HostKey, String> {
    let entries = known(factory, resolved).await;
    let trusted: Vec<&Entry> = entries.iter().filter(|entry| !entry.revoked).collect();
    if !resolved.proxy.is_empty() {
        return match trusted.first() {
            Some(entry) => Ok(HostKey { kind: entry.kind.clone(), blob: entry.blob.clone(), status: Status::Known }),
            None => Err(format!(
                "{} is reached through a proxy, so Claktory can't check its key from here. Ask the person to connect to it once themselves (ssh in a terminal) and check the fingerprint it shows, then ask again.",
                resolved.host
            )),
        };
    }
    let scanned = scan(factory, resolved).await?;
    if scanned.iter().any(|(kind, blob)| entries.iter().any(|entry| entry.revoked && &entry.kind == kind && &entry.blob == blob)) {
        return Err(format!("{CHANGED}."));
    }
    if let Some((kind, blob)) = scanned.iter().find(|(kind, blob)| trusted.iter().any(|entry| &entry.kind == kind && &entry.blob == blob)) {
        return Ok(HostKey { kind: kind.clone(), blob: blob.clone(), status: Status::Known });
    }
    if !trusted.is_empty() {
        return Err(format!("{CHANGED}."));
    }
    let preferred = ["ssh-ed25519", "ecdsa-sha2-nistp256", "ecdsa-sha2-nistp384", "ecdsa-sha2-nistp521", "rsa-sha2-512", "ssh-rsa"];
    let chosen = preferred
        .iter()
        .find_map(|wanted| scanned.iter().find(|(kind, _)| kind == wanted))
        .or_else(|| scanned.first())
        .cloned()
        .ok_or_else(|| format!("{} didn't show its ssh key.", resolved.host))?;
    Ok(HostKey { kind: chosen.0, blob: chosen.1, status: Status::New })
}

/// The keys the host shows, each (kind, blob).
async fn scan(factory: &Factory, resolved: &Resolved) -> Result<Vec<(String, String)>, String> {
    let args: Vec<OsString> =
        vec!["-T".into(), SCAN.as_secs().to_string().into(), "-p".into(), resolved.port.to_string().into(), "--".into(), resolved.host.clone().into()];
    let said = run(factory, "ssh-keyscan", args, SCAN + Duration::from_secs(5))
        .await
        .map_err(|why| format!("Claktory couldn't read {}'s ssh key: {why}", resolved.host))?;
    let keys: Vec<(String, String)> = said
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let _host = fields.next()?;
            let kind = fields.next()?;
            let blob = fields.next()?;
            (KINDS.contains(&kind) && STANDARD.decode(blob).is_ok()).then(|| (kind.to_owned(), blob.to_owned()))
        })
        .collect();
    if keys.is_empty() {
        return Err(format!("{} didn't show an ssh key Claktory can check within {} seconds.", resolved.host, SCAN.as_secs()));
    }
    Ok(keys)
}

/// Trusts `key` for the host in Claktory's own known_hosts.
pub(crate) fn pin(home: &Home, resolved: &Resolved, key: &HostKey) -> std::io::Result<()> {
    use std::io::Write as _;
    let path = file(home);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(&path)?;
    writeln!(file, "{} {} {}", resolved.known_as, key.kind, key.blob)?;
    file.sync_all()
}

/// Runs `program` with the cards' clean environment; what it printed on
/// stdout, or why it couldn't.
async fn run(factory: &Factory, program: &str, args: Vec<OsString>, within: Duration) -> Result<String, String> {
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .env_clear()
        .envs(crate::command_cards::environment(&factory.home))
        .current_dir("/")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let child = command.spawn().map_err(|error| error.to_string())?;
    match tokio::time::timeout(within, child.wait_with_output()).await {
        Ok(Ok(output)) => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err(format!("it didn't answer within {} seconds", within.as_secs())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fingerprint_reads_as_ssh_keygen_shows_it() {
        let blob = "AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";
        assert_eq!(fingerprint(blob), "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU");
        assert_eq!(fingerprint("not base64!"), "");
    }
}
