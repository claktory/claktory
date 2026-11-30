use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use factory_agent::{Redactor, Tool, ToolResult};
use factory_protocol::v1::{self, entry::Kind};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    config::Config,
    extensions,
    factory::{Factory, Inner},
    held::Answered,
};

const MAX_ROWS: usize = 50;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    #[serde(default)]
    history: bool,
}

macro_rules! waiting_sources {
    ($($name:ident => $label:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Serialize)]
        #[serde(rename_all = "camelCase")]
        enum Source { $($name),+ }

        impl Source {
            #[cfg(test)]
            const ALL: &[Self] = &[$(Self::$name),+];

            fn label(self) -> &'static str {
                match self { $(Self::$name => $label),+ }
            }
        }
    };
}

waiting_sources! {
    Entry => "agent request",
    Chat => "private chat request",
    PipeApproval => "pipe approval",
    PipeLoop => "pipe pause",
    PipeIdentity => "pipe identity approval",
    PipeHeld => "pipe message approval",
    PipeUnanswered => "unanswered pipe message",
    SignIn => "provider sign-in again",
    Vault => "vault unlock",
    Move => "move confirmation",
    RecoveryKey => "recovery key confirmation",
    Browser => "browser approval",
    DmSend => "direct message review",
    ProviderWait => "provider usage or credit wait",
    Device => "device approval",
    KeepAwake => "keep awake choice",
    BackendService => "background service restore",
    LidStuck => "laptop lid sleep issue",
    MacBrowserOffer => "Mac browser setup offer",
    ProtectedPlace => "protected folder",
    Join => "computer join approval",
    AccountPage => "account page approval",
    OrgRequest => "organization request",
    Alert => "unread alert",
}

