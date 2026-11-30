part of 'checklist.dart';

/// Where a list gets its one-line rows: 520 points and wider.
const checklistWideRows = 520.0;

/// Where an opened item goes beside the list rather than in its place, at
/// the standard text size: further out as the text grows.
const _pageBeside = 900.0;

/// Whether the text is at an accessibility size, where rows go to two
/// lines and an item's properties stack.
bool _largeText(BuildContext context) =>
    MediaQuery.textScalerOf(context).scale(1) > 1.3;

/// How much larger than standard the text is: 1 at the standard size.
double _textGrowth(BuildContext context) =>
    math.max(1.0, MediaQuery.textScalerOf(context).scale(1));

/// Whether an item opened in a pane [width] wide goes beside the list.
bool _besideList(BuildContext context, double width) =>
    width >= _pageBeside * _textGrowth(context);

/// How wide a list [width] wide is left: five parts of eleven beside an
/// item [opened] there.
double _listWidth(BuildContext context, double width, {required bool opened}) =>
    opened && _besideList(context, width) ? (width - 1) * 5 / 11 : width;

/// A goal's colour: the agents' colours in order, G1 the first.
Color goalColor(int id) {
  final colors = agentColors.values.toList();
  return colors[(id - 1) % colors.length];
}

/// How long ago [ms] was, short, for a row's end: "now", "5m", "3h", "2d".
String shortAge(int ms, DateTime now) {
  final age = now.difference(DateTime.fromMillisecondsSinceEpoch(ms));
  if (age.inMinutes < 1) return 'now';
  if (age.inHours < 1) return '${age.inMinutes}m';
  if (age.inDays < 1) return '${age.inHours}h';
  return '${age.inDays}d';
}

/// A chip on a one-line row: its words, whether it's on the person (in
/// the signal colour), a goal's colour dot, or the commit that landed for
/// the item (green, copied with a click).
class ChecklistChip {
  const ChecklistChip(this.text, {this.signal = false, this.dot, this.landed});

  final String text;
  final bool signal;
  final Color? dot;
  final Landed? landed;
}

/// A commit's short hash: its first 7 characters.
String shortHash(String hash) => hash.length > 7 ? hash.substring(0, 7) : hash;

/// [item]'s request on the person, as its chip says it: "Asked 4 days ago
/// · 3 of 6 steps done", "Asked 3 h ago", or "Asked" with no time known.
String askedWords(ChecklistItem item, DateTime now) {
  final request = item.requests.firstOrNull;
  final askedMs = item.askedMs != 0
      ? item.askedMs.toInt()
      : request?.askedMs.toInt() ?? 0;
  final asked = askedMs == 0 ? 'Asked' : 'Asked ${formatAge(askedMs, now)}';
  return request == null || request.stepsTotal == 0
      ? asked
      : '$asked · ${stepsDoneWords(request)}';
}

/// A procedure's progress: "3 of 6 steps done".
String stepsDoneWords(ItemRequest request) =>
    '${request.stepsDone} of ${request.stepsTotal} '
    '${request.stepsTotal == 1 ? 'step' : 'steps'} done';

/// What waits, without "Waiting for": "Tom: Fix the login crash".
String _waitShort(String words) {
  for (final prefix in const ['Waiting for: ', 'Waiting for ']) {
    if (words.startsWith(prefix)) return words.substring(prefix.length);
  }
  return words;
}

/// [item]'s chips on a one-line row, in the order they give way as the
/// row narrows from its end: what it waits on (or its note, or when it
/// resumes), then its goal. Under a heading that says what it waits on
/// ([waitSaid]), a blocked item's wait isn't said again: its note is.
List<ChecklistChip> checklistChips(
  ChecklistItem item, {
  required ChecklistGroup group,
  required Goal? goal,
  required String agentId,
  required Workspace workspace,
  required DateTime now,
  bool waitSaid = false,
}) {
  String nameOf(String id) =>
      workspace.agents.where((agent) => agent.id == id).firstOrNull?.name ?? id;
  final owner = item.owner.isEmpty ? agentId : item.owner;
  final ChecklistChip? first = switch (group) {
    ChecklistGroup.waiting when _asked(item) => ChecklistChip(
      askedWords(item, now),
      signal: true,
    ),
    ChecklistGroup.waiting => ChecklistChip(
      item.dismissedMs != 0
          ? 'You left it to ${nameOf(owner)}'
          : "${nameOf(owner)} hasn't asked you yet",
      signal: true,
    ),
    ChecklistGroup.blocked when waitSaid =>
      item.note.isEmpty ? null : ChecklistChip(item.note),
    ChecklistGroup.blocked =>
      item.blockedOn.isEmpty &&
              item.blockedKind == BlockedKind.BLOCKED_KIND_UNSPECIFIED
          ? (item.note.isEmpty ? null : ChecklistChip(item.note))
          : ChecklistChip(
              _waitShort(
                waitingWords(
                  kind: item.blockedKind,
                  blockedOn: item.blockedOn,
                  ref: item.blockedRef,
                  sinceMs: item.blockedSinceMs.toInt(),
                  retryAtMs: item.retryAtMs.toInt(),
                  reaskAtMs: item.reaskAtMs.toInt(),
                  dismissedMs: item.dismissedMs.toInt(),
                  hasPendingAsk: item.hasPendingAsk,
                  agentId: owner,
                  checklistAgentId: agentId,
                  workspace: workspace,
                  now: now,
                ).text,
              ),
            ),
    ChecklistGroup.inProgress =>
      item.note.isEmpty ? null : ChecklistChip(item.note),
    ChecklistGroup.parked =>
      resumesWords(item, now).isNotEmpty
          ? ChecklistChip(resumesWords(item, now))
          : item.note.isEmpty
          ? null
          : ChecklistChip(item.note),
    _ => null,
  };
  final step = chainStepWords(item);
  final landed = group == ChecklistGroup.inProgress
      ? item.landed.firstOrNull
      : null;
  return [
    if (landed != null)
      ChecklistChip('Landed ${shortHash(landed.hash)}', landed: landed),
    if (first != null && first.text.trim().isNotEmpty) first,
    if (step.isNotEmpty) ChecklistChip(step),
    if (goal != null)
      ChecklistChip(shortened(goal.text, 20), dot: goalColor(goal.id)),
  ];
}

