// A Groups panel: a query's rows as cards in sections by one column, side
// by side while each section has room and one under another where it
// hasn't; rows under one thing nest under its head card; a card opens its
// place. The same panel for a work board and a bugs table.
import 'dart:convert';

import 'package:factory_app/app_views/app_view.dart';
import 'package:factory_app/app_views/charts.dart';
import 'package:factory_app/app_views/groups.dart';
import 'package:factory_app/app_views/tag.dart';
import 'package:factory_app/app_views/transport.dart';
import 'package:factory_app/identity.dart';
import 'package:factory_app/mobile/metrics.dart' show Touch;
import 'package:factory_app/open_place.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart' as pb;
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_views_test.dart' show FakeAppViewTransport;
import 'harness.dart';

const _columns = [
  'title',
  'status',
  'owner',
  'tone',
  'open',
  'under',
  'under_title',
  'under_open',
];

/// A work board's rows: three waiting on one QA item, one on an item this
/// app isn't shown (no id), one waiting on nothing named (null) in a tone no
/// tag has, one ready, one in a status no section lists.
const _board = [
  [
    'Ship the build',
    'blocked',
    'lea',
    'danger',
    'item:lea:3',
    'qa:4',
    'Check the release',
    'item:qa:4',
  ],
  [
    'Write the notes',
    'blocked',
    'bo',
    'danger',
    'item:bo:7',
    'qa:4',
    'Check the release',
    'item:qa:4',
  ],
  [
    'Update the site',
    'blocked',
    'cy',
    'danger',
    null,
    'qa:4',
    'Check the release',
    'item:qa:4',
  ],
  [
    'Sign the app',
    'blocked',
    'lea',
    'muted',
    'item:lea:5',
    '',
    'Not shared',
    null,
  ],
  ['Fix the icon', 'blocked', 'bo', 'red', 'item:bo:9', null, null, null],
  ['Plan the week', 'ready', 'bo', 'signal', 'item:bo:1', '', '', null],
  ['Old idea', 'someday', 'cy', 'muted', null, '', '', null],
];

final _opened = <OpenTarget>[];

Map<String, Object?> _groups([Map<String, Object?> extra = const {}]) => {
  'id': 'board',
  'component': 'Groups',
  'data': {'@path': '/rows'},
  'groupBy': 'status',
  'groups': [
    {'value': 'ready', 'title': 'Ready'},
    {'value': 'progress', 'title': 'In progress'},
    {'value': 'blocked', 'title': 'Blocked'},
  ],
  'detail': 'owner',
  'badge': 'owner',
  'badgeTone': 'tone',
  'link': 'open',
  'nestBy': 'under',
  'nestTitle': 'under_title',
  'nestLink': 'under_open',
  ...extra,
};

Future<void> _show(
  WidgetTester tester,
  Map<String, Object?> groups, {
  Size size = const Size(1200, 900),
  List<String> columns = _columns,
  List<List<Object?>> rows = _board,
  bool more = false,
  Future<String?> Function(OpenTarget)? gone,
}) async {
  final snapshot = jsonEncode({
    'version': '1.0',
    'createSurface': {
      'surfaceId': 'charts-1',
      'catalogId': appViewCatalogV1,
      'components': [
        {
          'id': 'root',
          'component': 'Column',
          'children': ['board'],
        },
        groups,
      ],
      'dataModel': {
        'rows': {'columns': columns, 'rows': rows, if (more) 'more': true},
      },
    },
  });
  final transport = FakeAppViewTransport()
    ..answer = (_) => AppSurfaceData(
      surfaceId: 'charts-1',
      appId: 'charts',
      title: 'Charts',
      state: AppViewState.open,
      snapshot: snapshot,
      seq: 0,
      error: '',
    );
  await tester.pumpWidget(const SizedBox());
  await Harness(pb.Workspace()).show(
    tester,
    size: size,
    home: OpenPlace(
      gone: gone ?? (_) async => null,
      open: (_, target) => _opened.add(target),
      child: AppView(transport: transport, appId: 'charts', appName: 'Charts'),
    ),
  );
  await tester.pump();
  await tester.pump(Motion.base);
}

