//! Who may do what only the person does: no agent, on any side, sees or
//! handles a pairing code, a connect code or the four digits; agents only
//! raise cards.
//!
//! **Person authority** comes from exactly two places:
//! - a paired device, over the private tunnel (its key lives on the device);
//! - Claktory's own Mac app on this computer, over the app's socket
//!   (`<home>/app.sock`), proven by its code signature: the socket's audit
//!   token names the very process, whose signature must be Claktory's
//!   Developer ID team, the app's exact identifier, the hardened runtime and
//!   no get-task-allow. A Dev Claktory (`--dev`, signed ad hoc) takes the
//!   Dev app pinned by its cdhash in `<home>/app-pins` instead.
//!
//! Nothing else carries it: no file, no terminal, no client_version, no
//! environment variable. Linux has no local person authority at all: the
//! person approves from a paired device.
//!
//! **Tool authority** is what agents' commands get: `factoryd status`,
//! `settings set`, and scripts, over the loopback port with the token in
//! `<home>/tool-token` (0600, bare hex), which every agent's command can
//! read. A tool connection reads the Workspace, with every code and the
//! digits left out (`strip_workspace`), and sends only what `tool_allowed`
//! names; everything else is refused with PERSON_ONLY before it's handled.

#[cfg_attr(not(target_os = "macos"), allow(unused_imports))]
use std::path::Path;
use std::path::PathBuf;

use factory_protocol::v1::{self, client_message::Body};
use sha2::{Digest, Sha256};

use crate::encoding::hex;
use crate::home::Home;

/// Who's on the other end of a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Authority {
    /// A paired device, or this computer's own app over its socket.
    Person,
    /// An agent's command or script, with the tool token.
    Tool,
    /// The Windows app, with this start's app token (`app-token` in the home,
    /// windows-constraints.md §9 and §14, position B): local and
    /// uncontained, so the same user's programs can read the token too.
    /// It may send what `local_may` allows, never the boundary set; its
    /// Workspace is stripped as a tool's. Nothing in its Hello upgrades it.
    LocalUncontained,
    /// The test person: an agent's command acting as the person on the dev
    /// Claktory of a QA build, with `<home>/qa-person-token`
    /// (`test_person`). It may send what `test_person_may` allows, never
    /// the boundary set; its Workspace is stripped as a tool's.
    TestPerson,
    /// A device of a person of this Claktory's organization, let in by its
    /// pass (`crate::org::members`): never the owner's device. It asks
    /// with its person's grants, and what only the person may do (`Class::
    /// Person`) needs a grant that names it; its Workspace is stripped as a
    /// tool's.
    Member,
}

/// The device id a tool connection is welcomed as: never a paired
/// device's, never this computer's app's (`remote::LOCAL_DEVICE`).
pub const TOOL_DEVICE: &str = "tool";

/// The tool token's file, in the home's root.
const TOOL_TOKEN: &str = "tool-token";

/// The app's socket, in the home's root.
pub(crate) const APP_SOCKET: &str = "app.sock";

/// The Dev app's pinned cdhashes (hex, one a line), read only by a Dev
/// Claktory (`--dev`): scripts/dev.sh writes the one it builds.
pub(crate) const APP_PINS: &str = "app-pins";

/// The real Mac app's identifier, and the Dev and debug builds'.
#[cfg(target_os = "macos")]
const APP: &str = "dev.factory.app";
#[cfg(target_os = "macos")]
const DEV_APPS: [&str; 2] = ["dev.factory.app.dev", "dev.factory.app.debug"];

/// The longest path a Unix socket's address holds, with its NUL: macOS's
/// sun_path is 104 bytes, Linux's 108.
const SOCKET_PATH_MOST: usize = 103;

/// What a tool connection may send (the allowlist): Hello, the settings
/// `factoryd settings set` changes, calling off a move, asking the person
/// to add a device (`factoryd pair`, answered with no code), and asking the
/// person's devices to approve a Claktory being set up, whose handler
/// checks it's being set up (`account::tools_may_authorize`): the messages
/// `class` says are Tool's. Nothing goes on it without a reason sent to
/// Fugo first.
pub fn tool_allowed(body: &Body) -> bool {
    class(body) == Class::Tool
}

/// Whether only the person may send `body`: everything off the tool
/// allowlist.
pub fn needs_person(body: &Body) -> bool {
    !tool_allowed(body)
}

/// UpdateSettings from a tool connection: only the fields `factoryd
/// settings set` takes (the person's name, this Claktory's name and color,
/// the default model and effort). A field added later is refused until
/// it's named here.
fn settings_allowed(update: &v1::UpdateSettings) -> bool {
    let kept = v1::UpdateSettings {
        user_name: update.user_name.clone(),
        name: update.name.clone(),
        color: update.color.clone(),
        default_model: update.default_model.clone(),
        default_effort: update.default_effort.clone(),
        ..Default::default()
    };
    kept == *update
}

/// The refusal a tool connection gets for anything off its allowlist.
pub(crate) fn person_only() -> (v1::ErrorCode, &'static str) {
    (
        v1::ErrorCode::PersonOnly,
        "Do this in the Claktory app, on this computer or on one of your devices. Commands in a terminal can't.",
    )
}

/// The refusal the Windows app's token gets for the boundary set
/// (`local_may`), with PERSON_ONLY's code: the person does it on a phone, a
/// tablet or a Mac.
pub(crate) fn not_on_windows() -> (v1::ErrorCode, &'static str) {
    (v1::ErrorCode::PersonOnly, "Claktory on Windows can't do this. Do it on your phone, tablet or Mac.")
}

/// What the test person's Welcome says it can't approve.
pub(crate) fn test_person_cannot_approve() -> &'static str {
    BOUNDARY
}

/// A tool connection's Workspace: the codes and digits it could carry left
/// out (a pipe's or a move's digits to compare, a provider sign-in's code),
/// and the no-code setup's requests waiting (an agent can't watch for one
/// to race it). A waiting device's digits go to no one
/// (`remote_view`).
pub(crate) fn strip_workspace(workspace: &mut v1::Workspace) {
    strip_workspace_for(workspace, Authority::Tool);
}

/// `strip_workspace` for a connection with `authority`: the Windows app's
/// (LocalUncontained) keeps a model provider's sign-in flow, since it may
/// sign in to one (StartLogin) and the flow only finishes a sign-in whose
/// tokens go to this Claktory; so does a device of the organization's. Any
/// other keeps only that a flow is under way: its address, code and
/// question would let someone finish it with their own provider account,
/// signing this Claktory in as them.
pub(crate) fn strip_workspace_for(workspace: &mut v1::Workspace, authority: Authority) {
    for pipe in &mut workspace.pipes {
        pipe.digits.clear();
    }
    if let Some(seen) = &mut workspace.r#move {
        seen.digits.clear();
    }
    // A person's own device: `login` reaches only those who may sign in to
    // a provider (`crate::grants::Sees`).
    if let Some(login) = &mut workspace.login
        && !matches!(authority, Authority::LocalUncontained | Authority::Member)
    {
        login.user_code.clear();
        login.url.clear();
        login.verification_url.clear();
        login.instructions.clear();
        login.prompt = None;
    }
    if let Some(account) = &mut workspace.account {
        account.authorizations_waiting.clear();
        account.page_approvals_waiting.clear();
    }
    if let Some(remote) = &mut workspace.remote {
        for device in &mut remote.pending_devices {
            device.number.clear();
        }
        if authority == Authority::LocalUncontained {
            remote.allow_notices.retain(|notice| !notice.dismissed_on_windows);
        }
    }
    // What the Windows app dismissed about a device leaves its Needs you
    // only: the person's other devices still have it (`remote::Dismisser`).
    if authority == Authority::LocalUncontained {
        let before = workspace.alerts.len();
        workspace.alerts.retain(|alert| !alert.read_on_windows);
        let gone = u32::try_from(before - workspace.alerts.len()).unwrap_or(u32::MAX);
        workspace.alerts_unread = workspace.alerts_unread.saturating_sub(gone);
    }
    // Only the person takes an answer back; the test person too.
    if authority != Authority::TestPerson {
        workspace.held_answers.clear();
    }
    // Which secrets hold the same value is the person's to see: an agent
    // could save a guess (`save_as`) and read whether one of theirs holds it.
    if authority != Authority::Person
        && let Some(vault) = &mut workspace.vault
    {
        for secret in &mut vault.secrets {
            secret.same_value_as.clear();
        }
    }
}

// ---- what each message needs (windows-constraints.md §14) ----

/// Who may send a message: each class may also send what the classes before
/// it may. Every ClientMessage has one (`class`), so a message added later
/// doesn't build until it's classified.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// An agent's command with the tool token may (`tool_allowed`).
    Tool,
    /// The Windows app's token too (local, uncontained: §9's position B):
    /// everything an ordinary session needs.
    Local,
    /// The Windows app's token signs in by typing the emailed code: to any
    /// account while this Claktory has never been signed in (§9's
    /// onboarding), and after that only to the account it was signed in to
    /// (`account::windows_app_may_sign_in_to`), which the sign-in checks
    /// before keeping it. Signing in again to the same account is how a
    /// Windows-only person opens the first-device window again.
    LocalSignIn,
    /// The Windows app's token too, with an alert on every device
    /// (`windows_app_did`): signing out and removing another device. They
    /// take nothing but the person's own devices' reach, so an agent
    /// driving the app gains nothing by them, and isn't silent.
    LocalAlerted,
    /// The Windows app's token unless it approves (or answers) a proposal
    /// whose grants change a pipe's settings, which only the person may.
    LocalUnlessPipeGrant,
    /// Approving a card: as the request the card stands for
    /// (`crate::card_actions::Underlying`), so the Windows app's token
    /// approves only what it could ask for itself. Dismissing or replying
    /// changes nothing, and is Local.
    LocalByCard,
    /// Only the person: a paired device, or Claktory's own Mac app. The
    /// boundary set (§9): devices, the tunnel, approving a computer's
    /// sign-in or a move, the account, the recovery key and codes, moves,
    /// pipes, direct messages and containment.
    Person,
}