/// A team's rows' column for whose list each is on: "Pericolo's #287".
const _referenceWidth = 112.0;

/// The most a chip takes, its words cut with … past it; one that stays
/// (Asked 2 h ago) takes up to its share of the row instead.
const _chipMost = 220.0;

/// A chip's words as they show: a landed commit's hash in the code face.
TextSpan _chipSpan(ChecklistChip chip, TextStyle style) {
  final landed = chip.landed;
  if (landed == null) return TextSpan(text: chip.text, style: style);
  final hash = shortHash(landed.hash);
  final words = chip.text.endsWith(hash)
      ? chip.text.substring(0, chip.text.length - hash.length)
      : '${chip.text} ';
  return TextSpan(
    style: style,
    children: [
      TextSpan(text: words),
      TextSpan(
        text: hash,
        style: TextStyle(
          fontFamily: TextStyles.mono,
          fontSize: (style.fontSize ?? 12) - 0.5,
        ),
      ),
    ],
  );
}

/// A chip: its words in caption, in a hairline pill.
class _Chip extends StatelessWidget {
  const _Chip(this.chip);

  final ChecklistChip chip;

  @override
  Widget build(BuildContext context) {
    if (chip.landed case final landed?) {
      return _LandedChip(chip: chip, landed: landed);
    }
    final palette = Palette.of(context);
    final color = chip.signal ? palette.signal : palette.textMuted;
    return Container(
      constraints: BoxConstraints(
        maxWidth: chip.signal ? double.infinity : _chipMost,
      ),
      padding: const EdgeInsets.symmetric(horizontal: Space.s, vertical: 2),
      decoration: BoxDecoration(
        border: Border.all(
          color: chip.signal
              ? palette.signal.withValues(alpha: 0.6)
              : palette.hairline,
        ),
        borderRadius: BorderRadius.circular(999),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (chip.dot case final dot?) ...[
            Dot(color: dot, size: 6),
            const SizedBox(width: Space.xs),
          ],
          Flexible(
            child: Text(
              chip.text,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TypeScale.of(context).caption.copyWith(color: color),
            ),
          ),
        ],
      ),
    );
  }
}

/// A commit that landed for an item, in green: its message and how to
/// copy it on hover (a long press on touch); a click or tap copies its
/// hash, and it says Copied for a moment.
class _LandedChip extends StatefulWidget {
  const _LandedChip({required this.chip, required this.landed});

  final ChecklistChip chip;
  final Landed landed;

  @override
  State<_LandedChip> createState() => _LandedChipState();
}

class _LandedChipState extends State<_LandedChip> {
  Timer? _copied;

  @override
  void dispose() {
    _copied?.cancel();
    super.dispose();
  }

