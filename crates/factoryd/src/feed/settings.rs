//! What the organization sets on its Claktories, beside grants: the
//! `settings` document for a place (pipes, providers, devices, what goes up
//! the feed) and its `update` document (the only version it may update
//! to). A field a `settings` document leaves out keeps today's behaviour;
//! a field this Claktory doesn't know is ignored, so a newer publisher's
//! addition doesn't cost an older Claktory the rest. Only a document for
//! this Claktory's own place counts here.

use std::sync::Arc;

use claktory_link::document::{Document, Scope};
use claktory_link::{Key, Place, Principal};
use factory_protocol::v1;
use serde::{Deserialize, Serialize};

use crate::factory::Factory;

/// The `settings` topic.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipes: Option<Pipes>,
    /// Who's outside the organization and may be piped with, under `pipes:
    /// outside`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outside: Option<Outside>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub providers: Option<Providers>,
    /// Where devices come from: only "organization".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devices: Option<Devices>,
    /// What this Claktory sends up the feed (`feed.up`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up: Option<Vec<Up>>,
}

/// Whom pipes may join.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pipes {
    None,
    /// The organization's own Claktories.
    Org,
    /// Those, and the outsiders `outside` lists.
    Outside,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outside {
    #[serde(default)]
    pub emails: Vec<String>,
    #[serde(default)]
    pub domains: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Providers {
    /// Which providers may be signed in to here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Vec<String>>,
    /// Whether a sign-in must be with an organization email.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_email_only: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Devices {
    Organization,
}

/// A kind of report a Claktory sends up the feed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Up {
    Usage,
}

/// The `update` topic: the only version a Claktory may update to, from
/// when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    pub version: String,
    /// Unix seconds; 0 for at once.
    #[serde(default)]
    pub not_before: i64,
}

/// Whether `body` reads as `topic`'s for `scope`: why not, for people.
pub(super) fn check(topic: &str, scope: &Scope, body: &serde_json::Value) -> Result<(), String> {
    if !matches!(scope, Scope::Place(Place::Claktory(_))) {
        return Err(format!("A Claktory's {topic} are for one Claktory."));
    }
    match topic {
        "settings" => {
            serde_json::from_value::<Settings>(body.clone()).map_err(|_| "That isn't a Claktory's settings.".to_owned())?;
        }
        "update" => {
            let update = serde_json::from_value::<Update>(body.clone()).map_err(|_| "That isn't an update order.".to_owned())?;
            if !crate::update::plain(&update.version) {
                return Err("An update order names a version, such as v0.1.40.".to_owned());
            }
        }
        _ => unreachable!("only settings and update are checked here"),
    }
    Ok(())
}

/// This Claktory's own document of `topic` among `documents`.
pub(super) fn own<'a>(documents: &'a [Document], topic: &str, here: Key) -> Option<&'a Document> {
    let mine = Scope::Place(Place::Claktory(here));
    documents.iter().find(|document| document.topic == topic && document.scope == mine)
}

/// What the organization's documents put in force on this Claktory,
/// worked out each time they're applied, so nothing checks signatures
/// where a rule is asked.
#[derive(Clone, Debug, PartialEq)]
pub struct InForce {
    pub role: super::Role,
    /// Workspace.org before it's cut for a connection.
    pub here: v1::OrgHere,
    pub settings: Settings,
    /// None: no update order for this Claktory.
    pub update: Option<Update>,
    /// The people's emails, lowercased (ASCII, as enrollment compares them).
    pub emails: Vec<String>,
    /// The organization's own email domains, lowercased (ASCII).
    pub domains: Vec<String>,
    /// The organization's Claktories, as its directory lists them.
    pub claktories: Vec<Key>,
    /// Who owns this Claktory, as its grants say: the person's principal.
    pub owner: Option<Principal>,
    /// The people's names by email (lowercased), those that have one.
    pub names: std::collections::BTreeMap<String, String>,
    /// The people who may add providers here (`providers`, as the owner
    /// does), as its grants say: whose own sign-ins stay while they do.
    pub providers: Vec<Principal>,
}

