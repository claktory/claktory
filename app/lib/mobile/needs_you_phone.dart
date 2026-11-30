// Needs you's cards one a screen (#514, Formaggio's spec §7). On an
// iPhone, one request the person tapped in the list, alone
// ([PhoneNeedsYou.only]; #599, needs-you-cards.md §4.5), which goes back
// to the list once answered: a phone has no focus mode (#606, Matt). Who
// asks is a row that pushes the card's conversation, and the answer is
// pinned at the foot, over the keyboard, its yes under the thumb. On a
// narrow iPad (Slide Over, ⅓ Split View), focus mode's sitting, every card
// in turn (ipad/focus.dart): its title says where the card is among those
// waiting ("3 of 7") and opens the queue as a sheet, ˄ ˅ move between
// cards, as Mail's do between messages, and after an answer Claktory
// accepted, the next card comes by itself. Both run on the shared
// FocusSession (needs_you_focus.dart): only the layout is a phone's.
import 'dart:async';

import 'package:flutter/services.dart' show LogicalKeyboardKey;
import 'package:flutter/widgets.dart';

import '../card_answer.dart' show AnswerDock, CardAction, CardAnswer, UnderHead;
import '../card_files.dart' show CardAttachButton;
import '../command_card.dart' show CommandRunsShown;
import '../characters/character.dart';
import '../controls.dart';
import '../dictation.dart' show Dictation, DictationFor, addingWords;
import '../identity.dart';
import '../backend.dart' show fireAndLog;
import '../account_join.dart' show joinOpenLine;
import '../account_page_approval.dart' show pageRequestLine;
import '../inbox.dart'
    show
        NeedsYouCard,
        NeedsYouItem,
        NeedsYouKind,
        needsYouActionLabel,
        needsYouWho,
        needsYouWords,
        signInAccount,
        waitedADay;
import '../needs_you_focus.dart';
import '../needs_you_history.dart' show NeedsYouHistoryList, NeedsYouTabs;
import '../pipes.dart' show PortalGlyph, pipePeerClaktory;
import '../protocol/factory/v1/factory.pb.dart';
import '../recovery_key.dart' show SaveRecoveryKeyForm;
import '../scope.dart';
import '../secrets.dart' show UnlockSecretsForm;
import '../usage.dart' show formatAge;
import 'device.dart' show Idiom, deviceCapabilities;
import 'drawer.dart' show largeText;
import '../name_role_line.dart';
import 'haptics.dart';
import 'header.dart';
import 'metrics.dart';
import 'navigation.dart';
import 'presentation.dart' show SheetAction, showActions, showPanel;

/// The thumb row's height: the yes and the no, a finger's height and more.
const phoneThumbRow = 50.0;

/// The answer pinned at the foot (tests find its buttons by it).
const phoneThumbDockKey = Key('needs-you-thumb-dock');

/// What shows in the answer's place once it's replied to.
const phoneWaitingFootKey = Key('needs-you-waiting-foot');

/// How long an answered request tapped in the list stays, its receipt
/// showing, before the list comes back.
const phoneAnsweredFor = Duration(milliseconds: 600);

/// Needs you on a phone: the sitting's cards, one a screen.
class PhoneNeedsYou extends StatefulWidget {
  const PhoneNeedsYou({
    super.key,
    this.session,
    this.onClose,
    this.reviewBody,
    this.onContext,
    this.only,
  });

  /// One request alone, by its key, tapped in the list: titled with who
  /// asks, with no place among the rest nor ˄ ˅, and closed once its
  /// answer is accepted (after [phoneAnsweredFor], its receipt showing),
  /// or when it's gone: an iPhone's. Null: a narrow iPad's focus mode,
  /// every card in turn.
  final String? only;

  /// The sitting to show (an iPad's focus mode, kept above a resize, or a
  /// test's); else one of its own, for as long as the screen is up.
  final FocusSession? session;

  /// What Back does: leaves focus mode on an iPad; else the page closes.
  final VoidCallback? onClose;

  /// What a tap on who asks opens: the iPad's own Context, beside; else
  /// the card's conversation pushed over the card (§7.6).
  final VoidCallback? onContext;

  /// A review the platform shows itself (the iPad's documents, with
  /// Pencil), as [FocusStage.reviewBody]; null for the card's own Review.
  final FocusReviewBody? Function(
    BuildContext context,
    NeedsYouItem item,
    Entry card,
  )?
  reviewBody;

  @override
  State<PhoneNeedsYou> createState() => _PhoneNeedsYouState();
}

class _PhoneNeedsYouState extends State<PhoneNeedsYou> {
  FocusSession? _own;
  String? _receipt;