  void _copy() {
    copyCode(context, widget.landed.hash);
    _copied?.cancel();
    setState(
      () => _copied = Timer(copiedFor, () {
        if (mounted) setState(() => _copied = null);
      }),
    );
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final green = agentColor('green');
    final caption = TypeScale.of(context).caption.copyWith(color: green);
    final touch = touchFirst(context);
    final how = touch ? 'Tap to copy' : 'Click to copy';
    final message = widget.landed.message;
    return HoverCard(
      holdToShow: touch,
      card: (context) => Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (message.isNotEmpty) Text(message),
          Text(
            how,
            style: TextStyles.caption.copyWith(color: palette.textFaint),
          ),
        ],
      ),
      child: Semantics(
        button: true,
        label: [widget.chip.text, if (message.isNotEmpty) message].join(', '),
        hint: how,
        excludeSemantics: true,
        onTap: _copy,
        child: Pressable(
          onTap: _copy,
          // A finger's height to press on touch, the pill as it is.
          builder: (context, hovered) => ConstrainedBox(
            constraints: BoxConstraints(minHeight: touch ? Touch.target : 0),
            child: Center(
              widthFactor: 1,
              child: Container(
                constraints: const BoxConstraints(maxWidth: _chipMost),
                padding: const EdgeInsets.symmetric(
                  horizontal: Space.s,
                  vertical: 2,
                ),
                decoration: BoxDecoration(
                  color: hovered ? green.withValues(alpha: 0.08) : null,
                  border: Border.all(color: green.withValues(alpha: 0.6)),
                  borderRadius: BorderRadius.circular(999),
                ),
                child: Text.rich(
                  _copied != null
                      ? TextSpan(text: 'Copied', style: caption)
                      : _chipSpan(widget.chip, caption),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// A row's words and as many of its [chips] as fit after them: the chips
/// give way from the end before the words are cut. One on the person
/// (Asked 2 h ago) stays all the same, the words cut to make room for it.
class _WordsAndChips extends StatelessWidget {
  const _WordsAndChips({required this.words, required this.chips});

  final Text words;
  final List<ChecklistChip> chips;

  static const _gap = Space.xs + 2;

  @override
  Widget build(BuildContext context) {
    final scaler = MediaQuery.textScalerOf(context);
    final caption = TypeScale.of(context).caption;
    double widthOf(InlineSpan span) {
      final painter = TextPainter(
        text: span,
        textDirection: TextDirection.ltr,
        textScaler: scaler,
        maxLines: 1,
      )..layout();
      final width = painter.width;
      painter.dispose();
      return width;
    }

    return LayoutBuilder(
      builder: (context, constraints) {
        final room = constraints.maxWidth;
        final wordsWidth = widthOf(
          words.textSpan ?? TextSpan(text: words.data, style: words.style),
        );
        double chipWidth(ChecklistChip chip) => math.min(
          chip.signal ? double.infinity : _chipMost,
          widthOf(_chipSpan(chip, caption)) +
              2 * Space.s +
              2 +
              (chip.dot == null ? 0 : 6 + Space.xs),
        );
        final kept = chips.where((chip) => chip.signal).toList();
        var used =
            math.min(wordsWidth, room) +
            [for (final chip in kept) _gap + chipWidth(chip)]
                .fold(0.0, (a, b) => a + b);
        final shown = <ChecklistChip>{...kept};
        for (final chip in chips) {
          if (chip.signal) continue;
          final width = _gap + chipWidth(chip);
          if (used + width > room) break;
          used += width;
          shown.add(chip);
        }
        // Those that stay share at most three fifths of the room, cut
        // with … past their share.
        final keptMost = kept.isEmpty
            ? _chipMost
            : math.max(0.0, room * 0.6 / kept.length - _gap);
        return Row(
          children: [
            Expanded(child: words),
            for (final chip in chips.where(shown.contains)) ...[
              const SizedBox(width: _gap),
              chip.signal
                  ? ConstrainedBox(
                      constraints: BoxConstraints(maxWidth: keptMost),
                      child: _Chip(chip),
                    )
                  : _Chip(chip),
            ],
          ],
        );
      },
    );
  }
}

/// An item on one line, in a wide pane: its number, mark, words and chips,
/// the owner's face when it's someone else's, Answer when it was asked
/// about, and its age. A click opens it.
class _WideRow extends StatelessWidget {
  const _WideRow({
    required this.item,
    required this.group,
    required this.store,
    required this.agentId,
    required this.now,
    required this.goal,
    required this.highlighted,
    required this.onOpen,
    this.reference,
    this.waitSaid = false,
  });

  final ChecklistItem item;
  final ChecklistGroup group;
  final WorkspaceStore store;
  final String agentId;
  final DateTime now;
  final Goal? goal;

  /// The keys' highlight is on it.
  final bool highlighted;
  final VoidCallback onOpen;

  /// On a team's checklist, whose list it's on in place of its number
  /// ("Pericolo's #287"), and its owner's face whoever that is.
  final String? reference;

  /// Under a heading that says what it waits on: its wait isn't said again.
  final bool waitSaid;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final caption = TypeScale.of(context).caption;
    final faint = caption.copyWith(
      color: palette.textFaint,
      fontFeatures: const [FontFeature.tabularFigures()],
    );
    final waiting = group == ChecklistGroup.waiting;
    final finished = group == ChecklistGroup.done;
    final reference = this.reference;
    final otherOwner =
        reference != null || (item.owner.isNotEmpty && item.owner != agentId);
    final ownerId = item.owner.isEmpty ? agentId : item.owner;
    final owner = otherOwner ? store.agent(ownerId) : null;
    final question = waiting && _asked(item)
        ? _questionOf(store, item, agentId)
        : null;
    final words = Text.rich(
      FindHighlight.markText(
        context,
        item.text,
        TypeScale.of(context).body.copyWith(
          color: finished ? palette.textMuted : palette.text,
          decoration: item.status == ChecklistStatus.CHECKLIST_STATUS_DROPPED
              ? TextDecoration.lineThrough
              : null,
          decorationColor: palette.textMuted,
        ),
      ),
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
    );
    return Semantics(
      container: true,
      button: true,
      selected: highlighted,
      child: Pressable(
        onTap: onOpen,
        builder: (context, hovered) => Container(
          // A finger's height on touch.
          constraints: BoxConstraints(
            minHeight: touchFirst(context) ? Touch.target : 38,
          ),
          padding: const EdgeInsets.symmetric(horizontal: Space.l),
          decoration: BoxDecoration(
            color: highlighted
                ? palette.selected
                : hovered
                ? palette.hover
                : waiting
                ? palette.signal.withValues(alpha: 0.06)
                : null,
            border: Border(bottom: BorderSide(color: palette.hairline)),
          ),
          child: Row(
            children: [
              // At least their columns; wider with large text, never broken.
              ConstrainedBox(
                constraints: reference == null
                    ? const BoxConstraints(minWidth: Space.xl + Space.s)
                    : const BoxConstraints(
                        minWidth: _referenceWidth,
                        maxWidth: _referenceWidth + Space.xl,
                      ),
                child: Padding(
                  padding: const EdgeInsets.only(right: Space.s),
                  child: Unselectable(
                    child: Text(
                      reference ?? '#${item.id}',
                      softWrap: false,
                      overflow: TextOverflow.ellipsis,
                      style: reference == null
                          ? faint
                          : faint.copyWith(color: palette.textMuted),
                    ),
                  ),
                ),
              ),
              StatusMark(status: item.status),
              const SizedBox(width: Space.s + 2),
              Expanded(
                child: _WordsAndChips(
                  words: words,
                  chips: checklistChips(
                    item,
                    group: group,
                    goal: goal,
                    agentId: agentId,
                    workspace: store.workspace,
                    now: now,
                    waitSaid: waitSaid,
                  ),
                ),
              ),
              if (otherOwner) ...[
                const SizedBox(width: Space.s),
                Unselectable(
                  child: Semantics(
                    label: owner?.name ?? ownerId,
                    child: owner == null
                        ? const UnknownCharacter(size: 20)
                        : AgentCharacter(agent: owner, size: 20),
                  ),
                ),
              ],
              if (question != null) ...[
                const SizedBox(width: Space.s),
                Unselectable(
                  child: Button(
                    label: 'Answer',
                    filled: true,
                    onPressed: () => _answerQuestion(context, question),
                  ),
                ),
              ],
              ConstrainedBox(
                constraints: const BoxConstraints(
                  minWidth: Space.xl + Space.xs,
                ),
                child: Padding(
                  padding: const EdgeInsets.only(left: Space.xs),
                  child: Unselectable(
                    child: Text(
                      shortAge(item.created.toInt(), now),
                      textAlign: TextAlign.end,
                      softWrap: false,
                      style: faint,
                    ),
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

/// Opens the card asking about an item, in its conversation.
void _answerQuestion(
  BuildContext context,
  ({String agentId, int seq}) question,
) {
  final backend = AppScope.of(context);
  fireAndLog(() async {
    await backend.selectAgent(question.agentId);
    backend.reveal.reachSeq(question.agentId, question.seq);
  }());
}

/// A group's band over its one-line rows, held at the top while its rows
/// scroll under it: its mark, word and count; folded, what it holds and a
/// chevron, and a click unfolds it.
class _Band extends StatelessWidget {
  const _Band({
    required this.group,
    required this.count,
    this.summary,
    this.open,
    this.onToggle,
    this.found = 0,
    this.indent = Space.xl + Space.s,
  });

  final ChecklistGroup group;
  final int count;

  /// How far in its mark is: over its rows' marks, past their numbers.
  final double indent;

  /// Folding groups: what it holds ("12 · 3 with a date").
  final String? summary;
  final bool? open;
  final VoidCallback? onToggle;

  /// Matches of a find inside it while it's folded.
  final int found;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final caption = TypeScale.of(context).caption;
    final summary = this.summary;
    final onToggle = this.onToggle;
    final row = Container(
      constraints: BoxConstraints(
        minHeight: onToggle != null && touchFirst(context) ? Touch.target : 34,
      ),
      padding: const EdgeInsets.symmetric(horizontal: Space.l),
      decoration: BoxDecoration(
        color: palette.sidebar,
        border: Border(bottom: BorderSide(color: palette.hairline)),
      ),
      child: LayoutBuilder(
        builder: (context, constraints) => Row(
          children: [
            SizedBox(width: indent),
            ExcludeSemantics(child: StatusMark(status: group.mark)),
            const SizedBox(width: Space.s + 2),
            // Not flexible, so what it holds takes the rest of the row and
            // the chevron ends it; as wide as its words, up to 220 points as
            // they are at the standard size, never most of the row.
            ConstrainedBox(
              constraints: BoxConstraints(
                maxWidth: math.min(
                  MediaQuery.textScalerOf(context).scale(220),
                  math.max(0.0, constraints.maxWidth - indent - 80),
                ),
              ),
              child: Text(
                group.word,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TypeScale.of(context).label.copyWith(
                  color: group == ChecklistGroup.waiting
                      ? palette.signal
                      : palette.text,
                  fontWeight: FontWeight.w600,
                ),
              ),
            ),
            const SizedBox(width: Space.s),
            Expanded(
              child: Unselectable(
                child: Text(
                  summary == null
                      ? '$count'
                      : found == 0
                      ? summary
                      : '$summary · $found found',
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: caption.copyWith(
                    color: palette.textFaint,
                    fontFeatures: const [FontFeature.tabularFigures()],
                  ),
                ),
              ),
            ),
            if (onToggle != null) ...[
              const SizedBox(width: Space.s),
              Chevron(color: palette.textFaint, down: open ?? false),
            ],
          ],
        ),
      ),
    );
    if (onToggle == null) return Semantics(header: true, child: row);
    return Semantics(
      button: true,
      expanded: open,
      child: Pressable(onTap: onToggle, builder: (context, _) => row),
    );
  }
}

/// One of an opened item's properties: its name, then its value.
class _Property extends StatelessWidget {
  const _Property(this.name, this.value);

  final String name;
  final Widget value;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final label = Text(
      name,
      style: TypeScale.of(context).caption.copyWith(color: palette.textFaint),
    );
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: Space.xs + 1),
      // At accessibility sizes the name goes over its value, each whole.
      child: _largeText(context)
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [label, value],
            )
          : Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                SizedBox(width: 104, child: label),
                Expanded(child: value),
              ],
            ),
    );
  }
}

/// An item opened: its words, what it waits on or its note, Answer when
/// it was asked about, its activity and a field to reply on it; its
/// properties (Status, Waiting for, Since, Next reminder, Owner, Goal,
/// Added) down the right when there's room, else above its activity.
/// [onBack] goes back to the list: Back when it's in the list's place, a
/// close button beside it.
class _ItemPage extends StatelessWidget {
  const _ItemPage({
    super.key,
    required this.item,
    required this.group,
    required this.goal,
    required this.agentId,
    required this.store,
    required this.now,
    required this.onBack,
    required this.inPlace,
    this.team,
  });

  final ChecklistItem item;
  final ChecklistGroup group;
  final Goal? goal;
  final String agentId;
  final WorkspaceStore store;
  final DateTime now;
  final VoidCallback onBack;

  /// Opened from a lead's team checklist: the lead's id. Its crumb names
  /// the team, and Checklist says whose list it's on.
  final String? team;

  /// In the list's place, with Back; else beside it, with a close button.
  final bool inPlace;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final caption = type.caption;
    final workspace = store.workspace;
    String nameOf(String id) => store.agent(id)?.name ?? id;
    final owner = item.owner.isEmpty ? agentId : item.owner;
    final checklistName = nameOf(agentId);
    final question = group == ChecklistGroup.waiting && _asked(item)
        ? _questionOf(store, item, agentId)
        : null;
    final request = group == ChecklistGroup.waiting
        ? item.requests.firstOrNull
        : null;
    final detail = switch (group) {
      // The request's box says it.
      ChecklistGroup.waiting when request != null => '',
      ChecklistGroup.waiting => waitingForYouWords(
        item,
        checklistAgentId: agentId,
        workspace: workspace,
        now: now,
        onItsPage: true,
      ),
      ChecklistGroup.blocked =>
        item.blockedOn.isEmpty &&
                item.blockedKind == BlockedKind.BLOCKED_KIND_UNSPECIFIED
            ? ''
            : waitingWords(
                kind: item.blockedKind,
                blockedOn: item.blockedOn,
                ref: item.blockedRef,
                sinceMs: item.blockedSinceMs.toInt(),
                retryAtMs: item.retryAtMs.toInt(),
                reaskAtMs: item.reaskAtMs.toInt(),
                dismissedMs: item.dismissedMs.toInt(),
                hasPendingAsk: item.hasPendingAsk,
                agentId: owner,
                checklistAgentId: agentId,
                workspace: workspace,
                now: now,
              ).text,
      ChecklistGroup.parked => resumesWords(item, now),
      _ => '',
    };
    final note = item.note;
    final value = type.body.copyWith(color: palette.text);
    Widget who(String id) {
      final agent = store.agent(id);
      return Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          agent == null
              ? const UnknownCharacter(size: 18)
              : AgentCharacter(agent: agent, size: 18),
          const SizedBox(width: Space.xs + 2),
          Flexible(child: Text(agent?.name ?? id, style: value)),
        ],
      );
    }

    final blocked = item.status == ChecklistStatus.CHECKLIST_STATUS_BLOCKED;
    final person = onThePerson(item);
    final sinceMs = item.blockedSinceMs.toInt();
    final next = switch (item.blockedKind) {
      BlockedKind.BLOCKED_KIND_EXTERNAL => item.retryAtMs.toInt(),
      _ => item.reaskAtMs.toInt(),
    };
    final properties = <Widget>[
      _Property(
        'Status',
        Row(
          children: [
            StatusMark(status: item.status),
            const SizedBox(width: Space.s),
            Flexible(
              child: Text(
                person ? 'Waiting for you' : statusLabel(item.status),
                style: value,
              ),
            ),
          ],
        ),
      ),
      if (blocked && (person || detail.isNotEmpty))
        _Property(
          'Waiting for',
          person
              ? Text('You', style: value)
              : item.blockedKind == BlockedKind.BLOCKED_KIND_AGENT
              ? who(item.blockedRef)
              : Text(_waitShort(detail), style: value),
        ),
      if (blocked && sinceMs > 0)
        _Property(
          'Since',
          Text(
            '${logTime(DateTime.fromMillisecondsSinceEpoch(sinceMs), now: now)}'
            ' · ${formatAge(sinceMs, now)}',
            style: value,
          ),
        ),
      if (blocked && next > now.millisecondsSinceEpoch)
        _Property('Next reminder', Text(atTime(next, now), style: value)),
      if (resumesWords(item, now).isNotEmpty)
        _Property(
          'Resumes',
          Text(atTime(item.retryAtMs.toInt(), now), style: value),
        ),
      _Property(
        'Owner',
        item.owner.isEmpty
            ? Text(
                'Unassigned',
                style: value.copyWith(color: palette.textMuted),
              )
            : who(item.owner),
      ),
      if (item.requests.firstOrNull case final request?
          when request.stepsTotal > 0)
        _Property('Request', Text(stepsDoneWords(request), style: value)),
      if (team != null)
        _Property('Checklist', Text("$checklistName's", style: value)),
      if (item.landed.isNotEmpty)
        _Property(
          'Landed',
          Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              for (final landed in item.landed)
                Text.rich(
                  TextSpan(
                    children: [
                      _chipSpan(
                        ChecklistChip(shortHash(landed.hash), landed: landed),
                        value,
                      ),
                      TextSpan(
                        text:
                            ' · ${logTime(DateTime.fromMillisecondsSinceEpoch(landed.atMs.toInt()), now: now)}',
                      ),
                    ],
                  ),
                  style: value,
                ),
            ],
          ),
        ),
      if (goal case final goal?)
        _Property(
          'Goal',
          Align(
            alignment: Alignment.centerLeft,
            child: _Chip(
              ChecklistChip(
                'G${goal.id}: ${shortened(goal.text, 24)}',
                dot: goalColor(goal.id),
              ),
            ),
          ),
        ),
    ];
    final footnote = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(
          addedWords(item, store: store, now: now),
          style: caption.copyWith(color: palette.textMuted),
        ),
        const SizedBox(height: Space.xs),
        Text(
          "Only ${nameOf(owner)} changes this item's status. Reply to tell "
          '${nameOf(owner)} what to do.',
          style: caption.copyWith(color: palette.textFaint),
        ),
      ],
    );
    final top = Row(
      children: [
        if (inPlace) ...[
          GlyphButton(
            label: 'Back to the checklist',
            active: false,
            onTap: onBack,
            glyph: (color) =>
                ExtensionGlyph(icon: 'arrow-left', name: 'Back', color: color),
          ),
          const SizedBox(width: Space.xs),
        ],
        Expanded(
          child: Unselectable(
            child: Text(
              switch (team) {
                final team? =>
                  "${nameOf(team)}'s team › "
                      '${teamReference(item, lead: team, store: store)}',
                null => "$checklistName's checklist › #${item.id}",
              },
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: caption.copyWith(color: palette.textFaint),
            ),
          ),
        ),
        if (!inPlace)
          GlyphButton(
            label: 'Close #${item.id}',
            active: false,
            onTap: onBack,
            glyph: (color) => ExtensionGlyph(icon: 'x', name: '', color: color),
          ),
      ],
    );
    Widget main(bool besideProperties) => ListView(
      padding: const EdgeInsets.fromLTRB(Space.m, Space.s, Space.m, Space.l),
      children: [
        top,
        const SizedBox(height: Space.s),
        Glow(
          store: AppScope.of(context).highlights,
          matches: (key) => key == 'checklist_item:$agentId#${item.id}',
          side: AxisDirection.left,
          child: ScrolledSelection(
            child: Text(
              item.text,
              style: type.emphasis.copyWith(
                color: palette.text,
                decoration:
                    item.status == ChecklistStatus.CHECKLIST_STATUS_DROPPED
                    ? TextDecoration.lineThrough
                    : null,
              ),
            ),
          ),
        ),
        if (detail.isNotEmpty || note.isNotEmpty)
          Padding(
            padding: const EdgeInsets.only(top: Space.s),
            child: ScrolledSelection(
              child: Text(
                [
                  if (detail.isNotEmpty) detail,
                  if (note.isNotEmpty) note,
                ].join('\n'),
                style: type.body.copyWith(color: palette.textMuted),
              ),
            ),
          ),
        if (item.chain.isNotEmpty)
          Padding(
            padding: const EdgeInsets.only(top: Space.s),
            child: ChecklistChain(item: item, store: store),
          ),
        if (request != null)
          Padding(
            padding: const EdgeInsets.only(top: Space.s),
            child: _RequestBox(
              request: request,
              store: store,
              now: now,
              onAnswer: question == null
                  ? null
                  : () => _answerQuestion(context, question),
            ),
          )
        else if (question != null)
          Padding(
            padding: const EdgeInsets.only(top: Space.s),
            child: Align(
              alignment: Alignment.centerLeft,
              child: Button(
                label: 'Answer',
                filled: true,
                onPressed: () => _answerQuestion(context, question),
              ),
            ),
          ),
        if (!besideProperties) ...[
          const SizedBox(height: Space.m),
          ...properties,
          const SizedBox(height: Space.xs),
          footnote,
        ],
        const SizedBox(height: Space.m),
        Text(
          'Activity',
          style: caption.copyWith(
            color: palette.textFaint,
            fontWeight: FontWeight.w500,
          ),
        ),
        const SizedBox(height: Space.xs),
        ScrolledSelection(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              for (final update in item.log)
                _LogLine(update: update, store: store),
            ],
          ),
        ),
        const SizedBox(height: Space.s),
        ChecklistReply(
          key: ValueKey('reply:$agentId#${item.id}'),
          checklistAgentId: agentId,
          itemId: item.id,
          owner: item.owner,
        ),
      ],
    );
    return ColoredBox(
      color: palette.canvas,
      child: LayoutBuilder(
        builder: (context, constraints) {
          // The properties' column beside the words only while it holds
          // them at the standard size.
          if (constraints.maxWidth < 600 || _largeText(context)) {
            return main(false);
          }
          return Row(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Expanded(child: main(true)),
              Container(
                width: 240,
                decoration: BoxDecoration(
                  border: Border(left: BorderSide(color: palette.hairline)),
                ),
                child: ListView(
                  padding: const EdgeInsets.all(Space.m),
                  children: [
                    ...properties,
                    const SizedBox(height: Space.s),
                    Container(
                      padding: const EdgeInsets.only(top: Space.s),
                      decoration: BoxDecoration(
                        border: Border(
                          top: BorderSide(color: palette.hairline),
                        ),
                      ),
                      child: footnote,
                    ),
                  ],
                ),
              ),
            ],
          );
        },
      ),
    );
  }
}

