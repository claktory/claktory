//! An approved request to create an organization, run (interface 10 §5):
//! each step on its card as it goes.
//!
//! 1. **Check**: each server joins this Claktory as a host, over ssh with
//!    the person's own keys, and each is asked whether it has Podman or
//!    Docker. A server without either gets the command to install one, for
//!    the person to run there; nothing is started anywhere until every
//!    server has one (CHECK_AGAIN goes on from here).
//! 2. **Start**: the organization's Claktory starts on the first server,
//!    from its bootstrap file: the starter file's door grant, name, Google
//!    client ids and whom it admits, its first admin, the default device
//!    rules, and the servers by the worker keys this Claktory pinned.
//! 3. **Connect**: the first server is asked for the door's state the
//!    organization's Claktory writes, until its first push is answered.
//!    Claimed by another key, or a claim that expired, stops the run, and
//!    nothing is tried again.
//! 4. **Hand over**: the organization's Claktory is found by its link
//!    (`enroll`), and each server is asked to make it its home; once a
//!    server has, this Claktory lets go of it. One that doesn't stays this
//!    Claktory's, and its row says why.
//!
//! The run is taken up again where it was after a restart: the servers it
//! joined and the Claktory it started are kept.

use std::sync::{Arc, Weak};
use std::time::Duration;

use factory_protocol::v1::{self, OrgCreateFailure as Failure, OrgCreateStepKind as StepKind, OrgCreateStepState as StepState};
use claktory_link::door;
use serde::Serialize;

use super::deploy::{self, Done, Door, Op};
use super::org_create::{self, Starter};
use crate::factory::{Factory, RequestError};

/// How long the servers have to join over ssh.
const JOIN_WITHIN: Duration = Duration::from_secs(15 * 60);
/// How long the organization's Claktory has to reach its door.
const DOOR_WITHIN: Duration = Duration::from_secs(30 * 60);
/// How often a server is looked at while the run waits on it.
const LOOK: Duration = Duration::from_secs(3);
/// What the organization's Claktory starts as.
const ORG_SIZE: &str = "standard";

/// Runs at most one at a time per request: a run taken up again, or
/// checked again, while one goes on waits for it.
static RUNNING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Why a run stopped: what failed, and words for the card where the kind
/// doesn't say it all.
type Stop = (Failure, String);

/// Starts the run of the approved request `id`, unless it's running.
pub(super) fn start(factory: &Arc<Factory>, id: &str) {
    {
        let mut running = crate::locking::lock(&RUNNING);
        if running.iter().any(|running| running == id) {
            return;
        }
        running.push(id.to_owned());
    }
    let factory = Arc::downgrade(factory);
    let id = id.to_owned();
    tokio::spawn(async move {
        let ended = run(&factory, &id).await;
        crate::locking::lock(&RUNNING).retain(|running| *running != id);
        let Some(factory) = factory.upgrade() else { return };
        match ended {
            Ok(()) => {
                org_create::forget_starter(&factory, &id);
                org_create::finish(&factory, &id, Failure::None, "");
            }
            Err((failure, error)) => {
                if matches!(failure, Failure::Claimed | Failure::ClaimExpired) {
                    org_create::forget_starter(&factory, &id);
                }
                tracing::warn!(request = %id, ?failure, "creating an organization stopped");
                org_create::finish(&factory, &id, failure, &error);
            }
        }
    });
}

/// CHECK_AGAIN: a run that stopped for servers without a runtime goes on
/// from the check, and one that stopped at the hand-over goes on with the
/// hand-over alone (`org_create::reopen`).
pub(super) fn check_again(factory: &Arc<Factory>, id: &str) -> Result<(), RequestError> {
    if !org_create::reopen(factory, id) {
        return Err(RequestError::Proposal(
            "Only a request that stopped for a server without Podman or Docker, or at the hand-over, is tried again.".to_owned(),
        ));
    }
    start(factory, id);
    Ok(())
}

fn strong(factory: &Weak<Factory>) -> Result<Arc<Factory>, Stop> {
    factory.upgrade().ok_or((Failure::Other, "Claktory stopped.".to_owned()))
}

/// Shows `kind` at `state` on the card.
fn step(factory: &Factory, id: &str, kind: StepKind, state: StepState) {
    org_create::update(factory, id, |card| {
        for step in &mut card.steps {
            if step.kind() == kind {
                step.state = state.into();
            }
        }
    });
}