  FocusSession get _session => widget.session ?? _own!;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (widget.session != null) return;
    final backend = AppScope.of(context);
    if (_own?.backend == backend) return;
    _own?.removeListener(_changed);
    _own?.dispose();
    // A request tapped in the list: the sitting shows it, as one a
    // notification asks for.
    if (widget.only case final only?) backend.needsYouCard.value = only;
    _own = FocusSession(backend)..addListener(_changed);
  }

  @override
  void initState() {
    super.initState();
    widget.session?.addListener(_changed);
  }

  @override
  void dispose() {
    _closing?.cancel();
    // Left (Back, a swipe, Android's back): a run shown here leaves Needs
    // you, as Done would.
    _leaveRun(_shownKey);
    if (widget.only case final only?) _leaveRun(only);
    widget.session?.removeListener(_changed);
    _own?.removeListener(_changed);
    _own?.dispose();
    super.dispose();
  }

  /// An answer accepted: felt, as a message sent is. A reply was felt
  /// as it went, and decides nothing.
  /// The request showing last, to let go of a run shown there once the
  /// sitting moves on.
  String? _shownKey;

  void _leaveRun(String? key) {
    if (key == null) return;
    CommandRunsShown.of(_session.backend).done(key);
  }

  void _changed() {
    final current = _session.current?.key;
    // A request alone is brought back by [_holdOnly] whenever the sitting
    // moves: only leaving the page lets go of it.
    if (widget.only == null && current != _shownKey) _leaveRun(_shownKey);
    _shownKey = current;
    final receipt = _session.receipt;
    final replied = switch (_session.current?.key) {
      final key? => _session.outcomeOf(key)?.replied ?? false,
      null => false,
    };
    // A card that stays once answered (an Execute run) has more to come:
    // its press was felt, and its end is felt as it comes.
    if (receipt != null &&
        receipt != _receipt &&
        !replied &&
        !(_session.answer.value?.keep ?? false)) {
      unawaited(Haptics.success());
    }
    _receipt = receipt;
    _holdOnly();
    _closeOnceAnswered();
  }

  /// A request alone never gives way to another: the sitting moves on as
  /// an answer lands, and it's brought back at once, before anything is
  /// drawn, so the receipt shows over this one and nothing else can take
  /// a tap meant for it (Squalo's B1).
  void _holdOnly() {
    final only = widget.only, session = _session;
    if (only == null || session.current?.key == only) return;
    if (session.items.any((item) => item.key == only)) session.select(only);
  }

  Timer? _closing;

  /// A request alone goes back to the list once its answer here was
  /// accepted (a card with something to show once answered, a pipe
  /// invite's code, stays until Back, and so does one replied to, for its
  /// agent's answer), or at once when it's gone.
  void _closeOnceAnswered() {
    final only = widget.only;
    if (only == null || _closing != null) return;
    final session = _session;
    final outcome = session.outcomeOf(only);
    final answered =
        outcome != null &&
        outcome.state == FocusOutcomeState.ended &&
        outcome.here &&
        !outcome.replied &&
        !(session.answer.value?.keep ?? false);
    final gone =
        session.items.isNotEmpty &&
        !session.items.any((item) => item.key == only);
    if (!answered && !gone) return;
    _closing = Timer(gone ? Duration.zero : phoneAnsweredFor, () {
      if (mounted) _close();
    });
  }

  void _close() {
    final close = widget.onClose;
    close == null ? AppScope.closePage(context) : close();
  }

  /// The ⋯ in the header has something: the rare ways out of answering
  /// (another way, Resolve, the conversation), never what's chosen
  /// between, which is the thumb row's.
  bool _moreFor(FocusSession session, NeedsYouItem item) {
    final answer = session.answer.value;
    return answer != null && answer.onResolve != null ||
        _leadingInMore(answer) != null ||
        focusGoesSomewhere(item) &&
            _contextOpener(context, session, item, '', widget.onContext) !=
                null;
  }

  Future<void> _more(
    BuildContext context,
    FocusSession session,
    NeedsYouItem item,
    String who,
  ) async {
    final answer = session.answer.value;
    final open = focusGoesSomewhere(item)
        ? _contextOpener(context, session, item, who, widget.onContext)
        : null;
    final leading = _leadingInMore(answer);
    final resolve = answer?.onResolve != null && session.answerable;
    final chosen = await showActions<_More>(
      context,
      message: resolve ? 'Resolve closes it without deciding.' : null,
      actions: [
        if (leading != null) SheetAction(leading.label, _More.leading),
        if (resolve) const SheetAction('Resolve', _More.resolve),
        if (open != null) SheetAction(focusOpenLabel(item), _More.open),
      ],
    );
    if (!mounted) return;
    switch (chosen) {
      case _More.leading:
        leading?.run();
      case _More.resolve:
        unawaited(Haptics.light());
        unawaited(session.resolve());
      case _More.open:
        open?.call();
      case null:
    }
  }

  @override
  Widget build(BuildContext context) {
    final session = _session;
    return ListenableBuilder(
      listenable: Listenable.merge([session, session.entries]),
      builder: (context, _) {
        final palette = Palette.of(context);
        final item = session.current;
        final (at, of) = session.position;
        // A file to review the platform shows itself (an iPad's
        // documents): answering the card itself, it takes all under who
        // asks, and its own bar answers, whatever its answer says (as
        // FocusStage, Sorbet 38658).
        final card = item != null && item.isEntry
            ? session.entries.entryOf(item)
            : null;
        final review =
            card != null &&
                card.hasAskPerson() &&
                card.askPerson.reviewPath.isNotEmpty
            ? card
            : null;
        final own = review == null
            ? null
            : widget.reviewBody?.call(context, item!, review);
        final only = widget.only != null;
        final moving =
            !only &&
            (session.waiting.length > 1 ||
                (item != null && !session.isWaiting(item.key) && of > 0));
        final who = item == null
            ? ''
            : focusWho(session.backend.workspace.workspace, item);
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            PhoneHeader(
              leading: HeaderButton.back(onTap: _close),
              title: only
                  ? Text(
                      who.isEmpty ? 'Needs you' : who,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: PhoneType.emphasis.copyWith(color: palette.text),
                    )
                  : _Title(at: at, of: of, item: item),
              onTitleTap: only ? null : () => _openQueue(context, session),
              titleLabel: only
                  ? null
                  : at > 0
                  ? '$at of $of waiting'
                  : 'Needs you',
              titleHint: only ? null : 'Shows everything that waits',
              trailing: [
                // A phone's bar has two places, and no ˄ ˅; a narrow
                // iPad's has three: ⋯ ˄ ˅.
                if (item != null &&
                    (!moving || deviceCapabilities.idiom == Idiom.pad) &&
                    _moreFor(session, item))
                  HeaderButton.more(
                    label: 'More for this request',
                    onTap: () => unawaited(_more(context, session, item, who)),
                  ),
                if (moving) ...[
                  HeaderButton(
                    label: 'Previous',
                    glyph: (color) => ExtensionGlyph(
                      icon: 'chevron-up',
                      name: 'Previous',
                      color: color,
                      size: 22,
                    ),
                    onTap: () {
                      unawaited(Haptics.selection());
                      session.previous();
                    },
                  ),
                  HeaderButton(
                    label: 'Next',
                    glyph: (color) => ExtensionGlyph(
                      icon: 'chevron-down',
                      name: 'Next',
                      color: color,
                      size: 22,
                    ),
                    onTap: () {
                      unawaited(Haptics.selection());
                      session.next();
                    },
                  ),
                ],
              ],
            ),
            Expanded(
              child: LayoutBuilder(
                builder: (context, box) => Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Expanded(
                      child: item == null
                          ? _NothingLeft(session: session, onDone: _close)
                          // The next card fades up as the last goes
                          // (§7.4); with Reduce Motion it simply swaps.
                          // Only one card is built.
                          : TweenAnimationBuilder<double>(
                              key: ValueKey(item.key),
                              tween: Tween(begin: 0, end: 1),
                              duration: MediaQuery.disableAnimationsOf(context)
                                  ? Duration.zero
                                  : Motion.base,
                              curve: Curves.easeOut,
                              builder: (context, shown, child) =>
                                  Opacity(opacity: shown, child: child),
                              child: _Card(
                                session: session,
                                item: item,
                                onDone: _close,
                                alone: widget.only != null,
                                own: own,
                                onContext: widget.onContext,
                              ),
                            ),
                    ),
                    // A run still going (an Execute request's) shows its
                    // own state; "Ran" would come too soon.
                    if (session.receipt case final receipt?
                        when item == null || !_keptYes(session, item.key))
                      Padding(
                        padding: const EdgeInsets.symmetric(vertical: Space.xs),
                        child: Text(
                          receipt,
                          textAlign: TextAlign.center,
                          style: TypeScale.of(context).caption
                              .copyWith(color: palette.textMuted),
                        ),
                      ),
                    // A request alone, once its answer is accepted,
                    // takes no more: its receipt shows until the list
                    // comes back. One replied to keeps it, saying whose
                    // answer it waits for.
                    if (item != null &&
                        !(own?.answers ?? false) &&
                        !(only && _settled(session, item.key)))
                      // However tall the answer grows (the largest
                      // text, the keyboard up, lines typed), it never
                      // runs past the screen: what doesn't fit scrolls,
                      // the buttons in view.
                      ConstrainedBox(
                        constraints: BoxConstraints(maxHeight: box.maxHeight),
                        child: switch (_waitingOn(session, item)) {
                          final words? => _WaitingFoot(
                            session: session,
                            item: item,
                            words: words,
                          ),
                          null => _ThumbDock(
                            key: phoneThumbDockKey,
                            session: session,
                            item: item,
                            onKeptDone: only ? _close : session.next,
                          ),
                        },
                      ),
                  ],
                ),
              ),
            ),
          ],
        );
      },
    );
  }
}