impl InForce {
    pub(super) fn read(documents: &[Document], here: Key, role: super::Role) -> InForce {
        let everyone = |topic: &str| {
            documents.iter().find(|document| document.topic == topic && document.scope == Scope::Everyone).map(|document| document.body.clone())
        };
        let directory = everyone("directory").and_then(|body| serde_json::from_value::<super::Directory>(body).ok()).unwrap_or_default();
        let people = everyone("people").and_then(|body| serde_json::from_value::<super::People>(body).ok()).unwrap_or_default();
        let settings = own(documents, "settings", here).map(|document| Settings::read(&document.body)).unwrap_or_default();
        let update = own(documents, "update", here).and_then(|document| serde_json::from_value::<Update>(document.body.clone()).ok());
        let here_shown = v1::OrgHere {
            org_name: directory.name.clone(),
            bundles: Vec::new(),
            may_deploy: false,
            managed: managed(&settings, update.is_some(), role),
            pipes: settings.pipes.map(|pipes| pipes.shown().to_owned()).unwrap_or_default(),
            owner_name: owner_name(documents, here, &people),
            out: String::new(),
            provider_kinds: settings.allowed_kinds().map(<[String]>::to_vec).unwrap_or_default(),
            role: match role {
                super::Role::Org => "org",
                super::Role::Member => "member",
            }
            .into(),
        };
        InForce {
            role,
            here: here_shown,
            settings,
            update,
            emails: people.people.iter().map(|person| person.email.to_ascii_lowercase()).collect(),
            domains: directory.domains.iter().map(|domain| domain.trim_start_matches('@').to_ascii_lowercase()).collect(),
            claktories: directory.places.iter().filter(|place| !place.archived).filter_map(|place| Key::from_hex(&place.id)).collect(),
            owner: owner(documents, here).and_then(|email| match documents.first() {
                Some(document) => Key::from_b64(&document.org).and_then(|org| Principal::org_person(&email, org).ok()),
                None => None,
            }),
            names: people
                .people
                .iter()
                .filter(|person| !person.name.trim().is_empty())
                .map(|person| (person.email.to_ascii_lowercase(), person.name.trim().to_owned()))
                .collect(),
            providers: providers(documents, here),
        }
    }

    /// The organization as a sentence names it, at its start and within
    /// it: by its name, or "your organization" until it has one.
    fn named(&self) -> (String, String) {
        match self.here.org_name.trim() {
            "" => ("Your organization".to_owned(), "your organization".to_owned()),
            name => (name.to_owned(), name.to_owned()),
        }
    }

    /// Whether `email` is the organization's: one of its people's, or in
    /// one of its domains exactly (a subdomain counts only when it's listed
    /// too). Either case, ASCII only.
    pub fn organization_email(&self, email: &str) -> bool {
        let email = email.trim().to_ascii_lowercase();
        let Some((_, domain)) = email.rsplit_once('@') else { return false };
        self.emails.contains(&email) || self.domains.iter().any(|ours| ours == domain)
    }
}

/// The email of the Claktory `here`'s owner, the one person its grants
/// among `documents` give `owner` there; None when there's none.
pub(super) fn owner(documents: &[Document], here: Key) -> Option<String> {
    owner_in(&own(documents, "grants", here)?.body, here)
}

/// The email of the person the `grants` body `grants` gives `owner` of the
/// Claktory `here`; None when it gives no one.
pub(super) fn owner_in(grants: &serde_json::Value, here: Key) -> Option<String> {
    let grants = serde_json::from_value::<super::Grants>(grants.clone()).ok()?;
    grants.grants.iter().filter_map(super::GrantRecord::grant).find_map(|grant| match grant {
        crate::grants::Grant {
            who: Principal::Person { subject, .. },
            what: crate::grants::What::Bundle(crate::grants::Bundle::Owner),
            place,
        } if place == Place::Claktory(here) => Some(subject),
        _ => None,
    })
}

/// The people the grants among `documents` let add providers on the
/// Claktory `here`, each once.
fn providers(documents: &[Document], here: Key) -> Vec<Principal> {
    let Some(document) = own(documents, "grants", here) else { return Vec::new() };
    let Ok(grants) = serde_json::from_value::<super::Grants>(document.body.clone()) else { return Vec::new() };
    let grants: Vec<_> = grants.grants.iter().filter_map(super::GrantRecord::grant).collect();
    let mut people: Vec<Principal> = grants
        .iter()
        .filter(|grant| matches!(grant.who, Principal::Person { issuer: claktory_link::Issuer::Org(_), .. }))
        .map(|grant| grant.who.clone())
        .collect();
    let set = crate::grants::GrantSet::new(grants);
    people.retain(|who| set.may(who, crate::grants::Permission::Providers, &Place::Claktory(here)) == crate::grants::Decision::Allowed);
    people.sort_by_key(ToString::to_string);
    people.dedup();
    people
}

/// The name of this Claktory's owner, the one person its grants give
/// `owner` here, as the people list has it; "" when there's none, or no
/// name is known. Who's connected is cut out later (`grants::workspace`).
fn owner_name(documents: &[Document], here: Key, people: &super::People) -> String {
    let Some(owner) = owner(documents, here) else { return String::new() };
    people
        .people
        .iter()
        .find(|person| person.email.eq_ignore_ascii_case(&owner))
        .map(|person| person.name.trim().to_owned())
        .unwrap_or_default()
}