#[derive(Serialize)]
struct Card {
    source: Source,
    kind: &'static str,
    owner: String,
    since_ms: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    title: String,
    #[serde(skip_serializing_if = "is_false")]
    attachments_withheld: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl Card {
    fn waiting(source: Source, owner: String, since_ms: i64) -> Self {
        Self { source, kind: source.label(), owner, since_ms, title: String::new(), attachments_withheld: false }
    }

    fn claktory(source: Source, since_ms: i64) -> Self {
        Self::waiting(source, "Claktory".to_owned(), since_ms)
    }
}

fn current_rivet(config: &Config, caller: &str) -> bool {
    crate::proposals::rivet(config).is_some_and(|agent| agent.id == caller && !config.archived(agent))
}

pub(crate) fn available(factory: &Factory, config: &Config, caller: &str) -> bool {
    current_rivet(config, caller) && !factory.pipes.contained(caller)
}

fn label(hide: &Redactor, text: &str) -> String {
    crate::pipes::clean(&hide.redact(text), 120).replace('<', "&lt;")
}

fn card(hide: &Redactor, entry: &v1::Entry, owner: String, private: bool) -> Card {
    let source = if private { Source::Chat } else { Source::Entry };
    let mut row = Card::waiting(source, owner, entry.timestamp_ms);
    if let Some(kind) = entry.kind.as_ref() {
        row.kind = match kind {
            Kind::AskPerson(ask) if ask.command.is_some() => "command approval",
            Kind::AskPerson(ask) if ask.handoff.is_some() => "browser handoff",
            Kind::AskPerson(ask) if ask.pipe_approval.is_some() => "pipe approval",
            Kind::AskPerson(ask) if ask.pipe_trust.is_some() => "pipe identity approval",
            Kind::AskPerson(ask) if !ask.review_path.is_empty() => "review",
            Kind::AskPerson(ask) if !ask.action_description.is_empty() => "action approval",
            Kind::AskPerson(ask) if !ask.steps.is_empty() => "procedure",
            Kind::AskPerson(_) => "question",
            Kind::SecretRequest(_) => "secret request",
            Kind::SecretApproval(_) => "secret use approval",
            Kind::ConnectProposal(_) => "service connection approval",
            Kind::Proposal(_) => "proposal",
            Kind::DevicePairing(_) => "device pairing",
            Kind::PipeStart(_) => "pipe start",
            Kind::AppGrant(_) | Kind::AppAccess(_) => "app access approval",
            Kind::ComputerRequest(_) => "computer request",
            Kind::OrgCreateRequest(_) => "organization creation approval",
            _ => source.label(),
        };
    }
    if let Some(Kind::AskPerson(ask)) = &entry.kind {
        if !private && row.kind == "question" && ask.taint.is_empty() {
            row.title = label(hide, &ask.title);
        }
        row.attachments_withheld = !ask.review_path.is_empty()
            || !ask.answer_attachments.is_empty()
            || ask.steps.iter().any(|step| !step.comment_attachments.is_empty());
    }
    row
}

fn run(factory: &Arc<Factory>, caller: &str, args: Args) -> Result<ToolResult, String> {
    let inner = factory.lock();
    if !available(factory, &inner.config, caller) {
        return Err("Only Rivet can read this Needs you summary.".into());
    }
    if args.history {
        return Err("Needs you History is private. Ask the person for access if you need it.".into());
    }
    let mut cards = Vec::new();
    let hide = factory.hiding_to(caller);
    let now = crate::transcript::now_ms();
    let answered = Answered::now(factory);
    let chats: HashSet<_> = factory.chats.ids().into_iter().collect();
    for (id, runtime) in &inner.agents {
        let private = chats.contains(id);
        let owner = if private {
            "Private chat".to_owned()
        } else {
            let Some(agent) = active_agent(&inner.config, id) else { continue };
            label(&hide, &agent.name)
        };
        let Some(transcript) = &runtime.transcript else { continue };
        for seq in answered.waiting(id, transcript.waiting_seqs()) {
            let row = match transcript.entry(seq) {
                Some(entry) => card(&hide, entry, owner.clone(), private),
                None => Card::waiting(if private { Source::Chat } else { Source::Entry }, owner.clone(), 0),
            };
            cards.push(row);
        }
    }
    claktory_rows(factory, &inner, &answered, &mut cards);
    if let Some(moving) = factory
        .moving
        .view()
        .filter(|moving| moving.phase() == v1::MovePhase::Confirm && !moving.started_by_agent_id.is_empty() && !moving.confirmed_here)
    {
        let owner = active_agent(&inner.config, &moving.started_by_agent_id)
            .map_or_else(|| "Claktory".to_owned(), |agent| label(&hide, &agent.name));
        cards.push(Card::waiting(Source::Move, owner, 0));
    }
    for session in factory.browser.view().into_iter().filter(|session| session.state == "pending") {
        if let Some(agent) = active_agent(&inner.config, &session.agent_id) {
            cards.push(Card::waiting(Source::Browser, label(&hide, &agent.name), 0));
        }
    }
    for (agent, at) in crate::user_apps::dms::sends::waiting_metadata(factory) {
        if active_agent(&inner.config, &agent).is_some() {
            cards.push(Card::claktory(Source::DmSend, at));
        }
    }
    let (alerts, unread) = factory.notify.alerts.view(factory);
    let unscanned = unread as usize > alerts.len();
    for alert in alerts {
        let mut row = Card::waiting(Source::Alert, label(&hide, &alert.from_name), alert.sent_ms);
        if !alert.withheld {
            row.title = label(&hide, &alert.title);
        }
        cards.push(row);
    }
    cards.sort_unstable_by_key(|row| std::cmp::Reverse(row.since_ms));
    let more = unscanned || cards.len() > MAX_ROWS;
    cards.truncate(MAX_ROWS);
    let mut text = "Waiting in Needs you:".to_owned();
    if cards.is_empty() {
        text.push_str(" none.");
    }
    for row in &cards {
        use std::fmt::Write as _;
        let age = now.saturating_sub(row.since_ms).max(0) / 60_000;
        let _ = write!(text, "\n- {} · {}", row.kind, row.owner);
        if !row.title.is_empty() {
            let _ = write!(text, " · {}", row.title);
        }
        if row.since_ms > 0 {
            let _ = write!(text, " · {age} min ago");
        }
        if row.attachments_withheld {
            text.push_str(" · attachments withheld");
        }
    }
    if more {
        text.push_str("\nMore are not shown.");
    }
    Ok(ToolResult::text(text, json!({"cards": cards, "more": more})))
}

fn active_agent<'a>(config: &'a Config, id: &str) -> Option<&'a crate::config::AgentConfig> {
    config.agent(id).filter(|agent| !config.archived(agent))
}