/// What `body` needs (`Class`).
pub fn class(body: &Body) -> Class {
    match body {
        // Turning an agent's browser on is the person's alone: on Windows a
        // same-user agent could otherwise press it. Turning it off, and
        // every other change, is as any UpdateAgent.
        Body::UpdateAgent(update) if crate::errands::turns_browser_on(update) => Class::Person,
        // What Claktory does for an agent outside its containment is the
        // person's to give and to take back.
        Body::UpdateAgent(update) if crate::capabilities::is_change(update) => Class::Person,
        // So is giving an agent Docker.
        Body::UpdateAgent(update) if crate::extensions::docker::turns_on(update) => Class::Person,
        // Where agents run, and so where their secrets go, is the person's
        // alone (`crate::computers`).
        Body::CreateAgent(create) if !create.computer_id.is_empty() => Class::Person,
        Body::AddComputer(_)
        | Body::RemoveComputer(_)
        | Body::PlaceAgent(_)
        | Body::JoinComputerOverSsh(_)
        | Body::DecideComputerRequest(_)
        | Body::DecideOrgCreate(_) => Class::Person,
        Body::Hello(_)
        | Body::CancelMove(_)
        | Body::AccountAuthorize(_)
        | Body::RequestAddDevice(_)
        // An agent's command asks Claktory to run Homebrew for it: whose
        // command and what it may run are the broker's own checks.
        | Body::BrokerRun(_) => Class::Tool,
        Body::CreateProject(_)
        | Body::CreateAgent(_)
        | Body::UpdateAgent(_)
        | Body::SelectAgent(_)
        | Body::SendMessage(_)
        | Body::StopAgent(_)
        | Body::StartLogin(_)
        | Body::MoveAccount(_)
        | Body::UpdateAccount(_)
        | Body::AnswerLogin(_)
        | Body::CancelLogin(_)
        | Body::SignOut(_)
        | Body::DeleteAgent(_)
        | Body::DeleteProject(_)
        | Body::UpdateProject(_)
        | Body::SetLandHold(_)
        | Body::RestoreSettings(_)
        | Body::InstallUpdate(_)
        // Approving an agent's update request does what InstallUpdate does,
        // so it takes InstallUpdate's class.
        | Body::DecideUpdateRequest(_)
        // Approving an agent's request about a provider does what using a
        // reset, continuing on another provider, signing in or out (and,
        // with a vault key, giving a secret) does: all of this class.
        | Body::DecideProviderRequest(_)
        | Body::FocusProject(_)
        | Body::ExpandFolder(_)
        | Body::ShowAllFiles(_)
        | Body::OpenPanel(_)
        | Body::ArrangeAgent(_)
        | Body::RestoreArrangement(_)
        | Body::PreviewArrange(_)
        | Body::PreviewProjectFolder(_)
        | Body::SetProjectCollapsed(_)
        | Body::SetAgentCollapsed(_)
        | Body::RunCommand(_)
        | Body::CreateFolder(_)
        | Body::UpdateFolder(_)
        | Body::DeleteFolder(_)
        | Body::SetFolderCollapsed(_)
        | Body::SetHighlights(_)
        | Body::SetAttribution(_)
        | Body::SetShortcut(_)
        | Body::PaymentOpened(_)
        | Body::StopTask(_)
        | Body::PrioritizeTask(_)
        | Body::SetComputerHeavySlots(_)
        | Body::ChangeMonitor(_)
        | Body::EditMonitor(_)
        | Body::FetchApp(_)
        | Body::ListFolders(_)
        | Body::ClearBuildCache(_)
        | Body::ReadFile(_)
        | Body::SetLayout(_)
        | Body::CreateVault(_)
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
        | Body::ChangePassphrase(_)
        | Body::SetVaultLockedMode(_)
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
        | Body::SetZoom(_)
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
        | Body::ScreenOpened(_)
        | Body::SkipAccountSignIn(_)
        | Body::SetOnboarding(_)
        | Body::SelectPipe(_)
        | Body::LoadPipeMessages(_)
        | Body::DecideSecretApproval(_)
        | Body::InstallSpeechModel(_)
        | Body::RemoveSpeechModel(_)
        | Body::RetryVoiceMessage(_)
        | Body::DiscardVoiceMessage(_)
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
        | Body::DismissPipeStart(_)
        | Body::SetActive(_)
        | Body::RegisterNotifications(_)
        | Body::SendTestNotification(_)
        | Body::OpenAppView(_)
        | Body::AppViewAction(_)
        | Body::CloseAppView(_)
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
        | Body::CheckForUpdates(_)
        | Body::SetDiagnostics(_)
        | Body::SendDiagnostics(_)
        | Body::ListPipeReports(_)
        | Body::ReportReply(_)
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
        | Body::SetKeepAwake(_)
        | Body::SecretRequestDone(_)
        | Body::ListMonitors(_)
        | Body::ListMonitorHistory(_)
        | Body::GetChecklist(_)
        | Body::GetTeamChecklist(_)
        | Body::ViewPanel(_)
        | Body::ListTasks(_)
        | Body::CreatePipeGroup(_)
        | Body::RenamePipeGroup(_)
        | Body::DeletePipeGroup(_)
        | Body::SetPipeGroup(_)
        | Body::SetPipeGroupCollapsed(_)
        | Body::CreateProjectGroup(_)
        | Body::RenameProjectGroup(_)
        | Body::DeleteProjectGroup(_)
        | Body::SetProjectGroup(_)
        | Body::SetProjectGroupCollapsed(_)
        | Body::MoveProjectGroup(_)
        | Body::PaneOpened(_)
        | Body::ForkConversation(_)
        | Body::ListBranches(_)
        | Body::SwitchBranch(_)
        | Body::DeleteBranch(_)
        | Body::SetUsageAutoContinue(_)
        | Body::SetLidClosed(_)
        | Body::RefreshModels(_)
        | Body::AddModel(_)
        | Body::RestoreBackendService(_)
        | Body::HidePipeShare(_)
        | Body::StopEngine(_)
        | Body::SetFileCache(_)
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
        | Body::SetBrowserHours(_)
        | Body::ListTimeZones(_)
        | Body::SetFocusMode(_)
        | Body::SetFocusLayout(_)
        | Body::SetAnswerHold(_)
        | Body::UndoAnswer(_)
        | Body::DiffReviewFile(_)
        | Body::ResolveAgentPaths(_)
        | Body::WatchTranscript(_)
        | Body::DismissAllowNotice(_)
        | Body::SetSecretSites(_)
        | Body::SignOutAgentBrowserAccount(_)
        | Body::ProvidersShown(_)
        | Body::AppsShown(_)
        | Body::ReadAlerts(_)
        | Body::CheckProtectedPlaces(_)
        | Body::DismissProtectedPlace(_)
        | Body::PinAgent(_)
        | Body::UnpinAgent(_)
        | Body::DismissNotificationsOffer(_) => Class::Local,
        Body::AccountSignIn(_)
        | Body::AccountVerify(_)
        | Body::AccountResend(_)
        | Body::AccountSignInCancel(_) => Class::LocalSignIn,
        Body::AccountSignOut(_) | Body::UnpairDevice(_) => Class::LocalAlerted,
        Body::CreatePairing(_)
        | Body::WithdrawPairing(_)
        | Body::SetRemoteAccess(_)
        | Body::NewRecoveryKey(_)
        | Body::DeleteSealedCopy(_)
        | Body::SetAccountService(_)
        | Body::ShowRecoveryKey(_)
        | Body::ApproveDevice(_)
        | Body::DenyDevice(_)
        | Body::CancelPairing(_)
        | Body::ShowPairingCode(_)
        | Body::ConfirmDevice(_)
        | Body::CreatePipeInvite(_)
        | Body::ReadPipeInvite(_)
        | Body::AcceptPipeInvite(_)
        | Body::ApprovePipe(_)
        | Body::UpdatePipe(_)
        | Body::SetPipeState(_)
        | Body::SendPipeMessage(_)
        | Body::DecidePipeMessage(_)
        | Body::AddPipeLiaison(_)
        | Body::StartMove(_)
        | Body::ConfirmMove(_)
        | Body::FreezeMove(_)
        | Body::DeleteMovedCopy(_)
        | Body::CheckRecoveryKey(_)
        | Body::ConfirmRecoveryKey(_)
        | Body::DmLeafOffer(_)
        | Body::DmEnrollLeaf(_)
        | Body::AcceptPipeIdentity(_)
        | Body::SetPipeForward(_)
        | Body::SetReportReader(_)
        | Body::DecidePipeReports(_)
        | Body::SetSpendCap(_)
        | Body::SaveReportType(_)
        | Body::DeleteReportType(_)
        | Body::SharePipeWebsite(_)
        | Body::StopPipeShare(_)
        | Body::OpenPipeShare(_)
        | Body::CheckPipeSharePort(_)
        | Body::DmSend(_)
        | Body::DmFollow(_)
        | Body::DmAck(_)
        | Body::DmRoutes(_)
        | Body::SetAgentContained(_)
        | Body::VouchDevice(_)
        | Body::ShowRecoveryCodes(_)
        | Body::KeepRecoveryCodes(_)
        | Body::UnpairAccountKey(_)
        | Body::ProveAllowedDevice(_)
        | Body::SetPipeShareExpiry(_)
        | Body::PublishRecoveryKey(_)
        | Body::UseRecoveryKey(_)
        | Body::WatchAgentTab(_)
        | Body::AgentTabFrameAck(_)
        | Body::AgentTabInput(_)
        | Body::SetCommandContainment(_) => Class::Person,
        | Body::SetUpMacBrowser(_)
        | Body::CancelMacBrowserSetup(_)
        | Body::RemoveMacBrowser(_)
        | Body::TestMacBrowserAgain(_)
        | Body::DismissMacBrowserOffer(_)
        | Body::ListDeviceActivity(_) => Class::Person,
        Body::UpdateSettings(update) => {
            if settings_allowed(update) {
                Class::Tool
            } else {
                Class::Local
            }
        }
        // A device's own signed request to another Claktory: only a
        // device, through the tunnel, has a key to sign it with.
        Body::LinkRequest(_) | Body::LinkFollow(_) | Body::LinkUnfollow(_) => Class::Person,
        // An admin's answer on the org Claktory, from their own device.
        Body::DecideOrgRequest(_) => Class::Person,
        Body::DecideProposal(_) => Class::LocalUnlessPipeGrant,
        Body::AnswerAsk(_) => Class::LocalByCard,
    }
}