impl Pipes {
    /// As OrgHere.pipes shows it: pipes with people outside the
    /// organization aren't built yet, so `outside` is enforced, and shown,
    /// as `org`.
    fn shown(self) -> &'static str {
        match self {
            Pipes::None => "none",
            Pipes::Org | Pipes::Outside => "org",
        }
    }
}

impl Settings {
    /// The providers the organization allows here, by id, as its
    /// `providers.kinds` names them; None when it doesn't say. The one list
    /// the add-provider picker offers (`OrgHere.provider_kinds`) and signing
    /// in and using a provider check (`allows`), so they never disagree.
    pub(crate) fn allowed_kinds(&self) -> Option<&[String]> {
        self.providers.as_ref()?.kinds.as_deref()
    }

    /// Whether the organization allows provider `id` here.
    pub(crate) fn allows(&self, id: &str) -> bool {
        self.allowed_kinds().is_none_or(|kinds| kinds.iter().any(|kind| kind == id))
    }

    /// The settings `body` holds, field by field: a field that doesn't
    /// read (a value this Claktory doesn't know yet) counts as its
    /// strictest, never as left out, so an organization's newer rule
    /// doesn't open up an older Claktory.
    pub(super) fn read(body: &serde_json::Value) -> Settings {
        fn field<T: serde::de::DeserializeOwned>(body: &serde_json::Value, name: &str, strictest: T) -> Option<T> {
            match body.get(name) {
                None | Some(serde_json::Value::Null) => None,
                Some(value) => Some(serde_json::from_value(value.clone()).unwrap_or(strictest)),
            }
        }
        let providers = body.get("providers").filter(|value| !value.is_null()).map(|providers| Providers {
            kinds: field(providers, "kinds", Vec::new()),
            org_email_only: field(providers, "org_email_only", true),
        });
        Settings {
            pipes: field(body, "pipes", Pipes::None),
            outside: field(body, "outside", Outside::default()),
            providers,
            devices: field(body, "devices", Devices::Organization),
            up: field(body, "up", Vec::new()),
        }
    }
}

/// The settings the organization holds here, by the keys Settings shows
/// them by (`OrgHere.managed`): those its documents set, and those every
/// Claktory in an organization takes from it.
fn managed(settings: &Settings, update: bool, role: super::Role) -> Vec<String> {
    let mut managed = Vec::new();
    let providers = settings.providers.as_ref();
    for (key, set) in [
        ("pipes", settings.pipes.is_some()),
        ("providers.kinds", settings.allowed_kinds().is_some()),
        ("providers.org_email_only", providers.is_some_and(|providers| providers.org_email_only.is_some())),
        // A member updates only on the organization's word, so one with
        // no update order doesn't update; the org Claktory updates as its
        // person chooses unless it has one.
        ("updates", update || role == super::Role::Member),
    ] {
        if set {
            managed.push(key.to_owned());
        }
    }
    managed.extend(["devices", "relays", "lookup", "containment"].map(str::to_owned));
    managed
}

/// Whose rules hold here.
#[derive(Clone, Debug)]
pub(crate) enum Rules {
    /// A Claktory in no organization: today's behaviour, everywhere.
    Personal,
    /// In an organization whose documents aren't in force yet (or whose
    /// record can't be read): the strictest, until they are.
    NotYet,
    Organization(Arc<InForce>),
}

pub(crate) fn rules(factory: &Factory) -> Rules {
    match super::pinned(factory) {
        Ok(None) => Rules::Personal,
        Ok(Some(_)) => factory.feed.in_force().map_or(Rules::NotYet, Rules::Organization),
        Err(_) => Rules::NotYet,
    }
}

/// Why `provider`'s sign-ins can't be used here, a sentence to show; empty
/// when they can. A provider the organization doesn't allow; one with an
/// account that isn't one of the organization's email addresses, while
/// it allows only those (the person signs out of it; the rule never does).
/// An account's email is the one its provider reported at sign-in, never
/// its label, which the person can rename.
pub(crate) fn held_back(rules: &Rules, provider: &v1::Provider) -> String {
    let name = &provider.name;
    let in_force = match rules {
        Rules::Personal => return String::new(),
        Rules::NotYet if provider.accounts.is_empty() => return String::new(),
        Rules::NotYet => return format!("{name} can't be used until your organization's settings arrive."),
        Rules::Organization(in_force) => in_force,
    };
    let Some(providers) = &in_force.settings.providers else { return String::new() };
    let (org, org_within) = in_force.named();
    if !in_force.settings.allows(&provider.id) {
        return format!("{org} doesn't allow {name} here.");
    }
    if providers.org_email_only == Some(true) {
        // The organization chose its seats: its own rule doesn't hold them back.
        for account in provider.accounts.iter().filter(|account| !account.assigned) {
            let label = &account.label;
            if account.method_id == crate::models::API_KEY && !account.can_sign_out {
                return format!("{org} allows only its own email addresses here, and a key has none. Remove the key set where Claktory starts ({label}) to use {name}.");
            }
            if account.method_id == crate::models::API_KEY {
                return format!("{org} allows only its own email addresses here, and a key has none. Sign out of the key {label} to use {name}.");
            }
            if account.signed_in_email.is_empty() {
                return format!("{name} can't be used until Claktory knows which email it signed in with: {org_within} allows only its own.");
            }
            if !in_force.organization_email(&account.signed_in_email) {
                let email = &account.signed_in_email;
                let shown = if label.eq_ignore_ascii_case(email) || label.is_empty() { email.clone() } else { format!("{label} ({email})") };
                return format!("{org} allows only its own email addresses here. Sign out of {shown} to use {name}.");
            }
        }
    }
    String::new()
}

