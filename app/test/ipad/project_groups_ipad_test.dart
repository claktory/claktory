// Project groups on an iPad: in the pinned sidebar of a full window, its
// overlay at the paired width, and at the largest text, a group's row
// keeps its name, count and badge without spilling, its ⋯ and the
// sidebar's Search each a finger's target. With SHOTS set,
// PNGs of each:
//   SHOTS=/tmp/groups flutter test test/ipad/project_groups_ipad_test.dart
// test-bundle: alone (loads the app's fonts)
import 'dart:io';
import 'dart:ui' as ui;

import 'package:factory_app/controls.dart' show Chevron, CogGlyph;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/search_box.dart' show FoundRow, PlaceSearch, SearchBox;
import 'package:factory_app/sidebar.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/rendering.dart' show OffsetLayer, RenderParagraph;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../harness.dart';
import '../phone_sizes_test.dart' show loadGeist;
import 'as_ipad.dart';
import 'window_fixtures.dart' show TextFactor;

Workspace _workspace() => Workspace(
  agents: [
    Agent(id: 'rivet', name: 'Rivet', role: 'Admin', modelAvailable: true),
    Agent(
      id: 'mia',
      name: 'Mia',
      role: 'Frontend',
      projectId: 'p1',
      modelAvailable: true,
    ),
    Agent(
      id: 'leo',
      name: 'Leo',
      role: 'Backend',
      projectId: 'p3',
      modelAvailable: true,
      waitingSeqs: [Int64(4), Int64(5)],
    ),
  ],
  projects: [
    Project(id: 'p1', name: 'Shop app', path: '/w/app', groupId: 'g1'),
    Project(
      id: 'p2',
      name: 'Shop site',
      path: '/w/site',
      groupId: 'g1',
      collapsed: true,
    ),
    Project(id: 'p3', name: 'Acme', path: '/w/acme', groupId: 'g2'),
    Project(id: 'p4', name: 'Globex', path: '/w/globex', groupId: 'g2'),
    Project(
      id: 'p5',
      name: 'Initech',
      path: '/w/initech',
      groupId: 'g3',
      collapsed: true,
    ),
    Project(id: 'p6', name: 'Bakery', path: '/w/bakery', collapsed: true),
  ],
  projectGroups: [
    ProjectGroup(id: 'g1', name: 'Shop', position: 0),
    ProjectGroup(
      id: 'g2',
      name: 'Clients with a very long group name',
      position: 1,
      collapsed: true,
    ),
    ProjectGroup(id: 'g3', name: 'Old work', position: 2, collapsed: true),
  ],
  selectedAgentId: 'mia',
);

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
  Directory(folder).createSync(recursive: true);
  File('$folder/$name.png').writeAsBytesSync(bytes!.buffer.asUint8List());
}

Finder _group(String id) => find.byKey(ValueKey('project-group-row/$id'));

void _fingerTargets(WidgetTester tester) {
  for (final id in ['g1', 'g2', 'g3']) {
    expect(
      tester.getSize(_group(id)).height,
      greaterThanOrEqualTo(44),
      reason: id,
    );
  }
  expect(
    tester.getSize(find.bySemanticsLabel('Search').first).height,
    greaterThanOrEqualTo(44),
  );
}