/// Whether the Windows app's token may send `body` (`Class`), for this
/// Claktory as it is now.
pub(crate) fn local_may(factory: &crate::Factory, body: &Body) -> bool {
    match class(body) {
        Class::Tool | Class::Local | Class::LocalSignIn | Class::LocalAlerted => true,
        Class::LocalUnlessPipeGrant => match body {
            Body::DecideProposal(decision) if decision.approve || decision.reply => {
                // One that isn't a proposal is refused by its handler.
                decision.proposal_id.trim().parse().map_or(true, |number| !crate::proposal_grants::widens_a_pipe(&factory.store.db(), number))
            }
            _ => true,
        },
        Class::LocalByCard => match body {
            Body::AnswerAsk(answer) => crate::extensions::ask::approving(factory, answer).iter().all(|card| local_may_approve(card, |body| local_may(factory, body))),
            _ => true,
        },
        Class::Person => false,
    }
}

/// Whether the Windows app's token may approve a card that makes this,
/// given whether it may send a request (`may`).
fn local_may_approve(card: &crate::card_actions::Approves, may: impl Fn(&Body) -> bool) -> bool {
    use crate::card_actions::{Approves, Underlying};
    match card {
        Approves::Answer | Approves::Card(Underlying::Here(_)) => true,
        Approves::Card(Underlying::Request(body)) => !matches!(**body, Body::AnswerAsk(_)) && may(body),
        Approves::Card(Underlying::Person) | Approves::Unreadable => false,
    }
}

/// Tells the person, on every device, what the Windows app did of
/// `Class::LocalAlerted`: an alert in Needs you saying `what`, which names
/// this Claktory, since it's read on other devices too.
pub(crate) fn windows_app_did(factory: &crate::Factory, what: &str) {
    let config = factory.lock().config.clone();
    let settings = crate::notify::settings(factory);
    let note = crate::notify::Note::new(v1::NotifyKind::Alert, "host".to_owned(), config.claktory_name());
    let (_, delivered) = crate::notify::alert(factory, &config, &settings, note, what, "");
    tracing::info!(?delivered, what, "told the person what the Windows app did");
}

/// Why the test person can't send something.
const BOUNDARY: &str = "A test person can't do this: devices, codes, the account, moves, pipes and direct messages are the person's alone.";
const SECRETS: &str = "A test person can't release, show or grant secrets.";
const ADD_SECRETS: &str = "A test person can't add secrets to this Claktory: try the vault in a QA sandbox.";
const HANDOFFS: &str = "A test person can't take a browser handoff or sign the browser out of a site.";
const COMMANDS: &str = "A test person can't run commands on this computer.";
const PIPES: &str = "A test person can't approve a change to a pipe.";
const PLANS: &str = "A test person can't change how Claktory uses your plans.";
const BROWSER_CONTROL: &str = "A test person can't stand in for the app's browser control.";
const SIGN_INS: &str = "A test person can't change your model sign-ins.";
const PROVIDERS: &str = "A test person can't approve an agent's request about your model providers.";
const OFF_THE_COMPUTER: &str = "A test person can't send anything off this computer.";
const THE_COMPUTER: &str = "A test person can't change how this computer runs Claktory.";
const BROWSER_HOURS: &str = "A test person can't change browser hours.";

/// What the test person may send, by the message alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TestPersonRule {
    May,
    Refused(&'static str),
    /// As the Windows app's token: not a proposal that widens a pipe.
    UnlessPipeGrant,
    /// Approving or answering a card: by what the card does.
    ByCard,
}

/// `TestPersonRule` for `body`: what the Windows app's token may send
/// (`local_may`), the ordinary session, less what releases a secret, takes
/// a browser handoff, runs a command as the person or spends their plans.
/// Anything only the person sends (`Class::Person`), including messages
/// added later, is refused.
fn test_person_rule(body: &Body) -> TestPersonRule {
    use TestPersonRule::{ByCard, May, Refused, UnlessPipeGrant};
    match class(body) {
        Class::Person | Class::LocalSignIn | Class::LocalAlerted => return Refused(BOUNDARY),
        Class::LocalUnlessPipeGrant => return UnlessPipeGrant,
        Class::Tool | Class::Local | Class::LocalByCard => {}
    }
    match body {
        Body::RevealSecret(_)
        | Body::GrantSecret(_)
        | Body::SetSecretSites(_)
        | Body::SetSecretAskEachTime(_)
        | Body::SetAppSecret(_)
        | Body::DecideSecretApproval(_) => Refused(SECRETS),
        Body::DecideSecretRequest(decision) if decision.approve => Refused(SECRETS),
        Body::CreateSecret(_) | Body::ImportEnv(_) | Body::DeriveSecret(_) | Body::StartConnect(_) | Body::FinishConnect(_) => {
            Refused(ADD_SECRETS)
        }
        Body::SignOutAgentBrowserAccount(_) | Body::PaymentOpened(_) => Refused(HANDOFFS),
        Body::BrowserCapability(_) | Body::BrowserGrant(_) | Body::BrowserResult(_) | Body::BrowserHeartbeat(_) | Body::BrowserStop(_) => {
            Refused(BROWSER_CONTROL)
        }
        Body::UseUsageReset(_) | Body::SetUsageAutoContinue(_) => Refused(PLANS),
        Body::DecideProviderRequest(decision) if decision.approve && !decision.reply => Refused(PROVIDERS),
        Body::StartLogin(_)
        | Body::AnswerLogin(_)
        | Body::CancelLogin(_)
        | Body::SignOut(_)
        | Body::MoveAccount(_)
        | Body::UpdateAccount(_) => Refused(SIGN_INS),
        Body::ReportReply(_) | Body::SendDiagnostics(_) | Body::RegisterNotifications(_) => Refused(OFF_THE_COMPUTER),
        Body::DismissAllowNotice(_) => Refused(BOUNDARY),
        Body::SetBrowserHours(_) => Refused(BROWSER_HOURS),
        Body::SetKeepAwake(_) | Body::SetLidClosed(_) | Body::StopEngine(_) | Body::RestoreBackendService(_) => Refused(THE_COMPUTER),
        Body::AnswerAsk(answer) if !answer.dismiss && !answer.reply && !answer.resolve => ByCard,
        _ => May,
    }
}

/// Whether the test person may approve a card that makes this: what it may
/// send itself of the request it stands for.
fn test_person_may_approve(card: &crate::card_actions::Approves) -> Result<(), &'static str> {
    use crate::card_actions::{Approves, Here, Underlying};
    match card {
        Approves::Answer => Ok(()),
        Approves::Card(Underlying::Request(body)) if !matches!(**body, Body::AnswerAsk(_)) => match test_person_rule(body) {
            TestPersonRule::May => Ok(()),
            TestPersonRule::Refused(why) => Err(why),
            TestPersonRule::UnlessPipeGrant | TestPersonRule::ByCard => Err(BOUNDARY),
        },
        Approves::Card(Underlying::Here(Here::Command)) => Err(COMMANDS),
        Approves::Card(Underlying::Here(Here::Handoff)) => Err(HANDOFFS),
        Approves::Card(Underlying::Request(_) | Underlying::Person) | Approves::Unreadable => Err(BOUNDARY),
    }
}

/// Whether the test person may approve a proposal that has Rivet use
/// `tool` once: an app's access or its removal, and nothing else.
fn test_person_may_grant(tool: &str) -> Result<(), &'static str> {
    match tool {
        crate::apps::access::SET_TOOL | crate::card_actions::UNINSTALL_TOOL => Ok(()),
        crate::card_actions::AUTO_CONTINUE_TOOL => Err(PLANS),
        _ => Err(PIPES),
    }
}

/// Whether the test person (`Authority::TestPerson`) may send `body`, for
/// this Claktory as it is now; why not, in a sentence, when it may not.
/// Nothing, once the Claktory holds something real (`nothing_real`), even
/// on a connection let in before.
pub(crate) async fn test_person_may(factory: &std::sync::Arc<crate::Factory>, body: &Body) -> Result<(), &'static str> {
    nothing_real(factory.home.root())?;
    match test_person_rule(body) {
        TestPersonRule::May => Ok(()),
        TestPersonRule::Refused(why) => Err(why),
        TestPersonRule::UnlessPipeGrant => match body {
            Body::DecideProposal(decision) if decision.approve || decision.reply => {
                let Ok(number) = decision.proposal_id.trim().parse::<i64>() else { return Ok(()) };
                let tools = crate::proposal_grants::tools_asked(&factory.store.db(), number).ok_or(PIPES)?;
                tools.iter().try_for_each(|tool| test_person_may_grant(tool))
            }
            _ => Ok(()),
        },
        TestPersonRule::ByCard => match body {
            Body::AnswerAsk(answer) => crate::extensions::ask::approving(factory, answer).iter().try_for_each(test_person_may_approve),
            _ => Ok(()),
        },
    }
}

/// Tests: `test_person_may`.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub async fn test_person_may_for_tests(factory: &std::sync::Arc<crate::Factory>, body: &Body) -> Result<(), &'static str> {
    test_person_may(factory, body).await
}

/// Tests: `local_may`.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn local_may_for_tests(factory: &crate::Factory, body: &Body) -> bool {
    local_may(factory, body)
}

// ---- the tool token ----

fn tool_token_path(home: &Home) -> PathBuf {
    home.root().join(TOOL_TOKEN)
}

