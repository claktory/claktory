// Alerts kept in Needs you: each waits until the person reads it, a light
// row of its own; urgent ones above the cards, the rest under them under
// Alerts, three or more from one agent folded; opening one, or Mark as
// read, reads it, and it stays marked Read until they leave. With SHOTS
// set, the page is drawn to PNGs there:
//   SHOTS=/tmp/alerts flutter test test/needs_you_alerts_test.dart
import 'dart:io';
import 'dart:ui' as ui;

import 'package:factory_app/inbox.dart';
import 'package:factory_app/needs_you_alerts.dart';
import 'package:factory_app/needs_you_entries.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:fixnum/fixnum.dart';
import 'package:factory_app/controls.dart' show Button;
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart' show PointerDeviceKind;
import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'ipad/window_fixtures.dart' show TextFactor;
import 'phone_sizes_test.dart' show loadGeist;

final _now = DateTime.now();

Alert _alert(
  String id,
  String agent, {
  String title = 'The deploy finished',
  String text = '',
  bool urgent = false,
  bool withheld = false,
  int minutesAgo = 10,
  int seq = 0,
}) => Alert(
  id: id,
  agentId: agent,
  fromName: switch (agent) {
    'june' => 'June',
    'omar' => 'Omar',
    '' => 'Studio',
    _ => agent,
  },
  title: withheld ? '' : title,
  text: withheld ? '' : text,
  urgent: urgent,
  withheld: withheld,
  sentMs: Int64(
    _now.subtract(Duration(minutes: minutesAgo)).millisecondsSinceEpoch,
  ),
  seq: Int64(seq),
);

Workspace _workspace(List<Alert> alerts, {bool card = true}) => Workspace(
  projects: [Project(id: 'p1', name: 'Factory')],
  agents: [
    Agent(id: 'june', name: 'June', projectId: 'p1', modelAvailable: true),
    Agent(id: 'omar', name: 'Omar', projectId: 'p1', modelAvailable: true),
  ],
  pipes: [
    if (card)
      Pipe(
        id: 'pipe1',
        name: 'Acme launch',
        projectId: 'p1',
        state: PipeState.PIPE_STATE_APPROVAL,
      ),
  ],
  alerts: alerts,
  alertsUnread: alerts.length,
  selectedAgentId: 'june',
);

Future<Harness> _open(
  WidgetTester tester,
  Workspace workspace, {
  Size size = const Size(1200, 900),
}) async {
  final harness = Harness(workspace);
  await harness.show(tester, size: size);
  await settle(tester);
  harness.page.value = AppPage.inbox;
  await pumpFrames(tester);
  return harness;
}

List<String> _read(Harness harness) => [
  for (final message in harness.backend.sent)
    if (message.hasReadAlerts()) ...message.readAlerts.ids,
];

Future<void> _shot(WidgetTester tester, String name) async {
  final folder = Platform.environment['SHOTS'];
  if (folder == null) return;
  final boundary = tester.binding.renderViews.first;
  final layer = boundary.debugLayer! as OffsetLayer;
  final image = await tester.runAsync(
    () => layer.toImage(Offset.zero & boundary.size, pixelRatio: 2),
  );
  final bytes = await tester.runAsync(
    () => image!.toByteData(format: ui.ImageByteFormat.png),
  );
  Directory(folder).createSync(recursive: true);
  File('$folder/$name.png').writeAsBytesSync(bytes!.buffer.asUint8List());
}

