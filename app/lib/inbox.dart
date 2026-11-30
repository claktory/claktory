// Needs you: everything that waits for the person's answer, across every
// agent, chat and pipe, in one place, so nothing waits buried in a conversation
// they don't read. Each is a bubble that opens to the card itself, with its
// real controls, so they answer without opening the conversation.
//
// The app keeps nothing of it: what waits is the backend's (each agent's,
// chat's and pipe's waiting_seqs), and each card is fetched as it is now,
// with LoadEntries for an agent's, LoadChatEntries for a chat's and
// LoadPipeMessages for a pipe's.
import 'dart:async' show Completer, FutureOr, Timer, unawaited;
import 'dart:math' as math;

import 'package:flutter/foundation.dart' show defaultTargetPlatform;
import 'package:flutter/scheduler.dart' show SchedulerBinding, SchedulerPhase;
import 'package:flutter/semantics.dart'
    show CustomSemanticsAction, FocusSemanticEvent;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'account_join.dart'
    show
        AccountJoinCard,
        JoinWatch,
        joinOpenLine,
        joinWords,
        joinsWaiting,
        watchJoins;
import 'account_page_approval.dart'
    show
        AccountPageCard,
        PageRequestWatch,
        pageRequestHead,
        pageRequestLine,
        pageRequestsWaiting,
        watchPageRequests;
import 'app_access_card.dart' show AppAccessCard, appAccessSummary;
import 'org/create_card.dart' show OrgCreateCard, orgCreateSummary;
import 'computer_request_card.dart'
    show ComputerRequestCard, computerRequestSummary;
import 'provider_request_card.dart'
    show ProviderRequestCard, providerRequestSummary;
import 'update_request_card.dart' show UpdateRequestCard, updateRequestSummary;
import 'card_answer.dart' show CardDrafts, UnderHead, cardKey;
import 'app_grant_card.dart' show AppGrantCard, appGrantSummary;
import 'approve_elsewhere.dart' show approvesElsewhere;
import 'ask_card.dart';
import 'command_card.dart' show CommandRunsShown;
import 'backend.dart';
import 'backend_service.dart'
    show
        BackendServiceRestore,
        backendByHand,
        backendServiceSummary,
        backendServiceTitle;
import 'browser/browser_view.dart'
    show BrowserScope, BrowserSessionCard, browserAssists;
import 'browser/session.dart' show browserHost;
import 'errands/mac_browser.dart'
    show MacBrowserOfferCard, macBrowserOfferBody, macBrowserOfferTitle;
import 'characters/character.dart';
import 'open_place.dart' show OpenItem, openTarget;
import 'chats.dart' show ChatGlyph, chatTitle, openChat;
import 'claktory_identity.dart' show claktoryName;
import 'connectors.dart' show ConnectProposalCard, serviceName;
import 'controls.dart';
import 'decision.dart' show CardLine, CardRow;
import 'find.dart';
import 'forms.dart' show archivedProjectOf, rivetIn;
import 'highlights.dart' show Glow;
import 'identity.dart';
import 'keep_awake_card.dart';
import 'lid_closed.dart' show LidClosedStuck, lidClosedStuck;
import 'mobile/drawer.dart' show largeText;
import 'mobile/header.dart';
import 'mobile/metrics.dart';
import 'mobile/platform_policy.dart' show PhonePlatformPolicy, PullStyle;
import 'mobile/pull_refresh.dart';
import 'move.dart' show BackendMove, MoveConfirmCard, MoveStatus, moveStatusOf;
import 'name_role_line.dart';
import 'needs_you_alerts.dart';
import 'needs_you_entries.dart';
import 'held_answers.dart';
import 'needs_you_focus.dart' show focusUrgent, heldCopy, openFocusMode;
import 'needs_you_hold.dart';
import 'needs_you_history.dart' show NeedsYouHistoryList, NeedsYouTabs;
import 'org_request_card.dart'
    show
        OrgRequestCard,
        orgNameOf,
        orgRequestGlyph,
        orgRequestOf,
        orgRequestTitle;
import 'pairing.dart' show AllowDeviceCard, deviceCallingItself;
import 'pairing_card.dart' show DevicePairingCard;
import 'pipe_start.dart' show PipeStartCard, pipeStartSummary;
import 'pane_chrome.dart' show InPane;
import 'people/chat_view.dart' show openDmChat;
import 'pipe_timeline.dart' show pipeItemKey, pipeLiaison;
import 'pipes.dart';
import 'protected_place_item.dart';
import 'protocol/factory/v1/factory.pb.dart';
import 'provider_wait_card.dart';
import 'review_tile.dart' show ReviewRowButton, openReviewOf, showsReviewButton;
import 'recovery_key.dart' show SaveRecoveryKeyForm;
import 'scope.dart';
import 'selection.dart' show CopyShape, SelectableArea, SelectionPane;
import 'secrets.dart'
    show
        SecretRequestCard,
        UnlockSecretsForm,
        secretOutcome,
        secretRequestSummary;
import 'transcript.dart' show ProposalCard, deviceGlyph;
import 'needs_you_unasked.dart' show UnaskedFold;
import 'usage.dart' show UsageRing, formatAge;
import 'visible_codes.dart' show nameInText, proseCodes;
import 'waiting.dart' show NeedsYouMark;
import 'windows_caption.dart' show CaptionGap;

/// What a thing that waits for the person is.
enum NeedsYouKind {
  /// A card in an agent's conversation (Agent.waiting_seqs).
  entry,

  /// A card in one of the person's chats (Chat.waiting_seqs): a proposal
  /// to Rivet.
  chat,

  /// A pipe waiting for the person's approval.
  pipeApproval,

  /// A pipe the loop breaker paused, for the person to continue.
  pipeLoop,

  /// A pipe whose other side is now confirmed as another account's
  /// (PipePeer.identity_change, #471 G7): its messages wait and agents
  /// can't send in it until the person trusts it again, whether or not an
  /// agent asked them to.
  pipeIdentity,

  /// A pipe's message held for the person (Pipe.waiting_seqs).
  pipeHeld,

  /// A message from a pipe's other side that no agent was told of, as the
  /// pipe has no lead (Pipe.unanswered_seqs): the person's to read, until
  /// an agent leads the pipe.
  pipeUnanswered,

  /// A provider refused to renew an account's sign-in
  /// (Account.sign_in_again): the person signs in to it again.
  signIn,

  /// The secrets are locked and agents have waited for them
  /// (VaultState.agents_waiting): the person unlocks them with the
  /// recovery key.
  vault,

  /// A move of this Claktory an agent started, its digits waiting for the
  /// person's own Confirm here (Workspace.move).
  move,

  /// The recovery key isn't confirmed saved yet
  /// (VaultState.recovery_key_unconfirmed): the person shows it, saves it
  /// and types back one group of it.
  recoveryKey,

  /// An agent's browser session waiting for the person to choose a tab on
  /// their Mac, or decline (Workspace.browser_sessions, pending).
  browser,

  /// Messages an agent proposed sending to a friend, waiting for the
  /// person to review them in that chat (Workspace.dm_sends), one item per
  /// agent and conversation.
  dmSend,

  /// Agents and chats waiting on a provider's usage limit or credit
  /// (Workspace.provider_waits, #343 U6), one item per provider: the ways
  /// forward for all of them.
  providerWait,

  /// A device waiting to be allowed on this Claktory
  /// (RemoteAccess.pending_devices): the person types the number its
  /// screen shows, or turns it away (#352 P4).
  device,

  /// Whether to keep this Mac awake while agents work, asked once on a
  /// laptop (Workspace.keep_awake.ask, #352 P1): yes or no, in the card.
  keepAwake,

  /// The backend runs without its background service, started by hand
  /// (Workspace.backend_service BY_HAND, friend bug #24): Restore, in the
  /// card.
  backendService,

  /// The Mac can't sleep with its lid closed although Claktory isn't
  /// keeping it awake (KeepAwake.lid_closed STUCK, #371): what fixes it.
  lidStuck,

  /// The one-time offer to run Claktory's browser on the Mac itself
  /// (MacBrowser.offer): an agent started the browser while it isn't set
  /// up there; Set up… or Not now, in the card.
  macBrowserOffer,

  /// A place macOS keeps from Claktory Agents (Documents, a volume…)
  /// refused it, with agents working there (ProtectedPlace.needs_you,
  /// permissions.md P2): Open System Settings, or OK.
  protectedPlace,

  /// A computer asks to join the person's Claktory account
  /// (ClaktoryAccount.authorizations_waiting): quiet, with no push or
  /// sound; its card fetches the request from the account service
  /// (account_join.dart) and has Decline and Approve.
  join,

  /// Something done on the account page (claktory.com/account) waits for
  /// a device's approval (ClaktoryAccount.page_approvals_waiting): its card
  /// fetches the request from the account service
  /// (account_page_approval.dart) and has Don't allow and the action.
  accountPage,

  /// An alert an agent (or Claktory) sent, kept until the person reads it
  /// (Workspace.alerts; Lucy's needs-you-cards.md §3.9): nothing to
  /// decide, so a light row of its own (needs_you_alerts.dart).
  alert,

  /// Three or more alerts from one agent (or Claktory), none urgent,
  /// folded into one row ([alertFoldAt]).
  alertGroup,

  /// The org Claktory's request to its admin (Workspace.org_requests): a
  /// device waiting, one signed in with another Google account, the door's
  /// notice, or someone who joined (org_request_card.dart).
  orgRequest,
}

/// One thing that waits for the person's answer.
class NeedsYouItem {
  const NeedsYouItem.entry(this.agentId, this.seq)
    : kind = NeedsYouKind.entry,
      chatId = '',
      pipeId = '',
      providerId = '',
      accountId = '',
      sessionId = '',
      conversationId = '';

  const NeedsYouItem.chat(this.chatId, this.seq)
    : kind = NeedsYouKind.chat,
      agentId = '',
      pipeId = '',
      providerId = '',
      accountId = '',
      sessionId = '',
      conversationId = '';

  const NeedsYouItem.pipe(this.kind, this.pipeId, {this.seq = 0})
    : agentId = '',
      chatId = '',
      providerId = '',
      accountId = '',
      sessionId = '',
      conversationId = '';

  const NeedsYouItem.signIn(this.providerId, this.accountId)
    : kind = NeedsYouKind.signIn,
      agentId = '',
      chatId = '',
      pipeId = '',
      seq = 0,
      sessionId = '',
      conversationId = '';

  const NeedsYouItem.move()
    : kind = NeedsYouKind.move,
      agentId = '',
      chatId = '',
      pipeId = '',
      providerId = '',
      accountId = '',
      seq = 0,
      sessionId = '',
      conversationId = '';

  const NeedsYouItem.vault()
    : kind = NeedsYouKind.vault,
      agentId = '',
      chatId = '',
      pipeId = '',
      providerId = '',
      accountId = '',
      seq = 0,
      sessionId = '',
      conversationId = '';

  const NeedsYouItem.recoveryKey()
    : kind = NeedsYouKind.recoveryKey,
      agentId = '',
      chatId = '',
      pipeId = '',
      providerId = '',
      accountId = '',
      seq = 0,
      sessionId = '',
      conversationId = '';

  const NeedsYouItem.browser(this.agentId, this.sessionId)
    : kind = NeedsYouKind.browser,
      chatId = '',
      pipeId = '',
      providerId = '',
      accountId = '',
      seq = 0,
      conversationId = '';

  const NeedsYouItem.providerWait(this.providerId)
    : kind = NeedsYouKind.providerWait,
      agentId = '',
      chatId = '',
      pipeId = '',
      accountId = '',
      seq = 0,
      sessionId = '',
      conversationId = '';

  const NeedsYouItem.lidStuck()
    : kind = NeedsYouKind.lidStuck,
      agentId = '',
      chatId = '',
      pipeId = '',
      providerId = '',
      accountId = '',
      seq = 0,
      sessionId = '',
      conversationId = '';

  const NeedsYouItem.keepAwake()
    : kind = NeedsYouKind.keepAwake,
      agentId = '',
      chatId = '',
      pipeId = '',
      providerId = '',
      accountId = '',
      seq = 0,
      sessionId = '',
      conversationId = '';

  const NeedsYouItem.backendService()
    : kind = NeedsYouKind.backendService,
      agentId = '',
      chatId = '',
      pipeId = '',
      providerId = '',
      accountId = '',
      seq = 0,
      sessionId = '',
      conversationId = '';

  const NeedsYouItem.macBrowserOffer()
    : kind = NeedsYouKind.macBrowserOffer,
      agentId = '',
      chatId = '',
      pipeId = '',
      providerId = '',
      accountId = '',
      seq = 0,
      sessionId = '',
      conversationId = '';

  const NeedsYouItem.dmSend(this.agentId, this.conversationId)
    : kind = NeedsYouKind.dmSend,
      chatId = '',
      pipeId = '',
      providerId = '',
      accountId = '',
      seq = 0,
      sessionId = '';

  /// An alert ([NeedsYouKind.alert]), from [agentId] ('' for Claktory's
  /// own); its id is its [sessionId].
  const NeedsYouItem.alert(this.agentId, this.sessionId)
    : kind = NeedsYouKind.alert,
      chatId = '',
      pipeId = '',
      providerId = '',
      accountId = '',
      seq = 0,
      conversationId = '';

  /// [agentId]'s alerts, folded ('' for Claktory's own).
  const NeedsYouItem.alertGroup(this.agentId)
    : kind = NeedsYouKind.alertGroup,
      chatId = '',
      pipeId = '',
      providerId = '',
      accountId = '',
      seq = 0,
      sessionId = '',
      conversationId = '';

  /// The place's root is its [sessionId].
  const NeedsYouItem.protectedPlace(this.sessionId)
    : kind = NeedsYouKind.protectedPlace,
      agentId = '',
      chatId = '',
      pipeId = '',
      providerId = '',
      accountId = '',
      seq = 0,
      conversationId = '';

  /// The request's id is its [sessionId].
  const NeedsYouItem.join(this.sessionId)
    : kind = NeedsYouKind.join,
      agentId = '',
      chatId = '',
      pipeId = '',
      providerId = '',
      accountId = '',
      seq = 0,
      conversationId = '';

  /// The request's id is its [sessionId].
  const NeedsYouItem.accountPage(this.sessionId)
    : kind = NeedsYouKind.accountPage,
      agentId = '',
      chatId = '',
      pipeId = '',
      providerId = '',
      accountId = '',
      seq = 0,
      conversationId = '';

  /// The waiting device's id is its [sessionId].
  const NeedsYouItem.device(this.sessionId)
    : kind = NeedsYouKind.device,
      agentId = '',
      chatId = '',
      pipeId = '',
      providerId = '',
      accountId = '',
      seq = 0,
      conversationId = '';

  /// The org request's id is its [sessionId].
  const NeedsYouItem.orgRequest(this.sessionId)
    : kind = NeedsYouKind.orgRequest,
      agentId = '',
      chatId = '',
      pipeId = '',
      providerId = '',
      accountId = '',
      seq = 0,
      conversationId = '';

  final NeedsYouKind kind;
  final String agentId;
  final String chatId;
  final String pipeId;

  /// The provider and account to sign in to again.
  final String providerId;
  final String accountId;

  /// The browser session waiting, the device, or the alert.
  final String sessionId;

  /// The direct-message conversation an agent's messages wait to go to.
  final String conversationId;

  /// The entry's seq in the agent's or chat's conversation, the held
  /// message's in the pipe's, or the checklist item's number.
  final int seq;

  /// Whether it's a card in a conversation, an agent's or a chat's.
  bool get isEntry => kind == NeedsYouKind.entry || kind == NeedsYouKind.chat;

  /// Whether it's one of a pipe's own: its approval, its pause, an account
  /// change, a held or unanswered message, under the pipe's head.
  bool get isPipe => pipeId.isNotEmpty;

  /// What tells it apart from every other.
  String get key => switch (kind) {
    NeedsYouKind.entry => 'agent:$agentId/$seq',
    NeedsYouKind.chat => 'chat:$chatId/$seq',
    NeedsYouKind.pipeHeld => 'pipe:$pipeId/$seq',
    NeedsYouKind.pipeUnanswered => 'pipe:$pipeId/unanswered/$seq',
    NeedsYouKind.pipeApproval => 'pipe:$pipeId/approval',
    NeedsYouKind.pipeLoop => 'pipe:$pipeId/loop',
    NeedsYouKind.pipeIdentity => 'pipe:$pipeId/identity',
    NeedsYouKind.signIn => 'signin:$providerId/$accountId',
    NeedsYouKind.vault => 'vault',
    NeedsYouKind.move => 'move',
    NeedsYouKind.recoveryKey => 'recoveryKey',
    NeedsYouKind.browser => 'browser:$sessionId',
    NeedsYouKind.dmSend => 'dm:$agentId/$conversationId',
    NeedsYouKind.providerWait => 'usage:$providerId',
    NeedsYouKind.device => 'device:$sessionId',
    NeedsYouKind.keepAwake => 'keepAwake',
    NeedsYouKind.backendService => 'backendService',
    NeedsYouKind.lidStuck => 'lidStuck',
    NeedsYouKind.macBrowserOffer => 'macBrowserOffer',
    NeedsYouKind.protectedPlace => 'protected:$sessionId',
    NeedsYouKind.join => 'join:$sessionId',
    NeedsYouKind.accountPage => 'accountPage:$sessionId',
    NeedsYouKind.alert => 'alert:$sessionId',
    NeedsYouKind.alertGroup => 'alerts:$agentId',
    NeedsYouKind.orgRequest => 'org:$sessionId',
  };

  /// An alert, or a fold of them: a row of its own, read rather than
  /// answered.
  bool get isAlert =>
      kind == NeedsYouKind.alert || kind == NeedsYouKind.alertGroup;