/// Why signing in to `provider` with `method` is refused here, before it
/// starts: a provider the organization doesn't allow, or a key while it
/// allows only its own email addresses.
pub(crate) fn sign_in_refused(rules: &Rules, provider: &v1::Provider, method: &str) -> Option<String> {
    let name = &provider.name;
    let in_force = match rules {
        Rules::Personal => return None,
        Rules::NotYet => return Some(format!("Wait for your organization's settings to sign in to {name}.")),
        Rules::Organization(in_force) => in_force,
    };
    let providers = in_force.settings.providers.as_ref()?;
    if !in_force.settings.allows(&provider.id) {
        return Some(format!("{} doesn't allow {name} here.", in_force.named().0));
    }
    (providers.org_email_only == Some(true) && method == crate::models::API_KEY)
        .then(|| format!("{} allows only its own email addresses here, so you can't add a key for {name}.", in_force.named().0))
}

/// The accounts a sign-in just made (those not in `before`, by id and
/// label) whose reported email is known and isn't one of the
/// organization's, while it allows only those: the sign-in is undone for
/// them.
pub(crate) fn refused_accounts(rules: &Rules, before: &[(String, String)], provider: &v1::Provider) -> Vec<(String, String)> {
    let Rules::Organization(in_force) = rules else { return Vec::new() };
    if in_force.settings.providers.as_ref().and_then(|providers| providers.org_email_only) != Some(true) {
        return Vec::new();
    }
    provider
        .accounts
        .iter()
        .filter(|account| !before.contains(&(account.id.clone(), account.label.clone())))
        .filter(|account| !account.signed_in_email.is_empty() && !in_force.organization_email(&account.signed_in_email))
        .map(|account| (account.id.clone(), account.label.clone()))
        .collect()
}

/// Why a request to `provider` is refused here now, from the rules as
/// they are at this moment and its accounts as last read; None when it
/// can go. Until the organization's documents are in force, every
/// request is refused.
pub(crate) fn request_refused(factory: &Factory, provider: &str) -> Option<String> {
    let rules = rules(factory);
    if matches!(rules, Rules::Personal) {
        return None;
    }
    let known = factory.lock().providers.iter().find(|known| known.id == provider).cloned();
    let provider = known.unwrap_or_else(|| v1::Provider { id: provider.to_owned(), name: provider.to_owned(), ..Default::default() });
    if matches!(rules, Rules::NotYet) {
        return Some(format!("{} can't be used until your organization's settings arrive.", provider.name));
    }
    Some(held_back(&rules, &provider)).filter(|why| !why.is_empty())
}

/// `stream`, refusing each request to a provider the organization holds
/// back here as it's made: an agent already on it stops at its next
/// request.
pub(crate) fn guarded(factory: &Arc<Factory>, stream: factory_agent::StreamFn) -> factory_agent::StreamFn {
    let factory = Arc::downgrade(factory);
    Arc::new(move |model, context, options| {
        if let Some(why) = factory.upgrade().and_then(|factory| request_refused(&factory, &model.provider)) {
            return Err(factory_agent::Error::Other(why));
        }
        stream(model, context, options)
    })
}

/// The documents in force changed: what follows from them is worked out
/// again.
pub(super) fn changed(factory: &Arc<Factory>, before: Option<&InForce>, now: &InForce) {
    factory.broadcast_workspace(&factory.lock());
    let providers = |in_force: Option<&InForce>| {
        in_force.map(|in_force| (in_force.settings.providers.clone(), in_force.emails.clone(), in_force.domains.clone()))
    };
    let pipes = |in_force: Option<&InForce>| in_force.map(|in_force| (in_force.settings.pipes, in_force.settings.outside.clone(), in_force.claktories.clone()));
    if before.is_none() || pipes(before) != pipes(Some(now)) {
        if now.settings.pipes == Some(Pipes::Outside) {
            tracing::info!("the organization allows pipes with people outside it here, which this Claktory can't check yet: only its own Claktories");
        }
        check_pipes(factory);
    }
    if before.is_none() || before.map(|before| &before.update) != Some(&now.update) {
        let factory = factory.clone();
        tokio::spawn(async move { factory.refresh_release().await });
    }
    if before.is_none() || providers(before) != providers(Some(now)) {
        let factory = factory.clone();
        tokio::spawn(async move { factory.refresh_models().await });
    }
}