/// Whose list [item] is on, on [lead]'s team checklist: "#647" on the
/// lead's own, "Pericolo's #287" on another's.
String teamReference(
  ChecklistItem item, {
  required String lead,
  required WorkspaceStore store,
}) {
  if (item.list.isEmpty || item.list == lead) return '#${item.id}';
  return "${store.agent(item.list)?.name ?? item.list}'s #${item.id}";
}

/// The request an item waiting for the person is about, on its page: who
/// asked, its title, when, how far it's got, and Answer, which opens it
/// as Needs you does.
class _RequestBox extends StatelessWidget {
  const _RequestBox({
    required this.request,
    required this.store,
    required this.now,
    required this.onAnswer,
  });

  final ItemRequest request;
  final WorkspaceStore store;
  final DateTime now;

  /// Null when no card is known to open.
  final VoidCallback? onAnswer;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final asker = store.agent(request.asker);
    final ms = request.askedMs.toInt();
    final line = [
      ms == 0
          ? '${asker?.name ?? request.asker} asked you'
          : '${asker?.name ?? request.asker} asked you ${formatAge(ms, now)}, '
                '${whenWords(ms, now)}',
      if (request.stepsTotal > 0) stepsDoneWords(request),
    ].join(' · ');
    final onAnswer = this.onAnswer;
    return Container(
      padding: const EdgeInsets.all(Space.m),
      decoration: BoxDecoration(
        color: palette.signal.withValues(alpha: 0.06),
        border: Border.all(color: palette.signal.withValues(alpha: 0.4)),
        borderRadius: BorderRadius.circular(Radii.panel),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Unselectable(
                child: asker == null
                    ? const UnknownCharacter(size: 18)
                    : AgentCharacter(agent: asker, size: 18),
              ),
              const SizedBox(width: Space.s),
              Expanded(
                child: ScrolledSelection(
                  child: Text(
                    request.title,
                    style: type.label.copyWith(
                      color: palette.text,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                ),
              ),
            ],
          ),
          const SizedBox(height: Space.xs),
          ScrolledSelection(
            child: Text(
              line,
              style: type.body.copyWith(color: palette.textMuted),
            ),
          ),
          if (onAnswer != null) ...[
            const SizedBox(height: Space.s),
            Align(
              alignment: Alignment.centerRight,
              child: Unselectable(
                child: Button(
                  label: 'Answer',
                  filled: true,
                  onPressed: onAnswer,
                ),
              ),
            ),
          ],
        ],
      ),
    );
  }
}

