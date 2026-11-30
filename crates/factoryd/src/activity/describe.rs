//! What each request a device sends is, for Device activity: a row in
//! plain words, something opened (noted once in the session), or nothing
//! (reading, the app's own layout, keeping a connection going). Every
//! request is named here, with no catch-all, so a new one can't go
//! unrecorded without someone deciding it changes nothing.
//!
//! Rows hold names of things, never what was in them: no message text,
//! answers, codes, secret values, prompts or setting values.

use factory_protocol::v1;
use factory_protocol::v1::ActivityPlaceKind as Kind;
use factory_protocol::v1::client_message::Body;

use super::{Entry, Place};
use crate::factory::Factory;

/// What a request is, for Device activity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Described {
    /// It changes nothing the person would look for: no row.
    Nothing,
    /// It opens something: noted once in the session, by name.
    Opened(Place, String),
    /// A row.
    Row(Entry),
    /// A row only when refused or failed: when it goes through, the code
    /// that carries it out records what it learns then (a live view's site).
    Attempt(Entry),
}

/// Names of things as they are now, read once per request.
struct Names<'a> {
    factory: Option<&'a Factory>,
}

impl Names<'_> {
    fn agent(&self, id: &str) -> String {
        let Some(factory) = self.factory else { return id.to_owned() };
        let inner = factory.lock();
        inner.config.agent(id).map_or_else(|| id.to_owned(), |agent| agent.name.clone())
    }

    fn project(&self, id: &str) -> String {
        let Some(factory) = self.factory else { return id.to_owned() };
        let inner = factory.lock();
        inner.config.project(id).map_or_else(|| id.to_owned(), |project| project.name.clone())
    }

    fn chat(&self, id: &str) -> String {
        self.factory
            .and_then(|factory| factory.chats.model_and_name(id))
            .map(|(_, name)| name)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "a chat".to_owned())
    }

    fn pipe(&self, id: &str) -> String {
        let Some(factory) = self.factory else { return id.to_owned() };
        factory.pipes.get(id).map_or_else(|| id.to_owned(), |pipe| pipe.name)
    }

    fn secret(&self, id: &str) -> String {
        let Some(factory) = self.factory else { return id.to_owned() };
        factory
            .vault
            .state(|_, _| false)
            .secrets
            .into_iter()
            .find(|secret| secret.id == id)
            .map_or_else(|| id.to_owned(), |secret| secret.name)
    }

    fn device(&self, id: &str) -> String {
        let Some(factory) = self.factory else { return id.to_owned() };
        crate::remote::devices(&factory.home)
            .unwrap_or_default()
            .into_iter()
            .find(|device| device.id == id)
            .map_or_else(|| id.to_owned(), |device| device.name)
    }

    /// The site of the check `agent` handed the person at `seq`, when that
    /// request is one.
    fn check_site(&self, agent: &str, seq: u64) -> Option<String> {
        let inner = self.factory?.lock();
        let transcript = inner.agents.get(agent)?.transcript.as_ref()?;
        let Some(v1::entry::Kind::AskPerson(asked)) = transcript.entry(seq)?.kind.as_ref() else { return None };
        let handoff = asked.handoff.as_ref().filter(|handoff| handoff.kind == v1::ErrandHandoffKind::Captcha as i32)?;
        Some(crate::browser_host::tab_view::site_of(&handoff.origin))
    }

    fn app(&self, id: &str) -> String {
        id.to_owned()
    }
}

fn agent_place(id: &str) -> Place {
    Place::new(Kind::Conversation, id)
}

fn settings(id: &str) -> Place {
    Place::new(Kind::Settings, id)
}

/// A row about an agent: `{verb} {agent}…`, the agent's name bold, opening
/// its conversation.
fn about_agent(names: &Names<'_>, key: &str, id: &str, line: impl FnOnce(&str) -> String) -> Described {
    let name = names.agent(id);
    Described::Row(Entry::new(format!("{key}:{id}"), line(&name)).bold([name]).at(agent_place(id)))
}

/// A row about an agent's settings.
fn agent_settings(names: &Names<'_>, key: &str, id: &str, line: impl FnOnce(&str) -> String) -> Described {
    let name = names.agent(id);
    Described::Row(Entry::new(format!("{key}:{id}"), line(&name)).bold([name]).at(Place::new(Kind::AgentSettings, id)))
}

fn row(key: &str, text: &str, place: Place) -> Described {
    Described::Row(Entry::new(key, text).at(place))
}

/// The fields an UpdateAgent changes, by their names in the app.
fn agent_changes(update: &v1::UpdateAgent) -> Vec<&'static str> {
    let mut changed = Vec::new();
    if update.name.is_some() {
        changed.push("name");
    }
    if update.prompt.is_some() {
        changed.push("instructions");
    }
    if update.model.is_some() || update.fallback_model.is_some() {
        changed.push("model");
    }
    if update.effort.is_some() {
        changed.push("effort");
    }
    if update.project_id.is_some() || update.folder_id.is_some() || update.folder.is_some() {
        changed.push("project");
    }
    if update.role.is_some() {
        changed.push("role");
    }
    if update.lead_id.is_some() {
        changed.push("lead");
    }
    if update.color.is_some() || update.avatar_shape.is_some() || update.avatar_face.is_some() {
        changed.push("look");
    }
    if update.extension.is_some() {
        changed.push("extensions");
    }
    if update.notify.is_some() {
        changed.push("notifications");
    }
    changed
}