  /// Done in a click, with no card to open: signing in again, unlocking
  /// the secrets, saving the recovery key.
  bool get isAction =>
      kind == NeedsYouKind.signIn ||
      kind == NeedsYouKind.vault ||
      kind == NeedsYouKind.recoveryKey;
}

/// Everything that waits for the person now, agents' cards first in the
/// sidebar's order, then chats', then pipes', then sign-ins to renew and
/// locked secrets agents wait for. Archived projects' wait with them, out
/// of sight, as in the sidebar. A request whose answer its Claktory holds
/// for Undo (Workspace.held_answers) hides on every device meanwhile, even
/// while its agent still lists it as waiting.
List<NeedsYouItem> needsYouItems(Workspace workspace) {
  final items = _allNeedsYouItems(workspace);
  final held = workspace.heldAnswers;
  if (held.isEmpty) return items;
  return [
    for (final item in items)
      if (!held.any((answer) => heldAnswers(answer, item))) item,
  ];
}

List<NeedsYouItem> _allNeedsYouItems(Workspace workspace) {
  final archived = {
    for (final project in workspace.projects)
      if (project.archived) project.id,
  };
  return [
    for (final agent in workspace.agents)
      if (archivedProjectOf(workspace, agent) == null) ...[
        // A checklist item waiting on the person shows only as the card
        // asking about it, never on its own (Matt's ruling).
        for (final seq in agent.waitingSeqs)
          NeedsYouItem.entry(agent.id, seq.toInt()),
      ],
    for (final chat in workspace.chats)
      for (final seq in chat.waitingSeqs)
        NeedsYouItem.chat(chat.id, seq.toInt()),
    for (final pipe in workspace.pipes)
      if (!archived.contains(pipe.projectId)) ...[
        if (pipe.state == PipeState.PIPE_STATE_APPROVAL)
          NeedsYouItem.pipe(NeedsYouKind.pipeApproval, pipe.id),
        if (pipe.state == PipeState.PIPE_STATE_PAUSED &&
            pipe.paused == PipePause.PIPE_PAUSE_LOOP)
          NeedsYouItem.pipe(NeedsYouKind.pipeLoop, pipe.id),
        if (pipeAccountChanged(pipe))
          NeedsYouItem.pipe(NeedsYouKind.pipeIdentity, pipe.id),
        for (final seq in pipe.waitingSeqs)
          NeedsYouItem.pipe(NeedsYouKind.pipeHeld, pipe.id, seq: seq.toInt()),
        for (final seq in pipe.unansweredSeqs)
          NeedsYouItem.pipe(
            NeedsYouKind.pipeUnanswered,
            pipe.id,
            seq: seq.toInt(),
          ),
      ],
    for (final provider in workspace.providers)
      for (final account in provider.accounts)
        if (account.signInAgain) NeedsYouItem.signIn(provider.id, account.id),
    // Everyone waiting on a provider's limit or credit, one item each.
    for (final wait in workspace.providerWaits)
      NeedsYouItem.providerWait(wait.providerId),
    if (workspace.vault.agentsWaiting) const NeedsYouItem.vault(),
    if (workspace.vault.recoveryKeyUnconfirmed)
      const NeedsYouItem.recoveryKey(),
    // Asked once, on a laptop agents have worked on.
    if (workspace.keepAwake.ask) const NeedsYouItem.keepAwake(),
    // Started by hand: Restore hands it back to its service.
    if (backendByHand(workspace)) const NeedsYouItem.backendService(),
    // A laptop that can't sleep with its lid closed: factoryd notifies too.
    if (workspace.keepAwake.lidClosed == LidClosedState.LID_CLOSED_STUCK)
      const NeedsYouItem.lidStuck(),
    // Once, as an agent first starts the browser while the Mac can't run it.
    if (workspace.macBrowser.offer) const NeedsYouItem.macBrowserOffer(),
    // A place macOS refused agents, once per refusal; on every device, as
    // the Mac's own words say where to turn it on.
    for (final place in workspace.protectedPlaces)
      if (place.needsYou) NeedsYouItem.protectedPlace(place.root),
    // A computer asking to join the account: the Claktory only rings the
    // bell; the request itself comes from the account service.
    for (final id in joinsWaiting(workspace)) NeedsYouItem.join(id),
    // Something on the account page waiting for a device's approval: the
    // same, the request from the account service.
    for (final request in pageRequestsWaiting(workspace))
      NeedsYouItem.accountPage(request.id),
    // Also floating over the window on every device (MoveGate).
    if (workspace.hasMove() && moveStatusOf(workspace.move).awaitsPerson)
      const NeedsYouItem.move(),
    // Only while it waits for the person's choice on their Mac; running,
    // it shows in its agent's conversation.
    for (final session in workspace.browserSessions)
      if (session.state == 'pending' &&
          workspace.agents.any(
            (agent) =>
                agent.id == session.agentId &&
                archivedProjectOf(workspace, agent) == null,
          ))
        NeedsYouItem.browser(session.agentId, session.id),
    // An agent's messages to a friend, one item per agent and friend.
    for (final send in {
      for (final send in workspace.dmSends)
        if (workspace.agents.any(
          (agent) =>
              agent.id == send.agentId &&
              archivedProjectOf(workspace, agent) == null,
        ))
          (send.agentId, send.conversationId),
    })
      NeedsYouItem.dmSend(send.$1, send.$2),
    // Devices waiting to be allowed, one item each.
    for (final device in workspace.remote.pendingDevices)
      NeedsYouItem.device(device.deviceId),
    // The org Claktory's requests to its admin, one item each.
    for (final request in workspace.orgRequests)
      NeedsYouItem.orgRequest(request.id),
    // Alerts, urgent ones first: urgent ones alone, the rest folded by who
    // sent them from three on (§3.9). Where each goes in a list is the
    // list's (urgent above the cards, the rest under them).
    ...alertItems(workspace),
  ];
}

/// The device [item] is about, while it waits.
PendingDevice? pendingDeviceOf(Workspace workspace, NeedsYouItem item) =>
    workspace.remote.pendingDevices
        .where((device) => device.deviceId == item.sessionId)
        .firstOrNull;

/// The messages [item] stands for, oldest first, while the backend lists
/// them: never their text, only whom they go to.
List<DmSendWaiting> dmSendsOf(Workspace workspace, NeedsYouItem item) => [
  for (final send in workspace.dmSends)
    if (send.agentId == item.agentId &&
        send.conversationId == item.conversationId)
      send,
];

/// What a waiting agent message asks (Trish's words): "Send June's message
/// to Ana?", "Send 3 messages from June to Ana?"; the friend by their tag
/// when they have no name.
String dmSendSummary(Workspace workspace, NeedsYouItem item) {
  final sends = dmSendsOf(workspace, item);
  if (sends.isEmpty) return 'No longer needs you';
  final agent = workspace.agents
      .where((agent) => agent.id == item.agentId)
      .firstOrNull;
  // With their tag, which they can't choose, as the chat's header: a
  // name alone could be anyone's (Fugo).
  final send = sends.first;
  final named = send.friendName.trim();
  final friend = named.isNotEmpty && send.friendTag.isNotEmpty
      ? '$named · ${send.friendTag}'
      : named.isNotEmpty
      ? named
      : send.friendTag.isNotEmpty
      ? send.friendTag
      : 'your friend';
  final name = agent?.name ?? '';
  if (sends.length > 1) {
    return 'Send ${sends.length} messages from '
        '${name.isEmpty ? 'your agent' : name} to $friend?';
  }
  return "Send ${name.isEmpty ? 'your agent' : "$name's"} message to "
      '$friend?';
}

/// The checklist items the card at [seq] in [agentId]'s conversation asks
/// about (WaitingItem.card_agent_id and card_seq), each with the agent
/// whose checklist holds it.
List<({String checklistAgentId, WaitingItem item})> cardItemsOf(
  Workspace workspace,
  String agentId,
  int seq,
) => [
  for (final agent in workspace.agents)
    for (final waiting in agent.waitingItems)
      if (waiting.cardSeq != 0 &&
          waiting.cardSeq.toInt() == seq &&
          (waiting.cardAgentId.isEmpty ? agent.id : waiting.cardAgentId) ==
              agentId)
        (checklistAgentId: agent.id, item: waiting),
];

/// The context above a card about a checklist item: "On its checklist:
/// Pick the icon", or "On Bruno's checklist: …" when the item is on
/// another agent's checklist than the conversation the card is in.
String cardItemWords(
  Workspace workspace, {
  required String checklistAgentId,
  required String cardAgentId,
  required WaitingItem item,
}) {
  // The agent's words, so what reorders them shows by its code (Fugo).
  final text = proseCodes(item.text);
  if (checklistAgentId == cardAgentId) return 'On its checklist: $text';
  final name =
      workspace.agents
          .where((agent) => agent.id == checklistAgentId)
          .firstOrNull
          ?.name ??
      checklistAgentId;
  return "On $name's checklist: $text";
}

/// The browser session [item] waits on, while the backend lists it.
BrowserSession? browserSessionOf(Workspace workspace, NeedsYouItem item) {
  for (final session in workspace.browserSessions) {
    if (session.id == item.sessionId) return session;
  }
  return null;
}

/// The provider and account [item] asks to sign in to again, while it
/// still does.
({Provider provider, Account account})? signInOf(
  Workspace workspace,
  NeedsYouItem item,
) {
  for (final provider in workspace.providers) {
    if (provider.id != item.providerId) continue;
    for (final account in provider.accounts) {
      if (account.id == item.accountId) {
        return (provider: provider, account: account);
      }
    }
  }
  return null;
}

/// The account [item] asks to sign in to again.
Account? signInAccount(Workspace workspace, NeedsYouItem item) =>
    signInOf(workspace, item)?.account;

/// What a sign-in to renew says: whose expired, and what agents do
/// meanwhile, using the provider's other accounts or waiting.
String signInAgainText(Provider provider, Account account) {
  final who = account.label.isEmpty ? 'This account' : account.label;
  final others = provider.accounts.any(
    (other) => other.id != account.id && !other.signInAgain,
  );
  return "$who's sign-in expired. "
      '${others ? 'Agents use your other accounts meanwhile.' : 'Agents on its models wait until you sign in.'}';
}

/// Since when one of Claktory's own items has waited, in ms since 1970, as
/// the backend first saw it raised; 0 when it doesn't say (raised before
/// it kept the time, or not Claktory's own), which shows no time.
int claktoryItemSince(
  Workspace workspace,
  NeedsYouItem item,
) => switch (item.kind) {
  NeedsYouKind.providerWait =>
    providerWaitOf(workspace, item.providerId)?.sinceMs.toInt() ?? 0,
  NeedsYouKind.signIn =>
    signInOf(workspace, item)?.account.signInAgainMs.toInt() ?? 0,
  NeedsYouKind.vault => workspace.vault.agentsWaitingSinceMs.toInt(),
  NeedsYouKind.recoveryKey =>
    workspace.vault.recoveryKeyUnconfirmedSinceMs.toInt(),
  NeedsYouKind.keepAwake => workspace.keepAwake.askSinceMs.toInt(),
  NeedsYouKind.lidStuck => workspace.keepAwake.lidClosedStuckSinceMs.toInt(),
  NeedsYouKind.backendService => workspace.backendService.byHandSinceMs.toInt(),
  NeedsYouKind.protectedPlace =>
    protectedPlaceAt(workspace, item.sessionId)?.needsYouSinceMs.toInt() ?? 0,
  NeedsYouKind.orgRequest =>
    orgRequestOf(workspace, item.sessionId)?.sinceMs.toInt() ?? 0,
  _ => 0,
};

/// Whether what began waiting at [ms] has waited a day or more by [now]:
/// its age then stands out.
bool waitedADay(int ms, DateTime now) =>
    now.difference(DateTime.fromMillisecondsSinceEpoch(ms)).inDays >= 1;

/// How many things wait for the person, everywhere.
int needsYouCount(Workspace workspace) =>
    needsYouItems(workspace).where((item) => !item.isAlert).length +
    unreadAlerts(workspace);

/// What the count says to a screen reader.
String needsYouLabel(int count) => count == 1
    ? 'Something is waiting for your answer'
    : '$count things are waiting for your answer';

/// Needs you on History, what the person already decided: the sidebar's
/// row with nothing waiting, and Search's History. A Needs you already
/// showing switches to it where it is.
void openNeedsYouHistory(BuildContext context) {
  AppScope.of(context).needsYouHistoryNow.value = true;
  if (!AppScope.pageShown(context, AppPage.inbox)) {
    AppScope.openPage(context, AppPage.inbox);
  }
}

/// The Needs you page: on a Mac a pane beside the conversation (or the
/// agent view's place, with no agent), on a phone a page of its own.
class InboxView extends StatefulWidget {
  const InboxView({super.key, this.onOpen});

  /// What a tap on a request does instead of opening it in place: an
  /// iPhone's (and a narrow iPad's) opens it alone on its own screen
  /// (#599, needs-you-cards.md §4.5), as [NeedsYouList.onOpen].
  final FutureOr<void> Function(NeedsYouItem item)? onOpen;

  @override
  State<InboxView> createState() => _InboxViewState();
}

class _InboxViewState extends State<InboxView> {
  /// The list's refresh, for the title to offer VoiceOver and TalkBack,
  /// which can't pull ([NeedsYouList.refresh]).
  final _refresh = ValueNotifier<Future<void> Function()?>(null);

  @override
  void dispose() {
    _following?.needsYouHistoryNow.removeListener(_toHistory);
    _refresh.dispose();
    super.dispose();
  }

  /// The phone's title, where VoiceOver goes once the last request is
  /// answered.
  final _title = GlobalKey();

  /// Whether it shows History, what the person already decided, in place
  /// of what waits. Each opening starts at what waits, unless the person
  /// just opened a History row (Backend.needsYouHistoryNext) or asked for
  /// History ([openNeedsYouHistory]).
  late var _history = () {
    final backend = AppScope.of(context);
    final next =
        backend.needsYouHistoryNext || backend.needsYouHistoryNow.value;
    backend.needsYouHistoryNext = false;
    backend.needsYouHistoryNow.value = false;
    return next;
  }();

