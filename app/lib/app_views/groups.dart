// A Groups panel: a query's rows as cards in sections, by one column's
// value (a work board's Ready, In progress, Blocked; a bugs table's
// severities), side by side while each section has room and one under
// another where it hasn't. Each card can open its place in Claktory.
import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/widgets.dart';

import '../controls.dart';
import '../identity.dart';
import '../mobile/metrics.dart';
import '../open_place.dart';
import 'calendar.dart' show parseOpenTarget;
import 'charts.dart';
import 'tag.dart';

/// The most rows a Groups panel reads, the most sections it makes, and the
/// cards a section shows before "Show all".
const maxGroupRows = 500;
const maxGroups = 12;
const groupCardsShown = 10;

/// The least width a section takes side by side.
const groupColumnWidth = 200.0;

/// One row of a Groups panel's table, as its card shows it.
typedef GroupRecord = ({
  String title,
  String detail,
  String badge,
  TagTone tone,
  OpenTarget? link,
});

/// What a section holds: a card, or a head card with the rows under it
/// (three tasks waiting on one item, under that item).
sealed class GroupItem {
  const GroupItem();
}

final class GroupCard extends GroupItem {
  const GroupCard(this.record);

  final GroupRecord record;
}

final class GroupNest extends GroupItem {
  GroupNest({required this.title, required this.link});

  final String title;
  final OpenTarget? link;
  final under = <GroupRecord>[];
}

/// A section: its title, and its items in the table's order.
typedef GroupSection = ({String title, List<GroupItem> items, int count});

/// How a Groups panel reads its table: each a column's name, or null for
/// none. [groups] lists the sections in order, each shown even when empty;
/// null makes one per value, in the order they come.
typedef GroupColumns = ({
  String groupBy,
  List<({String value, String title})>? groups,
  String? title,
  String? detail,
  String? badge,
  String? badgeTone,
  String? link,
  String? nestBy,
  String? nestTitle,
  String? nestLink,
});

/// [table]'s rows in sections by [columns], with how many rows were left
/// out past [maxGroupRows] and whether the query had more than it answered
/// with. A named column the table doesn't have reads as
/// empty. Rows whose value isn't one of [GroupColumns.groups] (or past
/// [maxGroups] values) go in a last section, "Other".
({List<GroupSection> sections, int left, bool more}) groupSections(
  AppTable table,
  GroupColumns columns,
) {
  int at(String? name) => name == null ? -1 : table.columns.indexOf(name);
  final by = at(columns.groupBy);
  var title = at(columns.title);
  if (columns.title == null) {
    // The first column of words that isn't the sections'.
    for (var i = 0; i < table.columns.length; i++) {
      if (i != by && !table.numeric(i)) {
        title = i;
        break;
      }
    }
  }
  final detail = at(columns.detail);
  final badge = at(columns.badge);
  final tone = at(columns.badgeTone);
  final link = at(columns.link);
  final nestBy = at(columns.nestBy);
  final nestTitle = at(columns.nestTitle);
  final nestLink = at(columns.nestLink);
  String text(List<Object?> row, int column) =>
      column < 0 || column >= row.length ? '' : cellText(row[column]).trim();
  Object? raw(List<Object?> row, int column) =>
      column < 0 || column >= row.length ? null : row[column];

  final order = <String, String>{
    for (final group in columns.groups ?? const []) group.value: group.title,
  };
  final listed = columns.groups != null;
  final items = <String, List<GroupItem>>{
    for (final value in order.keys) value: [],
  };
  final counts = <String, int>{for (final value in order.keys) value: 0};
  final nests = <String, Map<String, GroupNest>>{};
  const other = '\u0000other';
  final rows = table.rows.take(maxGroupRows);
  for (final row in rows) {
    var value = text(row, by);
    if (!order.containsKey(value)) {
      if (listed || order.length >= maxGroups || value.isEmpty) {
        value = other;
      } else {
        order[value] = value;
      }
    }
    final record = (
      title: text(row, title),
      detail: text(row, detail),
      badge: text(row, badge),
      tone: switch (text(row, tone)) {
        'signal' => TagTone.signal,
        'danger' => TagTone.danger,
        _ => TagTone.muted,
      },
      link: parseOpenTarget(raw(row, link)),
    );
    final list = items.putIfAbsent(value, () => []);
    counts[value] = (counts[value] ?? 0) + 1;
    // Rows under one thing: only with a value saying which (one not
    // shared with this app has none, and nests with nothing).
    final key = text(row, nestBy);
    if (key.isEmpty) {
      list.add(GroupCard(record));
      continue;
    }
    final inSection = nests.putIfAbsent(value, () => {});
    final nest = inSection[key];
    if (nest == null) {
      final head = text(row, nestTitle);
      final made = GroupNest(
        title: head.isEmpty ? key : head,
        link: parseOpenTarget(raw(row, nestLink)),
      );
      made.under.add(record);
      inSection[key] = made;
      list.add(made);
    } else {
      nest.under.add(record);
    }
  }
  return (
    sections: [
      for (final MapEntry(key: value, value: name) in order.entries)
        (title: name, items: items[value]!, count: counts[value]!),
      if (items[other] case final rest?)
        (title: 'Other', items: rest, count: counts[other]!),
    ],
    left: math.max(0, table.rows.length - maxGroupRows),
    more: table.more,
  );
}