/// "a, b and c".
pub(super) fn listed(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// What `body` is for Device activity, named as things are now (before the
/// request changes them: a deleted agent still has its name here).
pub(crate) fn describe(factory: &Factory, body: &Body) -> Described {
    described(Some(factory), body)
}

/// `describe`, naming things by their ids when there's no Factory to ask.
fn described(factory: Option<&Factory>, body: &Body) -> Described {
    let names = Names { factory };
    let names = &names;
    match body {
        // Reading, the app's own layout and state, and the connection's
        // plumbing: nothing the person would look for.
        Body::Hello(_)
        | Body::BrokerRun(_)
        | Body::FocusProject(_)
        | Body::ExpandFolder(_)
        | Body::ShowAllFiles(_)
        | Body::OpenPanel(_)
        | Body::SetAgentCollapsed(_)
        | Body::SetFolderCollapsed(_)
        | Body::FetchApp(_)
        | Body::ListFolders(_)
        | Body::SetLayout(_)
        | Body::LoadEntries(_)
        | Body::DiffReviewFile(_)
        | Body::ResolveAgentPaths(_)
        // Carried to another Claktory, which records what it does.
        | Body::LinkRequest(_)
        | Body::LinkFollow(_)
        | Body::LinkUnfollow(_)
        | Body::StartUpload(_)
        | Body::UploadChunk(_)
        | Body::FinishUpload(_)
        | Body::CancelUpload(_)
        | Body::ListThreads(_)
        | Body::SeeThreadComments(_)
        | Body::WatchFiles(_)
        | Body::ListConnectChoices(_)
        | Body::SetZoom(_)
        | Body::LoadUsage(_)
        | Body::ScreenOpened(_)
        | Body::ReadPipeInvite(_)
        | Body::LoadPipeMessages(_)
        | Body::LoadChatEntries(_)
        | Body::CloseAppView(_)
        | Body::SetActive(_)
        | Body::ListNeedsYouHistory(_)
        | Body::ListQuietCopies(_)
        | Body::BrowserCapability(_)
        | Body::BrowserGrant(_)
        | Body::BrowserResult(_)
        | Body::BrowserHeartbeat(_)
        | Body::BrowserStop(_)
        | Body::ListBrowserLog(_)
        | Body::ReadInkBlob(_)
        | Body::ListInkLayers(_)
        | Body::SetPresentation(_)
        | Body::SetChecklistScope(_)
        | Body::SetChecklistLayout(_)
        | Body::CheckForUpdates(_)
        | Body::DmLeafOffer(_)
        | Body::DmEnrollLeaf(_)
        | Body::SendDiagnostics(_)
        | Body::ListPipeReports(_)
        | Body::SearchConversation(_)
        | Body::TranscribeAudio(_)
        | Body::ListAppFiles(_)
        | Body::ListMonitors(_)
        | Body::ListMonitorHistory(_)
        | Body::SetPipeGroupCollapsed(_)
        | Body::SetProjectGroupCollapsed(_)
        | Body::PaneOpened(_)
        | Body::ListBranches(_)
        | Body::RefreshModels(_)
        | Body::CheckPipeSharePort(_)
        | Body::DmFollow(_)
        | Body::DmAck(_)
        | Body::DmRoutes(_)
        | Body::GetHistoryOverview(_)
        | Body::GetHistoryEvents(_)
        | Body::WatchHistory(_)
        | Body::AgentBrowserFrameAck(_)
        | Body::AgentBrowserInput(_)
        | Body::ListErrandLog(_)
        | Body::ListTimeZones(_)
        | Body::ProvidersShown(_)
        | Body::AppsShown(_)
        | Body::CheckProtectedPlaces(_)
        | Body::SetProjectCollapsed(_)
        | Body::PreviewProjectFolder(_)
        | Body::PreviewArrange(_)
        | Body::GetChecklist(_)
        | Body::GetTeamChecklist(_)
        | Body::ViewPanel(_)
        | Body::ListTasks(_)
        | Body::AgentTabFrameAck(_)
        | Body::AgentTabInput(_)
        | Body::PreviewEnv(_)
        | Body::ListSecretUses(_)
        | Body::CheckRecoveryKey(_)
        | Body::WithdrawPairing(_)
        | Body::ProveAllowedDevice(_)
        | Body::AccountResend(_)
        | Body::AccountSignInCancel(_)
        | Body::SkipAccountSignIn(_)
        | Body::SetOnboarding(_)
        | Body::AnswerLogin(_)
        | Body::CancelLogin(_)
        | Body::CancelConnect(_)
        | Body::CancelPairing(_)
        | Body::FinishConnect(_)
        | Body::SetAgentBrowserLocale(_)
        | Body::RestoreArrangement(_)
        | Body::DismissAllowNotice(_)
        | Body::DismissNotificationsOffer(_)
        | Body::DismissMacBrowserOffer(_)
        | Body::ReattachThread(_)
        | Body::SetPipeGroup(_)
        | Body::SetProjectGroup(_)
        | Body::MoveProjectGroup(_)
        | Body::PinApp(_)
        | Body::PinAgent(_)
        | Body::UnpinAgent(_)
        | Body::ArrangeAgent(_)
        | Body::SetFocusMode(_)
        | Body::SetFocusLayout(_)
        | Body::SetAnswerHold(_)
        | Body::UndoAnswer(_) => Described::Nothing,

        // Opened: noted once in the session.
        Body::SelectAgent(request) => Described::Opened(agent_place(&request.agent_id), names.agent(&request.agent_id)),
        Body::WatchTranscript(request) => {
            use v1::watch_transcript::Target;
            match &request.target {
                Some(Target::ChatId(id)) => Described::Opened(Place::new(Kind::Chat, id), names.chat(id)),
                Some(Target::PipeId(id)) => Described::Opened(Place::new(Kind::Pipe, id), names.pipe(id)),
                Some(Target::AgentId(id)) => Described::Opened(agent_place(id), names.agent(id)),
                None => Described::Nothing,
            }
        }
        Body::SelectChat(request) => Described::Opened(Place::new(Kind::Chat, &request.chat_id), names.chat(&request.chat_id)),
        Body::SelectPipe(request) => Described::Opened(Place::new(Kind::Pipe, &request.pipe_id), names.pipe(&request.pipe_id)),
        Body::ReadFile(request) => {
            let name = std::path::Path::new(&request.path)
                .file_name()
                .map_or_else(|| request.path.clone(), |name| name.to_string_lossy().into_owned());
            Described::Opened(Place::new(Kind::File, &request.path), name)
        }
        Body::OpenAppView(request) => Described::Opened(Place::new(Kind::App, &request.app_id), names.app(&request.app_id)),
        Body::ListDeviceActivity(_) => Described::Opened(settings("activity"), "Device activity".to_owned()),

        // Agents and their conversations.
        Body::SendMessage(request) => {
            let name = names.agent(&request.agent_id);
            let kind = if request.voice { "voice message" } else { "message" };
            Described::Row(
                Entry::new(format!("message:{}", request.agent_id), format!("Sent a {kind} to {name}"))
                    .many(format!("Sent {{n}} {kind}s to {name}"))
                    .bold([name])
                    .at(agent_place(&request.agent_id)),
            )
        }
        Body::StopAgent(request) => about_agent(names, "stop", &request.agent_id, |name| format!("Stopped {name}")),
        Body::CreateAgent(request) => {
            let name = request.name.clone();
            Described::Row(Entry::new("create-agent", format!("Created {name}")).bold([name]))
        }
        Body::UpdateAgent(request) => {
            let changed = agent_changes(request);
            let name = names.agent(&request.agent_id);
            let text =
                if changed.is_empty() { format!("Changed {name}'s settings") } else { format!("Changed {name}'s {}", listed(&changed)) };
            Described::Row(
                Entry::new(format!("update-agent:{}:{}", request.agent_id, changed.join(",")), text)
                    .bold([name])
                    .at(Place::new(Kind::AgentSettings, &request.agent_id)),
            )
        }
        Body::DeleteAgent(request) => {
            let name = names.agent(&request.agent_id);
            Described::Row(Entry::new(format!("delete-agent:{}", request.agent_id), format!("Deleted {name}")).bold([name]))
        }
        Body::RunCommand(request) => {
            let name = names.agent(&request.agent_id);
            let command = request.name.clone();
            Described::Row(
                Entry::new(format!("command:{}:{command}", request.agent_id), format!("Ran /{command} in {name}'s conversation"))
                    .bold([name])
                    .at(agent_place(&request.agent_id)),
            )
        }
        Body::StopTask(request) => about_agent(names, "stop-task", &request.agent_id, |name| format!("Stopped a task of {name}'s")),
        Body::PrioritizeTask(request) => {
            about_agent(names, "prioritize-task", &request.agent_id, |name| format!("Moved a build of {name}'s to the front of the queue"))
        }
        Body::ChangeMonitor(request) => {
            let action = match request.action() {
                v1::MonitorAction::Pause => "Paused",
                v1::MonitorAction::Resume => "Resumed",
                v1::MonitorAction::Cancel => "Cancelled",
                _ => "Changed",
            };
            about_agent(names, &format!("monitor:{action}"), &request.agent_id, |name| format!("{action} a monitor of {name}'s"))
        }
        Body::EditMonitor(request) => {
            about_agent(names, "monitor:Edited", &request.agent_id, |name| format!("Edited the prompt of a monitor of {name}'s"))
        }
        Body::DecideProposal(request) => {
            let decided = if request.approve { "Approved" } else { "Dismissed" };
            about_agent(names, &format!("proposal:{decided}"), &request.agent_id, |name| format!("{decided} {name}'s proposal"))
        }
        Body::AnswerAsk(request) => {
            let check = if request.reply || request.resolve { None } else { names.check_site(&request.agent_id, request.seq) };
            if let Some(site) = check {
                let mut place = agent_place(&request.agent_id);
                place.seq = request.seq;
                let (key, text) = if request.dismiss {
                    ("check-not-passed", format!("Couldn't get past a check on {site}"))
                } else {
                    ("check-passed", format!("Passed a check on {site}"))
                };
                return Described::Row(Entry::new(format!("{key}:{}:{}", request.agent_id, request.seq), text).bold([site]).at(place));
            }
            let decided = if request.dismiss {
                "Dismissed"
            } else if request.resolve {
                "Resolved"
            } else if request.reply {
                "Replied to"
            } else {
                "Answered"
            };
            let name = names.agent(&request.agent_id);
            let mut place = agent_place(&request.agent_id);
            place.seq = request.seq;
            Described::Row(
                Entry::new(format!("ask:{decided}:{}:{}", request.agent_id, request.seq), format!("{decided} {name}'s request"))
                    .bold([name])
                    .at(place),
            )
        }
        Body::DecideSecretRequest(request) => {
            let decided = if request.approve { "Gave" } else { "Dismissed" };
            let name = names.agent(&request.agent_id);
            let text = if request.approve {
                format!("Gave {name} a secret it asked for")
            } else {
                format!("Dismissed {name}'s request for a secret")
            };
            Described::Row(
                Entry::new(format!("secret-request:{decided}:{}", request.agent_id), text).bold([name]).at(agent_place(&request.agent_id)),
            )
        }
        Body::SecretRequestDone(request) => {
            about_agent(names, "secret-request-done", &request.agent_id, |name| format!("Finished {name}'s request for a secret"))
        }
        Body::DecideSecretApproval(request) => {
            let decided = if request.allow { "Allowed" } else { "Refused" };
            about_agent(names, &format!("secret-approval:{decided}"), &request.agent_id, |name| {
                format!("{decided} {name}'s use of a secret")
            })
        }
        Body::DecideAppGrant(request) => {
            let decided = if request.approve { "Approved" } else { "Dismissed" };
            about_agent(names, &format!("app-grant:{decided}"), &request.agent_id, |name| format!("{decided} {name}'s request for an app"))
        }
        Body::DecideAppAccess(request) => {
            let decided = if request.approve { "Approved" } else { "Dismissed" };
            about_agent(names, &format!("app-access:{decided}"), &request.agent_id, |name| {
                format!("{decided} {name}'s request for an app's access")
            })
        }
        Body::DecideComputerRequest(request) => {
            let decided = if request.approve && !request.reply { "Approved" } else { "Dismissed" };
            about_agent(names, &format!("computer-request:{decided}"), &request.agent_id, |name| {
                format!("{decided} {name}'s request about a computer")
            })
        }
        Body::DecideUpdateRequest(request) => {
            let decided = if request.approve && !request.reply { "Approved" } else { "Dismissed" };
            about_agent(names, &format!("update-request:{decided}"), &request.agent_id, |name| {
                format!("{decided} {name}'s request to update Claktory")
            })
        }
        Body::DecideProviderRequest(request) => {
            let decided = if request.approve && !request.reply { "Approved" } else { "Dismissed" };
            about_agent(names, &format!("provider-request:{decided}"), &request.agent_id, |name| {
                format!("{decided} {name}'s request about a model provider")
            })
        }
        Body::DecideOrgCreate(request) => {
            use v1::DecideOrgCreateAction as Action;
            let (key, words) = match request.action() {
                Action::Approve => ("approved", "Approved"),
                Action::ChooseStarter => ("starter", "Chose a starter file for"),
                Action::CheckAgain => ("check-again", "Checked the servers again for"),
                _ => ("dismissed", "Dismissed"),
            };
            about_agent(names, &format!("org-create:{key}"), &request.agent_id, |name| format!("{words} {name}'s request to create an organization"))
        }
        Body::DecideOrgRequest(request) => {
            let decided = match request.answer() {
                v1::OrgRequestAnswer::Allow => "Let in a device waiting for the organization",
                v1::OrgRequestAnswer::Deny => "Turned away a device waiting for the organization",
                _ => "Dismissed a request in the organization",
            };
            Described::Row(Entry::new(format!("org-request:{}", request.id), decided))
        }
        Body::UndoAppAccessChange(_) => row("undo-app-access", "Undid a change to an app's access", settings("apps")),
        Body::DismissPipeStart(request) => about_agent(names, "pipe-start", &request.agent_id, |name| format!("Dismissed {name}'s pipe")),
        Body::ReportReply(request) => about_agent(names, "report-reply", &request.agent_id, |name| format!("Answered a report for {name}")),
        Body::InstallSpeechModel(_) => row("speech-model", "Installed voice recognition", settings("general")),
        Body::RemoveSpeechModel(_) => row("speech-model-removed", "Removed voice recognition", settings("general")),
        Body::RetryVoiceMessage(request) => {
            about_agent(names, "voice-retry", &request.agent_id, |name| format!("Tried a voice message to {name} again"))
        }
        Body::DiscardVoiceMessage(request) => {
            about_agent(names, "voice-discard", &request.agent_id, |name| format!("Discarded a voice message to {name}"))
        }
        Body::AddGoal(request) => about_agent(names, "goal-add", &request.agent_id, |name| format!("Added to {name}'s checklist")),
        Body::UpdateGoal(request) => {
            let changed = if request.remove { "Removed from" } else { "Changed" };
            about_agent(names, &format!("goal:{changed}"), &request.agent_id, |name| {
                if request.remove { format!("Removed an item from {name}'s checklist") } else { format!("Changed {name}'s checklist") }
            })
        }
        Body::SetSpendCap(request) => {
            agent_settings(names, "spend-cap", &request.agent_id, |name| format!("Changed {name}'s spending limit"))
        }
        Body::SetReportReader(request) => {
            agent_settings(names, "report-reader", &request.agent_id, |name| format!("Changed whether {name} reads reports"))
        }
        Body::TryAgainNow(request) => about_agent(names, "try-again", &request.agent_id, |name| format!("Had {name} try again now")),
        Body::ContinueOnAlternative(request) => {
            about_agent(names, "alternative", &request.agent_id, |name| format!("Moved {name} to another model for now"))
        }
        Body::SwitchBack(request) => about_agent(names, "switch-back", &request.agent_id, |name| format!("Moved {name} back to its model")),
        Body::UndoModelChange(_) => row("undo-model", "Undid a model change", Place::default()),
        Body::ForkConversation(request) => {
            about_agent(names, "fork", &request.agent_id, |name| format!("Went back in {name}'s conversation"))
        }
        Body::SwitchBranch(request) => {
            about_agent(names, "branch", &request.agent_id, |name| format!("Switched {name}'s conversation to another version"))
        }
        Body::DeleteBranch(request) => {
            about_agent(names, "branch-delete", &request.agent_id, |name| format!("Deleted a version of {name}'s conversation"))
        }
        Body::ConfirmMove(_) => row("move-confirm", "Confirmed the move to another computer", settings("general")),
        Body::CancelMove(_) => row("move-cancel", "Cancelled the move to another computer", settings("general")),
        Body::FreezeMove(_) => row("move-freeze", "Finished the move to another computer now", settings("general")),
        Body::ShowRecoveryCodes(request) => {
            about_agent(names, "recovery-codes", &request.agent_id, |name| format!("Showed recovery codes {name} saved"))
        }
        Body::KeepRecoveryCodes(request) => {
            about_agent(names, "recovery-codes-keep", &request.agent_id, |name| format!("Kept recovery codes from {name}"))
        }
        Body::PaymentOpened(request) => {
            about_agent(names, "payment", &request.agent_id, |name| format!("Opened a payment page from {name}"))
        }
        Body::SetAgentContained(request) => agent_settings(names, "contained", &request.agent_id, |name| {
            if request.contained { format!("Turned on containment for {name}") } else { format!("Turned off containment for {name}") }
        }),

        // Comments on files.
        Body::CreateThread(request) => about_agent(names, "comment", &request.agent_id, |name| format!("Commented on a file for {name}")),
        Body::ReplyThread(_) => row("comment-reply", "Replied to a comment", Place::default()),
        Body::EditComment(_) => row("comment-edit", "Edited a comment", Place::default()),
        Body::DeleteComment(_) => row("comment-delete", "Deleted a comment", Place::default()),
        Body::SetThreadStatus(request) => row(
            if request.resolved { "comment-resolve" } else { "comment-reopen" },
            if request.resolved { "Resolved a comment" } else { "Reopened a comment" },
            Place::default(),
        ),
        Body::ReaddressThread(request) => {
            about_agent(names, "comment-readdress", &request.agent_id, |name| format!("Gave a comment to {name}"))
        }
        Body::SendComments(request) => about_agent(names, "comments-send", &request.agent_id, |name| format!("Sent comments to {name}")),
        Body::DecideSuggestion(request) => {
            let decided = if request.accept { "Accepted" } else { "Rejected" };
            row(&format!("suggestion:{decided}"), &format!("{decided} a suggested change"), Place::default())
        }
        Body::SaveInkLayer(request) => {
            let name = std::path::Path::new(&request.path)
                .file_name()
                .map_or_else(|| request.path.clone(), |name| name.to_string_lossy().into_owned());
            Described::Row(
                Entry::new(format!("ink:{}", request.path), format!("Drew on {name}"))
                    .bold([name])
                    .at(Place::new(Kind::File, &request.path)),
            )
        }
        Body::DeleteInkLayer(_) => row("ink-delete", "Deleted a drawing", Place::default()),
        Body::CreateSketch(request) => {
            let name = request.name.clone();
            Described::Row(Entry::new("sketch", format!("Started a drawing, {name}")).bold([name]))
        }
        Body::DeleteSealedCopy(request) => {
            let name = std::path::Path::new(&request.path)
                .file_name()
                .map_or_else(|| request.path.clone(), |name| name.to_string_lossy().into_owned());
            Described::Row(
                Entry::new(format!("sealed-copy:{}", request.path), format!("Deleted a sealed copy of {name}"))
                    .bold([name])
                    .at(Place::new(Kind::File, &request.path)),
            )
        }

        // Chats.
        Body::CreateChat(_) => row("chat-create", "Started a chat", Place::default()),
        Body::SendChatMessage(request) => {
            let name = names.chat(&request.chat_id);
            Described::Row(
                Entry::new(format!("chat-message:{}", request.chat_id), "Sent a message in a chat")
                    .many("Sent {n} messages in a chat")
                    .about(name)
                    .at(Place::new(Kind::Chat, &request.chat_id)),
            )
        }
        Body::StopChat(request) => Described::Row(
            Entry::new("chat-stop", "Stopped a chat").about(names.chat(&request.chat_id)).at(Place::new(Kind::Chat, &request.chat_id)),
        ),
        Body::DeleteChat(request) => Described::Row(Entry::new("chat-delete", "Deleted a chat").about(names.chat(&request.chat_id))),
        Body::RenameChat(request) => Described::Row(
            Entry::new("chat-rename", "Renamed a chat").about(names.chat(&request.chat_id)).at(Place::new(Kind::Chat, &request.chat_id)),
        ),
        Body::SetChatModel(request) => Described::Row(
            Entry::new("chat-model", "Changed a chat's model")
                .about(names.chat(&request.chat_id))
                .at(Place::new(Kind::Chat, &request.chat_id)),
        ),

        // Projects and folders.
        Body::CreateProject(request) => {
            let name = request.name.clone();
            Described::Row(Entry::new("project-create", format!("Created the project {name}")).bold([name]))
        }
        Body::UpdateProject(request) => {
            let name = names.project(&request.project_id);
            let text = match (request.archived, &request.name) {
                (Some(true), _) => format!("Archived {name}"),
                (Some(false), _) => format!("Unarchived {name}"),
                (None, Some(_)) => format!("Renamed the project {name}"),
                (None, None) if request.brief.is_some() => format!("Changed the brief of {name}"),
                (None, None) => return Described::Nothing,
            };
            Described::Row(
                Entry::new(format!("project:{}", request.project_id), text).bold([name]).at(Place::new(Kind::Project, &request.project_id)),
            )
        }
        Body::SetLandHold(request) => {
            let name = names.project(&request.project_id);
            let target = if request.target.trim().is_empty() { "the main branch" } else { request.target.trim() };
            let text = if request.off { format!("Lifted the hold on landing in {name}") } else { format!("Held landing on {target} in {name}") };
            Described::Row(
                Entry::new(format!("land-hold:{}", request.project_id), text).bold([name]).at(Place::new(Kind::Project, &request.project_id)),
            )
        }
        Body::DeleteProject(request) => {
            let name = names.project(&request.project_id);
            Described::Row(Entry::new(format!("project-delete:{}", request.project_id), format!("Deleted the project {name}")).bold([name]))
        }
        Body::CreateFolder(request) => {
            let name = names.project(&request.project_id);
            Described::Row(
                Entry::new("folder-create", format!("Added a folder to {name}"))
                    .bold([name])
                    .at(Place::new(Kind::Project, &request.project_id)),
            )
        }
        Body::UpdateFolder(request) => {
            let name = names.project(&request.project_id);
            Described::Row(
                Entry::new("folder", format!("Changed a folder of {name}")).bold([name]).at(Place::new(Kind::Project, &request.project_id)),
            )
        }
        Body::DeleteFolder(request) => {
            let name = names.project(&request.project_id);
            Described::Row(
                Entry::new("folder-delete", format!("Removed a folder from {name}"))
                    .bold([name])
                    .at(Place::new(Kind::Project, &request.project_id)),
            )
        }
        Body::ClearBuildCache(_) => row("build-cache", "Cleared build files", settings("general")),

        // Settings.
        Body::UpdateSettings(_) => row("settings", "Changed settings", settings("general")),
        Body::RestoreSettings(_) => row("settings-restore", "Restored settings", settings("general")),
        Body::InstallUpdate(_) => row("update", "Installed an update", settings("general")),
        Body::SetKeepAwake(request) => {
            row("keep-awake", if request.on { "Turned on Keep awake" } else { "Turned off Keep awake" }, settings("general"))
        }
        Body::SetCommandContainment(request) => row(
            "containment",
            if request.on { "Turned on Contain agents' commands" } else { "Turned off Contain agents' commands" },
            settings("security"),
        ),
        Body::SetLidClosed(request) => row(
            "lid-closed",
            if request.on { "Turned on running with the lid closed" } else { "Turned off running with the lid closed" },
            settings("general"),
        ),
        Body::SetUsageAutoContinue(request) => row(
            "auto-continue",
            if request.on { "Turned on Continue automatically" } else { "Turned off Continue automatically" },
            settings("providers"),
        ),
        Body::SetAttribution(request) => row(
            "attribution",
            if request.on { "Turned on credit for Claktory" } else { "Turned off credit for Claktory" },
            settings("general"),
        ),
        Body::SetShortcut(request) => {
            let name = match request.action.as_str() {
                "back" => "Back",
                "forward" => "Forward",
                other => other,
            };
            let text = if request.reset { format!("Put back the shortcuts for {name}") } else { format!("Changed the shortcuts for {name}") };
            row(&format!("shortcut:{}", request.action), &text, settings("shortcuts"))
        }
        Body::SetDiagnostics(_) => row("diagnostics", "Changed diagnostics", settings("general")),
        Body::SetFileCache(_) => row("file-cache", "Changed the file cache's size", settings("general")),
        Body::RestoreBackendService(_) => row("backend-service", "Restored Claktory's background service", settings("general")),
        Body::StopEngine(_) => row("stop-engine", "Stopped Claktory", Place::default()),
        Body::AddModel(request) => {
            let model = request.model.clone();
            Described::Row(
                Entry::new(format!("model-add:{model}"), format!("Added the model {model}")).bold([model]).at(settings("providers")),
            )
        }
        Body::StartLogin(request) => {
            let provider = request.provider_id.clone();
            Described::Row(
                Entry::new(format!("provider-sign-in:{provider}"), format!("Started signing in to {provider}"))
                    .bold([provider])
                    .at(settings("providers")),
            )
        }
        Body::SignOut(request) => {
            let provider = request.provider_id.clone();
            Described::Row(
                Entry::new(format!("provider-sign-out:{provider}"), format!("Signed out of {provider}"))
                    .bold([provider])
                    .at(settings("providers")),
            )
        }
        Body::MoveAccount(request) => {
            let provider = request.provider_id.clone();
            Described::Row(
                Entry::new(format!("provider-order:{provider}"), format!("Reordered {provider} accounts"))
                    .bold([provider])
                    .at(settings("providers")),
            )
        }
        Body::UpdateAccount(request) => {
            let provider = request.provider_id.clone();
            Described::Row(
                Entry::new(format!("provider-account:{provider}"), format!("Changed a {provider} account"))
                    .bold([provider])
                    .at(settings("providers")),
            )
        }
        Body::RegisterNotifications(_) => {
            row("notifications-register", "Turned on notifications on this device", settings("notifications"))
        }
        Body::SendTestNotification(_) => row("notifications-test", "Sent a test notification", settings("notifications")),
        Body::ReadAlerts(request) => Described::Row(
            Entry::new("alerts-read", if request.ids.len() == 1 { "Marked an alert read" } else { "Marked alerts read" })
                .at(Place::default()),
        ),

        // Secrets.
        Body::CreateVault(_) => row("vault-create", "Set up Secrets", settings("secrets")),
        Body::UnlockVault(_) => row("vault-unlock", "Unlocked Secrets", settings("secrets")),
        Body::LockVaultSession(_) => row("vault-lock", "Locked Secrets", settings("secrets")),
        Body::CreateSecret(request) => {
            let name = request.name.clone();
            Described::Row(
                Entry::new(format!("secret-add:{name}"), format!("Added the secret {name}")).bold([name]).at(settings("secrets")),
            )
        }
        Body::ImportEnv(request) => {
            let name = request.name.clone();
            Described::Row(
                Entry::new(format!("secret-import:{name}"), format!("Added the secret {name}")).bold([name]).at(settings("secrets")),
            )
        }
        Body::UpdateSecret(request) => {
            let name = names.secret(&request.id);
            Described::Row(
                Entry::new(format!("secret-change:{}", request.id), format!("Changed the secret {name}"))
                    .bold([name])
                    .at(Place::new(Kind::Secret, &request.id)),
            )
        }
        Body::DeleteSecret(request) => {
            let name = names.secret(&request.id);
            Described::Row(
                Entry::new(format!("secret-delete:{}", request.id), format!("Deleted the secret {name}"))
                    .bold([name])
                    .at(settings("secrets")),
            )
        }
        Body::GrantSecret(request) => {
            let (secret, agent) = (names.secret(&request.id), names.agent(&request.agent_id));
            let text = if request.fill_only {
                format!("Gave {agent} {secret}, to fill only")
            } else {
                format!("Gave {agent} the secret {secret}")
            };
            Described::Row(
                Entry::new(format!("secret-give:{}:{}", request.id, request.agent_id), text)
                    .bold([agent, secret])
                    .at(Place::new(Kind::Secret, &request.id)),
            )
        }
        Body::RevokeSecret(request) => {
            let (secret, agent) = (names.secret(&request.id), names.agent(&request.agent_id));
            Described::Row(
                Entry::new(
                    format!("secret-take:{}:{}", request.id, request.agent_id),
                    format!("Took the secret {secret} back from {agent}"),
                )
                .bold([secret, agent])
                .at(Place::new(Kind::Secret, &request.id)),
            )
        }
        Body::RevealSecret(request) => {
            let name = names.secret(&request.id);
            Described::Row(
                Entry::new(format!("secret-show:{}", request.id), format!("Showed the secret {name}"))
                    .bold([name])
                    .at(Place::new(Kind::Secret, &request.id)),
            )
        }
        Body::SetSecretAskEachTime(request) => {
            let name = names.secret(&request.id);
            Described::Row(
                Entry::new(format!("secret-ask:{}", request.id), format!("Changed when {name} asks"))
                    .bold([name])
                    .at(Place::new(Kind::Secret, &request.id)),
            )
        }
        Body::SetSecretSites(request) => {
            let name = names.secret(&request.id);
            Described::Row(
                Entry::new(format!("secret-sites:{}", request.id), format!("Changed the sites {name} is for"))
                    .bold([name])
                    .at(Place::new(Kind::Secret, &request.id)),
            )
        }
        Body::ChangePassphrase(_) => row("passphrase", "Changed the passphrase of Secrets", settings("secrets")),
        Body::NewRecoveryKey(_) => row("recovery-key", "Made a new recovery key", settings("secrets")),
        Body::ShowRecoveryKey(_) => row("recovery-key-show", "Showed the recovery key", settings("secrets")),
        Body::ConfirmRecoveryKey(_) => row("recovery-key-confirm", "Confirmed the recovery key", settings("secrets")),
        Body::PublishRecoveryKey(_) => row("recovery-key-publish", "Made a recovery key for the account", settings("secrets")),
        Body::UseRecoveryKey(_) => row("recovery-key-use", "Used the recovery key", settings("secrets")),
        Body::SetVaultLockedMode(request) => row(
            "vault-locked-mode",
            if request.locked_mode { "Turned on locking Secrets" } else { "Turned off locking Secrets" },
            settings("secrets"),
        ),
        Body::StartConnect(request) => {
            let service = request.connector_id.clone();
            Described::Row(Entry::new(format!("connect:{service}"), format!("Connected {service}")).bold([service]).at(settings("secrets")))
        }
        Body::DismissConnectProposal(_) => row("connect-dismiss", "Dismissed a suggestion to connect a service", settings("secrets")),
        Body::DeriveSecret(request) => {
            let (from, name) = (names.secret(&request.secret_id), request.name.clone());
            Described::Row(
                Entry::new(format!("secret-derive:{name}"), format!("Made the secret {name} from {from}"))
                    .bold([name, from])
                    .at(settings("secrets")),
            )
        }
        Body::DisconnectService(request) => {
            let name = names.secret(&request.secret_id);
            Described::Row(
                Entry::new(format!("disconnect:{}", request.secret_id), format!("Disconnected {name}"))
                    .bold([name])
                    .at(settings("secrets")),
            )
        }

        // Computers agents are placed on.
        Body::AddComputer(request) if !request.computer_id.is_empty() => {
            row("computer-code", "Made a new code to join a computer", settings("computers"))
        }
        Body::AddComputer(_) => row("computer-add", "Added a computer for agents", settings("computers")),
        Body::RemoveComputer(_) => row("computer-remove", "Removed a computer", settings("computers")),
        Body::SetComputerHeavySlots(_) => row("computer-heavy-slots", "Changed how many builds a computer runs at once", settings("computers")),
        Body::JoinComputerOverSsh(_) => row("computer-ssh", "Started joining a computer over ssh", settings("computers")),
        Body::PlaceAgent(request) => {
            let name = names.agent(&request.agent_id);
            let line = match request.computer_id.as_str() {
                "" => format!("Brought {name} back to this computer"),
                _ => format!("Moved {name} to another computer"),
            };
            Described::Row(
                Entry::new(format!("place:{}", request.agent_id), line).bold([name]).at(Place::new(Kind::AgentSettings, &request.agent_id)),
            )
        }

        // Devices and the account.
        Body::CreatePairing(_) => row("pairing", "Made a code to add a device", settings("devices")),
        Body::ShowPairingCode(_) => row("pairing-show", "Showed a code to add a device", settings("devices")),
        Body::ApproveDevice(request) => {
            let name = names.device(&request.device_id);
            Described::Row(
                Entry::new(format!("allow:{}", request.device_id), format!("Allowed {name}"))
                    .bold([name])
                    .at(Place::new(Kind::Device, &request.device_id)),
            )
        }
        Body::DenyDevice(request) => {
            let name = names.device(&request.device_id);
            Described::Row(
                Entry::new(format!("deny:{}", request.device_id), format!("Turned away {name}"))
                    .bold([name])
                    .at(Place::new(Kind::Device, &request.device_id)),
            )
        }
        Body::UnpairDevice(request) => {
            let name = names.device(&request.device_id);
            Described::Row(
                Entry::new(format!("remove:{}", request.device_id), format!("Removed {name}"))
                    .bold([name])
                    .at(Place::new(Kind::Device, &request.device_id)),
            )
        }
        Body::ConfirmDevice(request) => {
            if request.device_id.is_empty() {
                row("confirm-self", "Confirmed this device", settings("devices"))
            } else {
                let name = names.device(&request.device_id);
                Described::Row(
                    Entry::new(format!("confirm:{}", request.device_id), format!("Confirmed {name}"))
                        .bold([name])
                        .at(Place::new(Kind::Device, &request.device_id)),
                )
            }
        }
        Body::VouchDevice(request) => {
            let name = request.name.clone();
            Described::Row(
                Entry::new(format!("vouch:{}", request.account_key), format!("Let {name} in")).bold([name]).at(settings("devices")),
            )
        }
        Body::UnpairAccountKey(_) => row("unpair-account", "Locked out a device on the account", settings("devices")),
        Body::RequestAddDevice(request) => {
            let name = request.name.clone();
            Described::Row(Entry::new("add-device", format!("Asked to add {name}")).bold([name]).at(settings("devices")))
        }
        Body::SetRemoteAccess(request) => {
            row("remote", if request.on { "Turned on remote access" } else { "Turned off remote access" }, settings("devices"))
        }
        Body::AccountSignIn(_) => row("account-code", "Asked for a code to sign in to the Claktory account", settings("account")),
        Body::AccountVerify(_) => row("account-sign-in", "Signed in to the Claktory account with a code", settings("account")),
        Body::UseUsageReset(request) => {
            let provider = request.provider_id.clone();
            Described::Row(
                Entry::new(format!("usage-reset:{provider}"), format!("Used a usage reset of {provider}"))
                    .bold([provider])
                    .at(settings("providers")),
            )
        }
        Body::SetHighlights(request) => {
            row("highlights", if request.on { "Turned highlights on" } else { "Turned highlights off" }, settings("general"))
        }
        Body::ShuffleAvatar(_) => row("avatar", "Changed your avatar's colours", settings("general")),
        Body::DismissProtectedPlace(request) => {
            let root = request.root.clone();
            Described::Row(Entry::new(format!("protected-dismiss:{root}"), format!("Dismissed the protected place {root}")).bold([root]))
        }
        Body::AccountSignOut(_) => row("account-sign-out", "Signed out of the Claktory account", settings("account")),
        Body::SetAccountService(_) => row("account-service", "Changed the account service", settings("account")),
        Body::AccountAuthorize(_) => row("account-authorize", "Asked to sign this Claktory in to the account", settings("account")),
        Body::StartMove(_) => row("move", "Started moving Claktory to another computer", settings("general")),
        Body::DeleteMovedCopy(_) => row("moved-copy", "Deleted the copy left after a move", settings("general")),

        // Pipes.
        Body::CreatePipeInvite(request) => {
            let name = request.name.clone();
            Described::Row(
                Entry::new("pipe-invite", format!("Made an invitation to the pipe {name}"))
                    .bold([name])
                    .at(Place::new(Kind::Project, &request.project_id)),
            )
        }
        Body::AcceptPipeInvite(request) => {
            let name = request.name.clone();
            Described::Row(
                Entry::new("pipe-accept", format!("Joined the pipe {name}"))
                    .bold([name])
                    .at(Place::new(Kind::Project, &request.project_id)),
            )
        }
        Body::ApprovePipe(request) => {
            let name = names.pipe(&request.pipe_id);
            let decided = if request.approve { "Approved" } else { "Declined" };
            Described::Row(
                Entry::new(format!("pipe-approve:{decided}:{}", request.pipe_id), format!("{decided} the pipe {name}"))
                    .bold([name])
                    .at(Place::new(Kind::Pipe, &request.pipe_id)),
            )
        }
        Body::UpdatePipe(request) => {
            let name = names.pipe(&request.pipe_id);
            Described::Row(
                Entry::new(format!("pipe:{}", request.pipe_id), format!("Changed the pipe {name}"))
                    .bold([name])
                    .at(Place::new(Kind::Pipe, &request.pipe_id)),
            )
        }
        Body::SetPipeState(request) => {
            let name = names.pipe(&request.pipe_id);
            let action = match request.action() {
                v1::PipeAction::Pause => "Paused",
                v1::PipeAction::Resume => "Resumed",
                v1::PipeAction::Close => "Closed",
                _ => "Changed",
            };
            Described::Row(
                Entry::new(format!("pipe-state:{action}:{}", request.pipe_id), format!("{action} the pipe {name}"))
                    .bold([name])
                    .at(Place::new(Kind::Pipe, &request.pipe_id)),
            )
        }
        Body::SendPipeMessage(request) => {
            let name = names.pipe(&request.pipe_id);
            Described::Row(
                Entry::new(format!("pipe-message:{}", request.pipe_id), format!("Sent a message in {name}"))
                    .many(format!("Sent {{n}} messages in {name}"))
                    .bold([name])
                    .at(Place::new(Kind::Pipe, &request.pipe_id)),
            )
        }
        Body::DecidePipeMessage(request) => {
            let name = names.pipe(&request.pipe_id);
            let decided = if request.allow { "Let through" } else { "Held back" };
            Described::Row(
                Entry::new(format!("pipe-decide:{decided}:{}", request.pipe_id), format!("{decided} a message in {name}"))
                    .bold([name])
                    .at(Place::new(Kind::Pipe, &request.pipe_id)),
            )
        }
        Body::AddPipeLiaison(request) => {
            let name = names.pipe(&request.pipe_id);
            Described::Row(
                Entry::new(format!("pipe-liaison:{}", request.pipe_id), format!("Added a liaison to {name}"))
                    .bold([name])
                    .at(Place::new(Kind::Pipe, &request.pipe_id)),
            )
        }
        Body::AcceptPipeIdentity(request) => {
            let name = names.pipe(&request.pipe_id);
            Described::Row(
                Entry::new(format!("pipe-identity:{}", request.pipe_id), format!("Accepted who's on the other side of {name}"))
                    .bold([name])
                    .at(Place::new(Kind::Pipe, &request.pipe_id)),
            )
        }
        Body::SetPipeForward(request) => {
            let name = names.pipe(&request.pipe_id);
            Described::Row(
                Entry::new(format!("pipe-forward:{}", request.pipe_id), format!("Changed the reports {name} passes on"))
                    .bold([name])
                    .at(Place::new(Kind::Pipe, &request.pipe_id)),
            )
        }
        Body::DecidePipeReports(request) => {
            let name = names.pipe(&request.pipe_id);
            let decided = if request.send { "Sent" } else { "Held back" };
            Described::Row(
                Entry::new(format!("pipe-reports:{decided}:{}", request.pipe_id), format!("{decided} reports in {name}"))
                    .bold([name])
                    .at(Place::new(Kind::Pipe, &request.pipe_id)),
            )
        }
        Body::SaveReportType(_) => row("report-type", "Saved a report type", Place::default()),
        Body::DeleteReportType(_) => row("report-type-delete", "Deleted a report type", Place::default()),
        Body::CreatePipeGroup(request) => {
            let name = request.name.clone();
            Described::Row(Entry::new("pipe-group", format!("Made the pipe group {name}")).bold([name]))
        }
        Body::RenamePipeGroup(_) => row("pipe-group-rename", "Renamed a pipe group", Place::default()),
        Body::DeletePipeGroup(_) => row("pipe-group-delete", "Deleted a pipe group", Place::default()),
        Body::CreateProjectGroup(request) => {
            let name = request.name.clone();
            Described::Row(Entry::new("project-group", format!("Made the project group {name}")).bold([name]))
        }
        Body::RenameProjectGroup(_) => row("project-group-rename", "Renamed a project group", Place::default()),
        Body::DeleteProjectGroup(_) => row("project-group-delete", "Deleted a project group", Place::default()),
        Body::SharePipeWebsite(request) => {
            let name = request.name.clone();
            Described::Row(Entry::new(format!("share:{name}"), format!("Shared the website {name} through a pipe")).bold([name]))
        }
        Body::StopPipeShare(_) => row("share-stop", "Stopped sharing a website", Place::default()),
        Body::OpenPipeShare(_) => row("share-open", "Opened a shared website", Place::default()),
        Body::HidePipeShare(request) => {
            row("share-hide", if request.hidden { "Hid a shared website" } else { "Showed a shared website again" }, Place::default())
        }
        Body::SetPipeShareExpiry(_) => row("share-expiry", "Changed how long a website stays shared", Place::default()),

        // Apps.
        Body::InstallLocalApp(request) => {
            if request.approve {
                row("app-install", "Installed an app", settings("apps"))
            } else {
                Described::Nothing
            }
        }
        Body::SetAppRunning(request) => {
            let name = names.app(&request.id);
            let text = if request.running { format!("Started the app {name}") } else { format!("Stopped the app {name}") };
            Described::Row(Entry::new(format!("app-running:{}", request.id), text).bold([name]).at(Place::new(Kind::App, &request.id)))
        }
        Body::SetAppUpdates(request) => {
            let name = names.app(&request.app_id);
            let text = if request.updates == v1::AppUpdates::NothingNew as i32 {
                format!("Let the app {name} update itself when nothing new is asked")
            } else {
                format!("Set the app {name} to ask before it updates")
            };
            Described::Row(Entry::new(format!("app-updates:{}", request.app_id), text).bold([name]).at(Place::new(Kind::App, &request.app_id)))
        }
        Body::UninstallApp(request) => {
            let name = names.app(&request.id);
            Described::Row(
                Entry::new(format!("app-uninstall:{}", request.id), format!("Uninstalled the app {name}"))
                    .bold([name])
                    .at(settings("apps")),
            )
        }
        Body::GrantApp(request) => {
            let (app, agent) = (names.app(&request.app_id), names.agent(&request.agent_id));
            Described::Row(
                Entry::new(format!("app-give:{}:{}", request.app_id, request.agent_id), format!("Gave {agent} the app {app}"))
                    .bold([agent, app])
                    .at(Place::new(Kind::App, &request.app_id)),
            )
        }
        Body::SubscribeApp(request) => {
            let name = names.app(&request.app_id);
            Described::Row(
                Entry::new(format!("app-subscribe:{}", request.app_id), format!("Changed who hears the app {name}"))
                    .bold([name])
                    .at(Place::new(Kind::App, &request.app_id)),
            )
        }
        Body::SetAppSecret(request) => {
            let name = names.app(&request.app_id);
            Described::Row(
                Entry::new(format!("app-secret:{}", request.app_id), format!("Set a secret of the app {name}"))
                    .bold([name])
                    .at(Place::new(Kind::App, &request.app_id)),
            )
        }
        Body::GrantAppSource(request) => {
            let name = names.app(&request.app_id);
            Described::Row(
                Entry::new(format!("app-source:{}", request.app_id), format!("Changed what the app {name} reads"))
                    .bold([name])
                    .at(Place::new(Kind::App, &request.app_id)),
            )
        }
        Body::AppViewAction(_) => row("app-action", "Used an app", Place::default()),

        // The agent's browser.
        Body::WatchAgentBrowser(request) => {
            if request.on {
                row("browser-watch", "Watched the browser", Place::default())
            } else {
                Described::Nothing
            }
        }
        Body::WatchAgentTab(request) => {
            if request.on {
                let name = names.agent(&request.agent_id);
                let place = agent_place(&request.agent_id);
                Described::Attempt(
                    Entry::new(format!("browser-tab-watch:{}", request.agent_id), format!("Watched {name}'s browser"))
                        .bold([name])
                        .at(place),
                )
            } else {
                Described::Nothing
            }
        }
        Body::TakeOverAgentBrowser(_) => row("browser-take", "Took over the browser", Place::default()),
        Body::HandBackAgentBrowser(_) => row("browser-hand-back", "Handed the browser back", Place::default()),
        Body::StopAgentBrowser(request) => about_agent(names, "browser-stop", &request.agent_id, |name| format!("Closed {name}'s browser")),
        Body::OpenAgentBrowser(_) => row("browser-open", "Opened Claktory's browser", Place::default()),
        Body::DeleteAgentBrowserData(request) => {
            about_agent(names, "browser-delete", &request.agent_id, |name| format!("Deleted {name}'s browser data"))
        }
        Body::OpenErrand(request) => {
            about_agent(names, "errand", &request.agent_id, |name| format!("Gave {name} an errand in the browser"))
        }
        Body::SignOutAgentBrowserAccount(request) => {
            let site = request.site.clone();
            about_agent(names, &format!("browser-sign-out:{site}"), &request.agent_id, |name| {
                format!("Signed {name}'s browser out of {site}")
            })
        }
        Body::ClearBrowserLog(_) => row("browser-log-clear", "Cleared the browser's log", Place::default()),
        Body::SetUpMacBrowser(_) => row("mac-browser", "Set up the browser on this Mac", settings("claktory's browser")),
        Body::CancelMacBrowserSetup(_) => row("mac-browser", "Cancelled setting up the browser on this Mac", settings("claktory's browser")),
        Body::RemoveMacBrowser(_) => row("mac-browser", "Removed the browser from this Mac", settings("claktory's browser")),
        Body::TestMacBrowserAgain(_) => row("mac-browser", "Tested the browser on this Mac again", settings("claktory's browser")),
        Body::SetBrowserHours(request) if request.agent_id.is_empty() => {
            row("browser-hours", "Changed browser hours", settings("claktory's browser"))
        }
        Body::SetBrowserHours(request) => about_agent(names, "browser-hours", &request.agent_id, |name| {
            if request.use_default {
                format!("Set {name}'s browser to the default hours")
            } else {
                format!("Changed {name}'s browser hours")
            }
        }),

        // Direct messages.
        Body::DmSend(_) => row("dm", "Sent a direct message", Place::default()),
    }
}

#[cfg(test)]
mod tests {
    use factory_protocol::v1::ClientMessage;
    use prost::Message as _;

    use super::*;

    /// Every request the protocol has, empty, by its field number.
    fn every_request() -> Vec<(u32, Body)> {
        (2..1000)
            .filter_map(|number: u32| {
                let mut bytes = Vec::new();
                prost::encoding::encode_key(number, prost::encoding::WireType::LengthDelimited, &mut bytes);
                bytes.push(0);
                ClientMessage::decode(bytes.as_slice()).ok()?.body.map(|body| (number, body))
            })
            .collect()
    }

    fn variant(body: &Body) -> String {
        let debug = format!("{body:?}");
        debug.split('(').next().unwrap_or_default().to_owned()
    }

    /// The requests that leave no row and open nothing: reading, the app's
    /// own layout, and a connection's plumbing. A request moved here, or a
    /// new one added here, must be added to this list too: a decision that
    /// the person would never look for it in Device activity.
    const NOTHING: &[&str] = &[
        "AccountResend",
        "AccountSignInCancel",
        "AgentBrowserFrameAck",
        "AgentBrowserInput",
        "AgentTabFrameAck",
        "AgentTabInput",
        "AnswerLogin",
        "AppsShown",
        "ArrangeAgent",
        "BrokerRun",
        "BrowserCapability",
        "BrowserGrant",
        "BrowserHeartbeat",
        "BrowserResult",
        "BrowserStop",
        "CancelConnect",
        "CancelLogin",
        "CancelPairing",
        "CancelUpload",
        "CheckForUpdates",
        "CheckPipeSharePort",
        "CheckProtectedPlaces",
        "CheckRecoveryKey",
        "CloseAppView",
        "DismissAllowNotice",
        "DismissMacBrowserOffer",
        "DiffReviewFile",
        "DismissNotificationsOffer",
        "DmAck",
        "DmEnrollLeaf",
        "DmFollow",
        "DmLeafOffer",
        "DmRoutes",
        "ExpandFolder",
        "FetchApp",
        "FinishConnect",
        "FinishUpload",
        "FocusProject",
        "GetChecklist",
        "GetHistoryEvents",
        "GetHistoryOverview",
        "GetTeamChecklist",
        "Hello",
        "LinkFollow",
        "LinkRequest",
        "LinkUnfollow",
        "ListAppFiles",
        "ListBranches",
        "ListBrowserLog",
        "ListConnectChoices",
        "ListErrandLog",
        "ListFolders",
        "ListInkLayers",
        "ListMonitorHistory",
        "ListMonitors",
        "ListNeedsYouHistory",
        "ListPipeReports",
        "ListQuietCopies",
        "ListSecretUses",
        "ListTasks",
        "ListThreads",
        "ListTimeZones",
        "LoadChatEntries",
        "LoadEntries",
        "LoadPipeMessages",
        "LoadUsage",
        "MoveProjectGroup",
        "OpenPanel",
        "PaneOpened",
        "PinAgent",
        "PinApp",
        "PreviewArrange",
        "PreviewEnv",
        "PreviewProjectFolder",
        "ProveAllowedDevice",
        "ProvidersShown",
        "ReadInkBlob",
        "ReadPipeInvite",
        "ReattachThread",
        "RefreshModels",
        "ResolveAgentPaths",
        "RestoreArrangement",
        "ScreenOpened",
        "SearchConversation",
        "SeeThreadComments",
        "SendDiagnostics",
        "SetActive",
        "SetAgentBrowserLocale",
        "SetAgentCollapsed",
        "SetAnswerHold",
        "SetChecklistLayout",
        "SetChecklistScope",
        "SetFocusLayout",
        "SetFocusMode",
        "SetFolderCollapsed",
        "SetLayout",
        "SetOnboarding",
        "SetPipeGroup",
        "SetPipeGroupCollapsed",
        "SetPresentation",
        "SetProjectCollapsed",
        "SetProjectGroup",
        "SetProjectGroupCollapsed",
        "SetZoom",
        "ShowAllFiles",
        "SkipAccountSignIn",
        "StartUpload",
        "TranscribeAudio",
        "UndoAnswer",
        "UnpinAgent",
        "UploadChunk",
        "ViewPanel",
        "WatchFiles",
        "WatchHistory",
        "WithdrawPairing",
    ];

    /// Every request is described, and only those in NOTHING leave no trace:
    /// one that changes something can't drop out of Device activity unseen.
    #[test]
    fn every_request_is_a_row_an_opening_or_named_as_nothing() {
        let requests = every_request();
        assert!(requests.len() > 250, "the protocol's requests, decoded: {}", requests.len());
        let mut nothing = Vec::new();
        for (number, body) in &requests {
            match described(None, body) {
                Described::Nothing => nothing.push(variant(body)),
                Described::Opened(place, _) => assert_ne!(place.kind, Kind::Unspecified, "{number}: {body:?} opens no place"),
                Described::Row(entry) | Described::Attempt(entry) => {
                    assert!(!entry.key.is_empty(), "{number}: {body:?} has no key");
                    assert!(!entry.text.is_empty(), "{number}: {body:?} has no words");
                }
            }
        }
        nothing.sort();
        // Empty, these change nothing: no target, no field, not on.
        nothing.retain(|name| {
            !["WatchTranscript", "UpdateProject", "InstallLocalApp", "WatchAgentBrowser", "WatchAgentTab"].contains(&name.as_str())
        });
        let mut expected: Vec<String> = NOTHING.iter().map(|name| (*name).to_owned()).collect();
        expected.sort();
        assert_eq!(nothing, expected);
    }

    /// A row names things, never what was in them.
    #[test]
    fn rows_hold_no_contents() {
        let words = "the words of the message";
        let requests = [
            Body::SendMessage(v1::SendMessage { agent_id: "bruno".into(), text: words.into(), ..Default::default() }),
            Body::SendChatMessage(v1::SendChatMessage { chat_id: "c1".into(), text: words.into(), ..Default::default() }),
            Body::UpdateAgent(v1::UpdateAgent { agent_id: "bruno".into(), prompt: Some(words.into()), ..Default::default() }),
            Body::AccountVerify(v1::AccountVerify { code: words.into() }),
        ];
        for body in requests {
            let Described::Row(entry) = described(None, &body) else { panic!("{body:?} is a row") };
            let all = format!("{} {} {:?} {}", entry.text, entry.text_many, entry.bold, entry.about);
            assert!(!all.contains(words), "{body:?}: {all}");
        }
    }
}
