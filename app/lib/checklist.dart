// An agent's checklist: its goals and items, as the Checklist extension's
// panel shows them.
import 'dart:math' as math;

import 'package:flutter/rendering.dart' show CustomSemanticsAction;
import 'package:flutter/services.dart' show KeyDownEvent, LogicalKeyboardKey;
import 'package:flutter/widgets.dart';

import 'agent_menu.dart' show showFloating;
import 'characters/character.dart';
import 'checklist_reply.dart' show ChecklistReply;
import 'open_place.dart' show OpenItem, openTarget;
import 'backend.dart';
import 'controls.dart';
import 'find.dart';
import 'forms.dart' show FormFrame;
import 'highlights.dart';
import 'identity.dart';
import 'mobile/metrics.dart';
import 'mobile/input.dart' show InputKind;
import 'mobile/popover.dart' show popoverHere, presentPopover;
import 'mobile/presentation.dart' show SheetAction, showActions, showPanel;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'state.dart';
import 'selection.dart';
import 'extensions.dart';
import 'usage.dart' show formatAge;

/// The groups a checklist's items are listed in, in this order: what waits
/// for the person, what's moving, what's stuck on something else, what's
/// still to start, then the parked and finished ones, folded.
enum ChecklistGroup {
  waiting('Waiting for you', ChecklistStatus.CHECKLIST_STATUS_BLOCKED),
  inProgress('In progress', ChecklistStatus.CHECKLIST_STATUS_IN_PROGRESS),
  blocked('Blocked', ChecklistStatus.CHECKLIST_STATUS_BLOCKED),
  open('Open', ChecklistStatus.CHECKLIST_STATUS_OPEN),
  parked('Parked', ChecklistStatus.CHECKLIST_STATUS_PARKED),
  done('Done', ChecklistStatus.CHECKLIST_STATUS_DONE);

  const ChecklistGroup(this.word, this.mark);

  /// Its heading's word.
  final String word;

  /// The mark beside its word, so the headings are the marks' legend.
  final ChecklistStatus mark;

  /// Listed as one row that unfolds in place.
  bool get folds => this == parked || this == done;
}

/// Whether [item] is blocked on the person's decision or action.
bool onThePerson(ChecklistItem item) =>
    item.status == ChecklistStatus.CHECKLIST_STATUS_BLOCKED &&
    (item.waitsOnPerson ||
        item.blockedKind == BlockedKind.BLOCKED_KIND_PERSON_DECISION ||
        item.blockedKind == BlockedKind.BLOCKED_KIND_PERSON_ACTION ||
        (item.blockedKind == BlockedKind.BLOCKED_KIND_UNSPECIFIED &&
            item.blockedOn == 'person'));

ChecklistGroup groupOf(ChecklistItem item) => switch (item.status) {
  ChecklistStatus.CHECKLIST_STATUS_DONE ||
  ChecklistStatus.CHECKLIST_STATUS_DROPPED => ChecklistGroup.done,
  ChecklistStatus.CHECKLIST_STATUS_PARKED => ChecklistGroup.parked,
  ChecklistStatus.CHECKLIST_STATUS_IN_PROGRESS => ChecklistGroup.inProgress,
  ChecklistStatus.CHECKLIST_STATUS_BLOCKED =>
    onThePerson(item) ? ChecklistGroup.waiting : ChecklistGroup.blocked,
  _ => ChecklistGroup.open,
};

DateTime _dayOf(int ms) {
  final time = DateTime.fromMillisecondsSinceEpoch(ms);
  return DateTime(time.year, time.month, time.day);
}

/// When [item] was last changed: for a finished one, when it was finished.
int _changedMs(ChecklistItem item) =>
    (item.updated == 0 ? item.created : item.updated).toInt();

/// Whether parked [item] goes back to open by itself at a time to come.
bool _dated(ChecklistItem item, DateTime now) =>
    item.retryAtMs.toInt() > now.millisecondsSinceEpoch;

/// What folded Parked says after its word: "12 · 3 with a date".
String parkedSummary(List<ChecklistItem> parked, DateTime now) {
  final dated = parked.where((item) => _dated(item, now)).length;
  return dated == 0
      ? '${parked.length}'
      : '${parked.length} · $dated with a date';
}

/// What folded Done says after its word, by when each was finished: "2
/// today · 9 this week" (the last seven days), or how many in all when none
/// was finished this week.
String doneSummary(List<ChecklistItem> done, DateTime now) {
  final today = DateTime(now.year, now.month, now.day);
  final weekStart = DateTime(today.year, today.month, today.day - 6);
  var onDay = 0;
  var inWeek = 0;
  for (final item in done) {
    final day = _dayOf(_changedMs(item));
    if (day == today) onDay++;
    if (!day.isBefore(weekStart)) inWeek++;
  }
  final parts = [
    if (onDay > 0) '$onDay today',
    if (inWeek > onDay) '$inWeek this week',
  ];
  return parts.isEmpty ? '${done.length}' : parts.join(' · ');
}

/// Items added in one call share their millisecond: then by number, as
/// they were added (List.sort isn't stable past 32).
int _byAdded(ChecklistItem a, ChecklistItem b) {
  final added = a.created.compareTo(b.created);
  return added != 0 ? added : a.id.compareTo(b.id);
}

/// An agent's checklist, read-only: its goals, then its items in groups
/// ([ChecklistGroup]), each oldest first, Parked and Done folded. It opens
/// at the top; a goal's click shows only its items.
class ChecklistView extends StatefulWidget {
  const ChecklistView({
    super.key,
    required this.checklist,
    this.agentId = '',
    this.now,
  });

  final Checklist checklist;

  /// Whose checklist it is.
  final String agentId;

  /// What "today" is; the clock's time unless given.
  final DateTime? now;

  @override
  State<ChecklistView> createState() => _ChecklistViewState();
}

class _ChecklistViewState extends State<ChecklistView> {
  final _scroll = ScrollController();
  final _list = GlobalKey();
  final _focus = FocusNode(debugLabel: 'Checklist');

  /// Each item's group at the last build, by id, to spot one that moved.
  final _groups = <int, ChecklistGroup>{};

  /// Each item's place, to scroll to it when it's pointed at.
  final _itemKeys = <int, GlobalKey>{};

  /// The item last pointed at, and when: it opens, to its history and a
  /// reply, when the view gets to it.
  ({int id, DateTime at})? _opened;

  /// What points at items (Needs you's Show in checklist, an agent's
  /// highlight), and the last pointing this view went to.
  ValueNotifier<({List<String> keys, DateTime at})?>? _pointedAt;
  DateTime? _wentTo;

  /// The goal whose items alone show, if any. Like the folds, this pane's
  /// own, gone when it closes.
  int? _goal;

  /// The folded groups unfolded.
  final _unfolded = <ChecklistGroup>{};

