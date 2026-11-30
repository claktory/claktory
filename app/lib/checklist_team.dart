part of 'checklist.dart';

/// How many items a band of a team's checklist shows at first, and how
/// many groups Blocked shows, as the backend pages them.
const _teamPage = 20;
const _teamGroupPage = 10;

/// The most the backend gives in one page.
const _teamPageMost = 500;

extension _TeamBand on ChecklistGroup {
  /// The band's name in GetTeamChecklist.
  String get band => switch (this) {
    ChecklistGroup.waiting => 'waiting',
    ChecklistGroup.inProgress => 'in_progress',
    ChecklistGroup.blocked => 'blocked',
    ChecklistGroup.open => 'open',
    ChecklistGroup.parked => 'parked',
    ChecklistGroup.done => 'done',
  };
}

/// Whether [agentId] leads anyone: its checklist can then show its whole
/// team's.
bool leadsOthers(Workspace workspace, String agentId) =>
    agentId.isNotEmpty &&
    workspace.agents.any((agent) => agent.leadId == agentId);

/// What a lead's checklist shows on this device: its own items, or its
/// whole team's (Presentation.checklistIdteam).
bool showsTeam(Backend backend, String agentId) =>
    leadsOthers(backend.workspace.workspace, agentId) &&
    backend.presentation.value.checklistTeam.contains(agentId);

/// How many of a team's items aren't done, for its pane's header.
int teamLeft(TeamCounts counts) =>
    counts.waiting + counts.inProgress + counts.blocked + counts.open;

/// One choice of a switch over a checklist: List or Board, a lead's own
/// items or its team's.
class _SwitchChoice extends StatelessWidget {
  const _SwitchChoice({
    required this.label,
    required this.selected,
    required this.onTap,
  });

