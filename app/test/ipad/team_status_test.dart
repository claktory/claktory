// A lead's checklist on an iPad, switched to its whole team: beside the
// conversation (Split View, Stage Manager and both iPads' landscape) the
// switch sits over the list and the rows go to two lines, the landed chip
// out; the pane expanded to the window keeps one line per row, the landed
// chip a finger's height; the pane's header counts what Team shows; at the
// largest text the pane waits under Panes and the switch still fits; in
// Slide Over the checklist's page has the same switch.
import 'dart:io';
import 'dart:ui' as ui;

import 'package:factory_app/ipad/workbench.dart';
import 'package:factory_app/layout.dart' hide find;
import 'package:factory_app/panes.dart' show Pane;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/shell.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/rendering.dart' show OffsetLayer;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../extensions_test.dart' show at, checklistView, now, workspace;
import '../harness.dart';
import '../phone_sizes_test.dart' show loadGeist;
import 'as_ipad.dart';
import 'window_fixtures.dart' show TextFactor;

const _waitingText = 'Android on Google Play';

Workspace _snapshot({String expanded = ''}) {
  final snapshot = workspace();
  snapshot.agents.firstWhere((agent) => agent.id == 'a2').leadId = 'a1';
  snapshot.checklistsRevision = Int64(1);
  snapshot.agents.firstWhere((agent) => agent.id == 'a1')
    ..layoutFocus = expanded
    ..layout = ViewNode(
      id: 'row',
      split: ViewSplit(
        axis: ViewAxis.VIEW_AXIS_ROW,
        children: [
          ViewNode(
            id: 'chat',
            leaf: ViewLeaf(kind: chatKind),
          ),
          ViewNode(
            id: 'panel',
            leaf: ViewLeaf(kind: extensionKind, path: 'checklist'),
          ),
        ],
        weights: [2, 1],
      ),
    );
  return snapshot;
}

TeamChecklist _team() {
  final fourDaysAgo = now.subtract(const Duration(days: 4));
  return TeamChecklist(
    agentId: 'a1',
    agents: 2,
    counts: TeamCounts(
      waiting: 1,
      inProgress: 1,
      blocked: 7,
      blockerGroups: 1,
      unlinked: 1,
    ),
    waiting: [
      ChecklistItem(
        id: 647,
        list: 'a1',
        text: _waitingText,
        status: ChecklistStatus.CHECKLIST_STATUS_BLOCKED,
        owner: 'a2',
        waitsOnPerson: true,
        blockedKind: BlockedKind.BLOCKED_KIND_PERSON_ACTION,
        created: at(fourDaysAgo),
        requests: [
          ItemRequest(
            kind: 'steps',
            id: '285',
            asker: 'a2',
            title: 'Publish Claktory on Google Play',
            askedMs: at(fourDaysAgo),
            stepsDone: 3,
            stepsTotal: 6,
            seq: Int64(40),
          ),
        ],
      ),
    ],
    inProgress: [
      ChecklistItem(
        id: 287,
        list: 'a2',
        text: 'Play account',
        status: ChecklistStatus.CHECKLIST_STATUS_IN_PROGRESS,
        owner: 'a2',
        created: at(now.subtract(const Duration(hours: 2))),
        landed: [
          Landed(
            hash: '3f2a1c9d0e1f',
            message: 'Play listing assets',
            atMs: at(now.subtract(const Duration(hours: 1))),
            by: 'a2',
            onto: 'main',
          ),
        ],
      ),
    ],
    blocked: [
      BlockerGroup(
        kind: BlockedKind.BLOCKED_KIND_ITEM,
        key: 'a2#88',
        text: 'Mac check for 1.4',
        owner: 'a2',
        status: ChecklistStatus.CHECKLIST_STATUS_IN_PROGRESS,
        holding: 7,
        items: [
          for (var id = 1; id <= 7; id++)
            ChecklistItem(
              id: id,
              list: 'a2',
              text: 'Ship part $id',
              status: ChecklistStatus.CHECKLIST_STATUS_BLOCKED,
              owner: 'a2',
              blockedKind: BlockedKind.BLOCKED_KIND_ITEM,
              blockedRef: 'a2#88',
              created: at(now.subtract(const Duration(hours: 4))),
            ),
        ],
      ),
    ],
  );
}

Future<void> _shot(WidgetTester tester, String name) async {
  final folder = Platform.environment['SHOTS'];
  if (folder == null) return;
  final boundary = tester.binding.renderViews.first;
  final layer = boundary.debugLayer! as OffsetLayer;
  final image = await tester.runAsync(
    () => layer.toImage(Offset.zero & boundary.size, pixelRatio: 1),
  );
  final bytes = await tester.runAsync(
    () => image!.toByteData(format: ui.ImageByteFormat.png),
  );
  await tester.runAsync(
    () =>
        File('$folder/$name.png')
            .writeAsBytes(bytes!.buffer.asUint8List(), flush: true),
  );
}