/// Replied to, with its agent's answer to come: whose answer it waits
/// for, in the answer's place, as the Mac's focus mode says it.
String? _waitingOn(FocusSession session, NeedsYouItem item) =>
    !session.isWaiting(item.key) &&
        (session.isReplied(item.key) ||
            (session.outcomeOf(item.key)?.replied ?? false))
    ? session.footOf(item)
    : null;

/// The foot of a request replied to: whose answer it waits for, the
/// working dot while its agent answers. Back is the way on.
class _WaitingFoot extends StatelessWidget {
  const _WaitingFoot({
    required this.session,
    required this.item,
    required this.words,
  });

  final FocusSession session;
  final NeedsYouItem item;
  final String words;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Container(
      key: phoneWaitingFootKey,
      decoration: BoxDecoration(
        color: palette.canvas,
        border: Border(top: BorderSide(color: palette.hairline)),
      ),
      padding: const EdgeInsets.fromLTRB(Space.l, Space.m, Space.l, Space.l),
      child: Row(
        mainAxisAlignment: MainAxisAlignment.center,
        children: [
          if (session.answeringNow(item)) ...[
            const LiveDot(),
            const SizedBox(width: Space.xs + 2),
          ],
          Flexible(
            child: Text(
              words,
              textAlign: TextAlign.center,
              style: TypeScale.of(context).label
                  .copyWith(color: palette.textMuted),
            ),
          ),
        ],
      ),
    );
  }
}

/// A row-only answer with no "no" (a usage limit's Try now · Continue):
/// its [CardAnswer.leading] is the thumb row's other button, never a no.
bool _leadingInRow(CardAnswer answer) =>
    !answer.docked &&
    answer.rowDocked &&
    answer.no.isEmpty &&
    answer.leading != null;

/// [answer]'s leading action where it goes in the header's ⋯: there, unless
/// it's in the thumb row ([_leadingInRow]).
CardAction? _leadingInMore(CardAnswer? answer) =>
    answer == null || _leadingInRow(answer) ? null : answer.leading;

/// Answered here and done with: nothing more to press, unless its card
/// keeps a yes of its own once answered (an Execute run's Done).
bool _settled(FocusSession session, String key) {
  final outcome = session.outcomeOf(key);
  return outcome != null &&
      outcome.state == FocusOutcomeState.ended &&
      !outcome.replied &&
      !_keptYes(session, key);
}

/// [key]'s card, no longer waiting, keeps a yes of its own to press (an
/// Execute run's Done, which takes it out of Needs you).
bool _keptYes(FocusSession session, String key) {
  final answer = session.answer.value;
  return session.current?.key == key &&
      !session.isWaiting(key) &&
      focusKeptYes(answer);
}

/// What the header's ⋯ offers.
enum _More { leading, resolve, open }

/// "3 of 7 ▾": where the card is among those waiting, a button that opens
/// the queue. "Needs you" with nothing waiting.
class _Title extends StatelessWidget {
  const _Title({required this.at, required this.of, required this.item});

  final int at;
  final int of;
  final NeedsYouItem? item;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final style = PhoneType.emphasis.copyWith(color: palette.text);
    if (of == 0 || at == 0) {
      return Text(of == 0 ? 'Needs you' : '$of waiting', style: style);
    }
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        // At the largest sizes "3/7" keeps the arrows in the bar.
        Flexible(
          child: Text(
            largeText(context) ? '$at/$of' : '$at of $of',
            style: style,
          ),
        ),
        const SizedBox(width: Space.xs),
        ExtensionGlyph(
          icon: 'chevron-down',
          name: '',
          color: palette.textMuted,
          size: 14,
        ),
      ],
    );
  }
}