fn claktory_rows(factory: &Factory, inner: &Inner, answered: &Answered, cards: &mut Vec<Card>) {
    let config = &inner.config;
    for device in factory.remote_view(inner).pending_devices {
        cards.push(Card::claktory(Source::Device, device.requested_ms));
    }
    if let Some(account) = factory.account.view(&config.account) {
        for _ in account.authorizations_waiting.iter().filter(|id| !id.is_empty()) {
            cards.push(Card::claktory(Source::Join, 0));
        }
        for _ in account.page_approvals_waiting.iter().filter(|asked| !asked.id.is_empty()) {
            cards.push(Card::claktory(Source::AccountPage, 0));
        }
    }
    for request in crate::org::requests::view(factory) {
        use v1::OrgRequestKind as K;
        let mut row = Card::claktory(Source::OrgRequest, request.since_ms);
        row.kind = match request.kind() {
            K::Device => "organization device approval",
            K::OtherAccount => "organization other account approval",
            K::DoorNotice => "organization door notice",
            K::Joined => "organization member joined",
            _ => Source::OrgRequest.label(),
        };
        cards.push(row);
    }
    for place in crate::protected::view(factory, config).into_iter().filter(|place| place.needs_you) {
        cards.push(Card::claktory(Source::ProtectedPlace, place.needs_you_since_ms));
    }
    for (kind, at) in crate::pipes::needs_you_metadata(factory, config, answered) {
        use crate::pipes::WaitingKind;
        let source = match kind {
            WaitingKind::Approval => Source::PipeApproval,
            WaitingKind::Loop => Source::PipeLoop,
            WaitingKind::Identity => Source::PipeIdentity,
            WaitingKind::Held => Source::PipeHeld,
            WaitingKind::Unanswered => Source::PipeUnanswered,
        };
        cards.push(Card::claktory(source, at));
    }
    for account in inner.providers.iter().flat_map(|provider| &provider.accounts).filter(|account| account.sign_in_again) {
        cards.push(Card::claktory(Source::SignIn, account.sign_in_again_ms));
    }
    for _ in providers_waiting(factory, inner) {
        cards.push(Card::claktory(Source::ProviderWait, 0));
    }
    let keep = factory.keep_awake.view(&config.claktory_name());
    for (raised, source) in [
        (factory.vault.exists() && factory.agents_waiting_for_vault(inner), Source::Vault),
        (factory.vault.recovery_key_unconfirmed(), Source::RecoveryKey),
        (keep.ask, Source::KeepAwake),
        (keep.lid_closed() == v1::LidClosedState::LidClosedStuck, Source::LidStuck),
        (factory.service.view().state() == v1::BackendServiceState::ByHand, Source::BackendService),
        (factory.agent_browser.mac_browser(factory).is_some_and(|browser| browser.offer), Source::MacBrowserOffer),
    ] {
        if raised {
            cards.push(Card::claktory(source, 0));
        }
    }
}

fn providers_waiting<'a>(factory: &Factory, inner: &'a Inner) -> BTreeSet<&'a str> {
    let mut providers = BTreeSet::new();
    for agent in &inner.config.agents {
        if let Some(wait) = crate::provider_waits::current(inner, &agent.id, &agent.model) {
            providers.insert(wait.provider.as_str());
        }
    }
    for id in factory.chats.ids() {
        if let Some((model, _)) = factory.chats.model_and_effort(&id)
            && let Some(wait) = crate::provider_waits::current(inner, &id, &model)
        {
            providers.insert(wait.provider.as_str());
        }
    }
    providers
}

pub(crate) fn tool(factory: &Arc<Factory>, agent: &str) -> Tool {
    extensions::tool(
        "agents_needs_you",
        "Needs you summary",
        "Read a summary of what waits for the person in Needs you. This never answers requests or marks alerts read. Needs you History is private.",
        json!({"type": "object", "properties": {"history": {"type": "boolean"}}, "additionalProperties": false}),
        extensions::typed_handler(factory, agent, run),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_waiting_summary_tracks_every_kind_in_the_app() {
        let dart = include_str!("../../../../app/lib/inbox.dart");
        let kinds = dart.split_once("enum NeedsYouKind {").expect("Waiting kinds").1.split_once("\n}").expect("end of enum").0;
        let app: BTreeSet<&str> = kinds
            .lines()
            .filter_map(|line| line.trim().strip_suffix(','))
            .filter(|name| name.chars().all(char::is_alphabetic))
            .map(|name| if name == "alertGroup" { "alert" } else { name })
            .collect();
        let summary: Vec<_> = Source::ALL.iter().map(|source| serde_json::to_value(source).unwrap()).collect();
        let summary: BTreeSet<&str> = summary.iter().map(|name| name.as_str().unwrap()).collect();
        assert_eq!(app, summary, "a Waiting kind must have a summary projection as well as an app row");
    }

    #[test]
    fn review_summary_withholds_the_file_and_the_private_reply() {
        let entry = v1::Entry {
            timestamp_ms: 10,
            kind: Some(Kind::AskPerson(v1::AskPerson {
                title: "Review the file at /private/example.png".into(),
                review_path: "/private/example.png".into(),
                body: "Private card body".into(),
                answer: "Private answer".into(),
                answer_attachments: vec![v1::Attachment::default()],
                ..Default::default()
            })),
            ..Default::default()
        };
        let summary = serde_json::to_value(card(&Redactor::default(), &entry, "Mei".into(), false)).unwrap();
        assert_eq!(summary, json!({"source": "entry", "kind": "review", "owner": "Mei", "since_ms": 10, "attachments_withheld": true}));
    }

    #[test]
    fn questions_from_private_chats_keep_no_title_or_body() {
        let entry = v1::Entry {
            timestamp_ms: 20,
            kind: Some(Kind::AskPerson(v1::AskPerson {
                title: "Private question".into(),
                body: "Private details".into(),
                ..Default::default()
            })),
            ..Default::default()
        };
        let hide = Redactor::default();
        assert_eq!(card(&hide, &entry, "Mei".into(), false).title, "Private question");
        let chat = serde_json::to_value(card(&hide, &entry, "Private chat".into(), true)).unwrap();
        assert_eq!(chat, json!({"source": "chat", "kind": "question", "owner": "Private chat", "since_ms": 20}));
    }
}