/// The step under way failed: shown so, and the stop passed on.
fn failed(factory: &Factory, id: &str, kind: StepKind, stop: Stop) -> Stop {
    step(factory, id, kind, StepState::Failed);
    stop
}

fn step_done(card: &v1::OrgCreateRequest, kind: StepKind) -> bool {
    card.steps.iter().any(|step| step.kind() == kind && step.state() == StepState::Done)
}

async fn run(factory: &Weak<Factory>, id: &str) -> Result<(), Stop> {
    let (card, member) = {
        let factory = strong(factory)?;
        org_create::under_way(&factory, id).ok_or((Failure::Other, "The request isn't under way.".to_owned()))?
    };
    let starter = {
        let factory = strong(factory)?;
        org_create::starter_kept(&factory, id)
            .ok_or((Failure::Other, "The starter file couldn't be read from your secrets: unlock them, then ask again.".to_owned()))?
    };
    let hosts = if step_done(&card, StepKind::Check) {
        card.servers.iter().map(|server| server.computer_id.clone()).collect()
    } else {
        let factory = strong(factory)?;
        step(&factory, id, StepKind::Check, StepState::Doing);
        let hosts = check(&factory, id, &card).await.map_err(|stop| failed(&factory, id, StepKind::Check, stop))?;
        step(&factory, id, StepKind::Check, StepState::Done);
        hosts
    };
    let first = hosts.first().cloned().ok_or((Failure::Other, "The request names no server.".to_owned()))?;
    let member = if member.is_empty() {
        let factory = strong(factory)?;
        step(&factory, id, StepKind::Start, StepState::Doing);
        let member = start_org(&factory, id, &starter, &hosts).await.map_err(|stop| failed(&factory, id, StepKind::Start, stop))?;
        step(&factory, id, StepKind::Start, StepState::Done);
        member
    } else {
        member
    };
    if !step_done(&card, StepKind::Connect) {
        {
            let factory = strong(factory)?;
            step(&factory, id, StepKind::Connect, StepState::Doing);
        }
        let connected = connect(factory, &first, &member).await;
        let factory = strong(factory)?;
        connected.map_err(|stop| failed(&factory, id, StepKind::Connect, stop))?;
        step(&factory, id, StepKind::Connect, StepState::Done);
    }
    let factory = strong(factory)?;
    step(&factory, id, StepKind::HandOver, StepState::Doing);
    let all = hand_over(&factory, id, &starter.door.link, &starter.door.relays, &hosts, &member).await.map_err(|stop| failed(&factory, id, StepKind::HandOver, stop))?;
    step(&factory, id, StepKind::HandOver, if all { StepState::Done } else { StepState::Failed });
    let link = starter.door.link.clone();
    org_create::update(&factory, id, |card| card.join_link = link);
    Ok(())
}

/// Joins each server as a host and checks it has a runtime: the hosts'
/// computers, in the card's order.
async fn check(factory: &Arc<Factory>, id: &str, card: &v1::OrgCreateRequest) -> Result<Vec<String>, Stop> {
    let mut hosts = Vec::new();
    for (at, server) in card.servers.iter().enumerate() {
        if !server.computer_id.is_empty() && factory.computers.role(factory, &server.computer_id).is_some() {
            hosts.push(server.computer_id.clone());
            continue;
        }
        let request = v1::AddComputer {
            name: server.target.clone(),
            ssh: server.target.clone(),
            role: v1::ComputerRole::Host.into(),
            ..Default::default()
        };
        let join = super::add(factory, &request).await.map_err(|error| (Failure::Ssh, format!("{}: {error}", server.target)))?;
        org_create::update(factory, id, |card| {
            if let Some(row) = card.servers.get_mut(at) {
                row.computer_id = join.computer_id.clone();
            }
        });
        super::ssh::join(factory, &join.computer_id).map_err(|error| (Failure::Ssh, format!("{}: {error}", server.target)))?;
        hosts.push(join.computer_id);
    }
    let until = tokio::time::Instant::now() + JOIN_WITHIN;
    for (host, server) in hosts.iter().zip(&card.servers) {
        loop {
            let joined = factory.computers.key_of(factory, host).is_some_and(|key| !key.is_empty());
            if joined && factory.computers.link(factory, host).is_ok() {
                break;
            }
            let (joining, error) = super::ssh::shown(factory, host);
            if !joined && !joining && !error.is_empty() {
                return Err((Failure::Ssh, format!("{}: {error}", server.target)));
            }
            if tokio::time::Instant::now() > until {
                return Err((Failure::Ssh, format!("{} didn't join within {} minutes.", server.target, JOIN_WITHIN.as_secs() / 60)));
            }
            tokio::time::sleep(LOOK).await;
        }
    }
    let mut missing = Vec::new();
    for (at, (host, server)) in hosts.iter().zip(&card.servers).enumerate() {
        match deploy::listed(factory, host).await {
            Ok(_) => {}
            Err(why) if why == deploy::NO_RUNTIME => missing.push((at, install_command(factory, host, &server.target))),
            Err(why) => return Err((Failure::Other, format!("{}: {why}", server.target))),
        }
    }
    if !missing.is_empty() {
        org_create::update(factory, id, |card| {
            for (at, command) in &missing {
                if let Some(row) = card.servers.get_mut(*at) {
                    row.no_runtime = true;
                    row.install_command = command.clone();
                }
            }
        });
        return Err((Failure::NoRuntime, String::new()));
    }
    Ok(hosts)
}

