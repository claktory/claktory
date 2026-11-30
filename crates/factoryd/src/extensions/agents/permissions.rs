use std::collections::BTreeMap;
use std::fmt::Write as _;

use factory_agent::{Redactor, ToolResult};
use factory_protocol::v1::{self, AppState, MapEdgeKind, MapNodeKind};
use serde::Serialize;
use serde_json::json;

use super::{AgentConfig, Factory, enabled, inspect_target, unreached};
use crate::pipes::{self, State as PipeState};

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Access {
    Configured,
    Available,
    Unavailable,
    ApprovalRequired,
    FillOnly,
}

impl Access {
    fn words(self) -> &'static str {
        match self {
            Self::Configured => "configured",
            Self::Available => "available",
            Self::Unavailable => "unavailable",
            Self::ApprovalRequired => "requires approval",
            Self::FillOnly => "browser fill only",
        }
    }
}

#[derive(Clone, Copy)]
struct Effective {
    state: Access,
    reason: &'static str,
    next_step: &'static str,
}

impl Effective {
    const CONFIGURED: Self = Self { state: Access::Configured, reason: "", next_step: "" };
    const AVAILABLE: Self = Self { state: Access::Available, reason: "", next_step: "" };
    const ARCHIVED: Self = Self::unavailable("The project is archived.", "Ask the person to unarchive it if work should resume.");
    const LIMITED: Self = Self::unavailable("This agent’s tools are limited.", "Only the person can lift that restriction.");
    const OFFLINE: Self = Self::unavailable("The agent’s computer isn’t connected.", "Wait for its computer to reconnect.");

    const fn unavailable(reason: &'static str, next_step: &'static str) -> Self {
        Self { state: Access::Unavailable, reason, next_step }
    }

    const fn approval(reason: &'static str, next_step: &'static str) -> Self {
        Self { state: Access::ApprovalRequired, reason, next_step }
    }
}

#[derive(Serialize)]
struct Permission {
    kind: &'static str,
    label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    scope: String,
    state: Access,
    #[serde(skip_serializing_if = "str::is_empty")]
    reason: &'static str,
    #[serde(skip_serializing_if = "str::is_empty")]
    next_step: &'static str,
}

struct View<'a> {
    hide: &'a Redactor,
    rows: Vec<Permission>,
}

impl View<'_> {
    fn label(&self, value: &str) -> String {
        pipes::clean(&self.hide.redact(value), 240).replace('<', "&lt;")
    }

    fn add(&mut self, kind: &'static str, label: &str, scope: &str, effect: Effective) {
        self.rows.push(Permission {
            kind,
            label: self.label(label),
            scope: self.label(scope),
            state: effect.state,
            reason: effect.reason,
            next_step: effect.next_step,
        });
    }

    fn result(self, agent: &AgentConfig) -> ToolResult {
        let mut text = format!("Permissions for {} ({}):", self.label(&agent.name), self.label(&agent.id));
        for row in &self.rows {
            let _ = write!(text, "\n- {}: {}", row.kind, row.label);
            if !row.scope.is_empty() {
                let _ = write!(text, " · {}", row.scope);
            }
            let _ = write!(text, " · {}", row.state.words());
            if !row.reason.is_empty() {
                let _ = write!(text, " {}", row.reason);
            }
            if !row.next_step.is_empty() {
                let _ = write!(text, " {}", row.next_step);
            }
        }
        ToolResult::text(text, json!({"agent": self.label(&agent.id), "permissions": self.rows}))
    }
}

