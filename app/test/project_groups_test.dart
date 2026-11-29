// Project groups: projects gathered under named rows in the sidebar's
// Projects, folded the same on every device. A group's row folds it (with
// Option, every group), and folded it says how many projects it holds and
// what waits inside; its right click renames or deletes it. A project moves
// in from its menu (Move to group…, New group…, Remove from group), or by a
// drag onto the group's row, which opens a folded group after a moment; a
// group drags among the groups. The Projects "+" makes projects and groups
// and folds or opens everything. Each is a request: the rows only show what
// the Claktory says. The sidebar's search (its magnifier, ⌥⌘F) finds
// agents by name or role and projects by name, each saying where it lives.
import 'package:factory_app/project_groups.dart';
import 'package:factory_app/sidebar.dart' show SidebarFind;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'ipad/as_ipad.dart';

Workspace _workspace({bool clientsFolded = false}) => Workspace(
  projects: [
    Project(id: 'p1', name: 'Shop app', path: '/w/app', groupId: 'g1'),
    Project(id: 'p2', name: 'Shop site', path: '/w/site', groupId: 'g1'),
    Project(id: 'p3', name: 'Acme', path: '/w/acme', groupId: 'g2'),
    Project(id: 'p4', name: 'Bakery', path: '/w/bakery'),
    // Its group is gone: it shows with the projects in none.
    Project(id: 'p5', name: 'Old work', path: '/w/old', groupId: 'g9'),
    // Archived: out of its group's count.
    Project(
      id: 'p6',
      name: 'Acme old',
      path: '/w/acme-old',
      groupId: 'g2',
      archived: true,
    ),
  ],
  projectGroups: [
    // Out of order on the wire: the rows follow position.
    ProjectGroup(
      id: 'g2',
      name: 'Clients',
      position: 1,
      collapsed: clientsFolded,
    ),
    ProjectGroup(id: 'g1', name: 'Shop', position: 0),
  ],
  agents: [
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
      projectId: 'p3',
      modelAvailable: true,
      waitingSeqs: [Int64(4)],
    ),
  ],
  selectedAgentId: 'mia',
);

Finder _group(String id) => find.byKey(ValueKey('project-group-row/$id'));
Finder _project(String name) => find.text(name);

double _top(WidgetTester tester, Finder finder) => tester.getTopLeft(finder).dy;

Future<Harness> _show(
  WidgetTester tester, {
  bool clientsFolded = false,
  Size size = const Size(1200, 900),
}) async {
  final harness = Harness(_workspace(clientsFolded: clientsFolded));
  await harness.show(tester, size: size);
  await settle(tester);
  return harness;
}

