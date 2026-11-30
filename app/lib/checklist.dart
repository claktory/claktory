// An agent's checklist: its goals and items, as the Checklist extension's
// panel shows them.
import 'dart:async' show Timer, scheduleMicrotask;
import 'dart:math' as math;

import 'package:flutter/foundation.dart'
    show ValueListenable, defaultTargetPlatform;
import 'package:flutter/gestures.dart' show PointerDeviceKind;
import 'package:flutter/rendering.dart' show CustomSemanticsAction;
import 'package:flutter/services.dart'
    show HardwareKeyboard, KeyDownEvent, KeyRepeatEvent, LogicalKeyboardKey;
import 'package:fixnum/fixnum.dart' show Int64;
import 'package:flutter/widgets.dart';

import 'agent_menu.dart' show showFloating;
import 'characters/character.dart';
import 'checklist_chain.dart' show ChecklistChain, chainStepWords;
import 'checklist_reply.dart' show ChecklistReply;
import 'open_place.dart' show OpenItem, openTarget;
import 'pinned_agents.dart' show PointerMenuItem, showPointerMenu;
import 'backend.dart';
import 'controls.dart';
import 'copy_button.dart' show copiedFor, copyCode;
import 'find.dart';
import 'forms.dart' show FormFrame;
import 'highlights.dart';
import 'identity.dart';
import 'mobile/metrics.dart';
import 'mobile/back.dart' show BackHandle, CallbackBackToken, PhoneBack;
import 'mobile/device.dart' show hardwareKeyboard;
import 'mobile/input.dart' show InputKind;
import 'mobile/popover.dart' show popoverHere, presentPopover;
import 'mobile/presentation.dart' show SheetAction, showActions, showPanel;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'state.dart';
import 'selection.dart';
import 'extensions.dart';
import 'panes.dart' show ExpandedPane;
import 'shortcuts.dart'
    show ShortcutAction, appliesHere, bindingsIn, keysLabel, matchesKey;
import 'usage.dart' show formatAge;

part 'checklist_team.dart';
part 'checklist_wide.dart';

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

/// Whether an expanded checklist shows its list or board here, so List
/// and Board ([toggleChecklistLayout]) apply: for a menu's item.
ValueListenable<bool> get checklistLayoutHere => _layoutHere;
final _layoutHere = ValueNotifier(false);
var _layoutsHere = 0;