pub(super) fn view(factory: &Factory, asker: &str, wanted: Option<&str>) -> Result<ToolResult, String> {
    let inner = factory.lock();
    let config = &inner.config;
    let me = super::super::caller(config, asker)?;
    let restricted = factory.pipes.contained(asker);
    let agent = match wanted {
        None => me,
        Some(wanted) => inspect_target(config, me, restricted, wanted)?,
    };
    let limited = factory.pipes.contained(&agent.id);
    let archived = config.archived(agent);
    let offline = unreached::down(factory, &agent.id).is_some();
    let blocked = if archived {
        Some(Effective::ARCHIVED)
    } else if limited {
        Some(Effective::LIMITED)
    } else if offline {
        Some(Effective::OFFLINE)
    } else {
        None
    };
    let hide = factory.redaction.current();
    let mut view = View { hide: &hide, rows: Vec::new() };
    let place = factory.computers.there(factory, &agent.id);
    view.add(
        "Runs on",
        place.as_ref().map_or("Claktory’s computer", |there| there.computer.as_str()),
        "",
        blocked.unwrap_or(Effective::AVAILABLE),
    );
    if !archived && !limited {
        let places = match &place {
            Some(there) => crate::computers::calls::places(factory, there, config, agent),
            None => crate::runner::places(&factory.home, config, agent, &[]),
        };
        let state = blocked.unwrap_or(Effective::AVAILABLE);
        let owner = place.as_ref().map_or(crate::computers::names::HOME, |there| there.computer.as_str());
        for path in std::iter::once(&places.folder).chain(&places.extra_dirs) {
            view.add("File write scope", &format!("{owner}:{}", path.display()), "", state);
        }
        for path in &places.read_only {
            view.add("File read scope", &format!("{owner}:{}", path.display()), "read only", state);
        }
    } else if limited && !archived {
        view.add(
            "File tools",
            "Limited to the agent’s restricted folders",
            "No shell; writes through links are refused",
            Effective::AVAILABLE,
        );
    }
    if restricted {
        pipe_rows(factory, agent, &mut view, blocked, archived);
        return Ok(view.result(agent));
    }

    let vault = factory.vault.state(|_, _| false);
    let apps = crate::apps::infos(factory, config, &vault);
    let map = crate::map::build(config, &factory.home, &vault, &apps);
    map_rows(factory, agent, &map, &mut view, blocked);
    secret_rows(agent, &vault, &mut view, blocked);
    app_rows(agent, &apps, &mut view, blocked);
    pipe_rows(factory, agent, &mut view, blocked, archived);
    if factory.pipes.contained(asker) {
        return Err("Your tools became limited while inspecting. Inspect yourself again for the restricted view.".to_owned());
    }
    if limited != factory.pipes.contained(&agent.id) {
        return Err("The agent’s tools changed while inspecting. Try again.".to_owned());
    }
    Ok(view.result(agent))
}

fn map_rows(factory: &Factory, agent: &AgentConfig, map: &v1::ClaktoryMap, view: &mut View<'_>, blocked: Option<Effective>) {
    let nodes: BTreeMap<_, _> = map.nodes.iter().map(|node| (node.id.as_str(), node)).collect();
    let id = format!("agent:{}", agent.id);
    let Some(node) = nodes.get(id.as_str()) else { return };
    for badge in &node.badges {
        view.add("Map badge", &badge.label, &badge.key, blocked.unwrap_or(Effective::CONFIGURED));
    }
    for edge in &map.edges {
        let from = edge.from_id == id;
        let to = edge.to_id == id;
        let other = match (from, to) {
            (true, _) => nodes.get(edge.to_id.as_str()),
            (_, true) => nodes.get(edge.from_id.as_str()),
            _ => None,
        };
        let Some(other) = other else { continue };
        let (kind, effect) = match edge.kind() {
            MapEdgeKind::Writes if from && other.kind() == MapNodeKind::Data => {
                ("Writes database", blocked.unwrap_or(Effective::AVAILABLE))
            }
            MapEdgeKind::Reads if from && other.kind() == MapNodeKind::Data => ("Reads database", blocked.unwrap_or(Effective::AVAILABLE)),
            MapEdgeKind::Writes if from => ("Map write folder", blocked.unwrap_or(Effective::CONFIGURED)),
            MapEdgeKind::Reads if from => ("Map read folder", blocked.unwrap_or(Effective::CONFIGURED)),
            MapEdgeKind::Messages if from || edge.both_ways => (
                "Messages",
                blocked
                    .or_else(|| {
                        unreached::down(factory, &other.ref_id)
                            .map(|_| Effective::unavailable("The recipient’s computer is offline.", "Wait for the recipient to reconnect."))
                    })
                    .unwrap_or(Effective::AVAILABLE),
            ),
            MapEdgeKind::Lead if from => ("Lead", Effective::CONFIGURED),
            MapEdgeKind::Lead if to => ("Reports", Effective::CONFIGURED),
            _ => continue,
        };
        view.add(kind, &other.label, "", effect);
    }
}

