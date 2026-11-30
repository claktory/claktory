//! What a connection is sent: its Workspace and everything it's sent
//! unasked are built from its asker's grants, field by field and message by
//! message. Both tables are exhaustive (a destructuring of the Workspace,
//! a match over every ServerMessage), so a field or a message added later
//! doesn't build until it's classified here; inside `settings` and `vault`
//! a cut copy is built from the fields listed, so one added later is left
//! out until it's listed.
//!
//! A field needs the permission of the requests that act on it
//! (`permission_of`); one nothing acts on, the permission of the screen
//! that shows it. Answers go as they are: their request was allowed.

use claktory_link::{Key, Place, Principal};
use factory_protocol::v1::{self, server_message::Body};

use super::{Access, Asker, Bundle, Decision, GrantSet, OrgPiece, Permission, What};

/// What a connection may be sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Sees {
    /// Everything there is, as before grants: its asker holds `all` here
    /// (a personal Claktory's owner). Nothing is decoded or cut.
    Everything,
    /// What `held` allows.
    Held(Held),
}

/// The grants a connection's asker holds here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Held {
    /// Who asks, and where; None when that can't be read, which holds
    /// nothing.
    asker: Option<(Principal, Key)>,
    grants: GrantSet,
    /// On a Claktory in an organization, whose devices are the
    /// organization's whatever is granted (`super::personal_only`).
    organization: bool,
    /// The device's id, whose own zoom it's shown.
    device: String,
    /// The apps that hold a role in the organization, which are seen by
    /// who may open them (`super::for_role_app`), not by `use`.
    roles: Vec<(String, crate::apps::bundle::OrgRole)>,
    /// A device of the organization's person (`Asker::Person`): what only
    /// the person may do needs a grant that names it (`super::refused`).
    member: bool,
}

impl Held {
    fn may(&self, permission: Permission) -> bool {
        if self.organization && permission == Permission::Devices {
            return false;
        }
        self.asker.as_ref().is_some_and(|(who, here)| self.grants.may(who, permission, &Place::Claktory(*here)) == Decision::Allowed)
    }

    /// Whether it may send what only the person may (`authority::Class::
    /// Person`) that needs `permission`: from a member's device, only by a
    /// grant that names it, as the request itself is checked.
    fn may_as_the_person(&self, permission: Permission) -> bool {
        if !self.member {
            return self.may(permission);
        }
        self.asker.as_ref().is_some_and(|(who, here)| self.grants.names(who, permission, &Place::Claktory(*here)) == Decision::Allowed)
    }

    /// Whether it sees the app `app`: whether it may open it, `use` on
    /// it unless it holds a role.
    fn sees_app(&self, app: &str) -> bool {
        use crate::apps::bundle::OrgRole;
        self.asker.as_ref().is_some_and(|(who, here)| {
            let on_app = Place::App { claktory: *here, app: app.to_owned(), piece: None };
            let (permission, place) = match self.roles.iter().find(|(id, _)| id == app).map(|(_, role)| *role) {
                Some(OrgRole::Member) => (Permission::MemberAppRead, on_app),
                Some(OrgRole::Org) => (Permission::Enter, Place::Claktory(*here)),
                None => (Permission::Use, on_app),
            };
            self.grants.may(who, permission, &place) == Decision::Allowed
        })
    }
}

/// What a connection of `asker`'s, from the device `device` (its id), may be
/// sent now. As `super::refused` decides what it may ask.
pub(crate) fn sees(factory: &crate::Factory, asker: &Asker, device: &str) -> Sees {
    let (enabled, account) = {
        let inner = factory.lock();
        (inner.config.org.enabled, inner.config.account.clone())
    };
    let pinned = crate::feed::pinned(factory).map(|pinned| pinned.is_some()).map_err(drop);
    sees_by(factory, pinned, enabled, &account, asker, device)
}

/// Whether the device `device` (its id) may be pushed a notification: as
/// a connection of its would be sent one, its person's for a device of the
/// organization's, else the owner's. By `config`, for a caller holding
/// Claktory's lock, which waits on no database read: while which
/// organization this Claktory belongs to hasn't been read, no.
pub(crate) fn hears(factory: &crate::Factory, config: &crate::config::Config, device: &str) -> bool {
    let Some(pinned) = crate::feed::pinned_as_read(factory) else { return false };
    let asker = match crate::org::members::person_of(factory, device) {
        Some(person) => Asker::Person(person),
        None if crate::org::members::is_member_device(device) => return false,
        None => Asker::Owner,
    };
    sees_by(factory, Ok(pinned), config.org.enabled, &config.account, &asker, device).hears()
}