void main() {
  setUpAll(loadGeist);

  for (final (name, window) in const [
    ('full', Size(1366, 1024)),
    ('portrait', Size(1024, 1366)),
  ]) {
    testWidgets('in a $name window the groups fit the pinned sidebar, '
        "each a finger's target", (tester) async {
      asIPad();
      await Harness(_workspace()).show(tester, size: window);
      await pumpFrames(tester);
      expect(tester.takeException(), isNull);
      _fingerTargets(tester);
      // Folded, the long name gives way to its count and badge.
      expect(
        find.descendant(of: _group('g2'), matching: find.text('2')),
        findsWidgets,
      );
      await _shot(tester, 'groups-$name');
    });
  }

  testWidgets('at the largest text the groups keep their rows, nothing '
      'spilling', (tester) async {
    asIPad();
    tester.platformDispatcher.textScaleFactorTestValue = TextFactor.ax5;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    await Harness(_workspace()).show(
      tester,
      size: const Size(1366, 1024),
      home: const Align(
        alignment: Alignment.topLeft,
        child: SizedBox(height: 1024, child: Sidebar(width: 320)),
      ),
    );
    await pumpFrames(tester);
    expect(tester.takeException(), isNull);
    await _shot(tester, 'groups-ax5');
    // Its marks grow with the text, as every touch screen's glyphs do:
    // twice their size at most, the chevron drawn larger to read as one.
    double drawn(Finder finder) =>
        (tester.getBottomRight(finder) - tester.getTopLeft(finder)).dx.abs();
    expect(
      drawn(find.descendant(of: _group('g1'), matching: find.byType(Chevron))),
      24,
    );
    expect(drawn(find.byType(CogGlyph).last), 32);
    // Needs you is never cut: its glyph grows only as far as it fits.
    expect(
      tester
          .renderObject<RenderParagraph>(find.text('Needs you'))
          .didExceedMaxLines,
      isFalse,
    );
    // Names that start alike wrap rather than all reading "Shop …".
    for (final name in ['Shop app', 'Shop site']) {
      final paragraph = tester.renderObject<RenderParagraph>(find.text(name));
      expect(paragraph.didExceedMaxLines, isFalse, reason: name);
    }
    final line = tester.getSize(find.text('Shop')).height;
    await tester.dragUntilVisible(
      _group('g2'),
      find.text('Shop app'),
      const Offset(0, -100),
    );
    await pumpFrames(tester);
    final long = find.descendant(
      of: _group('g2'),
      matching: find.text('Clients with a very long group name'),
    );
    expect(tester.getSize(long).height, closeTo(line * 2, 1));
    // Its glyph and ⋯ stay by the first line.
    final top = tester.getTopLeft(long).dy;
    final more = tester.getCenter(
      find.bySemanticsLabel('Clients with a very long group name options'),
    );
    expect(more.dy, lessThan(top + line));
    // Its count goes under it, leaving the name the width up to the ⋯.
    final count = find.descendant(of: _group('g2'), matching: find.text('2'));
    expect(
      tester.getTopLeft(count.first).dy,
      greaterThanOrEqualTo(tester.getBottomLeft(long).dy - 1),
    );
    await _shot(tester, 'groups-ax5-lower');
  });

  testWidgets('at the largest text a word too wide for the row is cut at '
      'the end of its line, never broken', (tester) async {
    asIPad();
    tester.platformDispatcher.textScaleFactorTestValue = TextFactor.ax5;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    const word = 'Supercalifragilistic';
    final workspace = _workspace();
    workspace.projectGroups.first.name = word;
    await Harness(workspace).show(
      tester,
      size: const Size(1366, 1024),
      home: const Align(
        alignment: Alignment.topLeft,
        child: SizedBox(height: 1024, child: Sidebar(width: 320)),
      ),
    );
    await pumpFrames(tester);
    expect(tester.takeException(), isNull);
    final paragraph = tester.renderObject<RenderParagraph>(find.text(word));
    expect(paragraph.maxLines, 1);
    expect(paragraph.didExceedMaxLines, isTrue);
  });

  testWidgets("searching on an iPad: the sidebar's Search opens the box "
      'over the window, what it finds in it', (tester) async {
    asIPad();
    addTearDown(PlaceSearch.close);
    await Harness(_workspace()).show(tester, size: const Size(1366, 1024));
    await pumpFrames(tester);
    await tester.tap(find.bySemanticsLabel('Search').first);
    await pumpFrames(tester);
    await tester.enterText(
      find.descendant(
        of: find.byType(SearchBox),
        matching: find.byType(EditableText),
      ),
      'leo',
    );
    await pumpFrames(tester);
    expect(tester.takeException(), isNull);
    expect(
      find.descendant(
        of: find.byType(FoundRow),
        matching: find.text('Backend · Acme'),
      ),
      findsOneWidget,
    );
    await _shot(tester, 'groups-search');
  });
}