/// The command the person runs, on this computer, to install Podman on the
/// server `target`: over ssh, with sudo there, by its system's packages.
fn install_command(factory: &Factory, host: &str, target: &str) -> String {
    let os = factory.computers.view(factory).into_iter().find(|computer| computer.id == host).map(|computer| computer.os).unwrap_or_default();
    let os = os.to_ascii_lowercase();
    let install = if ["fedora", "red hat", "rhel", "centos", "rocky", "alma", "amazon"].iter().any(|name| os.contains(name)) {
        "sudo dnf install -y podman"
    } else if ["arch", "manjaro"].iter().any(|name| os.contains(name)) {
        "sudo pacman -S --noconfirm podman"
    } else {
        "sudo apt-get update && sudo apt-get install -y podman"
    };
    let (destination, port) = super::ssh::parse(target).unwrap_or_else(|| (target.to_owned(), None));
    let port = port.map(|port| format!(" -p {port}")).unwrap_or_default();
    format!("ssh -t{port} {destination} '{install}'")
}

/// The processor a host said it has, in its system's words' last
/// brackets ("Ubuntu 24.04 (x86_64)").
pub(crate) fn arch_of(os: &str) -> Option<&str> {
    let (_, rest) = os.rsplit_once('(')?;
    let arch = rest.strip_suffix(')')?;
    matches!(arch, "x86_64" | "aarch64").then_some(arch)
}

/// The organization's Claktory's bootstrap file (interface 05).
#[derive(Serialize)]
struct OrgBootstrap<'a> {
    v: u32,
    role: &'static str,
    name: &'a str,
    door: &'a org_create::Door,
    admins: Vec<String>,
    admission: Admission<'a>,
    google: &'a crate::org::enroll::Google,
    devices: Devices,
    hosts: Vec<String>,
}

#[derive(Serialize)]
struct Admission<'a> {
    emails: &'a [String],
    domains: &'a [String],
}

#[derive(Serialize)]
struct Devices {
    per_person: u32,
    approval: &'static str,
}