  /// The Claktory whose [Backend.needsYouHistoryNow] it follows.
  Backend? _following;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final backend = AppScope.of(context);
    if (backend == _following) return;
    _following?.needsYouHistoryNow.removeListener(_toHistory);
    _following = backend..needsYouHistoryNow.addListener(_toHistory);
  }

  void _toHistory() {
    final asked = _following?.needsYouHistoryNow;
    if (asked == null || !asked.value) return;
    asked.value = false;
    setState(() => _history = true);
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    void close() => AppScope.closePage(context);
    final inPane = InPane.of(context);
    return CallbackShortcuts(
      bindings: {const SingleActivator(LogicalKeyboardKey.escape): close},
      child: FocusScope(
        autofocus: !inPane,
        // A click on its header or tabs makes its list the one ⌘A selects.
        child: SelectionPane(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (!inPane)
                isPhoneLayout(context)
                    ? PhoneHeader(
                        leading: HeaderButton.back(onTap: close),
                        title: ValueListenableBuilder(
                          valueListenable: _refresh,
                          builder: (context, refresh, title) => Semantics(
                            key: _title,
                            container: true,
                            header: true,
                            customSemanticsActions: refresh == null || _history
                                ? null
                                : {
                                    const CustomSemanticsAction(
                                      label: 'Refresh',
                                    ): () =>
                                        unawaited(refresh()),
                                  },
                            child: title,
                          ),
                          child: Text(
                            'Needs you',
                            style: PhoneType.emphasis.copyWith(
                              color: palette.text,
                            ),
                          ),
                        ),
                      )
                    : WindowDrag(
                        child: Container(
                          height: titleBarHeight,
                          padding: const EdgeInsets.only(
                            left: Space.xl,
                            right: Space.m,
                          ),
                          decoration: BoxDecoration(
                            border: Border(
                              bottom: BorderSide(color: palette.hairline),
                            ),
                          ),
                          child: CaptionGap(
                            child: Row(
                              children: [
                                // At the largest text in a narrow window it
                                // ends in "…" rather than pushing Done off.
                                Expanded(
                                  child: Text(
                                    'Needs you',
                                    maxLines: 1,
                                    overflow: TextOverflow.ellipsis,
                                    style: TypeScale.of(context).label.copyWith(
                                      color: palette.text,
                                      fontWeight: FontWeight.w600,
                                    ),
                                  ),
                                ),
                                Button(label: 'Done', onPressed: close),
                              ],
                            ),
                          ),
                        ),
                      ),
              // What waits, or what was already decided.
              Padding(
                padding: isPhoneLayout(context)
                    ? const EdgeInsets.fromLTRB(Space.l, Space.s, Space.l, 0)
                    : const EdgeInsets.fromLTRB(Space.xl, Space.m, Space.xl, 0),
                child: Align(
                  alignment: Alignment.topCenter,
                  child: ConstrainedBox(
                    constraints: const BoxConstraints(maxWidth: 640),
                    child: Builder(
                      builder: (context) {
                        final tabs = NeedsYouTabs(
                          history: _history,
                          choose: (history) =>
                              setState(() => _history = history),
                        );
                        final focus = !_history && focusModeHere(context);
                        // A narrow iPad's tabs take the width: at the
                        // largest text, Focus mode goes under them, at the
                        // end.
                        if (focus &&
                            isPhoneLayout(context) &&
                            largeText(context)) {
                          return Column(
                            crossAxisAlignment: CrossAxisAlignment.stretch,
                            children: [
                              tabs,
                              const Align(
                                alignment: Alignment.centerRight,
                                child: FocusModeButton(),
                              ),
                            ],
                          );
                        }
                        return Row(
                          children: [
                            Expanded(
                              child: Align(
                                alignment: Alignment.centerLeft,
                                child: tabs,
                              ),
                            ),
                            if (focus) const FocusModeButton(),
                          ],
                        );
                      },
                    ),
                  ),
                ),
              ),
              Expanded(
                child: _history
                    // Its words select and copy, as what waits does; each
                    // row is copied apart from the next.
                    ? const SelectableArea(child: NeedsYouHistoryList())
                    : NeedsYouList(onOpen: widget.onOpen, refresh: _refresh),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// Whether Needs you has a way into focus mode here: a Mac, an iPad (a
/// narrow window too, where its sitting is the phone's one-card screen),
/// a Windows PC. Never on a phone (#606, Matt: a phone's list, a request
/// tapped opening alone, is already focus mode): an iPhone's idiom, not its
/// layout, so a narrow iPad keeps its button; Android never had it.
bool focusModeHere(BuildContext context) =>
    defaultTargetPlatform != TargetPlatform.android &&
    deviceIdiom(context) != Idiom.phone;

/// The page's way into focus mode (#514), as ⌘⇧N, at the end of its tabs:
/// shown while something waits, since focus mode shows only what waits.
class FocusModeButton extends StatelessWidget {
  const FocusModeButton({super.key});

  static const label = 'Focus on Needs you';

  @override
  Widget build(BuildContext context) {
    final backend = AppScope.of(context);
    return ListenableBuilder(
      listenable: backend.workspace,
      builder: (context, _) {
        if (needsYouCount(backend.workspace.workspace) == 0) {
          return const SizedBox.shrink();
        }
        return Padding(
          padding: const EdgeInsets.only(left: Space.s),
          child: HoverCard(
            end: true,
            card: (context) => const Text('$label · ⌘⇧N'),
            child: Button(
              label: 'Focus mode',
              semanticLabel: label,
              // It grows with its label, as an SF Symbol does with
              // Dynamic Type, up to where the label stops (2× on a phone).
              glyph: (color) {
                final size = MediaQuery.textScalerOf(context)
                    .clamp(
                      maxScaleFactor: isPhoneLayout(context)
                          ? 2
                          : double.infinity,
                    )
                    .scale(16);
                return SizedBox.square(
                  dimension: size,
                  child: FittedBox(child: FocusGlyph(color: color)),
                );
              },
              onPressed: () => openFocusMode(context),
            ),
          ),
        );
      },
    );
  }
}

/// How long VoiceOver and TalkBack take to put their focus on a screen's
/// first element once the screen over it goes; the list's own move to the
/// next request waits as long, so theirs doesn't take it back.
const screenReaderSettles = Duration(milliseconds: 600);

/// Everything that waits for the person, newest first, each a bubble that
/// opens to its card. What they answer here stays, answered, until they
/// leave, so they see it went through. A phone's drawer can show it too.
class NeedsYouList extends StatefulWidget {
  const NeedsYouList({
    super.key,
    this.padding,
    this.shrinkWrap = false,
    this.onOpen,
    this.refresh,
  });

  /// Where the list puts its refresh once it pulls to refresh, for what
  /// shows it to offer otherwise.
  final ValueNotifier<Future<void> Function()?>? refresh;

  /// What a tap on a request does instead of opening it in place (an
  /// iPhone's: it alone, on its own screen). It stays in the list once
  /// answered, showing how it ended, as one answered in place does. Its
  /// future completes once the screen has gone: answered there, the list
  /// is at the next request ([_NeedsYouListState._onToNext]).
  final FutureOr<void> Function(NeedsYouItem item)? onOpen;

  /// Around the list; the page's own by default.
  final EdgeInsets? padding;

  /// As tall as its items, up to what it's given (the chip's drop-down).
  final bool shrinkWrap;

  @override
  State<NeedsYouList> createState() => _NeedsYouListState();
}

class _NeedsYouListState extends State<NeedsYouList> {
  late final Backend _backend = AppScope.of(context);

  /// The cards as fetched, shared with focus mode (#514).
  late final NeedsYouEntries _store = NeedsYouEntries.of(_backend);

  /// Open bubbles, and what the person opened here: kept in the list once
  /// answered, until they leave, showing how it ended ([NeedsYouEntries.hold]).
  final _open = <String>{};
  final _kept = <String, NeedsYouItem>{};

  /// Execute requests run here, shown with their run until Done
  /// ([CommandRunsShown]): Done takes one out at once, and leaving lets go
  /// of them all.
  late final CommandRunsShown _runs = CommandRunsShown.of(_backend);
  final _running = <String>{};

  /// Answers made here that their Claktory holds for Undo: each one's row
  /// folds once, to how it ended with Undo, until the answer goes. Undo
  /// too late says so in its place.
  final _foldedHeld = <String>{};
  final _undoSaid = <String, String>{};

  /// Alerts read here, by id: they stay, marked Read, until the person
  /// leaves (§3.9), as answered cards do.
  final _readHere = <String, Alert>{};

  /// The joins of this Claktory's account, once listened to.
  JoinWatch? _joins;
  PageRequestWatch? _pageRequests;

  /// The alert row just opened from its notification, standing out a
  /// moment ([NeedsYouEntries.revealAlert]).
  String? _highlighted;
  Timer? _unhighlight;

  /// Find in the list (⌘F): who asks and what, as the bubbles say them.
  late final _find = LocalFind(
    placeholder: 'Search Needs you',
    items: () => [
      for (final bubble in _shown)
        (
          bubble.item.key,
          () {
            final (:who, :what) = bubble.words(_backend);
            return '$who\n$what';
          }(),
        ),
      for (final (item, words) in _shownAlerts) (item.key, words),
    ],
    go: (key, _) {
      final context = _places[key]?.currentContext;
      if (context == null) return;
      Scrollable.ensureVisible(
        context,
        alignment: 0.2,
        alignmentPolicy: ScrollPositionAlignmentPolicy.keepVisibleAtEnd,
      );
      Scrollable.ensureVisible(
        context,
        alignmentPolicy: ScrollPositionAlignmentPolicy.keepVisibleAtStart,
      );
    },
  );

  /// The bubbles as the last build showed them, and each one's place.
  var _shown = const <_Bubble>[];

  /// The alert rows as the last build showed them, with their words.
  var _shownAlerts = const <(NeedsYouItem, String)>[];
  final _places = <String, GlobalKey>{};

  /// The list holds still under the finger (#599, row 688; Lucy's §4.5):
  /// a row coming in above the ones in view goes in with the offset grown
  /// by its height (needs_you_hold.dart), and one leaving fades where it
  /// was, the rows under it closing up only once no finger is down.
  final _scroll = ScrollController();
  final _content = GlobalKey();

  /// Every row this list has shown, and those that came in since it
  /// opened and haven't been in view yet: what the pill counts.
  Set<String>? _known;
  final _fresh = <String>{};
  var _kinds = const <String, ({bool alert, bool urgent})>{};
  var _above = (requests: 0, alerts: 0, urgent: 0);
  var _padTop = 0.0;

  /// Each request's time as last drawn, and those whose time rose since
  /// (changed by their agent, or replied on), which move up the list: the
  /// list holds the rows in view for them as for one that came in, and
  /// the pill counts them (Squalo's R1).
  var _times = const <String, int>{};
  var _movedUp = const <String>{};

  /// The agents' answers on replied requests opened here, by when each
  /// came: a row says "replied" until its newest is opened.
  final _repliesSeen = <String, int>{};

  /// The requests under Replied at the last build: one back among what
  /// waits glows once.
  var _lastReplied = const <String, String>{};

  /// When [item]'s agent last answered on it (its card's talk ends with the
  /// agent's turn), else 0.
  int _agentAnsweredAt(NeedsYouItem item) {
    final entry = _store.entryOf(item);
    if (entry == null || entry.whichKind() != Entry_Kind.askPerson) return 0;
    final last = entry.askPerson.thread.lastOrNull;
    return last != null && last.fromAgent ? last.atMs.toInt() : 0;
  }

  /// [item] opened: its agent's answer is seen.
  void _seeReply(NeedsYouItem item) {
    final at = _agentAnsweredAt(item);
    if (at > 0) _repliesSeen[item.key] = at;
  }

  /// The rows in their order as last drawn, each as drawn, and those that
  /// left, drawn faded in their place meanwhile.
  var _lastOrder = const <String>[];
  var _lastRows = const <String, Widget>{};
  final _leaving = <String, Widget>{};
  var _touches = 0;
  Timer? _closeUp;

  /// Whether it's pulled down to refresh: a phone's, with a finger.
  bool get _pulls =>
      !widget.shrinkWrap &&
      isPhoneLayout(context) &&
      PhonePlatformPolicy.of(context).pull != PullStyle.none;

  /// Pulled down, or Refresh from VoiceOver or TalkBack: what was answered,
  /// read or taken back while the list was open goes at once, and every
  /// card still waiting is fetched again, as it is now, reconnecting first
  /// if the connection is down. Completes once they've come, or given up.
  Future<void> _refresh() async {
    if (!mounted) return;
    final keys = {
      for (final item in needsYouItems(_backend.workspace.workspace)) item.key,
    };
    final gone = {
      for (final key in _kept.keys)
        if (!keys.contains(key) && !_runs.shows(key)) key,
      ..._leaving.keys,
    };
    setState(() {
      for (final key in gone) {
        if (_kept.remove(key) != null) _store.release(key);
        _open.remove(key);
      }
      _readHere.clear();
      _leaving.clear();
      _lastOrder = [
        for (final key in _lastOrder)
          if (!gone.contains(key)) key,
      ];
    });
    if (!_backend.connected.value) {
      _backend.reconnectNow();
      await _connected();
    }
    if (!mounted) return;
    await _store
        .refetch(needsYouItems(_backend.workspace.workspace))
        .timeout(_refreshWait, onTimeout: () {});
  }

  /// How long a refresh waits for the connection, then for the cards.
  static const _refreshWait = Duration(seconds: 10);

  /// Completes once connected, or after [_refreshWait].
  Future<void> _connected() {
    final connected = _backend.connected;
    if (connected.value) return Future.value();
    final done = Completer<void>();
    late final Timer giveUp;
    void check() {
      if (!connected.value && giveUp.isActive) return;
      connected.removeListener(check);
      giveUp.cancel();
      if (!done.isCompleted) done.complete();
    }

    giveUp = Timer(_refreshWait, check);
    connected.addListener(check);
    return done.future;
  }

  @override
  void initState() {
    super.initState();
    _scroll.addListener(_seeAbove);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      if (_pulls) widget.refresh?.value = _refresh;
      _store.addListener(_rebuild);
      _runs.addListener(_runsChanged);
      _backend.heldHere.addListener(_rebuild);
      _backend.answering.addListener(_rebuild);
      _store.revealAlert.addListener(_reveal);
      // A computer asking to join: fetched for its row, counting down.
      _joins = watchJoins(context, _backend)..addListener(_rebuild);
      _pageRequests = watchPageRequests(context, _backend)
        ..addListener(_rebuild);
      setState(() {});
      _reveal();
    });
  }

  @override
  void dispose() {
    _closeUp?.cancel();
    _scroll.dispose();
    _unhighlight?.cancel();
    _answeredWait?.cancel();
    _settling?.cancel();
    _find.dispose();
    _store.revealAlert.removeListener(_reveal);
    _store.removeListener(_rebuild);
    _runs.removeListener(_runsChanged);
    _backend.heldHere.removeListener(_rebuild);
    _backend.answering.removeListener(_rebuild);
    // After the frame: the cards still showing them hear it once the tree
    // can be built again.
    final runs = _runs;
    WidgetsBinding.instance.addPostFrameCallback((_) => runs.clear());
    _joins?.removeListener(_rebuild);
    _pageRequests?.removeListener(_rebuild);
    for (final key in _kept.keys) {
      _store.release(key);
    }
    super.dispose();
  }

  void _rebuild() {
    if (mounted) setState(() {});
  }

  /// A run shown here that the person is done with leaves the list, as the
  /// x takes out an answered request.
  void _runsChanged() {
    if (!mounted) return;
    // Let go of as another screen goes (its dispose): once the frame is
    // through.
    if (SchedulerBinding.instance.schedulerPhase != SchedulerPhase.idle) {
      SchedulerBinding.instance.addPostFrameCallback((_) => _runsChanged());
      return;
    }
    _running.addAll([
      for (final key in _kept.keys)
        if (_runs.shows(key)) key,
    ]);
    final done = [
      for (final key in _running)
        if (!_runs.shows(key)) key,
    ];
    _running.removeAll(done);
    final waiting = _waitingKeys();
    for (final key in done) {
      final item = _kept[key];
      if (item != null && !waiting.contains(key)) _remove(item);
    }
  }

  /// Each row's box by its key, for the list to hold the top one still.
  Map<String, RenderBox> _rowBoxes() => {
    for (final MapEntry(:key, :value) in _places.entries)
      if (value.currentContext?.findRenderObject() case final RenderBox box)
        key: box,
  };

  /// What came in above the rows in view and isn't seen yet: the pill's.
  /// One that comes into view, or went in below it, is seen.
  void _seeAbove() {
    if (!mounted) return;
    var requests = 0, alerts = 0, urgent = 0;
    final content = _content.currentContext?.findRenderObject();
    if (_fresh.isNotEmpty && content is RenderBox && _scroll.hasClients) {
      final top = _scroll.offset - _padTop;
      for (final key in [..._fresh]) {
        final box = _places[key]?.currentContext?.findRenderObject();
        if (box is! RenderBox || !box.attached || !box.hasSize) {
          _fresh.remove(key);
          continue;
        }
        // Seen once its top is in view: at the very top, the offset grown
        // by its height still shows the padding's worth of its foot.
        final at = box.getTransformTo(content).getTranslation().y;
        if (at >= top - 1) {
          _fresh.remove(key);
          continue;
        }
        final kind = _kinds[key];
        if (kind == null) continue;
        if (kind.urgent) urgent++;
        kind.alert ? alerts++ : requests++;
      }
    } else {
      _fresh.clear();
    }
    final above = (requests: requests, alerts: alerts, urgent: urgent);
    if (above != _above) setState(() => _above = above);
  }

  /// Rows that showed and went above the top so the rows under one that
  /// came in could stay: counted by the pill until they're seen again.
  void _pushedAbove(List<String> keys) {
    if (!mounted) return;
    _fresh.addAll(keys);
    _seeAbove();
  }

  /// Up to what came in above.
  void _toNew() {
    if (!_scroll.hasClients) return;
    final to = _scroll.position.minScrollExtent;
    if (MediaQuery.disableAnimationsOf(context)) {
      _scroll.jumpTo(to);
    } else {
      unawaited(
        _scroll.animateTo(to, duration: Motion.base, curve: Curves.easeOut),
      );
    }
  }

  /// Rows that left close up once they've faded and no finger is down.
  void _closeUpSoon() {
    _closeUp?.cancel();
    _closeUp = Timer(Motion.base, _closeUpNow);
  }

  void _closeUpNow() {
    _closeUp = null;
    if (!mounted || _touches > 0 || _leaving.isEmpty) return;
    setState(_leaving.clear);
  }

  void _touched(int by) {
    _touches = math.max(0, _touches + by);
    if (_touches == 0 && _leaving.isNotEmpty && _closeUp == null) {
      _closeUpNow();
    }
  }

  void _toggle(NeedsYouItem item) {
    _seeReply(item);
    final key = item.key;
    setState(() {
      if (!_open.remove(key)) {
        _open.add(key);
        if (_kept[key] == null) _store.hold(item);
        _kept[key] = item;
      }
    });
    // Opened: as it is now.
    if (_open.contains(key)) _store.fetch(item);
  }

  /// [item] alone, elsewhere ([NeedsYouList.onOpen]): kept here to show
  /// how it ended once answered.
  void _openAlone(NeedsYouItem item) {
    _seeReply(item);
    if (_kept[item.key] == null) {
      _store.hold(item);
      setState(() => _kept[item.key] = item);
    }
    // As it is now, as one opened in place is: a copy fetched before its
    // agent changed it would be answered as it was, and turned away
    // (Squalo's B4).
    _store.fetch(item);
    final shown = widget.onOpen!(item);
    if (shown is Future<void>) {
      unawaited(shown.then((_) => _cameBack(item.key)));
    }
  }

  /// The request answered on its own screen, waiting to leave the list's
  /// queue: the backend's word may come a moment after the screen goes.
  String? _answeredAlone;
  Timer? _answeredWait;

  /// Back from [key]'s screen: answered (or answered elsewhere, its screen
  /// taken away), on to the request after it; still waiting, the list as
  /// it was, VoiceOver back on its row as iOS puts it.
  void _cameBack(String key) {
    if (!mounted) return;
    if (_waitingKeys().contains(key)) {
      _answeredAlone = key;
      _answeredWait?.cancel();
      _answeredWait = Timer(const Duration(seconds: 2), () {
        if (_answeredAlone == key) _answeredAlone = null;
      });
      return;
    }
    _onToNext(key);
  }

  Set<String> _waitingKeys() => {
    for (final item in needsYouItems(_backend.workspace.workspace)) item.key,
  };

  /// Once a build shows [_answeredAlone] no longer waits: on to the next.
  void _answeredSince() {
    final key = _answeredAlone;
    if (key == null || _waitingKeys().contains(key)) return;
    _answeredAlone = null;
    _answeredWait?.cancel();
    WidgetsBinding.instance.addPostFrameCallback((_) => _onToNext(key));
  }

  /// The request under [key] (the one before it when [key] was the last)
  /// still waiting: in view, glowing once as a pointed-out row does, and
  /// VoiceOver's focus on it, once the screen over the list has gone.
  void _onToNext(String key) {
    if (!mounted) return;
    final waiting = _waitingKeys();
    final requests = [for (final bubble in _shown) bubble.item.key];
    final at = requests.indexOf(key);
    if (at < 0) return;
    final next =
        requests.skip(at + 1).where(waiting.contains).firstOrNull ??
        requests.take(at).toList().reversed.where(waiting.contains).firstOrNull;
    if (next == null) {
      // None left: the list's title.
      _whenUncovered(
        () => _onceScreenGone(() {
          final title = context
              .findAncestorStateOfType<_InboxViewState>()
              ?._title
              .currentContext;
          if (title != null && title.mounted) {
            title.findRenderObject()?.sendSemanticsEvent(
              const FocusSemanticEvent(),
            );
          }
        }),
      );
      return;
    }
    final place = _places[next]?.currentContext;
    if (place == null || !place.mounted) return;
    final box = place.findRenderObject();
    final viewport = _scroll.hasClients
        ? _scroll.position.context.notificationContext?.findRenderObject()
        : null;
    if (box is RenderBox && viewport is RenderBox && box.attached) {
      final top = box.localToGlobal(Offset.zero, ancestor: viewport).dy;
      if (top < 0 || top + box.size.height > viewport.size.height) {
        unawaited(Scrollable.ensureVisible(place, alignment: 0.2));
      }
    }
    _whenUncovered(() {
      final item = _shown
          .where((bubble) => bubble.item.key == next)
          .firstOrNull
          ?.item;
      if (item == null) return;
      final agent = _backend.workspace.agent(item.agentId);
      _backend.highlights.glow(_glowKey(next), [
        agent == null ? signal : agentColor(agent.color),
      ]);
      _onceScreenGone(() {
        final row = _places[next]?.currentContext;
        if (row != null && row.mounted) _focusHeader(row);
      });
    });
  }

  /// Once VoiceOver and TalkBack have taken in the screen over the list
  /// going: a screen change puts their focus on its first element (Back)
  /// a moment after, so ours goes after theirs.
  void _onceScreenGone(VoidCallback then) {
    _settling?.cancel();
    _settling = Timer(screenReaderSettles, () {
      if (mounted) then();
    });
  }

  Timer? _settling;

  /// [then], once nothing covers the list: at once, or as the screen over
  /// it finishes going. Covered again meanwhile, never.
  void _whenUncovered(VoidCallback then) {
    final cover = ModalRoute.of(context)?.secondaryAnimation;
    if (cover == null || cover.status == AnimationStatus.dismissed) {
      return then();
    }
    void listen(AnimationStatus status) {
      if (status == AnimationStatus.reverse) return;
      cover.removeStatusListener(listen);
      if (status == AnimationStatus.dismissed && mounted) then();
    }

    cover.addStatusListener(listen);
  }

  /// Moves VoiceOver's (and TalkBack's) focus to the row at [row]: its
  /// header, the button that opens it.
  static void _focusHeader(BuildContext row) {
    RenderObject? header;
    void visit(Element element) {
      if (header != null) return;
      final widget = element.widget;
      if (widget is Semantics &&
          widget.container &&
          widget.properties.button == true) {
        header = element.renderObject;
        return;
      }
      element.visitChildElements(visit);
    }

    row.visitChildElements(visit);
    header?.sendSemanticsEvent(const FocusSemanticEvent());
  }

  static String _glowKey(String key) => 'needs_you:$key';

  /// Takes back [held], [item]'s answer made here: the request waits again,
  /// opened, with the words that went with it in its field; its agent
  /// never hears of it. Gone already, the row says so.
  Future<void> _undo(NeedsYouItem item, HeldHere held) async {
    try {
      await _backend.undoAnswer(held.id);
    } on RequestFailure catch (failure) {
      if (!mounted) return;
      setState(
        () => _undoSaid[item.key] = failure is AlreadySent
            ? alreadySentWords
            : failure.message,
      );
      return;
    }
    if (!mounted) return;
    final request = held.request;
    final text = request.hasAnswerAsk() ? request.answerAsk.text : '';
    final entry = _store.entryOf(item);
    if (text.isNotEmpty && entry != null && entry.hasAskPerson()) {
      final owner = item.agentId.isNotEmpty ? item.agentId : item.chatId;
      final field = CardDrafts.of(_backend)
          .field(cardKey(owner, entry.askPerson.id));
      if (field.text.trim().isEmpty) field.text = text;
    }
    setState(() => _open.add(item.key));
  }

  /// [item], answered here, out of the list at once: the person's x on it,
  /// rather than waiting for them to leave.
  void _remove(NeedsYouItem item) {
    final key = item.key;
    setState(() {
      if (_kept.remove(key) != null) _store.release(key);
      _open.remove(key);
      _lastOrder = [
        for (final shown in _lastOrder)
          if (shown != key) shown,
      ];
    });
  }

  /// Reads [alerts], [items]' alerts, in one go: each stays here, marked
  /// Read.
  void _readAlertsOf(List<NeedsYouItem> items, List<Alert> alerts) {
    if (alerts.isEmpty) return;
    setState(() {
      for (final alert in alerts) {
        _readHere[alert.id] = alert;
      }
      for (final item in items) {
        if (alertsOf(alerts, item).isNotEmpty) _kept[item.key] = item;
      }
    });
    fireAndLog(_backend.readAlerts([for (final alert in alerts) alert.id]));
  }

  /// Reads [alerts], [item]'s: they stay here, marked Read.
  void _readAlerts(NeedsYouItem item, List<Alert> alerts) {
    if (alerts.isEmpty) return;
    setState(() {
      for (final alert in alerts) {
        _readHere[alert.id] = alert;
      }
      _kept[item.key] = item;
    });
    fireAndLog(_backend.readAlerts([for (final alert in alerts) alert.id]));
  }

  /// An alert's notification was tapped: its row, in view, standing out a
  /// moment, and read (a fold opened, all of it: "June sent 3 more").
  void _reveal() {
    final id = _store.revealAlert.value;
    if (id == null || !mounted) return;
    _store.revealAlert.value = null;
    final workspace = _backend.workspace.workspace;
    final alert = workspace.alerts.where((alert) => alert.id == id).firstOrNull;
    if (alert == null) return;
    final item = alertItems(workspace).firstWhere(
      (item) => alertsOf([alert], item).isNotEmpty,
      orElse: () => NeedsYouItem.alert(alert.agentId, alert.id),
    );
    if (item.kind == NeedsYouKind.alertGroup) _open.add(item.key);
    _readAlerts(item, alertsOf(workspace.alerts, item));
    _unhighlight?.cancel();
    setState(() => _highlighted = item.key);
    _unhighlight = Timer(const Duration(seconds: 2), () {
      if (mounted) setState(() => _highlighted = null);
    });
    WidgetsBinding.instance.addPostFrameCallback((_) {
      final context = _places[item.key]?.currentContext;
      if (context != null && context.mounted) {
        Scrollable.ensureVisible(context, alignment: 0.2);
      }
    });
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final workspace = _backend.workspace.workspace;
    final waiting = needsYouItems(workspace);
    final keys = {for (final item in waiting) item.key};
    // A fold read here (all or some of it) stays whole: its agent's alerts
    // left unread show in it, not apart.
    final keptFolds = {
      for (final item in _kept.values)
        if (item.kind == NeedsYouKind.alertGroup && !keys.contains(item.key))
          item.agentId,
    };
    final alerts = [
      ...workspace.alerts,
      for (final alert in _readHere.values)
        if (!workspace.alerts.any((each) => each.id == alert.id)) alert,
    ];
    final unread = {for (final alert in workspace.alerts) alert.id};
    // Replied on, waiting on its agent: in its own group at the foot.
    final replied = repliedNeedsYouItems(workspace);
    final repliedKeys = {for (final item in replied) item.key};
    // Answered by its agent while the list shows: back among what waits,
    // glowing once.
    final back = {
      for (final MapEntry(:key, value: agentId) in _lastReplied.entries)
        if (keys.contains(key)) key: agentId,
    };
    _lastReplied = {for (final item in replied) item.key: item.agentId};
    if (back.isNotEmpty) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted) return;
        for (final MapEntry(:key, value: agentId) in back.entries) {
          final agent = _backend.workspace.agent(agentId);
          _backend.highlights.glow(_glowKey(key), [
            agent == null ? signal : agentColor(agent.color),
          ]);
        }
      });
    }
    final all = [
      for (final item in waiting)
        if (!(item.kind == NeedsYouKind.alert &&
            keptFolds.contains(item.agentId) &&
            !isUrgentAlert(alerts, item)))
          item,
      // Answered here meanwhile: stays, showing how it ended.
      for (final item in _kept.values)
        if (!keys.contains(item.key) &&
            !repliedKeys.contains(item.key) &&
            _stillThere(item, workspace))
          item,
    ];
    int latest(NeedsYouItem item) =>
        alertsOf(alerts, item).firstOrNull?.sentMs.toInt() ?? 0;
    // Urgent alerts above the cards, the rest under them (§3.9); each
    // newest first.
    final urgent = [
      for (final item in all)
        if (isUrgentAlert(alerts, item)) item,
    ]..sort((a, b) => latest(b).compareTo(latest(a)));
    final lateAlerts = [
      for (final item in all)
        if (item.isAlert && !isUrgentAlert(alerts, item)) item,
    ]..sort((a, b) => latest(b).compareTo(latest(a)));
    final items = [
      for (final item in all)
        if (!item.isAlert) item,
    ];
    // Newest first; unknown times (a pipe's approval, its pause) on top.
    // Each by the newest time this list has seen for it: a card's time
    // only rises, so a copy of it older than one shown (B3) never sinks
    // its row back down under the finger (Zucchero's row 717, Bruno 50306).
    final times = {
      for (final item in items)
        item.key: math.max(
          _times[item.key] ?? 0,
          _store.timeOf(item, workspace),
        ),
    };
    final order = {for (var i = 0; i < items.length; i++) items[i].key: i};
    // What stops agents first, under the urgent alerts, as focus mode's
    // queue has it; then the requests.
    items.sort((a, b) {
      final ua = focusUrgent(a), ub = focusUrgent(b);
      if (ua != ub) return ua ? -1 : 1;
      final ta = times[a.key]!;
      final tb = times[b.key]!;
      final ka = ta == 0 ? 1 << 62 : ta, kb = tb == 0 ? 1 << 62 : tb;
      if (ka != kb) return kb.compareTo(ka);
      return order[a.key]!.compareTo(order[b.key]!);
    });
    final movedUp = {
      for (final MapEntry(:key, value: time) in times.entries)
        if ((_times[key] ?? 0) > 0 && time > _times[key]!) key,
    };
    _times = times;
    _movedUp = movedUp;
    if (movedUp.isNotEmpty) {
      _fresh.addAll(movedUp);
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (identical(_movedUp, movedUp)) _movedUp = const {};
      });
    }
    final padding =
        widget.padding ??
        EdgeInsets.all(isPhoneLayout(context) ? Space.l : Space.xl);
    final heldHere = {
      for (final item in items)
        if (!keys.contains(item.key)) item.key: ?heldAnswerTo(_backend, item),
    };
    // Held, a row answered here folds once to how it ended, with Undo.
    for (final MapEntry(:key, value: held) in heldHere.entries) {
      if (_foldedHeld.add(held.id)) _open.remove(key);
    }
    _shown = [
      for (final item in items)
        _Bubble(
          item: item,
          waiting: keys.contains(item.key),
          open: _open.contains(item.key),
          held: heldHere[item.key],
          undoSaid: keys.contains(item.key) ? null : _undoSaid[item.key],
          onUndo: switch (heldHere[item.key]) {
            final held? => () => unawaited(_undo(item, held)),
            null => null,
          },
          onToggle: () => item.isAction
              ? actOnNeedsYouItem(context, item)
              : widget.onOpen == null
              ? _toggle(item)
              : _openAlone(item),
          // Held, its card still reads as waiting: as the answer says.
          entry: switch ((item.isEntry, heldHere[item.key])) {
            (false, _) => null,
            (true, final held?) => heldCopy(_store.entryOf(item), held.request),
            (true, null) => _store.entryOf(item),
          },
          message:
              item.kind == NeedsYouKind.pipeHeld ||
                  item.kind == NeedsYouKind.pipeUnanswered
              ? _store.messageOf(item)
              : null,
          failed: _store.failedOf(item),
          workspace: workspace,
          onRemove: () => _remove(item),
          replied:
              keys.contains(item.key) &&
              _agentAnsweredAt(item) > (_repliesSeen[item.key] ?? 0),
        ),
    ];
    Widget alertRow(NeedsYouItem item) => NeedsYouAlert(
      item: item,
      alerts: alertsOf(alerts, item),
      unread: unread,
      open: _open.contains(item.key),
      onToggle: () => setState(() {
        if (!_open.remove(item.key)) _open.add(item.key);
      }),
      onRead: (read) => _readAlerts(item, read),
      highlighted: _highlighted == item.key,
    );
    _shownAlerts = [
      for (final item in [...urgent, ...lateAlerts])
        (
          item,
          [
            for (final alert in alertsOf(alerts, item))
              '${alertFrom(alert)}\n${alertSummary(alert)}\n${alert.text}',
          ].join('\n'),
        ),
    ];
    // What's found follows what waits.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _find.refresh();
    });
    // An item answered here keeps its place, and with it its card's state
    // (how it ended), until it's no longer shown.
    final shownKeys = {
      for (final item in [...items, ...urgent, ...lateAlerts, ...replied])
        item.key,
    };
    // Came in since the list opened: new, until it's been in view.
    final known = _known;
    if (known == null) {
      _known = {...shownKeys};
    } else {
      for (final key in shownKeys) {
        if (known.add(key)) _fresh.add(key);
      }
    }
    _kinds = {
      for (final item in [...urgent, ...items, ...lateAlerts])
        item.key: (alert: item.isAlert, urgent: isUrgentAlert(alerts, item)),
    };
    // Gone (answered elsewhere, taken back): faded where it was meanwhile.
    for (final key in _lastOrder) {
      if (shownKeys.contains(key) || _leaving.containsKey(key)) continue;
      if (_lastRows[key] case final row?) _leaving[key] = row;
    }
    _leaving.removeWhere((key, _) => shownKeys.contains(key));
    if (_leaving.isNotEmpty && _closeUp == null) _closeUpSoon();
    _places.removeWhere(
      (key, _) => !shownKeys.contains(key) && !_leaving.containsKey(key),
    );
    Widget placed(NeedsYouItem item, Widget child) => Align(
      key: ValueKey(item.key),
      alignment: Alignment.topCenter,
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 640),
        child: Padding(
          padding: const EdgeInsets.only(bottom: Space.s),
          child: CopyShape(
            lines: true,
            child: LocalFindMarks(
              key: _places[item.key] ??= GlobalKey(),
              find: _find,
              itemKey: item.key,
              child: Glow(
                store: _backend.highlights,
                matches: (key) => key == _glowKey(item.key),
                radius: Radii.panel,
                child: child,
              ),
            ),
          ),
        ),
      ),
    );
    // Under the requests, folded: items that wait on the person with no
    // request (not in the drop-down, which is only what to answer now).
    final unasked = !widget.shrinkWrap && workspace.unaskedItems.isNotEmpty;
    final nothingWaits =
        items.isEmpty &&
        urgent.isEmpty &&
        lateAlerts.isEmpty &&
        replied.isEmpty;
    if (nothingWaits && !unasked) {
      final nothing = Center(
        child: Padding(
          padding: padding,
          child: Text(
            'Nothing is waiting for your answer.',
            textAlign: TextAlign.center,
            style: TextStyles.body.copyWith(color: palette.textMuted),
          ),
        ),
      );
      return FindScope(
        target: _find,
        child: _pulls
            ? PullToRefresh(
                onRefresh: _refresh,
                list: (physics, first) => CustomScrollView(
                  physics: physics,
                  slivers: [
                    ...first,
                    SliverFillRemaining(hasScrollBody: false, child: nothing),
                  ],
                ),
              )
            : nothing,
      );
    }
    // Every word in it selects and copies (drag, ⌘C, a right click's Copy;
    // a long press on a phone), as in a conversation; its buttons and
    // controls don't.
    (String, Widget) headed(String key, Widget child, bool first) => (
      key,
      Align(
        key: ValueKey(key),
        alignment: Alignment.topCenter,
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 640, minWidth: 640),
          child: Padding(
            padding: EdgeInsets.fromLTRB(
              Space.m,
              first ? 0 : Space.l,
              Space.m,
              Space.xs,
            ),
            child: child,
          ),
        ),
      ),
    );
    (String, Widget) heading(String key, String words, bool first) => headed(
      key,
      Semantics(
        header: true,
        child: Text(
          words,
          style: TextStyles.label.copyWith(
            color: palette.textMuted,
            fontWeight: FontWeight.w600,
          ),
        ),
      ),
      first,
    );
    // Copied, each item's lines on their own and a blank line between
    // items, as they read: the items in one Column inside the list, whose
    // own selection would run them together.
    // The rows in their order, each keyed by its item on the column's own
    // children: matched by place instead, a question coming in above
    // would take this one's card, and with it what the person was typing
    // and their focus.
    final rows = <(String, Widget)>[
      // Urgent alerts first: they can't wait (§3.9).
      for (final item in urgent) (item.key, placed(item, alertRow(item))),
      for (final bubble in _shown)
        (bubble.item.key, placed(bubble.item, bubble)),
      if (nothingWaits)
        headed(
          'nothing-heading',
          Text(
            'Nothing is waiting for your answer.',
            style: TextStyles.body.copyWith(color: palette.textMuted),
          ),
          true,
        ),
      if (unasked)
        headed(
          'unasked-heading',
          UnaskedFold(open: nothingWaits),
          _shown.isEmpty && urgent.isEmpty && !nothingWaits,
        ),
      if (lateAlerts.isNotEmpty) ...[
        headed(
          'alerts-heading',
          // How many wait unread, and Mark all as read for those this
          // device can read.
          AlertsHeading(
            alerts: [
              for (final item in lateAlerts)
                for (final alert in alertsOf(workspace.alerts, item))
                  if (unread.contains(alert.id)) alert,
            ],
            onRead: (read) => _readAlertsOf(lateAlerts, read),
          ),
          _shown.isEmpty && urgent.isEmpty,
        ),
        for (final item in lateAlerts) (item.key, placed(item, alertRow(item))),
      ],
      // Replied on: nothing for the person to do until its agent answers,
      // when it's back among what waits.
      if (replied.isNotEmpty) ...[
        heading(
          'replied-heading',
          repliedHeading,
          _shown.isEmpty && urgent.isEmpty && lateAlerts.isEmpty,
        ),
        for (final item in replied)
          (
            item.key,
            placed(
              item,
              _RepliedRow(
                item: item,
                entry: _store.entryOf(item),
                workspace: workspace,
              ),
            ),
          ),
      ],
    ];
    _lastRows = {
      for (final (key, row) in rows)
        if (!key.endsWith('-heading')) key: row,
    };
    // Those that left, faded where they were, after the row before them.
    for (final (index, key) in _lastOrder.indexed) {
      final row = _leaving[key];
      if (row == null) continue;
      var at = 0;
      for (var before = index - 1; before >= 0; before--) {
        final found = rows.indexWhere((each) => each.$1 == _lastOrder[before]);
        if (found >= 0) {
          at = found + 1;
          break;
        }
      }
      rows.insert(at, (
        key,
        _Leaving(key: ValueKey('leaving $key'), child: row),
      ));
    }
    _lastOrder = [for (final (key, _) in rows) key];
    if (_answeredAlone != null) _answeredSince();
    _padTop = padding.top;
    if (_fresh.isNotEmpty || _above.requests + _above.alerts > 0) {
      WidgetsBinding.instance.addPostFrameCallback((_) => _seeAbove());
    }
    // Rows that open alone (an iPhone's, a narrow iPad's) are a list of
    // places to go, as Mail's are: a long press selects none of their words
    // (Zucchero's row 715). Opened in place, their cards' words select.
    Widget selectable(Widget child) => widget.onOpen != null
        ? SelectionContainer.disabled(child: child)
        : SelectableArea(child: child);
    return FindScope(
      target: _find,
      // A finger down holds the rows that left until it lifts.
      child: Listener(
        onPointerDown: (_) => _touched(1),
        onPointerUp: (_) => _touched(-1),
        onPointerCancel: (_) => _touched(-1),
        child: Stack(
          children: [
            selectable(
              PullToRefresh.when(
                _pulls,
                onRefresh: _refresh,
                list: (physics, first) => CustomScrollView(
                  controller: _scroll,
                  shrinkWrap: widget.shrinkWrap,
                  physics: physics,
                  slivers: [
                    ...first,
                    SliverPadding(
                      padding: padding,
                      sliver: HeldBox(
                        // As tall as its rows (the chip's drop-down): one
                        // coming in at the top goes in where it belongs and
                        // the list grows by it, and rows are held only as far
                        // as they scroll, since room made below them would
                        // stretch the drop-down past them.
                        holdsAtTop: !widget.shrinkWrap,
                        makesRoom: !widget.shrinkWrap,
                        rows: _rowBoxes,
                        movedUp: () => _movedUp,
                        onPushedAbove: _pushedAbove,
                        // Selected where the pointer is at any zoom, however
                        // far it's scrolled.
                        child: ScrolledSelection(
                          child: CopyShape(
                            separator: '\n\n',
                            child: Column(
                              key: _content,
                              crossAxisAlignment: CrossAxisAlignment.stretch,
                              children: [for (final (_, row) in rows) row],
                            ),
                          ),
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            ),
            // What came in above the rows in view.
            Positioned(
              top: Space.s,
              left: 0,
              right: 0,
              child: Center(
                child: NewAbovePill(
                  requests: _above.requests,
                  alerts: _above.alerts,
                  urgent: _above.urgent,
                  onTap: _toNew,
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }

  /// Whether what [item] was about still exists: its agent, chat or pipe.
  static bool _stillThere(NeedsYouItem item, Workspace workspace) =>
      switch (item.kind) {
        NeedsYouKind.entry => workspace.agents.any(
          (agent) => agent.id == item.agentId,
        ),
        NeedsYouKind.chat => workspace.chats.any(
          (chat) => chat.id == item.chatId,
        ),
        NeedsYouKind.move => workspace.hasMove(),
        NeedsYouKind.browser => browserSessionOf(workspace, item) != null,
        NeedsYouKind.dmSend => workspace.agents.any(
          (agent) => agent.id == item.agentId,
        ),
        // Over once no one waits: its answer is that they carry on.
        NeedsYouKind.providerWait => false,
        // Answered here: how it ended stays on its card.
        NeedsYouKind.device || NeedsYouKind.orgRequest => true,
        // Answered here: it stays, saying what the Mac does now.
        NeedsYouKind.keepAwake => workspace.keepAwake.available,
        // Restored: the backend that comes back runs as installed.
        NeedsYouKind.backendService => false,
        // Opened here, it stays once the Mac can sleep, saying so
        // (Abbacchio's row 1159).
        NeedsYouKind.lidStuck => true,
        // Set up goes on in Settings; Not now is for good.
        NeedsYouKind.macBrowserOffer => false,
        // Set aside or let in here: it stays, saying which.
        NeedsYouKind.protectedPlace => true,
        // Answered here or elsewhere, or out of time: it stays, saying how
        // it ended.
        NeedsYouKind.join || NeedsYouKind.accountPage => true,
        // Read here: it stays, marked Read.
        NeedsYouKind.alert || NeedsYouKind.alertGroup => true,
        _ => workspace.pipes.any((pipe) => pipe.id == item.pipeId),
      };
}

/// One thing that waits, as a bubble: who asks and what, folded; opened,
/// the card itself, and a way to its conversation or pipe.
class _Bubble extends StatelessWidget with _ItemParts {
  const _Bubble({
    required this.item,
    required this.waiting,
    required this.open,
    required this.onToggle,
    required this.entry,
    required this.message,
    required this.failed,
    required this.workspace,
    required this.onRemove,
    this.replied = false,
    this.held,
    this.undoSaid,
    this.onUndo,
  });

  @override
  final NeedsYouItem item;

  /// Its answer made here, held by its Claktory until it goes: how it
  /// ended reads as that answer says, and [onUndo] takes it back.
  final HeldHere? held;
  final VoidCallback? onUndo;

  /// Undo came too late, or was refused: why, in Undo's place.
  final String? undoSaid;

  /// Still waiting; else answered here, showing how it ended.
  final bool waiting;

  /// Back from Replied, its agent's answer on it not opened yet: "· replied"
  /// in place of its time.
  final bool replied;

  /// Takes it out of the list once answered ([waiting] false).
  final VoidCallback onRemove;
  final bool open;
  final VoidCallback onToggle;
  @override
  final Entry? entry;
  @override
  final PipeMessage? message;
  final String? failed;
  @override
  final Workspace workspace;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final backend = AppScope.of(context);
    final agent = _agent;
    final liaisonOf = _liaisonOf;
    final (:who, what: said) = words(backend);
    // A join's card says how it ended itself: open, the line under its
    // title keeps only its time left.
    final what = open && item.kind == NeedsYouKind.join
        ? joinOpenLine(backend, item.sessionId)
        : open && item.kind == NeedsYouKind.accountPage
        ? ''
        : said;
    final named = needsYouWho(workspace, item, who);
    final large = largeText(context);
    // How it ended: its agent may have taken it back meanwhile (#407).
    final ask = entry?.whichKind() == Entry_Kind.askPerson
        ? entry!.askPerson
        : null;
    final proposal = entry?.whichKind() == Entry_Kind.proposal
        ? entry!.proposal
        : null;
    final secret = entry?.whichKind() == Entry_Kind.secretRequest
        ? entry!.secretRequest
        : null;
    final answered = Text(
      // How it ended, in its card's own words, never only "Answered"
      // (N12, Lucy's §8): Gave Hetzner, Couldn't do step 2, Replied…
      secret != null
          ? secret.state == SecretRequestState.SECRET_REQUEST_STATE_APPROVED
                // Handed to the admin agent, which finds it.
                ? 'With ${workspace.agents.where((agent) => agent.id == secret.adminAgentId).firstOrNull?.name ?? 'the admin agent'}'
                : secretOutcome(secret, agent: agent?.name ?? secret.agentId)
          : ask != null
          ? askOutcome(ask, agent: agent?.name ?? 'The agent', short: true)
          : proposal?.withdrawn == true
          ? 'Withdrawn'
          : proposal?.state == ProposalState.PROPOSAL_STATE_DISMISSED
          ? 'Dismissed'
          : proposal != null
          ? (proposal.replied ? 'Replied' : 'Approved')
          : 'Answered',
      style: TextStyles.caption.copyWith(color: palette.textFaint),
    );
    final time = switch (item.kind) {
      NeedsYouKind.entry || NeedsYouKind.chat => waitingSince(entry),
      NeedsYouKind.pipeHeld ||
      NeedsYouKind.pipeUnanswered => message?.timestampMs.toInt() ?? 0,
      // Since the other side joined, or it paused: 0 for a pipe kept from
      // before Claktory said, which shows no time.
      NeedsYouKind.pipeApproval ||
      NeedsYouKind.pipeLoop => _pipe?.stateSinceMs.toInt() ?? 0,
      NeedsYouKind.pipeIdentity => _pipe?.peer.identityChangeMs.toInt() ?? 0,
      NeedsYouKind.browser =>
        browserSessionOf(workspace, item)?.createdMs.toInt() ?? 0,
      NeedsYouKind.dmSend =>
        dmSendsOf(workspace, item).firstOrNull?.createdMs.toInt() ?? 0,
      NeedsYouKind.device =>
        pendingDeviceOf(workspace, item)?.requestedMs.toInt() ?? 0,
      _ => claktoryItemSince(workspace, item),
    };
    final updated =
        (item.kind == NeedsYouKind.entry || item.kind == NeedsYouKind.chat) &&
        time > 0 &&
        updatedSince(entry) == time;
    // A proposal to Rivet goes stale: Dismiss it in one click, from the
    // row or from VoiceOver's and TalkBack's actions.
    final dismissable =
        waiting && !open && entry?.whichKind() == Entry_Kind.proposal;
    void dismiss() => fireAndLog(
      backend.decideProposal(
        item.agentId,
        entry!.proposal.id,
        approve: false,
        chatId: item.chatId,
        // As shown.
        revision: entry?.proposal.revision,
      ),
    );
    final phone = isPhoneLayout(context);
    final reviews = waiting && !open && showsReviewButton(entry);
    // A finger's target on a touch screen.
    Widget touchPill(Widget button) => ConstrainedBox(
      constraints: BoxConstraints(
        minHeight: phone ? Touch.target : 0,
        minWidth: phone ? Touch.target : 0,
      ),
      child: button,
    );
    // Its Dismiss on its way, or held for Undo: pressed again, nothing.
    final dismissing =
        dismissable && backend.isAnswering(answeringCard(item, entry) ?? '');
    final dismissButton = touchPill(
      Button(
        label: 'Dismiss',
        filled: true,
        onPressed: dismissing ? null : dismiss,
      ),
    );
    // Signs in, unlocks or saves the key at a click, with nothing to read
    // first: the row says what the click does, where a chevron would say
    // it opens.
    final acts = waiting && item.isAction;
    final actButton = acts
        ? touchPill(
            ExcludeSemantics(
              child: Button(
                key: const ValueKey('needs-you-act'),
                label: needsYouActionLabel(item, workspace),
                filled: true,
                onPressed: () => actOnNeedsYouItem(context, item),
              ),
            ),
          )
        : null;
    // A pipe's own item asks as the pipe, beside the other side's name
    // ("Acme launch · Ana's Claktory"), and opened goes to the pipe from its
    // head.
    final pipe = item.isPipe ? _pipe : null;
    final otherSide =
        pipe != null &&
            (pipe.peer.claktoryName.isNotEmpty ||
                pipe.peer.ownerName.isNotEmpty)
        ? pipePeerClaktory(pipe)
        : '';
    // Opened, the row is the card's head: where it's asked from, a click
    // away (card 1's Go to conversation), in place of a link under it.
    final goTo = !open
        ? null
        : switch (item.kind) {
            _ when item.isPipe => 'Go to pipe',
            NeedsYouKind.entry when liaisonOf != null => 'Go to pipe',
            NeedsYouKind.entry || NeedsYouKind.browser => 'Go to conversation',
            NeedsYouKind.chat => 'Go to chat',
            NeedsYouKind.providerWait
                when _providerWait?.agentIds.isEmpty ?? false =>
              'Go to chat',
            NeedsYouKind.providerWait => 'Go to conversation',
            _ => null,
          };
    void go() => openNeedsYouItem(context, item);
    final header = LayoutBuilder(
      builder: (context, constraints) {
        // A phone, or an iPad pane too narrow for the words beside the
        // title: the arrow alone, a finger's target, named for VoiceOver.
        // At large text with room, the words go under the title rather than
        // squeezing the name.
        final narrow =
            phone ||
            constraints.maxWidth < 400 ||
            (goTo != null &&
                !large &&
                constraints.maxWidth - _goToWidth(context, goTo) < 200);
        final goToBeside = goTo == null
            ? null
            : narrow
            ? GlyphButton(
                key: const ValueKey('needs-you-go-to'),
                label: goTo,
                active: false,
                onTap: go,
                glyph: (color) => _ArrowGlyph(color: color),
              )
            : large
            ? null
            : Button(
                key: const ValueKey('needs-you-go-to'),
                label: goTo,
                filled: true,
                glyph: (color) => _ArrowGlyph(color: color),
                onPressed: go,
              );
        final goToUnder = goTo != null && !narrow && large;
        // A closed review row's own Review, one click to the file; under
        // the title at large text, or in a pane too narrow beside it (a
        // phone's list keeps it beside, as a pill).
        final pill = dismissable
            ? dismissButton
            : reviews
            ? ReviewRowButton(item: item, entry: entry!)
            : actButton;
        final answeredUnder = !waiting && (large || goToBeside != null);
        final pillUnder =
            large || (reviews && !phone && constraints.maxWidth < 400);
        final row = Semantics(
          // Its own element, which VoiceOver's focus can be put on.
          container: true,
          button: true,
          expanded: item.isAction ? null : open,
          customSemanticsActions: dismissable
              ? {const CustomSemanticsAction(label: 'Dismiss'): dismiss}
              : reviews
              ? {
                  const CustomSemanticsAction(label: 'Review'): () =>
                      openReviewOf(context, item, entry!),
                }
              : null,
          child: Pressable(
            onTap: onToggle,
            builder: (context, hovered) => AnimatedContainer(
              duration: Motion.fast,
              curve: Curves.easeOut,
              constraints: const BoxConstraints(minHeight: 48),
              padding: const EdgeInsets.symmetric(
                horizontal: Space.m,
                vertical: Space.s,
              ),
              color: hovered ? palette.hover : const Color(0x00000000),
              child: Row(
                children: [
                  // Who asks is said once, by the line beside it (Zucchero
                  // 48776: "Lea, Lea, Project Manager").
                  ExcludeSemantics(
                    // Opened, a head's 28: who asks, over its card.
                    child: SizedBox.square(
                      dimension: open ? 28 : 24,
                      child: Center(
                        child: agent != null
                            ? AgentCharacter(agent: agent, size: open ? 28 : 24)
                            : item.kind == NeedsYouKind.providerWait
                            // The provider's own circle, its ring as full as it is.
                            ? switch (_providerWait) {
                                final wait? => switch (providerWaitMeters(
                                  workspace,
                                  wait,
                                ).firstOrNull) {
                                  final meter? => UsageRing(meter: meter),
                                  null => ExtensionGlyph(
                                    icon: 'chart-column',
                                    name: '',
                                    color: palette.textMuted,
                                  ),
                                },
                                null => ExtensionGlyph(
                                  icon: 'chart-column',
                                  name: '',
                                  color: palette.textFaint,
                                ),
                              }
                            : item.kind == NeedsYouKind.keepAwake ||
                                  item.kind == NeedsYouKind.backendService ||
                                  item.kind == NeedsYouKind.lidStuck
                            ? ExtensionGlyph(
                                icon: 'laptop-minimal',
                                name: '',
                                color: waiting
                                    ? palette.textMuted
                                    : palette.textFaint,
                              )
                            : item.kind == NeedsYouKind.protectedPlace ||
                                  item.kind == NeedsYouKind.join ||
                                  item.kind == NeedsYouKind.accountPage ||
                                  item.kind == NeedsYouKind.macBrowserOffer ||
                                  item.kind == NeedsYouKind.orgRequest
                            ? ExtensionGlyph(
                                icon: switch (item.kind) {
                                  NeedsYouKind.join => 'server',
                                  NeedsYouKind.accountPage => 'shield-alert',
                                  NeedsYouKind.orgRequest =>
                                    switch (orgRequestOf(
                                      workspace,
                                      item.sessionId,
                                    )) {
                                      final request? => orgRequestGlyph(
                                        request,
                                      ),
                                      null => 'users',
                                    },
                                  NeedsYouKind.macBrowserOffer => 'monitor',
                                  _ => 'folder-lock',
                                },
                                name: '',
                                color: waiting
                                    ? palette.textMuted
                                    : palette.textFaint,
                              )
                            : item.isAction || item.kind == NeedsYouKind.device
                            ? ExtensionGlyph(
                                icon:
                                    item.kind == NeedsYouKind.vault ||
                                        item.kind == NeedsYouKind.recoveryKey
                                    ? 'key-round'
                                    : item.kind == NeedsYouKind.device
                                    ? deviceGlyph(
                                        pendingDeviceOf(
                                              workspace,
                                              item,
                                            )?.kind ??
                                            DeviceKind.DEVICE_KIND_PHONE,
                                      )
                                    : 'user',
                                name: '',
                                color: palette.textMuted,
                              )
                            : item.kind == NeedsYouKind.chat
                            ? ChatGlyph(
                                color: waiting
                                    ? palette.textMuted
                                    : palette.textFaint,
                              )
                            : PortalGlyph(
                                color: waiting ? pipeColor : palette.textFaint,
                              ),
                      ),
                    ),
                  ),
                  const SizedBox(width: Space.s + 2),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        // How long it has waited, ticking; past a day, while
                        // it still waits, in signal.
                        Ticking(
                          active: time > 0,
                          builder: (context, now) => NameRoleLine(
                            name: named.name,
                            // Quietly beside its name (§3.10), cut first; a
                            // pipe's other side, the same way.
                            role: named.role.isNotEmpty
                                ? named.role
                                : otherSide,
                            // Its name's matches marked when found (⌘F).
                            mark: (span) => FindHighlight.mark(context, span),
                            after: [
                              if (named.after.isNotEmpty)
                                TextSpan(text: named.after),
                              if (replied)
                                TextSpan(
                                  text: ' · replied',
                                  style: TextStyles.caption.copyWith(
                                    color: palette.signal,
                                    fontWeight: FontWeight.w500,
                                  ),
                                )
                              else if (time > 0) ...[
                                // Changed by its agent last: said so, in
                                // signal, timed from then.
                                if (updated)
                                  TextSpan(
                                    text: ' · $updatedMark',
                                    style: TextStyles.caption.copyWith(
                                      color: palette.signal,
                                      fontWeight: FontWeight.w500,
                                    ),
                                  ),
                                TextSpan(
                                  text:
                                      '${updated ? ' ' : ' · '}'
                                      '${formatAge(time, now)}',
                                  style: TextStyles.caption.copyWith(
                                    color: waiting && waitedADay(time, now)
                                        ? palette.signal
                                        : palette.textFaint,
                                    fontWeight: FontWeight.w400,
                                  ),
                                ),
                              ],
                            ],
                            // At large text it wraps rather than cutting the
                            // name ("Ri…" beside Answered).
                            wrap: large,
                            style: TextStyles.label.copyWith(
                              color: waiting ? palette.text : palette.textMuted,
                              fontWeight: FontWeight.w600,
                            ),
                            roleStyle: TextStyles.label.copyWith(
                              color: palette.textMuted,
                              fontWeight: FontWeight.w400,
                            ),
                          ),
                        ),
                        // Opened, a card that says what it asks itself
                        // has its title once, there.
                        if (what.isNotEmpty && !(open && _titledCard))
                          Text.rich(
                            FindHighlight.markText(
                              context,
                              what,
                              TextStyles.body.copyWith(
                                color: waiting
                                    ? palette.textMuted
                                    : palette.textFaint,
                              ),
                            ),
                            // At large text, all of it: a procedure's step
                            // isn't cut to "· S…". On a phone, beside the
                            // Dismiss pill, a proposal's title runs to 3 lines.
                            maxLines: large
                                ? null
                                : (open || (phone && (dismissable || reviews))
                                      ? 3
                                      : 2),
                            overflow: large ? null : TextOverflow.ellipsis,
                          ),
                        // At large text, the pill under the title: beside it
                        // there's no room.
                        if (pillUnder && pill != null) ...[
                          const SizedBox(height: Space.xs),
                          pill,
                        ],
                        if (goToUnder) ...[
                          const SizedBox(height: Space.xs),
                          Button(
                            key: const ValueKey('needs-you-go-to'),
                            label: goTo,
                            filled: true,
                            glyph: (color) => _ArrowGlyph(color: color),
                            onPressed: go,
                          ),
                        ],
                        // At large text, or beside Go to, under what it
                        // asked: beside it there's no room.
                        if (answeredUnder) answered,
                      ],
                    ),
                  ),
                  const SizedBox(width: Space.s),
                  if (pill != null && !pillUnder)
                    Padding(
                      padding: const EdgeInsets.only(right: Space.s),
                      child: pill,
                    )
                  else if (waiting || answeredUnder)
                    const SizedBox.shrink()
                  else
                    Padding(
                      padding: const EdgeInsets.only(right: Space.s),
                      child: answered,
                    ),
                  if (goToBeside != null)
                    Padding(
                      padding: const EdgeInsets.only(right: Space.s),
                      child: goToBeside,
                    ),
                  if (!item.isAction)
                    AnimatedRotation(
                      turns: open ? 0.25 : 0,
                      duration: Motion.fast,
                      curve: Curves.easeOut,
                      child: Chevron(
                        color: hovered ? palette.textMuted : palette.textFaint,
                        down: false,
                      ),
                    ),
                  if (!waiting && undoSaid != null) ...[
                    const SizedBox(width: Space.xs),
                    Text(
                      undoSaid!,
                      style: TextStyles.caption.copyWith(
                        color: palette.textMuted,
                      ),
                    ),
                  ] else if (!waiting && onUndo != null) ...[
                    const SizedBox(width: Space.xs),
                    // Until the answer goes: taken back, the request
                    // waits again.
                    Semantics(
                      hint: 'You can undo this for a few seconds.',
                      child: Button(label: 'Undo', onPressed: onUndo),
                    ),
                  ],
                  if (!waiting) ...[
                    const SizedBox(width: Space.xs),
                    _RemoveAnswered(
                      label: clearAnsweredLabel(
                        agent: item.kind == NeedsYouKind.entry
                            ? agent?.name
                            : null,
                        who: named.name,
                      ),
                      onRemove: onRemove,
                    ),
                  ],
                ],
              ),
            ),
          ),
        );
        if (!acts) return row;
        // One button, read as what it does, then why.
        return Semantics(
          container: true,
          button: true,
          label:
              '${needsYouActionLabel(item, workspace).replaceAll('…', '')}. $what',
          onTap: () => actOnNeedsYouItem(context, item),
          excludeSemantics: true,
          child: row,
        );
      },
    );
    return Container(
      clipBehavior: Clip.antiAlias,
      decoration: BoxDecoration(
        color: palette.sidebar,
        borderRadius: BorderRadius.circular(Radii.panel),
        border: Border.all(color: palette.hairline),
      ),
      child: AnimatedSize(
        duration: Motion.base,
        curve: Curves.easeOut,
        alignment: Alignment.topCenter,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            header,
            if (open)
              Padding(
                padding: const EdgeInsets.fromLTRB(
                  Space.m,
                  Space.xs,
                  Space.m,
                  Space.m,
                ),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    // The row above is its head: the card has no frame
                    // or eyebrow of its own.
                    UnderHead(
                      child: NeedsYouCard(
                        item: item,
                        entry: entry,
                        message: message,
                        failed: failed,
                        workspace: workspace,
                      ),
                    ),
                    // The checklist item the card asks about, glowing in
                    // its checklist beside the conversation.
                    if (_cardItems.firstOrNull case final about?) ...[
                      const SizedBox(height: Space.s),
                      Align(
                        alignment: AlignmentDirectional.centerStart,
                        child: Button(
                          label: 'Show in checklist',
                          filled: true,
                          // A phone's Checklist page over the conversation;
                          // elsewhere its pane.
                          onPressed: () => openTarget(
                            context,
                            OpenItem(about.checklistAgentId, about.item.item),
                          ),
                        ),
                      ),
                    ],
                  ],
                ),
              ),
          ],
        ),
      ),
    );
  }
}

/// A request replied on whose agent hasn't answered yet: who and what, and
/// whether its agent is at work on the reply ([repliedRowLine]), quieter
/// than what waits. A tap goes to it in its conversation, where the talk is.
class _RepliedRow extends StatelessWidget with _ItemParts {
  const _RepliedRow({
    required this.item,
    required this.entry,
    required this.workspace,
  });

  @override
  final NeedsYouItem item;
  @override
  final Entry? entry;
  @override
  final Workspace workspace;
  @override
  PipeMessage? get message => null;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final backend = AppScope.of(context);
    final agent = _agent;
    final (:who, :what) = words(backend);
    final line = repliedRowLine(workspace, item);
    final working = agent?.status == AgentStatus.AGENT_STATUS_WORKING;
    return Container(
      clipBehavior: Clip.antiAlias,
      decoration: BoxDecoration(
        color: palette.sidebar,
        borderRadius: BorderRadius.circular(Radii.panel),
        border: Border.all(color: palette.hairline),
      ),
      child: Semantics(
        container: true,
        button: true,
        label: [
          for (final part in [
            repliedHeading,
            what.isEmpty ? who : '$who: $what',
            line.replaceAll('…', ''),
          ])
            RegExp(r'[.?!]$').hasMatch(part) ? part : '$part.',
        ].join(' '),
        excludeSemantics: true,
        onTap: () => openNeedsYouItem(context, item),
        child: Pressable(
          onTap: () => openNeedsYouItem(context, item),
          builder: (context, hovered) => AnimatedContainer(
            duration: Motion.fast,
            curve: Curves.easeOut,
            constraints: const BoxConstraints(minHeight: 48),
            padding: const EdgeInsets.symmetric(
              horizontal: Space.m,
              vertical: Space.s,
            ),
            color: hovered ? palette.hover : const Color(0x00000000),
            child: Row(
              children: [
                SizedBox.square(
                  dimension: 24,
                  child: Center(
                    // Dimmed: nothing for the person to do here.
                    child: agent != null
                        ? Opacity(
                            opacity: 0.5,
                            child: AgentCharacter(agent: agent, size: 24),
                          )
                        : const SizedBox.shrink(),
                  ),
                ),
                const SizedBox(width: Space.s + 2),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        who,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyles.label.copyWith(
                          color: palette.textMuted,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                      if (what.isNotEmpty)
                        Text(
                          what,
                          maxLines: 2,
                          overflow: TextOverflow.ellipsis,
                          style: TextStyles.body.copyWith(
                            color: palette.textMuted,
                          ),
                        ),
                      Row(
                        children: [
                          if (working) ...[
                            const LiveDot(),
                            const SizedBox(width: Space.xs + 2),
                          ],
                          Flexible(
                            child: Text(
                              line,
                              // The live part, at full strength.
                              style: TextStyles.caption.copyWith(
                                color: palette.text,
                              ),
                            ),
                          ),
                        ],
                      ),
                    ],
                  ),
                ),
                const SizedBox(width: Space.s),
                Chevron(
                  color: hovered ? palette.textMuted : palette.textFaint,
                  down: false,
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// What a Needs you item is about, from the Workspace and its card: whose
/// it is, its chat or pipe, and the words that say it.
mixin _ItemParts {
  NeedsYouItem get item;
  Workspace get workspace;
  Entry? get entry;
  PipeMessage? get message;

  /// Whose it is: a move's is the agent that started it.
  Agent? get _agent {
    final id = item.kind == NeedsYouKind.move
        ? _move.startedByAgentId
        : item.agentId;
    return [
      for (final agent in workspace.agents)
        if (agent.id == id) agent,
    ].firstOrNull;
  }

  ProviderWait? get _providerWait => providerWaitOf(workspace, item.providerId);

  /// Whether its card, opened, shows what it asks as its own title.
  bool get _titledCard => switch (item.kind) {
    NeedsYouKind.entry ||
    NeedsYouKind.chat ||
    NeedsYouKind.pipeApproval ||
    NeedsYouKind.pipeIdentity ||
    NeedsYouKind.pipeLoop ||
    NeedsYouKind.pipeHeld ||
    NeedsYouKind.pipeUnanswered ||
    NeedsYouKind.device ||
    NeedsYouKind.orgRequest => true,
    _ => false,
  };

  MoveStatus get _move =>
      moveStatusOf(workspace.hasMove() ? workspace.move : null);

  Chat? get _chat => [
    for (final chat in workspace.chats)
      if (chat.id == item.chatId) chat,
  ].firstOrNull;

  Pipe? get _pipe => [
    for (final pipe in workspace.pipes)
      if (pipe.id == item.pipeId) pipe,
  ].firstOrNull;

  /// The checklist items an agent's card asks about ([cardItemsOf]).
  List<({String checklistAgentId, WaitingItem item})> get _cardItems =>
      item.kind == NeedsYouKind.entry
      ? cardItemsOf(workspace, item.agentId, item.seq)
      : const [];

  /// The role beside the name of the agent that asks (§3.10, Matt via
  /// Bruno 46581): empty for no role, and where no agent's name is who
  /// asks: Claktory's own items, chats, pipes and their peers, and a
  /// liaison, which asks as its pipe's.
  String get _role {
    final agent = _agent;
    switch (item.kind) {
      // Claktory's own: what about it, beside its name ("Claude · usage
      // limit", "Anthropic · Matt's account"); the secrets and their key
      // name the Claktory they're on when it has a name of its own, since
      // each has its own key.
      case NeedsYouKind.providerWait:
        final wait = providerWaitOf(workspace, item.providerId);
        return wait == null
            ? ''
            : wait.credit
            ? 'out of credit'
            : 'usage limit';
      case NeedsYouKind.signIn:
        return signInOf(workspace, item)?.account.label.trim() ?? '';
      case NeedsYouKind.vault || NeedsYouKind.recoveryKey:
        final name = workspace.settings.name.trim();
        return name.isEmpty ? '' : nameInText(name);
      default:
    }
    if (agent == null || _liaisonOf != null) return '';
    return switch (item.kind) {
      NeedsYouKind.entry ||
      NeedsYouKind.move ||
      NeedsYouKind.alert ||
      NeedsYouKind.alertGroup => agent.role.trim(),
      _ => '',
    };
  }

  /// A pipe's liaison asks as the pipe's ("Kai · Acme launch").
  Pipe? get _liaisonOf {
    final agent = _agent;
    return agent == null || agent.pipeId.isEmpty
        ? null
        : [
            for (final pipe in workspace.pipes)
              if (pipe.id == agent.pipeId) pipe,
          ].firstOrNull;
  }

  /// Who asks, and what, as its header says them (and find searches).
  ({String who, String what}) words(Backend backend) {
    final agent = _agent;
    final chat = _chat;
    final pipe = _pipe;
    final liaisonOf = _liaisonOf;
    final signIn = signInOf(workspace, item);
    // Claktory's own requests name what they're about, as an agent's name
    // its agent: the provider, the secrets, this Mac, the place.
    final who = item.kind == NeedsYouKind.providerWait
        ? providerWaitOf(workspace, item.providerId)?.providerName ??
              'Usage limit'
        : item.kind == NeedsYouKind.signIn
        ? signIn?.provider.name ?? 'Sign in again'
        : item.kind == NeedsYouKind.vault
        ? 'Secrets'
        : item.kind == NeedsYouKind.recoveryKey
        ? recoveryKeyHead(workspace)
        : item.kind == NeedsYouKind.device
        ? 'Allow a new device?'
        : item.kind == NeedsYouKind.orgRequest
        ? orgNameOf(workspace)
        : item.kind == NeedsYouKind.keepAwake ||
              item.kind == NeedsYouKind.backendService ||
              item.kind == NeedsYouKind.lidStuck
        ? thisComputerHead(backend)
        : item.kind == NeedsYouKind.protectedPlace
        ? protectedPlaceAt(workspace, item.sessionId)?.name ??
              protectedPlaceTitle(null)
        : item.kind == NeedsYouKind.macBrowserOffer
        ? "Claktory's browser"
        : item.kind == NeedsYouKind.join
        ? joinWords(backend, item.sessionId).who
        : item.kind == NeedsYouKind.accountPage
        ? pageRequestHead(backend, item.sessionId)
        : item.isAlert
        ? switch (alertsOf(workspace.alerts, item)) {
            [final latest, ...] when item.kind == NeedsYouKind.alertGroup =>
              '${alertFrom(latest)} · '
                  '${alertsOf(workspace.alerts, item).length} alerts',
            [final latest, ...] => alertFrom(latest),
            _ => agent?.name ?? 'Claktory',
          }
        : liaisonOf != null
        ? '${agent!.name} · ${liaisonOf.name}'
        : agent?.name ??
              (chat == null ? null : chatTitle(chat)) ??
              pipe?.name ??
              '';
    return (who: who, what: _summary(backend));
  }

  /// What it asks, in a line.
  String _summary(Backend backend) {
    final pipe = _pipe;
    switch (item.kind) {
      case NeedsYouKind.alert || NeedsYouKind.alertGroup:
        final alerts = alertsOf(workspace.alerts, item);
        if (alerts.isEmpty) return 'Read';
        return alertSummary(alerts.first);
      case NeedsYouKind.pipeApproval:
        return pipe == null
            ? 'Waiting for your approval'
            : '${pipePeerName(pipe, start: true)} wants to connect';
      case NeedsYouKind.pipeLoop:
        return pipeLoopTitle;
      case NeedsYouKind.pipeIdentity:
        return pipe == null
            ? 'Another account now'
            : '${pipePeerClaktory(pipe)} is on another account '
                  'now';
      case NeedsYouKind.pipeHeld:
        final message = this.message;
        if (message == null) return 'A message waits for you';
        final held =
            message.state == PipeMessageState.PIPE_MESSAGE_STATE_HELD_INCOMING;
        return held
            ? 'Let in a message from '
                  '${pipe == null ? 'the other side' : pipePeerClaktory(pipe)}?'
                  '\n${message.text}'
            : 'Waiting for you to send it: ${message.text}';
      case NeedsYouKind.pipeUnanswered:
        final message = this.message;
        if (message == null) return pipeUnanswered;
        return '$pipeUnanswered\n${message.text}';
      case NeedsYouKind.signIn:
        final signIn = signInOf(workspace, item);
        return signIn == null
            ? 'Signed in again'
            : signInAgainText(signIn.provider, signIn.account);
      case NeedsYouKind.move:
        return 'Move this Claktory to ${_move.target}?';
      case NeedsYouKind.vault:
        final why = workspace.vault.lockedWhy;
        return why.isEmpty ? 'Agents are waiting for your secrets.' : why;
      case NeedsYouKind.recoveryKey:
        // Never shown or saved on Windows (approve_elsewhere.dart): the
        // row says where.
        final line = recoveryKeyWhy(workspace);
        return approvesElsewhere
            ? '$line To save it, use your phone, tablet or Mac.'
            : line;
      case NeedsYouKind.dmSend:
        return dmSendSummary(workspace, item);
      case NeedsYouKind.providerWait:
        return providerWaitOf(workspace, item.providerId)?.text ??
            'They carry on.';
      case NeedsYouKind.device:
        final device = pendingDeviceOf(workspace, item);
        return device == null
            ? 'No longer waiting'
            : '${deviceCallingItself(device)} wants to connect';
      case NeedsYouKind.orgRequest:
        final request = orgRequestOf(workspace, item.sessionId);
        return request == null
            ? 'No longer waiting'
            : orgRequestTitle(workspace, request);
      // Under its head, the question once; opened, the card says the rest.
      case NeedsYouKind.keepAwake:
        final keep = workspace.keepAwake;
        return keep.ask ? keepAwakeTitle : keepAwakeAnswered(backend, keep);
      case NeedsYouKind.backendService:
        return backendByHand(workspace)
            ? backendServiceTitle
            : 'Claktory runs in the background again.';
      case NeedsYouKind.lidStuck:
        return workspace.keepAwake.lidClosed != LidClosedState.LID_CLOSED_STUCK
            ? 'It can sleep again.'
            : lidClosedStuck(backend);
      case NeedsYouKind.macBrowserOffer:
        return macBrowserOfferTitle(backend);
      case NeedsYouKind.protectedPlace:
        final place = protectedPlaceAt(workspace, item.sessionId);
        return place != null && place.needsYou
            ? protectedPlaceTitle(place)
            : protectedPlaceSummary(place);
      case NeedsYouKind.join:
        return joinWords(backend, item.sessionId).what;
      case NeedsYouKind.accountPage:
        return pageRequestLine(backend, item.sessionId);
      case NeedsYouKind.browser:
        final session = browserSessionOf(workspace, item);
        if (session == null) return 'No longer needs you';
        final host = browserHost(session.origin);
        return browserAssists(session)
            ? 'Allow reading and using $host in Chrome?'
            : 'Allow reading $host in Chrome?';
      case NeedsYouKind.entry || NeedsYouKind.chat:
        final entry = this.entry;
        if (entry == null) return 'Waiting for your answer';
        return waitingSummary(entry, backend, agentId: item.agentId);
    }
  }
}

/// An item's parts without a widget ([needsYouWords]).
class _Words with _ItemParts {
  _Words(this.item, this.workspace, {this.entry, this.message});

  @override
  final NeedsYouItem item;
  @override
  final Workspace workspace;
  @override
  final Entry? entry;
  @override
  final PipeMessage? message;
}

/// The role of the agent that asks for [item], to show quietly beside its
/// name (§3.10); empty where there's none to show.
String needsYouRole(Workspace workspace, NeedsYouItem item) =>
    _Words(item, workspace)._role;

/// What the recovery key is for, on its row.
const recoveryKeyLine = "It opens your secrets if you ever can't.";

/// Whether [workspace] is its organization's own Claktory, whose vault
/// only its recovery key opens once its disk is lost; a member's opens
/// with what the organization keeps for it.
bool isOrgClaktory(Workspace workspace) =>
    workspace.hasOrg() && workspace.org.role == 'org';

/// The recovery key request's head: the organization's on its own
/// Claktory, which its admin saves.
String recoveryKeyHead(Workspace workspace) => isOrgClaktory(workspace)
    ? 'Save ${_orgOwning(workspace)} recovery key'
    : 'Recovery key';

/// What the recovery key request says it's for: on the organization's own
/// Claktory, restoring it from a backup.
String recoveryKeyWhy(Workspace workspace) => isOrgClaktory(workspace)
    ? "If the server's disk is lost, this key is the only way to restore "
          '${_orgOwning(workspace)} Claktory from a backup. Keep it in a '
          'password manager.'
    : recoveryKeyLine;

/// "Acme's", or "your organization's" before it names itself.
String _orgOwning(Workspace workspace) {
  final name = workspace.org.orgName.trim();
  return name.isEmpty ? "your organization's" : "${nameInText(name)}'s";
}

/// Who asks for this computer's own requests (keep it awake, the
/// background service, the lid): this Mac, or the Claktory's name when
/// this device shows another computer's.
String thisComputerHead(Backend backend) {
  if (!backend.localBackend || backend.target != null) {
    return claktoryName(backend);
  }
  return backend.workspace.workspace.keepAwake.laptop
      ? 'This MacBook'
      : 'This Mac';
}

/// [who] ([needsYouWords]) cut where its agent's role goes beside its
/// name (§3.10): "June" + "Project Manager" + " · 3 alerts". With no role
/// to show, [who] whole and nothing beside it.
({String name, String role, String after}) needsYouWho(
  Workspace workspace,
  NeedsYouItem item,
  String who,
) {
  final role = needsYouRole(workspace, item);
  // Claktory's own: [who] is all the name.
  if (item.agentId.isEmpty && role.isNotEmpty && !item.isAlert) {
    return (name: who, role: role, after: '');
  }
  final name = workspace.agents
      .where((agent) => agent.id == item.agentId)
      .firstOrNull
      ?.name;
  if (role.isEmpty || name == null || !who.startsWith(name)) {
    return (name: who, role: '', after: '');
  }
  return (name: name, role: role, after: who.substring(name.length));
}

/// Who asks, and what, as Needs you's bubble says them (and find searches):
/// for focus mode's queue (#514). [entry] and [message], its card as
/// fetched ([NeedsYouEntries]), when there is one.
({String who, String what}) needsYouWords(
  Backend backend,
  Workspace workspace,
  NeedsYouItem item, {
  Entry? entry,
  PipeMessage? message,
}) => _Words(item, workspace, entry: entry, message: message).words(backend);

/// [item]'s card with its real controls, as Needs you's bubble shows it
/// opened, for every kind; until its card is here, where it is ([failed]
/// when it couldn't be fetched). Focus mode's stage shows the same (#514).
class NeedsYouCard extends StatelessWidget with _ItemParts {
  const NeedsYouCard({
    super.key,
    required this.item,
    required this.entry,
    required this.message,
    required this.failed,
    required this.workspace,
  });

  @override
  final NeedsYouItem item;
  @override
  final Entry? entry;
  @override
  final PipeMessage? message;
  final String? failed;
  @override
  final Workspace workspace;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final pipe = _pipe;
    Widget line(String text, {Color? color}) => Text(
      text,
      style: TextStyles.caption.copyWith(color: color ?? palette.textFaint),
    );
    switch (item.kind) {
      case NeedsYouKind.alert || NeedsYouKind.alertGroup:
        final alerts = alertsOf(workspace.alerts, item);
        if (alerts.isEmpty) return line('Read');
        final backend = AppScope.of(context);
        return NeedsYouAlert(
          item: item,
          alerts: alerts,
          unread: {for (final alert in alerts) alert.id},
          open: true,
          onToggle: () {},
          onRead: (read) => fireAndLog(
            backend.readAlerts([for (final alert in read) alert.id]),
          ),
        );
      case NeedsYouKind.pipeApproval:
        if (pipe == null || pipe.state != PipeState.PIPE_STATE_APPROVAL) {
          return line(
            pipe == null ? 'This pipe was deleted.' : pipeStatus(pipe),
          );
        }
        return PipeApprovalCard(pipe: pipe, inline: true);
      case NeedsYouKind.pipeLoop:
        if (pipe == null ||
            pipe.state != PipeState.PIPE_STATE_PAUSED ||
            pipe.paused != PipePause.PIPE_PAUSE_LOOP) {
          return line(
            pipe == null ? 'This pipe was deleted.' : pipeStatus(pipe),
          );
        }
        return PipeLoopCard(pipe: pipe);
      case NeedsYouKind.pipeIdentity:
        if (pipe == null || !pipeAccountChanged(pipe)) {
          return line(
            pipe == null ? 'This pipe was deleted.' : pipeStatus(pipe),
          );
        }
        // The pipe header's notice, with Trust this Claktory…
        return PipeIdentityNotice(pipe: pipe, inline: true);
      case NeedsYouKind.pipeHeld:
        final message = this.message;
        if (pipe == null) return line('This pipe was deleted.');
        if (message == null) {
          return line(
            failed ?? 'Loading…',
            color: failed == null ? null : palette.danger,
          );
        }
        return PipeHeldCard(pipe: pipe, message: message);
      case NeedsYouKind.pipeUnanswered:
        final message = this.message;
        if (pipe == null) return line('This pipe was deleted.');
        if (message == null) {
          return line(
            failed ?? 'Loading…',
            color: failed == null ? null : palette.danger,
          );
        }
        return PipeUnansweredCard(pipe: pipe, message: message);
      case NeedsYouKind.signIn ||
          NeedsYouKind.vault ||
          NeedsYouKind.recoveryKey:
        // Done in a click; never opened.
        return const SizedBox.shrink();
      case NeedsYouKind.providerWait:
        final wait = providerWaitOf(workspace, item.providerId);
        if (wait == null) return line('They carry on.');
        return ProviderWaitCard(wait: wait);
      case NeedsYouKind.keepAwake:
        final keep = workspace.keepAwake;
        if (!keep.ask) {
          return line(keepAwakeAnswered(AppScope.of(context), keep));
        }
        // What a yes does, then the answers; the question is its head's.
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(
              keepAwakeSummary(AppScope.of(context)),
              style: TypeScale.of(context).body
                  .copyWith(color: palette.textMuted),
            ),
            const SizedBox(height: Space.s),
            const KeepAwakeCard(),
          ],
        );
      case NeedsYouKind.backendService:
        if (!backendByHand(workspace)) {
          return line('Claktory runs in the background again.');
        }
        final service = workspace.backendService;
        if (service.canRestore || service.restoring) {
          return const BackendServiceRestore();
        }
        // With no Restore, the way it's repaired.
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            const BackendServiceRestore(),
            const SizedBox(height: Space.s),
            line(backendServiceSummary(service), color: palette.textMuted),
          ],
        );
      case NeedsYouKind.lidStuck:
        final keep = workspace.keepAwake;
        if (keep.lidClosed != LidClosedState.LID_CLOSED_STUCK) {
          return line('It can sleep again.');
        }
        return LidClosedStuck(keep: keep, heading: false);
      case NeedsYouKind.macBrowserOffer:
        final mac = workspace.macBrowser;
        if (!mac.offer) return line('No longer waiting.');
        // What it does, then the answers; the question is its head's.
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(
              macBrowserOfferBody(workspace, mac),
              style: TypeScale.of(context).body
                  .copyWith(color: palette.textMuted),
            ),
            const SizedBox(height: Space.s),
            const MacBrowserOfferCard(),
          ],
        );
      case NeedsYouKind.protectedPlace:
        final place = protectedPlaceAt(workspace, item.sessionId);
        if (place == null) return line('No longer needs you.');
        if (!place.needsYou) return line(protectedPlaceEnded(place));
        if (place.text.isEmpty) return ProtectedPlaceCard(place: place);
        // What it keeps from whom, then the answers.
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(
              place.text,
              style: TypeScale.of(context).body
                  .copyWith(color: palette.textMuted),
            ),
            const SizedBox(height: Space.s),
            ProtectedPlaceCard(place: place),
          ],
        );
      case NeedsYouKind.join:
        // It says how it ended itself.
        return AccountJoinCard(id: item.sessionId);
      case NeedsYouKind.accountPage:
        // The same.
        return AccountPageCard(id: item.sessionId);
      case NeedsYouKind.move:
        final move = _move;
        if (!MoveConfirmCard.shows(move)) {
          if (!move.active) return line('This move ended.');
          // Follow it: General, at the move.
          return CardRow(
            line: CardLine('This move is under way.', color: palette.textMuted),
            quiet: [
              Button(
                label: 'Follow it',
                filled: true,
                onPressed: () => AppScope.openSettingsAt(
                  context,
                  'general',
                  setting: 'move',
                ),
              ),
            ],
          );
        }
        return MoveConfirmCard(
          move: move,
          actions: BackendMove(AppScope.of(context)),
          agentName: _agent?.name ?? '',
        );
      case NeedsYouKind.dmSend:
        final sends = dmSendsOf(workspace, item);
        if (sends.isEmpty) return line('No longer needs you.');
        // Never its text here: it's read and sent only in the chat, where
        // Send and Don't send sit above the box. Go to chat goes there in
        // one tap: opening it is the action.
        return CardRow(
          line: CardLine(
            sends.length > 1
                ? 'Read them in the chat, then send them there.'
                : 'Read it in the chat, then send it there.',
            color: palette.textMuted,
          ),
          primary: Button(
            label: 'Go to chat',
            primary: true,
            onPressed: () => openNeedsYouItem(context, item),
          ),
        );
      case NeedsYouKind.device:
        // Keyed by the device, so how it ended stays once it's gone.
        return AllowDeviceCard(
          key: ValueKey(item.key),
          device: pendingDeviceOf(workspace, item),
        );
      case NeedsYouKind.orgRequest:
        // Keyed by the request, so how it ended stays once it's gone.
        return OrgRequestCard(
          key: ValueKey(item.key),
          request: orgRequestOf(workspace, item.sessionId),
        );
      case NeedsYouKind.browser:
        final session = browserSessionOf(workspace, item);
        if (session == null) return line('No longer needs you.');
        return BrowserSessionCard(
          session: session,
          local: BrowserScope.localOf(context),
        );
      case NeedsYouKind.entry || NeedsYouKind.chat:
        final entry = this.entry;
        if (item.kind == NeedsYouKind.chat && _chat == null) {
          return line('This chat was deleted.');
        }
        if (entry == null) {
          return line(
            failed ?? 'Loading…',
            color: failed == null ? null : palette.danger,
          );
        }
        final card =
            waitingCard(entry, agentId: item.agentId, chatId: item.chatId) ??
            line(
              item.kind == NeedsYouKind.chat
                  ? 'Open the chat to answer this.'
                  : 'Open the conversation to answer this.',
            );
        final about = _cardItems;
        if (about.isEmpty) return card;
        // What on the checklist the card is about, above it.
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            for (final (:checklistAgentId, item: waiting) in about)
              Padding(
                padding: const EdgeInsets.only(bottom: Space.s),
                child: Text.rich(
                  FindHighlight.mark(
                    context,
                    TextSpan(
                      text: cardItemWords(
                        workspace,
                        checklistAgentId: checklistAgentId,
                        cardAgentId: item.agentId,
                        item: waiting,
                      ),
                    ),
                  ),
                  style: TextStyles.caption.copyWith(color: palette.textMuted),
                ),
              ),
            card,
          ],
        );
    }
  }
}