void main() {
  tearDown(SidebarFind.close);

  test("a group's projects are the ones in it not archived, in their order; "
      'one whose group is gone is in none', () {
    final rows = projectRowsOf(_workspace());
    expect(
      [
        for (final (group, projects) in rows.groups)
          '${group.name}: ${[for (final p in projects) p.name].join(', ')}',
      ],
      ['Shop: Shop app, Shop site', 'Clients: Acme'],
    );
    expect([for (final p in rows.loose) p.name], ['Bakery', 'Old work']);
  });

  testWidgets('groups first, each with its projects in under it, then the '
      'projects in none; a tap folds a group', (tester) async {
    final harness = await _show(tester);
    final order = [
      _group('g1'),
      _project('Shop app'),
      _project('Shop site'),
      _group('g2'),
      _project('Acme'),
      _project('Bakery'),
      _project('Old work'),
    ];
    for (var i = 1; i < order.length; i++) {
      expect(
        _top(tester, order[i]),
        greaterThan(_top(tester, order[i - 1])),
        reason: '$i',
      );
    }
    expect(
      tester.getTopLeft(_project('Shop app')).dx,
      greaterThan(tester.getTopLeft(find.text('Shop')).dx),
    );
    expect(
      tester.getTopLeft(_project('Bakery')).dx,
      tester.getTopLeft(find.text('Shop')).dx,
    );
    await tester.tap(_group('g1'));
    await pumpFrames(tester);
    final folded = harness.last.setProjectGroupCollapsed;
    expect((folded.groupId, folded.collapsed), ('g1', true));
  });

  testWidgets('folded, a group hides its projects and says how many, and '
      'what waits inside', (tester) async {
    final semantics = tester.ensureSemantics();
    await _show(tester, clientsFolded: true);
    expect(_project('Acme'), findsNothing);
    expect(
      find.descendant(of: _group('g2'), matching: find.text('1')),
      findsWidgets,
    );
    expect(
      find.bySemanticsLabel('Clients, group, 1 project, 1 need you, collapsed'),
      findsOneWidget,
    );
    expect(
      find.bySemanticsLabel('Shop, group, 2 projects, expanded'),
      findsOneWidget,
    );
    semantics.dispose();
  });

  testWidgets('Option-click folds every group with it', (tester) async {
    final harness = await _show(tester);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.altLeft);
    await tester.tap(_group('g1'));
    await tester.sendKeyUpEvent(LogicalKeyboardKey.altLeft);
    await pumpFrames(tester);
    final folds = [
      for (final m in harness.backend.sent)
        if (m.hasSetProjectGroupCollapsed())
          (
            m.setProjectGroupCollapsed.groupId,
            m.setProjectGroupCollapsed.collapsed,
          ),
    ];
    expect(folds, unorderedEquals([('g1', true), ('g2', true)]));
  });

  testWidgets("a project's menu moves it to a group, a new one, or out of "
      'its own', (tester) async {
    final harness = await _show(tester);

    // Into another group: the one it's in isn't offered.
    await tester.tap(_project('Shop app'), buttons: kSecondaryButton);
    await settle(tester);
    expect(find.text('Remove from group'), findsOneWidget);
    await tester.tap(find.text('Move to group…'));
    await settle(tester);
    expect(find.text('New group…'), findsOneWidget);
    expect(find.text('Shop'), findsOneWidget); // its row only
    await tester.tap(find.text('Clients').last);
    await settle(tester);
    var moved = harness.last.setProjectGroup;
    expect((moved.projectId, moved.groupId), ('p1', 'g2'));

    // Out of its group.
    await tester.tap(_project('Shop site'), buttons: kSecondaryButton);
    await settle(tester);
    await tester.tap(find.text('Remove from group'));
    await settle(tester);
    moved = harness.last.setProjectGroup;
    expect((moved.projectId, moved.groupId), ('p2', ''));

    // A project in none has nothing to leave; New group… takes it along.
    await tester.tap(_project('Bakery'), buttons: kSecondaryButton);
    await settle(tester);
    expect(find.text('Remove from group'), findsNothing);
    await tester.tap(find.text('Move to group…'));
    await settle(tester);
    await tester.tap(find.text('New group…'));
    await settle(tester);
    expect(find.text('New group'), findsOneWidget);
    expect(find.text('Bakery moves into it.'), findsOneWidget);
    // A name the Claktory refuses says why, and the form stays.
    harness.backend.refuse = "There's already a group named Shop.";
    await tester.enterText(find.byType(EditableText).last, 'shop');
    await tester.tap(find.text('Create'));
    await settle(tester);
    expect(find.text("There's already a group named Shop."), findsOneWidget);
    harness.backend.refuse = null;
    await tester.enterText(find.byType(EditableText).last, ' Food ');
    await tester.tap(find.text('Create'));
    await settle(tester);
    final created = harness.last.createProjectGroup;
    expect((created.name, created.projectId), ('Food', 'p4'));
    expect(find.text('New group'), findsNothing);
  });

  testWidgets("a group's right click renames it, or deletes it saying its "
      'projects stay', (tester) async {
    final harness = await _show(tester);
    await tester.tap(_group('g1'), buttons: kSecondaryButton);
    await settle(tester);
    await tester.tap(find.text('Rename group…'));
    await settle(tester);
    expect(find.text('Rename group'), findsOneWidget);
    await tester.enterText(find.byType(EditableText).last, 'Store');
    await tester.tap(find.text('Save'));
    await settle(tester);
    final renamed = harness.last.renameProjectGroup;
    expect((renamed.groupId, renamed.name), ('g1', 'Store'));

    await tester.tap(_group('g1'), buttons: kSecondaryButton);
    await settle(tester);
    await tester.tap(find.text('Delete group…'));
    await settle(tester);
    expect(find.text('Delete the group “Shop”?'), findsOneWidget);
    expect(
      find.text(
        'Its 2 projects stay, just outside any group. Nothing about them '
        'changes.',
      ),
      findsOneWidget,
    );
    await tester.tap(find.text('Delete group'));
    await settle(tester);
    expect(harness.last.deleteProjectGroup.groupId, 'g1');
  });

  testWidgets('the Projects "+" makes a project or a group, and folds or '
      'opens everything', (tester) async {
    final harness = await _show(tester, clientsFolded: true);
    Future<void> choose(String item) async {
      await tester.tap(find.bySemanticsLabel('New project or group'));
      await settle(tester);
      await tester.tap(find.text(item));
      await settle(tester);
    }

    await choose('New group…');
    expect(find.text('New group'), findsOneWidget);
    await tester.enterText(find.byType(EditableText).last, 'Food');
    await tester.tap(find.text('Create'));
    await settle(tester);
    final created = harness.last.createProjectGroup;
    expect((created.name, created.projectId), ('Food', ''));

    await choose('Collapse all');
    expect(
      [
        for (final m in harness.backend.sent)
          if (m.hasSetProjectGroupCollapsed())
            m.setProjectGroupCollapsed.groupId,
      ],
      ['g1'],
    );
    expect(
      [
        for (final m in harness.backend.sent)
          if (m.hasSetProjectCollapsed()) m.setProjectCollapsed.projectId,
      ],
      ['p1', 'p2', 'p3', 'p4', 'p5'],
    );
    harness.backend.sent.clear();
    await choose('Expand all');
    expect(
      [
        for (final m in harness.backend.sent)
          if (m.hasSetProjectGroupCollapsed())
            m.setProjectGroupCollapsed.groupId,
      ],
      ['g2'],
    );
  });

  testWidgets("a pointer drags a project onto a group's row; held over a "
      'folded one, it opens', (tester) async {
    final harness = await _show(tester, clientsFolded: true);
    final gesture = await tester.startGesture(
      tester.getCenter(_project('Bakery')),
      kind: PointerDeviceKind.mouse,
    );
    await gesture.moveBy(const Offset(0, -10));
    await tester.pump();
    await gesture.moveTo(tester.getCenter(_group('g2')));
    await tester.pump();
    await gesture.moveBy(const Offset(4, 0));
    await tester.pump(const Duration(milliseconds: 1100));
    final opened = harness.last.setProjectGroupCollapsed;
    expect((opened.groupId, opened.collapsed), ('g2', false));
    await gesture.up();
    await settle(tester);
    final moved = harness.last.setProjectGroup;
    expect((moved.projectId, moved.groupId), ('p4', 'g2'));
  });

  testWidgets('a project dragged beside one in none leaves its group and '
      'goes there', (tester) async {
    final harness = await _show(tester);
    final gesture = await tester.startGesture(
      tester.getCenter(_project('Shop site')),
      kind: PointerDeviceKind.mouse,
    );
    await gesture.moveBy(const Offset(0, 10));
    await tester.pump();
    // The lower half of Old work's row.
    await gesture.moveTo(
      tester.getCenter(_project('Old work')) + const Offset(0, 6),
    );
    await tester.pump();
    await gesture.up();
    await settle(tester);
    final out = [
      for (final m in harness.backend.sent)
        if (m.hasSetProjectGroup()) m.setProjectGroup,
    ];
    expect([for (final m in out) (m.projectId, m.groupId)], [('p2', '')]);
    expect(harness.last.updateProject.projectId, 'p2');
  });

  testWidgets('a group dragged onto another goes before or after it', (
    tester,
  ) async {
    final harness = await _show(tester);
    final gesture = await tester.startGesture(
      tester.getCenter(_group('g2')),
      kind: PointerDeviceKind.mouse,
    );
    await gesture.moveBy(const Offset(0, -10));
    await tester.pump();
    await gesture.moveTo(tester.getTopLeft(_group('g1')) + const Offset(40, 3));
    await tester.pump();
    await gesture.up();
    await settle(tester);
    final moved = harness.last.moveProjectGroup;
    expect((moved.groupId, moved.beforeId), ('g2', 'g1'));
  });

  testWidgets("on an iPad a group's ⋯ is always there, its row a finger's "
      'target; a touch and hold is its menu', (tester) async {
    asIPad();
    final harness = await _show(tester, size: const Size(1366, 1024));
    expect(tester.getSize(_group('g1')).height, greaterThanOrEqualTo(44));
    expect(find.bySemanticsLabel('Shop options'), findsOneWidget);
    // The magnifier and the "+" each keep a finger's target of their own.
    final magnifier = tester.getRect(
      find.bySemanticsLabel('Search Sidebar').first,
    );
    final plus = tester.getRect(find.bySemanticsLabel('New project or group'));
    expect(plus.left - magnifier.right, greaterThanOrEqualTo(24));
    await tester.tapAt(magnifier.center);
    await settle(tester);
    expect(SidebarFind.open.value, isTrue);
    SidebarFind.close();
    await settle(tester);
    await tester.longPress(_group('g1'));
    await settle(tester);
    expect(find.text('Delete group…'), findsOneWidget);
    expect(harness.backend.sent.where((m) => m.hasMoveProjectGroup()), isEmpty);
  });

  testWidgets("in a phone's drawer: the group's row, a finger's size, its "
      'projects under it; its menu on a hold', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = Harness(_workspace());
    await harness.show(tester, size: const Size(390, 844));
    await settle(tester);
    await tester.tap(find.bySemanticsLabel('Menu'));
    await pumpFrames(tester);
    expect(tester.getSize(_group('g1')).height, greaterThanOrEqualTo(44));
    expect(
      _top(tester, _project('Shop app')),
      greaterThan(_top(tester, _group('g1'))),
    );
    await tester.longPress(_group('g1'));
    await settle(tester);
    expect(find.text('Delete group…'), findsOneWidget);
    expect(harness.backend.sent.where((m) => m.hasSetProjectGroup()), isEmpty);
  });

  testWidgets("the magnifier puts a field where the heading was: agents by "
      'name or role and projects by name, each saying where it lives; Esc '
      'brings the tree back', (tester) async {
    await _show(tester, clientsFolded: true);
    await tester.tap(find.bySemanticsLabel('Search Sidebar').first);
    await settle(tester);
    expect(SidebarFind.focus.hasFocus, isTrue);
    await tester.enterText(find.byType(EditableText).first, 'a');
    await settle(tester);
    // Inside a folded group too, without opening it.
    expect(find.text('Agents'), findsOneWidget);
    // The heading's gone, its "+" with it.
    expect(find.bySemanticsLabel('New project or group'), findsNothing);
    expect(find.text('Frontend · Shop › Shop app'), findsOneWidget);
    expect(find.text('Acme'), findsOneWidget);
    await tester.enterText(find.byType(EditableText).first, 'zzz');
    await settle(tester);
    expect(find.text('No agents or projects match.'), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await settle(tester);
    expect(SidebarFind.open.value, isFalse);
    expect(find.bySemanticsLabel('New project or group'), findsOneWidget);
    expect(find.text('Acme'), findsNothing);
  });

  testWidgets('⌥⌘F opens the search on a Mac; Return opens what it found '
      'first', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = await _show(tester);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.altLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyF);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.altLeft);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
    await settle(tester);
    expect(SidebarFind.open.value, isTrue);
    await tester.enterText(find.byType(EditableText).first, 'leo');
    await tester.testTextInput.receiveAction(TextInputAction.search);
    await settle(tester);
    expect(harness.last.selectAgent.agentId, 'leo');
    expect(SidebarFind.open.value, isFalse);
  });

  testWidgets('a project found opens in the tree, its group with it', (
    tester,
  ) async {
    final harness = await _show(tester, clientsFolded: true);
    await tester.tap(find.bySemanticsLabel('Search Sidebar').first);
    await settle(tester);
    await tester.enterText(find.byType(EditableText).first, 'acme');
    await settle(tester);
    await tester.tap(find.byKey(const ValueKey('found-project/p3')));
    await settle(tester);
    final opened = harness.last.setProjectGroupCollapsed;
    expect((opened.groupId, opened.collapsed), ('g2', false));
    expect(SidebarFind.open.value, isFalse);
  });
}