/// The section headers as read out, in order.
List<String> _headers(WidgetTester tester) => [
  for (final semantics in tester.widgetList<Semantics>(find.byType(Semantics)))
    if (semantics.properties.header == true &&
        (semantics.properties.label ?? '').contains(' item'))
      semantics.properties.label!,
];

Finder _card(String title) => find.byWidgetPredicate(
  (w) =>
      w is Semantics &&
      w.container &&
      (w.properties.label == title ||
          (w.properties.label ?? '').startsWith('$title, ')),
);

void main() {
  setUp(_opened.clear);

  test('rows go to the sections listed, in their order, each kept when '
      'empty; values match as text; the rest under Other', () {
    final table = AppTable.from({
      'columns': ['n', 'name', 'sev'],
      'rows': [
        [1, 'Crash', 3],
        [2, 'Typo', 'low'],
        [3, 'Lag', '3'],
        [4, 'Blank', null],
      ],
    })!;
    final (:sections, :left, more: _) = groupSections(table, (
      groupBy: 'sev',
      groups: [(value: '3', title: 'High'), (value: 'mid', title: 'Medium')],
      title: null,
      detail: null,
      badge: null,
      badgeTone: null,
      link: null,
      nestBy: null,
      nestTitle: null,
      nestLink: null,
    ));
    expect(
      [for (final s in sections) (s.title, s.count)],
      [('High', 2), ('Medium', 0), ('Other', 2)],
    );
    // The first text column titles each card, not the numbers before it.
    expect(
      [
        for (final item in sections.first.items)
          (item as GroupCard).record.title,
      ],
      ['Crash', 'Lag'],
    );
    expect(left, 0);
  });

  test('without sections listed: one a value, in the order they come, at '
      'most 12; a named column that is not there reads empty', () {
    final table = AppTable.from({
      'columns': ['title', 'owner'],
      'rows': [
        for (var i = 0; i < 14; i++) ['Bug $i', 'person $i'],
        ['Bug again', 'person 0'],
      ],
    })!;
    final (:sections, :left, more: _) = groupSections(table, (
      groupBy: 'owner',
      groups: null,
      title: null,
      detail: 'missing',
      badge: null,
      badgeTone: null,
      link: null,
      nestBy: null,
      nestTitle: null,
      nestLink: null,
    ));
    expect(sections.length, maxGroups + 1);
    expect(sections.first.title, 'person 0');
    expect(sections.first.count, 2);
    expect(sections.last.title, 'Other');
    expect(sections.last.count, 2);
    expect((sections.first.items.first as GroupCard).record.detail, '');
  });

  test('three rows waiting on one item nest under it, counted from the rows '
      'there; a row with no id for what it waits on nests with nothing', () {
    final table = AppTable.from({'columns': _columns, 'rows': _board})!;
    final (:sections, left: _, more: _) = groupSections(table, (
      groupBy: 'status',
      groups: null,
      title: 'title',
      detail: null,
      badge: null,
      badgeTone: null,
      link: 'open',
      nestBy: 'under',
      nestTitle: 'under_title',
      nestLink: 'under_open',
    ));
    final blocked = sections.firstWhere((s) => s.title == 'blocked');
    expect(blocked.count, 5);
    expect(blocked.items.length, 3);
    final nest = blocked.items.first as GroupNest;
    expect(nest.title, 'Check the release');
    expect(nest.link, isA<OpenItem>());
    expect(
      [for (final r in nest.under) r.title],
      ['Ship the build', 'Write the notes', 'Update the site'],
    );
    expect((blocked.items[1] as GroupCard).record.title, 'Sign the app');
    expect((blocked.items[2] as GroupCard).record.title, 'Fix the icon');
  });

  test('past the most rows it reads, says how many it left out', () {
    final table = AppTable.from({
      'columns': ['title', 's'],
      'rows': [
        for (var i = 0; i < maxGroupRows + 7; i++) ['Row $i', 'a'],
      ],
    })!;
    final grouped = groupSections(table, (
      groupBy: 's',
      groups: null,
      title: null,
      detail: null,
      badge: null,
      badgeTone: null,
      link: null,
      nestBy: null,
      nestTitle: null,
      nestLink: null,
    ));
    expect(grouped.left, 7);
    expect(grouped.more, isFalse);
    expect(grouped.sections.single.count, maxGroupRows);
  });

  testWidgets('says how many rows it left out, and that there are more when '
      'the query had rows past the ones it sent', (tester) async {
    List<List<Object?>> rows(int n) => [
      for (var i = 0; i < n; i++)
        ['Row $i', 'ready', '', 'muted', null, '', '', null],
    ];
    await _show(
      tester,
      _groups({'nestBy': null}),
      rows: rows(maxGroupRows + 7),
    );
    expect(find.text('7 more not shown'), findsOneWidget);

    await _show(
      tester,
      _groups({'nestBy': null}),
      rows: rows(maxGroupRows + 7),
      more: true,
    );
    expect(find.text('At least 7 more not shown'), findsOneWidget);

    await _show(tester, _groups({'nestBy': null}), rows: rows(3), more: true);
    expect(find.text('More not shown'), findsOneWidget);

    await _show(tester, _groups({'nestBy': null}), rows: rows(3));
    expect(find.textContaining('not shown'), findsNothing);
  });

  testWidgets('side by side while each section has room; one under another, '
      'in order, where it has not, nothing wider than the panel', (
    tester,
  ) async {
    await _show(tester, _groups());
    final ready = tester.getRect(find.textContaining('Ready'));
    final blocked = tester.getRect(find.textContaining('Blocked'));
    expect(blocked.top, moreOrLessEquals(ready.top));
    expect(blocked.left, greaterThan(ready.left + groupColumnWidth));

    await _show(tester, _groups(), size: const Size(390, 844));
    final readyPhone = tester.getRect(find.textContaining('Ready'));
    final progress = tester.getRect(find.textContaining('In progress'));
    final blockedPhone = tester.getRect(find.textContaining('Blocked'));
    expect(progress.top, greaterThan(readyPhone.bottom));
    expect(blockedPhone.top, greaterThan(progress.bottom));
    expect(readyPhone.left, moreOrLessEquals(blockedPhone.left));
    expect(tester.takeException(), isNull);
  });

  testWidgets('each section is read as its title and count, an empty one '
      'says None; each card is one element, a link where it opens', (
    tester,
  ) async {
    await _show(tester, _groups());
    expect(_headers(tester), [
      'Ready, 1 item',
      'In progress, 0 items',
      'Blocked, 5 items',
      'Other, 1 item',
    ]);
    expect(find.text('None'), findsOneWidget);
    final ship = tester.widget<Semantics>(_card('Ship the build')).properties;
    expect(ship.label, 'Ship the build, lea, lea');
    expect(ship.link, isTrue);
    expect(ship.button, isTrue);
    // A tone no tag has reads as muted, never as a warning.
    expect(
      tester
          .widget<AppTag>(
            find.descendant(
              of: _card('Fix the icon'),
              matching: find.byType(AppTag),
            ),
          )
          .tone,
      TagTone.muted,
    );
    expect(
      tester
          .widget<AppTag>(
            find.descendant(
              of: _card('Ship the build'),
              matching: find.byType(AppTag),
            ),
          )
          .tone,
      TagTone.danger,
    );
    final site = tester.widget<Semantics>(_card('Update the site')).properties;
    expect(site.link, isFalse);
    expect(site.onTap, isNull);
    // The badge is in the card's words, never an element of its own.
    expect(
      find.descendant(
        of: _card('Ship the build'),
        matching: find.byType(AppTag),
      ),
      findsOneWidget,
    );
  });

  testWidgets('three tasks waiting on one item: one head card, opening that '
      'item, with the three under it', (tester) async {
    await _show(tester, _groups());
    expect(find.text('Check the release'), findsOneWidget);
    expect(find.text('3 items'), findsOneWidget);
    final head = tester.getRect(find.text('Check the release'));
    for (final title in [
      'Ship the build',
      'Write the notes',
      'Update the site',
    ]) {
      final card = tester.getRect(find.text(title));
      expect(card.top, greaterThan(head.bottom));
      expect(card.left, greaterThan(head.left));
    }
    await tester.tap(find.text('Check the release'));
    await tester.pumpAndSettle();
    expect(_opened, [isA<OpenItem>()]);
    expect((_opened.single as OpenItem).agent, 'qa');
  });

  testWidgets('a tap opens the card\'s place; one that is gone says why '
      'instead; one without a link does nothing', (tester) async {
    await _show(
      tester,
      _groups(),
      gone: (target) async =>
          target is OpenItem && target.agent == 'bo' ? 'Bo was deleted.' : null,
    );
    await tester.tap(find.text('Ship the build'));
    await tester.pumpAndSettle();
    expect((_opened.single as OpenItem).item, 3);

    await tester.tap(find.text('Write the notes'));
    await tester.pumpAndSettle();
    expect(_opened.length, 1);
    expect(find.text('Bo was deleted.'), findsOneWidget);

    await tester.tap(find.text('Update the site'));
    await tester.pumpAndSettle();
    expect(_opened.length, 1);
  });

  testWidgets('a section shows its first cards, then Show all opens it in '
      'place', (tester) async {
    await _show(
      tester,
      _groups({'nestBy': null}),
      rows: [
        for (var i = 0; i < 14; i++)
          ['Bug $i', 'ready', 'lea', 'muted', null, '', '', null],
      ],
      size: const Size(390, 2400),
    );
    expect(find.text('Bug ${groupCardsShown - 1}'), findsOneWidget);
    expect(find.text('Bug $groupCardsShown'), findsNothing);
    await tester.tap(find.text('Show all (14)'));
    await tester.pumpAndSettle();
    expect(find.text('Bug 13'), findsOneWidget);
    expect(find.text('Show all (14)'), findsNothing);
  });

  testWidgets('a long title ends after three lines; a long word breaks '
      'rather than running past the card; on touch a card is a finger tall', (
    tester,
  ) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final long = ('A very long title ' * 12).trim();
    final url = 'https://example.com/${'x' * 120}';
    await _show(
      tester,
      _groups({'nestBy': null}),
      rows: [
        [long, 'ready', 'lea', 'muted', null, '', '', null],
        [url, 'ready', '', 'muted', null, '', '', null],
        ['Ok', 'blocked', '', 'muted', null, '', '', null],
      ],
      size: const Size(390, 1600),
    );
    expect(tester.takeException(), isNull);
    final title = tester.widget<Text>(find.text(long));
    expect(title.maxLines, 3);
    final line = tester.getSize(find.text('Ok')).height;
    expect(tester.getSize(find.text(long)).height, lessThan(line * 3.5));
    expect(tester.getRect(find.text(url)).right, lessThanOrEqualTo(390));
    expect(
      tester.getSize(_card('Ok')).height,
      greaterThanOrEqualTo(Touch.target),
    );
  });

  testWidgets('the same panel on a bugs table, by severity, then by owner', (
    tester,
  ) async {
    const bugs = [
      ['Crash on start', 'critical', 'lea'],
      ['Typo in Settings', 'low', 'bo'],
      ['Slow sync', 'low', 'lea'],
    ];
    Map<String, Object?> by(String column) => {
      'id': 'board',
      'component': 'Groups',
      'data': {'@path': '/rows'},
      'groupBy': column,
      'badge': column == 'severity' ? 'owner' : 'severity',
    };
    await _show(
      tester,
      by('severity'),
      columns: const ['title', 'severity', 'owner'],
      rows: bugs,
    );
    expect(_headers(tester), ['critical, 1 item', 'low, 2 items']);
    await _show(
      tester,
      by('owner'),
      columns: const ['title', 'severity', 'owner'],
      rows: bugs,
    );
    expect(_headers(tester), ['lea, 2 items', 'bo, 1 item']);
  });

  testWidgets('one under another, a board is as tall as its cards, with no '
      'box scrolling inside the page; side by side, it keeps its height and '
      'scrolls inside', (tester) async {
    final rows = [
      for (var i = 0; i < 12; i++)
        ['Bug $i', 'ready', 'lea', 'muted', null, '', '', null],
      for (var i = 0; i < 12; i++)
        ['Bug b$i', 'blocked', 'lea', 'muted', null, '', '', null],
    ];
    final board = _groups({'nestBy': null, 'height': 300});
    await _show(tester, board, rows: rows, size: const Size(390, 844));
    final groups = find.byType(AppGroups);
    expect(tester.getSize(groups).height, greaterThan(600));
    expect(
      find.descendant(of: groups, matching: find.byType(Scrollable)),
      findsNothing,
    );

    await _show(tester, board, rows: rows, size: const Size(1200, 900));
    expect(tester.getSize(groups).height, moreOrLessEquals(300));
    expect(
      find.descendant(of: groups, matching: find.byType(Scrollable)),
      findsOneWidget,
    );
  });

  testWidgets('a drag past the end of a board that scrolls inside goes on '
      'to scroll the page', (tester) async {
    final rows = [
      for (var i = 0; i < 40; i++)
        [
          'Bug $i',
          i.isEven ? 'ready' : 'blocked',
          'lea',
          'muted',
          null,
          '',
          '',
          null,
        ],
    ];
    await _show(
      tester,
      _groups({'nestBy': null, 'height': 500}),
      rows: rows,
      size: const Size(1200, 400),
    );
    final inner = find.descendant(
      of: find.byType(AppGroups),
      matching: find.byType(Scrollable),
    );
    final page = tester
        .stateList<ScrollableState>(
          find.ancestor(of: inner, matching: find.byType(Scrollable)),
        )
        .first
        .position;
    expect(page.maxScrollExtent, greaterThan(0));
    for (var i = 0; i < 8; i++) {
      await tester.dragFrom(
        tester.getCenter(find.byType(AppGroups)) - const Offset(0, 50),
        const Offset(0, -300),
      );
      await tester.pumpAndSettle();
    }
    expect(page.pixels, greaterThan(0));
  });

  testWidgets('the detail stays beside the badge while both fit on one line, '
      'else goes under it at the card\'s width', (tester) async {
    await _show(
      tester,
      _groups({'nestBy': null, 'detail': 'under_title'}),
      rows: [
        ['Short', 'ready', 'lea', 'muted', null, '', 'Seen on Mac', null],
        [
          'Long',
          'blocked',
          'Zucchero',
          'muted',
          null,
          '',
          'Seen on iPad Pro 13 after the reconnection',
          null,
        ],
      ],
      size: const Size(320, 900),
    );
    Rect tag(String card) => tester.getRect(
      find.descendant(of: _card(card), matching: find.byType(AppTag)),
    );
    final short = tester.getRect(find.text('Seen on Mac'));
    expect(short.left, greaterThan(tag('Short').right));
    expect(
      short.center.dy,
      moreOrLessEquals(tag('Short').center.dy, epsilon: 2),
    );
    final long = tester.getRect(
      find.text('Seen on iPad Pro 13 after the reconnection'),
    );
    expect(long.top, greaterThanOrEqualTo(tag('Long').bottom));
    expect(long.left, moreOrLessEquals(tag('Long').left));
  });
}
