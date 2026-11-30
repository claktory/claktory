// Needs you's focus mode (#514, Formaggio's spec): the whole window becomes
// what waits for the person, one card at a time, answered with the fewest
// clicks and keys, on to the next by itself once Claktory has accepted the
// answer.
//
// FocusSession holds the sitting's rules, apart from any layout, so the
// Mac's three columns (here), the iPad's tiers (ipad/focus.dart) and the
// iPhone's one card per screen drive the same one. The app keeps nothing
// of it: what waits is the backend's, and whether this device is in focus
// mode is the backend's too (Settings.focus_mode, §9.1).
import 'dart:async';
import 'dart:math' as math;

import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart'
    show TargetPlatform, defaultTargetPlatform;
import 'package:flutter/gestures.dart'
    show
        GestureBinding,
        PointerScrollEvent,
        PointerSignalEvent,
        kBackMouseButton;
import 'package:flutter/scheduler.dart' show SchedulerBinding;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'account_page_approval.dart' show PageRequestWatch, pageRequestEnded;
import 'annotations.dart' show CommentsTo;
import 'ask_card.dart'
    show AskThread, ReviewShownRevision, askOutcome, currentStep;
import 'backend.dart';
import 'characters/character.dart';
import 'chats.dart' show ChatMessageTarget, ChatScope, chatColor;
import 'claktory_identity.dart' show claktoryName, claktoryNameInText;
import 'command_card.dart' show CommandRunsShown, commandSummary;
import 'connection.dart' show restartingForUpdate;
import 'controls.dart';
import 'focus_layout.dart';
import 'focus_mode.dart'
    show
        focusSessionOf,
        leaveFocusModeForConversation,
        leaveFocusModeForRecord,
        setFocusMode;
import 'dictation.dart'
    show
        Dictation,
        DictationFor,
        DictationHold,
        addingWords,
        sayingInto,
        wordsBeforeAnswer;
import 'decision.dart' show QuietLink;
import 'identity.dart';
import 'markdown.dart' show Markdown, markdownToPlain;
import 'held_answers.dart';
import 'inbox.dart';
import 'name_role_line.dart';
import 'layout.dart' show viewerKindFor, viewerLeaf;
import 'message_box.dart' show AgentMessageTarget, MessageBox, MessageTarget;
import 'card_answer.dart';
import 'card_files.dart' show CardAttachButton, CardDropArea, CardFileDrop;
import 'needs_you_unasked.dart' show UnaskedFold;
import 'needs_you_alerts.dart' show alertsOf, isUrgentAlert;
import 'needs_you_entries.dart';
import 'needs_you_history.dart'
    show
        HistoryRow,
        NeedsYouTabs,
        historyByAgent,
        historyEnded,
        historyTitle,
        historyPage,
        historyWhere,
        historyWho;
import 'files_on.dart';
import 'needs_you_hold.dart' show HeldBox, NewAbovePill;
import 'mobile/metrics.dart';
import 'pane_chrome.dart' show PaneChrome;
import 'primary_key.dart' show primaryKey;
import 'pipes.dart'
    show PipeMessageView, PortalGlyph, pipeColor, pipePeerClaktory;
import 'protocol/factory/v1/factory.pb.dart';
import 'review_answer.dart' show ReviewAnswering, rememberReviewTalk;
import 'review_changes.dart'
    show ChangedSinceLine, ReviewChanges, ReviewChangesScope;
import 'rail.dart' show Claktories, ClaktoriesScope, Claktory;
import 'scope.dart';
import 'secrets.dart' show secretOutcome;
import 'state.dart' show PipeChat;
import 'taint_label.dart' show TaintLabel;
import 'transcript.dart' show AgentTints, TimelineItem, TranscriptView;
import 'usage.dart' show formatAge;
import 'viewers/file_cache.dart'
    show FileCache, originalVariant, previewVariant;
import 'viewers/previews.dart' show previewScreen, touchDevice;
import 'viewers/registry.dart'
    show FileShownScope, viewerBody, viewerIcon, viewerTitle;
import 'viewers/text.dart' show TextWheel;
import 'usage_wait.dart' show atWork;
import 'visible_codes.dart' show proseCodes, visibleCodes;
import 'voice_session.dart' show activeVoice;
import 'waiting.dart' show NeedsYouMark;
import 'windows_caption.dart' show CaptionGap;
import 'zoom.dart' show ZoomScope;
import 'ipad/workbench.dart' show keyboardOverWindow;

export 'focus_mode.dart';

/// How long a card changed by its agent takes no yes or no (§8).
const focusChangeGuard = Duration(seconds: 1);

/// How long a card just come onto the stage takes no click on its answer:
/// a second click meant for the card before never answers it unseen.
const focusArriveGuard = Duration(milliseconds: 500);

/// How long the sitting's first card may still give way to the one the
/// order puts first as the cards' times come in: too soon to be read.
/// Past it, only a card not come yet (nothing to read) gives way.
const focusSettleFor = Duration(seconds: 1);

/// How long the first ⌘↩ on a card that runs something waits for the
/// second (§5.6, Execute).
const focusPressAgainWithin = Duration(seconds: 3);

/// How long after the person answers a hand-off from Claktory's browser
/// (a code, an agreement, a sign-in) the errand's next hand-off may still
/// take the stage in place of the card moved on to: the site asking for
/// another code, say, is the same piece of work.
const focusHandoffFollows = Duration(minutes: 2);

/// How long the receipt of an accepted answer shows (§5.3).
const focusReceiptFor = Duration(seconds: 2);

/// What the stage's button that opens [item]'s conversation says, as
/// History's does: Go to chat, Go to pipe or Go to conversation.
String focusOpenLabel(NeedsYouItem item) =>
    item.kind == NeedsYouKind.chat || item.kind == NeedsYouKind.dmSend
    ? 'Go to chat'
    : item.pipeId.isNotEmpty
    ? 'Go to pipe'
    : 'Go to conversation';

/// Whether [item] has a conversation for Go to conversation to open
/// ([openNeedsYouItem]): signing in again, the secrets, the recovery key,
/// a device, Claktory's own alerts and this computer's own questions have
/// none.
bool focusGoesSomewhere(NeedsYouItem item) => switch (item.kind) {
  NeedsYouKind.entry ||
  NeedsYouKind.chat ||
  NeedsYouKind.browser ||
  NeedsYouKind.dmSend ||
  NeedsYouKind.providerWait => true,
  NeedsYouKind.alert ||
  NeedsYouKind.alertGroup => item.agentId.isNotEmpty || item.pipeId.isNotEmpty,
  _ => item.pipeId.isNotEmpty,
};

/// What stops agents now, first in the queue with a flag (§4.1): a device
/// waiting to be allowed, the secrets locked while agents wait, a usage
/// limit or a sign-in stopping them, a pipe its loop breaker paused.
bool focusUrgent(NeedsYouItem item) => switch (item.kind) {
  NeedsYouKind.device ||
  NeedsYouKind.vault ||
  NeedsYouKind.providerWait ||
  NeedsYouKind.signIn ||
  NeedsYouKind.pipeLoop => true,
  _ => false,
};

/// Where [item] goes in Needs you's order, on every device (Lucy's
/// what stops agents and urgent alerts first
/// (0), then the requests (1), then the other alerts (2); each newest
/// first.
int needsYouRank(Workspace workspace, NeedsYouItem item) =>
    focusUrgent(item) || isUrgentAlert(workspace.alerts, item)
    ? 0
    : item.isAlert
    ? 2
    : 1;

/// Where an answered card stands in the sitting.
enum FocusOutcomeState {
  /// Sent from here, not yet accepted.
  sending,

  /// Accepted: how it ended, in [FocusOutcome.words].
  ended,
}

/// How an item of the sitting ended, or that its answer is on its way.
@immutable
class FocusOutcome {
  const FocusOutcome(
    this.state,
    this.words, {
    this.here = false,
    this.replied = false,
  });

  final FocusOutcomeState state;

  /// "Sending…", "Approved", "Dismissed", "Withdrawn by June",
  /// "Answered on Matt's iPhone".
  final String words;

  /// Answered on this device: the sitting moves on from it.
  final bool here;

  /// Replied to here, rather than answered: it stays on the stage, its
  /// agent's answer coming under the reply, until the person moves on or
  /// it's resolved.
  final bool replied;
}

/// One sitting in focus mode: the queue's order, the card showing, how
/// each answered card ended, and the guards that keep a key or a tap from
/// answering what the person hasn't seen. Layout-free: every device lays
/// it out its own way.
class FocusSession extends ChangeNotifier {
  FocusSession(
    this.backend, {
    NeedsYouEntries? entries,
    DateTime Function()? now,
  }) : entries = entries ?? NeedsYouEntries.of(backend),
       _now = now ?? DateTime.now {
    _startedAt = _now();
    HardwareKeyboard.instance.addHandler(_keyEvent);
    _lifecycle;
    backend.needsYouCard.addListener(_sync);
    backend.workspace.addListener(_sync);
    // How an account page request ended comes from the account itself.
    PageRequestWatch.of(backend).addListener(notifyListeners);
    this.entries.addListener(_sync);
    backend.heldHere.addListener(_heldChanged);
    backend.answering.addListener(notifyListeners);
    _sync();
  }

  final Backend backend;
  final NeedsYouEntries entries;
  final DateTime Function() _now;

  late final DateTime _startedAt;

  /// The sitting's items in their order, waiting or answered meanwhile.
  final _order = <String>[];
  final _items = <String, NeedsYouItem>{};
  var _waiting = <String>{};

  /// Until the person first moves or answers, the order follows what's
  /// fetched (times come in as the cards do); from then it holds still.
  var _settled = false;

  /// What waited when the sitting began: while the order settles, the
  /// stage shows the first of these, so one that comes in meanwhile never
  /// takes it over.
  Set<String>? _initial;

  /// The card showing was asked for ([Backend.needsYouCard]): it stays
  /// while the order still settles around it.
  var _pinned = false;

  /// The person touched or scrolled a card, or moved on from one
  /// answered: the stage keeps its card even while the order still
  /// settles.
  var _stageHeld = false;

  final _outcomes = <String, FocusOutcome>{};

  /// When the person last answered each card here (its yes, its no, a
  /// reply): a card that stops waiting soon after was answered here.
  final _acted = <String, DateTime>{};

  /// Whether what the dock sent each card was a reply (words in place of
  /// its yes and no) rather than an answer.
  final _replies = <String, bool>{};

  /// How a card read the last time it was seen, to tell a change by its
  /// agent (§8).
  final _shapes = <String, String>{};

  String? _current;
  DateTime? _changedAt;
  Timer? _guardTimer;
  Timer? _arriveTimer;
  Timer? _receiptTimer;
  var _answered = 0;
  var _disposed = false;

  /// The receipt of the last accepted answer ("Approved · June"), for
  /// [focusReceiptFor].
  String? get receipt => _receipt;
  String? _receipt;
  String? _receiptKey;

  /// The answer the receipt shows is held by its Claktory (Undo): until it
  /// goes, Undo (and ⌘Z) takes it back.
  bool get receiptUndoes => _receiptHeld != null;
  HeldHere? _receiptHeld;

  /// A card whose answer was taken back here: shown again once it waits.
  String? _undone;

  /// Undo: takes back the answer the receipt shows, while it's held. Its
  /// request waits again, as it was, and comes back on the stage; its
  /// agent never hears of it. Gone already, the receipt says so.
  Future<void> undo() async {
    final held = _receiptHeld;
    final key = _receiptKey;
    if (held == null || key == null || _disposed) return;
    _receiptHeld = null;
    notifyListeners();
    try {
      await backend.undoAnswer(held.id);
    } on RequestFailure catch (failure) {
      if (_disposed) return;
      _say(failure is AlreadySent ? alreadySentWords : failure.message);
      return;
    }
    if (_disposed) return;
    _wordsBack(key, held.request);
    _receiptTimer?.cancel();
    _receipt = null;
    _receiptKey = null;
    if (_outcomes.remove(key) != null) _answered--;
    _acted.remove(key);
    _undone = key;
    if (_waiting.contains(key)) _backAfterUndo();
    notifyListeners();
  }

  /// Its Claktory's word that it holds an answer made here can come after
  /// the card stopped waiting: the receipt showing that card's end then
  /// gets its Undo, worded as the answer sent says.
  void _heldChanged() {
    if (_disposed) return;
    _heldFromHere();
    final key = _receiptKey;
    if (key == null || _receipt == null || _receiptHeld != null) {
      return;
    }
    final item = _items[key];
    final outcome = _outcomes[key];
    if (item == null || outcome == null || !outcome.here || outcome.replied) {
      return;
    }
    final held = heldAnswerTo(backend, item);
    if (held == null) return;
    _outcomes[key] = FocusOutcome(
      FocusOutcomeState.ended,
      focusEnded(
        heldCopy(entries.entryOf(item), held.request),
        here: true,
        who: focusWho(backend.workspace.workspace, item),
      ),
      here: true,
    );
    _showReceipt(key);
    notifyListeners();
  }

  /// A card that ended as answered elsewhere, whose answer its Claktory
  /// then says it holds for this device: answered here after all, from
  /// its conversation's card, as if from the stage.
  void _heldFromHere() {
    for (final key in [..._outcomes.keys]) {
      final outcome = _outcomes[key]!;
      final item = _items[key];
      if (item == null ||
          outcome.here ||
          outcome.state != FocusOutcomeState.ended ||
          _waiting.contains(key)) {
        continue;
      }
      final held = heldAnswerTo(backend, item);
      if (held == null) continue;
      _outcomes[key] = FocusOutcome(
        FocusOutcomeState.ended,
        focusEnded(
          heldCopy(entries.entryOf(item), held.request),
          here: true,
          who: focusWho(backend.workspace.workspace, item),
          alert: item.isAlert,
        ),
        here: true,
      );
      _answered++;
      _showReceipt(key);
      if (key == _current && !CommandRunsShown.of(backend).shows(key)) {
        _moveOn(key, _waiting);
      }
      notifyListeners();
    }
  }

  /// What was typed with an answer taken back, in its card's field again.
  void _wordsBack(String key, ClientMessage request) {
    final item = _items[key];
    final text = request.hasAnswerAsk() ? request.answerAsk.text : '';
    if (item == null || text.isEmpty) return;
    final entry = entries.entryOf(item);
    if (entry == null || !entry.hasAskPerson()) return;
    final owner = item.agentId.isNotEmpty ? item.agentId : item.chatId;
    final field = CardDrafts.of(backend)
        .field(cardKey(owner, entry.askPerson.id));
    if (field.text.trim().isEmpty) field.text = text;
  }

  void _backAfterUndo() {
    final key = _undone;
    if (key == null || !_waiting.contains(key)) return;
    _undone = null;
    _pinned = true;
    _setCurrent(key);
  }

  /// The receipt's line says [words] for [focusReceiptFor].
  void _say(String words) {
    _receipt = words;
    _receiptTimer?.cancel();
    _receiptTimer = Timer(focusReceiptFor, () {
      if (_disposed) return;
      _receipt = null;
      notifyListeners();
    });
    notifyListeners();
  }

  /// The queue shows History, what the person already decided, in place
  /// of what waits: its tabs.
  bool get history => _history;
  var _history = false;
  set history(bool value) {
    if (value == _history) return;
    _history = value;
    // Back on Waiting, the stage shows what waits again.
    if (!value) _record = null;
    notifyListeners();
  }

  /// The History row chosen: its card on the stage, as it ended, read
  /// only; null for the card that waits.
  NeedsYouRecord? get record => _record;
  NeedsYouRecord? _record;
  set record(NeedsYouRecord? value) {
    if (value == _record) return;
    _record = value;
    _over.clear();
    notifyListeners();
  }

  /// The files opened over the stage, the one showing last: each closes
  /// back to the one under it, and the last to the card as it was.
  List<OverStage> get overStage => List.unmodifiable(_over);
  final _over = <OverStage>[];

  /// Opens [over] over the stage, on whatever shows there.
  void openOver(OverStage over) {
    _settled = true;
    _over.add(over);
    notifyListeners();
  }

  /// Closes the file showing over the stage; false with none open.
  bool closeOver() {
    if (_over.isEmpty) return false;
    _over.removeLast();
    notifyListeners();
    return true;
  }

  /// The card's answer goes under the file over the stage, rather than
  /// under the card: a file it asks to have reviewed is showing.
  bool get answersOverStage {
    final item = current;
    if (item == null || _record != null) return false;
    return _over.any(
      (over) =>
          over.review?.agentId == item.agentId && over.review?.seq == item.seq,
    );
  }

  /// The queue's find (⌘F): shown under its tabs, and its words, which
  /// filter its rows.
  bool get finding => _finding;
  var _finding = false;
  final findWords = TextEditingController();
  final findFocus = FocusNode(debugLabel: 'Search Needs you');

  /// Shows the queue's find; [finding] false hides it, its words cleared.
  set finding(bool value) {
    if (value == _finding) return;
    _finding = value;
    if (!value) findWords.clear();
    notifyListeners();
  }

  /// Words came into the stage's answer field, or it emptied: what the
  /// menu offers changes ([focusFieldHasWords]).
  void wordsChanged() {
    if (!_disposed) notifyListeners();
  }

  /// This device's focus layout (Settings.focus_layouts): whether the
  /// list shows, and the conversation beside reviews and beside the rest.
  FocusLayout get layout =>
      focusLayoutOf(backend.workspace.workspace, backend.focusDeviceId);

  /// The list at the left (⌃⌘S), as this device keeps it.
  bool get listShown => layout.showList;

  /// Shows or hides the list, for every sitting on this device.
  void toggleList() =>
      unawaited(_layout(() => backend.setFocusLayout(showList: !listShown)));

  /// The card on the stage asks for a file's review: the conversation
  /// beside it follows the reviews' setting.
  bool get reviewing {
    final item = current;
    final entry = item == null ? null : entries.entryOf(item);
    return entry != null &&
        entry.hasAskPerson() &&
        entry.askPerson.reviewPath.isNotEmpty;
  }

  /// The conversation beside the stage (⇧⌘C), as this device keeps it for
  /// this kind of request.
  bool get conversationShown =>
      reviewing ? layout.showReviewConversation : layout.showConversation;

  /// Shows or hides the conversation beside this kind of request (reviews,
  /// or the rest), for every sitting on this device.
  void toggleConversation() {
    final shown = !conversationShown;
    unawaited(
      _layout(
        () => reviewing
            ? backend.setFocusLayout(showReviewConversation: shown)
            : backend.setFocusLayout(showConversation: shown),
      ),
    );
  }

  /// A layout change that didn't go leaves the layout as it was, as the
  /// Workspace still says.
  Future<void> _layout(Future<void> Function() change) async {
    try {
      await change();
    } on RequestFailure {
      return;
    }
  }

  /// The conversation has room beside the stage, where it follows this
  /// device's setting ([conversationShown]); without, it floats over the
  /// stage, opened for the moment ([contextOpen]), the setting left alone.
  bool get conversationBeside => _conversationBeside;
  var _conversationBeside = false;
  set conversationBeside(bool value) {
    if (value == _conversationBeside) return;
    _conversationBeside = value;
    notifyListeners();
  }

  /// The card on the stage has a conversation behind it for Context to
  /// show; Claktory's own alerts, a device waiting to be allowed and the
  /// rest have none, so they take no Conversation toggle and the stage
  /// keeps the whole width, the setting left for the next card with one.
  bool get hasConversation {
    final item = current;
    return item != null && focusWatchOf(item) != null;
  }

  /// Whether the conversation shows now, beside the stage or over it.
  bool get conversationOpen =>
      hasConversation &&
      (_conversationBeside ? conversationShown : _contextOpen);

  /// The Conversation toggle and ⇧⌘C: beside the stage, the setting for
  /// this kind of request; over it, for now.
  void toggleConversationOpen() {
    if (!hasConversation) return;
    if (_conversationBeside) {
      toggleConversation();
    } else {
      contextOpen = !contextOpen;
    }
  }

  /// Context, over the stage, opened for the moment.
  bool get contextOpen => _contextOpen;
  var _contextOpen = true;
  set contextOpen(bool value) {
    if (value == _contextOpen) return;
    _contextOpen = value;
    notifyListeners();
  }

  /// The card on the stage's answer, as it publishes it under the stage's
  /// [AnswerDock]: what ⌘↩, ⌘⌫ and the answer bar do.
  final answer = ValueNotifier<CardAnswer?>(null);

  /// What holding ⌘↩ or ⌘⌫ records into: the stage's answer field, while
  /// a card that takes words is showing.
  DictationHold? say;

  /// R: into the answer field.
  VoidCallback? intoField;

  /// Keys still held from before the card came up: ⌘↩ and ⌘⌫ take nothing
  /// until every key has been let go, so a held key never answers two
  /// cards (§5.1).
  var _armed = true;

  /// Keys the app still counts as held though they were let go, as far as
  /// the person goes: held when the app came back to the front or the
  /// stage was clicked, since a key let go while the window was away (⌘
  /// after ⌘-Tab) never says so. They hold nothing back until pressed
  /// again.
  final _missed = <LogicalKeyboardKey>{};

  bool get _keysHeld => HardwareKeyboard.instance.logicalKeysPressed.any(
    (key) => !_missed.contains(key),
  );

  bool _keyEvent(KeyEvent event) {
    if (event is KeyDownEvent || event is KeyUpEvent) {
      _missed.remove(event.logicalKey);
    }
    if (event is KeyUpEvent && !_keysHeld) _armed = true;
    return false;
  }

  /// The person is back at the stage (the app at the front again, or a
  /// click or touch on it): ⌘↩ and ⌘⌫ answer again, whatever key the app
  /// still thinks is held.
  void rearm() {
    _missed.addAll(HardwareKeyboard.instance.logicalKeysPressed);
    if (_armed || _disposed) return;
    _armed = true;
    notifyListeners();
  }

  late final _lifecycle = AppLifecycleListener(onResume: rearm);

  /// Its buttons would take a click or tap now: a card that waits,
  /// unchanged for a moment, with no answer of this device's to it on its
  /// way or held.
  bool get answerable {
    final key = _current;
    return key != null &&
        _record == null &&
        _waiting.contains(key) &&
        !guarded &&
        addingWords == null &&
        _outcomes[key]?.state != FocusOutcomeState.sending &&
        !_answeringHere(key);
  }

  bool _answeringHere(String key) {
    final item = _items[key];
    if (item == null) return false;
    final entry = entries.entryOf(item);
    final card = answeringCard(item, entry);
    return card != null &&
        backend.isAnswering(
          card,
          step: entry != null && entry.hasAskPerson()
              ? currentStep(entry.askPerson)
              : null,
        );
  }

  /// ⌘↩, ⌘⌫ and the rest of its keys (and the iPad's menu) would take
  /// something now: [answerable], with no key held over from before. A
  /// key the app missed being let go (one held as the window lost focus)
  /// keeps the keys waiting, never the buttons.
  bool get keysAnswerable => answerable && _armed;

  /// The answer pressed while words were said into the stage's field
  /// ([FocusAnswer.yes] or [FocusAnswer.no]): it waits for them to go in,
  /// as the person's comment, and its button says so meanwhile.
  FocusAnswer? addingWords;

  /// What's said into [answer]'s field goes in first; false when nothing
  /// is to be sent after all (a press already waiting on those words).
  Future<bool> _wordsFirst(CardAnswer answer, FocusAnswer which) async {
    final field = answer.field;
    if (field == null || !sayingInto(field)) return true;
    addingWords = which;
    notifyListeners();
    try {
      return await wordsBeforeAnswer(field);
    } finally {
      addingWords = null;
      if (!_disposed) notifyListeners();
    }
  }

  /// What ⌘↩ and the yes run now: the card's yes, its words going with it;
  /// on a card that takes no reply of its own ([CardAnswer.onReply]), its
  /// Submit once words are typed; nothing while words are typed on one
  /// whose yes takes none ([CardAnswer.wordsTakeYes]).
  static Future<void> Function()? yesOf(CardAnswer answer) {
    if (answer.typed && answer.onReply == null) return answer.onSubmit;
    if (answer.typed && !answer.wordsTakeYes) return null;
    return answer.onYes;
  }