/// The card: who asks, as a row that opens their conversation, then the
/// card itself with its own controls; how it ended, when it did while it
/// shows.
class _Card extends StatelessWidget {
  const _Card({
    required this.session,
    required this.item,
    required this.onDone,
    this.alone = false,
    this.own,
    this.onContext,
  });

  final FocusSession session;
  final NeedsYouItem item;

  /// Back to the list, from a card ended with nothing after it.
  final VoidCallback onDone;

  /// Opened alone from the list: once it's ended, Done goes back to it,
  /// never Next to another (Zucchero 49234).
  final bool alone;

  /// The platform's own review of the card's file, if it has one.
  final FocusReviewBody? own;
  final VoidCallback? onContext;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final entries = session.entries;
    final outcome = session.outcomeOf(item.key);
    final own = this.own;
    if (own != null && own.answers) {
      return Listener(
        onPointerDown: (_) => session.touched(item.key),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            _WhoAsks(session: session, item: item, onContext: onContext),
            Expanded(
              child: AnswerDock(
                answer: session.answer,
                draft: null,
                itemKey: item.key,
                child: own.body,
              ),
            ),
          ],
        ),
      );
    }
    return Listener(
      onPointerDown: (_) => session.touched(item.key),
      child: CustomScrollView(
        slivers: [
          SliverToBoxAdapter(
            child: _WhoAsks(session: session, item: item, onContext: onContext),
          ),
          SliverPadding(
            padding: const EdgeInsets.fromLTRB(
              Space.l,
              Space.m,
              Space.l,
              Space.l,
            ),
            sliver: SliverToBoxAdapter(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  // Taken back, or answered on another device, while it
                  // shows: it says so and never moves on by itself (§8).
                  // Replied to, alone: its foot says whose answer it
                  // waits for, and Back is the way on.
                  if (outcome != null &&
                      outcome.state == FocusOutcomeState.ended &&
                      !(alone && outcome.replied) &&
                      !_keptYes(session, item.key)) ...[
                    Row(
                      children: [
                        Expanded(
                          child: Text(
                            outcome.words,
                            style: type.label.copyWith(
                              color: palette.textMuted,
                            ),
                          ),
                        ),
                        // Nothing after it: Done, back to the list, rather
                        // than a Next with nowhere to go (F3).
                        session.waiting.isEmpty || alone
                            ? Button(
                                label: 'Done',
                                primary: true,
                                onPressed: onDone,
                              )
                            : Button(
                                label: 'Next',
                                primary: true,
                                onPressed: session.next,
                              ),
                      ],
                    ),
                    const SizedBox(height: Space.m),
                  ],
                  if (own != null) ...[
                    SizedBox(height: 360, child: own.body),
                    const SizedBox(height: Space.m),
                  ],
                  AnswerDock(
                    answer: session.answer,
                    draft: null,
                    itemKey: item.key,
                    bare: true,
                    // Changed by its agent a moment ago: its own buttons
                    // take nothing until it's been seen (§8).
                    child: AbsorbPointer(
                      absorbing: session.guarded,
                      // Under the page's head, which says whose and what
                      // it is: no box of its own, its title once.
                      child: UnderHead(
                        child: NeedsYouCard(
                          item: item,
                          entry: item.isEntry ? entries.entryOf(item) : null,
                          message: entries.messageOf(item),
                          failed: entries.failedOf(item),
                          workspace: session.backend.workspace.workspace,
                        ),
                      ),
                    ),
                  ),
                  // Signing in again, unlocking the secrets, saving the
                  // recovery key: no card of its own, so its way on here,
                  // under the thumb's reach (a list's row does it on a tap).
                  if (item.isAction)
                    Button(
                      label: needsYouActionLabel(
                        item,
                        session.backend.workspace.workspace,
                      ),
                      primary: true,
                      onPressed: () => _act(context, item),
                    ),
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }
}

/// Does what an action item asks, as Needs you's list does on a tap: signs
/// in again (Settings → Providers shows how it goes), or opens the form
/// that unlocks the secrets or saves the recovery key.
void _act(BuildContext context, NeedsYouItem item) {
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

/// Who asks: their character, name and role, the project and how long it
/// waited, tinted their color; a tap pushes the card's conversation
/// (Context on a phone, §7.6), and Back comes back to the card. A system
/// item has no conversation: its row says what waits on it.
class _WhoAsks extends StatelessWidget {
  const _WhoAsks({required this.session, required this.item, this.onContext});

  final FocusSession session;
  final NeedsYouItem item;
  final VoidCallback? onContext;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final backend = session.backend;
    final workspace = backend.workspace.workspace;
    final agent = workspace.agents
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
    final entries = session.entries;
    final (:who, :what) = needsYouWords(
      backend,
      workspace,
      item,
      entry: item.isEntry ? entries.entryOf(item) : null,
      message: entries.messageOf(item),
    );
    // A join's card says how it ended itself: under its title only its
    // time left.
    final shown = item.kind == NeedsYouKind.join
        ? joinOpenLine(backend, item.sessionId)
        : item.kind == NeedsYouKind.accountPage
        ? pageRequestLine(backend, item.sessionId)
        : what;
    final time = entries.timeOf(item, workspace);
    final watch = focusWatchOf(item) != null;
    // A pipe's own: the pipe asks, beside the other side's Claktory and how
    // long it has waited; its card says what it asks, as its title.
    final ownPipe = item.isPipe
        ? workspace.pipes.where((pipe) => pipe.id == item.pipeId).firstOrNull
        : null;
    final open = _contextOpener(context, session, item, who, onContext);
    final row = Container(
      constraints: const BoxConstraints(minHeight: Touch.target),
      padding: const EdgeInsets.fromLTRB(Space.l, Space.s, Space.m, Space.s),
      color: agent == null
          ? null
          : agentColor(agent.color).withValues(alpha: 0.06),
      child: Row(
        children: [
          if (agent != null) ...[
            AgentCharacter(agent: agent, size: 32),
            const SizedBox(width: Space.m),
          ] else if (ownPipe != null) ...[
            const ExcludeSemantics(child: PortalGlyph(size: 32)),
            const SizedBox(width: Space.m),
          ],
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              mainAxisSize: MainAxisSize.min,
              children: [
                Builder(
                  builder: (context) {
                    // Its agent's role quietly beside its name, cut first;
                    // wrapping at the largest text (§3.10).
                    final named = needsYouWho(workspace, item, who);
                    return NameRoleLine(
                      name: named.name,
                      role: named.role,
                      after: [
                        if (named.after.isNotEmpty) TextSpan(text: named.after),
                      ],
                      wrap: largeText(context),
                      style: type.emphasis.copyWith(color: palette.text),
                      roleStyle: type.emphasis.copyWith(
                        color: palette.textMuted,
                        fontWeight: FontWeight.w400,
                      ),
                    );
                  },
                ),
                if (ownPipe != null)
                  Ticking(
                    active: time > 0,
                    builder: (context, now) => Text(
                      [
                        if (ownPipe.peer.claktoryName.isNotEmpty ||
                            ownPipe.peer.ownerName.isNotEmpty)
                          pipePeerClaktory(ownPipe),
                        if (time > 0)
                          formatAge(time, now).replaceFirst(' ago', ''),
                      ].join(' · '),
                      style: type.caption.copyWith(color: palette.textMuted),
                    ),
                  )
                else if (!watch) ...[
                  if (shown.isNotEmpty)
                    Text(
                      shown,
                      style: type.caption.copyWith(color: palette.textMuted),
                    ),
                ] else if (project != null || pipe != null || time > 0)
                  Ticking(
                    active: time > 0,
                    builder: (context, now) => Text(
                      [
                        if (project != null) project.name,
                        if (pipe != null) pipe.name,
                        if (time > 0)
                          'waited ${formatAge(time, now).replaceFirst(' ago', '')}',
                      ].join(' · '),
                      style: type.caption.copyWith(
                        color: time > 0 && waitedADay(time, now)
                            ? palette.signal
                            : palette.textFaint,
                      ),
                    ),
                  ),
              ],
            ),
          ),
          if (watch && open != null)
            ExtensionGlyph(
              icon: 'chevron-right',
              name: '',
              color: palette.textFaint,
              size: 18,
            ),
        ],
      ),
    );
    // Whose card it is grows with the text as the bar does, only so far,
    // so the card keeps the screen at the largest sizes.
    final clamped = MediaQuery.withClampedTextScaling(
      maxScaleFactor: phoneTitleTextScale,
      child: row,
    );
    if (!watch || open == null) return clamped;
    return Semantics(
      button: true,
      // No role, no trailing comma for VoiceOver (Zucchero 48776).
      label: [
        who,
        if (agent?.role case final role? when role.isNotEmpty) role,
      ].join(', '),
      hint: "Opens $who's conversation",
      // Its own tap, since excludeSemantics drops the Pressable's (VoiceOver
      // on a Mac; Abbacchio's row 1716, Illuso 50971).
      onTap: open,
      excludeSemantics: true,
      child: Pressable(onTap: open, builder: (context, _) => clamped),
    );
  }
}

/// What opens [item]'s conversation over its card ([_ContextPage]), or
/// [onContext] where the platform has its own; null with neither.
VoidCallback? _contextOpener(
  BuildContext context,
  FocusSession session,
  NeedsYouItem item,
  String who,
  VoidCallback? onContext,
) {
  if (onContext != null) return onContext;
  final routes = PhoneRoutes.of(context);
  if (routes == null) return null;
  return () => routes.push<void>(
    PhoneRoute(
      id: 'needs-you:context:${item.key}',
      builder: (context) => _ContextPage(session: session, who: who),
    ),
  );
}

/// The card's conversation, pushed over the card: Context, as a phone
/// shows it (§7.6). It's watched, never selected, so the person's other
/// devices stay where they are; Back goes back to the card.
class _ContextPage extends StatelessWidget {
  const _ContextPage({required this.session, required this.who});

  final FocusSession session;
  final String who;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        PhoneHeader(
          leading: HeaderButton.back(
            onTap: () => PhoneRoutes.of(context)?.pop<void>(),
          ),
          title: Text(
            who,
            style: PhoneType.emphasis.copyWith(color: palette.text),
          ),
        ),
        Expanded(child: FocusContext(session: session)),
      ],
    );
  }
}