/// What an action item's button says ([NeedsYouItem.isAction]).
String needsYouActionLabel(NeedsYouItem item, Workspace workspace) =>
    switch (item.kind) {
      NeedsYouKind.signIn => 'Sign in again',
      NeedsYouKind.vault => 'Unlock secrets…',
      _ when isOrgClaktory(workspace) => 'Save the key…',
      _ => 'Save recovery key…',
    };

/// Does what an action item asks, with no card to open first: signs in
/// again (Settings → Providers shows how it goes), or opens the form that
/// unlocks the secrets or saves the recovery key.
void actOnNeedsYouItem(BuildContext context, NeedsYouItem item) {
  switch (item.kind) {
    case NeedsYouKind.signIn:
      final backend = AppScope.of(context);
      final account = signInAccount(backend.workspace.workspace, item);
      if (account == null) return;
      fireAndLog(
        AppScope.scope(context).login.start(
          item.providerId,
          account.methodId.isEmpty ? 'oauth' : account.methodId,
          addAccount: true,
        ),
      );
      AppScope.openProviders(context);
    case NeedsYouKind.vault:
      showModal(context, (context, close) => UnlockSecretsForm(close: close));
    case NeedsYouKind.recoveryKey:
      showModal(context, (context, close) => SaveRecoveryKeyForm(close: close));
    default:
  }
}