  /// ⌘↩: the card's yes, with what's typed or said as the comment.
  ///
  /// [byKey]: from ⌘↩ (or a menu), not a click. Running a command on this
  /// computer is never one key away: on a card that asks for it
  /// ([CardAnswer.pressTwice], Execute) the first ⌘↩ only arms the second
  /// for [focusPressAgainWithin] ([pressAgain]); a click runs it at once.
  Future<void> yes({bool byKey = false}) async {
    if (keptYes) return doneKept();
    final key = _current;
    final answer = this.answer.value;
    if (key == null || answer == null || !answerable) return;
    final run = yesOf(answer);
    if (run == null) return;
    if (!await _wordsFirst(answer, FocusAnswer.yes) ||
        _disposed ||
        _current != key) {
      return;
    }
    if (byKey && answer.pressTwice && !pressAgain) {
      _pressAgainTimer?.cancel();
      _pressAgainTimer = Timer(focusPressAgainWithin, () {
        _pressAgainTimer = null;
        if (!_disposed) notifyListeners();
      });
      notifyListeners();
      return;
    }
    _pressAgainTimer?.cancel();
    _pressAgainTimer = null;
    _saidNo.remove(key);
    _resolvedHere.remove(key);
    // A legacy Submit: words in place of the yes, unless it is the yes
    // itself, taking them as its comment.
    _replies[key] =
        answer.onReply == null &&
        answer.typed &&
        !answer.wantsText &&
        run != answer.onYes;
    // A step's Done with more to do: the card comes back at the next one.
    if (_stepsLeft(key) > 1) _stepping.add(key);
    await _send(key, run);
  }

  /// The card showing no longer waits but keeps a yes of its own (an
  /// Execute run's Done): its foot's button, and ⌘↩.
  bool get keptYes {
    final key = _current;
    return key != null && !_waiting.contains(key) && focusKeptYes(answer.value);
  }

  /// [keptYes] pressed: what its card says, once, then on to the next.
  Future<void> doneKept() async {
    final key = _current;
    final run = answer.value?.onYes;
    if (!keptYes || run == null) return;
    await run();
    if (!_disposed && _current == key) next();
  }

  /// Reply (the field's pill, Return, ⌘R): what's typed or said goes as
  /// the person's words, deciding nothing; the card stays for its agent's
  /// answer.
  Future<void> reply() async {
    final key = _current;
    final answer = this.answer.value;
    if (key == null || answer == null || !answerable) return;
    final run = answer.onReply;
    if (run == null) return;
    if (!await _wordsFirst(answer, FocusAnswer.reply) ||
        _disposed ||
        _current != key) {
      return;
    }
    _saidNo.remove(key);
    _resolvedHere.remove(key);
    _replies[key] = true;
    await _send(key, run);
  }

  /// Resolve (⇧⌘R): ends the card without deciding, what's typed as the
  /// person's last words on it; the sitting goes on to the next.
  Future<void> resolve() async {
    final key = _current;
    final answer = this.answer.value;
    if (key == null || answer == null || !answerable) return;
    final run = answer.onResolve;
    if (run == null) return;
    if (!await _wordsFirst(answer, FocusAnswer.resolve) ||
        _disposed ||
        _current != key) {
      return;
    }
    _saidNo.remove(key);
    _resolvedHere.add(key);
    _replies[key] = false;
    await _send(key, run);
  }

  /// 1–9: the card's choice [index] ([CardAnswer.choices]). A question's
  /// choice answers it, with what's typed or said as the comment, as its
  /// yes would; a secret request's only chooses, sending nothing. [byKey]:
  /// from its digit, not a click.
  Future<void> pick(int index, {bool byKey = false}) async {
    final key = _current;
    final answer = this.answer.value;
    if (key == null || answer == null || index >= answer.choices.length) {
      return;
    }
    final choice = answer.choices[index];
    final run = choice.answer;
    if (run == null) {
      choice.choose();
      return;
    }
    if (!(byKey ? keysAnswerable : answerable)) return;
    if (!await _wordsFirst(answer, FocusAnswer.yes) ||
        _disposed ||
        _current != key) {
      return;
    }
    _saidNo.remove(key);
    _resolvedHere.remove(key);
    _replies[key] = false;
    await _send(key, run);
  }

  /// The first ⌘↩ on a card that runs something armed the second: "Press
  /// ⌘↩ again to run".
  bool get pressAgain => _pressAgainTimer != null;
  Timer? _pressAgainTimer;

  /// ⌘⌫: the card's no, at once, with what's typed or said in its field
  /// as the person's comment.
  Future<void> no() async {
    final key = _current;
    final answer = this.answer.value;
    if (key == null || answer == null || !answerable) return;
    final run = answer.onNo;
    if (run == null) return;
    if (!await _wordsFirst(answer, FocusAnswer.no) ||
        _disposed ||
        _current != key) {
      return;
    }
    _resolvedHere.remove(key);
    // Can't do this on a procedure's step: it waits for its agent to fix
    // the step, as a reply waits for its answer, and the stage stays.
    if (_stepsLeft(key) > 0) {
      _couldnt[key] = "Couldn't do step ${_stepAt(key)}";
      _replies[key] = true;
    } else {
      _saidNo.add(key);
      _replies[key] = false;
    }
    await _send(key, () => run(null));
  }

  /// The cards whose no went from here: their receipt says Dismissed, since
  /// the card held reads as it was before the answer (Zucchero row 650).
  final _saidNo = <String>{};

  /// Cards whose procedure step went from here with more steps after it:
  /// held by their Claktory for Undo, they're gone from what waits until
  /// the answer goes, then come back at the next step, and the stage
  /// waits for them rather than moving on.
  final _stepping = <String>{};

  /// What a Can't do this from here on a procedure's step reads, while
  /// its agent fixes the step: "Couldn't do step 3".
  final _couldnt = <String, String>{};

  /// The errand whose hand-off the person just answered here, and when:
  /// its next hand-off comes onto the stage in place of the card moved on
  /// to, while they haven't touched or moved since.
  ({String errand, DateTime at})? _handoff;

  /// The steps of [key]'s procedure still to do; 0 for a card that isn't
  /// one.
  int _stepsLeft(String key) {
    final item = _items[key];
    final entry = item == null ? null : entries.entryOf(item);
    if (entry == null || !entry.hasAskPerson()) return 0;
    return entry.askPerson.steps
        .where(
          (step) =>
              step.state == AskStepState.ASK_STEP_STATE_PENDING ||
              step.state == AskStepState.ASK_STEP_STATE_UNSPECIFIED,
        )
        .length;
  }

  /// The number of the step [key]'s procedure is at, counting from 1.
  int _stepAt(String key) {
    final entry = entries.entryOf(_items[key]!);
    final steps = entry?.askPerson.steps ?? const <AskStep>[];
    final at = steps.indexWhere(
      (step) =>
          step.state == AskStepState.ASK_STEP_STATE_PENDING ||
          step.state == AskStepState.ASK_STEP_STATE_UNSPECIFIED,
    );
    return at < 0 ? steps.length : at + 1;
  }

  /// The cards Resolve closed from here: their receipt says Resolved, as
  /// [_saidNo]'s say Dismissed.
  final _resolvedHere = <String>{};

  /// Cards answered here whose outcome was worded from the card as it read
  /// before the answer came back: worded again once it does.
  final _staleEnded = <String>{};

  /// [run], marking [key] as sent from here: it moves on once the card
  /// stops waiting; refused, it stays.
  Future<void> _send(String key, Future<void> Function() run) async {
    sending(key);
    try {
      await run();
    } on AnswerNotSent {
      // Nothing went (a confirmation cancelled, a first press arming the
      // second): the card stays, with no error, uncounted.
      notSent(key);
      return;
    } catch (error) {
      notSent(key);
      if (error is RequestFailure) return;
      rethrow;
    }
    // Accepted and still waiting (a step answered, its next one in place):
    // no longer on its way.
    if (!_disposed &&
        _waiting.contains(key) &&
        _outcomes[key]?.state == FocusOutcomeState.sending) {
      _stepping.remove(key);
      _outcomes.remove(key);
      notifyListeners();
    }
  }

  /// Every item of the sitting, in its order: waiting, then answered here
  /// meanwhile where they were.
  List<NeedsYouItem> get items => [for (final key in _order) _items[key]!];

  /// The items still waiting, in order.
  List<NeedsYouItem> get waiting => [
    for (final key in _order)
      if (_waiting.contains(key)) _items[key]!,
  ];

  NeedsYouItem? itemOf(String key) => _items[key];

  bool isWaiting(String key) => _waiting.contains(key);

  /// The requests the person replied on whose agents haven't answered
  /// yet, oldest reply first: the queue's Replied, under what waits.
  List<NeedsYouItem> get replied =>
      repliedNeedsYouItems(backend.workspace.workspace);

  /// [key] is among [replied]: its agent has the person's reply and owes
  /// an answer on it.
  bool isReplied(String key) => replied.any((item) => item.key == key);

  /// What the stage's foot says in place of [item]'s answer: whose answer
  /// it awaits, once replied on ("Waiting for June's answer."); how it
  /// ended, taken back or answered elsewhere or here; null while it's the
  /// person's to answer.
  String? footOf(NeedsYouItem item) {
    if (_waiting.contains(item.key)) return null;
    if (isReplied(item.key)) {
      final line = repliedRowLine(backend.workspace.workspace, item);
      return line.endsWith('…') ? line : '$line.';
    }
    final outcome = outcomeOf(item.key);
    return outcome?.state == FocusOutcomeState.ended ? outcome!.words : null;
  }

  /// [item]'s agent is at work on the person's reply to it.
  bool answeringNow(NeedsYouItem item) =>
      isReplied(item.key) &&
      backend.workspace.agent(item.agentId)?.status ==
          AgentStatus.AGENT_STATUS_WORKING;

  /// Shows [item], one of [replied], on the stage with its talk. It
  /// leaves the sitting again once the person moves on, unless its agent
  /// answered on it meanwhile and it waits again.
  void showReplied(NeedsYouItem item) {
    if (!_items.containsKey(item.key)) {
      _items[item.key] = item;
      entries.hold(item);
      _place(item.key, needsYouRank(backend.workspace.workspace, item));
      _lookedAt = item.key;
    }
    select(item.key);
  }

  /// The Replied row brought into the sitting to be looked at.
  String? _lookedAt;

  /// [replied] as of the last change: a key in it waiting again is its
  /// agent's answer.
  var _replied = <String>{};

  /// Back from Replied with its agent's answer, not opened since: its
  /// row says so.
  final _answeredBack = <String>{};

  /// Waiting again after the person's reply, with its agent's answer on
  /// it, not left since.
  final _newAnswer = <String>{};

  /// [key]'s agent answered on it since the person replied: its answer is
  /// marked New on the card until the person moves on.
  bool answerIsNew(String key) =>
      _newAnswer.contains(key) && _waiting.contains(key);

  /// [key] came back from Replied with its agent's answer and hasn't been
  /// opened since.
  bool answeredBack(String key) => _answeredBack.contains(key);

  /// How [key] ended, or that its answer is on its way; null while it
  /// waits untouched.
  FocusOutcome? outcomeOf(String key) {
    final outcome = _outcomes[key];
    final item = _items[key];
    if (outcome == null ||
        item == null ||
        outcome.state != FocusOutcomeState.ended) {
      return outcome;
    }
    // A request from the account page: how it ended as the account says,
    // read now (this device fetches it once it stops waiting), never
    // assumed answered elsewhere.
    if (item.kind == NeedsYouKind.accountPage) {
      return FocusOutcome(
        FocusOutcomeState.ended,
        pageRequestEnded(backend, item.sessionId),
        here: outcome.here,
        replied: outcome.replied,
      );
    }
    // Which device answered it, once the card says (§9.2): its words
    // follow, read now rather than when it stopped waiting.
    final entry = entries.entryOf(item);
    final on = entry != null && entry.hasAnsweredOn() ? entry.answeredOn : null;
    if (on == null) return outcome;
    final here = on.deviceId == backend.focusDeviceId;
    return FocusOutcome(
      FocusOutcomeState.ended,
      focusEnded(
        entry,
        here: here,
        who: focusWho(backend.workspace.workspace, item),
        device: on.deviceName,
      ),
      here: outcome.here,
      replied: outcome.replied,
    );
  }

  /// The card on the stage; null with nothing left.
  NeedsYouItem? get current => _current == null ? null : _items[_current];

  /// Its place among those waiting, from 1, and how many wait: "3 of 7".
  (int, int) get position {
    final waiting = this.waiting;
    final at = waiting.indexWhere((item) => item.key == _current);
    return (at + 1, waiting.length);
  }

  /// How many the person answered this sitting, and since when: "You
  /// answered 14 in 23 min." Counted here and never kept.
  int get answered => _answered;
  DateTime get startedAt => _startedAt;

  /// The current card changed in the last [focusChangeGuard]: its yes and
  /// no take nothing (§8), and the yes reads "Updated".
  /// Ended (focus mode left): nothing may be set on it any more.
  bool get disposed => _disposed;

  /// The current card came onto the stage in the last [focusArriveGuard]:
  /// its buttons take no click yet.
  bool get arriving => _arriveTimer != null;

  bool get guarded {
    final at = _changedAt;
    return at != null &&
        _guardTimer != null &&
        _now().difference(at) < focusChangeGuard;
  }

  /// Makes [key] the card on the stage.
  void select(String key) {
    if (!_items.containsKey(key)) return;
    _handoff = null;
    if (key == _current) {
      record = null;
      return;
    }
    _record = null;
    _settled = true;
    _setCurrent(key);
    notifyListeners();
  }

  /// The next card still waiting, after the current one; past the last,
  /// the first. Answered cards are skipped.
  void next() => _step(1);

  /// The waiting card before the current one.
  void previous() => _step(-1);

  void _step(int by) {
    _handoff = null;
    final waiting = this.waiting;
    if (waiting.isEmpty) {
      // On from the last card, answered or replied on: nothing left.
      if (_current != null && !_waiting.contains(_current)) {
        _record = null;
        _settled = true;
        _setCurrent(null);
        notifyListeners();
      }
      return;
    }
    _record = null;
    _settled = true;
    final keys = [for (final item in waiting) item.key];
    var at = keys.indexOf(_current ?? '');
    if (at < 0) {
      // On an answered card: the next waiting one after its place.
      final place = _order.indexOf(_current ?? '');
      final after = [
        for (final key in _order.skip(place + 1))
          if (_waiting.contains(key)) key,
      ];
      _setCurrent(by > 0 ? (after.firstOrNull ?? keys.first) : keys.last);
    } else {
      _setCurrent(keys[(at + by) % keys.length]);
    }
    notifyListeners();
  }

  /// The person answered [key] here (its yes, its no, a reply): if it
  /// stops waiting, it was this device's answer, and the sitting moves on.
  /// Until then its row says "Sending…".
  void sending(String key) {
    if (!_items.containsKey(key)) return;
    _handoff = null;
    _settled = true;
    _acted[key] = _now();
    if (_waiting.contains(key)) {
      _outcomes[key] = const FocusOutcome(
        FocusOutcomeState.sending,
        'Sending…',
        here: true,
      );
    }
    notifyListeners();
  }

  /// The person pressed something in [key]'s card here (one of its own
  /// buttons): if it stops waiting soon after, it was their answer here.
  void touched(String key) {
    if (!_items.containsKey(key)) return;
    _acted[key] = _now();
    _stageHeld = true;
    _handoff = null;
  }

  /// The person scrolled the card on the stage: it stays there while the
  /// order settles, as a touch keeps it.
  void reading() {
    _stageHeld = true;
    _handoff = null;
  }

  /// The answer to [key] didn't go (refused, the connection dropped, or
  /// a Can't do this that asks what's in the way first): the card stays,
  /// with the card's own error, nothing moves on, and what the press
  /// meant to do with the card is forgotten.
  void notSent(String key) {
    _acted.remove(key);
    _saidNo.remove(key);
    _resolvedHere.remove(key);
    _replies.remove(key);
    _couldnt.remove(key);
    _stepping.remove(key);
    if (_outcomes[key]?.state == FocusOutcomeState.sending) {
      _outcomes.remove(key);
      notifyListeners();
    }
  }

  void _setCurrent(String? key) {
    if (key == _current) return;
    final before = _current;
    _current = key;
    _answeredBack.remove(key);
    _newAnswer.remove(before);
    if (before != null) _forget(before);
    _over.clear();
    _pressAgainTimer?.cancel();
    _pressAgainTimer = null;
    // The card before's answer goes with it (one that publishes nothing
    // keeps none of the last's).
    if (answer.value case final answer? when answer.key != key) {
      this.answer.value = null;
    }
    _changedAt = null;
    _armed = !_keysHeld;
    _arriveTimer?.cancel();
    _arriveTimer = null;
    if (key != null) {
      _arriveTimer = Timer(focusArriveGuard, () {
        _arriveTimer = null;
        if (!_disposed) notifyListeners();
      });
      _shapes[key] = _shape(key);
      unawaited(_fetchNext());
    }
  }

  /// While a request is read, the file the next one asks to have reviewed
  /// is fetched onto this device ([fetchAhead]), after the frame that
  /// starts reading the request's own, so moving on doesn't wait.
  Future<void> _fetchNext() async {
    await SchedulerBinding.instance.endOfFrame;
    final current = _current;
    if (_disposed || current == null) return;
    final place = _order.indexOf(current);
    final next = [
      ..._order.skip(place + 1),
      ..._order.take(math.max(place, 0)),
    ].where((key) => key != current && _waiting.contains(key)).firstOrNull;
    final item = next == null ? null : _items[next];
    final entry = item == null ? null : entries.entryOf(item);
    if (entry == null || !entry.hasAskPerson()) return;
    final path = entry.askPerson.reviewPath;
    // Another computer's files aren't kept on this device.
    final away = backend.workspace.agent(item!.agentId)?.computerId ?? '';
    if (path.isNotEmpty && away.isEmpty) await fetchAhead(backend, path);
  }

  /// What waits changed, or a card came in: new ones join the order, ones
  /// gone end, the card showing stays put.
  void _sync() {
    if (_disposed) return;
    final workspace = backend.workspace.workspace;
    final now = needsYouItems(workspace);
    final keys = {for (final item in now) item.key};
    for (final item in now) {
      if (_items.containsKey(item.key)) {
        _items[item.key] = item;
        continue;
      }
      _items[item.key] = item;
      entries.hold(item);
      _place(item.key, needsYouRank(workspace, item));
    }
    _initial ??= {...keys};
    if (!_settled) _sort(workspace);

    // Gone from what waits: answered (here or elsewhere), or taken back.
    for (final key in _waiting.difference(keys)) {
      final item = _items[key]!;
      // A step answered with more to do, held for Undo (from here, or by
      // its card's look while the hold is listed): not finished for the
      // person, so nothing ends and the stage waits for the next step.
      // Can't do this from here isn't one: it waits for its agent.
      if (!_couldnt.containsKey(key) &&
          (_stepping.contains(key) ||
              (_stepsLeft(key) > 1 &&
                  workspace.heldAnswers.any(
                    (held) => heldAnswers(held, item),
                  )))) {
        _stepping.add(key);
        continue;
      }
      final acted = _acted[key];
      // Held by its Claktory for Undo, its card still reads as waiting:
      // worded as the answer sent says. An answer held for this device
      // was made here, from the stage or from its conversation's card.
      final held = heldAnswerTo(backend, item);
      final here =
          held != null ||
          (acted != null &&
              _now().difference(acted) < const Duration(minutes: 2));
      final ended = focusEnded(
        held == null
            ? entries.entryOf(item)
            : heldCopy(entries.entryOf(item), held.request),
        here: here,
        who: focusWho(workspace, item),
        alert: item.isAlert,
        saidNo: _saidNo.remove(key),
        resolved: _resolvedHere.remove(key),
      );
      final pressed = _replies.remove(key);
      final replied =
          here && (pressed ?? focusRepliedTo(entries.entryOf(item)));
      _outcomes[key] = FocusOutcome(
        FocusOutcomeState.ended,
        // The card held may still read as it was before the reply.
        replied && !item.isAlert ? _couldnt.remove(key) ?? 'Replied' : ended,
        here: here,
        replied: replied,
      );
      if (here) {
        _answered++;
        _showReceipt(key);
        if (_stillOpen(entries.entryOf(item))) _staleEnded.add(key);
      }
      // A card with something to show once answered (a pipe invite's
      // code) stays until the person moves on, and so does one replied
      // to, for its agent's answer.
      // A run from here is held before its Execute goes, so it stays even
      // when the card's answer saying so hasn't reached the dock yet.
      final keep =
          (answer.value?.keep ?? false) ||
          CommandRunsShown.of(backend).shows(key);
      if (key == _current && here && !keep && !replied) {
        final errand = entries.entryOf(item)?.askPerson.handoff.errandId ?? '';
        _moveOn(key, keys);
        if (errand.isNotEmpty) _handoff = (errand: errand, at: _now());
      }
    }
    // Its card come back as answered: how it ended, in its own words now,
    // in place of what the card read before the answer.
    for (final key in [..._staleEnded]) {
      final item = _items[key];
      final outcome = _outcomes[key];
      final entry = item == null ? null : entries.entryOf(item);
      if (item == null || outcome == null || keys.contains(key)) {
        _staleEnded.remove(key);
        continue;
      }
      if (_stillOpen(entry)) continue;
      _staleEnded.remove(key);
      if (outcome.replied) continue;
      final words = focusEnded(
        entry,
        here: true,
        who: focusWho(workspace, item),
        alert: item.isAlert,
      );
      if (words == outcome.words) continue;
      _outcomes[key] = FocusOutcome(FocusOutcomeState.ended, words, here: true);
      if (_receiptKey == key && _receipt != null) _showReceipt(key);
    }
    // Held for its agent's answer, and closed since without one to come
    // (resolved by its agent as the talk settled it, or its card, fetched
    // again, says it wasn't a reply after all): on to the next.
    final held = _current;
    if (held != null && !keys.contains(held)) {
      final outcome = _outcomes[held];
      final entry = entries.entryOf(_items[held]!);
      if (outcome != null &&
          outcome.replied &&
          entry != null &&
          entry.hasAskPerson() &&
          _closed(entry.askPerson) &&
          !focusRepliedTo(entry)) {
        _outcomes[held] = FocusOutcome(
          FocusOutcomeState.ended,
          focusEnded(
            entry,
            here: true,
            who: focusWho(workspace, _items[held]!),
          ),
          here: true,
        );
        _moveOn(held, keys);
      }
    }
    // Waiting again, its agent's answer on it: back from Replied, it
    // rises to the top of its kind as one that came in, marked until it's
    // opened; the one showing stays put.
    for (final key in keys.difference(_waiting)) {
      // Waiting again (its step rewritten by its agent, say): what a Can't
      // do this from here said of it is over.
      _couldnt.remove(key);
      // At its next step: no longer on its way.
      if (_stepping.remove(key) &&
          _outcomes[key]?.state == FocusOutcomeState.sending) {
        _outcomes.remove(key);
      }
      if (_replied.contains(key) || (_outcomes[key]?.replied ?? false)) {
        _newAnswer.add(key);
      }
      if (_outcomes.containsKey(key) &&
          _outcomes[key]!.state == FocusOutcomeState.ended) {
        _outcomes.remove(key);
        _acted.remove(key);
      }
      if (_replied.contains(key) && key != _current) {
        _answeredBack.add(key);
        if (_settled && _order.remove(key)) {
          _place(key, needsYouRank(workspace, _items[key]!));
        }
      }
    }
    _replied = {for (final item in replied) item.key};
    _waiting = keys;
    _backAfterUndo();
    _heldChanged();
    // A card dropped from the order once it's no longer anything's (its
    // agent deleted): nothing to show of it.
    _order.removeWhere((key) {
      // A Replied row showing stays while it's looked at, even once its
      // agent's run ends without an answer.
      final gone =
          !keys.contains(key) &&
          !_outcomes.containsKey(key) &&
          !_stepping.contains(key) &&
          !(key == _current && key == _lookedAt);
      if (gone) {
        _items.remove(key);
        entries.release(key);
      }
      return gone;
    });

    // The errand just answered hands the person its next step (another
    // code): that, in place of the card moved on to.
    if (_handoff case final handoff?) {
      if (_now().difference(handoff.at) > focusHandoffFollows) {
        _handoff = null;
      } else if (waiting
              .where(
                (item) =>
                    item.key != _current &&
                    entries.entryOf(item)?.askPerson.handoff.errandId ==
                        handoff.errand,
              )
              .firstOrNull
          case final next?) {
        _handoff = null;
        _setCurrent(next.key);
      }
    }

    // Nothing showing yet, or nothing left before: the first that waits.
    // The order still settling as the cards come in: the first of what
    // waited when it began, never one that came in since.
    if (_current == null || !_items.containsKey(_current)) {
      _setCurrent(waiting.firstOrNull?.key);
    } else if (!_settled &&
        !_pinned &&
        !_stageHeld &&
        _waiting.contains(_current) &&
        !_readable(_items[_current]!)) {
      final first = waiting
          .where((item) => _initial!.contains(item.key))
          .firstOrNull;
      if (first != null) _setCurrent(first.key);
    }

    // A card asked for (a notification tapped): there once it's come.
    final asked = backend.needsYouCard.value;
    if (asked != null && _items.containsKey(asked)) {
      // Shown, without settling the order: the person hasn't moved, and
      // the rest still sorts as their times come in.
      _pinned = true;
      _setCurrent(asked);
      backend.needsYouCard.value = null;
    }

    // The card showing changed by its agent: it takes no yes or no for a
    // moment (§8).
    final current = _current;
    if (current != null) {
      final shape = _shape(current);
      final before = _shapes[current];
      // A card only now fetched ('' before) didn't change.
      if (before != null &&
          before.isNotEmpty &&
          before != shape &&
          _waiting.contains(current)) {
        _guard();
      }
      _shapes[current] = shape;
    }
    notifyListeners();
  }

