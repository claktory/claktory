// Search on a Mac and on Windows: the sidebar's Search, ⌘K (Ctrl K) or
// ⌥⌘F open a box over the window, the cursor in it. What it finds is
// grouped by kind, best first; ↑ and ↓ choose and Return opens: an agent's
// conversation with its message box taking the cursor and the agent shown
// in the tree, a project open in the tree, Settings at the row found. Esc,
// or a click beside the box, closes it and puts the cursor back.
import 'package:factory_app/controls.dart' show ExtensionGlyph;
import 'package:factory_app/message_box.dart' show MessageBox;
import 'package:factory_app/mobile/device.dart' show hardwareKeyboard;
import 'package:factory_app/needs_you_history.dart' show NeedsYouHistoryList;
import 'package:factory_app/pipes.dart' show pipeOverLimitLine;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart' show AppPage;
import 'package:factory_app/search_box.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'ipad/as_ipad.dart';

Workspace _workspace() => Workspace(
  projects: [
    Project(id: 'p1', name: 'Shop app', path: '/w/app'),
    Project(id: 'p2', name: 'Emporium', path: '/w/emporium', collapsed: true),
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
      id: 'emma',
      name: 'Emma',
      role: 'Backend',
      projectId: 'p2',
      modelAvailable: true,
    ),
    Agent(
      id: 'remy',
      name: 'Remy',
      role: 'Designer',
      projectId: 'p1',
      modelAvailable: true,
    ),
  ],
  selectedAgentId: 'mia',
);

final _field = find.descendant(
  of: find.byType(SearchBox),
  matching: find.byType(EditableText),
);

final _messageBox = find.descendant(
  of: find.byType(MessageBox),
  matching: find.byType(EditableText),
);

bool _focused(WidgetTester tester, Finder field) =>
    tester.widget<EditableText>(field).focusNode.hasFocus;

Future<void> _keys(
  WidgetTester tester,
  List<LogicalKeyboardKey> held,
  LogicalKeyboardKey key,
) async {
  for (final each in held) {
    await tester.sendKeyDownEvent(each);
  }
  await tester.sendKeyEvent(key);
  for (final each in held.reversed) {
    await tester.sendKeyUpEvent(each);
  }
  await pumpFrames(tester);
}

/// The labels of the rows found, top to bottom.
List<String> _rows(WidgetTester tester) => [
  for (final row in tester.widgetList<FoundRow>(find.byType(FoundRow)))
    row.found.label,
];

Future<Harness> _show(WidgetTester tester) async {
  final harness = Harness(_workspace());
  harness.backend.onSend = (message) {
    if (message.hasSelectAgent()) {
      harness.backend.workspace.apply(
        harness.backend.workspace.workspace.deepCopy()
          ..selectedAgentId = message.selectAgent.agentId,
      );
    }
  };
  await harness.show(tester, size: const Size(1200, 800));
  await settle(tester);
  return harness;
}