/// The models and providers as the organization lets them be used here:
/// each provider says why it's held back, and its models aren't offered.
pub(crate) fn hold_back(factory: &Factory, mut models: Vec<v1::Model>, mut providers: Vec<v1::Provider>) -> (Vec<v1::Model>, Vec<v1::Provider>) {
    let rules = rules(factory);
    let mut held = std::collections::BTreeMap::new();
    for provider in &mut providers {
        provider.held_back = held_back(&rules, provider);
        if !provider.held_back.is_empty() {
            held.insert(provider.id.clone(), provider.held_back.clone());
        }
    }
    models.retain(|model| model.id.split_once('/').is_none_or(|(provider, _)| !held.contains_key(provider)));
    factory.feed.set_held_back(held);
    (models, providers)
}

/// Undoes a sign-in just made to `provider_id` for its accounts that
/// aren't the organization's email addresses, while it allows only those:
/// why, for the sign-in to show; None when it stands.
pub(crate) async fn undo_refused(factory: &Factory, provider_id: &str, before: &[(String, String)]) -> Option<String> {
    let provider = factory.lock().providers.iter().find(|provider| provider.id == provider_id).cloned()?;
    let rules = rules(factory);
    let refused = refused_accounts(&rules, before, &provider);
    let (_, label) = refused.first()?.clone();
    for (account, _) in &refused {
        if let Err(error) = factory.models.logout(provider_id, account).await {
            tracing::error!(%error, provider = provider_id, "couldn't undo a sign-in the organization doesn't allow");
        }
    }
    factory.refresh_models().await;
    factory.accounts_changed(provider_id, false);
    let org = match &rules {
        Rules::Organization(in_force) => in_force.named().0,
        _ => "Your organization".to_owned(),
    };
    Some(format!("{org} allows only its own email addresses here, so {label} was signed out of {} again.", provider.name))
}

/// Why no pipe can be made, joined or approved here at all; None when
/// one can (whom it's with is checked once that's known: `pipe_refused`).
pub(crate) fn pipes_off(rules: &Rules) -> Option<String> {
    match rules {
        Rules::Personal => None,
        Rules::NotYet => Some("Wait for your organization's settings before using pipes here.".to_owned()),
        Rules::Organization(in_force) => {
            (in_force.settings.pipes == Some(Pipes::None)).then(|| "Your organization turned pipes off here.".to_owned())
        }
    }
}

/// Why a pipe with the Claktory at `peer` (its tunnel key, as the pipe
/// pins it) can't be used here; None when it can. Pipes with people
/// outside the organization aren't available yet: `outside` allows only
/// its own Claktories, as `org` does, and its list waits unused.
pub(crate) fn pipe_refused(rules: &Rules, peer: &str) -> Option<String> {
    if let Some(off) = pipes_off(rules) {
        return Some(off);
    }
    let Rules::Organization(in_force) = rules else { return None };
    let ours = || peer.parse::<iroh::PublicKey>().is_ok_and(|key| in_force.claktories.contains(&Key(*key.as_bytes())));
    match in_force.settings.pipes? {
        Pipes::None => None,
        Pipes::Org if ours() => None,
        Pipes::Org => Some("Your organization allows pipes here only with its own Claktories.".to_owned()),
        Pipes::Outside if ours() => None,
        Pipes::Outside => Some(
            "Your organization allows pipes here only with its own Claktories. Pipes with people outside it aren't available yet."
                .to_owned(),
        ),
    }
}

/// The open pipe `id` paused here, saying why, if the organization doesn't
/// allow it; it can't be resumed until it does.
pub(crate) fn check_pipe(factory: &Arc<Factory>, id: &str) {
    let rules = rules(factory);
    if !matches!(rules, Rules::Organization(_)) {
        return;
    }
    let Some(record) = factory.pipes.get(id).filter(|record| record.state == crate::pipes::State::Open) else { return };
    let peer = record.peer.as_ref().map(|peer| peer.endpoint_id.clone()).unwrap_or_default();
    let Some(why) = pipe_refused(&rules, &peer) else { return };
    if let Err(error) = crate::pipe_link::pause(factory, id) {
        tracing::warn!(pipe = %id, %error, "couldn't tell the other side a pipe the organization doesn't allow is paused");
    }
    crate::pipes::change(factory, id, |record| {
        record.state = crate::pipes::State::Paused;
        record.paused = crate::pipes::Pause::Me;
    });
    crate::pipes::line(factory, id, format!("{why} It's paused."));
}