fn well_formed(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Writes `<home>/tool-token` unless a well-formed one is there: agents'
/// commands read it, so it stays the same across restarts.
pub(crate) fn prepare_tool_token(home: &Home) -> std::io::Result<()> {
    let path = tool_token_path(home);
    let kept = std::fs::read_to_string(&path).unwrap_or_default();
    if well_formed(kept.trim()) {
        return Ok(());
    }
    let mut token = [0_u8; 32];
    getrandom::fill(&mut token).map_err(std::io::Error::other)?;
    crate::remote::write_private(&path, format!("{}\n", hex(&token)).as_bytes())
}

/// Gives the tool token a new value, in a new file (turning
/// containment on): a hard link made to it before keeps only the old one,
/// which opens nothing any more. It applies at the next Hello, so a command
/// still running with the old token can't connect again.
pub(crate) fn rotate_tool_token(home: &Home) -> std::io::Result<()> {
    let mut token = [0_u8; 32];
    getrandom::fill(&mut token).map_err(std::io::Error::other)?;
    crate::remote::write_private(&tool_token_path(home), format!("{}\n", hex(&token)).as_bytes())
}

/// Whether `token` is this home's tool token, compared in full.
pub(crate) fn is_tool_token(home: &Home, token: &str) -> bool {
    let kept = std::fs::read_to_string(tool_token_path(home)).unwrap_or_default();
    let kept = kept.trim();
    well_formed(kept) && same(kept, token)
}

/// Compares two tokens by their hashes, in full whatever matches.
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (Sha256::digest(a.as_bytes()), Sha256::digest(b.as_bytes()));
    a.iter().zip(b.iter()).fold(0, |diff, (a, b)| diff | (a ^ b)) == 0
}

/// What `factoryd`'s commands connect with: the tool token, if there's one.
pub(crate) fn read_tool_token(home: &Home) -> Option<String> {
    let token = std::fs::read_to_string(tool_token_path(home)).ok()?;
    Some(token.trim().to_owned()).filter(|token| well_formed(token))
}

// ---- tests' and QA's person token ----

#[cfg(all(feature = "test-hooks", not(debug_assertions)))]
compile_error!("The test-hooks feature is for QA builds only (the tests): a release build never carries it.");

#[cfg(all(feature = "qa-person", not(debug_assertions)))]
compile_error!("The qa-person feature is for QA builds only: a release build never carries it.");

/// A new token: 32 random bytes, in hex.
#[cfg(any(feature = "test-hooks", feature = "qa-person"))]
fn new_token() -> String {
    let mut token = [0_u8; 32];
    getrandom::fill(&mut token).expect("random numbers");
    hex(&token)
}

/// The person tokens of this process's Claktories, by home (tests only):
/// each lets a client in on the loopback port as this computer's app.
#[cfg(feature = "test-hooks")]
fn person_tokens() -> std::sync::MutexGuard<'static, std::collections::HashMap<PathBuf, String>> {
    static TOKENS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<PathBuf, String>>> =
        std::sync::LazyLock::new(Default::default);
    TOKENS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(feature = "test-hooks")]
fn person_token(home: &Path) -> String {
    person_tokens().entry(home.to_owned()).or_insert_with(new_token).clone()
}

/// Tests: the token that lets a client in on the loopback port as this
/// computer's app (Person) at the Claktory whose home is `home`, in this
/// process; or, for a backend the test runs as a process of its own, the
/// one it was given in FACTORY_TEST_PERSON_TOKEN.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn person_token_for_test(home: &Path) -> String {
    person_token(home)
}

/// Where a QA build keeps the QA person's token, in the home's root.
#[cfg(feature = "qa-person")]
const QA_PERSON_TOKEN: &str = "qa-person-token";

/// What the QA person's token stands for, by which Claktory this is
/// (`qa_person_here`).
#[cfg(any(test, feature = "qa-person"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QaPerson {
    /// A claktory-qa sandbox, which holds nothing real: the person.
    Sandbox,
    /// The dev Claktory: the test person (`Authority::TestPerson`).
    Dev,
}

/// The QA person's tokens of this process's Claktories, by home, with what
/// each stands for: only those `init_qa_person` let have one.
#[cfg(feature = "qa-person")]
fn qa_tokens() -> std::sync::MutexGuard<'static, std::collections::HashMap<PathBuf, (String, QaPerson)>> {
    static TOKENS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<PathBuf, (String, QaPerson)>>> =
        std::sync::LazyLock::new(Default::default);
    TOKENS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether `token` is the QA person's token at `home`, standing for `role`.
#[cfg(feature = "qa-person")]
fn is_qa_token(home: &Path, role: QaPerson, token: &str) -> bool {
    !token.is_empty() && qa_tokens().get(home).is_some_and(|(kept, kept_role)| *kept_role == role && same(kept, token))
}

/// QA builds, once the home is ready: the QA person's token, in
/// `<home>/qa-person-token` (kept across restarts, as the tool token), where
/// claktory-qa's driver reads it, on a QA sandbox or the dev Claktory alone
/// (`qa_person_here`). Anywhere else there's none, and one left there is
/// deleted.
#[cfg(feature = "qa-person")]
pub fn init_qa_person(home: &Home, port: u16) {
    let path = home.root().join(QA_PERSON_TOKEN);
    let (real, dev) = crate::home::account_instance_roots();
    let role = match qa_person_here(home.root(), port, real.as_deref(), dev.as_deref()) {
        Ok(role) => role,
        Err(why) => {
            tracing::warn!(why, "no QA person on this Claktory");
            qa_tokens().remove(home.root());
            if let Err(error) = std::fs::remove_file(&path)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                tracing::error!(%error, "could not delete a QA person's token left here");
            }
            return;
        }
    };
    let kept = std::fs::read_to_string(&path).unwrap_or_default();
    let token = if well_formed(kept.trim()) {
        kept.trim().to_owned()
    } else {
        let token = new_token();
        if let Err(error) = crate::remote::write_private(&path, format!("{token}\n").as_bytes()) {
            tracing::error!(%error, "could not write the QA person's token");
            return;
        }
        token
    };
    tracing::info!(?role, "the QA person's token is ready");
    qa_tokens().insert(home.root().to_owned(), (token, role));
}

/// What the QA person may be at `home`, served on `port`, given the real
/// Claktory's folder and the dev one's: the person in a claktory-qa
/// sandbox, the test person in the dev Claktory, and nothing, with why, in
/// the real Claktory (its folder, its port or its key) or anywhere else.
#[cfg(any(test, feature = "qa-person"))]
fn qa_person_here(home: &Path, port: u16, real: Option<&Path>, dev: Option<&Path>) -> Result<QaPerson, &'static str> {
    let canonical = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let home = canonical(home);
    if real.is_some_and(|real| canonical(real) == home) {
        return Err("this is the real Claktory's folder");
    }
    if port == crate::home::PORT {
        return Err("this is the real Claktory's port");
    }
    if let Some(real) = real
        && !another_key(&home, real)
    {
        return Err("this Claktory may have the real Claktory's key");
    }
    if dev.is_some_and(|dev| canonical(dev) == home) {
        return Ok(QaPerson::Dev);
    }
    if in_sandbox(&home) {
        return Ok(QaPerson::Sandbox);
    }
    Err("this is neither the dev Claktory nor a QA sandbox")
}

/// Whether `home`'s tunnel key (`remote/iroh.key`) is known to differ from
/// the real Claktory's at `real`: true when the real one has none, or when
/// this process may not read it (a Claktory started from a contained
/// command) and `home`'s is a file of its own, neither a link nor a second
/// name of another (no contained command can copy the real one, nor give it
/// a name it may read); false when `home`'s can't be read, since a copy of
/// the real Claktory's folder is the real Claktory wherever it is.
#[cfg(any(test, feature = "qa-person"))]
fn another_key(home: &Path, real: &Path) -> bool {
    let key = |root: &Path| std::fs::read_to_string(root.join("remote/iroh.key")).map(|key| key.trim().to_owned());
    match (key(home), key(real)) {
        (_, Err(error)) if error.kind() == std::io::ErrorKind::NotFound => true,
        (Ok(ours), Err(error)) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            !ours.is_empty() && only_name(&home.join("remote/iroh.key"))
        }
        (Ok(ours), Ok(real)) => !ours.is_empty() && !same(&ours, &real),
        _ => false,
    }
}

/// Whether `path` is a file with no other name: not a link, nor one of
/// several hard links to the same file.
#[cfg(any(test, feature = "qa-person"))]
fn only_name(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .and_then(|file| file.metadata())
            .is_ok_and(|meta| meta.is_file() && meta.nlink() == 1)
    }
    #[cfg(not(unix))]
    {
        std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
    }
}

/// Whether `home` is a claktory-qa sandbox's: `sandboxes/<name>/home`,
/// beside the sandbox's `sandbox.json`.
#[cfg(any(test, feature = "qa-person"))]
fn in_sandbox(home: &Path) -> bool {
    let Some(sandbox) = home.parent() else { return false };
    home.file_name() == Some("home".as_ref())
        && sandbox.join("sandbox.json").is_file()
        && sandbox.parent().and_then(Path::file_name) == Some("sandboxes".as_ref())
}

/// Whether `token` lets a client in as the person on the loopback port:
/// never, except in test builds, and in QA builds in a claktory-qa sandbox.
pub(crate) fn is_person_token(home: &Home, token: &str) -> bool {
    if token.is_empty() {
        return false;
    }
    #[cfg(feature = "test-hooks")]
    {
        if same(&person_token(home.root()), token) {
            return true;
        }
        if let Ok(given) = std::env::var("FACTORY_TEST_PERSON_TOKEN")
            && !given.is_empty()
            && same(&given, token)
        {
            return true;
        }
    }
    #[cfg(feature = "qa-person")]
    if is_qa_token(home.root(), QaPerson::Sandbox, token) {
        return true;
    }
    let _ = home;
    false
}

// ---- the test person ----

/// The device id the test person is welcomed as.
pub const TEST_PERSON_DEVICE: &str = "test-person";

/// Who the test person's messages are from, as agents and the person read it.
pub(crate) const TEST_PERSON_NAME: &str = "Test person (an agent's command)";

/// Why the test person is turned away while the dev Claktory's vault holds
/// secrets.
pub const VAULT_HOLDS_SECRETS: &str = "This Claktory's vault has secrets of yours; a test person can't act here until they're gone.";

/// Why the test person is turned away while the dev Claktory's browser
/// keeps a sign-in to a real site.
pub const REAL_SIGN_IN: &str = "This Claktory has a real sign-in in its browser; a test person can't act here until it's forgotten.";