Future<Harness> _show(
  WidgetTester tester,
  Size size,
  double text, {
  String expanded = '',
}) async {
  asIPad();
  await tester.runAsync(loadGeist);
  tester.platformDispatcher.textScaleFactorTestValue = text;
  addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
  final focus = WorkbenchFocus();
  addTearDown(focus.dispose);
  final harness = Harness(_snapshot(expanded: expanded))
    ..backend.appliesLayouts = true;
  harness.backend.extensionView.apply(checklistView());
  harness.backend.teamChecklist = (_) => _team();
  harness.backend.presentation.value = Presentation(checklistTeam: ['a1']);
  await harness.show(
    tester,
    size: size,
    home: WorkbenchScope(
      focus: focus,
      child: const Shell(rail: SizedBox(width: 56)),
    ),
  );
  await settle(tester);
  return harness;
}

Finder get _waiting => find.text(_waitingText).hitTestable();

Finder get _landed => find.byWidgetPredicate(
  (widget) =>
      widget is Semantics &&
      (widget.properties.label ?? '').startsWith('Landed 3f2a1c9'),
);

Finder get _pane =>
    find.ancestor(of: find.text(_waitingText), matching: find.byType(Pane));

/// The switch's two choices, each the size a finger presses.
void _expectSwitch(WidgetTester tester) {
  for (final choice in ['Builder', 'Team']) {
    final word = find.descendant(of: _pane.first, matching: find.text(choice));
    expect(word.hitTestable(), findsOneWidget, reason: choice);
  }
  final team = tester.getRect(
    find.descendant(of: _pane.first, matching: find.text('Team')),
  );
  expect(team.top, lessThan(tester.getRect(_waiting).top));
}

void main() {
  for (final (name, size) in [
    ('13-landscape', const Size(1366, 1024)),
    ('11-landscape', const Size(1194, 834)),
    ('11-portrait', const Size(834, 1194)),
    ('stage-manager-760', const Size(760, 700)),
    ('split-half', const Size(678, 1024)),
  ]) {
    testWidgets('$name: beside the conversation, Team has its switch over '
        'two-line rows, and the header counts the team', (tester) async {
      await _show(tester, size, TextFactor.standard);
      await _shot(tester, 'team-beside-$name');
      expect(tester.takeException(), isNull);
      expect(_waiting, findsOneWidget);
      expect(find.bySemanticsLabel('Message Builder'), findsWidgets);
      expect(tester.getSize(_pane.first).width, lessThan(520));
      _expectSwitch(tester);
      expect(
        find.text('#647 · Tester asked you 4 days ago · 3 of 6 steps done'),
        findsOneWidget,
      );
      expect(find.textContaining('Landed'), findsNothing);
      expect(find.text('9 left'), findsOneWidget);
    });
  }

  testWidgets('expanded to the window, Team keeps one line per row and its '
      "landed chip, a finger's height", (tester) async {
    await _show(
      tester,
      const Size(1366, 1024),
      TextFactor.standard,
      expanded: 'panel',
    );
    await _shot(tester, 'team-expanded-13-landscape');
    expect(tester.takeException(), isNull);
    expect(tester.getSize(_pane.first).width, greaterThanOrEqualTo(520));
    _expectSwitch(tester);
    expect(find.text('#647'), findsOneWidget);
    expect(find.text("Tester's #287"), findsOneWidget);
    expect(tester.getSize(_landed).height, greaterThanOrEqualTo(44));
  });

  testWidgets('13-landscape-ax5: chosen from Panes, Team shows, '
      'its switch over the list', (tester) async {
    await _show(tester, const Size(1366, 1024), TextFactor.ax5);
    expect(_waiting, findsNothing);
    await tester.tap(find.byKey(const ValueKey('workbench-panes')).first);
    await settle(tester);
    await tester.tap(
      find.byWidgetPredicate(
        (w) => w is Semantics && w.properties.label == 'Checklist, not shown',
      ),
    );
    await pumpFrames(tester);
    await _shot(tester, 'team-ax5-13-landscape');
    expect(tester.takeException(), isNull);
    expect(_waiting, findsOneWidget);
    _expectSwitch(tester);
  });

  testWidgets('Slide Over: the checklist page has the same switch and '
      'two-line rows', (tester) async {
    await _show(tester, const Size(375, 1024), TextFactor.standard);
    await openPhonePanel(tester, 'a1', 'checklist');
    await pumpFrames(tester);
    await _shot(tester, 'team-slide-over');
    expect(tester.takeException(), isNull);
    expect(_waiting, findsOneWidget);
    for (final choice in ['Builder', 'Team']) {
      expect(find.text(choice).hitTestable(), findsWidgets, reason: choice);
    }
    expect(find.textContaining('Landed'), findsNothing);
    expect(find.textContaining('9 left'), findsOneWidget);
  });
}