/// The answer at the screen's foot, over the keyboard, for a card that
/// leaves it to the dock ([CardAnswer.docked]): its field with the mic,
/// always open, then the thumb row, the no at the leading side and the
/// yes, filled and wider, under the thumb (§7.3). Words typed make the yes
/// Submit (#370). Other cards keep their own controls in the card.
class _ThumbDock extends StatefulWidget {
  const _ThumbDock({
    super.key,
    required this.session,
    required this.item,
    required this.onKeptDone,
  });

  final FocusSession session;
  final NeedsYouItem item;

  /// After a kept yes is pressed (an Execute run's Done): the page closes,
  /// or the sitting goes on.
  final VoidCallback onKeptDone;

  @override
  State<_ThumbDock> createState() => _ThumbDockState();
}

class _ThumbDockState extends State<_ThumbDock> {
  final _focus = FocusNode(debugLabel: 'Needs you answer');

  FocusSession get _session => widget.session;

  @override
  void initState() {
    super.initState();
    _session.answer.addListener(_changed);
    _session.intoField = _focus.requestFocus;
  }

  @override
  void didUpdateWidget(_ThumbDock old) {
    super.didUpdateWidget(old);
    if (old.session != widget.session) {
      old.session.answer.removeListener(_changed);
      widget.session.answer.addListener(_changed);
    }
  }