/// An item's page in the list's place: a phone's or Android's Back goes
/// back to the list, as Back to the checklist does, before it reaches the
/// pane. Only while the page shows on the page in front: one beside the
/// list, or under another page, leaves Back alone.
class _InPlaceBack extends StatefulWidget {
  const _InPlaceBack({
    required this.agentId,
    required this.itemId,
    required this.onBack,
    required this.child,
  });

  final String agentId;
  final int itemId;
  final VoidCallback onBack;
  final Widget child;

  @override
  State<_InPlaceBack> createState() => _InPlaceBackState();
}

class _InPlaceBackState extends State<_InPlaceBack> {
  PhoneBack? _back;
  var _current = true;
  BackHandle? _handle;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final back = PhoneBack.maybeOf(context);
    final current = ModalRoute.of(context)?.isCurrent ?? true;
    if (!identical(back, _back) || current != _current) {
      _back = back;
      _current = current;
      _hold();
    }
  }

  @override
  void didUpdateWidget(_InPlaceBack old) {
    super.didUpdateWidget(old);
    if (old.agentId != widget.agentId || old.itemId != widget.itemId) _hold();
  }

  void _hold() {
    _handle?.release();
    _handle = null;
    final back = _back;
    if (back == null || !_current) return;
    final agentId = widget.agentId;
    final itemId = widget.itemId;
    _handle = back.registerNavigation(
      CallbackBackToken(
        onBack: () {
          if (mounted && widget.agentId == agentId && widget.itemId == itemId) {
            widget.onBack();
          }
        },
      ),
    );
  }

  @override
  void dispose() {
    _handle?.release();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => widget.child;
}