/// Starts the organization's Claktory on the first host: its id there.
async fn start_org(factory: &Arc<Factory>, id: &str, starter: &Starter, hosts: &[String]) -> Result<String, Stop> {
    let other = |why: String| (Failure::Other, why);
    let first = &hosts[0];
    let first_admin = org_create::first_admin_of(factory, id).ok_or_else(|| other("The request has no first admin.".to_owned()))?;
    let mut admins: Vec<String> = starter.admins.iter().map(|admin| admin.to_ascii_lowercase()).collect();
    if !admins.contains(&first_admin) {
        admins.insert(0, first_admin);
    }
    let mut keys = Vec::new();
    for host in hosts {
        let key = factory.computers.key_of(factory, host).filter(|key| !key.is_empty()).ok_or_else(|| other("A server hasn't joined.".to_owned()))?;
        keys.push(key);
    }
    let bootstrap = OrgBootstrap {
        v: 1,
        role: "org",
        name: starter.name.trim(),
        door: &starter.door,
        admins,
        admission: Admission { emails: &starter.admission.emails, domains: &starter.admission.domains },
        google: &starter.google,
        devices: Devices { per_person: 3, approval: "after_first" },
        hosts: keys,
    };
    let bootstrap = zeroize::Zeroizing::new(serde_json::to_string(&bootstrap).map_err(|error| other(error.to_string()))?);
    let os = factory.computers.view(factory).into_iter().find(|computer| computer.id == *first).map(|computer| computer.os).unwrap_or_default();
    let arch = arch_of(&os).ok_or_else(|| other("The first server didn't say which processor it has.".to_owned()))?;
    let image = deploy::image_for(factory.home.root(), arch).await.map_err(other)?;
    let op = Op::Create { name: starter.name.trim().to_owned(), image, size: ORG_SIZE.to_owned(), bootstrap: bootstrap.to_string() };
    match deploy::ask(factory, first, &op).await.map_err(other)? {
        Done::Created { id: member, .. } => {
            org_create::set_member(factory, id, &member).map_err(|error| other(error.to_string()))?;
            Ok(member)
        }
        _ => Err(other("The server answered something else.".to_owned())),
    }
}

/// Waits for the organization's Claktory's first push to its door.
async fn connect(factory: &Weak<Factory>, host: &str, member: &str) -> Result<(), Stop> {
    let until = tokio::time::Instant::now() + DOOR_WITHIN;
    let op = Op::Status { id: member.to_owned() };
    loop {
        let said = {
            let factory = strong(factory)?;
            deploy::ask(&factory, host, &op).await
        };
        match said {
            Ok(Done::Status { door: Door::ClaimedOk, .. }) => return Ok(()),
            Ok(Done::Status { door: Door::ClaimedByOther, .. }) => return Err((Failure::Claimed, String::new())),
            Ok(Done::Status { door: Door::Expired, .. }) => return Err((Failure::ClaimExpired, String::new())),
            _ => {}
        }
        if tokio::time::Instant::now() > until {
            return Err((
                Failure::Other,
                format!("The organization's Claktory didn't reach its door within {} minutes.", DOOR_WITHIN.as_secs() / 60),
            ));
        }
        tokio::time::sleep(LOOK).await;
    }
}

