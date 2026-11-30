// The checklist as a pane of the agent's layout on an iPad: a column of
// its own beside the conversation wherever both fit at their least widths
// (13" and 11", Stage Manager, a Split View half), under Panes where only
// the conversation fits (larger text, the narrowest windows), named
// Checklist there; choosing it, or the header's Checklist, shows it; in
// Slide Over the conversation opens, never the checklist pushed over it.
// The workbench lays it out as a pane, not in a column of its own.
import 'dart:io';
import 'dart:ui' as ui;

import 'package:factory_app/ipad/workbench.dart';
import 'package:factory_app/layout.dart' hide find;
import 'package:factory_app/panes.dart' show Pane;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/shell.dart';
import 'package:flutter/rendering.dart' show OffsetLayer;
import 'package:flutter/services.dart' show LogicalKeyboardKey;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../extensions_test.dart' show checklistView, workspace;
import '../harness.dart';
import '../phone_sizes_test.dart' show loadGeist;
import 'as_ipad.dart';
import 'window_fixtures.dart' show TextFactor;

const _item = 'Usage circles';

Workspace _snapshot() {
  final snapshot = workspace();
  snapshot.agents.firstWhere((agent) => agent.id == 'a1').layout = ViewNode(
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

Future<Harness> _show(WidgetTester tester, Size size, double text) async {
  asIPad();
  await tester.runAsync(loadGeist);
  tester.platformDispatcher.textScaleFactorTestValue = text;
  addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
  final focus = WorkbenchFocus();
  addTearDown(focus.dispose);
  final harness = Harness(_snapshot())..backend.appliesLayouts = true;
  harness.backend.extensionView.apply(checklistView());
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

Finder _labeled(String label) => find.byWidgetPredicate(
  (w) => w is Semantics && w.properties.label == label,
);

Finder get _checklist => find.text(_item).hitTestable();

void main() {
  for (final (name, size, text) in [
    ('13-landscape', const Size(1366, 1024), TextFactor.standard),
    ('11-landscape', const Size(1194, 834), TextFactor.standard),
    ('11-portrait', const Size(834, 1194), TextFactor.standard),
    ('stage-manager-760', const Size(760, 700), TextFactor.standard),
    ('split-half', const Size(678, 1024), TextFactor.standard),
  ]) {
    testWidgets('$name: the checklist is a column of the layout beside the '
        'conversation, at least its least width, with no switch for it', (
      tester,
    ) async {
      await _show(tester, size, text);
      await _shot(tester, 'panel-pane-$name');
      expect(tester.takeException(), isNull);
      expect(_checklist, findsOneWidget);
      expect(_labeled('Message Builder').hitTestable(), findsOneWidget);
      expect(find.byKey(const ValueKey('workbench-panel-over')), findsNothing);
      final pane = find
          .ancestor(of: find.text(_item), matching: find.byType(Pane))
          .first;
      expect(tester.getSize(pane).width, greaterThanOrEqualTo(280));
      expect(find.byType(PaneSwitch), findsNothing);
    });
  }

  for (final (name, size, text) in [
    ('11-portrait-larger', const Size(834, 1194), TextFactor.ax1),
    ('narrowest', const Size(620, 1024), TextFactor.standard),
    ('13-landscape-ax5', const Size(1366, 1024), TextFactor.ax5),
  ]) {
    testWidgets('$name: where only the conversation fits, the checklist '
        'waits under Panes, named Checklist; choosing it shows it', (
      tester,
    ) async {
      await _show(tester, size, text);
      expect(_checklist, findsNothing);
      final panes = find.byKey(const ValueKey('workbench-panes'));
      await tester.tap(panes.first);
      await settle(tester);
      await _shot(tester, 'panel-pane-picker-$name');
      expect(_labeled('Checklist, not shown'), findsOneWidget);
      await tester.tap(_labeled('Checklist, not shown'));
      await settle(tester);
      await _shot(tester, 'panel-pane-chosen-$name');
      expect(tester.takeException(), isNull);
      expect(_checklist, findsOneWidget);
    });

    testWidgets("$name: the header's Checklist brings the hidden pane "
        'forward rather than closing it', (tester) async {
      final harness = await _show(tester, size, text);
      final button = find.byKey(const ValueKey('panel-button:checklist'));
      if (button.hitTestable().evaluate().isEmpty) return;
      await tester.tap(button);
      await settle(tester);
      expect(_checklist, findsOneWidget);
      expect(
        leaves(
          harness.backend.workspace.workspace.agents
              .firstWhere((agent) => agent.id == 'a1')
              .layout,
        ).map((leaf) => leaf.leaf.path),
        contains('checklist'),
      );
    });
  }

  for (final (name, size, text) in [
    ('13-landscape', const Size(1366, 1024), TextFactor.standard),
    ('11-landscape-ax5', const Size(1194, 834), TextFactor.ax5),
  ]) {
    testWidgets('$name: ? opens How to read the checklist in a popover '
        'inside the window, scrolling at the largest text', (tester) async {
      await _show(tester, size, text);
      if (_checklist.evaluate().isEmpty) {
        await tester.tap(find.text('Checklist').hitTestable().first);
        await settle(tester);
      }
      await tester.tap(_labeled('How to read the checklist').hitTestable());
      await settle(tester);
      await _shot(tester, 'panel-pane-help-$name');
      expect(tester.takeException(), isNull);
      final first = find.textContaining('Not started yet.');
      expect(first.hitTestable(), findsOneWidget);
      final screen = Offset.zero & size;
      final at = tester.getRect(first);
      expect(
        screen.contains(at.topLeft) && screen.contains(at.bottomRight),
        isTrue,
      );
      final last = find.textContaining(
        'Claktory reminds agents',
        findRichText: true,
      );
      await tester.ensureVisible(last);
      await settle(tester);
      // Its own scrolling inside the window brings its last words up.
      final scroll = find
          .ancestor(of: last, matching: find.byType(SingleChildScrollView))
          .first;
      final box = tester.getRect(scroll);
      expect(
        screen.contains(box.topLeft) && screen.contains(box.bottomRight),
        isTrue,
      );
      expect(box.contains(tester.getRect(last).topLeft), isTrue);
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await settle(tester);
      expect(first, findsNothing);
    });
  }

  testWidgets('Slide Over: the conversation opens, not the checklist', (
    tester,
  ) async {
    await _show(tester, const Size(375, 1024), TextFactor.standard);
    await _shot(tester, 'panel-pane-slide-over');
    expect(tester.takeException(), isNull);
    expect(_checklist, findsNothing);
    expect(_labeled('Message Builder').hitTestable(), findsOneWidget);
  });
}