/// Every open pipe checked again, as the organization's documents changed.
fn check_pipes(factory: &Arc<Factory>) {
    for record in factory.pipes.all() {
        check_pipe(factory, &record.id);
    }
}

/// Why this Claktory can't update to `version` from `running` now; None
/// when it can. A member updates only to the version its organization
/// chose for it, from when it says, and never back to an older one; the
/// org Claktory as its person chooses unless it has an update order too.
pub(crate) fn update_refused(rules: &Rules, version: &str, running: &str, now_ms: i64) -> Option<String> {
    let in_force = match rules {
        Rules::Personal => return None,
        Rules::NotYet => return Some("Wait for your organization's settings before updating.".to_owned()),
        Rules::Organization(in_force) => in_force,
    };
    let Some(update) = &in_force.update else {
        return (in_force.role == super::Role::Member).then(|| "Your organization updates this Claktory and hasn't chosen a version yet.".to_owned());
    };
    if update.version != version {
        return Some(format!("Your organization chose {} for this Claktory.", update.version));
    }
    // Only a test build runs unstamped ("dev"): a release build without a
    // version would otherwise count as newer than every release.
    let unstamped = cfg!(feature = "test-hooks") && running == "dev";
    if !unstamped && crate::update::compare_versions(version, running) == std::cmp::Ordering::Less {
        return Some(format!("Your organization chose {version}, but this Claktory already has {running} and can't go back."));
    }
    let from = update.not_before.saturating_mul(1000);
    (now_ms < from).then(|| format!("Your organization lets this Claktory update to {version} from {}.", crate::transcript::local_time(from, "%-d %b %H:%M")))
}

/// `release` as it may be offered here: without its version when the
/// organization doesn't let this Claktory update to it (its changelog
/// stays, for what's new in the one running).
pub(crate) fn offered(factory: &Factory, release: crate::update::Release) -> crate::update::Release {
    if release.version.is_empty() || update_refused(&rules(factory), &release.version, crate::update::VERSION, crate::transcript::now_ms()).is_none() {
        return release;
    }
    crate::update::Release { version: String::new(), backend: String::new(), changelog: release.changelog }
}

/// Workspace.org before it's cut.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn org_here_for_tests(factory: &Factory) -> Option<v1::OrgHere> {
    factory.feed.org_here()
}

/// Each provider with why it's held back (empty when it isn't), and the
/// models offered.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn providers_for_tests(factory: &Factory) -> (Vec<(String, String)>, Vec<String>) {
    let inner = factory.lock();
    let providers = inner.providers.iter().map(|provider| (provider.id.clone(), provider.held_back.clone())).collect();
    (providers, inner.models.iter().map(|model| model.id.clone()).collect())
}

/// Why a request to `provider` is refused, as an agent's would be.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn request_refused_for_tests(factory: &Arc<Factory>, provider: &str) -> Option<String> {
    let model = factory_agent::Model { provider: provider.to_owned(), ..Default::default() };
    let stream: factory_agent::StreamFn = Arc::new(|_, _, _| Err(factory_agent::Error::Other(String::new())));
    match guarded(factory, stream)(&model, Default::default(), Default::default()) {
        Err(factory_agent::Error::Other(why)) if !why.is_empty() => Some(why),
        _ => None,
    }
}

/// An image made as `agent` would make one: why not, if it can't.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub async fn make_image_for_tests(factory: &Arc<Factory>, agent: &str) -> Result<(), String> {
    crate::extensions::images::generate_for_tests(factory.clone(), agent, "a lighthouse").await
}

/// A pipe's state, as kept.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn pipe_state_for_tests(factory: &Factory, pipe: &str) -> String {
    factory.pipes.get(pipe).map(|record| format!("{:?}", record.state)).unwrap_or_default()
}

/// The person resumes a pipe: why not, if it's refused.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn resume_pipe_for_tests(factory: &Arc<Factory>, pipe: &str) -> Result<(), String> {
    let request = v1::SetPipeState { pipe_id: pipe.to_owned(), action: v1::PipeAction::Resume as i32 };
    crate::pipes::set_pipe_state(factory, &request).map_err(|error| error.to_string())
}