/// Opens where [item] is answered: the conversation at its card, the chat,
/// or the pipe; leaving the page it's opened from unless [closePage] is
/// false (focus mode leaves itself first, #514).
void openNeedsYouItem(
  BuildContext context,
  NeedsYouItem item, {
  bool closePage = true,
}) {
  if (item.kind == NeedsYouKind.dmSend) {
    // The chat over Needs you, from the person's own conversations; its
    // review card sends it.
    fireAndLog(openDmChat(context, item.conversationId));
    return;
  }
  final backend = AppScope.of(context);
  final parts = _Words(item, backend.workspace.workspace);
  final chat = parts._chat;
  if (closePage) AppScope.closePage(context);
  final agent = parts._agent;
  final pipe = parts._pipe;
  if (item.kind == NeedsYouKind.providerWait) {
    // The first that waits: its wait line has the same ways forward.
    final wait = providerWaitOf(backend.workspace.workspace, item.providerId);
    final waiting = wait == null ? null : firstWaiter(wait);
    if (wait != null && wait.agentIds.isNotEmpty) {
      fireAndLog(backend.selectAgent(waiting!));
    } else if (waiting != null && waiting.isNotEmpty) {
      final chat = [
        for (final chat in backend.workspace.workspace.chats)
          if (chat.id == waiting) chat,
      ].firstOrNull;
      if (chat != null) openChat(context, chat);
    }
  } else if (item.isAlert && item.pipeId.isEmpty) {
    // Its agent's conversation; Claktory's own alerts have none.
    if (item.agentId.isNotEmpty) fireAndLog(backend.selectAgent(item.agentId));
  } else if (item.kind == NeedsYouKind.browser) {
    // Its card shows in the agent's conversation the whole time.
    fireAndLog(backend.selectAgent(item.agentId));
  } else if (item.kind == NeedsYouKind.entry) {
    fireAndLog(() async {
      // A pipe's liaison's conversation shows in its pipe.
      if (agent != null && agent.pipeId.isNotEmpty) {
        await backend.selectPipe(agent.pipeId);
      } else {
        await backend.selectAgent(item.agentId);
      }
      backend.reveal.reachSeq(item.agentId, item.seq);
    }());
  } else if (item.kind == NeedsYouKind.chat) {
    if (chat != null) openChat(context, chat);
  } else {
    final liaison = pipe == null
        ? null
        : pipeLiaison(backend.workspace.workspace, pipe);
    fireAndLog(() async {
      await backend.selectPipe(item.pipeId);
      // Among its liaison's conversation, at the message's card.
      if (item.kind == NeedsYouKind.pipeHeld ||
          item.kind == NeedsYouKind.pipeUnanswered) {
        backend.reveal.reachExtra(
          liaison?.id ?? pipeChatRevealId(item.pipeId),
          pipeItemKey(item.seq),
        );
      }
    }());
  }
  // On a phone, the conversation is pushed over the list.
  PhoneNavigation.of(context)?.value = true;
}

