// Search in a phone's drawer: the same groups, order and rows as the Mac's
// search box, each a finger tall; the keyboard's Go opens the first; a
// project found brings the tree back showing it.
import 'package:factory_app/mobile/drawer.dart' show PhoneDrawerHost;
import 'package:factory_app/mobile/drawer_search.dart' show PhoneSearchResults;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/search_box.dart' show FoundRow, SearchBox;
import 'package:factory_app/sidebar.dart' show Sidebar;
import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart' show RenderParagraph;
import 'package:flutter/services.dart' show LogicalKeyboardKey;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'ipad/as_ipad.dart';

Workspace _workspace() => Workspace(
  projects: [Project(id: 'p1', name: 'Claktory', path: '/c', collapsed: true)],
  agents: [
    Agent(id: 'rivet', name: 'Rivet', role: 'Admin', modelAvailable: true),
    Agent(
      id: 'hemp',
      name: 'Hempel',
      role: 'Builder',
      projectId: 'p1',
      modelAvailable: true,
    ),
    Agent(
      id: 'tenet-8',
      name: 'Emporio',
      role: 'Tenet 8',
      projectId: 'p1',
      modelAvailable: true,
    ),
  ],
  chats: [Chat(id: 'c1', title: 'Employee handbook draft')],
  selectedAgentId: 'rivet',
  settings: Settings(userName: 'Matt'),
);

Future<Harness> _drawer(WidgetTester tester) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  final harness = Harness(_workspace());
  await harness.show(tester, size: const Size(393, 852));
  await settle(tester);
  await tester.tap(find.bySemanticsLabel('Menu'));
  await pumpFrames(tester);
  return harness;
}

Finder get _search => find.byWidgetPredicate(
  (widget) => widget is EditableText && widget.focusNode.debugLabel == 'Search',
);

Finder _found(String text) => find.descendant(
  of: find.byType(PhoneSearchResults),
  matching: find.text(text),
);

void main() {
  testWidgets('what it finds, ranked and grouped as on the Mac, each row a '
      'finger tall with its role · project', (tester) async {
    await _drawer(tester);
    await tester.enterText(_search, 'emp');
    await pumpFrames(tester);
    expect(find.byType(Sidebar), findsNothing);
    // The name that starts with it before the one that only holds it,
    // agents before chats.
    final emporio = tester.getRect(_found('Emporio'));
    final hempel = tester.getRect(_found('Hempel'));
    final chat = tester.getRect(_found('Employee handbook draft'));
    expect(emporio.top, lessThan(hempel.top));
    expect(hempel.top, lessThan(chat.top));
    expect(_found('Agents'), findsOneWidget);
    expect(_found('Chats'), findsOneWidget);
    expect(
      find.descendant(
        of: find.byType(PhoneSearchResults),
        matching: find.textContaining('Tenet 8 · Claktory', findRichText: true),
      ),
      findsOneWidget,
    );
    final row = find.ancestor(
      of: _found('Emporio'),
      matching: find.byType(FoundRow),
    );
    expect(tester.getSize(row).height, greaterThanOrEqualTo(44));
    expect(_found('Rivet'), findsNothing);
    expect(tester.takeException(), isNull);
  });

  testWidgets("at the largest text a row's name and role · project wrap "
      'rather than cut, the row a finger tall or more', (tester) async {
    tester.platformDispatcher.textScaleFactorTestValue = 3.12;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    await _drawer(tester);
    await tester.enterText(_search, 'emp');
    await pumpFrames(tester);
    expect(tester.takeException(), isNull);
    final detail = find.descendant(
      of: find.byType(PhoneSearchResults),
      matching: find.textContaining('Tenet 8 · Claktory', findRichText: true),
    );
    expect(
      tester.renderObject<RenderParagraph>(detail).didExceedMaxLines,
      isFalse,
    );
    // The agent's id doesn't take the name's room: under it, not beside.
    expect(
      tester.getRect(find.text('tenet-8')).top,
      greaterThan(tester.getRect(_found('Emporio')).bottom),
    );
  });

  testWidgets("⌘K in an iPad's narrow window brings the drawer out with "
      'the cursor in its Search, what was typed kept: no box over it', (
    tester,
  ) async {
    asIPad();
    final harness = Harness(_workspace());
    await harness.show(tester, size: const Size(320, 700));
    await settle(tester);
    await tester.tap(find.bySemanticsLabel('Menu'));
    await pumpFrames(tester);
    await tester.enterText(_search, 'emp');
    await pumpFrames(tester);
    PhoneDrawerHost.closeAll();
    await pumpFrames(tester);
    expect(_found('Emporio'), findsNothing);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyK);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
    await pumpFrames(tester);
    expect(find.byType(SearchBox), findsNothing);
    expect(_found('Emporio'), findsOneWidget);
    final field = tester.widget<EditableText>(_search);
    expect(field.focusNode.hasPrimaryFocus, isTrue);
    expect(field.controller.text, 'emp');
  });

  testWidgets("the keyboard's Go opens the first of what it finds", (
    tester,
  ) async {
    final harness = await _drawer(tester);
    await tester.showKeyboard(_search);
    await tester.enterText(_search, 'emp');
    await pumpFrames(tester);
    await tester.testTextInput.receiveAction(TextInputAction.go);
    await pumpFrames(tester);
    final selected = harness.backend.sent.where((m) => m.hasSelectAgent());
    expect(selected.last.selectAgent.agentId, 'tenet-8');
    // The keyboard was up already: its message box takes the cursor.
    expect(harness.drafts.takeFocus('tenet-8'), isTrue);
  });

  testWidgets('a tap opens what it found, the keyboard going down: the '
      'message box waits to be tapped', (tester) async {
    final harness = await _drawer(tester);
    await tester.enterText(_search, 'emp');
    await pumpFrames(tester);
    await tester.tap(_found('Emporio'));
    await pumpFrames(tester);
    final selected = harness.backend.sent.where((m) => m.hasSelectAgent());
    expect(selected.last.selectAgent.agentId, 'tenet-8');
    expect(harness.drafts.takeFocus('tenet-8'), isFalse);
  });

  testWidgets('a project found brings the tree back, with it open', (
    tester,
  ) async {
    final harness = await _drawer(tester);
    await tester.enterText(_search, 'clakt');
    await pumpFrames(tester);
    expect(_found('Projects'), findsOneWidget);
    await tester.tap(_found('Claktory'));
    await pumpFrames(tester);
    expect(find.byType(PhoneSearchResults), findsNothing);
    expect(find.byType(Sidebar), findsOneWidget);
    final opened = harness.backend.sent.where(
      (m) => m.hasSetProjectCollapsed(),
    );
    expect(opened.single.setProjectCollapsed.projectId, 'p1');
    expect(opened.single.setProjectCollapsed.collapsed, isFalse);
  });
}