  /// The current card's yes and no take nothing for [focusChangeGuard].
  void _guard() {
    _changedAt = _now();
    _guardTimer?.cancel();
    _guardTimer = Timer(focusChangeGuard, () {
      _guardTimer = null;
      if (!_disposed) notifyListeners();
    });
  }

  /// The file [key] asks to have reviewed shows other words on the stage
  /// than a moment ago: its yes and no wait, as for a card changed (§8).
  void reviewFileChanged(String key) {
    if (_disposed || key != _current || !_waiting.contains(key)) return;
    _guard();
    notifyListeners();
  }

  /// [key] off the stage: the Replied row looked at leaves the order
  /// again, unless it waits again or was answered here meanwhile.
  void _forget(String key) {
    if (key != _lookedAt) return;
    _lookedAt = null;
    if (_waiting.contains(key) || _outcomes.containsKey(key)) return;
    if (_order.remove(key)) {
      _items.remove(key);
      entries.release(key);
    }
  }

  /// Whether [item] on the stage may be being read: its card has come,
  /// and the sitting's first moment ([focusSettleFor]) is past. Until
  /// then the stage shows the first of the order as it settles.
  bool _readable(NeedsYouItem item) =>
      _now().difference(_startedAt) >= focusSettleFor &&
      (!item.isEntry || entries.entryOf(item) != null);

  /// On from [key] to the next of [keys] waiting, after its place.
  void _moveOn(String key, Set<String> keys) {
    _waiting = keys;
    _stageHeld = true;
    final place = _order.indexOf(key);
    final after = [
      for (final next in _order.skip(place + 1))
        if (keys.contains(next)) next,
      for (final next in _order.take(place))
        if (keys.contains(next)) next,
    ];
    _setCurrent(after.firstOrNull);
  }

  /// A new item's place: at the top of its kind ([needsYouRank]), as the
  /// newest; the rest hold still for the sitting.
  void _place(String key, int rank) {
    final workspace = backend.workspace.workspace;
    var at = 0;
    while (at < _order.length &&
        needsYouRank(workspace, _items[_order[at]]!) < rank) {
      at++;
    }
    _order.insert(at, key);
  }

  /// What stops agents first, then the newest; those without a time
  /// yet after the rest, by their key, never first.
  void _sort(Workspace workspace) {
    final ranks = {
      for (final key in _order) key: needsYouRank(workspace, _items[key]!),
    };
    _order.sort((a, b) {
      final ra = ranks[a]!, rb = ranks[b]!;
      if (ra != rb) return ra.compareTo(rb);
      final ta = focusTimeOf(entries, _items[a]!, workspace);
      final tb = focusTimeOf(entries, _items[b]!, workspace);
      if ((ta == 0) != (tb == 0)) return ta == 0 ? 1 : -1;
      if (ta != tb) return tb.compareTo(ta);
      return a.compareTo(b);
    });
  }

  /// How the card at [key] reads, to tell when its agent changed it.
  String _shape(String key) {
    final item = _items[key];
    if (item == null) return '';
    final entry = entries.entryOf(item);
    if (entry == null) return '';
    if (entry.hasAskPerson()) {
      final ask = entry.askPerson;
      return '${ask.revision}/${ask.thread.length}/${ask.steps.length}/'
          '${ask.state.value}';
    }
    if (entry.hasProposal()) return '${entry.proposal.revision}';
    return '';
  }

  void _showReceipt(String key) {
    _receiptKey = key;
    final item = _items[key];
    final words = _outcomes[key]?.words ?? '';
    final who = item == null ? '' : focusWho(backend.workspace.workspace, item);
    _receipt = who.isEmpty ? words : '$words · $who';
    // Held: it stays, with Undo, until the answer goes.
    final held = item == null ? null : heldAnswerTo(backend, item);
    final left = held?.deliverAt.difference(DateTime.now());
    _receiptHeld = left != null && left > Duration.zero ? held : null;
    _receiptTimer?.cancel();
    _receiptTimer = Timer(_receiptHeld == null ? focusReceiptFor : left!, () {
      if (_disposed) return;
      _receipt = null;
      _receiptHeld = null;
      notifyListeners();
    });
  }

  @override
  void dispose() {
    _disposed = true;
    HardwareKeyboard.instance.removeHandler(_keyEvent);
    _lifecycle.dispose();
    backend.needsYouCard.removeListener(_sync);
    PageRequestWatch.of(backend).removeListener(notifyListeners);
    _pressAgainTimer?.cancel();
    answer.dispose();
    findWords.dispose();
    findFocus.dispose();
    _guardTimer?.cancel();
    _arriveTimer?.cancel();
    _receiptTimer?.cancel();
    backend.workspace.removeListener(_sync);
    entries.removeListener(_sync);
    backend.heldHere.removeListener(_heldChanged);
    backend.answering.removeListener(notifyListeners);
    for (final key in _order) {
      // The sitting over: a run shown in it leaves Needs you, as Done would.
      CommandRunsShown.of(backend).done(key);
      entries.release(key);
    }
    super.dispose();
  }
}

/// [entry] closed as a reply rather than an answer: words said in place
/// of its yes and no. One still waiting (read before the reply came in)
/// isn't.
bool focusRepliedTo(Entry? entry) {
  if (entry == null) return false;
  if (entry.hasAskPerson()) {
    final ask = entry.askPerson;
    // A step it couldn't do waits for its agent, as a reply does.
    final stopped = ask.steps.any(
      (step) => step.state == AskStepState.ASK_STEP_STATE_CANT,
    );
    return _closed(ask) && (ask.replied || stopped) && !ask.resolved;
  }
  if (entry.hasProposal()) return entry.proposal.replied;
  if (entry.hasSecretRequest()) return entry.secretRequest.replied;
  if (entry.hasConnectProposal()) return entry.connectProposal.replied;
  if (entry.hasSecretApproval()) return entry.secretApproval.replied;
  if (entry.hasAppGrant()) return entry.appGrant.replied;
  if (entry.hasAppAccess()) return entry.appAccess.replied;
  if (entry.hasComputerRequest()) return entry.computerRequest.replied;
  if (entry.hasOrgCreateRequest()) return entry.orgCreateRequest.replied;
  if (entry.hasUpdateRequest()) return entry.updateRequest.replied;
  if (entry.hasProviderRequest()) return entry.providerRequest.replied;
  return false;
}

bool _closed(AskPerson ask) =>
    ask.state == AskPersonState.ASK_PERSON_STATE_ANSWERED ||
    ask.state == AskPersonState.ASK_PERSON_STATE_DISMISSED;

/// A file opened over focus mode's stage ([openOverStage]).
@immutable
class OverStage {
  const OverStage(this.path, {this.agentId, this.review});

  final String path;

  /// Whose file it is; null for the agent of the request on the stage.
  final String? agentId;

  /// The request it's under review for: its comments go with that
  /// request's answer, which shows under it.
  final ({String agentId, int seq})? review;
}

/// Who asks: the agent's name ("June"), the chat's, the pipe's, or what a
/// system item is about.
String focusWho(Workspace workspace, NeedsYouItem item) {
  for (final agent in workspace.agents) {
    if (agent.id == item.agentId) return agent.name;
  }
  for (final chat in workspace.chats) {
    if (chat.id == item.chatId) return chat.title;
  }
  for (final pipe in workspace.pipes) {
    if (pipe.id == item.pipeId) return pipe.name;
  }
  return '';
}

/// How a card that stopped waiting ended, in its card's own words (§4.1):
/// "Approved", "Dismissed", "Paid", "Gave Hetzner", "Withdrawn by June",
/// "Answered on another device"; [here] when it was this device's answer,
/// [who] whose card it was. [saidNo]: its no went from here, while the
/// card held may still read as it was before the answer.
/// [entry] as it reads once [request], held for Undo, has gone: its
/// question answered, dismissed or answered with a choice (a command's
/// not run yet), a proposal approved or dismissed, a secret's request
/// dismissed or its need approved, a secret's use allowed or not. As it
/// is for any other answer.
Entry? heldCopy(Entry? entry, ClientMessage request) {
  if (entry == null) return null;
  if (entry.hasAskPerson() && request.hasAnswerAsk()) {
    final answer = request.answerAsk;
    if (answer.reply || answer.resolve || answer.hasStep()) return entry;
    return entry.deepCopy()
      ..askPerson.state = answer.dismiss
          ? AskPersonState.ASK_PERSON_STATE_DISMISSED
          : AskPersonState.ASK_PERSON_STATE_ANSWERED
      ..askPerson.choice = answer.choice
      ..askPerson.answer = answer.text;
  }
  if (entry.hasProposal() && request.hasDecideProposal()) {
    final decision = request.decideProposal;
    if (decision.reply) return entry;
    return entry.deepCopy()
      ..proposal.state = decision.approve
          ? ProposalState.PROPOSAL_STATE_APPROVED
          : ProposalState.PROPOSAL_STATE_DISMISSED;
  }
  if (entry.hasSecretRequest() && request.hasDecideSecretRequest()) {
    final decision = request.decideSecretRequest;
    if (decision.reply || decision.askWhatFailed) return entry;
    if (decision.approveOnly) {
      return entry.deepCopy()
        ..secretRequest.state =
            SecretRequestState.SECRET_REQUEST_STATE_APPROVED;
    }
    if (!decision.approve) {
      return entry.deepCopy()
        ..secretRequest.state =
            SecretRequestState.SECRET_REQUEST_STATE_DISMISSED;
    }
    return entry;
  }
  if (entry.hasSecretApproval() && request.hasDecideSecretApproval()) {
    final decision = request.decideSecretApproval;
    if (decision.reply) return entry;
    return entry.deepCopy()
      ..secretApproval.state = decision.allow
          ? SecretApprovalState.SECRET_APPROVAL_STATE_ALLOWED
          : SecretApprovalState.SECRET_APPROVAL_STATE_DENIED;
  }
  return entry;
}

String focusEnded(
  Entry? entry, {
  required bool here,
  String who = '',
  String device = '',
  bool alert = false,
  bool saidNo = false,
  bool resolved = false,
}) {
  // An alert is read, as History says, not answered.
  if (alert) return here ? 'Read' : 'Read on another device';
  if (here && saidNo && entry != null) entry = _declined(entry);
  if (here && resolved && entry != null) entry = _resolvedCopy(entry);
  final ask = entry?.hasAskPerson() == true ? entry!.askPerson : null;
  final proposal = entry?.hasProposal() == true ? entry!.proposal : null;
  if (ask?.withdrawn == true || proposal?.withdrawn == true) {
    return who.isEmpty ? 'Withdrawn' : 'Withdrawn by $who';
  }
  if (!here) {
    return device.isEmpty
        ? 'Answered on another device'
        : 'Answered on $device';
  }
  final agent = who.isEmpty ? 'the agent' : who;
  // In the card's own words: "Paid", "Couldn't pay", "Replied"…
  if (ask != null) return askOutcome(ask, agent: agent, short: true);
  if (focusRepliedTo(entry)) return 'Replied';
  if (entry?.hasSecretRequest() == true) {
    // Its need approved, the admin agent to find or collect it.
    if (entry!.secretRequest.state ==
        SecretRequestState.SECRET_REQUEST_STATE_APPROVED) {
      return 'Approved';
    }
    return secretOutcome(entry.secretRequest, agent: agent);
  }
  if (entry?.hasSecretApproval() == true) {
    return switch (entry!.secretApproval.state) {
      SecretApprovalState.SECRET_APPROVAL_STATE_ALLOWED => 'Allowed once',
      SecretApprovalState.SECRET_APPROVAL_STATE_DENIED => 'Not allowed',
      SecretApprovalState.SECRET_APPROVAL_STATE_EXPIRED => 'Expired',
      _ => 'Answered',
    };
  }
  if (proposal != null) {
    return proposal.state == ProposalState.PROPOSAL_STATE_DISMISSED
        ? 'Dismissed'
        : 'Approved';
  }
  return saidNo && here ? 'Dismissed' : 'Answered';
}

/// [entry] as its card reads once resolved here, unless its agent took it
/// back first.
Entry _resolvedCopy(Entry entry) {
  final resolved = entry.deepCopy();
  if (resolved.hasAskPerson() && !resolved.askPerson.withdrawn) {
    resolved.askPerson
      ..resolved = true
      ..state = AskPersonState.ASK_PERSON_STATE_ANSWERED;
  }
  return resolved;
}

/// Whether [entry], a request, still reads as waiting: held from before
/// its answer came back.
bool _stillOpen(Entry? entry) {
  if (entry == null || !entry.hasAskPerson()) return false;
  final ask = entry.askPerson;
  return !ask.withdrawn &&
      (ask.state == AskPersonState.ASK_PERSON_STATE_PENDING ||
          ask.state == AskPersonState.ASK_PERSON_STATE_UNSPECIFIED ||
          // Its command not started yet: "Will run" until it has.
          ask.state == AskPersonState.ASK_PERSON_STATE_ANSWERED &&
              ask.hasCommand() &&
              !ask.command.hasRun());
}

/// [entry] as its card reads once declined, unless its agent took it back
/// first.
Entry _declined(Entry entry) {
  final declined = entry.deepCopy();
  if (declined.hasAskPerson() && !declined.askPerson.withdrawn) {
    declined.askPerson.state = AskPersonState.ASK_PERSON_STATE_DISMISSED;
  } else if (declined.hasSecretRequest() &&
      declined.secretRequest.state !=
          SecretRequestState.SECRET_REQUEST_STATE_WITHDRAWN) {
    declined.secretRequest.state =
        SecretRequestState.SECRET_REQUEST_STATE_DISMISSED;
  } else if (declined.hasSecretApproval()) {
    declined.secretApproval.state =
        SecretApprovalState.SECRET_APPROVAL_STATE_DENIED;
  } else if (declined.hasProposal() && !declined.proposal.withdrawn) {
    declined.proposal.state = ProposalState.PROPOSAL_STATE_DISMISSED;
  }
  return declined;
}

/// Keys the shell binds for focus mode, the app over: ⌘⇧N turns it on or
/// off.
const focusModeKey = SingleActivator(
  LogicalKeyboardKey.keyN,
  meta: true,
  shift: true,
);

/// Below this width Context folds away, and opens over the stage (§4.3).
const focusContextFoldsBelow = 1180.0;

/// The stage's column, at most this wide (§4.2).
const focusStageMaxWidth = 720.0;

/// Context, at least this wide (§4.3).
const focusContextMinWidth = 360.0;

/// The rows of the queue (§4.1).
const focusRowHeight = 52.0;

/// Focus mode on a Mac (§4): the queue at the left, the card on the stage,
/// its conversation in Context at the right. The rail and the sidebar are
/// gone; the window keeps its size.
class NeedsYouFocus extends StatefulWidget {
  const NeedsYouFocus({super.key, required this.session, required this.leave});

  final FocusSession session;

  /// Leaves focus mode, back to exactly where the person was.
  final VoidCallback leave;

  @override
  State<NeedsYouFocus> createState() => _NeedsYouFocusState();
}

class _NeedsYouFocusState extends State<NeedsYouFocus> {
  /// Whether Context had room beside the stage at the last layout.
  bool? _wide;

  /// Its room just changed: Context waits for [_fits] to open or close it,
  /// so it never shows for a frame where it no longer belongs.
  var _pending = false;

  /// Folded, Context starts closed, its button opening it over the stage
  /// (the stage's answers stay in reach: Abbacchio's row 1608); with room
  /// again, it's back beside the stage. As the iPad's does.
  void _fits(bool wide) {
    if (wide == _wide) return;
    _wide = wide;
    _pending = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      setState(() => _pending = false);
      widget.session
        ..conversationBeside = wide
        ..contextOpen = false;
    });
  }

  @override
  Widget build(BuildContext context) {
    final session = widget.session;
    final leave = widget.leave;
    final palette = Palette.of(context);
    return ColoredBox(
      color: palette.canvas,
      child: FocusKeys(
        session: session,
        leave: leave,
        child: LayoutBuilder(
          builder: (context, constraints) {
            final wide = constraints.maxWidth >= focusContextFoldsBelow;
            _fits(wide);
            final contextWidth = math.max(
              focusContextMinWidth,
              constraints.maxWidth -
                  sidebarWidth -
                  focusStageMaxWidth -
                  2 * Space.xxl,
            );
            return ListenableBuilder(
              listenable: session,
              builder: (context, _) => Row(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  if (session.listShown)
                    FocusQueue(session: session, leave: leave),
                  Expanded(
                    child: Stack(
                      children: [
                        Positioned.fill(
                          child: FocusStage(
                            session: session,
                            leave: leave,
                            showContextButton: true,
                            listToggle: true,
                            // The queue's Done goes with it.
                            done: !session.listShown,
                            steps: true,
                          ),
                        ),
                        // Folded: over the stage's right side, as the
                        // chip's panel floats.
                        if (!wide &&
                            session.contextOpen &&
                            session.hasConversation &&
                            !_pending)
                          Positioned(
                            top: titleBarHeight + Space.s,
                            right: Space.s,
                            bottom: Space.s,
                            width: math.min(
                              focusContextMinWidth + 40,
                              constraints.maxWidth - sidebarWidth - Space.xl,
                            ),
                            child: Container(
                              clipBehavior: Clip.antiAlias,
                              decoration: BoxDecoration(
                                color: palette.canvas,
                                borderRadius: BorderRadius.circular(
                                  Radii.floating,
                                ),
                                border: Border.all(color: palette.hairline),
                                boxShadow: floatingShadow,
                              ),
                              child: FocusContext(session: session),
                            ),
                          ),
                      ],
                    ),
                  ),
                  if (wide &&
                      session.conversationShown &&
                      session.hasConversation &&
                      !_pending)
                    Container(
                      width: contextWidth,
                      decoration: BoxDecoration(
                        border: Border(
                          left: BorderSide(color: palette.hairline),
                        ),
                      ),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          FocusContextHeader(session: session),
                          Expanded(child: FocusContext(session: session)),
                        ],
                      ),
                    ),
                ],
              ),
            );
          },
        ),
      ),
    );
  }
}

/// The queue: what waits, what stops agents first, then the newest, and
/// what was answered this sitting dimmed where it was. The sidebar's width, colour and hairline, under the
/// window's traffic lights.
class FocusQueue extends StatelessWidget {
  const FocusQueue({
    super.key,
    required this.session,
    this.width = sidebarWidth,
    this.onPicked,
    this.leave,
  });

  final FocusSession session;
  final double width;

  /// After a row's tap selects its card (the iPad's popover closes).
  final VoidCallback? onPicked;

  /// Leaves focus mode: Done at the queue's top right, the one way out.
  /// Null where the queue is a popover and the stage's header has Done
  /// instead.
  final VoidCallback? leave;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final backend = session.backend;
    final count = session.waiting.length;
    final leave = this.leave;
    return Container(
      width: width,
      decoration: BoxDecoration(
        color: palette.sidebar,
        border: Border(right: BorderSide(color: palette.hairline)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          // The traffic lights sit over its top row, as over the sidebar.
          const WindowDrag(child: SizedBox(height: titleBarHeight)),
          Padding(
            padding: const EdgeInsets.fromLTRB(Space.l, 0, Space.m, Space.s),
            child: Row(
              children: [
                // The title takes the room Done leaves it; Reconnecting…
                // goes under it rather than squeezing it.
                Expanded(
                  child: ListenableBuilder(
                    listenable: backend.connected,
                    builder: (context, _) => Wrap(
                      spacing: Space.s,
                      crossAxisAlignment: WrapCrossAlignment.center,
                      children: [
                        Row(
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            Flexible(
                              child: Text(
                                'Needs you',
                                // Whole at large text sizes, on two lines if
                                // need be.
                                maxLines: 2,
                                style: type.label.copyWith(
                                  color: palette.text,
                                  fontWeight: FontWeight.w600,
                                ),
                              ),
                            ),
                            if (count > 0) ...[
                              const SizedBox(width: Space.s),
                              NeedsYouMark(
                                count: count,
                                label: needsYouLabel(count),
                              ),
                            ],
                          ],
                        ),
                        if (!backend.connected.value)
                          Text(
                            restartingForUpdate(backend) ?? 'Reconnecting…',
                            style: type.caption.copyWith(
                              color: palette.textFaint,
                            ),
                          ),
                      ],
                    ),
                  ),
                ),
                if (leave != null) ...[
                  const SizedBox(width: Space.s),
                  // Where the sidebar's Needs you row was that came in.
                  HoverCard(
                    end: true,
                    card: (context) => const Text(focusLeaveHint),
                    child: Button(
                      key: const ValueKey('focus-done'),
                      label: 'Done',
                      semanticLabel: 'Leave focus mode',
                      filled: true,
                      onPressed: leave,
                    ),
                  ),
                ],
              ],
            ),
          ),
          Padding(
            padding: const EdgeInsets.fromLTRB(Space.l, 0, Space.l, Space.s),
            child: Align(
              alignment: AlignmentDirectional.centerStart,
              child: NeedsYouTabs(
                history: session.history,
                choose: (history) => session.history = history,
              ),
            ),
          ),
          if (session.finding)
            Padding(
              padding: const EdgeInsets.fromLTRB(Space.m, 0, Space.m, Space.s),
              child: TextField(
                key: const ValueKey('focus-find'),
                controller: session.findWords,
                focusNode: session.findFocus,
                autofocus: true,
                placeholder: session.history
                    ? 'Search by agent or words'
                    : 'Search Needs you',
                semanticsLabel: session.history
                    ? 'Search history'
                    : 'Search Needs you',
              ),
            ),
          if (!session.history) const _OtherClaktories(),
          Expanded(
            child: session.history
                ? _QueueHistory(session: session, onPicked: onPicked)
                : _QueueWaiting(session: session, onPicked: onPicked),
          ),
          // Under the queue, folded: items that wait on the person with no
          // request, which focus mode has no card for.
          if (!session.history)
            Padding(
              padding: const EdgeInsets.fromLTRB(Space.s, 0, Space.s, Space.s),
              child: UnaskedFold(compact: true, open: session.items.isEmpty),
            ),
        ],
      ),
    );
  }
}

/// Done's hint (Trish's words): what it does, and its key.
const focusLeaveHint = 'Leave focus mode · Esc';

/// Whether [words] (the queue's find) are in [text]: each word, in any
/// case, anywhere.
bool _found(String words, String text) {
  final wanted = words.trim().toLowerCase();
  if (wanted.isEmpty) return true;
  final haystack = text.toLowerCase();
  return wanted.split(RegExp(r'\s+')).every((word) => haystack.contains(word));
}

/// The queue's waiting rows, in the sitting's order, those found by its
/// find only. They hold still as one comes in above them (HeldBox, as
/// Needs you's list), and the pill at the top says what came in above and
/// isn't seen yet.
class _QueueWaiting extends StatefulWidget {
  const _QueueWaiting({required this.session, this.onPicked});

  final FocusSession session;
  final VoidCallback? onPicked;

  @override
  State<_QueueWaiting> createState() => _QueueWaitingState();
}