/// `sees`, on a Claktory `pinned` to an organization or not (Err: that
/// can't be read), by `enabled` (organizations on) and the account
/// settings `account`.
fn sees_by(
    factory: &crate::Factory,
    pinned: Result<bool, ()>,
    enabled: bool,
    account: &crate::config::AccountConfig,
    asker: &Asker,
    device: &str,
) -> Sees {
    let Ok(pinned) = pinned else { return Sees::nothing(device) };
    if *asker == Asker::Owner && !enabled && !pinned {
        return Sees::Everything;
    }
    let Some(here) = crate::link::here(factory) else {
        tracing::error!("no endpoint key, so no grant can be checked");
        return Sees::nothing(device);
    };
    let owner = super::owner_by(factory, account, here);
    let who = match asker {
        Asker::Owner => owner.clone(),
        Asker::Person(person) => person.clone(),
    };
    let grants = super::grants_where(factory, owner, here, pinned);
    // No one holds `all` on a Claktory in an organization (its documents
    // can't give it), so there it's always cut.
    if !pinned && grants.holds_all(&who, &Place::Claktory(here)) {
        return Sees::Everything;
    }
    let roles = crate::apps::org::roles(factory);
    let member = matches!(asker, Asker::Person(_));
    Sees::Held(Held { asker: Some((who, here)), grants, organization: pinned, device: device.to_owned(), roles, member })
}

/// What a connection sees, read again whenever the grants in force change
/// (`super::changed`): checked before each frame, so none goes under grants
/// no longer in force.
#[derive(Debug)]
pub(crate) struct Watcher {
    factory: std::sync::Weak<crate::Factory>,
    /// Whose grants; None holds nothing.
    asker: Option<Asker>,
    device: String,
    changed: tokio::sync::watch::Receiver<u64>,
    sees: Sees,
}

impl Watcher {
    pub(crate) fn new(factory: &std::sync::Arc<crate::Factory>, asker: Option<Asker>, device: &str) -> Watcher {
        let mut changed = super::watch(factory);
        changed.mark_unchanged();
        let sees = read(factory, asker.as_ref(), device);
        Watcher { factory: std::sync::Arc::downgrade(factory), asker, device: device.to_owned(), changed, sees }
    }

    pub(crate) fn sees(&self) -> &Sees {
        &self.sees
    }

    /// Reads the grants again if they changed since: whether what it sees
    /// changed.
    pub(crate) fn refresh(&mut self) -> bool {
        if !self.changed.has_changed().unwrap_or(false) {
            return false;
        }
        self.changed.mark_unchanged();
        let Some(factory) = self.factory.upgrade() else { return false };
        let sees = read(&factory, self.asker.as_ref(), &self.device);
        let changed = sees != self.sees;
        self.sees = sees;
        changed
    }
}

fn read(factory: &crate::Factory, asker: Option<&Asker>, device: &str) -> Sees {
    match asker {
        Some(asker) => sees(factory, asker, device),
        None => Sees::nothing(device),
    }
}

impl Sees {
    /// Nothing at all: for a connection whose asker can't be told.
    pub(crate) fn nothing(device: &str) -> Sees {
        Sees::Held(Held { asker: None, grants: GrantSet::default(), organization: false, device: device.to_owned(), roles: Vec::new(), member: false })
    }

    /// Whether its asker holds `permission` here.
    pub(crate) fn may(&self, permission: Permission) -> bool {
        match self {
            Sees::Everything => true,
            Sees::Held(held) => held.may(permission),
        }
    }

    /// Whether `body`, sent unasked, may go.
    pub(crate) fn sends(&self, body: &Body) -> bool {
        self.may(pushed_needs(body))
    }

    /// Whether it may be sent what Claktory tells the person (Notify).
    pub(crate) fn hears(&self) -> bool {
        self.sends(&Body::Notify(v1::Notify::default()))
    }

    /// `workspace` with only what it may see.
    pub(crate) fn cut(&self, workspace: &mut v1::Workspace) {
        if let Sees::Held(held) = self {
            cut(workspace, held);
        }
    }
}

fn keep<T: Default>(field: &mut T, allowed: bool) {
    if !allowed {
        *field = T::default();
    }
}