/// A Groups panel: [sections] side by side while each has
/// [groupColumnWidth], within [height] (scrolling inside, a drag past its
/// end going on to the page), else one under another, as tall as its cards.
class AppGroups extends StatefulWidget {
  const AppGroups({
    super.key,
    required this.sections,
    this.left = 0,
    this.more = false,
    this.label = '',
    this.height,
  });

  /// Null when the data isn't a table.
  final List<GroupSection>? sections;
  final int left;

  /// The query had rows past the ones it sent, uncounted.
  final bool more;
  final String label;
  final double? height;

  @override
  State<AppGroups> createState() => _AppGroupsState();
}

class _AppGroupsState extends State<AppGroups> {
  /// The sections opened past their first cards, by title.
  final _all = <String>{};

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final sections = widget.sections;
    final caption = type.caption.copyWith(color: palette.textFaint);
    final Widget body;
    if (sections == null) {
      body = Text("Can't show this as a board.", style: caption);
    } else {
      body = LayoutBuilder(
        builder: (context, box) {
          final side =
              box.hasBoundedWidth &&
              sections.length > 1 &&
              box.maxWidth >=
                  sections.length * groupColumnWidth +
                      (sections.length - 1) * Space.m;
          final shown = [for (final section in sections) _section(section)];
          final groups = side
              ? Row(
                  spacing: Space.m,
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [for (final one in shown) Expanded(child: one)],
                )
              : Column(
                  spacing: Space.l,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: shown,
                );
          final all = Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: Space.s,
            children: [
              groups,
              if (widget.left > 0)
                Text(
                  widget.more
                      ? 'At least ${widget.left} more not shown'
                      : '${widget.left} more not shown',
                  style: caption,
                )
              else if (widget.more)
                Text('More not shown', style: caption),
            ],
          );
          // Sections one under another are as tall as their cards, so a
          // phone scrolls the page through them, never a box inside it.
          final height = widget.height;
          if (!side || height == null) return all;
          return SizedBox(
            height: height,
            child: HandOn(
              child: SingleChildScrollView(
                physics: const ClampingScrollPhysics(),
                child: all,
              ),
            ),
          );
        },
      );
    }
    if (widget.label.isEmpty) return body;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      spacing: Space.xs,
      children: [
        Semantics(
          header: true,
          child: Text(widget.label, style: panelTitle(context)),
        ),
        body,
      ],
    );
  }

  Widget _section(GroupSection section) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final all = _all.contains(section.title);
    final shown = all
        ? section.items
        : section.items.take(groupCardsShown).toList();
    final hidden = section.items.length - shown.length;
    final count = section.count;
    return Semantics(
      container: true,
      explicitChildNodes: true,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: Space.s,
        children: [
          Semantics(
            header: true,
            label: '${section.title}, $count ${count == 1 ? 'item' : 'items'}',
            excludeSemantics: true,
            child: Text.rich(
              TextSpan(
                children: [
                  TextSpan(
                    text: section.title,
                    style: type.label.copyWith(
                      color: palette.text,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  TextSpan(
                    text: '  $count',
                    style: type.label.copyWith(color: palette.textMuted),
                  ),
                ],
              ),
            ),
          ),
          if (section.items.isEmpty)
            Text(
              'None',
              style: type.caption.copyWith(color: palette.textFaint),
            ),
          for (final item in shown)
            switch (item) {
              GroupCard(:final record) => _Card(record: record),
              final GroupNest nest => _Nest(nest: nest),
            },
          if (hidden > 0)
            Align(
              alignment: AlignmentDirectional.centerStart,
              child: Button(
                label: 'Show all (${section.items.length})',
                onPressed: () => setState(() => _all.add(section.title)),
              ),
            ),
        ],
      ),
    );
  }
}