/// How many of a folded column a board shows before Show all.
const _boardNewest = 5;

/// The checklist as a board, expanded: a column per group in the list's
/// order, each card opening its item. Parked and Done show their newest
/// five, with Show all. Cards don't move: only the agent changes status.
class _Board extends StatefulWidget {
  const _Board({
    required this.grouped,
    required this.goals,
    required this.agentId,
    required this.store,
    required this.now,
    required this.onOpen,
  });

  final Map<ChecklistGroup, List<ChecklistItem>> grouped;
  final Map<int, Goal> goals;
  final String agentId;
  final WorkspaceStore store;
  final DateTime now;
  final ValueChanged<int> onOpen;

  @override
  State<_Board> createState() => _BoardState();
}

class _BoardState extends State<_Board> {
  final _all = <ChecklistGroup>{};

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final caption = TypeScale.of(context).caption;
    return ListView(
      scrollDirection: Axis.horizontal,
      padding: const EdgeInsets.all(Space.s),
      children: [
        for (final group in ChecklistGroup.values)
          if (widget.grouped[group]!.isNotEmpty || !group.folds)
            Container(
              width: 272,
              margin: const EdgeInsets.only(right: Space.s),
              child: () {
                var items = widget.grouped[group]!;
                final cut = group.folds && !_all.contains(group);
                if (group.folds) {
                  items = [...items]
                    ..sort((a, b) => _changedMs(b).compareTo(_changedMs(a)));
                }
                final shown = cut ? items.take(_boardNewest).toList() : items;
                return Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Semantics(
                      header: true,
                      child: Padding(
                        padding: const EdgeInsets.symmetric(
                          horizontal: Space.xs,
                          vertical: Space.s,
                        ),
                        child: Row(
                          children: [
                            ExcludeSemantics(
                              child: StatusMark(status: group.mark),
                            ),
                            const SizedBox(width: Space.s),
                            Flexible(
                              child: Text(
                                group.word,
                                style: TypeScale.of(context).label.copyWith(
                                  color: group == ChecklistGroup.waiting
                                      ? palette.signal
                                      : palette.text,
                                  fontWeight: FontWeight.w600,
                                ),
                              ),
                            ),
                            const SizedBox(width: Space.xs + 2),
                            Text(
                              '${items.length}',
                              style: caption.copyWith(color: palette.textFaint),
                            ),
                          ],
                        ),
                      ),
                    ),
                    Expanded(
                      child: ListView(
                        children: [
                          for (final item in shown)
                            _Card(
                              item: item,
                              group: group,
                              goal: widget.goals[item.goal],
                              agentId: widget.agentId,
                              store: widget.store,
                              now: widget.now,
                              onOpen: () => widget.onOpen(item.id),
                            ),
                          if (cut && items.length > _boardNewest)
                            Align(
                              alignment: Alignment.centerLeft,
                              child: Button(
                                label: 'Show all ${items.length}',
                                onPressed: () =>
                                    setState(() => _all.add(group)),
                              ),
                            ),
                        ],
                      ),
                    ),
                  ],
                );
              }(),
            ),
      ],
    );
  }
}

