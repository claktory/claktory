//! Which permission each request needs (`permission_of`): one match
//! over every ClientMessage, so a message added later doesn't build until
//! it's classified here, as in `crate::authority::class`.

use factory_protocol::v1::client_message::Body;

use super::Permission;

/// Whether `body` is only ever a personal Claktory's, whatever is granted:
/// adding and removing its devices, and signing it in to an account. On a
/// Claktory in an organization, devices are the ones its people list
/// names, and the organization is its account.
pub fn personal_only(body: &Body) -> bool {
    permission_of(body) == Permission::Devices
        || matches!(
            body,
            Body::AccountSignIn(_)
                | Body::AccountVerify(_)
                | Body::AccountResend(_)
                | Body::AccountAuthorize(_)
                | Body::SetAccountService(_)
        )
}

/// An app a request names: by its id, or by one of its surfaces.
pub(crate) enum AppRef<'a> {
    Id(&'a str),
    Surface(&'a str),
}

/// What a request about an app does with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AppUse {
    /// Its views: opening, acting in and closing them, and pinning it.
    Open,
    /// Running or stopping it, uninstalling it, giving it to agents, its
    /// secrets and what it reads.
    Manage,
}

/// The app `body` is about, and what it does with it; None for a request
/// about no one app.
pub(crate) fn app_of(body: &Body) -> Option<(AppRef<'_>, AppUse)> {
    use AppRef::{Id, Surface};
    use AppUse::{Manage, Open};
    Some(match body {
        Body::OpenAppView(request) => (Id(&request.app_id), Open),
        Body::PinApp(request) => (Id(&request.app_id), Open),
        Body::AppViewAction(request) => (Surface(&request.surface_id), Open),
        Body::CloseAppView(request) => (Surface(&request.surface_id), Open),
        Body::UninstallApp(request) => (Id(&request.id), Manage),
        Body::SetAppRunning(request) => (Id(&request.id), Manage),
        Body::GrantApp(request) => (Id(&request.app_id), Manage),
        Body::SubscribeApp(request) => (Id(&request.app_id), Manage),
        Body::SetAppSecret(request) => (Id(&request.app_id), Manage),
        Body::GrantAppSource(request) => (Id(&request.app_id), Manage),
        Body::ListAppFiles(request) => (Id(&request.app_id), Manage),
        _ => return None,
    })
}