class _QueueWaitingState extends State<_QueueWaiting> {
  final _scroll = ScrollController();
  final _content = GlobalKey();
  final _places = <String, GlobalKey>{};

  /// Every row shown, and those that came in since and haven't been in
  /// view yet: what the pill counts.
  Set<String>? _known;
  final _fresh = <String>{};
  var _kinds = const <String, ({bool alert, bool urgent})>{};
  var _above = (requests: 0, alerts: 0, urgent: 0);

  FocusSession get _session => widget.session;

  @override
  void initState() {
    super.initState();
    _scroll.addListener(_seeAbove);
    _session.findWords.addListener(_findChanged);
    _session.entries.addListener(_rebuild);
  }

  @override
  void dispose() {
    _session.findWords.removeListener(_findChanged);
    _session.entries.removeListener(_rebuild);
    _scroll.dispose();
    super.dispose();
  }

  void _rebuild() {
    if (mounted) setState(() {});
  }

  /// Where the queue was scrolled when a find began: it's back there once
  /// the find is cleared, rather than held at the row found.
  double? _beforeFind;

  void _findChanged() {
    final finding = _session.findWords.text.trim().isNotEmpty;
    if (finding) {
      if (_scroll.hasClients) _beforeFind ??= _scroll.offset;
    } else if (_beforeFind case final offset?) {
      _beforeFind = null;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted || !_scroll.hasClients) return;
        final position = _scroll.position;
        _scroll.jumpTo(
          offset.clamp(position.minScrollExtent, position.maxScrollExtent),
        );
      });
    }
    _rebuild();
  }

  Map<String, RenderBox> _rowBoxes() => {
    for (final MapEntry(:key, :value) in _places.entries)
      if (value.currentContext?.findRenderObject() case final RenderBox box)
        key: box,
  };

  /// What came in above the rows in view and isn't seen yet.
  void _seeAbove() {
    if (!mounted) return;
    var requests = 0, alerts = 0, urgent = 0;
    final content = _content.currentContext?.findRenderObject();
    if (_fresh.isNotEmpty && content is RenderBox && _scroll.hasClients) {
      final top = _scroll.offset;
      for (final key in [..._fresh]) {
        final box = _places[key]?.currentContext?.findRenderObject();
        if (box is! RenderBox || !box.attached || !box.hasSize) {
          _fresh.remove(key);
          continue;
        }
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

  void _pushedAbove(List<String> keys) {
    if (!mounted) return;
    _fresh.addAll(keys);
    _seeAbove();
  }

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

  @override
  Widget build(BuildContext context) {
    final session = _session;
    final backend = session.backend;
    final workspace = backend.workspace.workspace;
    final words = session.findWords.text;
    bool shown(NeedsYouItem item) =>
        words.trim().isEmpty ||
        _found(words, () {
          final said = needsYouWords(
            backend,
            workspace,
            item,
            entry: item.isEntry ? session.entries.entryOf(item) : null,
            message: session.entries.messageOf(item),
          );
          return '${said.who}\n${said.what}';
        }());
    // Replied on and not waiting again: under Replied, not among these.
    final replied = [
      for (final item in session.replied)
        if (!session.isWaiting(item.key) && shown(item)) item,
    ];
    final repliedKeys = {for (final item in session.replied) item.key};
    final items = [
      for (final item in session.items)
        if ((session.isWaiting(item.key) || !repliedKeys.contains(item.key)) &&
            shown(item))
          item,
    ];
    final keys = {for (final item in items) item.key};
    final known = _known;
    if (known == null) {
      _known = {...keys};
    } else {
      for (final key in keys) {
        if (known.add(key)) _fresh.add(key);
      }
    }
    _kinds = {
      for (final item in items)
        item.key: (
          alert: item.isAlert,
          urgent: needsYouRank(workspace, item) == 0,
        ),
    };
    _places.removeWhere((key, _) => !keys.contains(key));
    if (_fresh.isNotEmpty || _above.requests + _above.alerts > 0) {
      WidgetsBinding.instance.addPostFrameCallback((_) => _seeAbove());
    }
    return Stack(
      children: [
        CustomScrollView(
          controller: _scroll,
          slivers: [
            SliverPadding(
              padding: const EdgeInsets.only(bottom: Space.l),
              sliver: HeldBox(
                rows: _rowBoxes,
                onPushedAbove: _pushedAbove,
                holdsAtTop: false,
                child: Column(
                  key: _content,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    for (final item in items)
                      KeyedSubtree(
                        key: _places[item.key] ??= GlobalKey(),
                        child: _QueueRow(
                          key: ValueKey(item.key),
                          session: session,
                          item: item,
                          onPicked: widget.onPicked,
                        ),
                      ),
                    if (replied.isNotEmpty) ...[
                      Container(
                        key: const ValueKey('focus-replied'),
                        margin: EdgeInsets.only(
                          top: items.isEmpty ? 0 : Space.m,
                        ),
                        padding: const EdgeInsets.fromLTRB(
                          Space.m,
                          Space.m,
                          Space.m,
                          Space.xs,
                        ),
                        decoration: items.isEmpty
                            ? null
                            : BoxDecoration(
                                border: Border(
                                  top: BorderSide(
                                    color: Palette.of(context).hairline,
                                  ),
                                ),
                              ),
                        child: Semantics(
                          header: true,
                          child: Text(
                            repliedHeading,
                            style: TypeScale.of(context).caption.copyWith(
                              color: Palette.of(context).textFaint,
                              fontWeight: FontWeight.w500,
                            ),
                          ),
                        ),
                      ),
                      for (final item in replied)
                        _RepliedQueueRow(
                          key: ValueKey('replied/${item.key}'),
                          session: session,
                          item: item,
                          onPicked: widget.onPicked,
                        ),
                    ],
                    if (items.isEmpty &&
                        replied.isEmpty &&
                        words.trim().isNotEmpty)
                      Padding(
                        padding: const EdgeInsets.all(Space.l),
                        child: Text(
                          'Nothing matches “${words.trim()}”.',
                          style: TypeScale.of(context).body
                              .copyWith(color: Palette.of(context).textFaint),
                        ),
                      ),
                  ],
                ),
              ),
            ),
          ],
        ),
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
    );
  }
}

/// History in the queue: what the person
/// already decided, newest first, found by the queue's find; a row shows
/// its card on the stage, read only, as it ended. Asked for each time it
/// shows and as the find changes, as Needs you's History is.
class _QueueHistory extends StatefulWidget {
  const _QueueHistory({required this.session, this.onPicked});

  final FocusSession session;
  final VoidCallback? onPicked;

  @override
  State<_QueueHistory> createState() => _QueueHistoryState();
}

class _QueueHistoryState extends State<_QueueHistory> {
  var _records = <NeedsYouRecord>[];
  var _more = false;
  var _loading = true;
  String? _failed;
  var _asked = 0;
  var _query = '';
  Timer? _typing;

  /// What waits, as last seen: answered meanwhile, History asks again.
  var _waiting = '';

  FocusSession get _session => widget.session;

  @override
  void initState() {
    super.initState();
    _session.findWords.addListener(_searchChanged);
    _waiting = _waitingNow();
    _session.addListener(_sessionChanged);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _load();
    });
  }

  @override
  void dispose() {
    _typing?.cancel();
    _session.findWords.removeListener(_searchChanged);
    _session.removeListener(_sessionChanged);
    super.dispose();
  }

  String _waitingNow() =>
      [for (final item in _session.waiting) item.key].join(',');

  void _sessionChanged() {
    final waiting = _waitingNow();
    if (waiting == _waiting) return;
    _waiting = waiting;
    if (mounted) _load();
  }

  void _searchChanged() {
    final query = _session.findWords.text.trim();
    if (query == _query) return;
    _typing?.cancel();
    _typing = Timer(const Duration(milliseconds: 300), () {
      if (mounted) _load();
    });
  }

  Future<void> _load({bool earlier = false}) async {
    final query = _session.findWords.text.trim();
    final asked = ++_asked;
    setState(() {
      _loading = true;
      _failed = null;
    });
    try {
      final page = await _session.backend.listNeedsYouHistory(
        ListNeedsYouHistory(
          query: query,
          beforeMs: earlier && _records.isNotEmpty
              ? _records.last.decidedMs
              : Int64.ZERO,
          limit: historyPage,
        ),
      );
      if (!mounted || asked != _asked) return;
      setState(() {
        _query = query;
        _records = earlier ? [..._records, ...page.records] : page.records;
        _more = page.more;
        _loading = false;
      });
    } on RequestFailure catch (error) {
      if (!mounted || asked != _asked) return;
      setState(() {
        _failed = error.message;
        _loading = false;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final query = _session.findWords.text.trim();
    Widget line(String text, {Color? color}) => Padding(
      padding: const EdgeInsets.all(Space.l),
      child: Text(
        text,
        style: type.body.copyWith(color: color ?? palette.textFaint),
      ),
    );
    return ListView(
      padding: const EdgeInsets.only(bottom: Space.l),
      children: [
        if (_records.isEmpty)
          if (_failed case final why?)
            Padding(
              padding: const EdgeInsets.all(Space.l),
              child: Wrap(
                spacing: Space.s,
                runSpacing: Space.s,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  Text(
                    why,
                    style: type.caption.copyWith(color: palette.danger),
                  ),
                  Button(label: 'Try again', onPressed: _load),
                ],
              ),
            )
          else
            line(
              _loading
                  ? 'Loading…'
                  : query.isEmpty
                  ? 'Nothing in the last 30 days.'
                  : 'Nothing matches “$query”.',
            ),
        for (final record in _records)
          _HistoryQueueRow(
            key: ValueKey(
              '${record.kind}/${record.agentId}${record.chatId}'
              '/${record.seq}/${record.decidedMs}',
            ),
            record: record,
            chosen:
                identical(_session.record, record) || _session.record == record,
            onTap: () {
              _session.record = record;
              widget.onPicked?.call();
            },
          ),
        if (_records.isNotEmpty && _more)
          Padding(
            padding: const EdgeInsets.fromLTRB(Space.l, Space.s, Space.l, 0),
            child: Align(
              alignment: AlignmentDirectional.centerStart,
              child: _loading
                  ? Text(
                      'Loading…',
                      style: type.caption.copyWith(color: palette.textFaint),
                    )
                  : Button(
                      label: 'Show earlier',
                      onPressed: () => _load(earlier: true),
                    ),
            ),
          ),
      ],
    );
  }
}

/// One History row in the queue: who, when it was decided, what it asked
/// and how it ended, as a waiting row is laid out.
class _HistoryQueueRow extends StatelessWidget {
  const _HistoryQueueRow({
    super.key,
    required this.record,
    required this.chosen,
    required this.onTap,
  });

  final NeedsYouRecord record;
  final bool chosen;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final workspace = AppScope.of(context).workspace.workspace;
    final agent = workspace.agents
        .where((agent) => agent.id == record.agentId)
        .firstOrNull;
    final who = historyWho(workspace, record);
    final ended = historyEnded(workspace, record);
    final title = historyTitle(workspace, record);
    final decided = record.decidedMs.toInt();
    return Semantics(
      button: true,
      selected: chosen,
      label: [who, title, ended].where((part) => part.isNotEmpty).join(', '),
      excludeSemantics: true,
      onTap: onTap,
      child: Pressable(
        onTap: onTap,
        builder: (context, hovered) => Container(
          constraints: const BoxConstraints(minHeight: focusRowHeight),
          decoration: BoxDecoration(
            color: chosen
                ? palette.selected
                : hovered
                ? palette.hover
                : null,
            border: Border(
              left: BorderSide(
                color: chosen ? palette.signal : const Color(0x00000000),
                width: 2,
              ),
            ),
          ),
          padding: const EdgeInsets.fromLTRB(
            Space.m - 2,
            Space.xs + 2,
            Space.m,
            Space.xs + 2,
          ),
          child: Row(
            children: [
              SizedBox.square(
                dimension: 24,
                child: Center(
                  child: agent != null
                      ? AgentCharacter(agent: agent, size: 24)
                      : ExtensionGlyph(
                          icon: record.chatId.isNotEmpty
                              ? 'message-circle'
                              : 'history',
                          name: '',
                          color: palette.textFaint,
                        ),
                ),
              ),
              const SizedBox(width: Space.s + 2),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Row(
                      children: [
                        Expanded(
                          child: Text(
                            who,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: type.label.copyWith(
                              color: palette.text,
                              fontWeight: FontWeight.w600,
                            ),
                          ),
                        ),
                        if (decided > 0) ...[
                          const SizedBox(width: Space.s),
                          Ticking(
                            active: true,
                            builder: (context, now) => Text(
                              formatAge(decided, now),
                              style: type.caption.copyWith(
                                color: palette.textFaint,
                              ),
                            ),
                          ),
                        ],
                      ],
                    ),
                    if (title.isNotEmpty)
                      Text(
                        // As History's own row reads it.
                        record.proposalId.isNotEmpty
                            ? visibleCodes(title)
                            : record.hasCommand()
                            ? commandSummary(record.command)
                            : title,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: type.body.copyWith(color: palette.textMuted),
                      ),
                    if (ended.isNotEmpty)
                      Text(
                        ended,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: type.caption.copyWith(color: palette.textFaint),
                      ),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// What waits on the person's other Claktories, under the queue's title
/// ("nixos · 3"), since focus mode hides the rail; a tap carries on in
/// focus mode there. Counted as the rail counts them. [centered]:
/// under "Nothing needs you on Studio." on the stage, when only they
/// wait.
class _OtherClaktories extends StatelessWidget {
  const _OtherClaktories({this.centered = false});

  final bool centered;

  @override
  Widget build(BuildContext context) {
    final claktories = ClaktoriesScope.of(context);
    if (claktories == null) return const SizedBox.shrink();
    return ListenableBuilder(
      listenable: Listenable.merge([
        for (final claktory in claktories.all)
          if (claktory != claktories.selected) claktory.backend.workspace,
      ]),
      builder: (context, _) {
        final waiting = otherClaktoriesWaiting(claktories);
        if (waiting.isEmpty) return const SizedBox.shrink();
        final buttons = Wrap(
          spacing: Space.xs,
          runSpacing: Space.xs,
          alignment: centered ? WrapAlignment.center : WrapAlignment.start,
          children: [
            for (final (claktory, count) in waiting)
              Button(
                label: '${claktoryName(claktory.backend)} · $count',
                onPressed: () {
                  setFocusMode(claktory.backend, true);
                  claktories.select(claktory);
                },
              ),
          ],
        );
        if (centered) return buttons;
        return Padding(
          padding: const EdgeInsets.fromLTRB(
            Space.l - Space.m,
            0,
            Space.l,
            Space.s,
          ),
          child: buttons,
        );
      },
    );
  }
}

/// The person's other Claktories with something waiting, and how much.
List<(Claktory, int)> otherClaktoriesWaiting(Claktories claktories) => [
  for (final claktory in claktories.all)
    if (claktory != claktories.selected)
      if (needsYouCount(claktory.backend.workspace.workspace) case final count
          when count > 0)
        (claktory, count),
];

/// When [item] came, as the queue orders and shows it: an alert's (a
/// fold's newest) too, which the page's list doesn't time.
int focusTimeOf(
  NeedsYouEntries entries,
  NeedsYouItem item,
  Workspace workspace,
) => switch (item.kind) {
  NeedsYouKind.alert || NeedsYouKind.alertGroup =>
    alertsOf(workspace.alerts, item).firstOrNull?.sentMs.toInt() ?? 0,
  _ => entries.timeOf(item, workspace),
};

class _QueueRow extends StatelessWidget {
  const _QueueRow({
    super.key,
    required this.session,
    required this.item,
    this.onPicked,
  });

  final FocusSession session;
  final NeedsYouItem item;
  final VoidCallback? onPicked;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final backend = session.backend;
    final workspace = backend.workspace.workspace;
    final entries = session.entries;
    final entry = item.isEntry ? entries.entryOf(item) : null;
    final (:who, :what) = needsYouWords(
      backend,
      workspace,
      item,
      entry: entry,
      message: entries.messageOf(item),
    );
    final current = session.current?.key == item.key;
    final waiting = session.isWaiting(item.key);
    final outcome = session.outcomeOf(item.key);
    final time = focusTimeOf(entries, item, workspace);
    final agent = workspace.agents
        .where((agent) => agent.id == item.agentId)
        .firstOrNull;
    // Back from Replied with its agent's answer: said in its wait's place.
    final back = waiting && session.answeredBack(item.key);
    return Semantics(
      button: true,
      selected: current,
      label: back ? '$who, replied, $what' : '$who, $what',
      onTap: () {
        session.select(item.key);
        onPicked?.call();
      },
      excludeSemantics: true,
      child: Pressable(
        onTap: () {
          session.select(item.key);
          onPicked?.call();
        },
        builder: (context, hovered) => Container(
          constraints: const BoxConstraints(minHeight: focusRowHeight),
          decoration: BoxDecoration(
            color: current
                ? palette.selected
                : hovered
                ? palette.hover
                : null,
            border: Border(
              left: BorderSide(
                color: current ? palette.signal : const Color(0x00000000),
                width: 2,
              ),
            ),
          ),
          padding: const EdgeInsets.fromLTRB(
            Space.m - 2,
            Space.xs + 2,
            Space.m,
            Space.xs + 2,
          ),
          child: Row(
            children: [
              SizedBox.square(
                dimension: 24,
                child: Center(
                  child: agent != null
                      ? AgentCharacter(agent: agent, size: 24)
                      // Claktory's own: its cog, as its alert card has it.
                      : item.kind == NeedsYouKind.alert ||
                            item.kind == NeedsYouKind.alertGroup
                      ? CogGlyph(
                          color: waiting
                              ? palette.textMuted
                              : palette.textFaint,
                        )
                      : ExtensionGlyph(
                          icon: _glyph(item),
                          name: '',
                          color: waiting
                              ? palette.textMuted
                              : palette.textFaint,
                        ),
                ),
              ),
              const SizedBox(width: Space.s + 2),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    // How long it has waited beside who asks while both
                    // fit; narrower (a small window at a large text size),
                    // on a line of its own under it. Once answered, how it
                    // ended takes the second line, whatever its length
                    // ("Answered on Matt's iPad Pro").
                    LayoutBuilder(
                      builder: (context, box) => Ticking(
                        active: outcome == null && time > 0 && !back,
                        builder: (context, now) {
                          final age = outcome == null && time > 0 && !back
                              ? formatAge(time, now)
                              : '';
                          final ageStyle = type.caption.copyWith(
                            color: waitedADay(time, now)
                                ? palette.signal
                                : palette.textFaint,
                          );
                          final flag = waiting && focusUrgent(item);
                          final beside =
                              age.isEmpty ||
                              box.maxWidth -
                                      (flag ? 12 + Space.xs : 0) -
                                      Space.s -
                                      _textWidth(context, age, ageStyle) >=
                                  _nameAtLeast;
                          final ageText = Text(
                            age,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: ageStyle,
                          );
                          final line = Row(
                            children: [
                              if (flag) ...[
                                ExtensionGlyph(
                                  icon: 'flag',
                                  name: '',
                                  color: palette.signal,
                                  size: 12,
                                ),
                                const SizedBox(width: Space.xs),
                              ],
                              // Its agent's role beside its name, cut first.
                              Expanded(
                                child: Builder(
                                  builder: (context) {
                                    final named = needsYouWho(
                                      workspace,
                                      item,
                                      who,
                                    );
                                    return NameRoleLine(
                                      name: named.name,
                                      role: named.role,
                                      after: [
                                        if (named.after.isNotEmpty)
                                          TextSpan(text: named.after),
                                        if (back)
                                          TextSpan(
                                            text: ' · replied',
                                            style: TextStyle(
                                              color: palette.signal,
                                            ),
                                          ),
                                      ],
                                      style: type.label.copyWith(
                                        color: waiting
                                            ? palette.text
                                            : palette.textMuted,
                                        fontWeight: FontWeight.w600,
                                      ),
                                      roleStyle: type.label.copyWith(
                                        color: palette.textMuted,
                                        fontWeight: FontWeight.w400,
                                      ),
                                    );
                                  },
                                ),
                              ),
                              if (age.isNotEmpty && beside) ...[
                                const SizedBox(width: Space.s),
                                ageText,
                              ],
                            ],
                          );
                          if (beside) return line;
                          return Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            mainAxisSize: MainAxisSize.min,
                            children: [line, ageText],
                          );
                        },
                      ),
                    ),
                    Text(
                      outcome?.words ?? what,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: outcome != null
                          ? type.caption.copyWith(color: palette.textFaint)
                          : type.body.copyWith(
                              color: waiting
                                  ? palette.textMuted
                                  : palette.textFaint,
                            ),
                    ),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  static String _glyph(NeedsYouItem item) => switch (item.kind) {
    NeedsYouKind.vault || NeedsYouKind.recoveryKey => 'key-round',
    NeedsYouKind.device => 'smartphone',
    NeedsYouKind.providerWait => 'chart-column',
    NeedsYouKind.keepAwake ||
    NeedsYouKind.backendService ||
    NeedsYouKind.lidStuck => 'laptop-minimal',
    NeedsYouKind.protectedPlace => 'folder-lock',
    NeedsYouKind.join => 'server',
    NeedsYouKind.accountPage => 'shield-alert',
    NeedsYouKind.orgRequest => 'users',
    NeedsYouKind.chat => 'message-circle',
    NeedsYouKind.signIn => 'user',
    _ => 'arrow-left-right',
  };
}

/// A row under Replied: who asked and what, dimmed, and whether its agent
/// is at work on the reply ([repliedRowLine]). A click shows it on the
/// stage with its talk ([FocusSession.showReplied]).
class _RepliedQueueRow extends StatelessWidget {
  const _RepliedQueueRow({
    super.key,
    required this.session,
    required this.item,
    this.onPicked,
  });

  final FocusSession session;
  final NeedsYouItem item;
  final VoidCallback? onPicked;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final backend = session.backend;
    final workspace = backend.workspace.workspace;
    final entries = session.entries;
    final (:who, :what) = needsYouWords(
      backend,
      workspace,
      item,
      entry: entries.entryOf(item),
    );
    final line = repliedRowLine(workspace, item);
    final current = session.current?.key == item.key;
    final agent = workspace.agents
        .where((agent) => agent.id == item.agentId)
        .firstOrNull;
    final working = agent?.status == AgentStatus.AGENT_STATUS_WORKING;
    void pick() {
      session.showReplied(item);
      onPicked?.call();
    }

    return Semantics(
      button: true,
      selected: current,
      label: [who, what, line].where((part) => part.isNotEmpty).join(', '),
      onTap: pick,
      excludeSemantics: true,
      child: Pressable(
        onTap: pick,
        builder: (context, hovered) => Container(
          constraints: const BoxConstraints(minHeight: focusRowHeight),
          decoration: BoxDecoration(
            color: current
                ? palette.selected
                : hovered
                ? palette.hover
                : null,
            border: Border(
              left: BorderSide(
                color: current ? palette.signal : const Color(0x00000000),
                width: 2,
              ),
            ),
          ),
          padding: const EdgeInsets.fromLTRB(
            Space.m - 2,
            Space.xs + 2,
            Space.m,
            Space.xs + 2,
          ),
          child: Row(
            children: [
              SizedBox.square(
                dimension: 24,
                child: Center(
                  child: agent == null
                      ? null
                      : AgentCharacter(agent: agent, size: 24),
                ),
              ),
              const SizedBox(width: Space.s + 2),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text(
                      who,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: type.label.copyWith(
                        color: palette.textMuted,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                    if (what.isNotEmpty)
                      Text(
                        what,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: type.body.copyWith(color: palette.textFaint),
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
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: type.caption.copyWith(
                              color: palette.textFaint,
                            ),
                          ),
                        ),
                      ],
                    ),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// The stage (§4.2): the card on it, as large as it reads well, with whose
/// it is above and how long it waited; nothing left, what was done.
class FocusStage extends StatelessWidget {
  const FocusStage({
    super.key,
    required this.session,
    required this.leave,
    this.showContextButton = false,
    this.trailing = const [],
    this.reviewBody,
    this.done = false,
    this.steps = false,
    this.listToggle = false,
    this.list,
  });

  final FocusSession session;
  final VoidCallback leave;

  /// The list's toggle at the header's leading edge (⌃⌘S), the Mac's.
  final bool listToggle;

  /// The list's toggle showing and toggling a list of the platform's own
  /// (the iPad's popover, where there's no column) rather than this
  /// device's setting.
  final ({bool shown, VoidCallback toggle})? list;

  /// "2 of 5" with ˄ ˅ in the header, the Mac's: the queue beside it says
  /// the rest. The iPad brings its own in [trailing].
  final bool steps;

  /// The Conversation toggle at the header's end.
  final bool showContextButton;

  /// More in the header's right (the iPad's "3 of 7" ‹ ›).
  final List<Widget> trailing;

  /// Done at the header's end too: only where no queue shows beside the
  /// stage with its own (the iPad's stage alone). Everywhere else the
  /// queue's Done is the one way out.
  final bool done;

  /// A review the platform shows itself (the iPad's PDFs and pictures,
  /// with Pencil); null, or returning null, for the stage's own.
  final FocusReviewBody? Function(
    BuildContext context,
    NeedsYouItem item,
    Entry card,
  )?
  reviewBody;

  @override
  Widget build(BuildContext context) {
    final over = session.overStage;
    final covered = over.isNotEmpty;
    // What's under a file over the stage stays as it was, scrolled where
    // it was, out of reach until the file closes.
    Widget under(bool covered, Widget child) => ExcludeFocus(
      excluding: covered,
      child: IgnorePointer(ignoring: covered, child: child),
    );
    return Stack(
      fit: StackFit.expand,
      children: [
        under(covered, _stage(context)),
        for (final (index, file) in over.indexed)
          under(
            index < over.length - 1,
            StageViewer(
              key: ValueKey('over-stage/$index/${file.path}'),
              session: session,
              path: file.path,
              agentId: file.agentId,
              review: file.review,
            ),
          ),
      ],
    );
  }

  Widget _stage(BuildContext context) {
    // A History row chosen: its card as it ended, read only.
    if (session.record case final record?) {
      return _HistoryStage(
        key: ValueKey(
          '${record.kind}/${record.agentId}${record.chatId}'
          '/${record.seq}/${record.decidedMs}',
        ),
        session: session,
        record: record,
        leave: leave,
        trailing: [
          ...trailing,
          if (done) Button(label: 'Done', onPressed: leave),
        ],
      );
    }
    final item = session.current;
    // Above the on-screen keyboard (the window's, which focus mode fills
    // to its foot): the answer pinned at the stage's foot stays in sight
    // while it's typed into.
    return Padding(
      padding: EdgeInsets.only(bottom: keyboardOverWindow(context)),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          _StageHeader(
            session: session,
            leave: leave,
            showContextButton: showContextButton && item != null,
            listToggle: listToggle || list != null,
            list: list,
            steps: steps,
            trailing: [
              ...trailing,
              if (done) Button(label: 'Done', onPressed: leave),
            ],
          ),
          // The next card fades up as the last goes (§5.3); with Reduce
          // Motion it simply swaps. Only one card is ever built, so only
          // one answers the keys.
          Expanded(
            child: item == null
                ? _NothingLeft(session: session, leave: leave)
                : TweenAnimationBuilder<double>(
                    key: ValueKey(item.key),
                    tween: Tween(begin: 0, end: 1),
                    duration: MediaQuery.disableAnimationsOf(context)
                        ? Duration.zero
                        : Motion.base,
                    curve: Curves.easeOut,
                    builder: (context, shown, child) =>
                        Opacity(opacity: shown, child: child),
                    child: _StageCard(
                      session: session,
                      item: item,
                      reviewBody: reviewBody,
                    ),
                  ),
          ),
          _Receipt(session: session),
        ],
      ),
    );
  }
}

/// Opens [path] over focus mode's stage, where focus mode shows on
/// [context]'s Claktory, so nothing opened from it ever leaves it; false
/// elsewhere, where the caller opens it as it always has. [agentId]: whose
/// file it is (null: the agent of the request on the stage). [review]: the
/// request it's under review for, whose answer shows under it and takes
/// its comments.
bool openOverStage(
  BuildContext context,
  String path, {
  String? agentId,
  ({String agentId, int seq})? review,
}) {
  final session = focusSessionOf(AppScope.of(context));
  if (session == null || session.disposed) return false;
  session.openOver(OverStage(path, agentId: agentId, review: review));
  return true;
}

/// A file over focus mode's stage ([openOverStage]): the viewer a pane
/// shows, filling the stage, with its name and × at its top. ×, Esc, Back
/// (⌘[ or the mouse's) and, by touch, a swipe down close it, back to what
/// was under it as it was.
class StageViewer extends StatefulWidget {
  const StageViewer({
    super.key,
    required this.session,
    required this.path,
    this.agentId,
    this.review,
  });

  final FocusSession session;
  final String path;
  final String? agentId;
  final ({String agentId, int seq})? review;

  @override
  State<StageViewer> createState() => _StageViewerState();
}

class _StageViewerState extends State<StageViewer> {
  final _focus = FocusNode(debugLabel: 'Over the stage');

  @override
  void initState() {
    super.initState();
    // The keys come here, from the field under it or wherever they were.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _focus.requestFocus();
    });
  }

  @override
  void dispose() {
    _focus.dispose();
    super.dispose();
  }

  FocusSession get session => widget.session;

  /// Under review for the request on the stage: its answer shows here.
  bool get _answers {
    final review = widget.review;
    final item = session.current;
    return review != null &&
        session.record == null &&
        item != null &&
        item.agentId == review.agentId &&
        item.seq == review.seq;
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final leaf = viewerLeaf(widget.path).leaf;
    void close() => session.closeOver();
    final item = session.current;
    final answers = _answers && item != null;
    Widget viewer = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Expanded(
          child: PaneChrome(
            header: (details, controls, {pinned = const []}) => _StageViewerBar(
              leaf: leaf,
              details: details,
              controls: [...controls, ...pinned],
              close: close,
            ),
            child: CommentsTo(
              agentId: item?.agentId ?? '',
              child: ReviewAnswering(
                answering: answers,
                child: FilesOn.agent(
                  AppScope.of(context).workspace
                      .agent(widget.agentId ?? widget.review?.agentId ?? ''),
                  child: Builder(
                    builder: (context) => viewerBody(context, leaf),
                  ),
                ),
              ),
            ),
          ),
        ),
        if (answers)
          AnswerDock(
            answer: session.answer,
            draft: null,
            itemKey: item.key,
            child: Padding(
              padding: const EdgeInsets.fromLTRB(
                Space.xl,
                Space.s,
                Space.xl,
                Space.m,
              ),
              child: _AnswerBar(session: session, item: item, overStage: true),
            ),
          ),
      ],
    );
    if (touchFirst(context)) {
      viewer = GestureDetector(
        onVerticalDragEnd: (details) {
          if ((details.primaryVelocity ?? 0) > _swipeToClose) close();
        },
        child: viewer,
      );
    }
    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.escape): close,
        primaryKey(LogicalKeyboardKey.bracketLeft): close,
      },
      child: Focus(
        focusNode: _focus,
        child: Listener(
          behavior: HitTestBehavior.translucent,
          onPointerDown: (event) {
            if (event.buttons & kBackMouseButton != 0) close();
          },
          child: ColoredBox(color: palette.canvas, child: viewer),
        ),
      ),
    );
  }
}

/// How fast a swipe down, in logical pixels a second, closes a file over
/// the stage.
const _swipeToClose = 700.0;

/// A file over the stage's top: its glyph, name and details, the viewer's
/// controls, and ×.
class _StageViewerBar extends StatelessWidget {
  const _StageViewerBar({
    required this.leaf,
    required this.details,
    required this.controls,
    required this.close,
  });

  final ViewLeaf leaf;
  final String details;
  final List<Widget> controls;
  final VoidCallback close;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Container(
      constraints: const BoxConstraints(minHeight: titleBarHeight),
      padding: const EdgeInsets.symmetric(horizontal: Space.m),
      decoration: BoxDecoration(
        color: palette.canvas,
        border: Border(bottom: BorderSide(color: palette.hairline)),
      ),
      child: LayoutBuilder(
        builder: (context, box) => Row(
          children: [
            SizedBox(
              width: 14,
              child: Center(child: viewerIcon(leaf, palette.textMuted)),
            ),
            const SizedBox(width: Space.s),
            Expanded(
              child: Row(
                children: [
                  Flexible(
                    child: Text(
                      viewerTitle(leaf),
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TypeScale.of(context).label.copyWith(
                        color: palette.text,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                  ),
                  if (details.isNotEmpty) ...[
                    const SizedBox(width: Space.s),
                    Flexible(
                      child: Text(
                        details,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyles.caption.copyWith(
                          color: palette.textFaint,
                        ),
                      ),
                    ),
                  ],
                ],
              ),
            ),
            // A narrow stage cuts the viewer's controls from their end,
            // never ×.
            ConstrainedBox(
              constraints: BoxConstraints(
                maxWidth: (box.maxWidth / 2).clamp(0, double.infinity),
              ),
              child: SingleChildScrollView(
                scrollDirection: Axis.horizontal,
                physics: const NeverScrollableScrollPhysics(),
                child: Row(mainAxisSize: MainAxisSize.min, children: controls),
              ),
            ),
            const SizedBox(width: Space.xs),
            GlyphButton(
              label: 'Close',
              active: false,
              onTap: close,
              glyph: (color) => CloseGlyph(color: color),
            ),
          ],
        ),
      ),
    );
  }
}

class _StageHeader extends StatelessWidget {
  const _StageHeader({
    required this.session,
    required this.leave,
    required this.showContextButton,
    required this.trailing,
    this.steps = false,
    this.listToggle = false,
    this.list,
  });

  final FocusSession session;
  final VoidCallback leave;
  final bool showContextButton;
  final List<Widget> trailing;
  final bool steps;
  final bool listToggle;
  final ({bool shown, VoidCallback toggle})? list;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final workspace = session.backend.workspace.workspace;
    final item = session.current;
    final agent = item == null
        ? null
        : workspace.agents
              .where((agent) => agent.id == item.agentId)
              .firstOrNull;
    final project = agent == null
        ? null
        : workspace.projects
              .where((project) => project.id == agent.projectId)
              .firstOrNull;
    final pipe = agent == null || agent.pipeId.isEmpty
        ? null
        : workspace.pipes.where((pipe) => pipe.id == agent.pipeId).firstOrNull;
    // A pipe's own item asks as the pipe, beside the other side's name, as
    // its row in the list does.
    final asking = item != null && item.isPipe
        ? workspace.pipes.where((pipe) => pipe.id == item.pipeId).firstOrNull
        : null;
    final otherSide =
        asking != null &&
            (asking.peer.claktoryName.isNotEmpty ||
                asking.peer.ownerName.isNotEmpty)
        ? pipePeerClaktory(asking)
        : '';
    final time = item == null ? 0 : session.entries.timeOf(item, workspace);
    final who = item == null
        ? ''
        : needsYouWords(
            session.backend,
            workspace,
            item,
            entry: item.isEntry ? session.entries.entryOf(item) : null,
          ).who;
    return WindowDrag(
      child: Container(
        constraints: const BoxConstraints(minHeight: titleBarHeight + Space.l),
        padding: const EdgeInsets.fromLTRB(Space.xl, Space.s, Space.m, Space.s),
        decoration: BoxDecoration(
          // Whose card it is reads from across the room.
          color: agent == null
              ? null
              : agentColor(agent.color).withValues(alpha: 0.06),
          border: Border(bottom: BorderSide(color: palette.hairline)),
        ),
        child: CaptionGap(
          child: Row(
            children: [
              if (listToggle) ...[
                // The list hidden, the header runs under the window's
                // traffic lights, which don't zoom with the app.
                if (!session.listShown &&
                    defaultTargetPlatform == TargetPlatform.macOS)
                  SizedBox(
                    width: 80 / (ZoomScope.of(context)?.level ?? 1) - Space.xl,
                  ),
                _ListToggle(session: session, list: list),
                const SizedBox(width: Space.m),
              ],
              if (agent != null) ...[
                AgentCharacter(agent: agent, size: 32),
                const SizedBox(width: Space.m),
              ] else if (asking != null) ...[
                // In the colors its row in the list has.
                SizedBox.square(
                  dimension: 32,
                  child: Center(
                    child: PortalGlyph(
                      size: 24,
                      color: session.isWaiting(item!.key)
                          ? pipeColor
                          : palette.textFaint,
                    ),
                  ),
                ),
                const SizedBox(width: Space.m),
              ],
              // Who, and the actions beside it as words while they fit;
              // narrower (an iPad's focused tier, a Mac at a large text
              // size), the actions as glyphs, their words to VoiceOver.
              Expanded(
                child: LayoutBuilder(
                  builder: (context, box) {
                    final go = item != null && focusGoesSomewhere(item);
                    void goThere() =>
                        leaveFocusModeForConversation(context, item!);

                    final open = session.conversationOpen;
                    final toggle = showContextButton && session.hasConversation;
                    final whose = agent == null
                        ? 'conversation'
                        : "${agent.name}'s conversation";
                    final conversationTip =
                        '${open ? 'Hide' : 'Show'} $whose · ⇧⌘C';
                    final labels = [
                      if (go) focusOpenLabel(item),
                      if (toggle) 'Conversation',
                    ];
                    // ˄ ˅ always; "2 of 5" only while it fits too.
                    final (at, of) = session.position;
                    final stepping = steps && of > 0;
                    final room =
                        box.maxWidth -
                        _buttonsWidth(context, labels) -
                        // The Conversation toggle's glyph.
                        0 -
                        (stepping
                            ? 2 * Metrics.of(context).target + Space.s
                            : 0);
                    final words = room >= _whoAtLeast;
                    final count =
                        stepping &&
                        at > 0 &&
                        room -
                                Space.xs -
                                _textWidth(
                                  context,
                                  '$at of $of',
                                  type.caption,
                                ) >=
                            _whoAtLeast;
                    return Row(
                      children: [
                        if (item != null)
                          Expanded(
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                // Its agent's role quietly beside its name,
                                // cut first (§3.10).
                                Builder(
                                  builder: (context) {
                                    final named = needsYouWho(
                                      workspace,
                                      item,
                                      who,
                                    );
                                    return NameRoleLine(
                                      name: named.name,
                                      role: named.role.isNotEmpty
                                          ? named.role
                                          : otherSide,
                                      after: [
                                        if (named.after.isNotEmpty)
                                          TextSpan(text: named.after),
                                      ],
                                      style: type.emphasis.copyWith(
                                        color: palette.text,
                                      ),
                                      roleStyle: type.emphasis.copyWith(
                                        color: palette.textMuted,
                                        fontWeight: FontWeight.w400,
                                      ),
                                    );
                                  },
                                ),
                                if (project != null || pipe != null || time > 0)
                                  Ticking(
                                    active: time > 0,
                                    builder: (context, now) => Text(
                                      [
                                        if (project != null) project.name,
                                        if (pipe != null) pipe.name,
                                        if (time > 0)
                                          'Waited ${formatAge(time, now).replaceFirst(' ago', '')}',
                                      ].join(' · '),
                                      maxLines: 1,
                                      overflow: TextOverflow.ellipsis,
                                      style: type.caption.copyWith(
                                        color: palette.textFaint,
                                      ),
                                    ),
                                  ),
                              ],
                            ),
                          )
                        else
                          const Spacer(),
                        const SizedBox(width: Space.s),
                        if (stepping) ...[
                          _Steps(session: session, count: count),
                          const SizedBox(width: Space.s),
                        ],
                        if (go)
                          words
                              ? Button(
                                  label: focusOpenLabel(item),
                                  onPressed: goThere,
                                )
                              : GlyphButton(
                                  label: focusOpenLabel(item),
                                  active: false,
                                  onTap: goThere,
                                  glyph: (color) => ExtensionGlyph(
                                    icon: 'message-square-text',
                                    name: '',
                                    color: color,
                                  ),
                                ),
                        if (toggle)
                          focusTip(
                            conversationTip,
                            words
                                // On while it shows: it hides it.
                                ? Semantics(
                                    selected: open,
                                    child: Button(
                                      label: 'Conversation',
                                      selected: open,
                                      glyph: (color) => ExtensionGlyph(
                                        icon: 'panel-right',
                                        name: '',
                                        color: color,
                                      ),
                                      onPressed: session.toggleConversationOpen,
                                    ),
                                  )
                                : GlyphButton(
                                    label: 'Conversation',
                                    active: open,
                                    onTap: session.toggleConversationOpen,
                                    glyph: (color) => ExtensionGlyph(
                                      icon: 'panel-right',
                                      name: '',
                                      color: color,
                                    ),
                                  ),
                          ),
                      ],
                    );
                  },
                ),
              ),
              ...trailing,
            ],
          ),
        ),
      ),
    );
  }
}

/// The list's toggle (⌃⌘S): on while the list shows at the left, as this
/// device keeps it.
class _ListToggle extends StatelessWidget {
  const _ListToggle({required this.session, this.list});

  final FocusSession session;
  final ({bool shown, VoidCallback toggle})? list;

  @override
  Widget build(BuildContext context) {
    final shown = list?.shown ?? session.listShown;
    return focusTip(
      '${shown ? 'Hide' : 'Show'} list · ⌃⌘S',
      Semantics(
        selected: shown,
        child: GlyphButton(
          label: shown ? 'Hide list' : 'Show list',
          active: shown,
          onTap: list?.toggle ?? session.toggleList,
          glyph: (color) =>
              ExtensionGlyph(icon: 'panel-left', name: '', color: color),
        ),
      ),
    );
  }
}

/// [child] with [tip] floating by it while the pointer rests on it: what it
/// does and its key, which focus mode never prints beside its buttons.
Widget focusTip(String tip, Widget child) =>
    HoverCard(card: (context) => Text(tip), child: child);

/// Where the request on the stage is in the queue, "2 of 5", and ˄ ˅ to
/// the one before and after it, as Mail moves between messages (K and J,
/// ⌥⌘↑ and ⌥⌘↓ too).
class _Steps extends StatelessWidget {
  const _Steps({required this.session, required this.count});

  final FocusSession session;

  /// "2 of 5" before ˄ ˅, where there's room for it.
  final bool count;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final (at, of) = session.position;
    if (of == 0) return const SizedBox.shrink();
    final many = of > 1 || at == 0;
    Widget step(String label, String tip, String icon, VoidCallback go) =>
        focusTip(
          tip,
          Opacity(
            opacity: many ? 1 : 0.4,
            child: GlyphButton(
              label: label,
              active: false,
              onTap: many ? go : () {},
              glyph: (color) =>
                  ExtensionGlyph(icon: icon, name: '', color: color),
            ),
          ),
        );
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        if (count && at > 0)
          Padding(
            padding: const EdgeInsets.only(right: Space.xs),
            child: Text(
              '$at of $of',
              style: type.caption.copyWith(color: palette.textMuted),
            ),
          ),
        step(
          'Previous request, K',
          'Previous · K',
          'chevron-up',
          session.previous,
        ),
        step('Next request, J', 'Next · J', 'chevron-down', session.next),
      ],
    );
  }
}

/// A History row's card on the stage: who
/// asked and when it was decided above, then the card as it ended, read
/// only, with how it ended; what has no card of its own (a change in
/// Settings, a pipe's decision) as History's row says it. Its button goes
/// where History's row goes.
class _HistoryStage extends StatefulWidget {
  const _HistoryStage({
    super.key,
    required this.session,
    required this.record,
    required this.leave,
    required this.trailing,
  });

  final FocusSession session;
  final NeedsYouRecord record;
  final VoidCallback leave;
  final List<Widget> trailing;

  @override
  State<_HistoryStage> createState() => _HistoryStageState();
}

class _HistoryStageState extends State<_HistoryStage> {
  Entry? _card;
  var _loading = false;

  NeedsYouRecord get _record => widget.record;

  /// The card it was, as its conversation has it: an agent's or a chat's.
  /// None for one closed with nobody's decision (its conversation
  /// cleared): its card would read as declined.
  NeedsYouItem? get _item => _record.seq <= 0 || _record.closedReason.isNotEmpty
      ? null
      : _record.chatId.isNotEmpty
      ? NeedsYouItem.chat(_record.chatId, _record.seq.toInt())
      : _record.agentId.isNotEmpty &&
            _record.pipeId.isEmpty &&
            _cards.contains(_record.kind)
      ? NeedsYouItem.entry(_record.agentId, _record.seq.toInt())
      : null;

  /// What History keeps of an agent's own cards, which its conversation
  /// still has.
  static const _cards = {
    NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_QUESTION,
    NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_REVIEW,
    NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_SECRET_REQUEST,
    NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_SECRET_USE,
    NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_PROPOSAL,
    NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_CONNECT,
    NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_PIPE_START,
    NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_APP_GRANT,
    NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_APP_ACCESS,
    NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_COMPUTER_REQUEST,
    NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_ORG_CREATE_REQUEST,
    NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_UPDATE_REQUEST,
    NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_PROVIDER_REQUEST,
    NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_COMMAND,
  };

  @override
  void initState() {
    super.initState();
    final item = _item;
    if (item != null) unawaited(_fetch(item));
  }

  Future<void> _fetch(NeedsYouItem item) async {
    setState(() => _loading = true);
    final backend = widget.session.backend;
    Entry? card;
    try {
      card = item.kind == NeedsYouKind.chat
          ? await backend.fetchChatEntry(item.chatId, item.seq)
          : await backend.fetchEntry(item.agentId, item.seq);
    } on RequestFailure {
      card = null;
    }
    if (!mounted) return;
    setState(() {
      _card = card;
      _loading = false;
    });
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final record = _record;
    final workspace = widget.session.backend.workspace.workspace;
    final agent = workspace.agents
        .where((agent) => agent.id == record.agentId)
        .firstOrNull;
    final decided = record.decidedMs.toInt();
    final item = _item;
    final card = _card;
    final ended = historyEnded(workspace, record);
    final reply = record.reply.trim();
    final where = historyWhere(record);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        WindowDrag(
          child: Container(
            constraints: const BoxConstraints(
              minHeight: titleBarHeight + Space.l,
            ),
            padding: const EdgeInsets.fromLTRB(
              Space.xl,
              Space.s,
              Space.m,
              Space.s,
            ),
            decoration: BoxDecoration(
              color: agent == null
                  ? null
                  : agentColor(agent.color).withValues(alpha: 0.06),
              border: Border(bottom: BorderSide(color: palette.hairline)),
            ),
            child: CaptionGap(
              child: Row(
                children: [
                  if (agent != null) ...[
                    AgentCharacter(agent: agent, size: 32),
                    const SizedBox(width: Space.m),
                  ],
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Text(
                          historyWho(workspace, record),
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: type.emphasis.copyWith(color: palette.text),
                        ),
                        if (decided > 0)
                          Ticking(
                            active: true,
                            builder: (context, now) => Text(
                              focusHistoryWhen(record, formatAge(decided, now)),
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: type.caption.copyWith(
                                color: palette.textFaint,
                              ),
                            ),
                          ),
                      ],
                    ),
                  ),
                  const SizedBox(width: Space.s),
                  Button(
                    label: where,
                    onPressed: () => leaveFocusModeForRecord(context, record),
                  ),
                  ...widget.trailing,
                ],
              ),
            ),
          ),
        ),
        Expanded(
          child: SingleChildScrollView(
            padding: const EdgeInsets.fromLTRB(
              Space.xl,
              Space.xxl,
              Space.xl,
              Space.xxl,
            ),
            child: Center(
              child: ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: focusStageMaxWidth),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    // How it ended, first: it's decided.
                    if (ended.isNotEmpty || reply.isNotEmpty) ...[
                      Text(
                        [
                          if (ended.isNotEmpty) ended,
                          if (reply.isNotEmpty) '“$reply”',
                        ].join(' · '),
                        key: const ValueKey('focus-history-ended'),
                        style: type.label.copyWith(color: palette.textMuted),
                      ),
                      // Why it closed with nobody's decision, in
                      // Claktory's words.
                      if (record.closedReason.isNotEmpty) ...[
                        const SizedBox(height: Space.xs),
                        Text(
                          record.closedReason,
                          style: type.body.copyWith(color: palette.textMuted),
                        ),
                      ],
                      const SizedBox(height: Space.l),
                    ],
                    if (item != null && card != null)
                      // As it ended, its controls taking nothing.
                      IgnorePointer(
                        child: ExcludeFocus(
                          child: NeedsYouCard(
                            item: item,
                            entry: card,
                            message: null,
                            failed: null,
                            workspace: workspace,
                          ),
                        ),
                      )
                    else if (item != null && _loading)
                      Text(
                        'Loading…',
                        style: type.body.copyWith(color: palette.textFaint),
                      )
                    else
                      IgnorePointer(
                        child: ExcludeFocus(child: HistoryRow(record: record)),
                      ),
                  ],
                ),
              ),
            ),
          ),
        ),
      ],
    );
  }
}