/// A 16px → (Lucide's arrow-right), for going somewhere in Claktory; ↗
/// would mean leaving it.
/// How wide Go to's [Button], its arrow and [label], is here: as wide as
/// its words, at a finger's gutters on a touch screen.
double _goToWidth(BuildContext context, String label) {
  final touch = touchFirst(context);
  final words = TextPainter(
    text: TextSpan(
      text: label,
      style: touch ? PhoneType.label : TextStyles.label,
    ),
    textScaler: MediaQuery.textScalerOf(context)
        .clamp(maxScaleFactor: touch ? 2 : double.infinity),
    textDirection: TextDirection.ltr,
    maxLines: 1,
  )..layout();
  final width =
      words.width + 16 + (Space.s - 2) + 2 * (touch ? Touch.gutter : Space.m);
  words.dispose();
  return width;
}

class _ArrowGlyph extends StatelessWidget {
  const _ArrowGlyph({required this.color});

  final Color color;

  @override
  Widget build(BuildContext context) =>
      CustomPaint(size: const Size.square(16), painter: _ArrowPainter(color));
}

class _ArrowPainter extends CustomPainter {
  _ArrowPainter(this.color);

  final Color color;
  static final _shaft = svgPath('M5 12h14');
  static final _head = svgPath('m12 5 7 7-7 7');