  /// The item at the top of the view as the checklist changed, and how far
  /// down the view it was: put back there once laid out, so what the
  /// person reads doesn't move as a group above it grows.
  ({int id, double top})? _anchor;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final pointedAt = AppScope.of(context).highlights.pointedAt;
    if (pointedAt != _pointedAt) {
      _pointedAt?.removeListener(_pointed);
      _pointedAt = pointedAt..addListener(_pointed);
    }
  }

  @override
  void didUpdateWidget(ChecklistView old) {
    super.didUpdateWidget(old);
    if (old.checklist != widget.checklist) _holdPlace();
  }

  void _pointed() {
    if (mounted) setState(() {});
  }

  /// Find in the checklist (⌘F): its items' words and the notes they show,
  /// in the order they're listed, folded groups too.
  late final _find = LocalFind(
    placeholder: 'Search this checklist',
    items: () => [for (final item in _order) (item.id, _findText(item))],
    go: (id, _) {
      if (id is! int) return;
      final item = _order.where((item) => item.id == id).firstOrNull;
      if (item == null) return;
      final group = groupOf(item);
      if (group.folds && !_unfolded.contains(group)) {
        setState(() => _unfolded.add(group));
      }
      final index = _order.indexOf(item);
      _goTo(
        id,
        _order.length < 2 ? 0 : index / (_order.length - 1),
        glow: false,
      );
    },
  );

  /// Every item listed, folded ones too, in order.
  var _order = const <ChecklistItem>[];

  /// What find searches in [item]: its words, and its note where it shows.
  String _findText(ChecklistItem item) {
    final note = _shownNote(item, widget.now ?? DateTime.now());
    return note.isEmpty ? item.text : '${item.text}\n$note';
  }

  @override
  void dispose() {
    _pointedAt?.removeListener(_pointed);
    _find.dispose();
    _scroll.dispose();
    _focus.dispose();
    super.dispose();
  }

  /// The item of this checklist pointed at in the last few seconds and not
  /// gone to yet, if any.
  int? _target(Set<int> ids) {
    final pointed = _pointedAt?.value;
    if (pointed == null || pointed.at == _wentTo) return null;
    if (DateTime.now().difference(pointed.at) > const Duration(seconds: 10)) {
      return null;
    }
    final prefix = 'checklist_item:${widget.agentId}#';
    for (final key in pointed.keys) {
      if (!key.startsWith(prefix)) continue;
      final id = int.tryParse(key.substring(prefix.length));
      if (id != null && ids.contains(id)) {
        _wentTo = pointed.at;
        _opened = (id: id, at: pointed.at);
        return id;
      }
    }
    return null;
  }

  /// Scrolls item [id] into view once this frame is laid out. One not
  /// built yet (far down a long list) is near [fraction] of the way: the
  /// view goes there first and looks again.
  void _goTo(int id, double fraction, {int tries = 4, bool glow = true}) {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || !_scroll.hasClients) return;
      final place = _itemKeys[id]?.currentContext;
      if (place != null) {
        Scrollable.ensureVisible(place, alignment: 0.2);
        // Found (⌘F): it's marked, not glowed.
        if (!glow) return;
        // Glowing as it comes into view: what pointed at it glowed it
        // before the checklist was there (a phone's page still sliding
        // in), when no one could see it.
        final agent = AppScope.of(context).workspace.agent(widget.agentId);
        AppScope.of(context).highlights.glow(
          'checklist_item:${widget.agentId}#$id',
          [agentColor(agent?.color ?? 'slate')],
        );
        return;
      }
      if (tries == 0) return;
      final position = _scroll.position;
      position.jumpTo(position.maxScrollExtent * fraction.clamp(0.0, 1.0));
      _goTo(id, fraction, tries: tries - 1, glow: glow);
    });
  }

  /// How far down the list [id]'s row is, if it's laid out.
  double? _topOf(int id) {
    final list = _list.currentContext?.findRenderObject();
    final row = _itemKeys[id]?.currentContext?.findRenderObject();
    if (list is! RenderBox || row is! RenderBox) return null;
    if (!list.attached || !row.attached || !row.hasSize) return null;
    return row.localToGlobal(Offset.zero, ancestor: list).dy;
  }

  /// Notes the item at the top of the view, scrolled down, to put it back
  /// there once the changed checklist is laid out ([_restorePlace]).
  void _holdPlace() {
    if (!_scroll.hasClients || _scroll.offset <= 0) return;
    ({int id, double top})? top;
    for (final id in _itemKeys.keys) {
      final y = _topOf(id);
      if (y == null || y < 0) continue;
      if (top == null || y < top.top) top = (id: id, top: y);
    }
    if (top == null) return;
    _anchor = top;
    WidgetsBinding.instance.addPostFrameCallback((_) => _restorePlace());
  }

  void _restorePlace() {
    final anchor = _anchor;
    _anchor = null;
    if (anchor == null || !mounted || !_scroll.hasClients) return;
    final y = _topOf(anchor.id);
    if (y == null || y == anchor.top) return;
    final position = _scroll.position;
    position.jumpTo(
      (position.pixels + y - anchor.top).clamp(
        position.minScrollExtent,
        position.maxScrollExtent,
      ),
    );
  }

  void _filter(int? goal) {
    setState(() => _goal = goal);
    if (goal != null) _focus.requestFocus();
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final checklist = widget.checklist;
    final now = widget.now ?? DateTime.now();
    final store = AppScope.of(context).workspace;
    final agent = store.agent(widget.agentId);
    final goals = checklist.goals;
    if (_goal != null && !goals.any((goal) => goal.id == _goal)) _goal = null;
    // An item pointed at (Show in checklist) shows, its group unfolded and
    // the goal filter off if it hid it, and is scrolled to.
    final pointed = _target({for (final item in checklist.items) item.id});
    if (pointed != null) {
      final item = checklist.items.firstWhere((item) => item.id == pointed);
      if (_goal != null && item.goal != _goal) _goal = null;
      final group = groupOf(item);
      if (group.folds) _unfolded.add(group);
    }
    final goal = goals.where((goal) => goal.id == _goal).firstOrNull;
    final goalById = {for (final goal in goals) goal.id: goal};
    final goalsView = goals.isEmpty
        ? null
        : _Goals(
            checklist: checklist,
            agentId: widget.agentId,
            filter: _goal,
            onFilter: _filter,
          );
    final caption = TypeScale.of(context).caption;
    Widget addGoalButton() => Padding(
      padding: const EdgeInsets.only(top: Space.m),
      child: Align(
        alignment: Alignment.centerLeft,
        child: Button(
          label: 'Add goal…',
          onPressed: () => addGoal(context, widget.agentId),
        ),
      ),
    );
    if (checklist.items.isEmpty) {
      _order = const [];
      final name = agent?.name;
      return FindScope(
        target: _find,
        child: ListView(
          padding: const EdgeInsets.fromLTRB(Space.s, 0, Space.s, Space.l),
          children: [
            if (goalsView != null) ScrolledSelection(child: goalsView),
            Padding(
              padding: const EdgeInsets.fromLTRB(Space.s, Space.m, Space.s, 0),
              child: Text(
                name == null
                    ? 'Nothing on the checklist yet.'
                    : "Nothing on $name's checklist yet. When you ask $name "
                          'for something, it shows here until it\'s done, '
                          "with anything it's waiting for.",
                style: TypeScale.of(context).body
                    .copyWith(color: palette.textFaint),
              ),
            ),
            if (goals.isEmpty) addGoalButton(),
          ],
        ),
      );
    }
    final shown = [
      for (final item in checklist.items)
        if (_goal == null || item.goal == _goal) item,
    ];
    final grouped = {
      for (final group in ChecklistGroup.values) group: <ChecklistItem>[],
    };
    for (final item in shown) {
      grouped[groupOf(item)]!.add(item);
    }
    for (final items in grouped.values) {
      items.sort(_byAdded);
    }
    // Parked: those with a date first, soonest first.
    grouped[ChecklistGroup.parked]!.sort((a, b) {
      final aDated = _dated(a, now);
      final bDated = _dated(b, now);
      if (aDated != bDated) return aDated ? -1 : 1;
      if (aDated) {
        final soon = a.retryAtMs.compareTo(b.retryAtMs);
        if (soon != 0) return soon;
      }
      return _byAdded(a, b);
    });
    // Done: by the day each was finished, the newest day first.
    final doneDays = <DateTime, List<ChecklistItem>>{};
    for (final item in grouped[ChecklistGroup.done]!) {
      doneDays.putIfAbsent(_dayOf(_changedMs(item)), () => []).add(item);
    }
    final days = doneDays.keys.toList()..sort((a, b) => b.compareTo(a));
    final order = [
      for (final group in ChecklistGroup.values.take(5)) ...grouped[group]!,
      for (final day in days) ...doneDays[day]!,
    ];
    // An item that changed group since the last build eases into its new
    // place.
    final reduced = MediaQuery.disableAnimationsOf(context);
    final moved = <int>{
      for (final item in checklist.items)
        if (_groups[item.id] case final was?)
          if (was != groupOf(item)) item.id,
    };
    _groups
      ..clear()
      ..addAll({for (final item in checklist.items) item.id: groupOf(item)});
    _itemKeys.removeWhere(
      (id, _) => !checklist.items.any((item) => item.id == id),
    );
    _order = order;
    // What's found follows the items as they change.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _find.refresh();
    });
    if (pointed != null && order.any((item) => item.id == pointed)) {
      final index = order.indexWhere((item) => item.id == pointed);
      _goTo(pointed, order.length < 2 ? 0 : index / (order.length - 1));
    }
    final highlights = AppScope.of(context).highlights;
    // Selected where the pointer is at any zoom, however far it's
    // scrolled (ScrolledSelection), each item and heading on its own.
    // Copied, each item's lines on lines of their own, and the next item
    // on a line after it. Keyed by item and group: an item that changes
    // group starts fresh in its new place, easing in.
    Widget item(ChecklistItem item, ChecklistGroup group) => ScrolledSelection(
      key: ValueKey(item.id),
      child: CopyShape(
        lines: true,
        trail: '\n',
        // Kept as the item changes group, so a glow for the change plays
        // on at once; what's under it starts fresh in the new group.
        child: Glow(
          store: highlights,
          matches: (key) =>
              key == 'checklist_item:${widget.agentId}#${item.id}',
          side: AxisDirection.left,
          child: Arrival(
            key: ValueKey(group),
            animate: !reduced && moved.contains(item.id),
            child: LocalFindMarks(
              key: _itemKeys.putIfAbsent(item.id, GlobalKey.new),
              find: _find,
              itemKey: item.id,
              child: _Item(
                item: item,
                group: group,
                store: store,
                agentId: widget.agentId,
                now: now,
                goal: goalById[item.goal],
                openedAt: _opened?.id == item.id ? _opened?.at : null,
              ),
            ),
          ),
        ),
      ),
    );
    Widget heading(ChecklistGroup group, int count) => ScrolledSelection(
      child: Semantics(
        header: true,
        child: Padding(
          padding: const EdgeInsets.fromLTRB(
            Space.s,
            Space.m,
            Space.s,
            Space.xs,
          ),
          child: Row(
            children: [
              ExcludeSemantics(child: StatusMark(status: group.mark)),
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
              Unselectable(
                child: Text(
                  '$count',
                  style: caption.copyWith(
                    color: palette.textFaint,
                    fontFeatures: const [FontFeature.tabularFigures()],
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
    Widget folded(ChecklistGroup group, String summary) {
      final items = grouped[group]!;
      final open = _unfolded.contains(group);
      return Container(
        margin: const EdgeInsets.only(top: Space.s),
        padding: const EdgeInsets.only(top: Space.xs),
        decoration: BoxDecoration(
          border: Border(top: BorderSide(color: palette.hairline)),
        ),
        child: Semantics(
          button: true,
          expanded: open,
          child: Pressable(
            onTap: () => setState(
              () => open ? _unfolded.remove(group) : _unfolded.add(group),
            ),
            builder: (context, hovered) => Container(
              constraints: BoxConstraints(
                minHeight: isPhoneLayout(context) ? Touch.target : 32,
              ),
              padding: const EdgeInsets.symmetric(
                horizontal: Space.s,
                vertical: Space.xs,
              ),
              decoration: BoxDecoration(
                color: hovered ? palette.hover : null,
                borderRadius: BorderRadius.circular(Radii.control),
              ),
              child: Row(
                children: [
                  ExcludeSemantics(child: StatusMark(status: group.mark)),
                  const SizedBox(width: Space.s),
                  Text(
                    group.word,
                    style: TypeScale.of(context).label.copyWith(
                      color: palette.text,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  const SizedBox(width: Space.s),
                  Expanded(
                    // Folded while a find has matches in it: how many.
                    child: ValueListenableBuilder(
                      valueListenable: _find.marks,
                      builder: (context, marks, _) {
                        final query = marks.query.toLowerCase();
                        final found = open || query.isEmpty
                            ? 0
                            : items
                                  .where(
                                    (item) =>
                                        _findText(item)
                                            .toLowerCase()
                                            .contains(query),
                                  )
                                  .length;
                        return Text(
                          found == 0 ? summary : '$summary · $found found',
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: caption.copyWith(color: palette.textFaint),
                        );
                      },
                    ),
                  ),
                  const SizedBox(width: Space.s),
                  Chevron(color: palette.textFaint, down: open),
                ],
              ),
            ),
          ),
        ),
      );
    }

    final waiting = grouped[ChecklistGroup.waiting]!;
    final parked = grouped[ChecklistGroup.parked]!;
    final done = grouped[ChecklistGroup.done]!;
    return FindScope(
      target: _find,
      child: Focus(
        focusNode: _focus,
        // Esc shows every item again while a goal's alone show.
        onKeyEvent: (_, event) {
          if (_goal != null &&
              event is KeyDownEvent &&
              event.logicalKey == LogicalKeyboardKey.escape) {
            _filter(null);
            return KeyEventResult.handled;
          }
          return KeyEventResult.ignored;
        },
        child: ListView(
          key: _list,
          controller: _scroll,
          padding: const EdgeInsets.fromLTRB(Space.s, 0, Space.s, Space.l),
          children: [
            if (goalsView != null) ScrolledSelection(child: goalsView),
            if (goal != null)
              _GoalFilter(
                goal: goal,
                items: shown.length,
                store: store,
                onShowAll: () => _filter(null),
              ),
            if (shown.isEmpty)
              Padding(
                padding: const EdgeInsets.fromLTRB(
                  Space.s,
                  Space.m,
                  Space.s,
                  0,
                ),
                child: Text(
                  'No items for this goal yet.',
                  style: TypeScale.of(context).body
                      .copyWith(color: palette.textFaint),
                ),
              ),
            if (checklist.holdingUp.isNotEmpty)
              ScrolledSelection(
                child: _HoldingUp(
                  holdingUp: checklist.holdingUp,
                  agentId: widget.agentId,
                  store: store,
                ),
              ),
            if (waiting.isNotEmpty) ...[
              heading(ChecklistGroup.waiting, waiting.length),
              // One tinted box: what waits on the person, apart.
              Container(
                padding: const EdgeInsets.all(Space.xs),
                decoration: BoxDecoration(
                  color: palette.signal.withValues(alpha: 0.06),
                  border: Border.all(
                    color: palette.signal.withValues(alpha: 0.4),
                  ),
                  borderRadius: BorderRadius.circular(Radii.panel),
                ),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    for (final waits in waiting)
                      item(waits, ChecklistGroup.waiting),
                  ],
                ),
              ),
            ],
            for (final group in [
              ChecklistGroup.inProgress,
              ChecklistGroup.blocked,
              ChecklistGroup.open,
            ])
              if (grouped[group]!.isNotEmpty) ...[
                heading(group, grouped[group]!.length),
                for (final each in grouped[group]!) item(each, group),
              ],
            if (parked.isNotEmpty) ...[
              folded(ChecklistGroup.parked, parkedSummary(parked, now)),
              if (_unfolded.contains(ChecklistGroup.parked))
                for (final each in parked) item(each, ChecklistGroup.parked),
            ],
            if (done.isNotEmpty) ...[
              folded(ChecklistGroup.done, doneSummary(done, now)),
              if (_unfolded.contains(ChecklistGroup.done))
                for (final day in days) ...[
                  ScrolledSelection(
                    child: Padding(
                      padding: const EdgeInsets.fromLTRB(
                        Space.s,
                        Space.s,
                        Space.s,
                        Space.xs,
                      ),
                      child: Text(
                        dayLabel(day, now),
                        style: caption.copyWith(
                          color: palette.textFaint,
                          fontWeight: FontWeight.w500,
                        ),
                      ),
                    ),
                  ),
                  for (final each in doneDays[day]!)
                    item(each, ChecklistGroup.done),
                ],
            ],
            if (goals.isEmpty) addGoalButton(),
          ],
        ),
      ),
    );
  }
}

/// On a lead's checklist, what holds up several items: who's on it, then
/// how many wait on it and which, those on this checklist as "here".
String holdsUpLine(
  HoldingUp blocker, {
  required String agentId,
  required WorkspaceStore store,
}) {
  String ref(ItemRef item) {
    if (item.agentId == agentId) return '#${item.id} here';
    final name = store.agent(item.agentId)?.name ?? item.agentId;
    return "$name's #${item.id}";
  }

  final owner = blocker.owner.isEmpty
      ? null
      : store.agent(blocker.owner)?.name ?? blocker.owner;
  return [
    ?owner,
    'holds up ${blocker.waiting.length}: '
        '${blocker.waiting.map(ref).join(', ')}',
  ].join(' · ');
}

/// "Holding up several items": each item that two or more of the team's
/// blocked items wait on, most waiting first. A click opens it.
class _HoldingUp extends StatelessWidget {
  const _HoldingUp({
    required this.holdingUp,
    required this.agentId,
    required this.store,
  });

  final List<HoldingUp> holdingUp;
  final String agentId;
  final WorkspaceStore store;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final caption = TypeScale.of(context).caption;
    final phone = isPhoneLayout(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Semantics(
          header: true,
          child: Padding(
            padding: const EdgeInsets.fromLTRB(
              Space.s,
              Space.m,
              Space.s,
              Space.xs,
            ),
            child: Row(
              children: [
                Flexible(
                  child: Text(
                    'Holding up several items',
                    style: TypeScale.of(context).label.copyWith(
                      color: palette.text,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                ),
                const SizedBox(width: Space.xs + 2),
                Unselectable(
                  child: Text(
                    '${holdingUp.length}',
                    style: caption.copyWith(
                      color: palette.textFaint,
                      fontFeatures: const [FontFeature.tabularFigures()],
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
        for (final blocker in holdingUp)
          Semantics(
            button: true,
            child: Pressable(
              onTap: () => openTarget(
                context,
                OpenItem(blocker.item.agentId, blocker.item.id),
              ),
              builder: (context, hovered) => Container(
                constraints: BoxConstraints(
                  minHeight: phone ? Touch.target : 0,
                ),
                padding: const EdgeInsets.symmetric(
                  horizontal: Space.s,
                  vertical: Space.s - 2,
                ),
                decoration: BoxDecoration(
                  color: hovered ? palette.hover : null,
                  borderRadius: BorderRadius.circular(Radii.control),
                ),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Text(
                      blocker.text,
                      style: TypeScale.of(context).body
                          .copyWith(color: palette.text),
                    ),
                    Padding(
                      padding: const EdgeInsets.only(top: 2),
                      child: Text(
                        holdsUpLine(blocker, agentId: agentId, store: store),
                        style: caption.copyWith(color: palette.textMuted),
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
      ],
    );
  }
}

/// The note [item]'s row shows under its words, if any: while it's in
/// progress, and while it's parked with no time to go back to open.
String _shownNote(ChecklistItem item, DateTime now) => switch (item.status) {
  ChecklistStatus.CHECKLIST_STATUS_IN_PROGRESS => item.note,
  ChecklistStatus.CHECKLIST_STATUS_PARKED =>
    resumesWords(item, now).isEmpty ? item.note : '',
  _ => '',
};

/// The bar under the goals while one goal's items alone show: "Showing G1:
/// Ship 1.4 by Friday · 6 items · Show all", and the goal's history.
class _GoalFilter extends StatelessWidget {
  const _GoalFilter({
    required this.goal,
    required this.items,
    required this.store,
    required this.onShowAll,
  });

  final Goal goal;
  final int items;
  final WorkspaceStore store;
  final VoidCallback onShowAll;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final caption = TypeScale.of(context).caption;
    return Padding(
      padding: const EdgeInsets.only(top: Space.xs),
      child: Container(
        padding: const EdgeInsets.symmetric(
          horizontal: Space.s,
          vertical: Space.xs + 2,
        ),
        decoration: BoxDecoration(
          color: palette.hover,
          borderRadius: BorderRadius.circular(Radii.control),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              children: [
                Expanded(
                  child: Text(
                    'Showing G${goal.id}: ${goal.text} · $items '
                    '${items == 1 ? 'item' : 'items'}',
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                    style: caption.copyWith(color: palette.textMuted),
                  ),
                ),
                const SizedBox(width: Space.s),
                Unselectable(
                  child: Semantics(
                    button: true,
                    child: Pressable(
                      onTap: onShowAll,
                      builder: (context, hovered) => Text(
                        'Show all',
                        style: caption.copyWith(
                          color: palette.text,
                          fontWeight: FontWeight.w500,
                          decoration: hovered ? TextDecoration.underline : null,
                          decorationColor: palette.text,
                        ),
                      ),
                    ),
                  ),
                ),
              ],
            ),
            if (goal.log.isNotEmpty) ...[
              const SizedBox(height: Space.xs),
              for (final update in goal.log)
                _LogLine(update: update, store: store),
            ],
          ],
        ),
      ),
    );
  }
}

/// How many of [goal]'s items are done, short, beside its bar: "2 of 6";
/// "No items yet" with none. Dropped items don't count.
({int done, int all}) _goalCount(Goal goal, List<ChecklistItem> items) {
  var done = 0;
  var all = 0;
  for (final item in items) {
    if (item.goal != goal.id ||
        item.status == ChecklistStatus.CHECKLIST_STATUS_DROPPED) {
      continue;
    }
    all++;
    if (item.status == ChecklistStatus.CHECKLIST_STATUS_DONE) done++;
  }
  return (done: done, all: all);
}

bool _finishedGoal(Goal goal) =>
    goal.status == ChecklistStatus.CHECKLIST_STATUS_DONE ||
    goal.status == ChecklistStatus.CHECKLIST_STATUS_DROPPED;

/// How many open goals show before the rest fold into "All goals N".
const _goalsShown = 3;

/// The person's goals, at the top of the checklist: "Goals" with Add goal…
/// at its right, then the first three open goals, and "All goals N" folding
/// the rest (more open ones, then the finished). A goal's click shows only
/// its items ([onFilter]); a second click, all of them again.
class _Goals extends StatefulWidget {
  const _Goals({
    required this.checklist,
    required this.agentId,
    required this.filter,
    required this.onFilter,
  });

  final Checklist checklist;
  final String agentId;

  /// The goal whose items alone show, if any.
  final int? filter;
  final ValueChanged<int?> onFilter;

  @override
  State<_Goals> createState() => _GoalsState();
}

class _GoalsState extends State<_Goals> {
  var _all = false;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final goals = widget.checklist.goals;
    final open = [
      for (final goal in goals)
        if (!_finishedGoal(goal)) goal,
    ];
    final rest = [
      ...open.skip(_goalsShown),
      for (final goal in goals)
        if (_finishedGoal(goal)) goal,
    ];
    // The goal shown alone stays in sight, folded or not.
    final all = _all || rest.any((goal) => goal.id == widget.filter);
    final caption = TypeScale.of(context).caption;
    final phone = isPhoneLayout(context);
    Widget row(Goal goal) => _GoalRow(
      key: ValueKey(goal.id),
      goal: goal,
      items: widget.checklist.items,
      agentId: widget.agentId,
      selected: widget.filter == goal.id,
      onTap: () => widget.onFilter(widget.filter == goal.id ? null : goal.id),
    );
    return Container(
      padding: const EdgeInsets.only(bottom: Space.s),
      decoration: BoxDecoration(
        border: Border(bottom: BorderSide(color: palette.hairline)),
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsets.fromLTRB(
              Space.s,
              Space.s,
              Space.xs,
              Space.xs,
            ),
            child: Row(
              children: [
                Expanded(
                  child: Semantics(
                    header: true,
                    child: Text(
                      'Goals',
                      style: caption.copyWith(
                        color: palette.textFaint,
                        fontWeight: FontWeight.w500,
                      ),
                    ),
                  ),
                ),
                const SizedBox(width: Space.s),
                Flexible(
                  child: Unselectable(
                    child: Semantics(
                      button: true,
                      child: Pressable(
                        onTap: () => addGoal(context, widget.agentId),
                        builder: (context, hovered) => Container(
                          constraints: BoxConstraints(
                            minHeight: phone ? Touch.target : 24,
                          ),
                          padding: const EdgeInsets.symmetric(
                            horizontal: Space.xs,
                          ),
                          alignment: Alignment.center,
                          child: Text(
                            'Add goal…',
                            textAlign: TextAlign.end,
                            style: caption.copyWith(
                              color: hovered ? palette.text : palette.textMuted,
                              fontWeight: FontWeight.w500,
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
              ],
            ),
          ),
          for (final goal in open.take(_goalsShown)) row(goal),
          if (rest.isNotEmpty) ...[
            if (all)
              for (final goal in rest) row(goal),
            Semantics(
              button: true,
              expanded: all,
              child: Pressable(
                onTap: () => setState(() => _all = !all),
                builder: (context, hovered) => Container(
                  constraints: BoxConstraints(
                    minHeight: phone ? Touch.target : 0,
                  ),
                  padding: const EdgeInsets.symmetric(
                    horizontal: Space.s,
                    vertical: Space.xs,
                  ),
                  alignment: Alignment.centerLeft,
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Flexible(
                        child: Text(
                          all ? 'Show fewer' : 'All goals ${goals.length}',
                          style: caption.copyWith(
                            color: hovered
                                ? palette.textMuted
                                : palette.textFaint,
                          ),
                        ),
                      ),
                      const SizedBox(width: Space.xs),
                      Chevron(color: palette.textFaint, down: all),
                    ],
                  ),
                ),
              ),
            ),
          ],
        ],
      ),
    );
  }
}

/// One goal: "G1", its words, a thin bar and "2 of 6". A click shows only
/// its items; a right click or a touch and hold edits, finishes, drops or
/// removes it.
class _GoalRow extends StatefulWidget {
  const _GoalRow({
    super.key,
    required this.goal,
    required this.items,
    required this.agentId,
    required this.selected,
    required this.onTap,
  });

  final Goal goal;
  final List<ChecklistItem> items;
  final String agentId;

  /// Its items alone show.
  final bool selected;
  final VoidCallback onTap;

  @override
  State<_GoalRow> createState() => _GoalRowState();
}

class _GoalRowState extends State<_GoalRow> {
  Future<void> _actions() async {
    final goal = widget.goal;
    final finished = _finishedGoal(goal);
    final action = await showActions<String>(
      context,
      title: goal.text,
      actions: [
        const SheetAction('Edit…', 'edit'),
        if (finished)
          const SheetAction('Reopen', 'reopen')
        else ...[
          const SheetAction('Mark done', 'done'),
          const SheetAction('Drop', 'drop'),
        ],
        const SheetAction('Remove…', 'remove', destructive: true),
      ],
    );
    if (!mounted || action == null) return;
    final backend = AppScope.of(context);
    final agentId = widget.agentId;
    switch (action) {
      case 'edit':
        await showModal(
          context,
          (context, close) =>
              _GoalForm(agentId: agentId, goal: goal, close: close),
        );
      case 'reopen':
        fireAndLog(
          backend.updateGoal(
            agentId,
            goal.id,
            status: ChecklistStatus.CHECKLIST_STATUS_OPEN,
          ),
        );
      case 'done':
        fireAndLog(
          backend.updateGoal(
            agentId,
            goal.id,
            status: ChecklistStatus.CHECKLIST_STATUS_DONE,
          ),
        );
      case 'drop':
        fireAndLog(
          backend.updateGoal(
            agentId,
            goal.id,
            status: ChecklistStatus.CHECKLIST_STATUS_DROPPED,
          ),
        );
      case 'remove':
        final sure = await showActions<bool>(
          context,
          title: 'Remove this goal?',
          message: 'Its items stay on the checklist.',
          actions: const [SheetAction('Remove', true, destructive: true)],
        );
        if (sure == true) {
          fireAndLog(backend.updateGoal(agentId, goal.id, remove: true));
        }
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final goal = widget.goal;
    final finished = _finishedGoal(goal);
    final phone = isPhoneLayout(context);
    final count = _goalCount(goal, widget.items);
    final caption = TypeScale.of(context).caption.copyWith(
      color: palette.textFaint,
      fontFeatures: const [FontFeature.tabularFigures()],
    );
    final number = Text('G${goal.id}', style: caption);
    final words = Text(
      goal.text,
      style: TypeScale.of(context).body.copyWith(
        color: finished ? palette.textMuted : palette.text,
        decoration: goal.status == ChecklistStatus.CHECKLIST_STATUS_DROPPED
            ? TextDecoration.lineThrough
            : null,
        decorationColor: palette.textMuted,
      ),
    );
    final progress = Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        _Meter(fraction: count.all == 0 ? 0 : count.done / count.all),
        const SizedBox(width: Space.s),
        Flexible(
          child: Text(
            count.all == 0 ? 'No items yet' : '${count.done} of ${count.all}',
            style: caption.copyWith(color: palette.textMuted),
          ),
        ),
      ],
    );
    // At the largest text on a phone its words stack over its bar.
    final stacked = phone && MediaQuery.textScalerOf(context).scale(1) > 1.3;
    return Semantics(
      container: true,
      button: true,
      selected: widget.selected,
      hint: 'Shows only its items',
      onLongPress: _actions,
      customSemanticsActions: {
        const CustomSemanticsAction(label: 'Goal actions'): _actions,
      },
      child: GestureDetector(
        onLongPress: _actions,
        child: Pressable(
          onTap: widget.onTap,
          onSecondaryTap: _actions,
          builder: (context, hovered) => Container(
            constraints: BoxConstraints(minHeight: phone ? Touch.target : 32),
            padding: const EdgeInsets.symmetric(
              horizontal: Space.s,
              vertical: Space.xs,
            ),
            decoration: BoxDecoration(
              color: widget.selected
                  ? palette.selected
                  : hovered
                  ? palette.hover
                  : null,
              borderRadius: BorderRadius.circular(Radii.control),
            ),
            child: stacked
                ? Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      SizedBox(width: Space.l + 4, child: number),
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [words, progress],
                        ),
                      ),
                    ],
                  )
                : Row(
                    children: [
                      SizedBox(width: Space.l + 4, child: number),
                      Expanded(child: words),
                      const SizedBox(width: Space.s),
                      progress,
                    ],
                  ),
          ),
        ),
      ),
    );
  }
}

/// A goal's thin bar: how much of it is done.
class _Meter extends StatelessWidget {
  const _Meter({required this.fraction});

  final double fraction;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Container(
      width: 48,
      height: 4,
      alignment: Alignment.centerLeft,
      decoration: BoxDecoration(
        color: palette.selected,
        borderRadius: BorderRadius.circular(2),
      ),
      child: FractionallySizedBox(
        widthFactor: fraction.clamp(0.0, 1.0),
        heightFactor: 1,
        child: DecoratedBox(
          decoration: BoxDecoration(
            color: palette.textMuted,
            borderRadius: BorderRadius.circular(2),
          ),
        ),
      ),
    );
  }
}

/// Add a goal: the form for one, in the person's words, on [agentId]'s
/// checklist.
Future<void> addGoal(BuildContext context, String agentId) => showModal(
  context,
  (context, close) => _GoalForm(agentId: agentId, close: close),
);

/// Adding a goal, in the person's words, or changing one's words.
class _GoalForm extends StatefulWidget {
  const _GoalForm({required this.agentId, required this.close, this.goal});

  final String agentId;
  final VoidCallback close;

  /// The goal to change; null adds one.
  final Goal? goal;

  @override
  State<_GoalForm> createState() => _GoalFormState();
}

class _GoalFormState extends State<_GoalForm> {
  late final _text = TextEditingController(text: widget.goal?.text ?? '');
  var _saving = false;
  String? _error;

  @override
  void dispose() {
    _text.dispose();
    super.dispose();
  }

  Future<void> _save() async {
    final text = _text.text.trim();
    if (_saving || text.isEmpty) return;
    setState(() {
      _saving = true;
      _error = null;
    });
    final backend = AppScope.of(context);
    final goal = widget.goal;
    try {
      if (goal == null) {
        await backend.addGoal(widget.agentId, text);
      } else if (text != goal.text) {
        await backend.updateGoal(widget.agentId, goal.id, text: text);
      }
      widget.close();
    } on RequestFailure catch (failure) {
      if (mounted) {
        setState(() {
          _saving = false;
          _error = failure.message;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) => FormFrame(
    title: widget.goal == null ? 'Add a goal' : 'Edit goal',
    error: _error,
    submitLabel: widget.goal == null ? 'Add' : 'Save',
    onSubmit: _saving ? null : _save,
    onCancel: widget.close,
    fields: [
      Field(
        label: 'Goal',
        note:
            'In your words, such as: Get the Android app to a link I can '
            'share.',
        child: TextField(
          controller: _text,
          autofocus: true,
          placeholder: 'What do you want done?',
          semanticsLabel: 'Goal',
          kind: InputKind.text,
          onSubmitted: (_) => _save(),
        ),
      ),
    ],
  );
}

/// When a parked item goes back to open on its own (its retry_at_ms), in
/// words: "Resumes at 14:00"; '' when it has no time, or the time passed.
String resumesWords(ChecklistItem item, DateTime now) {
  final ms = item.retryAtMs.toInt();
  if (item.status != ChecklistStatus.CHECKLIST_STATUS_PARKED ||
      ms <= now.millisecondsSinceEpoch) {
    return '';
  }
  return 'Resumes ${atTime(ms, now)}';
}

/// What a blocked item waits on, in words: [text], and whether "See
/// question" follows (a card for it waits).
typedef WaitingWords = ({String text, bool seeQuestion});

/// The words for an item blocked on [kind] ([blockedOn] for one from
/// before kinds, "person" or the blocker's words). [ref] names the agent
/// or "agent#item" it waits on; [agentId] is the agent whose item it is
/// (its owner, or its checklist's agent).
WaitingWords waitingWords({
  required BlockedKind kind,
  required String blockedOn,
  required String ref,
  required int sinceMs,
  required int retryAtMs,
  required int reaskAtMs,
  required int dismissedMs,
  required bool hasPendingAsk,
  required String agentId,
  required String checklistAgentId,
  required Workspace workspace,
  required DateTime now,
}) {
  String nameOf(String id) =>
      workspace.agents.where((agent) => agent.id == id).firstOrNull?.name ?? id;
  String at(int ms) => atTime(ms, now);

  final person =
      kind == BlockedKind.BLOCKED_KIND_PERSON_DECISION ||
      kind == BlockedKind.BLOCKED_KIND_PERSON_ACTION ||
      (kind == BlockedKind.BLOCKED_KIND_UNSPECIFIED && blockedOn == 'person');
  if (!person) {
    final text = switch (kind) {
      // By the item's words (blocked_on), never its number.
      BlockedKind.BLOCKED_KIND_ITEM => () {
        final hash = ref.indexOf('#');
        final agent = hash < 0 ? ref : ref.substring(0, hash);
        final what = shortened(blockedOn, 32);
        return agent.isEmpty || agent == checklistAgentId
            ? 'Waiting for: $what'
            : 'Waiting for ${nameOf(agent)}: $what';
      }(),
      BlockedKind.BLOCKED_KIND_AGENT => 'Waiting for ${nameOf(ref)}',
      BlockedKind.BLOCKED_KIND_EXTERNAL =>
        'Waiting for ${blockedOn.isEmpty ? 'something outside' : blockedOn}'
            '${retryAtMs > now.millisecondsSinceEpoch ? ' · checks again ${at(retryAtMs)}' : ''}',
      _ => 'Blocked on $blockedOn',
    };
    return (text: text, seeQuestion: false);
  }
  if (hasPendingAsk) {
    // A card asks: Needs you shows it, and "See question" goes to it.
    final text = switch (kind) {
      BlockedKind.BLOCKED_KIND_PERSON_DECISION => 'Waiting for your decision',
      BlockedKind.BLOCKED_KIND_PERSON_ACTION => 'Waiting for you to act',
      _ => 'Blocked on you',
    };
    return (text: text, seeQuestion: true);
  }
  // No card asks: the agent's state, never a task for the person. Needs
  // you doesn't show it; the card will when one asks.
  final owner = nameOf(agentId);
  if (dismissedMs > 0) {
    // Dismissed: the agent decides meanwhile, and asks again no sooner
    // than a day later, when it still needs the person.
    return (
      text: reaskAtMs > 0
          ? 'You left it to $owner · it may ask again ${at(reaskAtMs)}'
          : 'You left it to $owner',
      seeQuestion: false,
    );
  }
  return (
    text: reaskAtMs > 0
        ? 'Waiting for $owner to ask you ${at(reaskAtMs)}'
        : 'Waiting for $owner to ask you',
    seeQuestion: false,
  );
}

/// Where Answer goes for [item] on [checklistAgentId]'s checklist: the
/// agent whose conversation holds the card asking about it, and its seq.
/// Null when no card is known.
({String agentId, int seq})? _questionOf(
  WorkspaceStore store,
  ChecklistItem item,
  String checklistAgentId,
) {
  final card = store
      .agent(checklistAgentId)
      ?.waitingItems
      .where((waiting) => waiting.item == item.id && waiting.cardSeq != 0)
      .firstOrNull;
  if (card != null) {
    return (
      agentId: card.cardAgentId.isEmpty ? checklistAgentId : card.cardAgentId,
      seq: card.cardSeq.toInt(),
    );
  }
  final request = item.requests.where((request) => request.seq != 0);
  if (request.firstOrNull case final request?) {
    return (agentId: request.asker, seq: request.seq.toInt());
  }
  final owner = item.owner.isEmpty ? checklistAgentId : item.owner;
  final first = store.agent(owner)?.waitingSeqs.firstOrNull;
  return first == null ? null : (agentId: owner, seq: first.toInt());
}

/// Whether someone asked the person about [item]: a question or request
/// for it waits for them.
bool _asked(ChecklistItem item) =>
    item.hasPendingAsk || item.requests.isNotEmpty;

/// The line under an item waiting for the person: "June asked you 2 h ago"
/// once asked, "June hasn't asked you yet. Open it to reply." before, or
/// what the person left it at after dismissing a question.
String waitingForYouWords(
  ChecklistItem item, {
  required String checklistAgentId,
  required Workspace workspace,
  required DateTime now,
}) {
  String nameOf(String id) =>
      workspace.agents.where((agent) => agent.id == id).firstOrNull?.name ?? id;
  final owner = item.owner.isEmpty ? checklistAgentId : item.owner;
  if (_asked(item)) {
    final asker = item.requests.firstOrNull?.asker ?? owner;
    final askedMs = item.askedMs != 0
        ? item.askedMs.toInt()
        : item.requests.firstOrNull?.askedMs.toInt() ?? 0;
    return askedMs == 0
        ? '${nameOf(asker)} asked you'
        : '${nameOf(asker)} asked you ${formatAge(askedMs, now)}';
  }
  if (item.dismissedMs != 0) {
    return waitingWords(
      kind: item.blockedKind,
      blockedOn: item.blockedOn,
      ref: item.blockedRef,
      sinceMs: item.blockedSinceMs.toInt(),
      retryAtMs: item.retryAtMs.toInt(),
      reaskAtMs: item.reaskAtMs.toInt(),
      dismissedMs: item.dismissedMs.toInt(),
      hasPendingAsk: false,
      agentId: owner,
      checklistAgentId: checklistAgentId,
      workspace: workspace,
      now: now,
    ).text;
  }
  return "${nameOf(owner)} hasn't asked you yet. Open it to reply.";
}

/// When and by whom [item] was added, and the goal it serves, for its
/// opened row: "Added by June today at 10:14 · For G1: Ship 1.4 by Friday".
String addedLine(
  ChecklistItem item, {
  required Goal? goal,
  required WorkspaceStore store,
  required DateTime now,
}) {
  final first = item.log.firstOrNull;
  final by = first == null
      ? null
      : first.author.isEmpty
      ? 'you'
      : store.agent(first.author)?.name ?? first.author;
  final ms = item.created.toInt();
  final time = DateTime.fromMillisecondsSinceEpoch(ms);
  final today = DateTime(now.year, now.month, now.day);
  final day = DateTime(time.year, time.month, time.day);
  final when = day == today
      ? 'today ${atTime(ms, now)}'
      : day == DateTime(today.year, today.month, today.day - 1)
      ? 'yesterday at ${logTime(time, now: time)}'
      : atTime(ms, now);
  return [
    by == null ? 'Added $when' : 'Added by $by $when',
    if (goal != null) 'For G${goal.id}: ${goal.text}',
  ].join(' · ');
}

class _Item extends StatefulWidget {
  const _Item({
    required this.item,
    required this.group,
    required this.store,
    required this.now,
    this.agentId = '',
    this.goal,
    this.openedAt,
  });

  final ChecklistItem item;

  /// The group it's listed in.
  final ChecklistGroup group;
  final WorkspaceStore store;

  /// When it was last pointed at (Show in checklist): it opens then.
  final DateTime? openedAt;

  /// The goal it serves, if any.
  final Goal? goal;

  /// Whose checklist it is: an item's owning agent when it has no owner.
  final String agentId;

  /// What "now" is, for how long ago it was asked about.
  final DateTime now;

  @override
  State<_Item> createState() => _ItemState();
}

class _ItemState extends State<_Item> {
  late var _open = widget.openedAt != null;

  @override
  void didUpdateWidget(_Item old) {
    super.didUpdateWidget(old);
    final at = widget.openedAt;
    if (at != null && at != old.openedAt) _open = true;
  }

  void _answer(({String agentId, int seq}) question) {
    final backend = AppScope.of(context);
    fireAndLog(() async {
      await backend.selectAgent(question.agentId);
      backend.reveal.reachSeq(question.agentId, question.seq);
    }());
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final item = widget.item;
    final store = widget.store;
    final finished =
        item.status == ChecklistStatus.CHECKLIST_STATUS_DONE ||
        item.status == ChecklistStatus.CHECKLIST_STATUS_DROPPED;
    final otherOwner = item.owner.isNotEmpty && item.owner != widget.agentId;
    final owner = otherOwner ? store.agent(item.owner) : null;
    final phone = isPhoneLayout(context);
    final large = MediaQuery.textScalerOf(context).scale(1) > 1.3;
    final caption = TypeScale.of(context).caption;
    final waiting = widget.group == ChecklistGroup.waiting;
    final question = waiting && _asked(item)
        ? _questionOf(store, item, widget.agentId)
        : null;
    final workspace = store.workspace;
    // At most one line under its words: what it waits on, what's being
    // done, or when it comes back.
    final detail = switch (widget.group) {
      ChecklistGroup.waiting => waitingForYouWords(
        item,
        checklistAgentId: widget.agentId,
        workspace: workspace,
        now: widget.now,
      ),
      ChecklistGroup.blocked =>
        item.blockedOn.isEmpty &&
                item.blockedKind == BlockedKind.BLOCKED_KIND_UNSPECIFIED
            ? item.note
            : waitingWords(
                kind: item.blockedKind,
                blockedOn: item.blockedOn,
                ref: item.blockedRef,
                sinceMs: item.blockedSinceMs.toInt(),
                retryAtMs: item.retryAtMs.toInt(),
                reaskAtMs: item.reaskAtMs.toInt(),
                dismissedMs: item.dismissedMs.toInt(),
                hasPendingAsk: item.hasPendingAsk,
                agentId: item.owner.isEmpty ? widget.agentId : item.owner,
                checklistAgentId: widget.agentId,
                workspace: workspace,
                now: widget.now,
              ).text,
      ChecklistGroup.parked =>
        resumesWords(item, widget.now).isNotEmpty
            ? resumesWords(item, widget.now)
            : item.note,
      ChecklistGroup.inProgress => item.note,
      _ => '',
    };
    final number = Text(
      '#${item.id}',
      style: caption.copyWith(
        color: palette.textFaint,
        fontFeatures: const [FontFeature.tabularFigures()],
      ),
    );
    // At the largest text on a phone the number leads the detail line.
    final numberUnder = phone && large;
    final detailText = numberUnder
        ? ['#${item.id}', if (detail.isNotEmpty) detail].join(' · ')
        : detail;
    final answer = question == null
        ? null
        : Button(
            label: 'Answer',
            filled: true,
            onPressed: () => _answer(question),
          );
    final row = Semantics(
      container: true,
      expanded: _open,
      // Open, its history and a field to reply on it.
      child: Pressable(
        onTap: () => setState(() => _open = !_open),
        builder: (context, hovered) => Container(
          constraints: BoxConstraints(minHeight: phone ? Touch.target : 0),
          padding: EdgeInsets.symmetric(
            horizontal: waiting && phone && large ? Space.xs : Space.s,
            vertical: Space.s - 2,
          ),
          decoration: BoxDecoration(
            color: hovered ? palette.hover : null,
            borderRadius: BorderRadius.circular(Radii.control),
          ),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Padding(
                // Centers the 14px mark on the first line of text.
                padding: const EdgeInsets.only(top: 2.5),
                child: StatusMark(status: item.status),
              ),
              const SizedBox(width: Space.s),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Row(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Expanded(
                          child: Text.rich(
                            // Its words' matches marked when found (⌘F).
                            FindHighlight.markText(
                              context,
                              item.text,
                              TypeScale.of(context).body.copyWith(
                                color: finished
                                    ? palette.textMuted
                                    : palette.text,
                                decoration:
                                    item.status ==
                                        ChecklistStatus.CHECKLIST_STATUS_DROPPED
                                    ? TextDecoration.lineThrough
                                    : null,
                                decorationColor: palette.textMuted,
                              ),
                            ),
                          ),
                        ),
                        // Whose, when it's someone else's; its number. The
                        // panel's labels, not the item's words: a copy
                        // leaves them out.
                        if (otherOwner) ...[
                          const SizedBox(width: Space.s),
                          Unselectable(
                            child: Semantics(
                              label: owner?.name ?? item.owner,
                              child: owner == null
                                  ? const UnknownCharacter(size: 20)
                                  : AgentCharacter(agent: owner, size: 20),
                            ),
                          ),
                        ],
                        if (!numberUnder) ...[
                          const SizedBox(width: Space.s),
                          Padding(
                            padding: const EdgeInsets.only(top: 2),
                            child: Unselectable(child: number),
                          ),
                        ],
                      ],
                    ),
                    if (detailText.isNotEmpty)
                      Padding(
                        padding: const EdgeInsets.only(top: 2),
                        child: Text.rich(
                          FindHighlight.markText(
                            context,
                            detailText,
                            caption.copyWith(color: palette.textMuted),
                          ),
                        ),
                      ),
                    if (answer != null)
                      Padding(
                        padding: const EdgeInsets.only(top: Space.s),
                        child: Unselectable(
                          child: numberUnder
                              ? answer
                              : Align(
                                  alignment: Alignment.centerLeft,
                                  child: answer,
                                ),
                        ),
                      ),
                    if (_open) ...[
                      const SizedBox(height: Space.s),
                      Unselectable(
                        child: Text(
                          addedLine(
                            item,
                            goal: widget.goal,
                            store: store,
                            now: widget.now,
                          ),
                          style: caption.copyWith(color: palette.textFaint),
                        ),
                      ),
                      const SizedBox(height: Space.xs),
                      for (final update in item.log)
                        _LogLine(update: update, store: store),
                    ],
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
    if (!_open) return row;
    // Outside the row's press, so a click beside the field doesn't fold it;
    // under the item's words.
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        row,
        Padding(
          padding: const EdgeInsets.fromLTRB(
            Space.s + 14 + Space.s,
            Space.xs,
            Space.s,
            Space.s,
          ),
          child: ChecklistReply(
            key: ValueKey('reply:${widget.agentId}#${item.id}'),
            checklistAgentId: widget.agentId,
            itemId: item.id,
            owner: item.owner,
          ),
        ),
      ],
    );
  }
}

/// One update in an item's log: when, who, what.
class _LogLine extends StatelessWidget {
  const _LogLine({required this.update, required this.store});

  final ChecklistUpdate update;
  final WorkspaceStore store;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final author = update.author.isEmpty ? null : store.agent(update.author);
    final who = update.author.isEmpty ? 'You' : author?.name ?? update.author;
    final time = DateTime.fromMillisecondsSinceEpoch(update.time.toInt());
    return Padding(
      padding: const EdgeInsets.only(bottom: Space.xs),
      child: Text.rich(
        TextSpan(
          children: [
            TextSpan(
              text: '${logTime(time)}  ',
              style: TextStyle(
                color: palette.textFaint,
                fontFeatures: const [FontFeature.tabularFigures()],
              ),
            ),
            TextSpan(
              text: '$who  ',
              style: TextStyle(
                color: author == null
                    ? palette.textMuted
                    : agentColor(author.color),
                fontWeight: FontWeight.w500,
              ),
            ),
            TextSpan(
              text: update.text,
              style: TextStyle(color: palette.textMuted),
            ),
          ],
        ),
        style: TypeScale.of(context).caption,
      ),
    );
  }
}

/// A 14px mark for an item's status: an empty ring when open, a half-filled
/// signal ring while in progress, a paused ring while blocked, a faint ring
/// with a dot while parked, a check when done, a struck ring when dropped.
class StatusMark extends StatelessWidget {
  const StatusMark({super.key, required this.status});

  final ChecklistStatus status;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Semantics(
      label: statusLabel(status),
      child: CustomPaint(
        size: const Size.square(14),
        painter: _StatusPainter(
          status: status,
          color: switch (status) {
            ChecklistStatus.CHECKLIST_STATUS_IN_PROGRESS => palette.signal,
            ChecklistStatus.CHECKLIST_STATUS_DROPPED ||
            ChecklistStatus.CHECKLIST_STATUS_PARKED => palette.textFaint,
            _ => palette.textMuted,
          },
        ),
      ),
    );
  }
}

class _StatusPainter extends CustomPainter {
  const _StatusPainter({required this.status, required this.color});

  final ChecklistStatus status;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final center = size.center(Offset.zero);
    final radius = size.shortestSide / 2 - 0.75;
    final stroke = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.5
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round;
    canvas.drawCircle(center, radius, stroke);
    switch (status) {
      case ChecklistStatus.CHECKLIST_STATUS_IN_PROGRESS:
        canvas.drawArc(
          Rect.fromCircle(center: center, radius: radius - 2),
          -math.pi / 2,
          math.pi,
          true,
          Paint()..color = color,
        );
      case ChecklistStatus.CHECKLIST_STATUS_DONE:
        canvas.drawPath(
          Path()
            ..moveTo(size.width * 0.3, size.height * 0.52)
            ..lineTo(size.width * 0.45, size.height * 0.66)
            ..lineTo(size.width * 0.7, size.height * 0.38),
          stroke,
        );
      case ChecklistStatus.CHECKLIST_STATUS_BLOCKED:
        for (final x in [0.4, 0.6]) {
          canvas.drawLine(
            Offset(size.width * x, size.height * 0.36),
            Offset(size.width * x, size.height * 0.64),
            stroke,
          );
        }
      case ChecklistStatus.CHECKLIST_STATUS_DROPPED:
        canvas.drawLine(
          Offset(size.width * 0.3, size.height / 2),
          Offset(size.width * 0.7, size.height / 2),
          stroke,
        );
      case ChecklistStatus.CHECKLIST_STATUS_PARKED:
        // Set aside: a dot at its centre.
        canvas.drawCircle(center, 1.75, Paint()..color = color);
      default:
        break;
    }
  }

  @override
  bool shouldRepaint(_StatusPainter old) =>
      old.status != status || old.color != color;
}

String statusLabel(ChecklistStatus status) => switch (status) {
  ChecklistStatus.CHECKLIST_STATUS_IN_PROGRESS => 'In progress',
  ChecklistStatus.CHECKLIST_STATUS_BLOCKED => 'Blocked',
  ChecklistStatus.CHECKLIST_STATUS_PARKED => 'Parked',
  ChecklistStatus.CHECKLIST_STATUS_DONE => 'Done',
  ChecklistStatus.CHECKLIST_STATUS_DROPPED => 'Dropped',
  _ => 'Open',
};

/// **?** in the Checklist pane's header: How to read the checklist, in a
/// popover under it (a Mac's floating layer, an iPad's popover).
class ChecklistHelpButton extends StatelessWidget {
  const ChecklistHelpButton({super.key, required this.agentId});

  final String agentId;

  @override
  Widget build(BuildContext context) => Builder(
    // Its own context, for the popover to point at.
    builder: (context) => GlyphButton(
      label: checklistHelpTitle,
      active: false,
      onTap: () => showChecklistHelp(context, agentId),
      glyph: (color) => ExtensionGlyph(
        icon: 'circle-help',
        name: checklistHelpTitle,
        color: color,
      ),
    ),
  );
}

const checklistHelpTitle = 'How to read the checklist';

/// How to read the checklist: under [context]'s widget on a Mac or an
/// iPad, a sheet with Close on a phone.
Future<void> showChecklistHelp(BuildContext context, String agentId) {
  if (isPhoneLayout(context)) {
    return showPanel(
      context,
      title: checklistHelpTitle,
      builder: (inner, close) =>
          _ChecklistHelp(agentId: agentId, close: close, title: false),
    );
  }
  if (popoverHere(context)) {
    return presentPopover<void>(
      context,
      builder: (inner, close) =>
          _ChecklistHelp(agentId: agentId, close: () => close()),
    );
  }
  return showFloating<void>(
    context,
    width: 340,
    end: true,
    builder: (inner, close) =>
        _ChecklistHelp(agentId: agentId, close: () => close()),
  );
}

class _ChecklistHelp extends StatelessWidget {
  const _ChecklistHelp({
    required this.agentId,
    required this.close,
    this.title = true,
  });

  final String agentId;
  final VoidCallback close;

  /// Its own title at its top; a phone's sheet has it in its header.
  final bool title;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final backend = AppScope.of(context);
    final name = backend.workspace.agent(agentId)?.name ?? 'The agent';
    final touch = touchFirst(context);
    final caption = type.caption.copyWith(color: palette.textMuted);
    Widget heading(String words) => Padding(
      padding: const EdgeInsets.only(top: Space.m, bottom: Space.xs),
      child: Text(
        words,
        style: type.caption.copyWith(
          color: palette.textFaint,
          fontWeight: FontWeight.w500,
        ),
      ),
    );
    Widget line(Widget lead, String words) => Padding(
      padding: const EdgeInsets.symmetric(vertical: 3),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          SizedBox(
            width: 28,
            child: Padding(
              padding: const EdgeInsets.only(top: 2),
              child: Align(alignment: Alignment.centerLeft, child: lead),
            ),
          ),
          Expanded(child: Text(words, style: type.body)),
        ],
      ),
    );
    Widget label(String words) => Text(
      words,
      style: caption.copyWith(
        color: palette.textFaint,
        fontFeatures: const [FontFeature.tabularFigures()],
      ),
    );
    Widget mark(ChecklistStatus status, String words) => line(
      ExcludeSemantics(child: StatusMark(status: status)),
      '${statusLabel(status)}: $words',
    );
    Widget waits(String what, String words) => Padding(
      padding: const EdgeInsets.symmetric(vertical: 3),
      child: Text.rich(
        TextSpan(
          children: [
            TextSpan(
              text: '$what: ',
              style: TextStyle(
                color: palette.text,
                fontWeight: FontWeight.w500,
              ),
            ),
            TextSpan(text: words),
          ],
        ),
        style: type.body.copyWith(color: palette.textMuted),
      ),
    );
    return SingleChildScrollView(
      padding: const EdgeInsets.fromLTRB(Space.m, Space.m, Space.m, Space.m),
      child: SelectableArea(
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          mainAxisSize: MainAxisSize.min,
          children: [
            if (title)
              Semantics(
                header: true,
                child: Text(
                  checklistHelpTitle,
                  style: type.label.copyWith(
                    color: palette.text,
                    fontWeight: FontWeight.w600,
                  ),
                ),
              ),
            if (title) const SizedBox(height: Space.xs),
            mark(ChecklistStatus.CHECKLIST_STATUS_OPEN, 'Not started yet.'),
            mark(
              ChecklistStatus.CHECKLIST_STATUS_IN_PROGRESS,
              'Being worked on now.',
            ),
            mark(
              ChecklistStatus.CHECKLIST_STATUS_BLOCKED,
              'Waiting for something. The line under it says what.',
            ),
            mark(
              ChecklistStatus.CHECKLIST_STATUS_PARKED,
              'Set aside for later, sometimes until a date.',
            ),
            mark(ChecklistStatus.CHECKLIST_STATUS_DONE, 'Finished.'),
            mark(
              ChecklistStatus.CHECKLIST_STATUS_DROPPED,
              "Won't be done. Shown struck through.",
            ),
            heading('A blocked item waits for'),
            waits(
              'Your decision',
              '$name asked you. The request is in Needs you, and Answer '
                  'opens it.',
            ),
            waits('Another agent', 'That agent was told the item is waiting.'),
            waits(
              'Another item',
              'Opens again by itself once that one is done.',
            ),
            waits(
              'Something outside',
              '$name looks again later, less and less often.',
            ),
            heading('Also'),
            line(
              label('G1'),
              'A goal: what you asked for, in your words, and how much of it '
              'is done.',
            ),
            line(
              label('#4'),
              "The item's number. The face beside it shows whose it is.",
            ),
            line(
              Chevron(color: palette.textFaint, down: false),
              '${touch ? 'Tap' : 'Click'} an item to see its history and '
              'reply.',
            ),
            const SizedBox(height: Space.m),
            Container(
              padding: const EdgeInsets.only(top: Space.s),
              decoration: BoxDecoration(
                border: Border(top: BorderSide(color: palette.hairline)),
              ),
              child: Text.rich(
                TextSpan(
                  children: [
                    const TextSpan(
                      text:
                          'Claktory reminds agents about items that stall. '
                          'Set how often in ',
                    ),
                    WidgetSpan(
                      alignment: PlaceholderAlignment.baseline,
                      baseline: TextBaseline.alphabetic,
                      child: Semantics(
                        link: true,
                        child: Pressable(
                          onTap: () {
                            close();
                            AppScope.openSettingsAt(context, 'checklist');
                          },
                          builder: (context, hovered) => Text(
                            'Settings → Checklist',
                            style: caption.copyWith(
                              color: palette.link,
                              decoration: hovered
                                  ? TextDecoration.underline
                                  : null,
                              decorationColor: palette.link,
                            ),
                          ),
                        ),
                      ),
                    ),
                    const TextSpan(text: '.'),
                  ],
                ),
                style: caption,
              ),
            ),
          ],
        ),
      ),
    );
  }
}