/// What a platform shows for a review on the stage ([FocusStage.reviewBody]):
/// its [body] (the iPad's document host), and whether that [answers] the
/// card itself. Answering, it takes everything under the header, under
/// the request's strip ([strip]), the card and the stage's bar aren't
/// built, and it puts the card's [CardAnswer] in the stage's [AnswerDock]
/// itself (docked false: the stage draws no bar, only the keys go to it).
@immutable
class FocusReviewBody {
  const FocusReviewBody(this.body, {this.answers = false, this.strip = true});

  final Widget body;
  final bool answers;

  /// Answering, the request's strip above [body], fixed: its title, a
  /// line, and Show all opening the rest over the file.
  final bool strip;
}

/// Reads [path] into the copies this device keeps of its Claktory's files
/// ([FileCache]), or checks the copy kept is still it, so its viewer
/// shows it at once: text whole, a picture as the preview made for this
/// screen on a phone or tablet. Nothing on the Claktory's own machine,
/// which keeps nothing, nor for PDFs and videos, read a range at a time
/// as they're shown. Never throws.
Future<void> fetchAhead(Backend backend, String path) async {
  final cache = FileCache.of(backend);
  final kind = viewerKindFor(path);
  if (cache == null || (kind != 'text' && kind != 'image')) return;
  final preview = kind == 'image' && touchDevice ? previewScreen() : null;
  final variant = preview == null ? originalVariant : previewVariant(preview);
  try {
    final kept = await cache.find(path, variant);
    final read = await backend.readFile(
      path,
      preview: preview,
      unlessSha256: kept?.sha256 ?? '',
    );
    if (read.unchanged || read.error.isNotEmpty || read.truncated) return;
    await cache.keepRead(path, variant, read);
  } on RequestFailure {
    // Offline, or gone: its viewer says so when it's opened.
  }
}