/// Why the test person is turned away while this Claktory can reach the
/// person's own Claktory's keys or settings.
pub const REAL_CLAKTORY_REACHABLE: &str = "This Claktory can read your own Claktory's keys or change its settings, so a test person can't act here. Start it from an agent's command while your Claktory contains them.";

/// Whether `token` is the test person's, on the dev Claktory of a QA build:
/// None when it isn't; else whether it's let in, or why not while this
/// Claktory holds something real of the person's (`nothing_real`).
pub(crate) fn test_person(home: &Home, token: &str) -> Option<Result<(), &'static str>> {
    #[cfg(feature = "qa-person")]
    if is_qa_token(home.root(), QaPerson::Dev, token) {
        return Some(nothing_real(home.root()));
    }
    #[cfg(feature = "test-hooks")]
    if test_person_tokens().get(home.root()).is_some_and(|kept| same(kept, token)) {
        return Some(nothing_real(home.root()));
    }
    let _ = (home, token);
    None
}

#[cfg(feature = "test-hooks")]
fn test_person_tokens() -> std::sync::MutexGuard<'static, std::collections::HashMap<PathBuf, String>> {
    static TOKENS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<PathBuf, String>>> =
        std::sync::LazyLock::new(Default::default);
    TOKENS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Tests: `token`, said in a Hello to the Claktory whose home is `home`, is
/// the test person's, as the QA person's is on the dev Claktory of a QA
/// build.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn set_test_person_token_for_test(home: &Path, token: &str) {
    test_person_tokens().insert(home.to_owned(), token.to_owned());
}

/// Whether the Claktory at `home` holds nothing real of the person's that
/// the test person could reach through its agents: no secret in its vault
/// and no sign-in to a real site kept by its browser. Model sign-ins don't
/// count: agents can't read them, and they're how its agents run. Nor can
/// this Claktory reach the person's own (`sandbox::others_reached`): what
/// it reads or writes for the test person, it would read or write there.
pub fn nothing_real(home: &Path) -> Result<(), &'static str> {
    if crate::sandbox::others_reached(&Home::new(home.to_owned())).is_some() {
        return Err(REAL_CLAKTORY_REACHABLE);
    }
    if vault_holds_secrets(home) {
        return Err(VAULT_HOLDS_SECRETS);
    }
    if crate::browser_host::kept_sites(home).iter().any(|site| !test_site(site)) {
        return Err(REAL_SIGN_IN);
    }
    Ok(())
}

/// Whether the vault at `home` holds a secret, or an identity provider's
/// account its browser signed in with; one that can't be read counts as
/// holding them.
fn vault_holds_secrets(home: &Path) -> bool {
    let path = home.join("vault/vault.db");
    if !path.exists() {
        return false;
    }
    let Ok(db) = rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else { return true };
    let count = |table: &str| db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get::<_, i64>(0));
    !matches!((count("secrets"), count("browser_accounts")), (Ok(0), Ok(0)))
}

/// Whether `origin` ("https://shop.test:8443", or a cookie's domain such as
/// ".shop.test") is a test site's: this
/// computer, or a .test or .localhost name. Never claktory.com: a sign-in
/// kept there may be the person's own account.
fn test_site(origin: &str) -> bool {
    let rest = origin.split_once("://").map_or(origin, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if !host.ends_with(':') && port.bytes().all(|byte| byte.is_ascii_digit()) => host,
        _ => authority,
    };
    let host = host.trim_matches('.').to_ascii_lowercase();
    matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]") || host.ends_with(".localhost") || host.ends_with(".test")
}

// ---- the app's socket ----

/// Where the Mac app's socket is: `<home>/app.sock`, or, when that path is
/// too long for a socket's address, `claktory-<hash of the home>/app.sock`
/// in this user's temporary folder (on macOS, confstr's
/// _CS_DARWIN_USER_TEMP_DIR, as NSTemporaryDirectory() gives it to the
/// app), in a folder only this user can open.
pub fn app_socket_path(factory: &crate::Factory) -> PathBuf {
    socket_path(&factory.home)
}

pub fn socket_path(home: &Home) -> PathBuf {
    let path = home.root().join(APP_SOCKET);
    if path.as_os_str().len() <= SOCKET_PATH_MOST {
        return path;
    }
    let hash = hex(&Sha256::digest(home.root().as_os_str().as_encoded_bytes()));
    user_temp().join(format!("claktory-{}", &hash[..16])).join(APP_SOCKET)
}

/// This user's own temporary folder.
pub(crate) fn user_temp() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        let mut buffer = vec![0_u8; 1024];
        let len = unsafe { libc::confstr(libc::_CS_DARWIN_USER_TEMP_DIR, buffer.as_mut_ptr().cast(), buffer.len()) };
        if len > 1 && len <= buffer.len() {
            buffer.truncate(len - 1);
            return PathBuf::from(String::from_utf8_lossy(&buffer).into_owned());
        }
    }
    std::env::temp_dir()
}

/// Whether this Claktory is a Dev one (`--dev`), which takes the Dev app
/// pinned by its cdhash: main sets it before serving.
static DEV: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Says this is a Dev Claktory (`factoryd --dev`).
pub fn set_dev(dev: bool) {
    DEV.store(dev, std::sync::atomic::Ordering::Relaxed);
}

/// What a program on the app's socket that isn't Claktory's own app is
/// told, for a person to read: what to do, never the signature's details
/// (those are logged).
pub(crate) fn not_the_app() -> &'static str {
    if DEV.load(std::sync::atomic::Ordering::Relaxed) {
        "Only the Claktory Dev build scripts/dev.sh made can connect to this Claktory. Run scripts/dev.sh app to let this build in."
    } else {
        "Only Claktory's own app on this Mac can connect to it. Install Claktory again from claktory.com."
    }
}

/// The app's socket, listening (macOS only: elsewhere there's no app on
/// this computer to give person authority to).
pub(crate) struct AppSocket {
    #[cfg(target_os = "macos")]
    listener: tokio::net::UnixListener,
    #[cfg(target_os = "macos")]
    home: Home,
    /// The socket file it listens at, by its device and inode, to notice
    /// it removed or replaced (`replaced`).
    #[cfg(target_os = "macos")]
    bound: (u64, u64),
}

/// Sockets opened before their Claktory serves, by home (`open`).
fn opened() -> std::sync::MutexGuard<'static, std::collections::HashMap<PathBuf, AppSocket>> {
    static OPENED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<PathBuf, AppSocket>>> =
        std::sync::LazyLock::new(Default::default);
    OPENED.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Opens the app's socket as the Claktory at `home` opens, so the app finds
/// it there from the moment it's started; `take` serves it.
pub(crate) fn open(home: &Home) {
    if let Some(socket) = AppSocket::bind(home) {
        opened().insert(home.root().to_owned(), socket);
    }
}

impl AppSocket {
    /// The socket `open` opened for `home`, or one opened now.
    pub(crate) fn take(home: &Home) -> Option<AppSocket> {
        let opened = opened().remove(home.root());
        opened.or_else(|| AppSocket::bind(home))
    }

    /// Listens at `socket_path(home)`, replacing a socket an earlier run
    /// left (never anything else there). None where there's no app, or when
    /// it can't.
    fn bind(home: &Home) -> Option<AppSocket> {
        #[cfg(target_os = "macos")]
        {
            let path = socket_path(home);
            match listen(&path) {
                Ok((listener, bound)) => return Some(AppSocket { listener, home: home.clone(), bound }),
                Err(error) => tracing::error!(%error, path = %path.display(), "could not open the app's socket"),
            }
        }
        let _ = home;
        None
    }