void main() {
  setUpAll(loadGeist);

  test('urgent alerts alone first; the rest one each, or folded by who sent '
      'them from three on', () {
    final items = alertItems(
      _workspace([
        _alert('a1', 'june', minutesAgo: 50),
        _alert('a2', 'omar', minutesAgo: 40),
        _alert('a3', 'june', minutesAgo: 30),
        _alert('a4', 'june', urgent: true, minutesAgo: 25),
        _alert('a5', 'omar', minutesAgo: 20),
        _alert('a6', 'june', minutesAgo: 10),
      ]),
    );
    expect(
      [for (final item in items) item.key],
      [
        'alert:a4',
        // June's three non-urgent ones fold; Omar's two stay apart.
        'alerts:june',
        'alert:a5',
        'alert:a2',
      ],
    );
    expect([
      for (final alert in alertsOf(_workspace([]).alerts, items[1])) alert,
    ], isEmpty);
  });

  test('each alert counts once in Needs you, all of them', () {
    final workspace = _workspace([
      for (var i = 0; i < 4; i++) _alert('a$i', 'june', minutesAgo: i),
    ], card: true)..alertsUnread = 140;
    // The pipe's approval, and every alert, though only the newest 100
    // are listed (and these four fold into one row).
    expect(needsYouCount(workspace), 1 + 140);
  });

  testWidgets('an urgent alert goes above the cards; the rest under them, '
      'under Alerts', (tester) async {
    await _open(
      tester,
      _workspace([
        _alert('a1', 'omar', title: 'Tests are green', minutesAgo: 3),
        _alert(
          'a2',
          'june',
          title: "account.claktory.com isn't answering",
          text: 'Sign-in is down for everyone.',
          urgent: true,
        ),
      ]),
    );
    final urgent = tester.getTopLeft(
      find.text("account.claktory.com isn't answering"),
    );
    final card = tester.getTopLeft(find.textContaining('wants to connect'));
    // Counting the one under it alone: the urgent one isn't its.
    final heading = tester.getTopLeft(find.text('Alerts · 1'));
    final later = tester.getTopLeft(find.text('Tests are green'));
    expect(urgent.dy, lessThan(card.dy));
    expect(card.dy, lessThan(heading.dy));
    expect(heading.dy, lessThan(later.dy));
    expect(find.text('Sign-in is down for everyone.'), findsOneWidget);
    expect(find.textContaining('Urgent', findRichText: true), findsOneWidget);
    expect(find.text('Mark as read'), findsNWidgets(2));
  });

  testWidgets('Mark as read reads it, and it stays, marked Read, once it '
      'leaves the Workspace', (tester) async {
    final alerts = [_alert('a1', 'june', title: 'Backup done')];
    final harness = await _open(tester, _workspace(alerts));
    await tester.tap(find.text('Mark as read'));
    await pumpFrames(tester);
    expect(_read(harness), ['a1']);
    await harness.apply(tester, _workspace([]));
    await pumpFrames(tester);
    expect(find.text('Backup done'), findsOneWidget);
    expect(find.text('Read'), findsOneWidget);
    expect(find.text('Mark as read'), findsNothing);
  });

  testWidgets('clicking an alert opens its conversation at it, and reads it', (
    tester,
  ) async {
    final harness = await _open(
      tester,
      _workspace([_alert('a1', 'omar', title: 'Backup done', seq: 33)]),
    );
    await tester.tap(find.text('Backup done'));
    await pumpFrames(tester);
    expect(_read(harness), ['a1']);
    expect(
      harness.backend.sent
          .where((m) => m.hasSelectAgent())
          .last
          .selectAgent
          .agentId,
      'omar',
    );
  });

  testWidgets('three or more from one agent fold into one row, which opens '
      'in place, with Mark all as read', (tester) async {
    final harness = await _open(
      tester,
      _workspace([
        _alert('a1', 'june', title: 'First', minutesAgo: 30),
        _alert('a2', 'june', title: 'Second', minutesAgo: 20),
        _alert('a3', 'june', title: 'Third', minutesAgo: 10),
      ], card: false),
    );
    expect(find.text('June · 3 alerts'), findsOneWidget);
    // The latest's title under it; the others folded.
    expect(find.text('Third'), findsOneWidget);
    expect(find.text('First'), findsNothing);
    expect(_read(harness), isEmpty, reason: 'opening a fold reads nothing');
    await tester.tap(find.text('June · 3 alerts'));
    await pumpFrames(tester);
    expect(find.text('First'), findsOneWidget);
    expect(find.text('Mark as read'), findsNWidgets(3));
    await tester.tap(find.text('Mark all 3 as read'));
    await pumpFrames(tester);
    expect(_read(harness), unorderedEquals(['a1', 'a2', 'a3']));
    await harness.apply(tester, _workspace([], card: false));
    await pumpFrames(tester);
    // Still there, read, until the person leaves.
    expect(find.text('June · 3 alerts'), findsOneWidget);
    expect(find.text('Read'), findsWidgets);
  });

  testWidgets("an alert about this device can't be read here: no Mark as "
      'read, a line saying where, and Mark all leaves it out', (tester) async {
    Alert about(String id, String device, {int minutesAgo = 10}) => _alert(
      id,
      '',
      title: "Lisa's iPhone can now use Studio.",
      minutesAgo: minutesAgo,
    )..deviceId = device;
    final alone = Harness(_workspace([about('a1', 'd7')], card: false))
      ..backend.deviceId = 'd7';
    await alone.show(tester, size: const Size(1200, 900));
    await settle(tester);
    alone.page.value = AppPage.inbox;
    await pumpFrames(tester);
    expect(find.text('Mark as read'), findsNothing);
    expect(find.text(aboutThisDevice), findsOneWidget);
    await tester.tap(find.text("Lisa's iPhone can now use Studio."));
    await pumpFrames(tester);
    expect(_read(alone), isEmpty);

    // On another device, it reads as any alert does.
    await alone.apply(tester, _workspace([about('a1', 'd8')], card: false));
    await pumpFrames(tester);
    expect(find.text('Mark as read'), findsOneWidget);
    expect(find.text(aboutThisDevice), findsNothing);

    // Folded with Claktory's others: Mark all reads only those.
    await alone.apply(
      tester,
      _workspace([
        about('a1', 'd7', minutesAgo: 30),
        _alert('a2', '', title: 'Backup done', minutesAgo: 20),
        _alert('a3', '', title: 'Disk almost full', minutesAgo: 10),
      ], card: false),
    );
    await pumpFrames(tester);
    await tester.tap(find.text('Studio · 3 alerts'));
    await pumpFrames(tester);
    expect(find.text('Mark as read'), findsNWidgets(2));
    expect(find.text(aboutThisDevice), findsOneWidget);
    await tester.tap(find.text('Mark all 2 as read'));
    await pumpFrames(tester);
    expect(_read(alone), unorderedEquals(['a2', 'a3']));
  });

  testWidgets("a withheld alert says only who sent it, and where it is", (
    tester,
  ) async {
    await _open(
      tester,
      _workspace([_alert('a1', 'june', withheld: true)], card: false),
    );
    expect(find.text('June sent you an alert'), findsOneWidget);
    expect(find.text("Read it in June's conversation."), findsOneWidget);
    expect(find.text('Go to conversation'), findsOneWidget);
  });

  testWidgets("an alert others' alerts folded into says who else sent one", (
    tester,
  ) async {
    await _open(
      tester,
      _workspace([
        _alert('a1', 'june', title: 'tprime2 stopped answering')
          ..alsoFrom.addAll(['Fugo', 'Pericolo']),
        _alert('a2', 'omar', title: 'Low disk'),
      ], card: false),
    );
    expect(find.text('tprime2 stopped answering'), findsOneWidget);
    expect(find.text('Also from Fugo and Pericolo'), findsOneWidget);
    // One that nothing folded into says nothing more.
    expect(find.textContaining('Also from'), findsOneWidget);
  });

  testWidgets("Claktory's own alert is from it, by name", (tester) async {
    await _open(
      tester,
      _workspace([
        _alert('a1', '', title: "The disk can't be written"),
      ], card: false),
    );
    expect(find.textContaining('Studio', findRichText: true), findsWidgets);
    expect(find.text("The disk can't be written"), findsOneWidget);
  });

  testWidgets("a notification's tap shows its alert and reads it; a fold's, "
      'all of it, opened', (tester) async {
    final harness = await _open(
      tester,
      _workspace([
        _alert('a1', 'june', title: 'First', minutesAgo: 30),
        _alert('a2', 'june', title: 'Second', minutesAgo: 20),
        _alert('a3', 'june', title: 'Third', minutesAgo: 10),
        _alert('a4', 'omar', title: 'Alone'),
      ]),
    );
    NeedsYouEntries.of(harness.backend).revealAlert.value = 'a4';
    await pumpFrames(tester);
    expect(_read(harness), ['a4']);
    NeedsYouEntries.of(harness.backend).revealAlert.value = 'a3';
    await pumpFrames(tester);
    expect(_read(harness), ['a4', 'a3', 'a2', 'a1']);
    expect(find.text('First'), findsOneWidget, reason: 'opened');
    await tester.pump(const Duration(seconds: 3));
  });

  testWidgets('an alert says how long ago it came, read out with the exact '
      'time; its row says where a click goes', (tester) async {
    final semantics = tester.ensureSemantics();
    await _open(
      tester,
      _workspace([_alert('a1', 'june', minutesAgo: 10)], card: false),
    );
    // As it reads on screen; a screen reader hears it whole.
    expect(
      find.byWidgetPredicate(
        (widget) =>
            widget is RichText &&
            widget.text
                .toPlainText(includeSemanticsLabels: false)
                .contains('June · 10 min ago'),
      ),
      findsOneWidget,
    );
    expect(
      find.bySemanticsLabel(RegExp(r'June, 10 minutes ago, \d{1,2}:\d\d')),
      findsOneWidget,
    );
    final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(
      location: tester.getCenter(find.text('The deploy finished')),
    );
    addTearDown(mouse.removePointer);
    await tester.pump(const Duration(milliseconds: 400));
    expect(find.text("Go to June's conversation"), findsOneWidget);
    semantics.dispose();
  });

  testWidgets('Mark as read is a filled button with the pointing hand, and '
      "a screen reader's action on the row", (tester) async {
    final harness = await _open(
      tester,
      _workspace([_alert('a1', 'june', title: 'Backup done')], card: false),
    );
    expect(
      tester.widget<Button>(find.widgetWithText(Button, 'Mark as read')).filled,
      isTrue,
    );
    final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(
      location: tester.getCenter(find.text('Mark as read')),
    );
    addTearDown(mouse.removePointer);
    await tester.pump();
    expect(
      RendererBinding.instance.mouseTracker.debugDeviceActiveCursor(1),
      SystemMouseCursors.click,
    );
    final row = tester.widget<Semantics>(
      find.byWidgetPredicate(
        (widget) =>
            widget is Semantics &&
            (widget.properties.customSemanticsActions?.keys.any(
                  (action) => action.label == 'Mark as read',
                ) ??
                false),
      ),
    );
    row.properties.customSemanticsActions!.values.single();
    await pumpFrames(tester);
    expect(_read(harness), ['a1']);
  });

  testWidgets("the list's Alerts heading counts the alerts under it and "
      'reads them all in one go', (tester) async {
    final harness = await _open(
      tester,
      _workspace([
        _alert('a1', 'june', title: 'Backup done', minutesAgo: 3),
        _alert('a2', 'omar', title: 'Tests are green', minutesAgo: 5),
        _alert('a3', 'omar', title: 'Up again', urgent: true),
      ]),
    );
    expect(find.text('Alerts · 2'), findsOneWidget);
    await tester.tap(find.text('Mark all as read'));
    await pumpFrames(tester);
    expect(
      [
        for (final message in harness.backend.sent)
          if (message.hasReadAlerts()) message.readAlerts.ids.toList(),
      ],
      [
        ['a1', 'a2'],
      ],
    );
    // Read here, they stay, marked Read.
    expect(find.text('Backup done'), findsOneWidget);
    expect(find.text('Tests are green'), findsOneWidget);
  });

  group('the Alerts heading', () {
    Future<List<String>> heading(
      WidgetTester tester,
      List<Alert> alerts, {
      bool phone = false,
    }) async {
      final read = <String>[];
      final harness = Harness(_workspace(alerts, card: false))
        ..backend.deviceId = 'd7';
      await harness.show(
        tester,
        size: phone ? const Size(393, 852) : const Size(1200, 900),
        home: Align(
          alignment: Alignment.topCenter,
          child: SizedBox(
            width: 360,
            child: AlertsHeading(
              alerts: alerts,
              onRead: (alerts) => read.addAll([for (final a in alerts) a.id]),
            ),
          ),
        ),
      );
      await pumpFrames(tester);
      return read;
    }

    testWidgets('counts them, and Mark all as read reads those this device '
        'can', (tester) async {
      final read = await heading(tester, [
        _alert('a1', 'june'),
        _alert('a2', 'omar'),
        _alert('a3', '')..deviceId = 'd7',
      ]);
      expect(find.text('Alerts · 3'), findsOneWidget);
      expect(
        tester
            .widget<Button>(find.widgetWithText(Button, 'Mark all as read'))
            .filled,
        isTrue,
      );
      await tester.tap(find.text('Mark all as read'));
      await pumpFrames(tester);
      expect(read, ['a1', 'a2']);
    });

    testWidgets('one alert to read has its own button, not this one', (
      tester,
    ) async {
      await heading(tester, [
        _alert('a1', 'june'),
        _alert('a3', '')..deviceId = 'd7',
      ]);
      expect(find.text('Alerts · 2'), findsOneWidget);
      expect(find.text('Mark all as read'), findsNothing);
    });

    testWidgets('on an iPhone it asks first', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final read = await heading(tester, [
        _alert('a1', 'june'),
        _alert('a2', 'omar'),
      ], phone: true);
      await tester.tap(find.text('Mark all as read'));
      await pumpFrames(tester);
      expect(read, isEmpty);
      await tester.tap(find.text('Mark 2 alerts as read'));
      await pumpFrames(tester);
      expect(read, ['a1', 'a2']);
    });
  });

  group('on a touch screen, a swipe toward the trailing edge', () {
    Future<Harness> phone(WidgetTester tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      return _open(
        tester,
        _workspace([_alert('a1', 'june', title: 'Backup done')], card: false),
        size: const Size(393, 852),
      );
    }

    testWidgets('all the way reads it', (tester) async {
      final harness = await phone(tester);
      final at = tester.getCenter(find.text('Backup done'));
      await tester.dragFrom(Offset(60, at.dy), const Offset(300, 0));
      await pumpFrames(tester);
      expect(_read(harness), ['a1']);
    });

    testWidgets('part way shows Read, which a tap confirms', (tester) async {
      final harness = await phone(tester);
      final at = tester.getCenter(find.text('Backup done'));
      await tester.dragFrom(Offset(60, at.dy), const Offset(90, 0));
      await pumpFrames(tester);
      expect(_read(harness), isEmpty);
      await tester.tap(find.text('Read'));
      await pumpFrames(tester);
      expect(_read(harness), ['a1']);
    });

    testWidgets("from the screen's edge, it's Back's, not this", (
      tester,
    ) async {
      final harness = await phone(tester);
      final at = tester.getCenter(find.text('Backup done'));
      await tester.dragFrom(Offset(10, at.dy), const Offset(300, 0));
      await pumpFrames(tester);
      expect(_read(harness), isEmpty);
    });
  });

  for (final (phone, large) in [(false, false), (true, false), (true, true)]) {
    final where = '${phone ? 'iphone' : 'mac'}${large ? '-ax5' : ''}';
    testWidgets('drawn on the $where', (tester) async {
      if (phone) debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      if (large) {
        tester.platformDispatcher.textScaleFactorTestValue = TextFactor.ax5;
        addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      }
      await _open(
        tester,
        _workspace([
          _alert('a1', 'june', title: 'Migration 1 of 3 done', minutesAgo: 50),
          _alert('a2', 'june', title: 'Migration 2 of 3 done', minutesAgo: 40),
          _alert('a3', 'june', title: 'Migration 3 of 3 done', minutesAgo: 30),
          _alert(
            'a4',
            'omar',
            title: 'The nightly build is green again',
            text: 'The flaky test is fixed on main.',
            minutesAgo: 20,
          ),
          _alert('a5', 'omar', withheld: true, minutesAgo: 15),
          _alert(
            'a6',
            '',
            title: "Claktory's disk is almost full",
            text: '2 GB left on Studio.',
            urgent: true,
            minutesAgo: 5,
          ),
        ]),
        size: phone ? const Size(393, 852) : const Size(1100, 900),
      );
      expect(tester.takeException(), isNull);
      await _shot(tester, 'alerts-$where');
      // An iPhone's Needs you is the list too: alerts stay rows,
      // their folds opening in place.
      await tester.ensureVisible(find.textContaining('· 3 alerts'));
      await pumpFrames(tester);
      await tester.tap(find.textContaining('· 3 alerts'));
      await pumpFrames(tester);
      await tester.ensureVisible(find.text('Mark all 3 as read'));
      await pumpFrames(tester);
      expect(tester.takeException(), isNull);
      await _shot(tester, 'alerts-$where-open');
    });
  }
}