  @override
  void dispose() {
    _session.answer.removeListener(_changed);
    if (_session.intoField == _focus.requestFocus) _session.intoField = null;
    _focus.dispose();
    super.dispose();
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  /// What didn't go in as files were added, said over the field.
  String? _filesNote;

  /// The yes, with what's typed or said as the person's comment (Submit,
  /// on a card from before Reply).
  Future<void> _yes(CardAnswer answer) async {
    unawaited(Haptics.light());
    await _session.yes();
  }

  /// Reply: what's typed goes as the person's words, deciding nothing;
  /// the request stays for its agent's answer.
  Future<void> _reply() async {
    unawaited(Haptics.light());
    await _session.reply();
  }

  /// A hardware keyboard's Return, as on a Mac's stage: Reply where the
  /// card has one; else its yes when the words are its answer (or it's a
  /// legacy Submit). On an empty field it does nothing, so a stray Return
  /// never approves.
  void _return(CardAnswer answer) {
    if (!_session.keysAnswerable) return;
    if (answer.onReply != null) {
      if (focusCanReply(answer)) unawaited(_reply());
      return;
    }
    final written =
        answer.wantsText && (answer.field?.text.trim().isNotEmpty ?? false);
    if (answer.typed || written) {
      unawaited(Haptics.light());
      unawaited(_session.yes(byKey: true));
    }
  }

  /// The no, at once: what's typed or said goes with it as the person's
  /// comment.
  Future<void> _no(CardAnswer answer) async {
    unawaited(Haptics.light());
    await _session.no();
  }

  /// A kept yes (an Execute run's Done): pressed once, it does what its
  /// card says, then the page closes or the sitting goes on. Nothing the
  /// card answered before can be reached from here.
  Future<void> _pressKept(CardAnswer answer) async {
    unawaited(Haptics.light());
    await answer.onYes?.call();
    if (mounted) widget.onKeptDone();
  }

  Widget _kept(BuildContext context, CardAnswer answer) {
    final palette = Palette.of(context);
    return MediaQuery.withClampedTextScaling(
      maxScaleFactor: 2,
      child: Container(
        decoration: BoxDecoration(
          color: palette.canvas,
          border: Border(top: BorderSide(color: palette.hairline)),
        ),
        padding: const EdgeInsets.fromLTRB(Space.l, Space.s, Space.l, Space.s),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (answer.line case final line?)
              Padding(
                padding: const EdgeInsets.only(bottom: Space.s),
                child: MediaQuery.withClampedTextScaling(
                  maxScaleFactor: phoneTitleTextScale,
                  child: Text(
                    line,
                    key: const ValueKey('phone-dock-line'),
                    textAlign: TextAlign.center,
                    style: TypeScale.of(context).caption
                        .copyWith(color: palette.textMuted),
                  ),
                ),
              ),
            SizedBox(
              height: largeText(context) ? null : phoneThumbRow,
              child: Button(
                label: answer.yes,
                primary: true,
                onPressed: () => unawaited(_pressKept(answer)),
              ),
            ),
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final answer = _session.answer.value;
    if (answer != null && _keptYes(_session, widget.item.key)) {
      return _kept(context, answer);
    }
    final field = answer?.field;
    // A card that keeps its own field (or has none) and leaves only its
    // row here: the no and the yes, under the thumb as the others'.
    final rowOnly = answer != null && !answer.docked && answer.rowDocked;
    if (answer == null || !rowOnly && (!answer.docked || field == null)) {
      return const SizedBox.shrink();
    }
    final palette = Palette.of(context);
    final who = focusWho(_session.backend.workspace.workspace, widget.item);
    final placeholder = answer.placeholder.isNotEmpty
        ? answer.placeholder
        : who.isEmpty
        ? 'Your answer'
        : 'Your answer to $who';
    final replies = answer.onReply != null;
    // At the largest text sizes the full words cut off after a word or
    // two ("Your an…"): the field then says only what it's for, and
    // VoiceOver still reads it in full.
    final big = MediaQuery.textScalerOf(context).scale(16) / 16 > 1.6;
    // A card's own words keep their first question ("Why not?").
    final asks = RegExp(r'^[^?]+\?(?= )').stringMatch(answer.placeholder);
    final shown = !big
        ? placeholder
        : asks ?? (replies && !answer.wantsText ? 'Reply' : 'Answer');
    final answerable = _session.answerable;
    final files = answer.filesKey;
    String? adding(FocusAnswer which) =>
        _session.addingWords == which ? addingWords : null;
    // In the mic's place once there are words, as Messages' send.
    final replyPill = replies && field != null
        ? ListenableBuilder(
            listenable: field,
            builder: (context, _) => Button(
              label: adding(FocusAnswer.reply) ?? 'Reply',
              onPressed: answerable && focusCanReply(answer)
                  ? () => unawaited(_reply())
                  : null,
            ),
          )
        : null;
    // Files to go with the answer, as the card in its conversation takes
    // them. The files themselves show on the card, under its words: here,
    // only what didn't go in.
    final fileNote = files == null
        ? null
        : switch (_filesNote) {
            final note? => Padding(
              padding: const EdgeInsets.only(bottom: Space.xs),
              child: Text(
                note,
                style: TypeScale.of(context).caption
                    .copyWith(color: palette.danger),
              ),
            ),
            null => null,
          };
    final fieldRowWidget = rowOnly || field == null
        ? null
        : Row(
            crossAxisAlignment: CrossAxisAlignment.end,
            children: [
              Expanded(
                child: Dictation(
                  controller: field,
                  focusNode: _focus,
                  instead: replyPill,
                  keep: DictationFor('focus/${widget.item.key}', placeholder),
                  // A hardware keyboard's Return sends what's typed
                  // (Shift-Return is a new line); the on-screen one types a
                  // new line.
                  child: CallbackShortcuts(
                    bindings: {
                      const SingleActivator(LogicalKeyboardKey.enter): () =>
                          _return(answer),
                    },
                    child: TextField(
                      controller: field,
                      focusNode: _focus,
                      placeholder: shown,
                      minLines: 1,
                      // At the largest sizes it scrolls inside after two
                      // lines, so the request keeps some of the screen.
                      maxLines: largeText(context) ? 2 : 5,
                      semanticsLabel: placeholder,
                    ),
                  ),
                ),
              ),
              if (files != null)
                CardAttachButton(
                  card: files,
                  enabled: answerable && !answer.busy,
                  onNote: (note) {
                    if (mounted) setState(() => _filesNote = note);
                  },
                ),
            ],
          );
    // It grows with the text only so far (as the review bar), so the
    // request keeps the screen at the largest sizes.
    return MediaQuery.withClampedTextScaling(
      maxScaleFactor: 2,
      child: Container(
        decoration: BoxDecoration(
          color: palette.canvas,
          border: Border(top: BorderSide(color: palette.hairline)),
        ),
        padding: const EdgeInsets.fromLTRB(Space.l, Space.s, Space.l, Space.s),
        child: ListenableBuilder(
          listenable: Listenable.merge([?field, _focus]),
          child: fieldRowWidget,
          builder: (context, fieldRow) {
            final typed = answer.typed;
            final words = field?.text.trim().isNotEmpty ?? false;
            // A card from before Reply: words typed make its yes Submit.
            final legacy = !replies && typed;
            final yes = FocusSession.yesOf(answer);
            final yesButton = Button(
              // Changed a moment ago: it says so, and waits (§8).
              label:
                  adding(FocusAnswer.yes) ??
                  (_session.guarded
                      ? 'Updated'
                      : legacy
                      ? 'Submit'
                      : answer.yes),
              primary: true,
              onPressed: answerable && yes != null
                  ? () => unawaited(_yes(answer))
                  : null,
            );
            // A card with no "no" has none, or its leading action in its
            // place (a usage limit's Try now · Continue).
            final leading = answer.leading;
            final noButton = legacy
                ? null
                : _leadingInRow(answer) && leading != null
                ? Button(
                    label: leading.label,
                    onPressed: answerable ? leading.run : null,
                  )
                : answer.no.isEmpty
                ? null
                : Button(
                    label: adding(FocusAnswer.no) ?? answer.no,
                    onPressed: answerable && answer.onNo != null
                        ? () => unawaited(_no(answer))
                        : null,
                  );
            // What pressing does: where typed words go, once there are
            // some; with none, what the yes agrees with, unless the
            // keyboard is up and the thread needs the room.
            final line = words || !_focus.hasFocus
                ? focusDockLine(answer, words: words, tap: true)
                : null;
            final lineText = line == null
                ? null
                : Padding(
                    padding: const EdgeInsets.only(bottom: Space.s),
                    child: MediaQuery.withClampedTextScaling(
                      maxScaleFactor: phoneTitleTextScale,
                      child: Text(
                        line,
                        key: const ValueKey('phone-dock-line'),
                        textAlign: TextAlign.center,
                        style: TypeScale.of(context).caption
                            .copyWith(color: palette.textMuted),
                      ),
                    ),
                  );
            // The card's own word on its answer, keyboard up or not: why
            // its yes waits (the file to review doesn't open), or that it
            // isn't sent yet.
            final status = answer.status;
            final statusText = status == null || status.isEmpty
                ? null
                : Padding(
                    padding: const EdgeInsets.only(bottom: Space.s),
                    child: MediaQuery.withClampedTextScaling(
                      maxScaleFactor: phoneTitleTextScale,
                      child: Text(
                        status,
                        key: const ValueKey('phone-dock-status'),
                        textAlign: TextAlign.center,
                        style: TypeScale.of(context).caption
                            .copyWith(color: palette.textMuted),
                      ),
                    ),
                  );
            final row = _row(context, noButton, yesButton);
            // The buttons stay; what's above them scrolls when the
            // answer is taller than its room.
            return Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Flexible(
                  child: SingleChildScrollView(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        ?fileNote,
                        if (fieldRow != null) ...[
                          fieldRow,
                          const SizedBox(height: Space.s),
                        ],
                        ?statusText,
                        ?lineText,
                      ],
                    ),
                  ),
                ),
                row,
              ],
            );
          },
        ),
      ),
    );
  }

  /// The thumb row: the no and the yes side by side, the yes wider; at the
  /// accessibility sizes (the keyboard down), or when a label wouldn't
  /// fit, stacked, the yes at the bottom, nearest the thumb.
  Widget _row(BuildContext context, Button? noButton, Button yesButton) {
    // With the keyboard up the height is what's short: side by side
    // whenever both fit, the no's words too at these sizes.
    final large = largeText(context);
    if ((large && !_focus.hasFocus) ||
        !_fits(context, yesButton.label, noButton == null ? 1 : 0.6) ||
        (large && noButton != null && !_fits(context, noButton.label, 0.4))) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (noButton != null) ...[noButton, const SizedBox(height: Space.s)],
          yesButton,
        ],
      );
    }
    return SizedBox(
      height: phoneThumbRow,
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          // The no and the yes 2:3.
          if (noButton != null) ...[
            Expanded(flex: 2, child: noButton),
            const SizedBox(width: Space.s),
          ],
          Expanded(flex: 3, child: yesButton),
        ],
      ),
    );
  }

  /// Whether a button's [label] fits its [share] of the row on one line:
  /// a long yes ("Add and give to Leo") is never cut, the two stack
  /// instead. The no's words are short by design, but not at the largest
  /// sizes.
  bool _fits(BuildContext context, String label, double share) {
    final width = MediaQuery.sizeOf(context).width - Space.l * 2 - Space.s;
    final painter = TextPainter(
      text: TextSpan(text: label, style: TypeScale.of(context).emphasis),
      textDirection: TextDirection.ltr,
      textScaler: MediaQuery.textScalerOf(context),
      maxLines: 1,
    )..layout();
    final wide = painter.width;
    painter.dispose();
    return wide <= width * share - Space.l * 2;
  }
}