    /// Why the file at the socket's path is no longer the one it listens
    /// at, if it isn't: removed, or replaced by another (any program running
    /// as this user can, while agents' commands aren't sandboxed), so the
    /// app's next connection would reach whatever took its place.
    pub(crate) fn replaced(&self) -> Option<&'static str> {
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::MetadataExt;
            match std::fs::symlink_metadata(socket_path(&self.home)) {
                Ok(meta) if (meta.dev(), meta.ino()) == self.bound => None,
                Ok(_) => Some("replaced"),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some("removed"),
                Err(error) => {
                    tracing::debug!(%error, "could not look at the app's socket");
                    None
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        None
    }

    /// Listens at the socket's path again, over a socket that took its
    /// place (never anything else). Whether it could.
    pub(crate) fn rebind(&mut self) -> bool {
        #[cfg(target_os = "macos")]
        {
            let path = socket_path(&self.home);
            match listen(&path) {
                Ok((listener, bound)) => {
                    self.listener = listener;
                    self.bound = bound;
                    return true;
                }
                Err(error) => tracing::error!(%error, path = %path.display(), "could not open the app's socket again"),
            }
        }
        false
    }

    /// The next client, and whether it's Claktory's own app: Ok, or why
    /// not. It's told at its Hello.
    pub(crate) async fn accept(&self) -> Option<(AppStream, Result<(), String>)> {
        #[cfg(target_os = "macos")]
        {
            let (stream, _) = match self.listener.accept().await {
                Ok(accepted) => accepted,
                Err(error) => {
                    tracing::warn!(%error, "the app's socket couldn't accept");
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    return None;
                }
            };
            let checked = check_app(&stream, &self.home);
            if let Err(why) = &checked {
                tracing::warn!(why, "turned away a program on the app's socket that isn't Claktory's app");
            }
            Some((stream, checked))
        }
        #[cfg(not(target_os = "macos"))]
        {
            std::future::pending::<()>().await;
            None
        }
    }
}

/// A client on the app's socket: a Unix socket's; on Windows, where the
/// app comes on the loopback port with its token instead, none ever is.
#[cfg(unix)]
pub(crate) type AppStream = tokio::net::UnixStream;
#[cfg(windows)]
pub(crate) type AppStream = tokio::io::DuplexStream;

#[cfg(target_os = "macos")]
fn listen(path: &Path) -> std::io::Result<(tokio::net::UnixListener, (u64, u64))> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    let folder = path.parent().ok_or_else(|| std::io::Error::other("no folder"))?;
    crate::remote::private_dir(folder)?;
    // Never followed: the folder is this user's alone and not a link.
    let meta = std::fs::symlink_metadata(folder)?;
    let uid = unsafe { libc::getuid() };
    if !meta.is_dir() || meta.uid() != uid || meta.permissions().mode() & 0o077 != 0 {
        return Err(std::io::Error::other(format!("{} isn't a folder only this user can open", folder.display())));
    }
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => std::fs::remove_file(path)?,
        Ok(_) => return Err(std::io::Error::other(format!("{} is there and isn't a socket", path.display()))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = tokio::net::UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    let meta = std::fs::symlink_metadata(path)?;
    Ok((listener, (meta.dev(), meta.ino())))
}

/// Whether the process on the other end of `stream` is Claktory's own app.
#[cfg(target_os = "macos")]
fn check_app(stream: &tokio::net::UnixStream, home: &Home) -> Result<(), String> {
    use claktory_browser_host::peer;
    let dev = DEV.load(std::sync::atomic::Ordering::Relaxed);
    let requirement = requirement(dev, home)?;
    let signature = peer::check(stream, &requirement)?;
    // A real Claktory's app is notarized: the hardened runtime, always.
    if !dev && !signature.runtime {
        return Err(format!("{} isn't signed with the hardened runtime", signature.identifier));
    }
    Ok(())
}

/// The code requirement the app must meet. A real Claktory: Developer ID,
/// this backend's own team, the app's identifier, no get-task-allow; a
/// backend that isn't signed with a team has none, and nobody is let in
/// (the person uses a paired device). A Dev Claktory: the Dev app, pinned
/// by cdhash.
#[cfg(target_os = "macos")]
fn requirement(dev: bool, home: &Home) -> Result<String, String> {
    use claktory_browser_host::peer;
    if dev {
        let pins = std::fs::read_to_string(home.root().join(APP_PINS)).unwrap_or_default();
        let pins: Vec<String> = pins
            .lines()
            .map(str::trim)
            .filter(|pin| !pin.is_empty() && pin.len() <= 128 && pin.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .map(|pin| format!("cdhash H\"{}\"", pin.to_ascii_lowercase()))
            .collect();
        if pins.is_empty() {
            return Err(format!(
                "no Dev app is pinned in {}: scripts/dev.sh app pins the one it builds",
                home.root().join(APP_PINS).display()
            ));
        }
        let apps: Vec<String> =
            DEV_APPS.iter().map(|app| peer::quoted(app).map(|app| format!("identifier {app}"))).collect::<Result<_, _>>()?;
        return Ok(format!("({}) and ({})", apps.join(" or "), pins.join(" or ")));
    }
    let own = peer::own()?;
    let Some(team) = own.team.filter(|_| !own.adhoc) else {
        return Err("this Claktory isn't signed with a Developer ID, so no app on this Mac can act as you: use a paired device".into());
    };
    Ok(format!(
        "anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = {} and identifier {} and !(entitlement[\"com.apple.security.get-task-allow\"] exists)",
        peer::quoted(&team)?,
        peer::quoted(APP)?
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Windows app and an organization's device see a model provider's
    /// sign-in flow, a tool and the test person only that it's under way;
    /// none sees the rest.
    #[test]
    fn only_the_windows_app_and_an_organizations_device_see_a_providers_sign_in_code() {
        let flow = v1::LoginFlow {
            provider_id: "anthropic".into(),
            url: "https://claude.ai/oauth/authorize?code_challenge=x".into(),
            instructions: "Open https://claude.ai/oauth/authorize?code_challenge=x".into(),
            user_code: "AB12-CD34".into(),
            verification_url: "https://github.com/login/device".into(),
            prompt: Some(v1::LoginPrompt { kind: v1::LoginPromptKind::Code.into(), ..Default::default() }),
            progress: "Waiting for the browser".into(),
            ..Default::default()
        };
        let workspace = v1::Workspace {
            login: Some(flow.clone()),
            pipes: vec![v1::Pipe { digits: "1234".into(), ..Default::default() }],
            account: Some(v1::ClaktoryAccount {
                authorizations_waiting: vec![Default::default()],
                page_approvals_waiting: vec![Default::default()],
                ..Default::default()
            }),
            ..Default::default()
        };
        let seen = |authority| {
            let mut workspace = workspace.clone();
            strip_workspace_for(&mut workspace, authority);
            (
                workspace.login.map(|login| login.user_code).unwrap_or_default(),
                workspace.pipes[0].digits.clone(),
                workspace.account.map_or(0, |account| account.authorizations_waiting.len() + account.page_approvals_waiting.len()),
            )
        };
        assert_eq!(seen(Authority::LocalUncontained), ("AB12-CD34".to_owned(), String::new(), 0));
        assert_eq!(seen(Authority::Member), ("AB12-CD34".to_owned(), String::new(), 0));
        assert_eq!(seen(Authority::Tool), (String::new(), String::new(), 0));
        assert_eq!(seen(Authority::TestPerson), (String::new(), String::new(), 0));
        let mut tools = workspace.clone();
        strip_workspace(&mut tools);
        assert_eq!(tools.login.map(|login| login.user_code).unwrap_or_default(), "");
        // Nothing of the flow that finishes it, only that it's under way.
        let under_way = v1::LoginFlow { provider_id: "anthropic".into(), progress: "Waiting for the browser".into(), ..Default::default() };
        for authority in [Authority::Tool, Authority::TestPerson] {
            let mut workspace = workspace.clone();
            strip_workspace_for(&mut workspace, authority);
            assert_eq!(workspace.login.as_ref(), Some(&under_way), "{authority:?}");
        }
        for authority in [Authority::LocalUncontained, Authority::Member] {
            let mut workspace = workspace.clone();
            strip_workspace_for(&mut workspace, authority);
            assert_eq!(workspace.login.as_ref(), Some(&flow), "{authority:?}");
        }
    }

    /// What the Windows app dismissed about a device is left out of its own
    /// Workspace only.
    #[test]
    fn a_device_notice_dismissed_on_windows_leaves_only_the_windows_apps_workspace() {
        let alert = |id: &str, read_on_windows| v1::Alert { id: id.into(), device_id: "tablet".into(), read_on_windows, ..Default::default() };
        let notice = |id: &str, dismissed_on_windows| v1::AllowNotice { device_id: id.into(), dismissed_on_windows, ..Default::default() };
        let workspace = v1::Workspace {
            alerts: vec![alert("a1", true), alert("a2", false)],
            alerts_unread: 2,
            remote: Some(v1::RemoteAccess { allow_notices: vec![notice("tablet", true), notice("phone", false)], ..Default::default() }),
            ..Default::default()
        };
        let seen = |authority| {
            let mut workspace = workspace.clone();
            strip_workspace_for(&mut workspace, authority);
            let alerts: Vec<String> = workspace.alerts.iter().map(|alert| alert.id.clone()).collect();
            let notices: Vec<String> = workspace.remote.map(|remote| remote.allow_notices.into_iter().map(|notice| notice.device_id).collect()).unwrap_or_default();
            (alerts, workspace.alerts_unread, notices)
        };
        assert_eq!(seen(Authority::LocalUncontained), (vec!["a2".to_owned()], 1, vec!["phone".to_owned()]));
        assert_eq!(seen(Authority::Person), (vec!["a1".to_owned(), "a2".to_owned()], 2, vec!["tablet".to_owned(), "phone".to_owned()]));
    }

    #[test]
    fn a_tool_connection_sets_only_the_settings_the_cli_sets() {
        let name = v1::UpdateSettings { name: Some("Studio".into()), default_effort: Some("low".into()), ..Default::default() };
        assert!(tool_allowed(&Body::UpdateSettings(name)));
        let vault = v1::UpdateSettings { name: Some("Studio".into()), vault_unlock_minutes: Some(1), ..Default::default() };
        assert!(!tool_allowed(&Body::UpdateSettings(vault)));
        assert!(!tool_allowed(&Body::ApproveDevice(v1::ApproveDevice::default())));
        assert!(tool_allowed(&Body::CancelMove(v1::CancelMove::default())));
    }

    /// The table Fugo approved (52030): what the Windows app's token may
    /// send, and the boundary set it may not.
    #[test]
    fn each_message_has_the_class_fugo_approved() {
        let tool = [
            Body::Hello(v1::Hello::default()),
            Body::CancelMove(v1::CancelMove::default()),
            Body::AccountAuthorize(v1::AccountAuthorize::default()),
            Body::RequestAddDevice(v1::RequestAddDevice::default()),
            Body::UpdateSettings(v1::UpdateSettings { user_name: Some("Lee".into()), ..Default::default() }),
        ];
        for body in &tool {
            assert_eq!(class(body), Class::Tool, "{body:?}");
        }
        let local = [
            Body::SendMessage(v1::SendMessage::default()),
            Body::UpdateSettings(v1::UpdateSettings { vault_unlock_minutes: Some(5), ..Default::default() }),
            Body::RevealSecret(v1::RevealSecret::default()),
            Body::SetSecretAskEachTime(v1::SetSecretAskEachTime::default()),
            Body::DecideSecretApproval(v1::DecideSecretApproval::default()),
            Body::RegisterNotifications(v1::RegisterNotifications::default()),
            Body::LoadPipeMessages(v1::LoadPipeMessages::default()),
            Body::SelectPipe(v1::SelectPipe::default()),
            Body::StartLogin(v1::StartLogin::default()),
            // A model provider's accounts, not claktory.com's.
            Body::MoveAccount(v1::MoveAccount::default()),
            Body::UpdateAccount(v1::UpdateAccount::default()),
        ];
        for body in &local {
            assert_eq!(class(body), Class::Local, "{body:?}");
        }
        for body in [
            Body::AccountSignIn(v1::AccountSignIn::default()),
            Body::AccountVerify(v1::AccountVerify::default()),
            Body::AccountResend(v1::AccountResend::default()),
            Body::AccountSignInCancel(v1::AccountSignInCancel::default()),
        ] {
            assert_eq!(class(&body), Class::LocalSignIn, "{body:?}");
        }
        for body in [Body::AccountSignOut(v1::AccountSignOut::default()), Body::UnpairDevice(v1::UnpairDevice::default())] {
            assert_eq!(class(&body), Class::LocalAlerted, "{body:?}");
        }
        assert_eq!(class(&Body::DecideProposal(v1::DecideProposal::default())), Class::LocalUnlessPipeGrant);
        assert_eq!(class(&Body::AnswerAsk(v1::AnswerAsk::default())), Class::LocalByCard);
        let person = [
            Body::DecidePipeMessage(v1::DecidePipeMessage::default()),
            Body::ConfirmDevice(v1::ConfirmDevice::default()),
            Body::ApproveDevice(v1::ApproveDevice::default()),
            Body::CreatePairing(v1::CreatePairing::default()),
            Body::SetRemoteAccess(v1::SetRemoteAccess::default()),
            Body::ProveAllowedDevice(v1::ProveAllowedDevice::default()),
            Body::SetAccountService(v1::SetAccountService::default()),
            Body::UseRecoveryKey(v1::UseRecoveryKey::default()),
            Body::ShowRecoveryCodes(v1::ShowRecoveryCodes::default()),
            Body::StartMove(v1::StartMove::default()),
            Body::ApprovePipe(v1::ApprovePipe::default()),
            Body::WatchAgentTab(v1::WatchAgentTab::default()),
            Body::AgentTabFrameAck(v1::AgentTabFrameAck::default()),
            Body::AgentTabInput(v1::AgentTabInput::default()),
            Body::ListDeviceActivity(v1::ListDeviceActivity::default()),
            Body::SendPipeMessage(v1::SendPipeMessage::default()),
            Body::SharePipeWebsite(v1::SharePipeWebsite::default()),
            Body::DmSend(v1::DmSend::default()),
            Body::SetAgentContained(v1::SetAgentContained::default()),
        ];
        for body in &person {
            assert_eq!(class(body), Class::Person, "{body:?}");
            assert!(!tool_allowed(body));
        }
    }

    /// Only the person turns an agent's browser or Docker on; turning
    /// either off, or any other extension on, is any UpdateAgent's.
    #[test]
    fn turning_an_agents_browser_or_docker_on_is_the_persons() {
        let change = |id: &str, enabled: Option<bool>| {
            Body::UpdateAgent(v1::UpdateAgent {
                extension: Some(v1::ExtensionChange { id: id.into(), enabled, ..Default::default() }),
                ..Default::default()
            })
        };
        assert_eq!(class(&change("browser", Some(true))), Class::Person);
        let ordinary = class(&Body::UpdateAgent(v1::UpdateAgent::default()));
        assert_ne!(ordinary, Class::Person);
        assert_eq!(class(&change("browser", Some(false))), ordinary);
        assert_eq!(class(&change("browser", None)), ordinary);
        assert_eq!(class(&change("monitors", Some(true))), ordinary);
        assert_eq!(class(&change("docker", Some(true))), Class::Person);
        assert_eq!(class(&change("docker", Some(false))), ordinary);
    }

    #[test]
    fn the_tool_token_is_kept_and_only_it_matches() {
        let dir = std::env::temp_dir().join(format!("authority-{}", std::process::id()));
        let home = Home::new(dir.clone());
        std::fs::create_dir_all(&dir).expect("home");
        prepare_tool_token(&home).expect("written");
        let token = read_tool_token(&home).expect("a token");
        prepare_tool_token(&home).expect("kept");
        assert_eq!(read_tool_token(&home).as_deref(), Some(token.as_str()));
        assert!(is_tool_token(&home, &token));
        assert!(!is_tool_token(&home, ""));
        assert!(!is_tool_token(&home, &"a".repeat(64)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.join(TOOL_TOKEN)).expect("file").permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_long_home_puts_the_socket_in_a_folder_of_its_own() {
        let short = Home::new(PathBuf::from("/Users/lee/.factory"));
        assert_eq!(socket_path(&short), PathBuf::from("/Users/lee/.factory/app.sock"));
        let long = Home::new(PathBuf::from(format!("/Users/lee/{}/.factory", "x".repeat(120))));
        let path = socket_path(&long);
        assert!(path.as_os_str().len() <= SOCKET_PATH_MOST, "{}", path.display());
        assert!(path.parent().and_then(Path::file_name).is_some_and(|name| name.to_string_lossy().starts_with("claktory-")));
        assert_eq!(path, socket_path(&long), "the same every time");
    }

    /// The QA person stands for the person in a claktory-qa sandbox and for
    /// the test person on the dev Claktory, and for nothing in the real
    /// Claktory, by its folder (or a link to it), its port or its key, or
    /// anywhere else.
    #[test]
    fn the_qa_person_is_the_person_in_a_sandbox_the_test_person_on_dev_and_nothing_elsewhere() {
        let root = std::env::temp_dir().join(format!("qa-person-{}", std::process::id()));
        let (real, dev, sandbox, elsewhere) =
            (root.join("user/.factory"), root.join("user/.factory-dev"), root.join("qa/sandboxes/one/home"), root.join("elsewhere"));
        let key = |home: &Path, key: &str| {
            std::fs::create_dir_all(home.join("remote")).expect("remote");
            std::fs::write(home.join("remote/iroh.key"), format!("{key}\n")).expect("key");
        };
        key(&real, "aa");
        key(&dev, "bb");
        key(&sandbox, "cc");
        key(&elsewhere, "dd");
        let here = |home: &Path, port: u16| qa_person_here(home, port, Some(&real), Some(&dev));
        assert_eq!(here(&dev, 7421), Ok(QaPerson::Dev));
        assert_eq!(here(&sandbox, 7512), Err("this is neither the dev Claktory nor a QA sandbox"), "no sandbox.json beside it");
        std::fs::write(root.join("qa/sandboxes/one/sandbox.json"), "{}").expect("sandbox.json");
        assert_eq!(here(&sandbox, 7512), Ok(QaPerson::Sandbox));
        assert_eq!(here(&elsewhere, 7600), Err("this is neither the dev Claktory nor a QA sandbox"));
        assert_eq!(here(&real, 7421), Err("this is the real Claktory's folder"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&real, root.join("link")).expect("link");
            assert_eq!(here(&root.join("link"), 7421), Err("this is the real Claktory's folder"));
        }
        assert_eq!(here(&dev, 7420), Err("this is the real Claktory's port"));
        key(&sandbox, "aa");
        assert_eq!(here(&sandbox, 7512), Err("this Claktory may have the real Claktory's key"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            key(&sandbox, "cc");
            let kept = |mode: u32| std::fs::set_permissions(real.join("remote/iroh.key"), std::fs::Permissions::from_mode(mode)).expect("mode");
            kept(0o000);
            if std::fs::read(real.join("remote/iroh.key")).is_err() {
                assert_eq!(here(&sandbox, 7512), Ok(QaPerson::Sandbox), "the real key kept from this process, as from a contained command");
                let other = root.join("elsewhere/remote/iroh.key");
                std::fs::remove_file(sandbox.join("remote/iroh.key")).expect("removed");
                std::fs::hard_link(&other, sandbox.join("remote/iroh.key")).expect("a second name");
                assert_eq!(here(&sandbox, 7512), Err("this Claktory may have the real Claktory's key"), "a hard link to a key elsewhere");
                std::fs::remove_file(sandbox.join("remote/iroh.key")).expect("removed");
                std::os::unix::fs::symlink(&other, sandbox.join("remote/iroh.key")).expect("a link");
                assert_eq!(here(&sandbox, 7512), Err("this Claktory may have the real Claktory's key"), "a link to a key elsewhere");
                std::fs::remove_file(sandbox.join("remote/iroh.key")).expect("removed");
                assert_eq!(here(&sandbox, 7512), Err("this Claktory may have the real Claktory's key"), "its own key unread");
            }
            kept(0o600);
            key(&sandbox, "aa");
        }
        std::fs::remove_file(dev.join("remote/iroh.key")).expect("removed");
        assert_eq!(here(&dev, 7421), Err("this Claktory may have the real Claktory's key"), "its own key unread");
        std::fs::remove_file(real.join("remote/iroh.key")).expect("removed");
        assert_eq!(here(&dev, 7421), Ok(QaPerson::Dev), "the real one has no key to share");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn only_this_computer_and_dot_test_names_are_test_sites() {
        for site in ["http://localhost:3000", "https://shop.test", "https://a.b.localhost", "http://127.0.0.1:8080", "http://[::1]:80", "https://Shop.Test.", "shop.test", ".a.localhost"] {
            assert!(test_site(site), "{site}");
        }
        for site in ["https://www.linkedin.com", "https://x.com", "unknown", "https://claktory.com.example.com", "https://shop.test.example.com", "https://localhost.example.com", "https://claktory.com", "https://www.claktory.com", "https://account.claktory.com", "linkedin.com", ".x.com"] {
            assert!(!test_site(site), "{site}");
        }
    }

    /// Every request: the test person sends what an ordinary session does
    /// (`local_may`), never one only the person sends, nor one that
    /// releases a secret, runs a command as the person or spends their
    /// plans; a card's approval goes by the card.
    #[test]
    fn the_test_person_sends_only_an_ordinary_sessions_requests() {
        use prost::Message as _;
        use TestPersonRule::{ByCard, May, Refused, UnlessPipeGrant};
        let requests: Vec<Body> = (2..1000)
            .filter_map(|number: u32| {
                let mut bytes = Vec::new();
                prost::encoding::encode_key(number, prost::encoding::WireType::LengthDelimited, &mut bytes);
                bytes.push(0);
                v1::ClientMessage::decode(bytes.as_slice()).ok()?.body
            })
            .collect();
        assert!(requests.len() > 200, "{} requests", requests.len());
        let mut may = 0;
        for body in &requests {
            let rule = test_person_rule(body);
            match class(body) {
                Class::Person | Class::LocalSignIn | Class::LocalAlerted => assert_eq!(rule, Refused(BOUNDARY), "{body:?}"),
                Class::LocalUnlessPipeGrant => assert_eq!(rule, UnlessPipeGrant, "{body:?}"),
                Class::Tool | Class::Local | Class::LocalByCard => may += usize::from(rule == May),
            }
        }
        assert!(may > 150, "{may} allowed");
        let refused = [
            Body::RevealSecret(v1::RevealSecret::default()),
            Body::GrantSecret(v1::GrantSecret::default()),
            Body::SetSecretSites(v1::SetSecretSites::default()),
            Body::SetSecretAskEachTime(v1::SetSecretAskEachTime::default()),
            Body::SetAppSecret(v1::SetAppSecret::default()),
            Body::DecideSecretApproval(v1::DecideSecretApproval { allow: true, ..Default::default() }),
            Body::DecideSecretRequest(v1::DecideSecretRequest { approve: true, ..Default::default() }),
            Body::CreateSecret(v1::CreateSecret::default()),
            Body::ImportEnv(v1::ImportEnv::default()),
            Body::DeriveSecret(v1::DeriveSecret::default()),
            Body::StartConnect(v1::StartConnect::default()),
            Body::SignOutAgentBrowserAccount(v1::SignOutAgentBrowserAccount::default()),
            Body::BrowserCapability(v1::BrowserCapability::default()),
            Body::UseUsageReset(v1::UseUsageReset::default()),
            Body::SetUsageAutoContinue(v1::SetUsageAutoContinue::default()),
            Body::StartLogin(v1::StartLogin::default()),
            Body::SignOut(v1::SignOut::default()),
            Body::UpdateAccount(v1::UpdateAccount::default()),
            Body::ReportReply(v1::ReportReply::default()),
            Body::SendDiagnostics(v1::SendDiagnostics::default()),
            Body::RegisterNotifications(v1::RegisterNotifications::default()),
            Body::DismissAllowNotice(v1::DismissAllowNotice::default()),
            Body::SetKeepAwake(v1::SetKeepAwake::default()),
            Body::SetLidClosed(v1::SetLidClosed::default()),
            Body::StopEngine(v1::StopEngine::default()),
            Body::SetBrowserHours(v1::SetBrowserHours::default()),
            Body::UpdateAgent(v1::UpdateAgent {
                extension: Some(v1::ExtensionChange { id: "browser".into(), enabled: Some(true), ..Default::default() }),
                ..Default::default()
            }),
        ];
        for body in &refused {
            assert!(matches!(test_person_rule(body), Refused(_)), "{body:?}");
        }
        let allowed = [
            Body::SendMessage(v1::SendMessage::default()),
            Body::CreateAgent(v1::CreateAgent::default()),
            Body::UpdateAgent(v1::UpdateAgent::default()),
            Body::DecideSecretRequest(v1::DecideSecretRequest::default()),
            Body::AnswerAsk(v1::AnswerAsk { dismiss: true, ..Default::default() }),
            Body::AnswerAsk(v1::AnswerAsk { reply: true, text: "Why?".into(), ..Default::default() }),
        ];
        for body in &allowed {
            assert_eq!(test_person_rule(body), May, "{body:?}");
        }
        assert_eq!(test_person_rule(&Body::AnswerAsk(v1::AnswerAsk::default())), ByCard);
    }

    /// An app's install, as its card keeps it.
    fn app_install() -> crate::card_actions::apps::Install {
        serde_json::from_value(serde_json::json!({
            "path": "/tmp/weather.clapp", "bundled": "", "sha256": "ab", "id": "weather", "version": "1.0.0",
            "installed": "", "card": "", "digest": "",
        }))
        .expect("an install")
    }

    /// An app's secret: from the vault, or typed on its card.
    fn app_secret(vault: bool) -> crate::card_actions::apps::Secret {
        let vault = vault.then(|| serde_json::json!({"id": "s1", "name": "Weather key"}));
        serde_json::from_value(serde_json::json!({"app": "weather", "name": "api_key", "sha256": "ab", "hosts": [], "vault": vault}))
            .expect("a secret")
    }

    /// Every card, approved by the Windows app's token and by the test
    /// person: each gets what the request it stands for gets, so neither
    /// approves on a card what it can't ask for itself.
    #[test]
    fn a_cards_approval_is_held_to_the_request_it_stands_for() {
        use crate::card_actions::{Action, Approves, PipeChange};
        use crate::errands::turn_on::Whose;
        use crate::extensions::browsers::{Asked, Change};
        let whose = || Whose { agent: "builder".into(), incarnation: "1".into() };
        let settings = |change: Change| {
            Approves::Card(Action::BrowserSettings(Box::new(Asked { change, before: String::new(), incarnation: String::new() })).underlying())
        };
        let homebrew = crate::capabilities::asking::Whose { agent: "builder".into(), incarnation: "1".into(), casks: true };
        let docker = crate::extensions::docker::asking::Whose { agent: "builder".into(), incarnation: "1".into() };
        let command = |browser: Option<Whose>, computer: Option<String>| crate::command_cards::Command {
            command: "ls".into(),
            cwd: "/tmp".into(),
            machine: String::new(),
            timeout_seconds: 60,
            warnings: Vec::new(),
            browser,
            computer,
            programs: Vec::new(),
        };
        // The Windows app's token sends what `local_may` allows; for these
        // requests that's their class alone.
        let windows = |body: &Body| matches!(class(body), Class::Tool | Class::Local | Class::LocalSignIn | Class::LocalAlerted);
        let cards: Vec<(Approves, bool, Result<(), &str>)> = vec![
            (Approves::Answer, true, Ok(())),
            (Approves::Unreadable, false, Err(BOUNDARY)),
            (Approves::of("{\"kind\": \"from_a_newer_version\"}", ""), false, Err(BOUNDARY)),
            (Approves::of("", "builder"), true, Ok(())),
            (Approves::Card(Action::AutoContinue { on: true }.underlying()), true, Err(PLANS)),
            (Approves::Card(Action::UninstallApp { app: "charts".into(), keep_data: true }.underlying()), true, Ok(())),
            (Approves::Card(Action::Pipe(Box::new(PipeChange { pipe: "p".into(), ..Default::default() })).underlying()), false, Err(BOUNDARY)),
            (
                Approves::Card(Action::GroupPipe { pipe: "p".into(), group: "g".into(), websites: Vec::new(), shares: Vec::new() }.underlying()),
                true,
                Ok(()),
            ),
            (
                Approves::Card(
                    Action::Share { pipe: "p".into(), port: 3000, name: "site".into(), listener: None, again: None, hours: Some(1) }.underlying(),
                ),
                false,
                Err(BOUNDARY),
            ),
            (Approves::Card(Action::ShowShare { pipe: "p".into(), share: "s".into(), key: "k".into() }.underlying()), true, Ok(())),
            (Approves::Card(Action::ReleaseReader { agent: "builder".into(), fresh: false }.underlying()), false, Err(BOUNDARY)),
            (
                Approves::Card(Action::DecideReports { pipe: "p".into(), send: true, recipient: "r".into(), waiting: vec![1] }.underlying()),
                false,
                Err(BOUNDARY),
            ),
            (Approves::Card(Action::ApprovePipe(Box::default()).underlying()), false, Err(BOUNDARY)),
            (Approves::Card(Action::TrustPipe(Default::default()).underlying()), false, Err(BOUNDARY)),
            (Approves::Card(Action::Execute(Box::new(command(None, None))).underlying()), true, Err(COMMANDS)),
            (Approves::Card(Action::Execute(Box::new(command(Some(whose()), None))).underlying()), false, Err(BOUNDARY)),
            (Approves::Card(Action::Execute(Box::new(command(None, Some("build-box".into())))).underlying()), false, Err(BOUNDARY)),
            (Approves::Card(Action::Handoff { handoff: Box::default() }.underlying()), true, Err(HANDOFFS)),
            (
                Approves::Card(Action::BrowserSignOut { provider: "google".into(), secret: "s".into(), errand: "e".into() }.underlying()),
                true,
                Err(HANDOFFS),
            ),
            (Approves::Card(Action::Browser(whose()).underlying()), false, Err(BOUNDARY)),
            (Approves::Card(Action::InstallApp(Box::new(app_install())).underlying()), true, Ok(())),
            (Approves::Card(Action::UndoAppChange { change: 7 }.underlying()), true, Ok(())),
            (Approves::Card(Action::AppSecret(Box::new(app_secret(true))).underlying()), false, Err(BOUNDARY)),
            (Approves::Card(Action::AppSecret(Box::new(app_secret(false))).underlying()), true, Err(SECRETS)),
            (settings(Change::Hours { agent: "builder".into(), hours: Some((540, 1080)), use_default: false }), true, Err(BROWSER_HOURS)),
            (settings(Change::Locale { time_zone: Some("Europe/Rome".into()), languages: None }), true, Ok(())),
            (settings(Change::SignOut { agent: "builder".into(), site: "https://shop.example".into() }), true, Err(HANDOFFS)),
            (settings(Change::DeleteData { agent: "builder".into() }), true, Ok(())),
            (settings(Change::RemoveMac), false, Err(BOUNDARY)),
            (Approves::Card(Action::Homebrew(homebrew).underlying()), false, Err(BOUNDARY)),
            (Approves::Card(Action::Docker(docker).underlying()), false, Err(BOUNDARY)),
            (Approves::Card(Action::ContainmentOff.underlying()), false, Err(BOUNDARY)),
        ];
        for (card, windows_may, test_person) in &cards {
            assert_eq!(local_may_approve(card, windows), *windows_may, "the Windows app's token, {card:?}");
            assert_eq!(test_person_may_approve(card), *test_person, "the test person, {card:?}");
        }
    }

    #[test]
    fn the_test_person_approves_a_proposal_for_an_app_and_no_other_grant() {
        use crate::card_actions::{AUTO_CONTINUE_TOOL, GROUP_TOOL, PIPE_TOOL, SHARE_TOOL, UNINSTALL_TOOL};
        assert_eq!(test_person_may_grant(crate::apps::access::SET_TOOL), Ok(()));
        assert_eq!(test_person_may_grant(UNINSTALL_TOOL), Ok(()));
        assert_eq!(test_person_may_grant(AUTO_CONTINUE_TOOL), Err(PLANS));
        for tool in [PIPE_TOOL, GROUP_TOOL, SHARE_TOOL, "a_tool_added_later"] {
            assert_eq!(test_person_may_grant(tool), Err(PIPES), "{tool}");
        }
    }
}