/// A head card and the cards under it, set in under a line.
class _Nest extends StatelessWidget {
  const _Nest({required this.nest});

  final GroupNest nest;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final count = nest.under.length;
    return Semantics(
      container: true,
      explicitChildNodes: true,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: Space.xs,
        children: [
          _Card(
            record: (
              title: nest.title,
              detail: '$count ${count == 1 ? 'item' : 'items'}',
              badge: '',
              tone: TagTone.muted,
              link: nest.link,
            ),
          ),
          Container(
            margin: const EdgeInsetsDirectional.only(start: Space.s),
            padding: const EdgeInsetsDirectional.only(start: Space.s),
            decoration: BoxDecoration(
              border: BorderDirectional(
                start: BorderSide(color: palette.hairline, width: 2),
              ),
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              spacing: Space.xs,
              children: [for (final one in nest.under) _Card(record: one)],
            ),
          ),
        ],
      ),
    );
  }
}

/// A record's card: its title (up to 3 lines), its badge and detail under
/// it. With a link and a way to open it, a tap opens its place, or says
/// why it can't.
class _Card extends StatefulWidget {
  const _Card({required this.record});

  final GroupRecord record;

  static const titleLines = 3;

  @override
  State<_Card> createState() => _CardState();
}

class _CardState extends State<_Card> {
  /// Why its place can't be opened, once a tap found it gone.
  String? _gone;

  Future<void> _open(OpenPlace place, OpenTarget target) async {
    final why = await place
        .gone(target)
        .then<String?>((why) => why)
        .timeout(const Duration(seconds: 1), onTimeout: () => null)
        .catchError((Object _) => null);
    if (!mounted) return;
    if (why != null) {
      setState(() => _gone = why);
      return;
    }
    place.open(context, target);
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final record = widget.record;
    final place = OpenPlace.maybeOf(context);
    final target = record.link;
    final gone = _gone;
    final opens = target != null && place != null && gone == null;
    final onTap = opens ? () => unawaited(_open(place, target)) : null;
    final detail = gone ?? record.detail;
    final words = [
      record.title,
      if (record.badge.isNotEmpty) record.badge,
      if (detail.isNotEmpty) detail,
    ].join(', ');
    return Semantics(
      container: true,
      button: opens,
      link: opens,
      label: words,
      excludeSemantics: true,
      onTap: onTap,
      child: Pressable(
        onTap: onTap,
        builder: (context, hovered) => Container(
          constraints: BoxConstraints(
            minHeight: touchFirst(context) ? Touch.target : 0,
          ),
          padding: const EdgeInsets.symmetric(
            horizontal: Space.m,
            vertical: Space.s,
          ),
          decoration: BoxDecoration(
            color: hovered ? palette.hover : palette.sidebar,
            border: Border.all(color: palette.hairline),
            borderRadius: BorderRadius.circular(Radii.control),
          ),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            spacing: Space.s,
            children: [
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  spacing: Space.xs,
                  children: [
                    Text(
                      record.title,
                      maxLines: _Card.titleLines,
                      overflow: TextOverflow.ellipsis,
                      style: type.body.copyWith(color: palette.text),
                    ),
                    // The detail beside the badge while both fit on one
                    // line, else under it at the card's whole width.
                    if (record.badge.isNotEmpty || detail.isNotEmpty)
                      Wrap(
                        spacing: Space.s,
                        runSpacing: Space.xs,
                        crossAxisAlignment: WrapCrossAlignment.center,
                        children: [
                          if (record.badge.isNotEmpty)
                            AppTag(text: record.badge, tone: record.tone),
                          if (detail.isNotEmpty)
                            Text(
                              detail,
                              maxLines: 2,
                              overflow: TextOverflow.ellipsis,
                              style: type.caption.copyWith(
                                color: palette.textMuted,
                              ),
                            ),
                        ],
                      ),
                  ],
                ),
              ),
              if (opens)
                Padding(
                  padding: const EdgeInsets.only(top: 2),
                  child: ExtensionGlyph(
                    icon: 'arrow-up-right',
                    name: '',
                    color: hovered ? palette.text : palette.textMuted,
                    size: 14,
                  ),
                ),
            ],
          ),
        ),
      ),
    );
  }
}