  final String label;
  final bool selected;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Semantics(
      button: true,
      selected: selected,
      child: Pressable(
        onTap: onTap,
        builder: (context, hovered) => Container(
          constraints: BoxConstraints(
            minHeight: touchFirst(context) ? Touch.target : 0,
          ),
          padding: const EdgeInsets.symmetric(
            horizontal: Space.s,
            vertical: Space.xs,
          ),
          decoration: BoxDecoration(
            color: selected
                ? palette.selected
                : hovered
                ? palette.hover
                : null,
            borderRadius: BorderRadius.circular(Radii.control),
          ),
          // As wide as its word, in the middle of a finger's height.
          child: Align(
            widthFactor: 1,
            heightFactor: 1,
            child: Text(
              label,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TypeScale.of(context).caption.copyWith(
                color: selected ? palette.text : palette.textMuted,
                fontWeight: FontWeight.w500,
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// A lead's checklist's switch: its own items ("Bruno") or its whole
/// team's ("Team"), remembered for this device by the backend.
class _ScopeSwitch extends StatelessWidget {
  const _ScopeSwitch({required this.lead, required this.team});

  final String lead;
  final bool team;

  @override
  Widget build(BuildContext context) {
    final backend = AppScope.of(context);
    final name = backend.workspace.agent(lead)?.name ?? lead;
    void choose(bool value) {
      if (value != team) {
        fireAndLog(backend.setChecklistScope(lead, team: value));
      }
    }

    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        Flexible(
          child: _SwitchChoice(
            label: name,
            selected: !team,
            onTap: () => choose(false),
          ),
        ),
        const SizedBox(width: Space.xs),
        _SwitchChoice(label: 'Team', selected: team, onTap: () => choose(true)),
      ],
    );
  }
}

/// The words of a blocker group's heading after what it waits on: whose
/// item it is, how many it holds up, and an outside wait's next check:
/// "Abbacchio's #88 · holds up 3", "holds up 2 · checked again at 16:00".
String blockerDetails(
  BlockerGroup group, {
  required String lead,
  required WorkspaceStore store,
  required DateTime now,
}) {
  String? reference;
  if (group.kind == BlockedKind.BLOCKED_KIND_ITEM) {
    final at = group.key.lastIndexOf('#');
    if (at > 0) {
      final agent = group.key.substring(0, at);
      final id = group.key.substring(at + 1);
      reference = agent == lead
          ? '#$id'
          : "${store.agent(agent)?.name ?? agent}'s #$id";
    }
  }
  final retry = group.retryAtMs.toInt();
  return [
    ?reference,
    'holds up ${group.holding}',
    if (retry > now.millisecondsSinceEpoch)
      'checked again ${atTime(retry, now)}',
  ].join(' · ');
}

/// The line closing Waiting for you on a team's checklist: the team's
/// requests waiting for the person that are on no item.
String unlinkedWords(int count) => count == 1
    ? "1 more request waiting for you isn't on the checklist."
    : "$count more requests waiting for you aren't on the checklist.";

/// A lead's whole team's checklist: the items of every agent it leads,
/// directly or through others, and its own, in the checklist's bands.
/// Waiting for you comes first, each with its request and how far it's
/// got, then a line for requests on no item; In progress with the commits
/// that landed; Blocked grouped by what the items wait on; Open; Parked
/// and Done folded. Each band shows its first page, then Show N more. The
/// backend sends it when asked, not by itself: it's asked again whenever
/// any checklist changes.
class _TeamChecklistView extends StatefulWidget {
  const _TeamChecklistView({super.key, required this.lead, this.now});

  final String lead;
  final DateTime? now;

  @override
  State<_TeamChecklistView> createState() => _TeamChecklistViewState();
}

class _TeamChecklistViewState extends State<_TeamChecklistView> {
  final _scroll = ScrollController();
  final _focus = FocusNode(debugLabel: 'Team checklist');
  final _itemKeys = <String, GlobalKey>{};

  WorkspaceStore? _store;
  Int64? _revision;

  /// Bumped by each load, so an answer a later one overtook is dropped.
  var _generation = 0;
  var _loaded = false;
  String? _error;

  TeamCounts _counts = TeamCounts();
  final _rows = <ChecklistGroup, List<ChecklistItem>>{
    for (final group in ChecklistGroup.values)
      if (group != ChecklistGroup.blocked) group: <ChecklistItem>[],
  };
  var _blocked = <BlockerGroup>[];

  /// A blocker group's items once more than its first five show, by key.
  final _groupRows = <String, List<ChecklistItem>>{};

  /// Whether Done's last page came full, so it may have more.
  var _doneMore = false;

  /// Parked and Done unfolded.
  final _unfolded = <ChecklistGroup>{};

  /// Blocker groups folded or unfolded against how they start (the first
  /// open in a wide pane, the rest folded), by key.
  final _toggled = <String>{};

  /// The item opened, by whose list it's on and its number.
  ({String list, int id})? _page;
  var _pageInPlace = false;

  Backend get _backend => AppScope.of(context);

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final store = AppScope.of(context).workspace;
    if (!identical(store, _store)) {
      _store?.removeListener(_changed);
      _store = store..addListener(_changed);
      _revision = store.workspace.checklistsRevision;
      _load();
    }
  }

  @override
  void didUpdateWidget(_TeamChecklistView old) {
    super.didUpdateWidget(old);
    if (old.lead != widget.lead) {
      _loaded = false;
      _blocked = [];
      _groupRows.clear();
      for (final rows in _rows.values) {
        rows.clear();
      }
      _page = null;
      _load();
    }
  }

  /// A checklist changed somewhere: the team's is asked for again.
  void _changed() {
    final revision = _store?.workspace.checklistsRevision;
    if (revision == null || revision == _revision) return;
    _revision = revision;
    _load();
  }

  @override
  void dispose() {
    _store?.removeListener(_changed);
    _find.dispose();
    _scroll.dispose();
    _focus.dispose();
    super.dispose();
  }

  List<ChecklistItem> _bandOf(TeamChecklist answer, ChecklistGroup group) =>
      switch (group) {
        ChecklistGroup.waiting => answer.waiting,
        ChecklistGroup.inProgress => answer.inProgress,
        ChecklistGroup.open => answer.open,
        ChecklistGroup.parked => answer.parked,
        ChecklistGroup.done => answer.done,
        ChecklistGroup.blocked => const [],
      };

  /// Asks for the team's checklist: each band's first page, and as many
  /// as already show of a band or group shown past it.
  Future<void> _load() async {
    final backend = _backend;
    final lead = widget.lead;
    final generation = ++_generation;
    final wanted = {
      for (final entry in _rows.entries)
        if (entry.value.length > _teamPage) entry.key: entry.value.length,
      if (_blocked.length > _teamGroupPage)
        ChecklistGroup.blocked: _blocked.length,
    };
    final groupsWanted = {
      for (final entry in _groupRows.entries) entry.key: entry.value.length,
    };
    try {
      final first = await backend.getTeamChecklist(lead);
      final bands = <ChecklistGroup, TeamChecklist>{};
      for (final MapEntry(key: group, value: count) in wanted.entries) {
        bands[group] = await backend.getTeamChecklist(
          lead,
          band: group.band,
          limit: math.min(count, _teamPageMost),
        );
      }
      final groups = <String, List<ChecklistItem>>{};
      for (final MapEntry(key: key, value: count) in groupsWanted.entries) {
        try {
          final answer = await backend.getTeamChecklist(
            lead,
            band: ChecklistGroup.blocked.band,
            group: key,
            limit: math.min(count, _teamPageMost),
          );
          if (answer.blocked.firstOrNull case final group?) {
            groups[key] = group.items;
          }
        } on RequestFailure {
          // Nothing waits on it any more.
        }
      }
      if (!mounted || generation != _generation) return;
      setState(() {
        _loaded = true;
        _error = null;
        _counts = first.counts;
        for (final group in _rows.keys) {
          _rows[group] = _bandOf(bands[group] ?? first, group).toList();
        }
        _doneMore =
            _rows[ChecklistGroup.done]!.length >=
            (wanted[ChecklistGroup.done] ?? _teamPage);
        _blocked = (bands[ChecklistGroup.blocked] ?? first).blocked.toList();
        _groupRows
          ..clear()
          ..addAll(groups);
      });
      backend.teamCounts.value = {
        ...backend.teamCounts.value,
        lead: first.counts,
      };
    } on RequestFailure catch (failure) {
      if (!mounted || generation != _generation) return;
      setState(() => _error = failure.message);
    }
  }

  /// How many [group] has in all, or null when it isn't counted (Done).
  int? _total(ChecklistGroup group) => switch (group) {
    ChecklistGroup.waiting => _counts.waiting,
    ChecklistGroup.inProgress => _counts.inProgress,
    ChecklistGroup.blocked => _counts.blockerGroups,
    ChecklistGroup.open => _counts.open,
    ChecklistGroup.parked => _counts.parked,
    ChecklistGroup.done => null,
  };

  /// How many more of [group] there are to show; for Done, a page's worth
  /// while its last came full.
  int _left(ChecklistGroup group) {
    final total = _total(group);
    if (total == null) return _doneMore ? _teamPage : 0;
    final have = group == ChecklistGroup.blocked
        ? _blocked.length
        : _rows[group]!.length;
    return math.max(0, total - have);
  }

  String _key(ChecklistItem item) =>
      '${item.list.isEmpty ? widget.lead : item.list}#${item.id}';

  /// Shows the rest of [group], at most a page of the backend's.
  Future<void> _showMore(ChecklistGroup group) async {
    final blocked = group == ChecklistGroup.blocked;
    final have = blocked ? _blocked.length : _rows[group]!.length;
    final limit = math.min(_left(group), _teamPageMost);
    if (limit == 0) return;
    try {
      final answer = await _backend.getTeamChecklist(
        widget.lead,
        band: group.band,
        offset: have,
        limit: limit,
      );
      if (!mounted) return;
      setState(() {
        if (blocked) {
          final keys = {for (final group in _blocked) group.key};
          _blocked = [
            ..._blocked,
            for (final group in answer.blocked)
              if (!keys.contains(group.key)) group,
          ];
        } else {
          final rows = _rows[group]!;
          final keys = {for (final item in rows) _key(item)};
          final more = _bandOf(answer, group);
          rows.addAll(more.where((item) => !keys.contains(_key(item))));
          if (group == ChecklistGroup.done) _doneMore = more.length >= limit;
        }
      });
    } on RequestFailure catch (failure) {
      if (mounted) setState(() => _error = failure.message);
    }
  }

  /// Shows the rest of [group]'s items, past its first five.
  Future<void> _showMoreIn(BlockerGroup group) async {
    final have = _groupRows[group.key] ?? group.items;
    try {
      final answer = await _backend.getTeamChecklist(
        widget.lead,
        band: ChecklistGroup.blocked.band,
        group: group.key,
        offset: have.length,
        limit: math.min(group.holding - have.length, _teamPageMost),
      );
      if (!mounted) return;
      final keys = {for (final item in have) _key(item)};
      setState(
        () => _groupRows[group.key] = [
          ...have,
          for (final item
              in answer.blocked.firstOrNull?.items ?? <ChecklistItem>[])
            if (!keys.contains(_key(item))) item,
        ],
      );
    } on RequestFailure catch (failure) {
      if (mounted) setState(() => _error = failure.message);
    }
  }

  void _open(ChecklistItem item) {
    _highlight = _key(item);
    setState(
      () => _page = (
        list: item.list.isEmpty ? widget.lead : item.list,
        id: item.id,
      ),
    );
    _focus.requestFocus();
  }

  void _closePage() {
    setState(() => _page = null);
    _focus.requestFocus();
  }

  /// Every item loaded, in the order listed, with its band and, in
  /// Blocked, its group's key.
  Iterable<({ChecklistItem item, ChecklistGroup group, String? blocker})>
  get _everything sync* {
    for (final group in [ChecklistGroup.waiting, ChecklistGroup.inProgress]) {
      for (final item in _rows[group]!) {
        yield (item: item, group: group, blocker: null);
      }
    }
    for (final blocker in _blocked) {
      for (final item in _groupRows[blocker.key] ?? blocker.items) {
        yield (item: item, group: ChecklistGroup.blocked, blocker: blocker.key);
      }
    }
    for (final group in [
      ChecklistGroup.open,
      ChecklistGroup.parked,
      ChecklistGroup.done,
    ]) {
      for (final item in _rows[group]!) {
        yield (item: item, group: group, blocker: null);
      }
    }
  }

  /// Find (⌘F): the words of the items shown so far, folded ones too.
  late final _find = LocalFind(
    placeholder: "Search the team's checklist",
    items: () => [
      for (final each in _everything) (_key(each.item), each.item.text),
    ],
    go: (key, _) {
      if (key is! String) return;
      final found = _everything
          .where((each) => _key(each.item) == key)
          .firstOrNull;
      if (found == null) return;
      setState(() {
        if (found.group.folds) _unfolded.add(found.group);
        if (found.blocker case final blocker?) {
          if (!_groupOpen(blocker, wide: _wide) && !_toggled.remove(blocker)) {
            _toggled.add(blocker);
          }
        }
        if (_pageInPlace) _page = null;
      });
      WidgetsBinding.instance.addPostFrameCallback((_) {
        final place = _itemKeys[key]?.currentContext;
        if (mounted && place != null) {
          Scrollable.ensureVisible(place, alignment: 0.2);
        }
      });
    },
  );

  /// Whether the rows were one-line at the last layout.
  var _wide = true;

  bool _groupOpen(String key, {required bool wide}) {
    final first = _blocked.firstOrNull?.key == key;
    return (wide && first) != _toggled.contains(key);
  }

  /// The row the keys' highlight is on (J and K, or ↓ and ↑), by key.
  String? _highlight;

  /// The rows as listed, folded ones left out: where the keys move.
  var _shown = const <ChecklistItem>[];

  /// Whether, expanded, it has taken the keys yet: once each time.
  var _tookKeys = false;

  /// Moves the highlight [by] rows, into view.
  void _step(int by) {
    if (_shown.isEmpty) return;
    final at = _shown.indexWhere((item) => _key(item) == _highlight);
    final next = at < 0
        ? (by > 0 ? 0 : _shown.length - 1)
        : (at + by).clamp(0, _shown.length - 1);
    final key = _key(_shown[next]);
    setState(() => _highlight = key);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      final place = _itemKeys[key]?.currentContext;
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

  /// As the lead's own list: J and K or ↓ and ↑ move, Return opens, Esc
  /// goes back from an opened item; a reply being typed keeps its keys.
  KeyEventResult _onKey(FocusNode node, KeyEvent event) {
    if (event is! KeyDownEvent && event is! KeyRepeatEvent) {
      return KeyEventResult.ignored;
    }
    if (typingInField()) return KeyEventResult.ignored;
    final key = event.logicalKey;
    if (key == LogicalKeyboardKey.escape) {
      if (event is! KeyDownEvent || _page == null) {
        return KeyEventResult.ignored;
      }
      _closePage();
      return KeyEventResult.handled;
    }
    final keys = HardwareKeyboard.instance;
    if (!_focus.hasPrimaryFocus ||
        keys.isMetaPressed ||
        keys.isControlPressed ||
        keys.isAltPressed ||
        keys.isShiftPressed) {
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
    if (key == LogicalKeyboardKey.enter ||
        key == LogicalKeyboardKey.numpadEnter) {
      final item = _shown.where((item) => _key(item) == _highlight).firstOrNull;
      if (item == null) return KeyEventResult.ignored;
      _open(item);
      return KeyEventResult.handled;
    }
    return KeyEventResult.ignored;
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final caption = type.caption;
    final store = AppScope.of(context).workspace;
    final highlights = AppScope.of(context).highlights;
    final now = widget.now ?? DateTime.now();
    final error = _error;
    if (!_loaded) {
      if (error == null) return const SizedBox.shrink();
      return ListView(
        padding: const EdgeInsets.all(Space.m),
        children: [
          Text(error, style: type.body.copyWith(color: palette.textMuted)),
          const SizedBox(height: Space.s),
          Align(
            alignment: Alignment.centerLeft,
            child: Button(label: 'Try again', onPressed: _load),
          ),
        ],
      );
    }
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _find.refresh();
    });
    final everything = _everything.toList();
    _shown = [
      for (final each in everything)
        if (!each.group.folds || _unfolded.contains(each.group))
          if (each.blocker == null || _groupOpen(each.blocker!, wide: _wide))
            each.item,
    ];
    // Expanded, its keys work at once, with nothing clicked.
    final expanded =
        context.findAncestorWidgetOfExactType<ExpandedPane>() != null;
    if (expanded && !_tookKeys) {
      _tookKeys = true;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && !_focus.hasFocus) _focus.requestFocus();
      });
    } else if (!expanded) {
      _tookKeys = false;
    }
    final keys = {for (final each in everything) _key(each.item)};
    _itemKeys.removeWhere((key, _) => !keys.contains(key));
    final page = _page;
    final opened = page == null
        ? null
        : everything
              .where((each) => _key(each.item) == '${page.list}#${page.id}')
              .firstOrNull;
    if (opened == null) _page = null;
    final lead = store.agent(widget.lead);
    final empty =
        everything.isEmpty && _counts.unlinked == 0 && _blocked.isEmpty;

    Widget row(
      ChecklistItem item,
      ChecklistGroup group, {
      required bool wide,
      bool inGroup = false,
    }) {
      final list = item.list.isEmpty ? widget.lead : item.list;
      final key = _key(item);
      final reference = teamReference(item, lead: widget.lead, store: store);
      final highlighted =
          _highlight == key || (_page?.list == list && _page?.id == item.id);
      final shown = wide
          ? _WideRow(
              item: item,
              group: group,
              store: store,
              agentId: list,
              now: now,
              goal: null,
              highlighted: highlighted,
              onOpen: () => _open(item),
              reference: reference,
              waitSaid: inGroup,
            )
          : Padding(
              padding: const EdgeInsets.symmetric(horizontal: Space.s),
              child: _Item(
                item: item,
                group: group,
                store: store,
                agentId: list,
                now: now,
                highlighted: highlighted,
                onOpen: () => _open(item),
                reference: reference,
                waitSaid: inGroup,
              ),
            );
      return ScrolledSelection(
        key: ValueKey(key),
        child: CopyShape(
          lines: true,
          trail: '\n',
          child: Glow(
            store: highlights,
            matches: (glowing) => glowing == 'checklistIditem:$key',
            side: AxisDirection.left,
            child: LocalFindMarks(
              key: _itemKeys.putIfAbsent(key, GlobalKey.new),
              find: _find,
              itemKey: key,
              child: inGroup
                  ? Padding(
                      padding: const EdgeInsets.only(left: Space.l),
                      child: shown,
                    )
                  : shown,
            ),
          ),
        ),
      );
    }

    Widget link(String label, VoidCallback onTap) => Semantics(
      link: true,
      child: Pressable(
        onTap: onTap,
        builder: (context, hovered) => Container(
          constraints: BoxConstraints(
            minHeight: touchFirst(context) ? Touch.target : 0,
          ),
          alignment: Alignment.centerLeft,
          child: Text(
            label,
            style: caption.copyWith(
              color: hovered ? palette.text : palette.textMuted,
              decoration: TextDecoration.underline,
              decorationColor: palette.textFaint,
            ),
          ),
        ),
      ),
    );

    Widget more(String label, VoidCallback onTap, {double indent = 0}) =>
        Padding(
          padding: EdgeInsets.fromLTRB(
            Space.l + indent,
            Space.xs,
            Space.l,
            Space.xs,
          ),
          child: Unselectable(child: link(label, onTap)),
        );

    List<Widget> showMore(ChecklistGroup group) {
      final left = _left(group);
      if (left == 0) return const [];
      final label = group == ChecklistGroup.done
          ? 'Show more'
          : group == ChecklistGroup.blocked
          ? 'Show $left more ${left == 1 ? 'group' : 'groups'}'
          : 'Show $left more';
      return [more(label, () => _showMore(group))];
    }

    Widget section(Widget band, List<Widget> rows) => SliverMainAxisGroup(
      slivers: [
        PinnedHeaderSliver(child: ScrolledSelection(child: band)),
        SliverList.list(children: rows),
      ],
    );

    String doneWords() {
      final parts = [
        if (_counts.doneToday > 0) '${_counts.doneToday} today',
        if (_counts.doneWeek > _counts.doneToday)
          '${_counts.doneWeek} this week',
      ];
      return parts.isEmpty ? 'None this week' : parts.join(' · ');
    }

    void toggle(ChecklistGroup group) => setState(
      () => _unfolded.contains(group)
          ? _unfolded.remove(group)
          : _unfolded.add(group),
    );

    Widget list(bool wide) {
      final indent = wide ? _referenceWidth : 0.0;
      final waiting = _rows[ChecklistGroup.waiting]!;
      return CustomScrollView(
        controller: _scroll,
        slivers: [
          if (empty)
            SliverPadding(
              padding: const EdgeInsets.all(Space.m),
              sliver: SliverToBoxAdapter(
                child: Text(
                  lead == null
                      ? "Nothing on the team's checklist yet."
                      : "Nothing on ${lead.name}'s team's checklist yet.",
                  style: type.body.copyWith(color: palette.textFaint),
                ),
              ),
            ),
          if (waiting.isNotEmpty || _counts.unlinked > 0)
            section(
              _Band(
                group: ChecklistGroup.waiting,
                count: _counts.waiting,
                indent: indent,
              ),
              [
                for (final item in waiting)
                  row(item, ChecklistGroup.waiting, wide: wide),
                ...showMore(ChecklistGroup.waiting),
                if (_counts.unlinked > 0)
                  Container(
                    padding: const EdgeInsets.fromLTRB(
                      Space.l,
                      Space.xs,
                      Space.l,
                      Space.xs,
                    ),
                    decoration: BoxDecoration(
                      border: Border(
                        bottom: BorderSide(color: palette.hairline),
                      ),
                    ),
                    child: Wrap(
                      crossAxisAlignment: WrapCrossAlignment.center,
                      spacing: Space.xs,
                      children: [
                        Text(
                          unlinkedWords(_counts.unlinked),
                          style: caption.copyWith(color: palette.textMuted),
                        ),
                        Unselectable(
                          child: link(
                            wide ? 'Open Needs you' : 'Needs you',
                            () => AppScope.openPage(context, AppPage.inbox),
                          ),
                        ),
                      ],
                    ),
                  ),
              ],
            ),
          if (_rows[ChecklistGroup.inProgress]!.isNotEmpty)
            section(
              _Band(
                group: ChecklistGroup.inProgress,
                count: _counts.inProgress,
                indent: indent,
              ),
              [
                for (final item in _rows[ChecklistGroup.inProgress]!)
                  row(item, ChecklistGroup.inProgress, wide: wide),
                ...showMore(ChecklistGroup.inProgress),
              ],
            ),
          if (_blocked.isNotEmpty)
            section(
              _Band(
                group: ChecklistGroup.blocked,
                count: _counts.blocked,
                indent: indent,
              ),
              [
                for (final blocker in _blocked) ...[
                  _BlockerHeading(
                    group: blocker,
                    lead: widget.lead,
                    store: store,
                    now: now,
                    wide: wide,
                    open: _groupOpen(blocker.key, wide: wide),
                    onToggle: () => setState(
                      () => _toggled.contains(blocker.key)
                          ? _toggled.remove(blocker.key)
                          : _toggled.add(blocker.key),
                    ),
                  ),
                  if (_groupOpen(blocker.key, wide: wide)) ...[
                    for (final item in _groupRows[blocker.key] ?? blocker.items)
                      row(
                        item,
                        ChecklistGroup.blocked,
                        wide: wide,
                        inGroup: true,
                      ),
                    if (blocker.holding >
                        (_groupRows[blocker.key] ?? blocker.items).length)
                      more(
                        'Show ${blocker.holding - (_groupRows[blocker.key] ?? blocker.items).length} more',
                        () => _showMoreIn(blocker),
                        indent: Space.l,
                      ),
                  ],
                ],
                ...showMore(ChecklistGroup.blocked),
              ],
            ),
          if (_rows[ChecklistGroup.open]!.isNotEmpty)
            section(
              _Band(
                group: ChecklistGroup.open,
                count: _counts.open,
                indent: indent,
              ),
              [
                for (final item in _rows[ChecklistGroup.open]!)
                  row(item, ChecklistGroup.open, wide: wide),
                ...showMore(ChecklistGroup.open),
              ],
            ),
          for (final group in [ChecklistGroup.parked, ChecklistGroup.done])
            if (_rows[group]!.isNotEmpty)
              section(
                ValueListenableBuilder(
                  valueListenable: _find.marks,
                  builder: (context, marks, _) {
                    final query = marks.query.toLowerCase();
                    final found = _unfolded.contains(group) || query.isEmpty
                        ? 0
                        : _rows[group]!
                              .where(
                                (item) =>
                                    item.text.toLowerCase().contains(query),
                              )
                              .length;
                    return _Band(
                      group: group,
                      count: group == ChecklistGroup.parked
                          ? _counts.parked
                          : _rows[group]!.length,
                      summary: group == ChecklistGroup.parked
                          ? '${_counts.parked}'
                          : doneWords(),
                      open: _unfolded.contains(group),
                      onToggle: () => toggle(group),
                      found: found,
                      indent: indent,
                    );
                  },
                ),
                [
                  if (_unfolded.contains(group)) ...[
                    for (final item in _rows[group]!)
                      row(item, group, wide: wide),
                    ...showMore(group),
                  ],
                ],
              ),
          if (error != null)
            SliverPadding(
              padding: const EdgeInsets.all(Space.m),
              sliver: SliverToBoxAdapter(
                child: Text(
                  error,
                  style: caption.copyWith(color: palette.textMuted),
                ),
              ),
            ),
          const SliverToBoxAdapter(child: SizedBox(height: Space.l)),
        ],
      );
    }

    return FindScope(
      target: _find,
      child: Focus(
        focusNode: _focus,
        onKeyEvent: _onKey,
        child: Listener(
          behavior: HitTestBehavior.translucent,
          onPointerDown: (_) {
            if (!_focus.hasFocus) _focus.requestFocus();
          },
          onPointerUp: (_) => scheduleMicrotask(() {
            if (mounted && !_focus.hasFocus) _focus.requestFocus();
          }),
          child: LayoutBuilder(
            builder: (context, constraints) {
              final width = constraints.maxWidth;
              final beside = _besideList(context, width);
              final wide =
                  _listWidth(context, width, opened: opened != null) >=
                      checklistWideRows &&
                  MediaQuery.textScalerOf(context).scale(1) <= 1.3;
              _wide = wide;
              final shown = list(wide);
              if (opened == null) return shown;
              _pageInPlace = !beside;
              final listId = opened.item.list.isEmpty
                  ? widget.lead
                  : opened.item.list;
              final pageView = _ItemPage(
                key: ValueKey(_key(opened.item)),
                item: opened.item,
                group: opened.group,
                goal: null,
                agentId: listId,
                store: store,
                now: now,
                onBack: _closePage,
                inPlace: !beside,
                team: widget.lead,
              );
              if (!beside) {
                return _InPlaceBack(
                  agentId: listId,
                  itemId: opened.item.id,
                  onBack: _closePage,
                  child: pageView,
                );
              }
              return Row(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Expanded(flex: 5, child: shown),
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

/// A group in a team's Blocked: what its items wait on, then whose item
/// that is, how many it holds up and an outside wait's next check. A
/// click folds or unfolds its items. On one line when [wide], else its
/// details on a line of their own under its words, both wrapping.
class _BlockerHeading extends StatelessWidget {
  const _BlockerHeading({
    required this.group,
    required this.lead,
    required this.store,
    required this.now,
    required this.wide,
    required this.open,
    required this.onToggle,
  });

  final BlockerGroup group;
  final String lead;
  final WorkspaceStore store;
  final DateTime now;
  final bool wide;
  final bool open;
  final VoidCallback onToggle;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final words = type.body.copyWith(color: palette.text);
    final faint = type.caption.copyWith(color: palette.textFaint);
    final faceOf = switch (group.kind) {
      BlockedKind.BLOCKED_KIND_ITEM when group.owner.isNotEmpty => group.owner,
      BlockedKind.BLOCKED_KIND_AGENT => group.key,
      _ => null,
    };
    final face = faceOf == null ? null : store.agent(faceOf);
    final faceSize = 18 * glyphGrowth(context, size: 18);
    final details = blockerDetails(group, lead: lead, store: store, now: now);
    return Semantics(
      button: true,
      expanded: open,
      child: Pressable(
        onTap: onToggle,
        builder: (context, hovered) => Container(
          constraints: BoxConstraints(
            minHeight: touchFirst(context) ? Touch.target : 34,
          ),
          padding: const EdgeInsets.symmetric(horizontal: Space.l),
          decoration: BoxDecoration(
            color: hovered ? palette.hover : null,
            border: Border(bottom: BorderSide(color: palette.hairline)),
          ),
          child: Row(
            children: [
              Chevron(color: palette.textFaint, down: open),
              const SizedBox(width: Space.s),
              if (faceOf != null) ...[
                Unselectable(
                  child: face == null
                      ? UnknownCharacter(size: faceSize)
                      : AgentCharacter(agent: face, size: faceSize),
                ),
                const SizedBox(width: Space.s),
              ],
              Expanded(
                child: wide
                    ? Text.rich(
                        TextSpan(
                          children: [
                            TextSpan(text: group.text, style: words),
                            TextSpan(text: ' · $details', style: faint),
                          ],
                        ),
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                      )
                    : Padding(
                        padding: const EdgeInsets.symmetric(vertical: Space.s),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(group.text, style: words),
                            Text(details, style: faint),
                          ],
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