/// The organization's Claktory, as its link names it: exactly one
/// endpoint, 64 lower-case hex.
async fn org_claktory(link: &str) -> Result<String, String> {
    let url = link.parse::<url::Url>().map_err(|_| "The organization's link isn't an address.".to_owned())?;
    if !claktory_lookup::allowed(&url) {
        return Err("The organization's link isn't an https address.".to_owned());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| error.to_string())?;
    let mut answer = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/vnd.claktory.door+json")
        .send()
        .await
        .map_err(|error| format!("The organization's link didn't answer: {error}"))?;
    if !answer.status().is_success() {
        return Err(format!("The organization's link answered {}.", answer.status()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(|error| error.to_string())? {
        body.extend_from_slice(&chunk);
        if body.len() > door::MOST_ANSWER {
            return Err("The organization's link answered too much.".to_owned());
        }
    }
    let answer = door::LinkAnswer::parse(&body).ok_or_else(|| "The organization's link didn't answer as a door.".to_owned())?;
    match answer.enroll {
        Some(endpoint) if endpoint.len() == 64 && endpoint.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) => Ok(endpoint),
        _ => Err("The organization's link doesn't name exactly one Claktory to join.".to_owned()),
    }
}

/// The endpoint the organization's Claktory wrote beside its key, as the
/// first host read it from its home.
async fn started_as(factory: &Factory, host: &str, member: &str) -> Result<String, String> {
    match deploy::ask(factory, host, &Op::Status { id: member.to_owned() }).await? {
        Done::Status { endpoint, .. } if !endpoint.is_empty() => Ok(endpoint),
        _ => Err("The organization's Claktory hasn't said which Claktory it is yet.".to_owned()),
    }
}

/// How long a host that didn't answer its move is waited for, to tell a
/// refusal from a move whose answer was lost.
const BACK_WITHIN: Duration = Duration::from_secs(60);

/// Asks each host to make the organization's Claktory its home, and lets
/// go of each that did: whether all did. Only the Claktory this run started:
/// the endpoint it wrote in its home, read by the first host, must be the
/// one the organization's link names, or no host moves.
async fn hand_over(factory: &Arc<Factory>, id: &str, link: &str, relays: &[String], hosts: &[String], member: &str) -> Result<bool, Stop> {
    let started = started_as(factory, &hosts[0], member).await.map_err(|why| (Failure::Other, why))?;
    let named = org_claktory(link).await.map_err(|why| (Failure::Other, why))?;
    if named != started {
        return Err((
            Failure::Other,
            "Your organization's address points to a different Claktory than the one started on your server, so no server was handed over. Contact whoever provides your organization's address.".to_owned(),
        ));
    }
    let op = Op::Rehome { endpoint: started, relays: relays.to_vec() };
    let org = org_create::under_way(factory, id).map(|(card, _)| card.org_name).unwrap_or_default();
    let mut all = true;
    for (at, host) in hosts.iter().enumerate() {
        let already = org_create::under_way(factory, id).is_some_and(|(card, _)| card.servers.get(at).is_some_and(|server| server.rehomed));
        if already {
            continue;
        }
        let outcome = match deploy::ask(factory, host, &op).await {
            Ok(_) => super::let_go(factory, host).map_err(|error| format!("It moved, but this Claktory couldn't let go of it: {error}")),
            Err(why) => Err(unanswered(factory, host, why, &org).await),
        };
        if outcome.is_err() {
            all = false;
        }
        org_create::update(factory, id, |card| {
            if let Some(server) = card.servers.get_mut(at) {
                match &outcome {
                    Ok(()) => {
                        server.rehomed = true;
                        server.rehome_error.clear();
                    }
                    Err(why) => server.rehome_error = why.clone(),
                }
            }
        });
    }
    Ok(all)
}

/// Why a host's move didn't take, as far as this Claktory can tell: its
/// own words while its link is up, else that it may have moved and its
/// answer was lost. Shown after "<server> stays with <this Claktory>:".
async fn unanswered(factory: &Factory, host: &str, why: String, org: &str) -> String {
    let until = tokio::time::Instant::now() + BACK_WITHIN;
    while tokio::time::Instant::now() < until {
        if factory.computers.link(factory, host).is_ok() {
            return why;
        }
        tokio::time::sleep(LOOK).await;
    }
    let app = if org.is_empty() { "your organization's app".to_owned() } else { format!("{org}'s organization app") };
    format!("it didn't answer, so the hand-over may have happened anyway. Look for it in {app} before trying again.")
}

/// Tests: `hand_over` of `hosts` for no card, from the organization's
/// `link`, to the Claktory `member` on the first: whether all moved, or why
/// none did.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub async fn hand_over_for_test(factory: &Arc<Factory>, link: &str, hosts: &[String], member: &str) -> Result<bool, String> {
    hand_over(factory, "", link, &[], hosts, member).await.map_err(|(_, why)| why)
}

/// Tests: the stopped card `id` as a run leaves it that started `member`
/// on `computer` and then failed at the hand-over (`claimed`) or before its
/// door was claimed, at Connect.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn stopped_after_start_for_test(factory: &Arc<Factory>, id: &str, member: &str, computer: &str, claimed: bool) {
    org_create::set_member(factory, id, member).expect("kept");
    let failed_at = if claimed { StepKind::HandOver } else { StepKind::Connect };
    org_create::update(factory, id, |card| {
        card.failure = Failure::Other.into();
        for server in &mut card.servers {
            server.computer_id = computer.to_owned();
        }
        for step in &mut card.steps {
            let kind = step.kind();
            let state = match (kind as i32).cmp(&(failed_at as i32)) {
                std::cmp::Ordering::Less => StepState::Done,
                std::cmp::Ordering::Equal => StepState::Failed,
                std::cmp::Ordering::Greater => StepState::Waiting,
            };
            step.state = state.into();
        }
    })
    .expect("the card");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hosts_processor_is_read_from_the_end_of_what_it_says_it_runs() {
        assert_eq!(arch_of("Ubuntu 24.04 LTS (x86_64)"), Some("x86_64"));
        assert_eq!(arch_of("Debian GNU/Linux 12 (bookworm) (aarch64)"), Some("aarch64"));
        assert_eq!(arch_of("Linux (riscv64)"), None);
        assert_eq!(arch_of("Linux"), None);
    }
}