void main() {
  tearDown(PlaceSearch.close);

  testWidgets('⌘K opens the box with the cursor in it; Esc closes it and '
      'gives the cursor back to the message box', (tester) async {
    await _show(tester);
    await tester.tap(_messageBox);
    await tester.pump();
    expect(_focused(tester, _messageBox), isTrue);
    await _keys(tester, [LogicalKeyboardKey.metaLeft], LogicalKeyboardKey.keyK);
    expect(PlaceSearch.open.value, isTrue);
    expect(_focused(tester, _field), isTrue);
    expect(find.text(SearchBox.placeholder), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await pumpFrames(tester);
    expect(find.byType(SearchBox), findsNothing);
    expect(_focused(tester, _messageBox), isTrue);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('on Windows Ctrl K opens it, and the sidebar says so', (
    tester,
  ) async {
    await _show(tester);
    expect(find.text('Ctrl K'), findsOneWidget);
    await _keys(tester, [
      LogicalKeyboardKey.controlLeft,
    ], LogicalKeyboardKey.keyK);
    expect(find.byType(SearchBox), findsOneWidget);
  }, variant: TargetPlatformVariant.only(TargetPlatform.windows));

  testWidgets("the View menu's Search… opens it", (tester) async {
    await _show(tester);
    await tester.binding.defaultBinaryMessenger.handlePlatformMessage(
      'factory/menu',
      const StandardMethodCodec().encodeMethodCall(MethodCall('search')),
      (_) {},
    );
    await pumpFrames(tester);
    expect(find.byType(SearchBox), findsOneWidget);
    expect(_focused(tester, _field), isTrue);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("the sidebar's Search opens it; the Projects heading has no "
      'magnifier any more; a click beside the box closes it', (tester) async {
    await _show(tester);
    expect(find.text('⌘K'), findsOneWidget);
    expect(find.bySemanticsLabel('Search Sidebar'), findsNothing);
    await tester.tap(find.bySemanticsLabel('Search').first);
    await pumpFrames(tester);
    expect(find.byType(SearchBox), findsOneWidget);
    await tester.tapAt(const Offset(1150, 760));
    await pumpFrames(tester);
    expect(find.byType(SearchBox), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('what it finds: names starting so before names containing '
      'it, under a heading for each kind, the best kind first', (tester) async {
    await _show(tester);
    PlaceSearch.show();
    await pumpFrames(tester);
    await tester.enterText(_field, 'em');
    await pumpFrames(tester);
    // Then the settings that mention it.
    expect(_rows(tester).take(3), ['Emma', 'Remy', 'Emporium']);
    for (final heading in ['Agents', 'Projects']) {
      expect(
        find.descendant(
          of: find.byType(SearchBox),
          matching: find.text(heading),
        ),
        findsOneWidget,
      );
    }
    expect(find.text('Backend · Emporium'), findsOneWidget);
    // The first is chosen, saying what Return does.
    expect(find.text('↩ Message'), findsOneWidget);
    await tester.enterText(_field, 'zzz');
    await pumpFrames(tester);
    expect(find.text('Nothing matches “zzz”.'), findsOneWidget);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("a pipe found says what its row in the tree says first, its "
      "lead past its daily limit, with what waits in it counted", (
    tester,
  ) async {
    final harness = Harness(
      Workspace(
        projects: [Project(id: 'p1', name: 'Shop app', path: '/w')],
        agents: [
          Agent(id: 'mia', name: 'Mia', projectId: 'p1', modelAvailable: true),
          Agent(
            id: 'kai',
            name: 'Kai',
            projectId: 'p1',
            pipeId: 'pipe1',
            modelAvailable: true,
            spend: ContainedSpend(
              spentUsd: 10.2,
              capUsd: 10,
              capTokens: Int64(500000),
              over: true,
            ),
          ),
        ],
        pipes: [
          Pipe(
            id: 'pipe1',
            name: 'Acme launch',
            projectId: 'p1',
            leadId: 'kai',
            state: PipeState.PIPE_STATE_OPEN,
            online: true,
            peer: PipePeer(claktoryName: "Ana's Claktory"),
            waitingSeqs: [Int64(4), Int64(5)],
          ),
        ],
        selectedAgentId: 'mia',
      ),
    );
    await harness.show(tester, size: const Size(1200, 800));
    await settle(tester);
    PlaceSearch.show();
    await pumpFrames(tester);
    await tester.enterText(_field, 'acme');
    await pumpFrames(tester);
    final row = find.byType(FoundRow);
    expect(
      find.descendant(of: row, matching: find.text(pipeOverLimitLine)),
      findsOneWidget,
    );
    expect(find.descendant(of: row, matching: find.text('2')), findsOneWidget);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('at an accessibility text size a name and its detail wrap rather '
      'than being cut', (tester) async {
    tester.platformDispatcher.textScaleFactorTestValue = 3;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    await _show(tester);
    PlaceSearch.show();
    await pumpFrames(tester);
    await tester.enterText(_field, 'emma');
    await pumpFrames(tester);
    final texts = tester.widgetList<RichText>(
      find.descendant(
        of: find.byType(FoundRow).first,
        matching: find.byType(RichText),
      ),
    );
    expect(texts.take(2).map((text) => text.maxLines), [null, null]);
    // Return still opens it, without its hint; the foot only names the
    // Claktory.
    expect(find.text('↩ Message'), findsNothing);
    expect(find.text('move'), findsNothing);
    expect(texts.take(2).map((text) => text.overflow), [
      TextOverflow.clip,
      TextOverflow.clip,
    ]);
    // Its id goes under its detail, leaving the name the row's width.
    expect(
      tester
          .getTopLeft(
            find.descendant(
              of: find.byType(FoundRow).first,
              matching: find.text('emma'),
            ),
          )
          .dy,
      greaterThan(tester.getBottomLeft(find.text('Backend · Emporium')).dy - 1),
    );
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("at an accessibility text size the sidebar's Search grows "
      'with its words, magnifier and all, rather than clipping them', (
    tester,
  ) async {
    tester.platformDispatcher.textScaleFactorTestValue = 3;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    await _show(tester);
    final field = find.byType(SidebarSearchField);
    final words = find.descendant(of: field, matching: find.text('Search'));
    expect(
      tester.getSize(field).height,
      greaterThanOrEqualTo(tester.getSize(words).height),
    );
    final glyph = tester.getSize(
      find.descendant(of: field, matching: find.byType(ExtensionGlyph)),
    );
    expect(glyph.width, greaterThan(14));
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('Return opens the agent chosen: selected, shown in the tree '
      'with its project unfolded, its message box taking the cursor', (
    tester,
  ) async {
    final harness = await _show(tester);
    await _keys(tester, [LogicalKeyboardKey.metaLeft], LogicalKeyboardKey.keyK);
    await tester.enterText(_field, 'emma');
    await tester.testTextInput.receiveAction(TextInputAction.go);
    await settle(tester);
    expect(find.byType(SearchBox), findsNothing);
    expect(harness.backend.sent.last.selectAgent.agentId, 'emma');
    final unfolded = harness.backend.sent
        .where((m) => m.hasSetProjectCollapsed())
        .single
        .setProjectCollapsed;
    expect((unfolded.projectId, unfolded.collapsed), ('p2', false));
    expect(_focused(tester, _messageBox), isTrue);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("Needs you's History is a place: 'hist' finds it, and Return "
      'opens Needs you on it, Needs you already open on what waits too', (
    tester,
  ) async {
    final harness = await _show(tester);
    harness.page.value = AppPage.inbox;
    await settle(tester);
    expect(find.text('Nothing is waiting for your answer.'), findsOneWidget);
    expect(find.byType(NeedsYouHistoryList), findsNothing);
    await _keys(tester, [LogicalKeyboardKey.metaLeft], LogicalKeyboardKey.keyK);
    await tester.enterText(_field, 'hist');
    await pumpFrames(tester);
    expect(_rows(tester).first, 'History');
    await tester.testTextInput.receiveAction(TextInputAction.go);
    await settle(tester);
    expect(find.byType(SearchBox), findsNothing);
    expect(find.byType(NeedsYouHistoryList), findsOneWidget);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('↓ chooses the next one, and Return opens it', (tester) async {
    final harness = await _show(tester);
    PlaceSearch.show();
    await pumpFrames(tester);
    await tester.enterText(_field, 'em');
    await pumpFrames(tester);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
    await pumpFrames(tester);
    final chosen = tester
        .widgetList<FoundRow>(find.byType(FoundRow))
        .where((row) => row.selected);
    expect(chosen.single.found.label, 'Emporium');
    expect(find.text('↩ Open'), findsOneWidget);
    await tester.testTextInput.receiveAction(TextInputAction.go);
    await settle(tester);
    final unfolded = harness.backend.sent
        .where((m) => m.hasSetProjectCollapsed())
        .single
        .setProjectCollapsed;
    expect((unfolded.projectId, unfolded.collapsed), ('p2', false));
    expect(harness.backend.sent.where((m) => m.hasSelectAgent()), isEmpty);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('a setting found opens Settings at its row', (tester) async {
    final harness = await _show(tester);
    PlaceSearch.show();
    await pumpFrames(tester);
    await tester.enterText(_field, 'your name');
    await pumpFrames(tester);
    expect(find.text('Settings › Profile'), findsOneWidget);
    await tester.testTextInput.receiveAction(TextInputAction.go);
    await settle(tester);
    expect(harness.backend.settingsSection.value, 'profile#name');
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("on an iPad the keys' hints show only while a keyboard is "
      'attached: the foot, the esc chip and what Return does', (tester) async {
    asIPad();
    addTearDown(() => hardwareKeyboard.value = false);
    await Harness(_workspace()).show(tester, size: const Size(1366, 1024));
    await pumpFrames(tester);
    PlaceSearch.show();
    await pumpFrames(tester);
    await tester.enterText(_field, 'em');
    await pumpFrames(tester);
    Finder inBox(String text) =>
        find.descendant(of: find.byType(SearchBox), matching: find.text(text));
    expect(inBox('move'), findsNothing);
    expect(inBox('esc'), findsNothing);
    expect(inBox('↩ Message'), findsNothing);
    hardwareKeyboard.value = true;
    await tester.pump();
    expect(inBox('move'), findsOneWidget);
    expect(inBox('esc'), findsNWidgets(2));
    expect(inBox('↩ Message'), findsOneWidget);
  });
}