/// Nothing left: "Nothing needs you.", what the person did this sitting,
/// and the agents at work now. Back is the way out; it never closes by
/// itself.
class _NothingLeft extends StatelessWidget {
  const _NothingLeft({required this.session, required this.onDone});

  final FocusSession session;

  /// Back to the list (F3: one rule on every device).
  final VoidCallback onDone;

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
    return Center(
      child: SingleChildScrollView(
        padding: const EdgeInsets.all(Space.xl),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(
              'Nothing needs you.',
              textAlign: TextAlign.center,
              style: type.title.copyWith(color: palette.textMuted),
            ),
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
            Button(label: 'Done', primary: true, onPressed: onDone),
          ],
        ),
      ),
    );
  }
}

/// The queue, as a sheet from the title (§7.4): Waiting, every card of the
/// sitting in its order, the one showing checked and those answered here
/// saying how they ended; a tap shows that card. History, what was already
/// decided.
Future<void> _openQueue(BuildContext context, FocusSession session) {
  unawaited(Haptics.selection());
  return showPanel(
    context,
    title: 'Needs you',
    tall: true,
    builder: (context, close) => _QueueSheet(session: session, close: close),
  );
}

class _QueueSheet extends StatefulWidget {
  const _QueueSheet({required this.session, required this.close});