/// The most of the stage the answer pinned at its foot takes.
const focusDockShare = 0.6;

/// The least height a review's file keeps on the stage: a video's
/// timeline at the largest text, with a strip of its frame.
const focusFileLeast = 120.0;

/// The measure a review's text reads at (§8): the request above the file,
/// its text and the answer under it share this column.
const focusReadingWidth = 760.0;

/// How many of the person's comments on [path], to [agentId], since its
/// review was asked ([askedMs]): what goes with the answer, sent or not.
int reviewCommentsOf(
  Backend backend,
  String agentId,
  String path,
  int askedMs,
) {
  var count = 0;
  final computer = fileComputer(
    backend,
    backend.workspace.agent(agentId)?.computerId ?? '',
    path,
  );
  for (final thread
      in backend.threads.of(path, computer: computer)?.threads ??
          const <Thread>[]) {
    if (thread.agentId != agentId) continue;
    for (final comment in thread.comments) {
      if (comment.authorAgentId.isEmpty && comment.createdMs >= askedMs) {
        count++;
      }
    }
  }
  return count;
}

/// A platform's own review of [card]'s file, which answers it: opening it
/// notes the talk the card showed, as the card's Review does.
class _ReviewOpened extends StatefulWidget {
  const _ReviewOpened({
    super.key,
    required this.item,
    required this.card,
    required this.child,
  });

  final NeedsYouItem item;
  final Entry card;
  final Widget child;

  @override
  State<_ReviewOpened> createState() => _ReviewOpenedState();
}

class _ReviewOpenedState extends State<_ReviewOpened> {
  @override
  void initState() {
    super.initState();
    rememberReviewTalk(
      widget.item.agentId,
      widget.item.seq,
      widget.card.askPerson.thread.length,
    );
  }

  @override
  Widget build(BuildContext context) => widget.child;
}

/// A platform's own review that answers its request ([FocusReviewBody]):
/// the request's strip fixed above it, and Show all opening the request
/// over the file, read only, its answer being the platform's. A tap
/// outside it closes it; closed, nothing lies over the file.
class _ReviewOver extends StatefulWidget {
  const _ReviewOver({
    required this.session,
    required this.item,
    required this.card,
    required this.body,
  });

  final FocusSession session;
  final NeedsYouItem item;
  final Entry card;
  final Widget body;

  @override
  State<_ReviewOver> createState() => _ReviewOverState();
}

class _ReviewOverState extends State<_ReviewOver> {
  var _all = false;

  void _toggle() => setState(() => _all = !_all);

  @override
  Widget build(BuildContext context) {
    final backend = widget.session.backend;
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final item = widget.item;
    final ask = widget.card.askPerson;
    final path = ask.reviewPath;
    final workspace = backend.workspace.workspace;
    final who = focusWho(workspace, item);
    final agent = backend.workspace.agent(item.agentId);
    const column = BoxConstraints(maxWidth: focusReadingWidth);
    return ListenableBuilder(
      listenable: backend.threads,
      builder: (context, _) => LayoutBuilder(
        builder: (context, box) => Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            _ReviewStrip(
              ask: ask,
              agent: who,
              file: viewerTitle(
                ViewLeaf(kind: viewerKindFor(path), path: path),
              ),
              comments: reviewCommentsOf(
                backend,
                item.agentId,
                path,
                widget.card.timestampMs.toInt(),
              ),
              all: false,
              onAll: _toggle,
              column: column,
              maxHeight: box.maxHeight * 0.25,
              card: const SizedBox.shrink(),
            ),
            Expanded(
              child: Stack(
                children: [
                  Positioned.fill(child: widget.body),
                  if (_all) ...[
                    // A tap beside it closes it, and takes no stroke
                    // meant for the page.
                    Positioned.fill(
                      child: GestureDetector(
                        behavior: HitTestBehavior.opaque,
                        onTap: _toggle,
                        child: const SizedBox.expand(),
                      ),
                    ),
                    Positioned(
                      top: Space.s,
                      left: Space.xl,
                      right: Space.xl,
                      child: Center(
                        child: ConstrainedBox(
                          constraints: BoxConstraints(
                            maxWidth: focusReadingWidth,
                            maxHeight: box.maxHeight / 2,
                          ),
                          child: Container(
                            decoration: BoxDecoration(
                              color: palette.sidebar,
                              border: Border.all(color: palette.hairline),
                              borderRadius: BorderRadius.circular(Radii.panel),
                              boxShadow: floatingShadow,
                            ),
                            child: SingleChildScrollView(
                              padding: const EdgeInsets.all(Space.l),
                              child: Column(
                                crossAxisAlignment: CrossAxisAlignment.stretch,
                                children: [
                                  // The agent's words: what reorders text
                                  // shows by its code (proseCodes).
                                  Text(
                                    proseCodes(ask.title),
                                    style: type.title.copyWith(
                                      color: palette.text,
                                    ),
                                  ),
                                  TaintLabel(taint: ask.taint, agent: who),
                                  if (ask.body.isNotEmpty) ...[
                                    const SizedBox(height: Space.s),
                                    Markdown(
                                      proseCodes(ask.body),
                                      color: palette.text,
                                    ),
                                  ],
                                  if (ask.thread.isNotEmpty) ...[
                                    const SizedBox(height: Space.m),
                                    AskThread(
                                      thread: ask.thread,
                                      agent: agent,
                                      name: who,
                                    ),
                                  ],
                                  const SizedBox(height: Space.s),
                                  QuietLink(label: 'Show less', onTap: _toggle),
                                ],
                              ),
                            ),
                          ),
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

/// A request to review a file, on the stage (§8): the request as a strip
/// at the top (its title, a line of what it says with Show all, the file's
/// name and the comments on it), the file in the rest of the stage with
/// its own scroll, and the answer pinned at the foot. Text reads at
/// [focusReadingWidth]; pictures, videos and PDFs take the whole width. The
/// card is built all along, out of sight until Show all, so its answer is
/// the dock's. Opening it notes the talk the card showed, as the card's
/// Review does.
class _ReviewRoom extends StatefulWidget {
  const _ReviewRoom({
    super.key,
    required this.session,
    required this.item,
    required this.card,
    this.own,
  });

  final FocusSession session;
  final NeedsYouItem item;
  final Entry card;

  /// The platform's own body for the file ([FocusStage.reviewBody]).
  final FocusReviewBody? own;

  @override
  State<_ReviewRoom> createState() => _ReviewRoomState();
}

class _ReviewRoomState extends State<_ReviewRoom> {
  /// Show all: the whole card in place of the strip's line.
  var _all = false;

  /// What changed in the file since the person last answered on it.
  ReviewChanges? _changes;

  /// The text viewer's scroll, for a wheel turned in the margins beside
  /// its column. Never disposed: the viewer under it may let go of it
  /// after this goes, and it holds nothing but the controller.
  final _wheel = ValueNotifier<ScrollController?>(null);

  /// A wheel turned beside the text's column scrolls the text, as one over
  /// it does; over the column, the viewer's own scroll takes it first.
  void _wheelBeside(PointerSignalEvent event) {
    if (event is! PointerScrollEvent) return;
    final controller = _wheel.value;
    if (controller == null || !controller.hasClients) return;
    GestureBinding.instance.pointerSignalResolver.register(
      event,
      (event) => controller.position.pointerScroll(
        (event as PointerScrollEvent).scrollDelta.dy,
      ),
    );
  }

  /// The card's version whose file the stage has shown: its answer names
  /// it, so one made on the file as it was is refused once it changed,
  /// in the moment before the stage reads it again.
  late int _rendered = widget.card.askPerson.revision;

  /// What the stage's file held when it last showed it as it was.
  String? _shownSha;

  /// The viewer read [shownPath] as it is now, holding [sha], under the
  /// card's [revision].
  void _shown(String shownPath, String path, String sha, int revision) {
    if (shownPath != path) return;
    final before = _shownSha;
    _shownSha = sha;
    // Other words on the stage, or the card's new version shown at last
    // (its read may come well after the card changed, and an older
    // Claktory says no hash): the hold counts from what the person sees.
    if (before != null && before != sha || revision > _rendered) {
      final key = widget.item.key;
      WidgetsBinding.instance.addPostFrameCallback(
        (_) => widget.session.reviewFileChanged(key),
      );
    }
    if (revision <= _rendered) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && revision > _rendered) {
        setState(() => _rendered = revision);
      }
    });
  }

  @override
  void initState() {
    super.initState();
    final ask = widget.card.askPerson;
    rememberReviewTalk(widget.item.agentId, widget.item.seq, ask.thread.length);
  }

  @override
  void dispose() {
    _changes?.dispose();
    super.dispose();
  }

  /// [_changes] for the card as it is: made again for another last look.
  ReviewChanges? _changesFor(Backend backend, AskPerson ask) {
    if (!ask.hasReviewSince()) {
      _dropChanges();
      return null;
    }
    final kept = _changes;
    if (kept != null && kept.since.seenSha256 == ask.reviewSince.seenSha256) {
      return kept;
    }
    _dropChanges();
    final agent = backend.workspace.agent(widget.item.agentId);
    return _changes = ReviewChanges(
      backend,
      agentId: widget.item.agentId,
      seq: Int64(widget.item.seq),
      since: ask.reviewSince,
      color: agentColor(agent?.color ?? 'slate'),
    );
  }

  void _dropChanges() {
    final old = _changes;
    _changes = null;
    if (old != null) {
      WidgetsBinding.instance.addPostFrameCallback((_) => old.dispose());
    }
  }

  @override
  Widget build(BuildContext context) {
    final session = widget.session;
    final backend = session.backend;
    final palette = Palette.of(context);
    final item = widget.item;
    final ask = widget.card.askPerson;
    final path = ask.reviewPath;
    final revision = ask.revision;
    final kind = viewerKindFor(path);
    final changes = _changesFor(backend, ask);
    final leaf = ViewLeaf(
      kind: kind,
      path: path,
      title:
          path.split('/').where((part) => part.isNotEmpty).lastOrNull ?? path,
    );
    Widget file =
        widget.own?.body ??
        ReviewAnswering(
          answering: true,
          // Read afresh each time the card turns over: the file it shows
          // changed (Claktory marks the card so), and the stage shows the
          // text its Approve now means. Meanwhile its yes waits (§8).
          child: KeyedSubtree(
            key: ValueKey(('review-file', ask.revision)),
            child: FileShownScope(
              onShown: (shownPath, sha) =>
                  _shown(shownPath, path, sha, revision),
              child: FilesOn.agent(
                AppScope.of(context).workspace.agent(widget.item.agentId),
                // Under it, so the viewer reads where the agent works.
                child: Builder(builder: (context) => viewerBody(context, leaf)),
              ),
            ),
          ),
        );
    if (changes != null) {
      file = ReviewChangesScope(changes: changes, child: file);
    }
    // Its comments go to the agent asking, whoever is selected.
    file = CommentsTo(agentId: item.agentId, child: file);
    // Text at a readable measure, its comments in the margin beside it;
    // anything else across the stage.
    if (kind == 'text') {
      file = Listener(
        behavior: HitTestBehavior.opaque,
        onPointerSignal: _wheelBeside,
        child: TextWheel(
          scroll: _wheel,
          child: Center(
            child: ConstrainedBox(
              constraints: const BoxConstraints(
                maxWidth: focusReadingWidth + 2 * Space.l,
              ),
              child: file,
            ),
          ),
        ),
      );
    }
    const column = BoxConstraints(maxWidth: focusReadingWidth);
    return ListenableBuilder(
      listenable: backend.threads,
      builder: (context, _) {
        final comments = reviewCommentsOf(
          backend,
          item.agentId,
          path,
          widget.card.timestampMs.toInt(),
        );
        final card = ReviewShownRevision(
          // A platform's own body shows the file its own way: the card's.
          revision: widget.own == null ? _rendered : revision,
          child: AnswerDock(
            answer: session.answer,
            draft: null,
            itemKey: item.key,
            bare: true,
            reviewOpen: true,
            answerNew: session.answerIsNew(item.key),
            // Changed by its agent a moment ago: its buttons take nothing
            // until it's been seen (§8).
            child: _ClickGuard(
              session: session,
              child: NeedsYouCard(
                item: item,
                entry: widget.card,
                message: session.entries.messageOf(item),
                failed: session.entries.failedOf(item),
                workspace: backend.workspace.workspace,
              ),
            ),
          ),
        );
        return LayoutBuilder(
          builder: (context, box) => Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              _ReviewStrip(
                ask: ask,
                agent: focusWho(backend.workspace.workspace, item),
                file: viewerTitle(leaf),
                comments: comments,
                all: _all,
                onAll: () => setState(() => _all = !_all),
                column: column,
                // A line or two, and the whole card under Show all, in at
                // most this much of the stage, scrolling: the file and the
                // answer stay in sight at the largest text, above the
                // on-screen keyboard too.
                maxHeight: box.maxHeight * (_all ? 0.5 : 0.25),
                card: card,
              ),
              if (changes != null) ChangedSinceLine(changes: changes),
              Expanded(
                child: ColoredBox(
                  color: palette.canvas,
                  // Squeezed by the largest text and the keyboard, the
                  // file keeps a height its controls fit in and scrolls
                  // in its space; built the same either way, so a video
                  // keeps playing as the keyboard comes and goes.
                  child: LayoutBuilder(
                    builder: (context, room) => SingleChildScrollView(
                      primary: false,
                      child: SizedBox(
                        height: math.max(room.maxHeight, focusFileLeast),
                        child: file,
                      ),
                    ),
                  ),
                ),
              ),
              if (session.footOf(item) case final words?)
                _EndedFoot(
                  session: session,
                  item: item,
                  words: words,
                  column: column,
                )
              else
                _AnswerBar(
                  session: session,
                  item: item,
                  column: column,
                  comments: comments,
                  maxHeight: box.maxHeight * focusDockShare,
                ),
            ],
          ),
        );
      },
    );
  }
}

/// A review's request above its file: its title, then the agent's last
/// word in the talk on it or the first line of what it says, with Show
/// all; at the end, the file's name and how many comments of the
/// person's go with the answer. Show all puts the whole [card] there
/// instead, with Show less. The card is built either way, out of sight
/// while folded, so its answer stays the dock's.
class _ReviewStrip extends StatelessWidget {
  const _ReviewStrip({
    required this.ask,
    required this.agent,
    required this.file,
    required this.comments,
    required this.all,
    required this.onAll,
    required this.column,
    required this.maxHeight,
    required this.card,
  });

  final AskPerson ask;

  /// The most of the stage it takes; past it, it scrolls.
  final double maxHeight;

  /// Who asks: "Mista".
  final String agent;

  /// The file's name.
  final String file;
  final int comments;
  final bool all;
  final VoidCallback onAll;
  final BoxConstraints column;
  final Widget card;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final last = ask.thread.lastOrNull;
    final said = last != null && last.fromAgent
        ? '$agent: ${_firstLine(last.text)}'
        : _firstLine(ask.body);
    final more =
        ask.body.trim().isNotEmpty ||
        ask.thread.isNotEmpty ||
        ask.updatedMs > 0;
    final fileLabel = ConstrainedBox(
      constraints: const BoxConstraints(maxWidth: 280),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          FileGlyph(color: palette.textMuted),
          const SizedBox(width: Space.xs),
          Flexible(
            child: Text(
              comments == 0
                  ? file
                  : '$file · $comments comment${comments == 1 ? '' : 's'}',
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: type.caption.copyWith(color: palette.textMuted),
            ),
          ),
        ],
      ),
    );
    return Container(
      decoration: BoxDecoration(
        color: palette.canvas,
        border: Border(bottom: BorderSide(color: palette.hairline)),
      ),
      constraints: BoxConstraints(maxHeight: math.max(maxHeight, 0)),
      child: SingleChildScrollView(
        padding: const EdgeInsets.fromLTRB(
          Space.xl,
          Space.m,
          Space.xl,
          Space.m,
        ),
        child: Center(
          child: ConstrainedBox(
            constraints: column,
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                if (!all)
                  Row(
                    crossAxisAlignment: CrossAxisAlignment.end,
                    children: [
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            // The agent's words: what reorders text shows by
                            // its code (proseCodes).
                            Text(
                              proseCodes(ask.title),
                              maxLines: 2,
                              overflow: TextOverflow.ellipsis,
                              style: type.title.copyWith(color: palette.text),
                            ),
                            // Where the question may come from, when its
                            // agent read a page.
                            TaintLabel(taint: ask.taint, agent: agent),
                            if (said.isNotEmpty || more)
                              Row(
                                children: [
                                  Flexible(
                                    child: Text(
                                      proseCodes(said),
                                      maxLines: 1,
                                      overflow: TextOverflow.ellipsis,
                                      style: type.body.copyWith(
                                        color: palette.textMuted,
                                      ),
                                    ),
                                  ),
                                  if (more) ...[
                                    const SizedBox(width: Space.s),
                                    QuietLink(label: 'Show all', onTap: onAll),
                                  ],
                                ],
                              ),
                          ],
                        ),
                      ),
                      const SizedBox(width: Space.l),
                      fileLabel,
                    ],
                  ),
                // Out of sight while folded, and out of the keys' way.
                Offstage(
                  key: const ValueKey('review-card'),
                  offstage: !all,
                  child: ExcludeFocus(
                    excluding: !all,
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        card,
                        Row(
                          children: [
                            QuietLink(label: 'Show less', onTap: onAll),
                            const Spacer(),
                            fileLabel,
                          ],
                        ),
                      ],
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }

  /// The first line of [markdown] as it reads.
  static String _firstLine(String markdown) =>
      markdownToPlain(markdown)
          .split('\n')
          .map((line) => line.trim())
          .firstWhere((line) => line.isNotEmpty, orElse: () => '');
}

/// When a History record ended, [age] ago, as the header above it says:
/// "Decided 2h ago" for the person's decision, what happened for an
/// ending no one chose ("Expired 2h ago", "Withdrawn 2h ago"), and the age
/// alone for what an agent did by itself.
String focusHistoryWhen(NeedsYouRecord record, String age) {
  if (historyByAgent(record)) return age;
  if (record.outcome == NeedsYouOutcome.NEEDS_YOU_OUTCOME_WITHDRAWN) {
    return 'Withdrawn $age';
  }
  if (record.kind == NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_SERVER_JOIN) {
    switch (record.serverJoin.ended) {
      case ServerJoinEnded.SERVER_JOIN_ENDED_EXPIRED:
        return 'Expired $age';
      case ServerJoinEnded.SERVER_JOIN_ENDED_TWO_AT_ONCE ||
          ServerJoinEnded.SERVER_JOIN_ENDED_STOPPED:
        return 'Ended $age';
      default:
    }
  }
  return 'Decided $age';
}

/// Who asks keeps at least this much of the stage's header beside its
/// actions' words; with less, the actions are glyphs.
const _whoAtLeast = 160.0;

/// Who asks keeps at least this much of a queue row beside how long it
/// has waited; with less, the wait goes on a line of its own.
const _nameAtLeast = 80.0;

/// How wide [text] is in [style] at the person's text size.
double _textWidth(BuildContext context, String text, TextStyle style) {
  final painter = TextPainter(
    text: TextSpan(text: text, style: style),
    textDirection: TextDirection.ltr,
    textScaler: MediaQuery.textScalerOf(context),
    maxLines: 1,
  )..layout();
  final width = painter.width;
  painter.dispose();
  return width;
}

/// How wide [labels] are as [Button]s side by side.
double _buttonsWidth(BuildContext context, List<String> labels) {
  final touch = touchFirst(context);
  final style = touch ? PhoneType.label : TextStyles.label;
  final scaler = MediaQuery.textScalerOf(context)
      .clamp(maxScaleFactor: touch ? 2 : double.infinity);
  var width = 0.0;
  for (final label in labels) {
    final painter = TextPainter(
      text: TextSpan(text: label, style: style),
      textDirection: TextDirection.ltr,
      textScaler: scaler,
      maxLines: 1,
    )..layout();
    width += painter.width + 2 * (touch ? Touch.gutter : Space.m);
    painter.dispose();
  }
  return width;
}

/// The card on the stage: its real widget, with its real controls, in a
/// column at most [focusStageMaxWidth] wide. A press in it counts as the
/// person acting on it, so the card stopping waiting soon after was their
/// answer here.
class _StageCard extends StatelessWidget {
  const _StageCard({
    required this.session,
    required this.item,
    this.reviewBody,
  });

  final FocusSession session;
  final NeedsYouItem item;
  final FocusReviewBody? Function(
    BuildContext context,
    NeedsYouItem item,
    Entry card,
  )?
  reviewBody;

  @override
  Widget build(BuildContext context) {
    final entries = session.entries;
    final outcome = session.outcomeOf(item.key);
    return ListenableBuilder(
      listenable: entries,
      builder: (context, _) => LayoutBuilder(
        builder: (context, box) => _scroll(context, box, outcome),
      ),
    );
  }

  Widget _scroll(
    BuildContext context,
    BoxConstraints box,
    FocusOutcome? outcome,
  ) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final entries = session.entries;
    final card = item.isEntry ? entries.entryOf(item) : null;
    // A file it asks to have reviewed fills the stage (§8).
    final review =
        card != null &&
            card.hasAskPerson() &&
            card.askPerson.reviewPath.isNotEmpty &&
            // Answered elsewhere or taken back while it's read (drawn on),
            // it stays, with how it ended and Next (§6.6).
            (session.isWaiting(item.key) ||
                outcome?.state == FocusOutcomeState.ended)
        ? card
        : null;
    final own = review == null ? null : reviewBody?.call(context, item, review);
    if (review != null && own != null && own.answers) {
      // The platform's review answers the card itself (the iPad's bar,
      // with the drawings): it publishes the card's answer in the dock,
      // and takes everything under the header; no card, no second bar.
      return Listener(
        onPointerDown: (_) => session.touched(item.key),
        onPointerSignal: (_) => session.reading(),
        onPointerPanZoomStart: (_) => session.reading(),
        child: AnswerDock(
          answer: session.answer,
          draft: null,
          itemKey: item.key,
          child: _ReviewOpened(
            key: ValueKey(review.askPerson.reviewPath),
            item: item,
            card: review,
            child: CommentsTo(
              agentId: item.agentId,
              child: own.strip
                  ? _ReviewOver(
                      session: session,
                      item: item,
                      card: review,
                      body: own.body,
                    )
                  : own.body,
            ),
          ),
        ),
      );
    }
    if (review != null) {
      return Listener(
        onPointerDown: (_) => session.touched(item.key),
        onPointerSignal: (_) => session.reading(),
        onPointerPanZoomStart: (_) => session.reading(),
        // Files dropped anywhere on the request go to its answer.
        child: CardDropArea(
          child: _ReviewRoom(
            key: ValueKey(review.askPerson.reviewPath),
            session: session,
            item: item,
            card: review,
            own: own,
          ),
        ),
      );
    }
    const column = BoxConstraints(maxWidth: focusStageMaxWidth);
    return Listener(
      onPointerDown: (_) => session.touched(item.key),
      onPointerSignal: (_) => session.reading(),
      onPointerPanZoomStart: (_) => session.reading(),
      // Files dropped anywhere on the request go to its answer.
      child: CardDropArea(
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Expanded(
              child: SingleChildScrollView(
                padding: const EdgeInsets.fromLTRB(
                  Space.xl,
                  Space.xxl,
                  Space.xl,
                  Space.xl,
                ),
                child: Center(
                  child: ConstrainedBox(
                    constraints: column,
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        AnswerDock(
                          answer: session.answer,
                          draft: null,
                          itemKey: item.key,
                          bare: true,
                          answerNew: session.answerIsNew(item.key),
                          // Changed by its agent a moment ago: its buttons
                          // take nothing until it's been seen (§8).
                          child: _ClickGuard(
                            session: session,
                            child: NeedsYouCard(
                              item: item,
                              entry: card,
                              message: entries.messageOf(item),
                              failed: entries.failedOf(item),
                              workspace: session.backend.workspace.workspace,
                            ),
                          ),
                        ),
                        // Signing in again, unlocking the secrets, saving
                        // the recovery key: no card of their own, so what
                        // waits and the way on.
                        if (item.isAction) ...[
                          Text(
                            needsYouWords(
                              session.backend,
                              session.backend.workspace.workspace,
                              item,
                            ).what,
                            style: type.body.copyWith(color: palette.text),
                          ),
                          const SizedBox(height: Space.l),
                          Align(
                            alignment: AlignmentDirectional.centerEnd,
                            child: Button(
                              label: needsYouActionLabel(
                                item,
                                session.backend.workspace.workspace,
                              ),
                              primary: true,
                              onPressed: () => actOnNeedsYouItem(context, item),
                            ),
                          ),
                        ],
                      ],
                    ),
                  ),
                ),
              ),
            ),
            // The answer, pinned at the stage's foot: however long the
            // card, its field and buttons never scroll away. Once it's
            // no longer the person's to answer, how it ended or whose
            // answer it waits for, and Next; it never moves on by itself
            // (§8).
            if (session.footOf(item) case final words?)
              _EndedFoot(
                session: session,
                item: item,
                words: words,
                column: column,
              )
            else
              _AnswerBar(
                session: session,
                item: item,
                column: column,
                maxHeight: box.maxHeight * focusDockShare,
              ),
          ],
        ),
      ),
    );
  }
}