  @override
  void paint(Canvas canvas, Size size) {
    final scale = size.width / 24;
    canvas.scale(scale);
    final paint = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.5 / scale
      ..strokeJoin = StrokeJoin.round
      ..strokeCap = StrokeCap.round;
    canvas
      ..drawPath(_shaft, paint)
      ..drawPath(_head, paint);
  }

  @override
  bool shouldRepaint(_ArrowPainter old) => old.color != color;
}

/// What a waiting card in [entry] asks, in a line; [agentId] is whose
/// conversation shows it. It names a decision in an agent's or a device's
/// words, so what reorders them shows by its code (proseCodes, Fugo).
String waitingSummary(Entry entry, Backend backend, {String? agentId}) =>
    proseCodes(_waitingLine(entry, backend, agentId: agentId));

String _waitingLine(Entry entry, Backend backend, {String? agentId}) =>
    switch (entry.whichKind()) {
      Entry_Kind.secretRequest => secretRequestSummary(
        entry.secretRequest,
        backend.workspace.workspace,
        shownIn: agentId,
      ),
      Entry_Kind.connectProposal =>
        'Suggests connecting '
            '${serviceName(backend, entry.connectProposal.connectorId)}',
      Entry_Kind.devicePairing => 'Adds a device: ${entry.devicePairing.name}',
      Entry_Kind.proposal =>
        'To ${rivetIn(backend.workspace.workspace)?.name ?? 'Rivet'}: '
            '${proposalHeadline(entry.proposal)}',
      Entry_Kind.secretApproval =>
        'Wants to use ${entry.secretApproval.secretNames.join(', ')}',
      Entry_Kind.askPerson => askSummary(entry.askPerson),
      Entry_Kind.pipeStart => pipeStartSummary(entry.pipeStart),
      Entry_Kind.appGrant => appGrantSummary(
        entry.appGrant,
        backend.workspace.workspace,
      ),
      Entry_Kind.appAccess => appAccessSummary(
        entry.appAccess,
        backend.workspace.workspace,
      ),
      Entry_Kind.computerRequest => computerRequestSummary(
        entry.computerRequest,
        backend.workspace.workspace,
      ),
      Entry_Kind.orgCreateRequest => orgCreateSummary(entry.orgCreateRequest),
      Entry_Kind.updateRequest => updateRequestSummary(entry.updateRequest),
      Entry_Kind.providerRequest => providerRequestSummary(
        entry.providerRequest,
      ),
      _ => 'Waiting for your answer',
    };