fn secret_rows(agent: &AgentConfig, vault: &v1::VaultState, view: &mut View<'_>, blocked: Option<Effective>) {
    for secret in &vault.secrets {
        let Some(grant) = secret.grants.iter().find(|grant| grant.agent_id == agent.id) else { continue };
        let effect = blocked.unwrap_or_else(|| {
            if !vault.unlocked {
                Effective::unavailable("The vault is locked.", "Ask the person to unlock the vault if this access is needed.")
            } else if grant.fill_only {
                if secret.sites.is_empty() {
                    return Effective::unavailable(
                        "The grant is fill only but has no approved site.",
                        "Ask the person to set its allowed site.",
                    );
                }
                if !enabled(agent, crate::extensions::browser::ID)
                    || !crate::browser_host::enabled()
                    || crate::config::browser_refused(agent).is_some()
                {
                    return Effective::unavailable(
                        "The grant is fill only and the browser tools are off.",
                        "Ask the person to turn on the browser tools if needed.",
                    );
                }
                Effective {
                    state: Access::FillOnly,
                    reason: "Only at an approved site, never in a command.",
                    next_step: "Use the browser’s sign-in tool.",
                }
            } else if secret.ask_each_time {
                Effective::approval(
                    "The person must allow the exact command once.",
                    "Name the secret in bash; wait for approval before trying the same command again.",
                )
            } else {
                Effective::AVAILABLE
            }
        });
        view.add("Secret", &secret.name, "", effect);
    }
    if vault.exists && !vault.unlocked && !vault.secrets.iter().any(|secret| secret.grants.iter().any(|grant| grant.agent_id == agent.id)) {
        view.add("Secrets", "Vault", "", Effective::unavailable("The vault is locked.", "Ask the person if access is needed."));
    }
}

fn app_rows(agent: &AgentConfig, apps: &[v1::AppInfo], view: &mut View<'_>, blocked: Option<Effective>) {
    for app in apps {
        let grant = app.grants.iter().find(|grant| grant.agent_id == agent.id);
        let scopes = grant.map_or(&[][..], |grant| grant.scopes.as_slice());
        let runtime = || match app.state() {
            AppState::Running => Effective::AVAILABLE,
            AppState::Starting | AppState::Restarting => Effective::unavailable("The app is starting.", "Try again once it’s running."),
            AppState::NeedsSetup => Effective::unavailable("The app needs setup.", "Ask the person to finish its setup."),
            _ => Effective::unavailable("The app isn’t running.", "Ask the person to look at the app’s status."),
        };
        for id in scopes {
            if let Some(scope) = app.scopes.iter().find(|scope| scope.id == *id) {
                view.add("App scope", &app.name, &scope.label, blocked.unwrap_or_else(runtime));
                for tool in &scope.tools {
                    view.add("App tool", &app.name, tool, blocked.unwrap_or_else(runtime));
                }
            } else {
                view.add(
                    "App scope",
                    &app.name,
                    id,
                    Effective::unavailable("The app no longer offers this scope.", "Ask the person to check its current scopes."),
                );
            }
        }
        for sub in &app.subscriptions {
            if !sub.agent_ids.contains(&agent.id) {
                continue;
            }
            let event = app.events.iter().find(|event| event.kind == sub.event_kind);
            let effect = blocked.unwrap_or_else(|| match event {
                Some(event) if scopes.contains(&event.scope) => runtime(),
                _ => {
                    Effective::unavailable("The event or its required scope is missing.", "Ask the person to check the app’s event access.")
                }
            });
            view.add("App event", &app.name, event.map_or(sub.event_kind.as_str(), |event| event.label.as_str()), effect);
        }
    }
}

fn pipe_rows(factory: &Factory, agent: &AgentConfig, view: &mut View<'_>, blocked: Option<Effective>, archived: bool) {
    let member = |record: &pipes::Record| record.granted() && record.members.contains(&agent.id);
    let records = factory.pipes.all();
    let reads = |record: &pipes::Record| member(record) && !record.sends_only(&agent.id);
    let mut waiting = None;
    let quarantined = factory.pipes.quarantined(&agent.id);
    let curator = factory.pipes.curator(&agent.id);
    for record in records.iter().filter(|record| member(record)) {
        let name = pipes::agents::label(record);
        let denied = if archived || curator {
            blocked
        } else {
            blocked
                .filter(|_| !quarantined)
                .or_else(|| if quarantined && !record.quarantined.contains(&agent.id) { Some(Effective::LIMITED) } else { None })
        };
        if reads(record) {
            view.add("Pipe read", &name, "Approved messages only", denied.unwrap_or(Effective::AVAILABLE));
        }
        let effect = denied.unwrap_or_else(|| {
            if record.state != PipeState::Open {
                Effective::unavailable("The pipe isn’t open.", "Wait for it to open before sending.")
            } else if pipes::identity::changed_account(factory, &record.id) {
                Effective::unavailable("The pipe needs a new identity approval.", "Wait for the person’s decision.")
            } else if record.review
                || *waiting.get_or_insert_with(|| pipes::waiting_on_ungiven(factory, &agent.id).is_some())
                || (!reads(record) && records.iter().any(|other| other.id != record.id && reads(other)))
            {
                Effective::approval(
                    "Outgoing messages wait for the person.",
                    "Use pipe_send only if the message is needed; the person decides whether it goes.",
                )
            } else {
                Effective::AVAILABLE
            }
        });
        view.add("Pipe send", &name, if reads(record) { "Read and send" } else { "Send only" }, effect);
    }
}