/// Switches this device's expanded checklists between list and board, as
/// List and Board and their keys (⌘B unless changed) do.
void toggleChecklistLayout(BuildContext context) {
  final backend = AppScope.of(context);
  fireAndLog(
    backend.setChecklistLayout(
      board: !backend.presentation.value.checklistBoard,
    ),
  );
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

  /// What points at items (Needs you's Show in checklist, an agent's
  /// highlight), and the last pointing this view went to.
  ValueNotifier<({List<String> keys, DateTime at})?>? _pointedAt;
  DateTime? _wentTo;

  /// The goal whose items alone show, if any. Like the folds, this pane's
  /// own, gone when it closes.
  int? _goal;

  /// The folded groups unfolded.
  final _unfolded = <ChecklistGroup>{};

  /// The item opened, if any: its page beside the list or in its place.
  int? _page;

  /// The item the keys' highlight is on (J and K, or Down and Up).
  int? _highlight;

  /// Whether the item opened, if any, is in the list's place, as last
  /// laid out.
  var _pageInPlace = false;

  /// Whether, expanded, it has taken the keys yet: once each time.
  var _tookKeys = false;

  /// Whether it counts in [checklistLayoutHere]: expanded, with its list.
  var _counted = false;

  void _count(bool here) {
    if (here == _counted) return;
    _counted = here;
    _layoutsHere += here ? 1 : -1;
    // Not while building: the menus that listen rebuild after.
    WidgetsBinding.instance.addPostFrameCallback(
      (_) => _layoutHere.value = _layoutsHere > 0,
    );
  }

  /// The items as listed, folded groups left out: where the keys move.
  var _visible = const <ChecklistItem>[];

  void _open(int id) {
    setState(() {
      _page = id;
      _highlight = id;
    });
    _focus.requestFocus();
  }

  void _closePage() {
    setState(() => _page = null);
    _focus.requestFocus();
  }

  /// Moves the highlight [by] items, into view.
  void _step(int by) {
    if (_visible.isEmpty) return;
    final at = _visible.indexWhere((item) => item.id == _highlight);
    final next = at < 0
        ? (by > 0 ? 0 : _visible.length - 1)
        : (at + by).clamp(0, _visible.length - 1);
    final id = _visible[next].id;
    setState(() => _highlight = id);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      final place = _itemKeys[id]?.currentContext;
      if (mounted && place != null) {
        Scrollable.ensureVisible(
          place,
          alignmentPolicy: by > 0
              ? ScrollPositionAlignmentPolicy.keepVisibleAtEnd
              : ScrollPositionAlignmentPolicy.keepVisibleAtStart,
        );
      }
    });
  }

  /// The list's own keys, while it has the focus itself (not a field in
  /// an opened item): J and K or Down and Up move, Enter opens, Esc goes
  /// back (from an opened item, then from a goal shown alone), and, while
  /// expanded, ⌘B switches between the list and the board.
  KeyEventResult _key(
    FocusNode node,
    KeyEvent event, {
    required bool expanded,
  }) {
    if (event is! KeyDownEvent && event is! KeyRepeatEvent) {
      return KeyEventResult.ignored;
    }
    final key = event.logicalKey;
    // A reply being typed keeps its keys, Esc too.
    if (typingInField()) return KeyEventResult.ignored;
    if (key == LogicalKeyboardKey.escape && event is KeyDownEvent) {
      if (_page != null) {
        _closePage();
        return KeyEventResult.handled;
      }
      if (_goal != null) {
        _filter(null);
        return KeyEventResult.handled;
      }
      return KeyEventResult.ignored;
    }
    final keys = HardwareKeyboard.instance;
    if (expanded &&
        bindingsIn(
          AppScope.of(context).workspace.workspace,
          ShortcutAction.checklistLayout,
        ).any((binding) => matchesKey(binding, event, keys))) {
      toggleChecklistLayout(context);
      return KeyEventResult.handled;
    }
    final primary =
        defaultTargetPlatform == TargetPlatform.macOS ||
            defaultTargetPlatform == TargetPlatform.iOS
        ? keys.isMetaPressed
        : keys.isControlPressed;
    if (primary) return KeyEventResult.ignored;
    if (!_focus.hasPrimaryFocus) return KeyEventResult.ignored;
    if (keys.isAltPressed || keys.isShiftPressed) {
      return KeyEventResult.ignored;
    }
    if (key == LogicalKeyboardKey.keyJ || key == LogicalKeyboardKey.arrowDown) {
      _step(1);
      return KeyEventResult.handled;
    }
    if (key == LogicalKeyboardKey.keyK || key == LogicalKeyboardKey.arrowUp) {
      _step(-1);
      return KeyEventResult.handled;
    }
    if ((key == LogicalKeyboardKey.enter ||
            key == LogicalKeyboardKey.numpadEnter) &&
        _highlight != null &&
        _visible.any((item) => item.id == _highlight)) {
      _open(_highlight!);
      return KeyEventResult.handled;
    }
    return KeyEventResult.ignored;
  }

  /// The item at the top of the view as the checklist changed, and how far
  /// down the view it was: put back there once laid out, so what the
  /// person reads doesn't move as a group above it grows.
  ({int id, double top})? _anchor;

  /// This device's record, which says whether a lead's checklist shows
  /// its team's.
  ValueNotifier<Presentation>? _presentation;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final backend = AppScope.of(context);
    final pointedAt = backend.highlights.pointedAt;
    if (pointedAt != _pointedAt) {
      _pointedAt?.removeListener(_pointed);
      _pointedAt = pointedAt..addListener(_pointed);
    }
    if (backend.presentation != _presentation) {
      _presentation?.removeListener(_pointed);
      _presentation = backend.presentation..addListener(_pointed);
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
      setState(() {
        _unfolded.add(group);
        // An item opened in the list's place gives way to the list.
        if (_pageInPlace) _page = null;
      });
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
    _count(false);
    _pointedAt?.removeListener(_pointed);
    _presentation?.removeListener(_pointed);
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
        return id;
      }
    }
    return null;
  }

  /// Scrolls item [id] into view once this frame is laid out. One not
  /// built yet (far down a long list) is near [fraction] of the way: the
  /// view goes there first and looks again.
  void _goTo(int id, double fraction, {int tries = 4, bool glow = true}) {
    // Glowing as it comes into view: what pointed at it glowed it before
    // the checklist was there (a phone's page still sliding in), when no
    // one could see it.
    void glowIt() {
      final agent = AppScope.of(context).workspace.agent(widget.agentId);
      AppScope.of(context).highlights.glow(
        'checklist_item:${widget.agentId}#$id',
        [agentColor(agent?.color ?? 'slate')],
      );
    }

    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      // Opened in the list's place: its page glows.
      if (!_scroll.hasClients) {
        if (glow && _page == id) glowIt();
        return;
      }
      final place = _itemKeys[id]?.currentContext;
      if (place != null) {
        Scrollable.ensureVisible(place, alignment: 0.2);
        // Found (⌘F): it's marked, not glowed.
        if (glow) glowIt();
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
    final backend = AppScope.of(context);
    final store = backend.workspace;
    final agent = store.agent(widget.agentId);
    // A lead's checklist: its own items, or its whole team's.
    final leads = leadsOthers(store.workspace, widget.agentId);
    final team = leads && showsTeam(backend, widget.agentId);
    final scope = leads ? _ScopeSwitch(lead: widget.agentId, team: team) : null;
    if (team) {
      // The team's has no board.
      _count(false);
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          _SwitchBar(scope: scope),
          Expanded(
            child: _TeamChecklistView(
              key: ValueKey(widget.agentId),
              lead: widget.agentId,
              now: widget.now,
            ),
          ),
        ],
      );
    }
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
      // Opened, to its history and a reply.
      _page = pointed;
      _highlight = pointed;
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
            if (scope != null)
              Padding(
                padding: const EdgeInsets.only(bottom: Space.s),
                child: Align(alignment: Alignment.centerLeft, child: scope),
              ),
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
    final expanded =
        context.findAncestorWidgetOfExactType<ExpandedPane>() != null;
    // Expanded, its keys work at once (⌘B, J and K), with nothing clicked.
    // This device's choice, every checklist alike.
    final boardChosen = backend.presentation.value.checklistBoard;
    _count(expanded);
    if (expanded && !_tookKeys) {
      _tookKeys = true;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && !_focus.hasFocus) _focus.requestFocus();
      });
    } else if (!expanded) {
      _tookKeys = false;
    }
    final waiting = grouped[ChecklistGroup.waiting]!;
    final parked = grouped[ChecklistGroup.parked]!;
    final done = grouped[ChecklistGroup.done]!;
    _visible = [
      for (final item in order)
        if (!groupOf(item).folds || _unfolded.contains(groupOf(item))) item,
    ];
    final page = _page == null
        ? null
        : checklist.items.where((item) => item.id == _page).firstOrNull;
    if (page == null) _page = null;
    int foundIn(ChecklistGroup group) {
      final query = _find.marks.value.query.toLowerCase();
      if (_unfolded.contains(group) || query.isEmpty) return 0;
      return grouped[group]!
          .where((item) => _findText(item).toLowerCase().contains(query))
          .length;
    }

    void toggle(ChecklistGroup group) => setState(
      () => _unfolded.contains(group)
          ? _unfolded.remove(group)
          : _unfolded.add(group),
    );
    // Selected where the pointer is at any zoom, however far it's
    // scrolled (ScrolledSelection), each item and heading on its own.
    // Copied, each item's lines on lines of their own, and the next item
    // on a line after it.
    Widget item(
      ChecklistItem item,
      ChecklistGroup group, {
      required bool wide,
    }) => ScrolledSelection(
      key: ValueKey(item.id),
      child: CopyShape(
        lines: true,
        trail: '\n',
        // Kept as the item changes group, so a glow for the change
        // plays on at once; what's under it starts fresh in the new
        // group, easing in.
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
              child: wide
                  ? _WideRow(
                      item: item,
                      group: group,
                      store: store,
                      agentId: widget.agentId,
                      now: now,
                      goal: goalById[item.goal],
                      highlighted: _highlight == item.id || _page == item.id,
                      onOpen: () => _open(item.id),
                    )
                  : _Item(
                      item: item,
                      group: group,
                      store: store,
                      agentId: widget.agentId,
                      now: now,
                      highlighted: _highlight == item.id,
                      onOpen: () => _open(item.id),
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
            onTap: () => toggle(group),
            builder: (context, hovered) => Container(
              constraints: BoxConstraints(
                minHeight: touchFirst(context) ? Touch.target : 32,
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
                      builder: (context, _, _) {
                        final found = foundIn(group);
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

    Widget dayHeading(DateTime day, {required bool wide}) => ScrolledSelection(
      child: Padding(
        padding: EdgeInsets.fromLTRB(
          wide ? Space.l + Space.xl + Space.s : Space.s,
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
    );
    final top = <Widget>[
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
          padding: const EdgeInsets.fromLTRB(Space.s, Space.m, Space.s, 0),
          child: Text(
            'No items for this goal yet.',
            style: TypeScale.of(context).body
                .copyWith(color: palette.textFaint),
          ),
        ),
    ];
    // What holds up the team's items, after what waits on the person.
    final holdingUp = checklist.holdingUp.isEmpty
        ? null
        : ScrolledSelection(
            child: _HoldingUp(
              holdingUp: checklist.holdingUp,
              agentId: widget.agentId,
              store: store,
            ),
          );
    // Narrow: two-line rows under plain headings, what waits for the
    // person in a tinted box.
    Widget narrowList() => ListView(
      key: _list,
      controller: _scroll,
      padding: const EdgeInsets.fromLTRB(Space.s, 0, Space.s, Space.l),
      children: [
        ...top,
        if (waiting.isNotEmpty) ...[
          heading(ChecklistGroup.waiting, waiting.length),
          // One tinted box: what waits on the person, apart.
          Container(
            padding: const EdgeInsets.all(Space.xs),
            decoration: BoxDecoration(
              color: palette.signal.withValues(alpha: 0.06),
              border: Border.all(color: palette.signal.withValues(alpha: 0.4)),
              borderRadius: BorderRadius.circular(Radii.panel),
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                for (final waits in waiting)
                  item(waits, ChecklistGroup.waiting, wide: false),
              ],
            ),
          ),
        ],
        ?holdingUp,
        for (final group in [
          ChecklistGroup.inProgress,
          ChecklistGroup.blocked,
          ChecklistGroup.open,
        ])
          if (grouped[group]!.isNotEmpty) ...[
            heading(group, grouped[group]!.length),
            for (final each in grouped[group]!) item(each, group, wide: false),
          ],
        if (parked.isNotEmpty) ...[
          folded(ChecklistGroup.parked, parkedSummary(parked, now)),
          if (_unfolded.contains(ChecklistGroup.parked))
            for (final each in parked)
              item(each, ChecklistGroup.parked, wide: false),
        ],
        if (done.isNotEmpty) ...[
          folded(ChecklistGroup.done, doneSummary(done, now)),
          if (_unfolded.contains(ChecklistGroup.done))
            for (final day in days) ...[
              dayHeading(day, wide: false),
              for (final each in doneDays[day]!)
                item(each, ChecklistGroup.done, wide: false),
            ],
        ],
        if (goals.isEmpty) addGoalButton(),
      ],
    );
    // Wide: one-line rows under bands that hold at the top while their
    // rows scroll under them.
    Widget wideList() {
      Widget section(ChecklistGroup group, List<Widget> rows, Widget band) =>
          SliverMainAxisGroup(
            slivers: [
              PinnedHeaderSliver(child: ScrolledSelection(child: band)),
              SliverList.list(children: rows),
            ],
          );
      return CustomScrollView(
        key: _list,
        controller: _scroll,
        slivers: [
          SliverPadding(
            padding: const EdgeInsets.symmetric(horizontal: Space.s),
            sliver: SliverList.list(children: top),
          ),
          const SliverToBoxAdapter(child: SizedBox(height: Space.s)),
          for (final group in [
            ChecklistGroup.waiting,
            ChecklistGroup.inProgress,
            ChecklistGroup.blocked,
            ChecklistGroup.open,
          ]) ...[
            if (grouped[group]!.isNotEmpty)
              section(group, [
                for (final each in grouped[group]!)
                  item(each, group, wide: true),
              ], _Band(group: group, count: grouped[group]!.length)),
            if (group == ChecklistGroup.waiting && holdingUp != null)
              SliverPadding(
                padding: const EdgeInsets.fromLTRB(
                  Space.s,
                  0,
                  Space.s,
                  Space.s,
                ),
                sliver: SliverToBoxAdapter(child: holdingUp),
              ),
          ],
          if (parked.isNotEmpty)
            section(
              ChecklistGroup.parked,
              [
                if (_unfolded.contains(ChecklistGroup.parked))
                  for (final each in parked)
                    item(each, ChecklistGroup.parked, wide: true),
              ],
              ValueListenableBuilder(
                valueListenable: _find.marks,
                builder: (context, _, _) => _Band(
                  group: ChecklistGroup.parked,
                  count: parked.length,
                  summary: parkedSummary(parked, now),
                  open: _unfolded.contains(ChecklistGroup.parked),
                  onToggle: () => toggle(ChecklistGroup.parked),
                  found: foundIn(ChecklistGroup.parked),
                ),
              ),
            ),
          if (done.isNotEmpty)
            section(
              ChecklistGroup.done,
              [
                if (_unfolded.contains(ChecklistGroup.done))
                  for (final day in days) ...[
                    dayHeading(day, wide: true),
                    for (final each in doneDays[day]!)
                      item(each, ChecklistGroup.done, wide: true),
                  ],
              ],
              ValueListenableBuilder(
                valueListenable: _find.marks,
                builder: (context, _, _) => _Band(
                  group: ChecklistGroup.done,
                  count: done.length,
                  summary: doneSummary(done, now),
                  open: _unfolded.contains(ChecklistGroup.done),
                  onToggle: () => toggle(ChecklistGroup.done),
                  found: foundIn(ChecklistGroup.done),
                ),
              ),
            ),
          if (goals.isEmpty)
            SliverPadding(
              padding: const EdgeInsets.symmetric(horizontal: Space.s),
              sliver: SliverToBoxAdapter(child: addGoalButton()),
            ),
          const SliverToBoxAdapter(child: SizedBox(height: Space.l)),
        ],
      );
    }

    return FindScope(
      target: _find,
      child: Focus(
        focusNode: _focus,
        onKeyEvent: (node, event) => _key(node, event, expanded: expanded),
        // A click in it gives it the keys, unless a field in it has them.
        child: Listener(
          behavior: HitTestBehavior.translucent,
          onPointerDown: (_) {
            if (!_focus.hasFocus) _focus.requestFocus();
          },
          // A drag across it starts a selection in the pane's area, which
          // takes the keys: they come back once it's let go.
          onPointerUp: (_) => scheduleMicrotask(() {
            if (mounted && !_focus.hasFocus) _focus.requestFocus();
          }),
          child: LayoutBuilder(
            builder: (context, constraints) {
              final width = constraints.maxWidth;
              final board = expanded && boardChosen;
              Widget list = board
                  // Cards are things to open, not words to select: a drag
                  // across them selects nothing.
                  ? SelectionContainer.disabled(
                      child: _Board(
                        grouped: grouped,
                        goals: goalById,
                        agentId: widget.agentId,
                        store: store,
                        now: now,
                        onOpen: _open,
                      ),
                    )
                  // At accessibility text sizes the words need the room:
                  // two-line rows, whatever the width.
                  : _listWidth(context, width, opened: page != null) >=
                            checklistWideRows &&
                        MediaQuery.textScalerOf(context).scale(1) <= 1.3
                  ? wideList()
                  : narrowList();
              if (expanded || scope != null) {
                list = Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    _SwitchBar(
                      scope: scope,
                      layout: expanded
                          ? _LayoutSwitch(
                              board: boardChosen,
                              onChanged: (value) => fireAndLog(
                                backend.setChecklistLayout(board: value),
                              ),
                            )
                          : null,
                    ),
                    Expanded(child: list),
                  ],
                );
              }
              if (page == null) return list;
              final beside = _besideList(context, width);
              _pageInPlace = !beside;
              final pageView = _ItemPage(
                key: ValueKey(page.id),
                item: page,
                group: groupOf(page),
                goal: goalById[page.goal],
                agentId: widget.agentId,
                store: store,
                now: now,
                onBack: _closePage,
                inPlace: !beside,
              );
              if (!beside) {
                return _InPlaceBack(
                  agentId: widget.agentId,
                  itemId: page.id,
                  onBack: _closePage,
                  child: pageView,
                );
              }
              return Row(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Expanded(flex: 5, child: list),
                  Container(width: 1, color: palette.hairline),
                  Expanded(flex: 6, child: pageView),
                ],
              );
            },
          ),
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
                  minHeight: touchFirst(context) ? Touch.target : 0,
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
                            minHeight: touchFirst(context) ? Touch.target : 24,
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
                    minHeight: touchFirst(context) ? Touch.target : 0,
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
  /// Where a mouse last went down on it: a right click's menu opens there.
  Offset? _pointer;

  /// Its menu: with a pointer, at [at] (global), as the sidebar's are; by
  /// touch or the keyboard, the actions sheet.
  Future<void> _actions({Offset? at}) async {
    final goal = widget.goal;
    final finished = _finishedGoal(goal);
    final actions = [
      const SheetAction('Edit…', 'edit'),
      if (finished)
        const SheetAction('Reopen', 'reopen')
      else ...[
        const SheetAction('Mark done', 'done'),
        const SheetAction('Drop', 'drop'),
      ],
      const SheetAction('Remove…', 'remove', destructive: true),
    ];
    final action = at != null && !touchFirst(context)
        ? await showPointerMenu<String>(
            context,
            at: at,
            label: goal.text,
            items: [
              for (final action in actions)
                PointerMenuItem(action.label, action.value),
            ],
          )
        : await showActions<String>(
            context,
            title: goal.text,
            actions: actions,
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
    // Its colour, as on its items' chips.
    final number = Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        Dot(color: goalColor(goal.id), size: 6),
        const SizedBox(width: Space.xs),
        Text('G${goal.id}', softWrap: false, style: caption),
      ],
    );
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
        child: Listener(
          onPointerDown: (event) => _pointer =
              event.kind == PointerDeviceKind.mouse ? event.position : null,
          child: Pressable(
            onTap: widget.onTap,
            onSecondaryTap: () => _actions(at: _pointer),
            builder: (context, hovered) => Container(
              constraints: BoxConstraints(
                minHeight: touchFirst(context) ? Touch.target : 32,
              ),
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
                        // At least its column; wider with large text, never broken.
                        ConstrainedBox(
                          constraints: const BoxConstraints(
                            minWidth: Space.l + 14,
                          ),
                          child: Padding(
                            padding: const EdgeInsets.only(right: Space.s),
                            child: number,
                          ),
                        ),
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
                        // At least its column; wider with large text, never broken.
                        ConstrainedBox(
                          constraints: const BoxConstraints(
                            minWidth: Space.l + 14,
                          ),
                          child: Padding(
                            padding: const EdgeInsets.only(right: Space.s),
                            child: number,
                          ),
                        ),
                        Expanded(child: words),
                        const SizedBox(width: Space.s),
                        progress,
                      ],
                    ),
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
  bool onItsPage = false,
}) {
  String nameOf(String id) =>
      workspace.agents.where((agent) => agent.id == id).firstOrNull?.name ?? id;
  final owner = item.owner.isEmpty ? checklistAgentId : item.owner;
  if (_asked(item)) {
    final asker = item.requests.firstOrNull?.asker ?? owner;
    final askedMs = item.askedMs != 0
        ? item.askedMs.toInt()
        : item.requests.firstOrNull?.askedMs.toInt() ?? 0;
    final asked = askedMs == 0
        ? '${nameOf(asker)} asked you'
        : '${nameOf(asker)} asked you ${formatAge(askedMs, now)}';
    final request = item.requests.firstOrNull;
    return request == null || request.stepsTotal == 0
        ? asked
        : '$asked · ${stepsDoneWords(request)}';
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
  return onItsPage
      ? "${nameOf(owner)} hasn't asked you yet."
      : "${nameOf(owner)} hasn't asked you yet. Open it to reply.";
}

/// When and by whom [item] was added, under its page's properties:
/// "Added by June today at 10:14", "Added by you on 3 Dec at 09:02".
String addedWords(
  ChecklistItem item, {
  required WorkspaceStore store,
  required DateTime now,
}) {
  final first = item.log.firstOrNull;
  final by = first == null
      ? null
      : first.author.isEmpty
      ? 'you'
      : store.agent(first.author)?.name ?? first.author;
  final when = whenWords(item.created.toInt(), now);
  return by == null ? 'Added $when' : 'Added by $by $when';
}

/// When [ms] was, to follow a verb: "today at 10:14", "yesterday at
/// 09:02", "on 26 Nov at 10:14".
String whenWords(int ms, DateTime now) {
  final time = DateTime.fromMillisecondsSinceEpoch(ms);
  final today = DateTime(now.year, now.month, now.day);
  final day = DateTime(time.year, time.month, time.day);
  return day == today
      ? 'today ${atTime(ms, now)}'
      : day == DateTime(today.year, today.month, today.day - 1)
      ? 'yesterday at ${logTime(time, now: time)}'
      : 'on ${atTime(ms, now)}';
}

class _Item extends StatelessWidget {
  const _Item({
    required this.item,
    required this.group,
    required this.store,
    required this.now,
    required this.onOpen,
    this.agentId = '',
    this.highlighted = false,
    this.reference,
    this.waitSaid = false,
  });

  final ChecklistItem item;

  /// On a team's checklist, whose list it's on ("Pericolo's #287"), first
  /// on the line under its words in place of its number; its owner's
  /// face shows whoever that is.
  final String? reference;

  /// Under a heading that says what it waits on: its wait isn't said again.
  final bool waitSaid;

  /// The group it's listed in.
  final ChecklistGroup group;
  final WorkspaceStore store;

  /// Whose checklist it is: an item's owning agent when it has no owner.
  final String agentId;

  /// What "now" is, for how long ago it was asked about.
  final DateTime now;

  /// Where the keys' highlight is (J and K), or the item opened.
  final bool highlighted;

  /// Opens its page: its history, its properties and a reply.
  final VoidCallback onOpen;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final finished =
        item.status == ChecklistStatus.CHECKLIST_STATUS_DONE ||
        item.status == ChecklistStatus.CHECKLIST_STATUS_DROPPED;
    final reference = this.reference;
    final otherOwner =
        reference != null || (item.owner.isNotEmpty && item.owner != agentId);
    final ownerId = item.owner.isEmpty ? agentId : item.owner;
    final owner = otherOwner ? store.agent(ownerId) : null;
    final phone = isPhoneLayout(context);
    // The owner's face grows with the text, as the mark does.
    final face = 20 * glyphGrowth(context, size: 20);
    final large = MediaQuery.textScalerOf(context).scale(1) > 1.3;
    final caption = TypeScale.of(context).caption;
    final waiting = group == ChecklistGroup.waiting;
    final question = waiting && _asked(item)
        ? _questionOf(store, item, agentId)
        : null;
    final workspace = store.workspace;
    // At most one line under its words: what it waits on, what's being
    // done, or when it comes back.
    final detail = switch (group) {
      ChecklistGroup.waiting => waitingForYouWords(
        item,
        checklistAgentId: agentId,
        workspace: workspace,
        now: now,
      ),
      ChecklistGroup.blocked when waitSaid => item.note,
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
                agentId: item.owner.isEmpty ? agentId : item.owner,
                checklistAgentId: agentId,
                workspace: workspace,
                now: now,
              ).text,
      ChecklistGroup.parked =>
        resumesWords(item, now).isNotEmpty
            ? resumesWords(item, now)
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
    // At the largest text on a phone the number leads the detail line;
    // where a handoff chain stands comes before the rest.
    final numberUnder = phone && large;
    final step = chainStepWords(item);
    final detailText = [
      if (reference != null) reference else if (numberUnder) '#${item.id}',
      if (step.isNotEmpty) step,
      if (detail.isNotEmpty) detail,
    ].join(' · ');
    final answer = question == null
        ? null
        : Button(
            label: 'Answer',
            filled: true,
            onPressed: () => _answerQuestion(context, question),
          );
    final row = Semantics(
      container: true,
      button: true,
      child: Pressable(
        onTap: onOpen,
        builder: (context, hovered) => Container(
          constraints: BoxConstraints(
            minHeight: touchFirst(context) ? Touch.target : 0,
          ),
          padding: EdgeInsets.symmetric(
            horizontal: waiting && phone && large ? Space.xs : Space.s,
            vertical: Space.s - 2,
          ),
          decoration: BoxDecoration(
            color: highlighted
                ? palette.selected
                : hovered
                ? palette.hover
                : null,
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
                              label: owner?.name ?? ownerId,
                              child: owner == null
                                  ? UnknownCharacter(size: face)
                                  : AgentCharacter(agent: owner, size: face),
                            ),
                          ),
                        ],
                        if (!numberUnder && reference == null) ...[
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
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
    return row;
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
    // Grown with the text at accessibility sizes, as the words beside it.
    return Semantics(
      label: statusLabel(status),
      child: glyphWithText(
        context,
        size: 14,
        CustomPaint(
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
  // A wide Android window's popover answers Back before the pane does.
  if (popoverHere(context) ||
      (defaultTargetPlatform == TargetPlatform.android &&
          touchFirst(context))) {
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
    builder: (inner, close) => _TakesKeys(
      child: _ChecklistHelp(agentId: agentId, close: () => close()),
    ),
  );
}

/// Takes the keys once shown, from a message box say, so Esc reaches the
/// floating layer it's in.
class _TakesKeys extends StatefulWidget {
  const _TakesKeys({required this.child});

  final Widget child;

  @override
  State<_TakesKeys> createState() => _TakesKeysState();
}

class _TakesKeysState extends State<_TakesKeys> {
  final _node = FocusNode(debugLabel: 'Checklist help');

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _node.requestFocus();
    });
  }

  @override
  void dispose() {
    _node.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) =>
      Focus(focusNode: _node, child: widget.child);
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
          Expanded(
            child: Text(words, style: type.body.copyWith(color: palette.text)),
          ),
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