/// What a proposal asks Rivet to do, in a line: its text's first sentence.
String proposalHeadline(Proposal proposal) {
  final line = proposal.text.trim().split('\n').first.trim();
  final end = RegExp(r'[.!?](\s|$)').firstMatch(line);
  return end == null ? line : line.substring(0, end.start + 1);
}

/// The card for a waiting [entry] of [agentId]'s (or, with [chatId], of
/// that chat's), with its real controls, as its conversation shows it;
/// null for a kind this app can't show.
Widget? waitingCard(
  Entry entry, {
  required String agentId,
  String chatId = '',
}) => switch (entry.whichKind()) {
  Entry_Kind.secretRequest => SecretRequestCard(
    key: ValueKey(entry.secretRequest.id),
    entry.secretRequest,
    shownIn: agentId,
  ),
  Entry_Kind.connectProposal => ConnectProposalCard(
    key: ValueKey(entry.connectProposal.id),
    entry.connectProposal,
  ),
  Entry_Kind.devicePairing => DevicePairingCard(
    key: ValueKey(entry.devicePairing.id),
    entry.devicePairing,
  ),
  Entry_Kind.proposal => ProposalCard(
    key: ValueKey(entry.proposal.id),
    entry.proposal,
    agentId: agentId,
    // Explicit, so a card shown over a chat isn't taken for the chat's.
    chatId: chatId,
  ),
  Entry_Kind.askPerson => AskPersonCard(
    key: ValueKey('$agentId/${entry.seq}'),
    entry.askPerson,
    agentId: agentId,
    seq: entry.seq.toInt(),
  ),
  Entry_Kind.secretApproval => SecretApprovalCard(
    key: ValueKey('$agentId/${entry.seq}'),
    entry.secretApproval,
    seq: entry.seq.toInt(),
  ),
  Entry_Kind.pipeStart => PipeStartCard(
    key: ValueKey(entry.pipeStart.id),
    entry.pipeStart,
  ),
  Entry_Kind.appGrant => AppGrantCard(
    key: ValueKey(entry.appGrant.id),
    entry.appGrant,
    agentId: agentId,
    seq: entry.seq.toInt(),
  ),
  Entry_Kind.appAccess => AppAccessCard(
    key: ValueKey(entry.appAccess.id),
    entry.appAccess,
    agentId: agentId,
    seq: entry.seq.toInt(),
  ),
  Entry_Kind.computerRequest => ComputerRequestCard(
    key: ValueKey(entry.computerRequest.id),
    entry.computerRequest,
    agentId: agentId,
    seq: entry.seq.toInt(),
  ),
  Entry_Kind.orgCreateRequest => OrgCreateCard(
    key: ValueKey(entry.orgCreateRequest.id),
    entry.orgCreateRequest,
    agentId: agentId,
    seq: entry.seq.toInt(),
  ),
  Entry_Kind.updateRequest => UpdateRequestCard(
    key: ValueKey(entry.updateRequest.id),
    entry.updateRequest,
    agentId: agentId,
    seq: entry.seq.toInt(),
  ),
  Entry_Kind.providerRequest => ProviderRequestCard(
    key: ValueKey(entry.providerRequest.id),
    entry.providerRequest,
    agentId: agentId,
    seq: entry.seq.toInt(),
  ),
  _ => null,
};

/// How many things need the person, on the chip.
String needsYouChipText(int count) =>
    count == 1 ? '1 needs you' : '$count need you';

/// What the chip says to VoiceOver.
String needsYouChipLabel(int count) => count == 1
    ? '1 thing needs your answer. Show it.'
    : '$count things need your answer. Show them.';

/// Over every conversation, at its top right, while anything anywhere
/// waits for the person's answer: a floating chip saying how many ("2 need
/// you"). A click drops the Needs you bubbles down under it, over the
/// conversation, which stays as it is; another click folds them away. What
/// the person answers there stays, answered, while it's open. With nothing
/// waiting and nothing open, it's nothing at all.
class NeedsYouChip extends StatefulWidget {
  const NeedsYouChip({super.key, this.onOpen});

  /// Opens the bubbles some other way (a phone's sheet) instead of
  /// dropping them down under the chip.
  final VoidCallback? onOpen;

  /// Folds the drop-down [context] sits in, if it's open: something in it
  /// opened elsewhere (a file as a pane), which the drop-down would cover.
  static void foldAround(BuildContext context) =>
      context.findAncestorStateOfType<_NeedsYouChipState>()?._foldIfOpen();

  @override
  State<NeedsYouChip> createState() => _NeedsYouChipState();
}

class _NeedsYouChipState extends State<NeedsYouChip> {
  var _open = false;

  /// The drop-down takes the keys as it opens, so Esc folds it at once,
  /// and gives them back as it folds to what had them before.
  final _keys = FocusNode(debugLabel: 'Needs you drop-down');
  FocusNode? _before;

  /// What had the keys as the pointer went down on the chip: a click
  /// outside a field takes them from it before the chip's tap comes.
  FocusNode? _beforeClick;

  void _toggle() {
    final onOpen = widget.onOpen;
    if (onOpen != null) return onOpen();
    if (_open) {
      final before = _before;
      _before = null;
      if (_keys.hasFocus || FocusManager.instance.primaryFocus == null) {
        if (before != null &&
            before.context != null &&
            before.canRequestFocus) {
          before.requestFocus();
        } else {
          _keys.unfocus();
        }
      }
    } else {
      _before = _beforeClick ?? FocusManager.instance.primaryFocus;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && _open) _keys.requestFocus();
      });
    }
    _beforeClick = null;
    setState(() => _open = !_open);
  }

  void _foldIfOpen() {
    if (_open && widget.onOpen == null) _toggle();
  }

  @override
  void dispose() {
    _keys.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final backend = AppScope.of(context);
    return ListenableBuilder(
      listenable: backend.workspace,
      builder: (context, _) {
        final count = needsYouCount(backend.workspace.workspace);
        if (count == 0 && !_open) return const SizedBox.shrink();
        return LayoutBuilder(
          builder: (context, constraints) {
            final chip = _chip(context, count);
            if (!_open) return chip;
            final width = constraints.maxWidth.isFinite
                ? constraints.maxWidth.clamp(0.0, 440.0)
                : 440.0;
            return CallbackShortcuts(
              bindings: {
                const SingleActivator(LogicalKeyboardKey.escape): _toggle,
              },
              child: Focus(
                focusNode: _keys,
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.end,
                  children: [
                    chip,
                    const SizedBox(height: Space.xs),
                    Flexible(child: _panel(context, width)),
                  ],
                ),
              ),
            );
          },
        );
      },
    );
  }

  Widget _chip(BuildContext context, int count) {
    final palette = Palette.of(context);
    return Semantics(
      button: true,
      expanded: _open,
      label: count == 0 ? 'Close' : needsYouChipLabel(count),
      // Its own element, which VoiceOver presses as a click does
      // (Abbacchio's row 1615).
      container: true,
      onTap: _toggle,
      excludeSemantics: true,
      child: Listener(
        onPointerDown: (_) =>
            _beforeClick = _open ? null : FocusManager.instance.primaryFocus,
        child: Pressable(
          onTap: _toggle,
          builder: (context, hovered) => AnimatedContainer(
            duration: Motion.fast,
            curve: Curves.easeOut,
            constraints: BoxConstraints(minHeight: Metrics.of(context).target),
            padding: const EdgeInsets.only(
              left: Space.xs + 2,
              right: Space.s + 2,
            ),
            decoration: BoxDecoration(
              // Over the conversation: selected's tint laid on the chip's own
              // fill, never see-through.
              color: hovered || _open
                  ? Color.alphaBlend(palette.selected, palette.sidebar)
                  : palette.sidebar,
              borderRadius: BorderRadius.circular(Radii.floating),
              border: Border.all(color: palette.hairline),
              boxShadow: floatingShadow,
            ),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                if (count > 0) ...[
                  NeedsYouMark(count: count, label: ''),
                  const SizedBox(width: Space.xs + 2),
                ],
                Text(
                  count == 0 ? 'Close' : needsYouChipText(count),
                  style: TypeScale.of(context).label.copyWith(
                    color: palette.text,
                    fontWeight: FontWeight.w500,
                  ),
                ),
                // It drops down: a sheet from below has no need of it.
                if (widget.onOpen == null) ...[
                  const SizedBox(width: Space.xs + 2),
                  AnimatedRotation(
                    turns: _open ? 0.5 : 0,
                    duration: Motion.fast,
                    curve: Curves.easeOut,
                    child: Chevron(color: palette.textMuted, down: true),
                  ),
                ],
              ],
            ),
          ),
        ),
      ),
    );
  }

  Widget _panel(BuildContext context, double width) {
    final palette = Palette.of(context);
    return Container(
      width: width,
      clipBehavior: Clip.antiAlias,
      decoration: BoxDecoration(
        color: palette.canvas,
        borderRadius: BorderRadius.circular(Radii.floating),
        border: Border.all(color: palette.hairline),
        boxShadow: floatingShadow,
      ),
      child: const NeedsYouList(
        shrinkWrap: true,
        padding: EdgeInsets.fromLTRB(Space.s, Space.s, Space.s, 0),
      ),
    );
  }
}

/// What the x on an answered row says to VoiceOver, TalkBack and tests,
/// naming whose it was, since it's often reached away from the row's words:
/// an agent's ([agent]) as theirs, anything else as from [who].
String clearAnsweredLabel({String? agent, required String who}) =>
    agent != null ? "Clear $agent's request" : 'Clear the request from $who';

/// The x at the end of a row answered here: out of the list at once. A
/// key's Tab reaches it, Return or Space presses it.
class _RemoveAnswered extends StatefulWidget {
  const _RemoveAnswered({required this.label, required this.onRemove});

  /// [clearAnsweredLabel]'s.
  final String label;
  final VoidCallback onRemove;

  @override
  State<_RemoveAnswered> createState() => _RemoveAnsweredState();
}

class _RemoveAnsweredState extends State<_RemoveAnswered> {
  var _hovered = false;
  var _focused = false;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final lit = _hovered || _focused;
    final x = Container(
      width: 28,
      height: 28,
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: lit ? palette.hover : const Color(0x00000000),
        borderRadius: BorderRadius.circular(Radii.control),
        border: Border.all(
          color: _focused ? palette.signal : const Color(0x00000000),
        ),
      ),
      child: CloseGlyph(color: lit ? palette.text : palette.textMuted),
    );
    return Semantics(
      container: true,
      button: true,
      label: widget.label,
      onTap: widget.onRemove,
      excludeSemantics: true,
      child: FocusableActionDetector(
        mouseCursor: SystemMouseCursors.click,
        onShowHoverHighlight: (value) => setState(() => _hovered = value),
        onShowFocusHighlight: (value) => setState(() => _focused = value),
        actions: {
          ActivateIntent: CallbackAction<ActivateIntent>(
            onInvoke: (_) {
              widget.onRemove();
              return null;
            },
          ),
        },
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: widget.onRemove,
          // A finger's target on touch, the x in its middle.
          child: touchFirst(context)
              ? SizedBox.square(
                  dimension: Metrics.of(context).target,
                  child: Center(child: x),
                )
              : x,
        ),
      ),
    );
  }
}

/// A row that left the list while in view (answered elsewhere, taken
/// back): it fades where it was, taking no taps, until the list closes up
/// over it once no finger is down (#599, row 688).
class _Leaving extends StatelessWidget {
  const _Leaving({super.key, required this.child});

  final Widget child;

  @override
  Widget build(BuildContext context) => IgnorePointer(
    child: ExcludeSemantics(
      child: TweenAnimationBuilder<double>(
        tween: Tween(begin: 1, end: 0),
        duration: MediaQuery.disableAnimationsOf(context)
            ? Duration.zero
            : Motion.base,
        curve: Curves.easeOut,
        builder: (context, shown, child) =>
            Opacity(opacity: shown, child: child),
        child: child,
      ),
    ),
  );
}