/// Why no pipe can be made here, if none can.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn pipes_off_for_tests(factory: &Factory) -> Option<String> {
    pipes_off(&rules(factory))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn in_force(settings: serde_json::Value) -> InForce {
        InForce {
            role: super::super::Role::Member,
            here: v1::OrgHere::default(),
            settings: Settings::read(&settings),
            update: None,
            emails: vec!["bo@contractor.io".into()],
            domains: vec!["urcompany.com".into()],
            claktories: vec![Key([7; 32])],
            owner: None,
            names: Default::default(),
            providers: Vec::new(),
        }
    }

    fn provider(accounts: &[(&str, &str)]) -> v1::Provider {
        v1::Provider {
            id: "anthropic".into(),
            name: "Anthropic".into(),
            accounts: accounts
                .iter()
                .map(|(label, method)| v1::Account {
                    label: (*label).into(),
                    signed_in_email: if *method == crate::models::OAUTH { (*label).into() } else { String::new() },
                    method_id: (*method).into(),
                    can_sign_out: true,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_setting_this_claktory_cant_read_counts_as_its_strictest() {
        let read = Settings::read(&serde_json::json!({"pipes": "partners", "providers": {"kinds": "all", "org_email_only": "yes"}, "later": 1}));
        assert_eq!(read.pipes, Some(Pipes::None));
        assert_eq!(read.providers, Some(Providers { kinds: Some(Vec::new()), org_email_only: Some(true) }));
        assert_eq!(Settings::read(&serde_json::json!({"pipes": null})), Settings::default(), "left out: today's behaviour");
    }

    #[test]
    fn only_the_organizations_email_addresses_sign_in_while_it_says_so() {
        let rules = Rules::Organization(Arc::new(in_force(serde_json::json!({"providers": {"org_email_only": true}}))));
        let oauth = crate::models::OAUTH;
        assert_eq!(held_back(&rules, &provider(&[("ana@urcompany.com", oauth), ("Bo@Contractor.io", oauth)])), "");
        assert_eq!(held_back(&rules, &provider(&[("Ana@URCompany.COM", oauth)])), "", "either case");
        for not_ours in ["ana@eu.urcompany.com", "cy@contractor.io", "ana@urcompany.\u{212A}om", "Claude Pro"] {
            assert!(!held_back(&rules, &provider(&[(not_ours, oauth)])).is_empty(), "{not_ours}: not a subdomain, not a person's domain, ASCII only, not an email");
        }
        let mut in_the_environment = provider(&[("ANTHROPIC_API_KEY", crate::models::API_KEY)]);
        in_the_environment.accounts[0].can_sign_out = false;
        assert_eq!(
            held_back(&rules, &in_the_environment),
            "Your organization allows only its own email addresses here, and a key has none. Remove the key set where Claktory starts (ANTHROPIC_API_KEY) to use Anthropic."
        );
        assert_eq!(
            held_back(&rules, &provider(&[("ana@urcompany.com", oauth), ("ana@gmail.com", oauth)])),
            "Your organization allows only its own email addresses here. Sign out of ana@gmail.com to use Anthropic."
        );
        assert_eq!(
            held_back(&rules, &provider(&[("ana@urcompany.com.evil.io", oauth)])),
            "Your organization allows only its own email addresses here. Sign out of ana@urcompany.com.evil.io to use Anthropic."
        );
        assert_eq!(
            held_back(&rules, &provider(&[("sk-…a1b2", crate::models::API_KEY)])),
            "Your organization allows only its own email addresses here, and a key has none. Sign out of the key sk-…a1b2 to use Anthropic."
        );
        assert_eq!(
            held_back(&rules, &provider(&[("", oauth)])),
            "Anthropic can't be used until Claktory knows which email it signed in with: your organization allows only its own.",
            "an email not known yet holds it back"
        );
        // The email the provider reported counts, never the label the
        // person can rename, nor a name shaped like an email.
        let account = |label: &str, email: &str| v1::Account {
            label: label.into(),
            signed_in_email: email.into(),
            method_id: oauth.into(),
            can_sign_out: true,
            ..Default::default()
        };
        let with = |account: v1::Account| v1::Provider { accounts: vec![account], ..provider(&[]) };
        assert_eq!(
            held_back(&rules, &with(account("ana@urcompany.com", "ana@gmail.com"))),
            "Your organization allows only its own email addresses here. Sign out of ana@urcompany.com (ana@gmail.com) to use Anthropic.",
            "renamed to the organization's address, still held back"
        );
        assert_eq!(held_back(&rules, &with(account("Work", "ana@urcompany.com"))), "", "whatever its label says");
        assert!(
            held_back(&rules, &with(account("ana@urcompany.com", ""))).starts_with("Anthropic can't be used until Claktory knows which email"),
            "a provider that reported only a name shaped like the organization's email"
        );
        let before = [("old".to_owned(), "bo@contractor.io".to_owned())];
        let signed_in = v1::Provider {
            accounts: vec![
                v1::Account { id: "old".into(), ..account("bo@contractor.io", "bo@contractor.io") },
                v1::Account { id: "new".into(), ..account("ana@urcompany.com", "ana@gmail.com") },
                v1::Account { id: "unsaid".into(), ..account("Ana", "") },
            ],
            ..provider(&[])
        };
        assert_eq!(
            refused_accounts(&rules, &before, &signed_in),
            [("new".to_owned(), "ana@urcompany.com".to_owned())],
            "a new sign-in reporting another email is undone, by what it reported"
        );
        // By its name, once it has one.
        let mut named = in_force(serde_json::json!({"providers": {"kinds": ["openai"], "org_email_only": true}}));
        named.here.org_name = "Urcompany".into();
        let named = Rules::Organization(Arc::new(named));
        assert_eq!(held_back(&named, &provider(&[("ana@urcompany.com", oauth)])), "Urcompany doesn't allow Anthropic here.");

        let before = vec![("1".to_owned(), "ana@urcompany.com".to_owned())];
        let mut after = provider(&[("ana@urcompany.com", oauth), ("ana@gmail.com", oauth)]);
        after.accounts[0].id = "1".into();
        after.accounts[1].id = "2".into();
        assert_eq!(refused_accounts(&rules, &before, &after), [("2".to_owned(), "ana@gmail.com".to_owned())], "only the new sign-in is undone");

        let off = Rules::Organization(Arc::new(in_force(serde_json::json!({}))));
        assert_eq!(held_back(&off, &provider(&[("ana@gmail.com", oauth)])), "");
        assert!(refused_accounts(&off, &[], &after).is_empty());
        assert_eq!(held_back(&Rules::Personal, &provider(&[("sk-…a1b2", crate::models::API_KEY)])), "");
        assert_eq!(held_back(&Rules::NotYet, &provider(&[("ana@urcompany.com", oauth)])), "Anthropic can't be used until your organization's settings arrive.");
    }

    #[test]
    fn a_member_updates_only_to_the_version_its_organization_chose_from_when_it_says() {
        let with = |update: Option<Update>, role| {
            Rules::Organization(Arc::new(InForce { update, role, ..in_force(serde_json::json!({})) }))
        };
        let member = super::super::Role::Member;
        let at = 1_800_000_000;
        let chosen = with(Some(Update { version: "v0.1.40".into(), not_before: at }), member);
        assert_eq!(update_refused(&chosen, "v0.1.40", "v0.1.31", at * 1000), None);
        assert_eq!(update_refused(&chosen, "v0.1.41", "v0.1.31", at * 1000).as_deref(), Some("Your organization chose v0.1.40 for this Claktory."));
        assert!(update_refused(&chosen, "v0.1.40", "v0.1.31", at * 1000 - 1).is_some_and(|why| why.starts_with("Your organization lets this Claktory update to v0.1.40 from ")));
        assert!(update_refused(&chosen, "v0.1.40", "v0.1.42", at * 1000).is_some_and(|why| why.contains("can't go back")), "never back to an older one");
        assert!(update_refused(&with(None, member), "v0.1.40", "v0.1.31", 0).is_some(), "no order, no update");
        assert_eq!(update_refused(&with(None, super::super::Role::Org), "v0.1.40", "v0.1.31", 0), None, "the org Claktory's person chooses");
        assert_eq!(update_refused(&Rules::Personal, "v0.1.40", "v0.1.31", 0), None);
        assert!(update_refused(&Rules::NotYet, "v0.1.40", "v0.1.31", 0).is_some());
        assert!(update_refused(&chosen, "v0.1.40", "dev", at * 1000).is_none() == cfg!(feature = "test-hooks"), "an unstamped build goes forward only in tests");
    }

    #[test]
    fn a_pipe_is_with_the_organizations_claktories_only_for_now() {
        let ours = iroh::SecretKey::from_bytes(&[7; 32]).public();
        let stranger = iroh::SecretKey::from_bytes(&[8; 32]).public().to_string();
        let rules = |settings: serde_json::Value| {
            Rules::Organization(Arc::new(InForce { claktories: vec![Key(*ours.as_bytes())], ..in_force(settings) }))
        };
        let ours = ours.to_string();
        let outside = rules(serde_json::json!({"pipes": "outside", "outside": {"emails": ["ana@partner.io"], "domains": ["agency.com"]}}));
        assert_eq!(pipe_refused(&outside, &ours), None);
        assert_eq!(
            pipe_refused(&outside, &stranger).as_deref(),
            Some("Your organization allows pipes here only with its own Claktories. Pipes with people outside it aren't available yet.")
        );
        let org = rules(serde_json::json!({"pipes": "org"}));
        assert_eq!(pipe_refused(&org, &ours), None);
        assert_eq!(pipe_refused(&org, &stranger).as_deref(), Some("Your organization allows pipes here only with its own Claktories."));
        assert_eq!(pipe_refused(&rules(serde_json::json!({"pipes": "none"})), &ours).as_deref(), Some("Your organization turned pipes off here."));
        assert_eq!(pipe_refused(&rules(serde_json::json!({})), &stranger), None, "left out: as ever");
        assert_eq!(pipe_refused(&Rules::Personal, &stranger), None);
        assert!(pipe_refused(&Rules::NotYet, &ours).is_some());
    }
}