/// The permission `body` needs. A request about a computer added
/// already needs what its role does (`super::needed`).
pub fn permission_of(body: &Body) -> Permission {
    match body {
        // A host runs the organization's Claktories: deploying them.
        Body::AddComputer(add) if add.computer_id.is_empty() && add.role() == factory_protocol::v1::ComputerRole::Host => {
            Permission::Org(super::OrgPiece::Deploy, super::Access::Write)
        }
        // Checked again, by its kind, where it's decided.
        Body::DecideOrgRequest(request) => crate::org::requests::needs_for(&request.id),
        // The connection itself: its hello, whether it's in use, its zoom.
        Body::Hello(_)
        | Body::LinkRequest(_)
        | Body::LinkFollow(_)
        | Body::LinkUnfollow(_)
        | Body::SetActive(_)
        | Body::SetAnswerHold(_)
        | Body::SetZoom(_)
        | Body::DismissNotificationsOffer(_) => Permission::Enter,
        // Devices: pairing, allowing, confirming and removing them, and what they did.
        Body::CreatePairing(_)
        | Body::UnpairDevice(_)
        | Body::SetRemoteAccess(_)
        | Body::ApproveDevice(_)
        | Body::DenyDevice(_)
        | Body::CancelPairing(_)
        | Body::ShowPairingCode(_)
        | Body::ConfirmDevice(_)
        | Body::VouchDevice(_)
        | Body::DismissAllowNotice(_)
        | Body::UnpairAccountKey(_)
        | Body::ProveAllowedDevice(_)
        | Body::WithdrawPairing(_)
        | Body::RequestAddDevice(_) => Permission::Devices,
        // Model providers' sign-ins.
        Body::StartLogin(_) | Body::AnswerLogin(_) | Body::CancelLogin(_) | Body::SignOut(_) | Body::DecideProviderRequest(_) => {
            Permission::Providers
        }
        // Pipes: invites, approvals, messages, shared websites, reports and groups.
        Body::CreatePipeInvite(_)
        | Body::ReadPipeInvite(_)
        | Body::AcceptPipeInvite(_)
        | Body::ApprovePipe(_)
        | Body::UpdatePipe(_)
        | Body::SetPipeState(_)
        | Body::SendPipeMessage(_)
        | Body::DecidePipeMessage(_)
        | Body::AddPipeLiaison(_)
        | Body::AcceptPipeIdentity(_)
        | Body::SetPipeForward(_)
        | Body::SetReportReader(_)
        | Body::DecidePipeReports(_)
        | Body::SetSpendCap(_)
        | Body::SharePipeWebsite(_)
        | Body::StopPipeShare(_)
        | Body::OpenPipeShare(_)
        | Body::HidePipeShare(_)
        | Body::CheckPipeSharePort(_)
        | Body::SetPipeShareExpiry(_)
        | Body::CreatePipeGroup(_)
        | Body::RenamePipeGroup(_)
        | Body::DeletePipeGroup(_)
        | Body::SetPipeGroup(_)
        | Body::SetPipeGroupCollapsed(_)
        | Body::DismissPipeStart(_)
        | Body::SelectPipe(_)
        | Body::LoadPipeMessages(_)
        | Body::ListPipeReports(_) => Permission::Pipes,
        // Installing an update.
        Body::InstallUpdate(_) | Body::CheckForUpdates(_) | Body::DecideUpdateRequest(_) => Permission::Updates,
        // The Claktory itself: its account, the vault's passphrase and recovery keys, moves, and agents' containment.
        Body::AccountSignIn(_)
        | Body::AccountVerify(_)
        | Body::AccountResend(_)
        | Body::AccountSignOut(_)
        | Body::SetAccountService(_)
        | Body::AccountSignInCancel(_)
        | Body::AccountAuthorize(_)
        | Body::UpdateAccount(_)
        | Body::MoveAccount(_)
        | Body::StartMove(_)
        | Body::ConfirmMove(_)
        | Body::CancelMove(_)
        | Body::FreezeMove(_)
        | Body::DeleteMovedCopy(_)
        | Body::DeleteSealedCopy(_)
        | Body::ChangePassphrase(_)
        | Body::NewRecoveryKey(_)
        | Body::ShowRecoveryKey(_)
        | Body::CheckRecoveryKey(_)
        | Body::ConfirmRecoveryKey(_)
        | Body::PublishRecoveryKey(_)
        | Body::UseRecoveryKey(_)
        | Body::ShowRecoveryCodes(_)
        | Body::KeepRecoveryCodes(_)
        | Body::SetVaultLockedMode(_)
        | Body::CreateVault(_)
        | Body::SetAgentContained(_)
        | Body::SetCommandContainment(_)
        // The computers its agents run on, and where each runs: the
        // machines it's made of, as moving it is.
        | Body::AddComputer(_)
        | Body::JoinComputerOverSsh(_)
        | Body::RemoveComputer(_)
        | Body::SetComputerHeavySlots(_)
        | Body::PlaceAgent(_)
        | Body::DecideComputerRequest(_)
        | Body::DecideOrgCreate(_)
        // The browser on the Mac itself: set up on the machine it runs on.
        | Body::SetUpMacBrowser(_)
        | Body::CancelMacBrowserSetup(_)
        | Body::RemoveMacBrowser(_)
        | Body::TestMacBrowserAgain(_)
        | Body::DismissMacBrowserOffer(_)
        // The machine itself: on an organization's Claktory its computer
        // and container are the organization's.
        | Body::SetKeepAwake(_)
        | Body::SetLidClosed(_)
        | Body::RestoreBackendService(_)
        | Body::StopEngine(_)
        | Body::SetDiagnostics(_)
        | Body::SendDiagnostics(_)
        | Body::CheckProtectedPlaces(_)
        | Body::DismissProtectedPlace(_)
        | Body::RestoreSettings(_) => Permission::Custody,
        Body::UpdateSettings(update) => settings_permission(update),
        // Everything else an owner does, and an agent's own Homebrew run,
        // which the broker checks.
        Body::ListDeviceActivity(_)
        | Body::BrokerRun(_)
        | Body::CreateProject(_)
        | Body::CreateAgent(_)
        | Body::UpdateAgent(_)
        | Body::SelectAgent(_)
        | Body::SendMessage(_)
        | Body::StopAgent(_)
        | Body::DeleteAgent(_)
        | Body::DeleteProject(_)
        | Body::UpdateProject(_)
        | Body::SetLandHold(_)
        | Body::FocusProject(_)
        | Body::ExpandFolder(_)
        | Body::ShowAllFiles(_)
        | Body::OpenPanel(_)
        | Body::ArrangeAgent(_)
        | Body::SetAgentCollapsed(_)
        | Body::RunCommand(_)
        | Body::CreateFolder(_)
        | Body::UpdateFolder(_)
        | Body::DeleteFolder(_)
        | Body::SetFolderCollapsed(_)
        | Body::SetHighlights(_)
        | Body::StopTask(_)
        | Body::PrioritizeTask(_)
        | Body::ChangeMonitor(_)
        | Body::EditMonitor(_)
        | Body::FetchApp(_)
        | Body::ListFolders(_)
        | Body::DecideProposal(_)
        | Body::ClearBuildCache(_)
        | Body::ReadFile(_)
        | Body::SetLayout(_)
        | Body::UnlockVault(_)
        | Body::LockVaultSession(_)
        | Body::CreateSecret(_)
        | Body::UpdateSecret(_)
        | Body::DeleteSecret(_)
        | Body::GrantSecret(_)
        | Body::RevokeSecret(_)
        | Body::RevealSecret(_)
        | Body::PreviewEnv(_)
        | Body::ImportEnv(_)
        | Body::DecideSecretRequest(_)
        | Body::ListSecretUses(_)
        | Body::LoadEntries(_)
        | Body::StartUpload(_)
        | Body::UploadChunk(_)
        | Body::FinishUpload(_)
        | Body::CancelUpload(_)
        | Body::ListThreads(_)
        | Body::CreateThread(_)
        | Body::ReplyThread(_)
        | Body::SeeThreadComments(_)
        | Body::EditComment(_)
        | Body::DeleteComment(_)
        | Body::SetThreadStatus(_)
        | Body::ReaddressThread(_)
        | Body::ReattachThread(_)
        | Body::SendComments(_)
        | Body::DecideSuggestion(_)
        | Body::WatchFiles(_)
        | Body::StartConnect(_)
        | Body::FinishConnect(_)
        | Body::CancelConnect(_)
        | Body::DismissConnectProposal(_)
        | Body::ListConnectChoices(_)
        | Body::DeriveSecret(_)
        | Body::DisconnectService(_)
        | Body::UseUsageReset(_)
        | Body::LoadUsage(_)
        | Body::InstallLocalApp(_)
        | Body::SetAppRunning(_)
        | Body::SetAppUpdates(_)
        | Body::UninstallApp(_)
        | Body::GrantApp(_)
        | Body::SubscribeApp(_)
        | Body::SetAppSecret(_)
        | Body::ShuffleAvatar(_)
        | Body::SkipAccountSignIn(_)
        | Body::SetOnboarding(_)
        | Body::DecideSecretApproval(_)
        | Body::InstallSpeechModel(_)
        | Body::RemoveSpeechModel(_)
        | Body::RetryVoiceMessage(_)
        | Body::DiscardVoiceMessage(_)
        | Body::AnswerAsk(_)
        | Body::CreateChat(_)
        | Body::SelectChat(_)
        | Body::SendChatMessage(_)
        | Body::StopChat(_)
        | Body::DeleteChat(_)
        | Body::LoadChatEntries(_)
        | Body::RenameChat(_)
        | Body::SetSecretAskEachTime(_)
        | Body::AddGoal(_)
        | Body::UpdateGoal(_)
        | Body::OpenAppView(_)
        | Body::AppViewAction(_)
        | Body::CloseAppView(_)
        | Body::SendTestNotification(_)
        | Body::GrantAppSource(_)
        | Body::PinApp(_)
        | Body::ListNeedsYouHistory(_)
        | Body::ListQuietCopies(_)
        | Body::DecideAppGrant(_)
        | Body::BrowserCapability(_)
        | Body::BrowserGrant(_)
        | Body::BrowserResult(_)
        | Body::BrowserHeartbeat(_)
        | Body::BrowserStop(_)
        | Body::ListBrowserLog(_)
        | Body::ClearBrowserLog(_)
        | Body::ReadInkBlob(_)
        | Body::ListInkLayers(_)
        | Body::SaveInkLayer(_)
        | Body::DeleteInkLayer(_)
        | Body::SetPresentation(_)
        | Body::SetChecklistScope(_)
        | Body::SetChecklistLayout(_)
        | Body::CreateSketch(_)
        | Body::DmLeafOffer(_)
        | Body::DmEnrollLeaf(_)
        | Body::ReportReply(_)
        | Body::SaveReportType(_)
        | Body::DeleteReportType(_)
        | Body::SearchConversation(_)
        | Body::TranscribeAudio(_)
        | Body::TryAgainNow(_)
        | Body::DecideAppAccess(_)
        | Body::UndoAppAccessChange(_)
        | Body::ContinueOnAlternative(_)
        | Body::SwitchBack(_)
        | Body::UndoModelChange(_)
        | Body::ListAppFiles(_)
        | Body::SetChatModel(_)
        | Body::SecretRequestDone(_)
        | Body::ListMonitors(_)
        | Body::ListMonitorHistory(_)
        | Body::ForkConversation(_)
        | Body::ListBranches(_)
        | Body::SwitchBranch(_)
        | Body::DeleteBranch(_)
        | Body::SetUsageAutoContinue(_)
        | Body::RefreshModels(_)
        | Body::AddModel(_)
        | Body::SetFileCache(_)
        | Body::DmSend(_)
        | Body::DmFollow(_)
        | Body::DmAck(_)
        | Body::DmRoutes(_)
        | Body::GetHistoryOverview(_)
        | Body::GetHistoryEvents(_)
        | Body::WatchHistory(_)
        | Body::WatchAgentBrowser(_)
        | Body::AgentBrowserFrameAck(_)
        | Body::AgentBrowserInput(_)
        | Body::TakeOverAgentBrowser(_)
        | Body::HandBackAgentBrowser(_)
        | Body::StopAgentBrowser(_)
        | Body::OpenAgentBrowser(_)
        | Body::DeleteAgentBrowserData(_)
        | Body::ListErrandLog(_)
        | Body::OpenErrand(_)
        | Body::SetAgentBrowserLocale(_)
        | Body::ListTimeZones(_)
        | Body::ProvidersShown(_)
        | Body::AppsShown(_)
        | Body::SetSecretSites(_)
        | Body::SignOutAgentBrowserAccount(_)
        | Body::SetFocusMode(_)
        | Body::WatchTranscript(_)
        | Body::ReadAlerts(_)
        | Body::PinAgent(_)
        | Body::UnpinAgent(_)
        | Body::SetProjectCollapsed(_)
        | Body::UndoAnswer(_)
        | Body::CreateProjectGroup(_)
        | Body::RenameProjectGroup(_)
        | Body::DeleteProjectGroup(_)
        | Body::SetProjectGroup(_)
        | Body::SetProjectGroupCollapsed(_)
        | Body::MoveProjectGroup(_)
        | Body::RestoreArrangement(_)
        | Body::PreviewProjectFolder(_)
        | Body::PreviewArrange(_)
        | Body::PaymentOpened(_)
        | Body::SetAttribution(_)
        | Body::GetChecklist(_)
        | Body::GetTeamChecklist(_)
        | Body::ViewPanel(_)
        | Body::ListTasks(_)
        | Body::WatchAgentTab(_)
        | Body::AgentTabFrameAck(_)
        | Body::AgentTabInput(_)
        | Body::SetShortcut(_)
        | Body::DiffReviewFile(_)
        | Body::SetFocusLayout(_)
        | Body::SetBrowserHours(_)
        | Body::ResolveAgentPaths(_)
        // What its viewers open, and the notifications it's sent: what
        // only `use` shows.
        | Body::ScreenOpened(_)
        | Body::PaneOpened(_)
        | Body::RegisterNotifications(_) => Permission::Use,
    }
}