fn cut(workspace: &mut v1::Workspace, held: &Held) {
    use Permission::{Custody, Devices, Enter, Pipes, Providers, Updates, Use};
    let v1::Workspace {
        projects,
        agents,
        models,
        selected_agent_id,
        config_error,
        providers,
        login,
        settings,
        version,
        latest_release,
        focused_project_id,
        update_error,
        latest_backend,
        next_agent_color,
        extensions,
        open_panel,
        highlights,
        changelog,
        remote,
        vault,
        account,
        map,
        apps,
        person,
        apps_available,
        pipes,
        selected_pipe_id,
        speech_model,
        chats,
        selected_chat_id,
        r#move,
        projects_collapsed,
        chats_collapsed,
        os,
        pinned_apps,
        browser_sessions,
        dm_sends,
        update_check,
        diagnostics,
        report_schemas,
        bundled_apps,
        report_type_rules,
        provider_waits,
        keep_awake,
        pipe_groups,
        usage_auto_continue,
        backend_service,
        pipe_shares,
        agent_browser,
        errands,
        alerts,
        alerts_unread,
        protected_places,
        protected_roots,
        agent_browsers,
        attribution,
        device_activity,
        shortcuts,
        computers,
        mac_browser,
        held_answers,
        project_groups,
        update_restart,
        last_update,
        update_source,
        unasked_items,
        checklists_revision,
        rooms,
        org,
        org_requests,
    } = workspace;
    let [enter, using, signing_in, piping, pairing, updating, custody] =
        [Enter, Use, Providers, Pipes, Devices, Updates, Custody].map(|permission| held.may(permission));

    keep(version, enter);
    keep(os, enter);
    keep(changelog, enter);
    keep(org, enter);
    // Whether adding a host, or removing one, would go: the same check.
    let deploying = held.may_as_the_person(Permission::Org(OrgPiece::Deploy, Access::Write));
    if let Some(org) = org.as_mut() {
        org.may_deploy = deploying;
    }
    // Only what its person may act on: letting devices in, or the people.
    org_requests.retain(|request| held.may(crate::org::requests::needs(request.kind())));
    if let (Some(org), Some((who, here))) = (org.as_mut(), held.asker.as_ref()) {
        org.bundles = held.grants.bundles(who, &Place::Claktory(*here));
        // Their own name isn't news to the owner.
        let owner = What::Bundle(Bundle::Owner);
        if held.grants.grants.iter().any(|grant| grant.who == *who && grant.what == owner && grant.place == Place::Claktory(*here)) {
            org.owner_name.clear();
        }
    }

    keep(projects, using);
    keep(agents, using);
    keep(models, using);
    keep(selected_agent_id, using);
    keep(config_error, using);
    keep(providers, using);
    keep(focused_project_id, using);
    keep(next_agent_color, using);
    keep(extensions, using);
    keep(open_panel, using);
    keep(highlights, using);
    keep(map, using);
    keep(person, using);
    keep(apps_available, using);
    keep(speech_model, using);
    keep(chats, using);
    keep(selected_chat_id, using);
    keep(projects_collapsed, using);
    keep(chats_collapsed, using);
    keep(browser_sessions, using);
    keep(dm_sends, using);
    keep(report_schemas, using);
    keep(bundled_apps, using);
    keep(report_type_rules, using);
    keep(provider_waits, using);
    keep(usage_auto_continue, using);
    keep(agent_browser, using);
    keep(agent_browsers, using);
    keep(errands, using);
    keep(alerts, using);
    keep(alerts_unread, using);
    keep(attribution, using);
    keep(device_activity, using);
    keep(shortcuts, using);
    keep(held_answers, using);
    keep(project_groups, using);
    keep(unasked_items, using);
    keep(checklists_revision, using);
    keep(rooms, using || held.may(Permission::MessageApp));

    keep(login, signing_in);

    keep(pipes, piping);
    keep(selected_pipe_id, piping);
    keep(pipe_groups, piping);
    keep(pipe_shares, piping);

    keep(remote, pairing);

    keep(latest_release, updating);
    keep(latest_backend, updating);
    keep(update_error, updating);
    keep(update_check, updating);
    keep(update_restart, updating);
    keep(last_update, updating);
    keep(update_source, updating);

    keep(account, custody);
    keep(r#move, custody);
    // Hosts are the organization's, added and removed by who deploys;
    // workers are the Claktory's own.
    if !custody {
        computers.retain(|computer| deploying && computer.role() == v1::ComputerRole::Host);
    }
    keep(mac_browser, custody);
    keep(keep_awake, custody);
    keep(backend_service, custody);
    keep(diagnostics, custody);
    keep(protected_places, custody);
    keep(protected_roots, custody);

    apps.retain(|app| held.sees_app(&app.id));
    pinned_apps.retain(|app| held.sees_app(app));
    *settings = settings.take().and_then(|whole| cut_settings(whole, held, [enter, using, custody]));
    *vault = vault.take().and_then(|whole| cut_vault(whole, [using, custody]));
}

/// Settings: its name, color and this device's own zoom with `enter`; the
/// person's own with `use`; the machine's with `custody`.
fn cut_settings(whole: v1::Settings, held: &Held, [enter, using, custody]: [bool; 3]) -> Option<v1::Settings> {
    if using && custody {
        return Some(whole);
    }
    if !enter && !using && !custody {
        return None;
    }
    let mut settings = v1::Settings::default();
    if enter {
        settings.name = whole.name;
        settings.color = whole.color;
        settings.zoom = whole.zoom.into_iter().filter(|(device, _)| *device == held.device).collect();
    }
    if using {
        let v1::Settings { name, color, zoom, .. } = settings;
        settings = v1::Settings {
            default_model: whole.default_model,
            default_effort: whole.default_effort,
            compact_at_tokens: whole.compact_at_tokens,
            sidebar_width: whole.sidebar_width,
            panel_width: whole.panel_width,
            user_name: whole.user_name,
            idle_compaction: whole.idle_compaction,
            idle_compaction_short_cache: whole.idle_compaction_short_cache,
            cache_ttls: whole.cache_ttls,
            name,
            color,
            zoom,
            onboarding: whole.onboarding,
            default_fallback_model: whole.default_fallback_model,
            max_open_panes: whole.max_open_panes,
            notifications: whole.notifications,
            checklist: whole.checklist,
            file_cache: whole.file_cache,
            focus_mode: whole.focus_mode,
            pinned_agents: whole.pinned_agents,
            focus_layouts: whole.focus_layouts,
            ..Default::default()
        };
    }
    if custody {
        settings.ram_percent = whole.ram_percent;
        settings.disk_free_gb = whole.disk_free_gb;
        settings.disk_free_percent = whole.disk_free_percent;
        settings.cpu_percent = whole.cpu_percent;
        settings.build_cache_gb = whole.build_cache_gb;
        settings.vault_unlock_minutes = whole.vault_unlock_minutes;
        settings.when_app_quits = whole.when_app_quits;
        settings.resource_alerts_to_admins = whole.resource_alerts_to_admins;
        settings.resource_alert_agents = whole.resource_alert_agents;
        settings.heavy_slots = whole.heavy_slots;
        settings.heavy_slots_automatic = whole.heavy_slots_automatic;
    }
    Some(settings)
}

/// The vault: its secrets and what waits on them with `use`; its locked
/// mode and recovery key with `custody`.
fn cut_vault(whole: v1::VaultState, [using, custody]: [bool; 2]) -> Option<v1::VaultState> {
    if using && custody {
        return Some(whole);
    }
    let mut vault = v1::VaultState::default();
    if using {
        vault = v1::VaultState {
            exists: whole.exists,
            unlocked: whole.unlocked,
            secrets: whole.secrets,
            requests: whole.requests,
            connectors: whole.connectors,
            proposals: whole.proposals,
            flows: whole.flows,
            agents_waiting: whole.agents_waiting,
            locked_why: whole.locked_why,
            agents_waiting_since_ms: whole.agents_waiting_since_ms,
            ..Default::default()
        };
    }
    if custody {
        vault.exists = whole.exists;
        vault.locked_mode = whole.locked_mode;
        vault.recovery_key_unconfirmed = whole.recovery_key_unconfirmed;
        vault.recovery_key_covered = whole.recovery_key_covered;
        vault.recovery_key_made_on = whole.recovery_key_made_on;
        vault.recovery_key_made_ms = whole.recovery_key_made_ms;
        vault.recovery_key_showable = whole.recovery_key_showable;
        vault.recovery_key_used = whole.recovery_key_used;
        vault.recovery_key_change_waiting = whole.recovery_key_change_waiting;
        vault.recovery_key_change_made_on = whole.recovery_key_change_made_on;
        vault.recovery_key_change_made_ms = whole.recovery_key_change_made_ms;
        vault.recovery_key_unconfirmed_since_ms = whole.recovery_key_unconfirmed_since_ms;
    }
    (using || custody).then_some(vault)
}

/// The permission a message sent unasked needs: the connection's own
/// (its Welcome, errors, the Workspace, cut as above), or that of the
/// requests whose answer or stream it is.
pub(crate) fn pushed_needs(body: &Body) -> Permission {
    match body {
        Body::Welcome(_)
        | Body::Error(_)
        | Body::Ack(_)
        | Body::PairingPending(_)
        | Body::LinkResponse(_)
        | Body::LinkFrame(_)
        | Body::LinkClosed(_)
        | Body::Workspace(_)
        | Body::WorkspacePatch(_) => Permission::Enter,
        Body::PairingCode(_) | Body::DeviceVouched(_) | Body::AllowedDeviceWord(_) | Body::AddDeviceRequested(_) => Permission::Devices,
        Body::PipeInvite(_)
        | Body::PipeInvitePreview(_)
        | Body::PipeTranscript(_)
        | Body::PipeMessageUpdate(_)
        | Body::PipeMessagePage(_)
        | Body::PipeReportPage(_)
        | Body::PipeShareOpened(_)
        | Body::PipeSharePort(_) => Permission::Pipes,
        Body::RecoveryKey(_)
        | Body::RecoveryKeyCheck(_)
        | Body::RecoveryCodes(_)
        | Body::RecoveryKeyToSign(_)
        | Body::ComputerJoin(_)
        | Body::PlacementProgress(_) => Permission::Custody,
        // DecideProviderRequest's answer.
        Body::ProviderSignInStart(_) => Permission::Providers,
        Body::Transcript(_)
        | Body::Entry(_)
        | Body::Delta(_)
        | Body::Explorer(_)
        | Body::ExtensionView(_)
        | Body::TeamChecklist(_)
        | Body::QueuedMessages(_)
        | Body::Highlight(_)
        | Body::AppChunk(_)
        | Body::FolderList(_)
        | Body::FileContent(_)
        | Body::VaultSession(_)
        | Body::SecretValue(_)
        | Body::EnvPreview(_)
        | Body::SecretUses(_)
        | Body::EntryPage(_)
        | Body::UploadProgress(_)
        | Body::UploadedFile(_)
        | Body::ThreadList(_)
        | Body::FileChanged(_)
        | Body::Thread(_)
        | Body::ConnectStarted(_)
        | Body::ConnectChoices(_)
        | Body::UsageResetAnswer(_)
        | Body::UsageReport(_)
        | Body::AppPermissions(_)
        | Body::OpenScreen(_)
        | Body::ChatTranscript(_)
        | Body::ChatEntry(_)
        | Body::ChatDelta(_)
        | Body::ChatEntryPage(_)
        | Body::ChatQueuedMessages(_)
        | Body::AppSurface(_)
        | Body::AppViewUpdate(_)
        | Body::Notify(_)
        | Body::NeedsYouHistory(_)
        | Body::QuietCopies(_)
        | Body::BrowserCommand(_)
        | Body::BrowserEnded(_)
        | Body::BrowserLog(_)
        | Body::InkBlobData(_)
        | Body::InkLayerList(_)
        | Body::InkLayerSaved(_)
        | Body::Presentation(_)
        | Body::SketchCreated(_)
        | Body::DmLeafOffer(_)
        | Body::ReplyReport(_)
        | Body::ConversationMatches(_)
        | Body::AudioTranscribed(_)
        | Body::AppAccessUndone(_)
        | Body::AppFiles(_)
        | Body::MonitorList(_)
        | Body::MonitorHistory(_)
        | Body::MonitorsChanged(_)
        | Body::Branches(_)
        | Body::DmFeed(_)
        | Body::DmHome(_)
        | Body::HistoryOverview(_)
        | Body::HistoryEvents(_)
        | Body::HistoryChanged(_)
        | Body::AgentBrowserFrame(_)
        | Body::AgentBrowserClipboard(_)
        | Body::AgentBrowserViewMoved(_)
        | Body::ErrandLog(_)
        | Body::TimeZones(_)
        | Body::Arranged(_)
        | Body::ProjectFolderPreview(_)
        | Body::ArrangePreview(_)
        | Body::FileSeals(_)
        | Body::DeviceActivity(_)
        | Body::AgentTabFrame(_)
        | Body::AgentTabViewEnded(_)
        | Body::AgentTabNote(_)
        | Body::ReviewFileDiff(_)
        | Body::AgentPaths(_)
        | Body::AnswerHeld(_)
        | Body::BrokerResult(_) => Permission::Use,
    }
}

#[cfg(test)]
mod tests {
    use super::super::Grant;
    use super::*;

    const HERE: Key = Key([1; 32]);

    fn ana() -> Principal {
        Principal::org_person("ana@urcompany.com", Key([9; 32])).unwrap()
    }

    fn held(grants: Vec<What>) -> Sees {
        let grants = grants.into_iter().map(|what| Grant { who: ana(), what, place: Place::Claktory(HERE) }).collect();
        Sees::Held(Held { asker: Some((ana(), HERE)), grants: GrantSet::new(grants), organization: false, device: "phone".into(), roles: Vec::new(), member: false })
    }

    fn bundle(bundle: Bundle) -> Sees {
        held(vec![What::Bundle(bundle)])
    }

    fn workspace() -> v1::Workspace {
        v1::Workspace {
            version: "v0.1.9".into(),
            os: "macos".into(),
            changelog: vec![v1::ChangelogVersion::default()],
            agents: vec![v1::Agent { id: "mike".into(), ..Default::default() }],
            projects: vec![v1::Project { id: "site".into(), ..Default::default() }],
            apps: vec![v1::AppInfo { id: "charts".into(), ..Default::default() }],
            pinned_apps: vec!["charts".into()],
            apps_available: true,
            login: Some(v1::LoginFlow { user_code: "AB12-CD34".into(), ..Default::default() }),
            remote: Some(v1::RemoteAccess { on: true, ..Default::default() }),
            pipes: vec![v1::Pipe { id: "p".into(), ..Default::default() }],
            latest_release: "v0.2.0".into(),
            account: Some(v1::ClaktoryAccount { email: "ana@urcompany.com".into(), ..Default::default() }),
            keep_awake: Some(v1::KeepAwake { on: true, ..Default::default() }),
            computers: vec![v1::Computer::default()],
            settings: Some(v1::Settings {
                name: "Studio".into(),
                color: "blue".into(),
                zoom: [("phone".to_owned(), 1.5), ("mac".to_owned(), 1.2)].into(),
                user_name: "Ana".into(),
                default_model: "opus".into(),
                ram_percent: 90,
                build_cache_gb: 50.0,
                ..Default::default()
            }),
            vault: Some(v1::VaultState {
                exists: true,
                unlocked: true,
                secrets: vec![v1::SecretInfo::default()],
                locked_mode: true,
                recovery_key_showable: true,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn cut_by(sees: &Sees) -> v1::Workspace {
        let mut workspace = workspace();
        sees.cut(&mut workspace);
        workspace
    }

    #[test]
    fn all_and_everything_leave_the_workspace_as_it_is() {
        assert_eq!(cut_by(&Sees::Everything), workspace());
        assert_eq!(cut_by(&bundle(Bundle::All)), workspace());
    }

    #[test]
    fn enter_alone_sees_the_claktorys_name_color_and_version_and_its_own_zoom() {
        let only = v1::Workspace {
            version: "v0.1.9".into(),
            os: "macos".into(),
            changelog: vec![v1::ChangelogVersion::default()],
            settings: Some(v1::Settings {
                name: "Studio".into(),
                color: "blue".into(),
                zoom: [("phone".to_owned(), 1.5)].into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        for sees in [held(vec![What::Permission(Permission::Enter)]), bundle(Bundle::MessageAppOnly), bundle(Bundle::Admin)] {
            assert_eq!(cut_by(&sees), only, "{sees:?}");
        }
        assert_eq!(cut_by(&held(vec![])), v1::Workspace::default(), "no grant, nothing");
        assert_eq!(cut_by(&Sees::nothing("phone")), v1::Workspace::default());
    }

    #[test]
    fn an_owner_sees_their_agents_but_not_the_organizations_devices_updates_or_machine() {
        let owner = cut_by(&bundle(Bundle::Owner));
        assert_eq!((owner.agents.len(), owner.projects.len(), owner.pipes.len(), owner.apps.len()), (1, 1, 1, 1));
        assert!(owner.apps_available && owner.pinned_apps == ["charts"]);
        assert_eq!(owner.login.map(|login| login.user_code).as_deref(), Some("AB12-CD34"));
        assert_eq!((owner.remote, owner.account, owner.keep_awake), (None, None, None));
        assert!(owner.latest_release.is_empty() && owner.computers.is_empty());
        let settings = owner.settings.expect("settings");
        assert_eq!((settings.user_name.as_str(), settings.default_model.as_str()), ("Ana", "opus"));
        assert_eq!((settings.ram_percent, settings.build_cache_gb), (0, 0.0), "the machine's");
        assert_eq!(settings.zoom.len(), 1, "its own device's");
        let vault = owner.vault.expect("vault");
        assert!(vault.exists && vault.unlocked && vault.secrets.len() == 1);
        assert!(!vault.locked_mode && !vault.recovery_key_showable, "the vault's custody");

        let visitor = cut_by(&bundle(Bundle::Visitor));
        assert_eq!(visitor.login, None, "a visitor signs in to no provider");
        assert_eq!(visitor.agents.len(), 1);
    }

    #[test]
    fn custody_alone_sees_the_machine_and_the_vaults_recovery_key_but_no_agents() {
        let custody = cut_by(&held(vec![What::Permission(Permission::Enter), What::Permission(Permission::Custody)]));
        assert!(custody.agents.is_empty() && custody.keep_awake.is_some() && custody.account.is_some());
        let settings = custody.settings.expect("settings");
        assert_eq!((settings.ram_percent, settings.user_name.as_str(), settings.name.as_str()), (90, "", "Studio"));
        let vault = custody.vault.expect("vault");
        assert!(vault.locked_mode && vault.recovery_key_showable && vault.secrets.is_empty());
    }

    #[test]
    fn an_app_is_seen_by_whoever_may_use_it() {
        let charts = Place::App { claktory: HERE, app: "charts".into(), piece: None };
        let grants = vec![
            Grant { who: ana(), what: What::Permission(Permission::Enter), place: Place::Claktory(HERE) },
            Grant { who: ana(), what: What::Permission(Permission::Use), place: charts },
        ];
        let sees = Sees::Held(Held { asker: Some((ana(), HERE)), grants: GrantSet::new(grants), organization: false, device: "phone".into(), roles: Vec::new(), member: false });
        let mut workspace = workspace();
        workspace.apps.push(v1::AppInfo { id: "telegram".into(), ..Default::default() });
        sees.cut(&mut workspace);
        assert_eq!(workspace.apps.iter().map(|app| app.id.as_str()).collect::<Vec<_>>(), ["charts"]);
        assert!(workspace.agents.is_empty(), "use on an app isn't use on the Claktory");
    }

    #[test]
    fn what_goes_unasked_follows_the_permission_it_needs() {
        let entry = Body::Entry(Box::default());
        let code = Body::PairingCode(v1::PairingCode::default());
        let pipe = Body::PipeMessageUpdate(v1::PipeMessageUpdate::default());
        let whole = Body::Workspace(Box::default());
        let owner = bundle(Bundle::Owner);
        assert!(owner.sends(&entry) && owner.sends(&pipe) && owner.sends(&whole) && owner.hears());
        assert!(!owner.sends(&code), "devices are the organization's");
        let message_app = bundle(Bundle::MessageAppOnly);
        assert!(message_app.sends(&whole) && !message_app.sends(&entry) && !message_app.sends(&pipe) && !message_app.hears());
        assert!(Sees::Everything.sends(&code));
        assert!(!Sees::nothing("phone").sends(&whole));
    }

    #[test]
    fn whoever_enters_sees_the_organization_here_with_their_own_bundles_on_it() {
        let here = || v1::Workspace {
            org: Some(v1::OrgHere {
                org_name: "Urcompany".into(),
                managed: vec!["updates".into()],
                pipes: "org".into(),
                owner_name: "Ana".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let bundles = |sees: &Sees| {
            let mut workspace = here();
            sees.cut(&mut workspace);
            workspace.org.map(|org| (org.org_name, org.bundles, org.managed))
        };
        let seen = |names: &[&str]| Some(("Urcompany".to_owned(), names.iter().map(|name| (*name).to_owned()).collect(), vec!["updates".to_owned()]));
        assert_eq!(bundles(&bundle(Bundle::Owner)), seen(&["owner"]));
        assert_eq!(bundles(&held(vec![What::Bundle(Bundle::Visitor), What::Bundle(Bundle::MessageAppOnly)])), seen(&["message_app_only", "visitor"]));
        assert_eq!(bundles(&held(vec![What::Permission(Permission::Enter)])), seen(&[]), "single permissions name no bundle");
        assert_eq!(bundles(&held(vec![])), None, "no grant, nothing");

        // An admin on the organization is no one's bundle here; one on an
        // app here is theirs.
        let grants = vec![
            Grant { who: ana(), what: What::Permission(Permission::Enter), place: Place::Claktory(HERE) },
            Grant { who: ana(), what: What::Bundle(Bundle::Admin), place: Place::Org },
            Grant { who: ana(), what: What::Bundle(Bundle::Owner), place: Place::Claktory(Key([2; 32])) },
            Grant { who: ana(), what: What::Bundle(Bundle::Visitor), place: Place::App { claktory: HERE, app: "charts".into(), piece: None } },
        ];
        let sees = Sees::Held(Held { asker: Some((ana(), HERE)), grants: GrantSet::new(grants), organization: true, device: "phone".into(), roles: Vec::new(), member: false });
        assert_eq!(bundles(&sees), seen(&["visitor"]));

        // The owner's name is for everyone but the owner.
        let owner_name = |sees: &Sees| {
            let mut workspace = here();
            sees.cut(&mut workspace);
            workspace.org.map(|org| (org.owner_name, org.pipes))
        };
        assert_eq!(owner_name(&bundle(Bundle::Visitor)), Some(("Ana".to_owned(), "org".to_owned())));
        assert_eq!(owner_name(&bundle(Bundle::Owner)), Some((String::new(), "org".to_owned())));
        assert_eq!(owner_name(&sees), Some(("Ana".to_owned(), "org".to_owned())), "owner elsewhere isn't owner here");

        // A personal Claktory's owner gets it as it is: there it's unset.
        let mut personal = v1::Workspace::default();
        Sees::Everything.cut(&mut personal);
        assert_eq!(personal.org, None);
    }

    #[test]
    fn who_may_add_a_host_here_sees_that_they_may_and_the_hosts_but_workers_only_with_custody() {
        use super::super::{Access, OrgPiece};
        use v1::ComputerRole::{Host, Worker};
        let seen_by = |member: bool, grants: Vec<Grant>| {
            let sees =
                Sees::Held(Held { asker: Some((ana(), HERE)), grants: GrantSet::new(grants), organization: true, device: "phone".into(), roles: Vec::new(), member });
            let computer = |id: &str, role: v1::ComputerRole| v1::Computer { id: id.into(), role: role.into(), ..Default::default() };
            let mut workspace =
                v1::Workspace { org: Some(v1::OrgHere::default()), computers: vec![computer("host", Host), computer("worker", Worker)], ..Default::default() };
            sees.cut(&mut workspace);
            (workspace.org.map(|org| org.may_deploy), workspace.computers.into_iter().map(|computer| computer.id).collect::<Vec<_>>())
        };
        let seen = |grants: Vec<Grant>| seen_by(true, grants);
        let here = |what: What| Grant { who: ana(), what, place: Place::Claktory(HERE) };
        let on_org = |what: What| Grant { who: ana(), what, place: Place::Org };
        let enter = here(What::Permission(Permission::Enter));
        let deploy = What::Permission(Permission::Org(OrgPiece::Deploy, Access::Write));
        let hosts = (Some(true), vec!["host".to_owned()]);
        let neither = (Some(false), Vec::new());
        assert_eq!(seen(vec![enter.clone(), on_org(deploy)]), hosts, "deploying, named, on the organization");
        assert_eq!(seen(vec![enter.clone(), here(deploy)]), hosts, "deploying, named, here");
        // From a member's device, adding a host needs a grant that names
        // it, so the Admin bundle alone shows neither the choice nor hosts
        // it couldn't remove; the Claktory's own owner's counts.
        let admin = vec![enter.clone(), on_org(What::Bundle(Bundle::Admin))];
        assert_eq!(seen(admin.clone()), neither, "an admin's bundle, from a member's device");
        assert_eq!(seen_by(false, admin), hosts, "an admin's bundle, as the owner");
        assert_eq!(seen(vec![enter.clone(), here(What::Bundle(Bundle::Visitor))]), neither, "a member");
        let reading = What::Permission(Permission::Org(OrgPiece::Deploy, Access::Read));
        assert_eq!(seen(vec![enter.clone(), on_org(reading)]), neither, "reading isn't deploying");
        let custody = seen(vec![enter, here(What::Permission(Permission::Custody))]);
        assert_eq!(custody, (Some(false), vec!["host".to_owned(), "worker".to_owned()]), "custody, as before");
    }

    #[test]
    fn whoever_enters_the_org_claktory_sees_only_the_requests_they_may_act_on() {
        use super::super::{Access, OrgPiece};
        use v1::OrgRequestKind as Kind;
        let requests = |sees: &Sees| {
            let mut workspace = v1::Workspace {
                org_requests: [Kind::Device, Kind::OtherAccount, Kind::DoorNotice, Kind::Joined]
                    .into_iter()
                    .map(|kind| v1::OrgRequest { kind: kind.into(), ..Default::default() })
                    .collect(),
                ..Default::default()
            };
            sees.cut(&mut workspace);
            workspace.org_requests.iter().map(v1::OrgRequest::kind).collect::<Vec<_>>()
        };
        let all = vec![Kind::Device, Kind::OtherAccount, Kind::DoorNotice, Kind::Joined];
        assert_eq!(requests(&bundle(Bundle::Admin)), all);
        assert_eq!(
            requests(&held(vec![What::Permission(Permission::Enter), What::Permission(Permission::Org(OrgPiece::Devices, Access::Write))])),
            [Kind::Device, Kind::OtherAccount]
        );
        assert_eq!(
            requests(&held(vec![What::Permission(Permission::Enter), What::Permission(Permission::Org(OrgPiece::People, Access::Write))])),
            [Kind::DoorNotice, Kind::Joined]
        );
        let reads = held(vec![
            What::Permission(Permission::Enter),
            What::Permission(Permission::Org(OrgPiece::Devices, Access::Read)),
            What::Permission(Permission::Org(OrgPiece::People, Access::Read)),
        ]);
        assert!(requests(&reads).is_empty(), "reading isn't acting");
        assert!(requests(&bundle(Bundle::Owner)).is_empty(), "a Claktory's owner isn't the organization's admin");
        assert_eq!(requests(&Sees::Everything), all);
    }
}