/// The stage's foot once its card is no longer the person's to answer:
/// [words], with the working dots while its agent answers, and Next.
class _EndedFoot extends StatelessWidget {
  const _EndedFoot({
    required this.session,
    required this.item,
    required this.words,
    required this.column,
  });

  final FocusSession session;
  final NeedsYouItem item;
  final String words;
  final BoxConstraints column;

  @override
  Widget build(BuildContext context) => ValueListenableBuilder(
    // Its card's answer changes as its run goes, the stage staying as it is.
    valueListenable: session.answer,
    builder: (context, _, _) => _foot(context),
  );

  Widget _foot(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final touch = touchFirst(context);
    // A card that keeps a yes of its own once answered (an Execute run's
    // Done): its line and its yes, which goes on to the next too.
    final kept = session.keptYes ? session.answer.value : null;
    // Its run held from here, its Done not come from the card yet: nothing
    // to read or press for that moment, rather than how it ended and Next.
    final coming =
        kept == null && CommandRunsShown.of(session.backend).shows(item.key);
    final next = kept != null
        ? Button(
            label: kept.yes,
            primary: true,
            onPressed: () => unawaited(session.doneKept()),
          )
        : Button(
            label: 'Next',
            primary: true,
            onPressed: session.current == null || coming ? null : session.next,
          );
    return _pinned(
      context,
      key: const ValueKey('focus-ended'),
      column: column,
      child: Visibility(
        visible: !coming,
        maintainSize: true,
        maintainAnimation: true,
        maintainState: true,
        child: Row(
          children: [
            if (session.answeringNow(item)) ...[
              const LiveDot(),
              const SizedBox(width: Space.xs + 2),
            ],
            Expanded(
              child: Text(
                kept?.line ?? words,
                style: type.label.copyWith(color: palette.textMuted),
              ),
            ),
            const SizedBox(width: Space.m),
            touch
                ? next
                : focusTip(
                    kept != null ? '${kept.yes} · ⌘↩' : 'Next · J',
                    next,
                  ),
          ],
        ),
      ),
    );
  }
}

/// Pinned at the stage's foot, across it: a hairline above, and [child]
/// in the stage's [column], as wide as the card's, at most [maxHeight]
/// tall.
Widget _pinned(
  BuildContext context, {
  required Key key,
  required BoxConstraints column,
  required Widget child,
  double? maxHeight,
}) {
  final palette = Palette.of(context);
  return Container(
    key: key,
    constraints: maxHeight == null
        ? null
        : BoxConstraints(maxHeight: math.max(maxHeight, 0)),
    decoration: BoxDecoration(
      color: palette.canvas,
      border: Border(top: BorderSide(color: palette.hairline)),
    ),
    padding: const EdgeInsets.fromLTRB(Space.xl, Space.m, Space.xl, Space.l),
    // As tall as what it holds, up to [maxHeight]: never stretched to it,
    // which would lift its controls off the stage's foot.
    child: Center(
      heightFactor: 1,
      child: ConstrainedBox(constraints: column, child: child),
    ),
  );
}

/// The answer bar under a card that leaves its field and its yes and no
/// to the stage ([CardAnswer.docked]: questions and reviews): the field,
/// with the mic and hold-to-say, then the no and the yes with their keys;
/// after ⌘⌫ with nothing typed, the no's numbered reasons (§5.4).
/// The current card's buttons, taking no click while it's only just come
/// onto the stage, or changed by its agent a moment ago (§8).
class _ClickGuard extends StatelessWidget {
  const _ClickGuard({required this.session, required this.child});

  final FocusSession session;
  final Widget child;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: session,
    builder: (context, child) => AbsorbPointer(
      absorbing: session.arriving || session.guarded,
      child: child,
    ),
    child: child,
  );
}

class _AnswerBar extends StatefulWidget {
  const _AnswerBar({
    required this.session,
    required this.item,
    this.overStage = false,
    this.column,
    this.comments = 0,
    this.maxHeight,
  });

  final FocusSession session;
  final NeedsYouItem item;

  /// The most of the stage it takes, pinned ([column]): past it, what's
  /// above its buttons scrolls, so they stay in reach at the largest
  /// text with the on-screen keyboard up.
  final double? maxHeight;

  /// The person's comments on the file under review, which go with the
  /// answer: its line says so.
  final int comments;

  /// Pinned at the stage's foot, across it: a hairline above, and what it
  /// holds in the stage's column, as wide as the card's.
  final BoxConstraints? column;

  /// Under a file over the stage ([FocusSession.answersOverStage]): the
  /// card's own bar gives way to it meanwhile.
  final bool overStage;

  @override
  State<_AnswerBar> createState() => _AnswerBarState();
}

class _AnswerBarState extends State<_AnswerBar> {
  final _focus = FocusNode(debugLabel: 'Focus mode answer');
  final _dictation = GlobalKey();

  /// What didn't go in of the files chosen or dropped for this card.
  String? _filesNote;

  FocusSession get _session => widget.session;

  @override
  void initState() {
    super.initState();
    _session.answer.addListener(_changed);
    _session.intoField = _focus.requestFocus;
  }

  @override
  void didUpdateWidget(_AnswerBar old) {
    super.didUpdateWidget(old);
    if (old.item.key != widget.item.key) _filesNote = null;
    if (old.session != widget.session) {
      old.session.answer.removeListener(_changed);
      widget.session.answer.addListener(_changed);
    }
  }

  @override
  void dispose() {
    _followed?.removeListener(_typed);
    _session.answer.removeListener(_changed);
    if (_session.intoField == _focus.requestFocus) _session.intoField = null;
    if (identical(_session.say, _dictation.currentState)) _session.say = null;
    _focus.dispose();
    super.dispose();
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  /// The field shown, followed for when words come into it or it empties:
  /// the menu's arrows and ⇧⌘C are the field's only while it has words.
  TextEditingController? _followed;
  var _words = false;

  void _follow(TextEditingController? field) {
    if (identical(field, _followed)) return;
    _followed?.removeListener(_typed);
    _followed = field?..addListener(_typed);
    // Read as it comes, in a build: told only of what changes after.
    _words = field?.text.trim().isNotEmpty ?? false;
  }

  void _typed() {
    final words = _followed?.text.trim().isNotEmpty ?? false;
    if (words == _words) return;
    _words = words;
    _session.wordsChanged();
  }

  /// Return in the field sends what's typed: Submit, or on a card that
  /// asks for words, its yes (the words are its answer). On an
  /// empty field it does nothing, so a stray Return never approves (Q12).
  void _return() {
    final answer = _session.answer.value;
    if (answer == null) return;
    if (answer.onReply != null) {
      if (focusCanReply(answer)) unawaited(_session.reply());
      return;
    }
    final written =
        answer.wantsText && (answer.field?.text.trim().isNotEmpty ?? false);
    if (answer.typed || written) unawaited(_session.yes(byKey: true));
  }

  /// Shift-Return: a new line where the cursor is, replacing what's
  /// selected.
  void _newLine(TextEditingController field) {
    final value = field.value;
    final selection = value.selection;
    if (!selection.isValid) {
      field.value = TextEditingValue(
        text: '${value.text}\n',
        selection: TextSelection.collapsed(offset: value.text.length + 1),
      );
      return;
    }
    field.value = value.replaced(selection, '\n');
  }

  @override
  Widget build(BuildContext context) {
    final answer = _session.answer.value;
    final field = answer?.field;
    _follow(field);
    if (!widget.overStage && _session.answersOverStage) {
      return const SizedBox.shrink();
    }
    // A card that keeps its own field (or has none) and leaves only its
    // row to the stage's foot.
    final rowOnly =
        answer != null &&
        !answer.docked &&
        answer.rowDocked &&
        widget.column != null;
    if (answer == null || !rowOnly && (!answer.docked || field == null)) {
      _session.say = null;
      return const SizedBox.shrink();
    }
    if (rowOnly) {
      _session.say = null;
    } else {
      _session.intoField = _focus.requestFocus;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted) return;
        final state = _dictation.currentState;
        _session.say = state is DictationHold ? state as DictationHold : null;
      });
    }
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final session = _session;
    final workspace = session.backend.workspace.workspace;
    final who = focusWho(workspace, widget.item);
    final placeholder = answer.placeholder.isNotEmpty
        ? answer.placeholder
        : who.isEmpty
        ? 'Your answer'
        : 'Your answer to $who';
    final answerable = session.answerable;
    final touch = touchFirst(context);
    String? adding(FocusAnswer which) =>
        session.addingWords == which ? addingWords : null;
    Widget row(BuildContext context, BoxConstraints box) {
      final words = field?.text.trim().isNotEmpty ?? false;
      final typed = answer.typed;
      final yes = FocusSession.yesOf(answer);
      final legacy = answer.onReply == null;
      final line = focusDockLine(
        answer,
        words: words,
        tap: touch,
        comments: widget.comments,
      );
      final yesLabel =
          adding(FocusAnswer.yes) ??
          // Changed a moment ago: it says so, and waits (§8).
          (session.guarded
              ? 'Updated'
              : legacy && typed
              ? 'Submit'
              : answer.yes);
      // Each with its key in its tooltip: never printed beside it.
      final leading = <(Button, String?)>[
        if (answer.onResolve != null)
          (
            Button(
              filled: true,
              label: adding(FocusAnswer.resolve) ?? 'Resolve',
              semanticLabel: 'Resolve: close without deciding',
              onPressed: answerable ? () => unawaited(session.resolve()) : null,
            ),
            'Close without deciding · ⇧⌘R',
          )
        else if (answer.leading case final action?)
          (
            Button(
              filled: true,
              label: action.label,
              onPressed: answerable && !answer.busy ? action.run : null,
            ),
            null,
          ),
      ];
      final trailing = <(Button, String?)>[
        if (!(legacy && typed) && answer.no.isNotEmpty)
          (
            Button(
              filled: true,
              label: adding(FocusAnswer.no) ?? answer.no,
              onPressed: answerable && answer.onNo != null
                  ? () => unawaited(session.no())
                  : null,
            ),
            '${answer.no} · ⌘⌫',
          ),
        // A card with no yes of its own shows none.
        if (yesLabel.isNotEmpty)
          (
            Button(
              label: yesLabel,
              primary: true,
              onPressed: answerable && yes != null
                  ? () => unawaited(session.yes())
                  : null,
            ),
            '$yesLabel · ⌘↩',
          ),
      ];
      final labels = [
        for (final (button, _) in [...leading, ...trailing]) button.label,
      ];
      List<Widget> tipped(List<(Button, String?)> buttons) => [
        for (final (button, tip) in buttons)
          tip == null || touch ? button : focusTip(tip, button),
      ];
      final lineText = line == null
          ? null
          : Text(
              line,
              textAlign: TextAlign.end,
              style: type.caption.copyWith(color: palette.textMuted),
            );
      // The line beside the buttons while it fits, else above them; the
      // buttons wrap, the yes last, rather than cut a label.
      final room =
          box.maxWidth -
          _buttonsWidth(context, labels) -
          Space.m * (labels.length + 1);
      final beside =
          line == null ||
          room >= _textWidth(context, line, type.caption) + Space.m;
      final buttons = Wrap(
        spacing: Space.m,
        runSpacing: Space.xs,
        alignment: WrapAlignment.end,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: tipped(trailing),
      );
      return _ClickGuard(
        session: session,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          mainAxisSize: MainAxisSize.min,
          children: [
            if (!beside && lineText != null) ...[
              if (box.hasBoundedHeight)
                Flexible(child: SingleChildScrollView(child: lineText))
              else
                lineText,
              const SizedBox(height: Space.xs),
            ],
            Row(
              crossAxisAlignment: CrossAxisAlignment.center,
              children: [
                ...tipped(leading),
                if (leading.isNotEmpty) const SizedBox(width: Space.m),
                Expanded(
                  child: beside && lineText != null
                      ? Padding(
                          padding: const EdgeInsets.only(right: Space.m),
                          child: lineText,
                        )
                      : const SizedBox.shrink(),
                ),
                Flexible(flex: 0, child: buttons),
              ],
            ),
          ],
        ),
      );
    }

    // The pressAgain line, then the row, under the card's own field.
    Widget pinned(Widget dock) {
      final column = widget.column;
      if (column == null) {
        return Padding(
          padding: const EdgeInsets.only(top: Space.l),
          child: dock,
        );
      }
      return _pinned(
        context,
        key: const ValueKey('focus-dock'),
        column: column,
        maxHeight: widget.maxHeight,
        child: dock,
      );
    }

    Widget pressAgain() => Padding(
      padding: const EdgeInsets.only(bottom: Space.xs),
      child: Text(
        'Press ⌘↩ again to run',
        style: type.caption.copyWith(color: palette.signal),
      ),
    );

    if (rowOnly) {
      return pinned(
        Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          mainAxisSize: MainAxisSize.min,
          children: [
            if (session.pressAgain) pressAgain(),
            LayoutBuilder(builder: row),
          ],
        ),
      );
    }
    final typing = field!;
    Widget replyPill() => ListenableBuilder(
      listenable: typing,
      builder: (context, _) {
        final reply = answer.onReply;
        final can = answerable && reply != null && focusCanReply(answer);
        return Padding(
          padding: const EdgeInsets.only(left: Space.xs),
          child: focusTip(
            'Reply · ↩',
            Button(
              label: adding(FocusAnswer.reply) ?? 'Reply',
              semanticLabel: touch ? 'Reply' : 'Reply, Return',
              onPressed: can ? () => unawaited(session.reply()) : null,
            ),
          ),
        );
      },
    );

    // Files to go with the answer, as the card in its conversation takes
    // them (#511; Zucchero's row 666): the paperclip beside the field, and
    // on a Mac what's dropped or pasted while the field has the keys. They
    // show on the card, under its words; here only what didn't go in.
    final files = answer.filesKey;
    void noted(String? note) {
      if (mounted) setState(() => _filesNote = note);
    }

    final filesOpen = answerable && !answer.busy;
    Widget dictation = Dictation(
      key: _dictation,
      controller: typing,
      focusNode: _focus,
      keep: DictationFor(
        'focus/${widget.item.key}',
        who.isEmpty ? 'Your answer' : 'Your answer to $who',
      ),
      child: CallbackShortcuts(
        bindings: {
          const SingleActivator(LogicalKeyboardKey.enter): _return,
          const SingleActivator(LogicalKeyboardKey.numpadEnter): _return,
          // A new line, typed here: the field's action is Send.
          const SingleActivator(LogicalKeyboardKey.enter, shift: true): () =>
              _newLine(typing),
        },
        child: TextField(
          controller: typing,
          focusNode: _focus,
          placeholder: placeholder,
          minLines: 1,
          maxLines: 6,
          // Return sends through the text input too: an iPad's text view
          // can keep Return from Flutter's keys (Zucchero's row 730), and
          // a software keyboard's Return reads Send, as Return does here.
          textInputAction: TextInputAction.send,
          onSubmitted: (_) => _return(),
          semanticsLabel: placeholder,
        ),
      ),
    );
    if (files != null) {
      dictation = CardFileDrop(
        card: files,
        label: who.isEmpty ? 'your answer' : 'your answer to $who',
        enabled: filesOpen,
        onNote: noted,
        child: dictation,
      );
    }
    final above = <Widget>[
      Row(
        crossAxisAlignment: CrossAxisAlignment.end,
        children: [
          Expanded(child: dictation),
          if (answer.onReply != null) replyPill(),
          if (files != null) ...[
            const SizedBox(width: Space.xs),
            CardAttachButton(card: files, enabled: filesOpen, onNote: noted),
          ],
        ],
      ),
      if (files != null && _filesNote != null) ...[
        const SizedBox(height: Space.xs),
        Text(_filesNote!, style: type.caption.copyWith(color: palette.danger)),
      ],
      // The card's own word on its answer ("Not sent yet…").
      if (answer.status case final status? when status.isNotEmpty) ...[
        const SizedBox(height: Space.xs),
        Text(
          status,
          style: TypeScale.of(context).caption
              .copyWith(color: Palette.of(context).textMuted),
        ),
      ],
      if (session.pressAgain) ...[
        const SizedBox(height: Space.xs),
        Text(
          'Press ⌘↩ again to run',
          style: TypeScale.of(context).caption
              .copyWith(color: Palette.of(context).signal),
        ),
      ],
      const SizedBox(height: Space.s),
    ];
    // As the words change: the line, and the yes taking them or not.
    final buttons = ListenableBuilder(
      listenable: typing,
      builder: (context, _) => LayoutBuilder(builder: row),
    );
    final dock = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: widget.maxHeight == null || widget.column == null
          ? [...above, buttons]
          : [
              // Held to its share of the stage: the field and what's said
              // under it scroll, the buttons keep their place.
              Flexible(
                flex: 3,
                child: SingleChildScrollView(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    mainAxisSize: MainAxisSize.min,
                    children: above,
                  ),
                ),
              ),
              Flexible(flex: 2, child: buttons),
            ],
    );
    return pinned(dock);
  }
}

/// The line in a dock's row: what pressing does now, for [answer] with
/// [words] in its field; [tap] where there's no Return to press; else
/// that the person's [comments] on a file under review go too. Null when
/// the buttons say it all.
String? focusDockLine(
  CardAnswer answer, {
  required bool words,
  required bool tap,
  int comments = 0,
}) {
  if (answer.line case final line?) return line;
  if (answer.onReply == null) return null;
  if (words && !answer.wordsTakeYes) return wordsCantGoLine(answer.yes);
  if (words && !answer.wantsText) {
    return wordsGoLine(answer.yes, answer.no, tap: tap);
  }
  if (!words && answer.talkedWith.isNotEmpty && !answer.wantsText) {
    return agreesLine(answer.yes, answer.talkedWith);
  }
  if (comments > 0) return commentsGoLine(comments);
  return null;
}

/// The receipt of an accepted answer at the stage's foot, for two seconds:
/// "Approved · June". An answer its Claktory holds keeps it until it goes,
/// with Undo (⌘Z).
class _Receipt extends StatelessWidget {
  const _Receipt({required this.session});

  final FocusSession session;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final receipt = session.receipt;
    final undoes = session.receiptUndoes;
    final touch = touchFirst(context);
    final undo = Button(
      label: 'Undo',
      onPressed: () => unawaited(session.undo()),
    );
    return AnimatedSwitcher(
      duration: Motion.fast,
      child: receipt == null
          ? const SizedBox(key: ValueKey('none'), height: Space.xl)
          : ConstrainedBox(
              key: ValueKey((receipt, undoes)),
              constraints: const BoxConstraints(minHeight: Space.xl),
              child: Center(
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Flexible(
                      child: Semantics(
                        liveRegion: true,
                        child: Text(
                          receipt,
                          semanticsLabel: undoes
                              ? '$receipt. You can undo this for a few '
                                    'seconds.'
                              : null,
                          style: TypeScale.of(context).caption
                              .copyWith(color: palette.textMuted),
                        ),
                      ),
                    ),
                    if (undoes) ...[
                      const SizedBox(width: Space.s),
                      touch ? undo : focusTip('Undo · ⌘Z', undo),
                    ],
                  ],
                ),
              ),
            ),
    );
  }
}

/// Whose answers the person's replies wait for, under "Nothing needs
/// you.": "Waiting for Mista and June to answer.", the first two by name
/// past three ("Mista, June and 2 others"); null with none.
String? focusWaitingFor(Workspace workspace) {
  final names = <String>[];
  for (final item in repliedNeedsYouItems(workspace)) {
    final agent = workspace.agents
        .where((agent) => agent.id == item.agentId)
        .firstOrNull;
    if (agent != null && !names.contains(agent.name)) names.add(agent.name);
  }
  if (names.isEmpty) return null;
  final who = switch (names) {
    [final one] => one,
    [final one, final two] => '$one and $two',
    [final one, final two, final three] => '$one, $two and $three',
    _ => '${names[0]}, ${names[1]} and ${names.length - 2} others',
  };
  return 'Waiting for $who to answer.';
}

/// Nothing left (§4.2): "Nothing needs you.", what the person did this
/// sitting, the agents at work now, and Done, on every device. Only
/// other Claktories waiting: "Nothing needs you on Studio.", with theirs
/// to go to. It never leaves by itself, so the last outcome is seen.
class _NothingLeft extends StatelessWidget {
  const _NothingLeft({required this.session, required this.leave});