/// What an UpdateSettings needs: custody when it sets any of the machine's
/// settings, the Claktory's name (an organization names its Claktories)
/// or a push relay of its own (one that could drop everyone's pushes),
/// else use (the person's own).
fn settings_permission(update: &factory_protocol::v1::UpdateSettings) -> Permission {
    let factory_protocol::v1::UpdateSettings {
        default_model: _,
        default_effort: _,
        compact_at_tokens: _,
        ram_percent,
        disk_free_gb,
        disk_free_percent,
        cpu_percent,
        sidebar_width: _,
        panel_width: _,
        build_cache_gb,
        build_cache_floor_gb,
        user_name: _,
        vault_unlock_minutes,
        idle_compaction: _,
        idle_compaction_short_cache: _,
        cache_ttl: _,
        name,
        color: _,
        default_fallback_model: _,
        projects_collapsed: _,
        chats_collapsed: _,
        max_open_panes: _,
        notifications,
        checklist: _,
        notification_change,
        when_app_quits,
        resource_alerts_to_admins,
        resource_alert_agents,
        signup_email: _,
        open_filling_window: _,
        heavy_slots,
    } = update;
    let own_relay = |relay: &str| !relay.trim().is_empty();
    let custody = name.is_some()
        || notifications.as_ref().is_some_and(|notifications| own_relay(&notifications.relay))
        || notification_change.as_ref().and_then(|change| change.relay.as_deref()).is_some_and(own_relay)
        || ram_percent.is_some()
        || disk_free_gb.is_some()
        || disk_free_percent.is_some()
        || cpu_percent.is_some()
        || build_cache_gb.is_some()
        || build_cache_floor_gb.is_some()
        || vault_unlock_minutes.is_some()
        || when_app_quits.is_some()
        || resource_alerts_to_admins.is_some()
        || resource_alert_agents.is_some()
        || heavy_slots.is_some();
    if custody { Permission::Custody } else { Permission::Use }
}