  final FocusSession session;
  final VoidCallback close;

  @override
  State<_QueueSheet> createState() => _QueueSheetState();
}

class _QueueSheetState extends State<_QueueSheet> {
  var _history = false;

  @override
  Widget build(BuildContext context) {
    final session = widget.session;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        NeedsYouTabs(
          history: _history,
          choose: (history) => setState(() => _history = history),
        ),
        const SizedBox(height: Space.s),
        Expanded(
          child: _history
              ? const NeedsYouHistoryList()
              : ListenableBuilder(
                  listenable: Listenable.merge([session, session.entries]),
                  builder: (context, _) {
                    final items = session.items;
                    if (items.isEmpty) {
                      return Center(
                        child: Text(
                          'Nothing needs you.',
                          style: TypeScale.of(context).body
                              .copyWith(color: Palette.of(context).textMuted),
                        ),
                      );
                    }
                    return ListView(
                      children: [
                        for (final item in items)
                          _QueueRow(
                            key: ValueKey(item.key),
                            session: session,
                            item: item,
                            onTap: () {
                              unawaited(Haptics.selection());
                              session.select(item.key);
                              widget.close();
                            },
                          ),
                      ],
                    );
                  },
                ),
        ),
      ],
    );
  }
}

/// A row of the queue sheet, 56pt: who asks over what, how long it waited
/// or how it ended; a check on the card showing.
class _QueueRow extends StatelessWidget {
  const _QueueRow({
    super.key,
    required this.session,
    required this.item,
    required this.onTap,
  });

  final FocusSession session;
  final NeedsYouItem item;
  final VoidCallback onTap;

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
      entry: item.isEntry ? entries.entryOf(item) : null,
      message: entries.messageOf(item),
    );
    final current = session.current?.key == item.key;
    final waiting = session.isWaiting(item.key);
    final outcome = session.outcomeOf(item.key);
    final time = entries.timeOf(item, workspace);
    final agent = workspace.agents
        .where((agent) => agent.id == item.agentId)
        .firstOrNull;
    final ending = outcome?.words;
    return Semantics(
      button: true,
      selected: current,
      label: [who, what, ?ending].join(', '),
      onTap: onTap,
      excludeSemantics: true,
      child: Pressable(
        onTap: onTap,
        builder: (context, pressed) => Container(
          constraints: const BoxConstraints(minHeight: 56),
          color: pressed ? palette.hover : null,
          padding: const EdgeInsets.symmetric(vertical: Space.xs),
          child: Row(
            children: [
              SizedBox.square(
                dimension: 28,
                child: Center(
                  child: agent != null
                      ? AgentCharacter(agent: agent, size: 28)
                      // Claktory's own (an alert of its own): its cog, as
                      // Needs you's alerts have it (Illuso 46868).
                      : item.kind == NeedsYouKind.alert
                      ? CogGlyph(color: palette.textMuted)
                      : ExtensionGlyph(
                          icon: _systemGlyph(item),
                          name: '',
                          color: palette.textMuted,
                        ),
                ),
              ),
              const SizedBox(width: Space.m),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    // Its agent's role beside its name, cut first (§3.10,
                    // Lucy 46817).
                    Builder(
                      builder: (context) {
                        final named = needsYouWho(workspace, item, who);
                        return NameRoleLine(
                          name: named.name,
                          role: named.role,
                          after: [
                            if (named.after.isNotEmpty)
                              TextSpan(text: named.after),
                          ],
                          style: type.label.copyWith(
                            color: waiting ? palette.text : palette.textMuted,
                            fontWeight: FontWeight.w600,
                          ),
                          roleStyle: type.label.copyWith(
                            color: palette.textMuted,
                            fontWeight: FontWeight.w400,
                          ),
                        );
                      },
                    ),
                    Text(
                      what,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: type.body.copyWith(
                        color: waiting ? palette.textMuted : palette.textFaint,
                      ),
                    ),
                  ],
                ),
              ),
              const SizedBox(width: Space.s),
              if (ending != null)
                Text(
                  ending,
                  style: type.caption.copyWith(color: palette.textFaint),
                )
              else if (time > 0)
                Ticking(
                  active: true,
                  builder: (context, now) => Text(
                    formatAge(time, now),
                    style: type.caption.copyWith(
                      color: waitedADay(time, now)
                          ? palette.signal
                          : palette.textFaint,
                    ),
                  ),
                ),
              if (current) ...[
                const SizedBox(width: Space.s),
                ExtensionGlyph(
                  icon: 'check',
                  name: 'Showing',
                  color: palette.signal,
                  size: 16,
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }
}

/// A system item's glyph in the queue, as focus mode's on a Mac.
String _systemGlyph(NeedsYouItem item) => switch (item.kind) {
  NeedsYouKind.vault || NeedsYouKind.recoveryKey => 'key-round',
  NeedsYouKind.device => 'smartphone',
  NeedsYouKind.providerWait => 'chart-column',
  NeedsYouKind.keepAwake ||
  NeedsYouKind.backendService ||
  NeedsYouKind.lidStuck => 'laptop-minimal',
  NeedsYouKind.protectedPlace => 'folder-lock',
  NeedsYouKind.join => 'server',
  NeedsYouKind.accountPage => 'shield-alert',
  NeedsYouKind.chat => 'message-circle',
  NeedsYouKind.signIn => 'user',
  _ => 'arrow-left-right',
};