  final FocusSession session;
  final VoidCallback leave;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final workspace = session.backend.workspace.workspace;
    final working = [
      for (final agent in workspace.agents)
        if (agent.status == AgentStatus.AGENT_STATUS_WORKING) agent,
    ];
    final answered = session.answered;
    final minutes = DateTime.now().difference(session.startedAt).inMinutes;
    final claktories = ClaktoriesScope.of(context);
    final others =
        claktories != null && otherClaktoriesWaiting(claktories).isNotEmpty;
    return Center(
      child: Padding(
        padding: const EdgeInsets.all(Space.xl),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(
              others
                  ? 'Nothing needs you on '
                        '${claktoryNameInText(session.backend)}.'
                  : 'Nothing needs you.',
              textAlign: TextAlign.center,
              style: type.title.copyWith(color: palette.textMuted),
            ),
            if (others) ...[
              const SizedBox(height: Space.l),
              const _OtherClaktories(centered: true),
            ],
            if (focusWaitingFor(workspace) case final waiting?) ...[
              const SizedBox(height: Space.s),
              Text(
                waiting,
                textAlign: TextAlign.center,
                style: type.body.copyWith(color: palette.textMuted),
              ),
            ],
            if (answered > 0) ...[
              const SizedBox(height: Space.s),
              Text(
                'You answered $answered in '
                '${minutes < 1 ? 'under a minute' : '$minutes min'}.',
                textAlign: TextAlign.center,
                style: type.caption.copyWith(color: palette.textFaint),
              ),
            ],
            if (working.isNotEmpty) ...[
              const SizedBox(height: Space.l),
              Wrap(
                spacing: Space.s,
                runSpacing: Space.s,
                alignment: WrapAlignment.center,
                children: [
                  for (final agent in working)
                    Semantics(
                      label: agent.name,
                      child: AgentCharacter(agent: agent, size: 24, live: true),
                    ),
                ],
              ),
            ],
            const SizedBox(height: Space.xl),
            Button(label: 'Done', primary: true, onPressed: leave),
          ],
        ),
      ),
    );
  }
}

/// Context (§4.3): the card's conversation, an agent's, a chat's or a
/// pipe's, live, ending at the card, which shows as a line since the stage
/// shows it whole; with the agent's own message box at its foot, for what
/// isn't an answer to the card. It's watched without selecting it
/// (WatchTranscript, §9.8), so moving through the queue changes nothing
/// on the person's other devices. A system item says what waits on it.
/// The header of [FocusContext] beside the stage: as tall as the stage's,
/// its divider running on from the stage's, with the conversation's glyph
/// and "Conversation" (no Close: the stage's Conversation toggle hides it).
/// Where the window draws its caption buttons, it keeps clear of them, the
/// rest of it dragging the window as the stage's header does.
class FocusContextHeader extends StatelessWidget {
  const FocusContextHeader({super.key, required this.session});

  final FocusSession session;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final item = session.current;
    final agent = item?.kind == NeedsYouKind.entry
        ? session.backend.workspace.workspace.agents
              .where((agent) => agent.id == item!.agentId)
              .firstOrNull
        : null;
    return WindowDrag(
      child: Container(
        constraints: const BoxConstraints(minHeight: titleBarHeight + Space.l),
        padding: const EdgeInsets.fromLTRB(Space.xl, Space.s, Space.m, Space.s),
        decoration: BoxDecoration(
          border: Border(bottom: BorderSide(color: palette.hairline)),
        ),
        child: CaptionGap(
          child: Row(
            children: [
              SizedBox(
                width: 14,
                child: Center(
                  child: agent != null
                      ? AgentCharacter(agent: agent, size: 14)
                      : ExtensionGlyph(
                          icon: 'message-square-text',
                          name: '',
                          color: palette.textMuted,
                          size: 14,
                        ),
                ),
              ),
              const SizedBox(width: Space.s),
              Expanded(
                child: Semantics(
                  header: true,
                  child: Text(
                    'Conversation',
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyles.label.copyWith(color: palette.text),
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class FocusContext extends StatefulWidget {
  const FocusContext({super.key, required this.session});

  final FocusSession session;

  @override
  State<FocusContext> createState() => _FocusContextState();
}

/// What [item]'s Context watches; null for a system item.
WatchTranscript? focusWatchOf(NeedsYouItem item) => switch (item.kind) {
  NeedsYouKind.entry => WatchTranscript(agentId: item.agentId),
  NeedsYouKind.chat => WatchTranscript(chatId: item.chatId),
  NeedsYouKind.pipeHeld ||
  NeedsYouKind.pipeUnanswered => WatchTranscript(pipeId: item.pipeId),
  _ => null,
};

class _FocusContextState extends State<FocusContext> {
  WatchTranscript? _watching;
  final _follow = ValueNotifier(0);
  final _marker = ValueNotifier<List<TimelineItem>>(const []);

  FocusSession get _session => widget.session;

  @override
  void initState() {
    super.initState();
    _session.addListener(_changed);
    _changed();
  }

  @override
  void didUpdateWidget(FocusContext old) {
    super.didUpdateWidget(old);
    if (old.session != widget.session) {
      old.session.removeListener(_changed);
      widget.session.addListener(_changed);
      _changed();
    }
  }

  @override
  void dispose() {
    _session.removeListener(_changed);
    if (_watching != null) fireAndLog(_session.backend.watchTranscript(null));
    _follow.dispose();
    _marker.dispose();
    super.dispose();
  }

  /// The card changed: watch its conversation, if that's another.
  void _changed() {
    final item = _session.current;
    final watch = item == null ? null : focusWatchOf(item);
    if (watch == _watching) return;
    _watching = watch;
    if (watch != null) fireAndLog(_session.backend.watchTranscript(watch));
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final session = _session;
    final backend = session.backend;
    return ListenableBuilder(
      listenable: Listenable.merge([
        session,
        backend.watchedTranscript,
        backend.watchedPipe,
      ]),
      builder: (context, _) {
        final item = session.current;
        if (item == null) return const SizedBox.shrink();
        final workspace = backend.workspace.workspace;
        Widget line(String text) => Padding(
          padding: const EdgeInsets.all(Space.xl),
          child: Text(
            text,
            style: type.label.copyWith(color: palette.textMuted),
          ),
        );
        switch (item.kind) {
          case NeedsYouKind.entry || NeedsYouKind.chat:
            final id = item.kind == NeedsYouKind.chat
                ? item.chatId
                : item.agentId;
            final transcript = backend.watchedTranscript;
            if (transcript.agentId != id) {
              return line('Loading the conversation…');
            }
            return _conversation(context, item, workspace);
          case NeedsYouKind.pipeHeld || NeedsYouKind.pipeUnanswered:
            final pipe = workspace.pipes
                .where((pipe) => pipe.id == item.pipeId)
                .firstOrNull;
            final chat = backend.watchedPipe;
            if (pipe == null || chat.pipeId != item.pipeId) {
              return line('Loading the conversation…');
            }
            return _pipe(context, item, pipe, chat);
          default:
            // No conversation: what waits on it.
            return line(needsYouWords(backend, workspace, item).what);
        }
      },
    );
  }

  /// "▸ This request", where the request is in its conversation.
  Widget _thisCard(BuildContext context) {
    final type = TypeScale.of(context);
    return Padding(
      padding: const EdgeInsets.symmetric(
        horizontal: Space.xl,
        vertical: Space.s,
      ),
      child: Text(
        '▸ This request',
        style: type.caption.copyWith(color: Palette.of(context).signal),
      ),
    );
  }

  Widget _conversation(
    BuildContext context,
    NeedsYouItem item,
    Workspace workspace,
  ) {
    final backend = _session.backend;
    final transcript = backend.watchedTranscript;
    final chat = item.kind == NeedsYouKind.chat
        ? workspace.chats.where((chat) => chat.id == item.chatId).firstOrNull
        : null;
    final agent = item.kind == NeedsYouKind.entry
        ? workspace.agents
              .where((agent) => agent.id == item.agentId)
              .firstOrNull
        : null;
    final card = _session.entries.entryOf(item);
    final at = card?.timestampMs.toInt() ?? 0;
    final marker = [
      if (at > 0)
        TimelineItem(
          key: 'focus-card/${item.key}',
          timestampMs: at,
          build: _thisCard,
        ),
    ];
    if (_marker.value.length != marker.length ||
        (marker.isNotEmpty && _marker.value.first.key != marker.first.key)) {
      _marker.value = marker;
    }
    final working = agent != null
        ? atWork(agent)
        : chat?.status == AgentStatus.AGENT_STATUS_WORKING;
    Widget view = TranscriptView(
      key: ValueKey('focus-context/${transcript.agentId}/${transcript.loads}'),
      transcript: transcript,
      working: working,
      follow: _follow,
      queued: backend.watchedQueued,
      agentId: transcript.agentId,
      extras: _marker,
      hidden: (entry) => entry.seq.toInt() == item.seq,
    );
    // Its bubbles in the agent's color and the others' in theirs, as its
    // own conversation draws them, so it reads as that conversation; a
    // chat's in the chat's.
    final agents = workspace.agents;
    view = AgentTints(
      own: agent != null ? agentColor(agent.color) : chatColor,
      byId: agent == null
          ? const {}
          : {for (final other in agents) other.id: agentColor(other.color)},
      agents: agent == null
          ? const {}
          : {for (final other in agents) other.id: identityOf(other)},
      child: view,
    );
    if (chat != null) view = ChatScope(chatId: chat.id, child: view);
    final MessageTarget? target = agent != null
        ? AgentMessageTarget(agent, backend)
        : chat != null
        ? ChatMessageTarget(chat, backend)
        : null;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Expanded(child: view),
        if (target != null)
          MessageBox(
            key: ValueKey('focus-box/${target.key}'),
            target: target,
            onSent: () => _follow.value++,
            autofocus: false,
          ),
      ],
    );
  }

  Widget _pipe(
    BuildContext context,
    NeedsYouItem item,
    Pipe pipe,
    PipeChat chat,
  ) {
    final messages = chat.messages;
    return ListView(
      reverse: true,
      padding: const EdgeInsets.all(Space.l),
      children: [
        for (final message in messages.reversed)
          if (message.seq.toInt() == item.seq)
            _thisCard(context)
          else
            Padding(
              padding: const EdgeInsets.only(bottom: Space.m),
              child: PipeMessageView(
                key: ValueKey('focus-pipe/${message.seq}'),
                pipe: pipe,
                message: message,
              ),
            ),
      ],
    );
  }
}

/// Whether a text field has the keys, or a recording is on: the bare
/// letters are off, and so are the commands whose keys mean something in
/// a field (⌘⌫, ⌥⌘↑/↓, ⌘⇧C; §6.3 rule 3).
bool get focusFieldHasKeys {
  if (activeVoice.value != null) return true;
  final focused = FocusManager.instance.primaryFocus?.context;
  if (focused == null) return false;
  return focused.widget is EditableText ||
      focused.findAncestorWidgetOfExactType<EditableText>() != null;
}

/// A field has the keys and words in it to move through (or is being
/// spoken into): the arrows and ⇧⌘C are its, not focus mode's.
bool get focusFieldHasWords {
  if (activeVoice.value != null) return true;
  final field = _focusedField();
  return field != null && field.controller.text.trim().isNotEmpty;
}

/// A field other than [answer]'s own has the keys (a comment being
/// written, the queue's or the file's find): ⌘⌫ is that field's, empty or
/// not, never the card's no.
bool focusOtherFieldHasKeys(CardAnswer? answer) {
  final field = _focusedField();
  return field != null && !identical(field.controller, answer?.field);
}

EditableText? _focusedField() {
  final focused = FocusManager.instance.primaryFocus?.context;
  if (focused == null) return null;
  return focused.widget is EditableText
      ? focused.widget as EditableText
      : focused.findAncestorWidgetOfExactType<EditableText>();
}

/// One of focus mode's commands, for a native menu (the iPad's
/// CommandMenu): its id, its title as the menu shows it, its keys, and
/// what it does; [run] null while it can't (§6.3).
@immutable
class FocusCommand {
  const FocusCommand({
    required this.id,
    required this.title,
    required this.activator,
    required this.run,
  });

  /// 'focus.toggle', 'focus.yes', 'focus.no', 'focus.next',
  /// 'focus.previous', 'focus.context', 'focus.go'.
  final String id;

  /// "Approve", "Dismiss", "Next Card"…: the card's own words for its yes
  /// and no.
  final String title;
  final SingleActivator activator;
  final VoidCallback? run;
}

/// Focus mode's commands with modifiers (§6.3 rule 1), for a native menu,
/// as they stand now: call again when [session] or the field's keys
/// ([focusFieldHasKeys]) change. The bare letters are never here; they're
/// [FocusKeys]'.
List<FocusCommand> focusCommands(
  BuildContext context,
  FocusSession session, {
  required VoidCallback leave,
}) {
  final answer = session.answer.value;
  final field = focusFieldHasKeys;
  final item = session.current;
  final answerable = session.keysAnswerable && answer != null;
  // On from a card no longer waiting leads to nothing left, if nothing
  // else waits.
  final onward =
      session.waiting.isNotEmpty ||
      item != null && !session.isWaiting(item.key);
  // ⌥⌘↑ ⌥⌘↓ and ⇧⌘C stand down only while the field has the keys and
  // words to move through; an empty one (just replied from) lets them go.
  final typing = focusFieldHasWords;
  return [
    FocusCommand(
      id: 'focus.toggle',
      title: 'Leave Focus Mode',
      activator: focusModeKey,
      run: leave,
    ),
    FocusCommand(
      id: 'focus.yes',
      title: answer == null || answer.yes.isEmpty
          ? 'Approve'
          : answer.typed && answer.onReply == null
          ? 'Submit'
          : answer.yes,
      activator: const SingleActivator(LogicalKeyboardKey.enter, meta: true),
      run: session.keptYes
          ? () => unawaited(session.doneKept())
          : answerable && FocusSession.yesOf(answer) != null
          ? () => unawaited(session.yes(byKey: true))
          : null,
    ),
    FocusCommand(
      id: 'focus.reply',
      title: 'Reply',
      activator: focusReplyKey,
      run: answerable && answer.onReply != null && focusCanReply(answer)
          ? () => unawaited(session.reply())
          : null,
    ),
    FocusCommand(
      id: 'focus.resolve',
      title: 'Resolve',
      activator: focusResolveKey,
      run: answerable && answer.onResolve != null
          ? () => unawaited(session.resolve())
          : null,
    ),
    FocusCommand(
      id: 'focus.no',
      title: answer == null || answer.no.isEmpty ? 'Dismiss' : answer.no,
      activator: const SingleActivator(
        LogicalKeyboardKey.backspace,
        meta: true,
      ),
      run: answerable && answer.onNo != null && !field
          ? () => unawaited(session.no())
          : null,
    ),
    FocusCommand(
      id: 'focus.next',
      title: 'Next Request',
      activator: const SingleActivator(
        LogicalKeyboardKey.arrowDown,
        meta: true,
        alt: true,
      ),
      run: onward && !typing ? session.next : null,
    ),
    FocusCommand(
      id: 'focus.previous',
      title: 'Previous Request',
      activator: const SingleActivator(
        LogicalKeyboardKey.arrowUp,
        meta: true,
        alt: true,
      ),
      run: onward && !typing ? session.previous : null,
    ),
    FocusCommand(
      id: 'focus.context',
      title: session.conversationOpen
          ? 'Hide Conversation'
          : 'Show Conversation',
      activator: focusConversationKey,
      run: typing || !session.hasConversation
          ? null
          : session.toggleConversationOpen,
    ),
    FocusCommand(
      id: 'focus.list',
      title: session.listShown ? 'Hide List' : 'Show List',
      activator: focusListKey,
      run: session.toggleList,
    ),
    FocusCommand(
      id: 'focus.go',
      title: 'Go to Conversation',
      activator: const SingleActivator(
        LogicalKeyboardKey.keyG,
        meta: true,
        shift: true,
      ),
      run: item == null || item.kind == NeedsYouKind.signIn
          ? null
          : () => leaveFocusModeForConversation(context, item),
    ),
  ];
}

/// ⌘Z: Undo, while the receipt offers it and no field has the keys.
const focusUndoKey = SingleActivator(LogicalKeyboardKey.keyZ, meta: true);

/// ⌘R: Reply, from anywhere in focus mode, as in Mail.
const focusReplyKey = SingleActivator(LogicalKeyboardKey.keyR, meta: true);

/// ⌃⌘S: the list's toggle, as a Mac app's sidebar.
const focusListKey = SingleActivator(
  LogicalKeyboardKey.keyS,
  meta: true,
  control: true,
);

/// ⇧⌘C: the conversation's toggle, while the field has no words to
/// select through ([focusFieldHasWords]).
const focusConversationKey = SingleActivator(
  LogicalKeyboardKey.keyC,
  meta: true,
  shift: true,
);

/// ⇧⌘R: Resolve.
const focusResolveKey = SingleActivator(
  LogicalKeyboardKey.keyR,
  meta: true,
  shift: true,
);

/// Whether [answer]'s field has words or files to reply with.
bool focusCanReply(CardAnswer answer) =>
    (answer.field?.text.trim().isNotEmpty ?? false) || answer.typed;

/// How long ⌘↩ or ⌘⌫ is held before it records instead (§5.2).
const focusHoldToSay = Duration(milliseconds: 300);

/// Focus mode's keys (§5.1) over [child]: the letters only while no field
/// has the keys, Esc the innermost thing first. ⌘↩ and ⌘⌫ answer the card
/// on the stage; held, they record into its field instead.
class FocusKeys extends StatefulWidget {
  const FocusKeys({
    super.key,
    required this.session,
    required this.leave,
    required this.child,
    this.nativeIds = const {},
    this.onList,
  });

  final FocusSession session;
  final VoidCallback leave;
  final Widget child;

  /// What ⌃⌘S does: shows or hides the list as this device keeps it, unless
  /// the platform has a list of its own (the iPad's popover).
  final VoidCallback? onList;

  /// Commands a native menu binds itself ([focusCommands]' ids): left
  /// unbound here, so a key never runs twice.
  final Set<String> nativeIds;

  @override
  State<FocusKeys> createState() => _FocusKeysState();
}

class _FocusKeysState extends State<FocusKeys> {
  /// ⌘↩ or ⌘⌫ down, not yet let go: which, and the timer that makes it a
  /// hold.
  LogicalKeyboardKey? _down;
  Timer? _holdTimer;

  /// Held past [focusHoldToSay]: recording into this field.
  DictationHold? _saying;

  FocusSession get _session => widget.session;

  @override
  void initState() {
    super.initState();
    FocusManager.instance.addListener(_focusMoved);
  }

  @override
  void dispose() {
    FocusManager.instance.removeListener(_focusMoved);
    _holdTimer?.cancel();
    _focus.dispose();
    super.dispose();
  }

  /// The keys fell out of focus mode to the window (the field that had
  /// them went with its card): they come back here, so its keys still
  /// work without a click first.
  void _focusMoved() {
    bool out(FocusNode? primary) =>
        primary == null || _focus.ancestors.contains(primary);
    if (!out(FocusManager.instance.primaryFocus)) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && out(FocusManager.instance.primaryFocus)) {
        _focus.requestFocus();
      }
    });
  }

  static bool _isYes(LogicalKeyboardKey key) =>
      key == LogicalKeyboardKey.enter || key == LogicalKeyboardKey.numpadEnter;

  KeyEventResult _key(FocusNode node, KeyEvent event) {
    final key = event.logicalKey;
    final yes = _isYes(key);
    final no = key == LogicalKeyboardKey.backspace;
    if (!yes && !no) return KeyEventResult.ignored;
    if (event is KeyUpEvent) {
      if (key != _down) return KeyEventResult.ignored;
      _down = null;
      _holdTimer?.cancel();
      if (_saying case final say?) {
        _saying = null;
        say.holdEnd();
      } else {
        unawaited(yes ? _session.yes(byKey: true) : _session.no());
      }
      return KeyEventResult.handled;
    }
    if (event is KeyRepeatEvent) {
      return key == _down ? KeyEventResult.handled : KeyEventResult.ignored;
    }
    final keyboard = HardwareKeyboard.instance;
    if (!keyboard.isMetaPressed ||
        keyboard.isShiftPressed ||
        keyboard.isAltPressed ||
        keyboard.isControlPressed) {
      return KeyEventResult.ignored;
    }
    if (widget.nativeIds.contains(yes ? 'focus.yes' : 'focus.no')) {
      return KeyEventResult.ignored;
    }
    // In a field with words, ⌘⌫ deletes to the line's start, as everywhere
    // on a Mac; in the answer's own field, empty, it has nothing to delete,
    // so it's the no. Any other field keeps it, empty too.
    if (no &&
        (focusFieldHasWords || focusOtherFieldHasKeys(_session.answer.value))) {
      return KeyEventResult.ignored;
    }
    if (!_session.keysAnswerable && !(yes && _session.keptYes)) {
      return KeyEventResult.handled;
    }
    _down = key;
    _holdTimer?.cancel();
    final say = _session.say;
    if (say != null) {
      _holdTimer = Timer(focusHoldToSay, () {
        if (!mounted || _down != key) return;
        _saying = say;
        unawaited(say.holdStart());
      });
    }
    return KeyEventResult.handled;
  }

  void _escape() {
    if (_session.closeOver()) {
      _focus.requestFocus();
    } else if (_session.finding) {
      // The queue's find, cleared and gone; the next Esc leaves.
      _session.finding = false;
      _focus.requestFocus();
    } else if (focusFieldHasKeys) {
      // Out of the field; what's typed stays.
      FocusManager.instance.primaryFocus?.unfocus();
      _focus.requestFocus();
    } else {
      widget.leave();
    }
  }

  final _focus = FocusNode(debugLabel: 'Focus mode');

  /// 1–9: on a card with choices, that choice ([FocusSession.pick]).
  void _digit(int index) => unawaited(_session.pick(index, byKey: true));

  @override
  Widget build(BuildContext context) {
    final session = _session;
    void go() {
      final item = session.current;
      if (item == null) return;
      leaveFocusModeForConversation(context, item);
    }

    const digits = [
      LogicalKeyboardKey.digit1,
      LogicalKeyboardKey.digit2,
      LogicalKeyboardKey.digit3,
      LogicalKeyboardKey.digit4,
      LogicalKeyboardKey.digit5,
      LogicalKeyboardKey.digit6,
      LogicalKeyboardKey.digit7,
      LogicalKeyboardKey.digit8,
      LogicalKeyboardKey.digit9,
    ];
    return Listener(
      onPointerDown: (_) => session.rearm(),
      child: Focus(
        onKeyEvent: _key,
        child: CallbackShortcuts(
          bindings: {
            // ⌘⇧N is FocusModeLayer's, wherever the keys are.
            const SingleActivator(LogicalKeyboardKey.escape): _escape,
            // The queue's find.
            const SingleActivator(LogicalKeyboardKey.keyF, meta: true): () {
              session.finding = true;
              session.findFocus.requestFocus();
            },
            focusReplyKey: () {
              if (session.keysAnswerable) unawaited(session.reply());
            },
            focusListKey: widget.onList ?? session.toggleList,
            focusConversationKey: () {
              if (!focusFieldHasWords) session.toggleConversationOpen();
            },
            focusResolveKey: () {
              if (session.keysAnswerable) unawaited(session.resolve());
            },
            // A field's own ⌘Z undoes its typing.
            focusUndoKey: () {
              if (!focusFieldHasKeys) unawaited(session.undo());
            },
            const SingleActivator(
              LogicalKeyboardKey.arrowDown,
              meta: true,
              alt: true,
            ): session.next,
            const SingleActivator(
              LogicalKeyboardKey.arrowUp,
              meta: true,
              alt: true,
            ): session.previous,
            const SingleActivator(
              LogicalKeyboardKey.keyG,
              meta: true,
              shift: true,
            ): go,
          },
          child: ViewerKeys(
            bindings: {
              const SingleActivator(LogicalKeyboardKey.keyJ): session.next,
              const SingleActivator(LogicalKeyboardKey.arrowDown): session.next,
              const SingleActivator(LogicalKeyboardKey.keyK): session.previous,
              const SingleActivator(LogicalKeyboardKey.arrowUp):
                  session.previous,
              const SingleActivator(LogicalKeyboardKey.keyC):
                  session.toggleConversationOpen,
              const SingleActivator(LogicalKeyboardKey.keyG): go,
              const SingleActivator(LogicalKeyboardKey.keyR): () =>
                  session.intoField?.call(),
              for (final (index, digit) in digits.indexed)
                SingleActivator(digit): () => _digit(index),
            },
            child: Focus(
              focusNode: _focus,
              autofocus: true,
              child: widget.child,
            ),
          ),
        ),
      ),
    );
  }
}

/// Which of a card's answers was pressed.
enum FocusAnswer { yes, no, reply, resolve }

/// [answer] keeps a yes of its own to press once its card stops waiting
/// (an Execute run's Done). Never one that runs a command
/// ([CardAnswer.pressTwice]): while its Claktory holds the Execute for
/// Undo the card still asks, and its Execute isn't the foot's to press.
bool focusKeptYes(CardAnswer? answer) =>
    answer != null &&
    answer.keep &&
    !answer.pressTwice &&
    answer.yes.isNotEmpty &&
    answer.onYes != null;