#[cfg(test)]
mod tests {
    use factory_protocol::v1;

    use super::*;

    #[test]
    fn settings_that_reach_the_machine_the_claktorys_name_or_the_pushes_are_custody() {
        let needs = |update: v1::UpdateSettings| permission_of(&Body::UpdateSettings(update));
        let relay = |relay: &str| v1::NotificationSettings { relay: relay.into(), ..Default::default() };
        let change = |relay: &str| v1::NotificationSettingsChange { relay: Some(relay.into()), ..Default::default() };
        assert_eq!(needs(v1::UpdateSettings { user_name: Some("Ana".into()), color: Some("blue".into()), ..Default::default() }), Permission::Use);
        assert_eq!(needs(v1::UpdateSettings { name: Some("Studio".into()), ..Default::default() }), Permission::Custody);
        assert_eq!(needs(v1::UpdateSettings { user_name: Some("Ana".into()), ram_percent: Some(80), ..Default::default() }), Permission::Custody);
        assert_eq!(needs(v1::UpdateSettings { build_cache_floor_gb: Some(30.0), ..Default::default() }), Permission::Custody);
        assert_eq!(needs(v1::UpdateSettings { notifications: Some(relay("")), ..Default::default() }), Permission::Use);
        assert_eq!(needs(v1::UpdateSettings { notifications: Some(relay("https://push.example.com")), ..Default::default() }), Permission::Custody);
        assert_eq!(needs(v1::UpdateSettings { notification_change: Some(change(" ")), ..Default::default() }), Permission::Use);
        assert_eq!(needs(v1::UpdateSettings { notification_change: Some(change("https://push.example.com")), ..Default::default() }), Permission::Custody);
        let alerts = v1::NotificationSettingsChange { alerts: Some(false), ..Default::default() };
        assert_eq!(needs(v1::UpdateSettings { notification_change: Some(alerts), ..Default::default() }), Permission::Use);
        let filling = v1::OpenFillingWindow { kinds: [("map".to_owned(), true)].into_iter().collect() };
        assert_eq!(needs(v1::UpdateSettings { open_filling_window: Some(filling), ..Default::default() }), Permission::Use);
    }
}