/// An item on the board: its words, chips, number and the owner's face
/// when it's someone else's. A click opens it.
class _Card extends StatelessWidget {
  const _Card({
    required this.item,
    required this.group,
    required this.goal,
    required this.agentId,
    required this.store,
    required this.now,
    required this.onOpen,
  });

  final ChecklistItem item;
  final ChecklistGroup group;
  final Goal? goal;
  final String agentId;
  final WorkspaceStore store;
  final DateTime now;
  final VoidCallback onOpen;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final caption = TypeScale.of(context).caption;
    final otherOwner = item.owner.isNotEmpty && item.owner != agentId;
    final owner = otherOwner ? store.agent(item.owner) : null;
    final waiting = group == ChecklistGroup.waiting;
    final chips = checklistChips(
      item,
      group: group,
      goal: goal,
      agentId: agentId,
      workspace: store.workspace,
      now: now,
    );
    return Semantics(
      button: true,
      child: Pressable(
        onTap: onOpen,
        builder: (context, hovered) => Container(
          margin: const EdgeInsets.only(bottom: Space.s),
          padding: const EdgeInsets.all(Space.s + 2),
          decoration: BoxDecoration(
            color: hovered
                ? palette.hover
                : waiting
                ? palette.signal.withValues(alpha: 0.06)
                : palette.sidebar,
            border: Border.all(
              color: waiting
                  ? palette.signal.withValues(alpha: 0.4)
                  : palette.hairline,
            ),
            borderRadius: BorderRadius.circular(Radii.panel),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Text(
                item.text,
                maxLines: 3,
                overflow: TextOverflow.ellipsis,
                style: TypeScale.of(context).body.copyWith(
                  color: group == ChecklistGroup.done
                      ? palette.textMuted
                      : palette.text,
                  decoration:
                      item.status == ChecklistStatus.CHECKLIST_STATUS_DROPPED
                      ? TextDecoration.lineThrough
                      : null,
                ),
              ),
              if (chips.isNotEmpty) ...[
                const SizedBox(height: Space.s),
                Wrap(
                  spacing: Space.xs,
                  runSpacing: Space.xs,
                  children: [for (final chip in chips) _Chip(chip)],
                ),
              ],
              const SizedBox(height: Space.s),
              Row(
                children: [
                  Text(
                    '#${item.id}',
                    style: caption.copyWith(
                      color: palette.textFaint,
                      fontFeatures: const [FontFeature.tabularFigures()],
                    ),
                  ),
                  const Spacer(),
                  if (otherOwner)
                    Semantics(
                      label: owner?.name ?? item.owner,
                      child: owner == null
                          ? const UnknownCharacter(size: 18)
                          : AgentCharacter(agent: owner, size: 18),
                    ),
                ],
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// List or Board, at the top of an expanded checklist.
class _LayoutSwitch extends StatelessWidget {
  const _LayoutSwitch({required this.board, required this.onChanged});

  final bool board;
  final ValueChanged<bool> onChanged;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    // Its keys as set here, the first that's a key rather than a button.
    final keysHint =
        bindingsIn(
              AppScope.of(context).workspace.workspace,
              ShortcutAction.checklistLayout,
            )
            .where(
              (binding) =>
                  appliesHere(binding) && !binding.keys.startsWith('Mouse'),
            )
            .firstOrNull
            ?.keys;
    return Wrap(
      spacing: Space.xs,
      crossAxisAlignment: WrapCrossAlignment.center,
      children: [
        _SwitchChoice(
          label: 'List',
          selected: !board,
          onTap: () => onChanged(false),
        ),
        _SwitchChoice(
          label: 'Board',
          selected: board,
          onTap: () => onChanged(true),
        ),
        // The key's hint where there's a keyboard: on a touch device,
        // only while one is attached.
        ValueListenableBuilder(
          valueListenable: hardwareKeyboard,
          builder: (context, keyboard, _) =>
              (touchFirst(context) && !keyboard) || keysHint == null
              ? const SizedBox.shrink()
              : Padding(
                  padding: const EdgeInsets.only(left: Space.xs),
                  child: Text(
                    keysLabel(keysHint),
                    style: TypeScale.of(context).caption
                        .copyWith(color: palette.textFaint),
                  ),
                ),
        ),
      ],
    );
  }
}

/// The switches over a checklist: a lead's own items or its team's, and,
/// expanded, List or Board.
class _SwitchBar extends StatelessWidget {
  const _SwitchBar({this.scope, this.layout});

  final Widget? scope;
  final Widget? layout;

  @override
  Widget build(BuildContext context) {
    final scope = this.scope;
    final layout = this.layout;
    // Each as wide as its words; the second goes under the first where
    // the two don't fit side by side.
    return Padding(
      padding: const EdgeInsets.fromLTRB(Space.s, Space.s, Space.s, 0),
      child: SizedBox(
        width: double.infinity,
        child: Wrap(
          alignment: WrapAlignment.spaceBetween,
          crossAxisAlignment: WrapCrossAlignment.center,
          spacing: Space.s,
          runSpacing: Space.xs,
          children: [?scope, ?layout],
        ),
      ),
    );
  }
}
