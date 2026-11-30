// The sidebar's search: what it finds says what its tree row would, and
// opens the same menu, on a Mac, an iPad and a phone's drawer.
import 'package:factory_app/mac_text_field_names.dart' show namedTextFields;
import 'package:factory_app/pipes.dart' show pipeOverLimitLine;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/mobile/drawer_search.dart' show PhoneSearchResults;
import 'package:factory_app/search_box.dart' show PlaceSearch, SearchBox;
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart'
    show kSecondaryMouseButton, PointerDeviceKind;
import 'package:flutter/services.dart' show LogicalKeyboardKey;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Workspace _team() => Workspace(
  projects: [Project(id: 'p1', name: 'Claktory', path: '/w')],
  agents: [
    Agent(id: 'mike', name: 'Mike', projectId: 'p1', modelAvailable: true),
    Agent(
      id: 'speed',
      name: 'Speedwagon',
      role: 'Marketing',
      projectId: 'p1',
      modelAvailable: true,
    ),
  ],
  pipes: [
    Pipe(
      id: 'pipe1',
      name: 'Speedy launch',
      projectId: 'p1',
      state: PipeState.PIPE_STATE_OPEN,
      peer: PipePeer(claktoryName: "Ana's Claktory"),
    ),
  ],
  selectedAgentId: 'mike',
);

/// A row [name] among what the search found: in the phone drawer's search,
/// or in a Mac's Search box.
Finder _found(String name) => find.descendant(
  of: find.byType(SearchBox).evaluate().isEmpty
      ? find.byType(PhoneSearchResults)
      : find.byType(SearchBox),
  matching: find.text(name),
);

Future<Harness> _searchOnMac(WidgetTester tester, String words) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  addTearDown(PlaceSearch.close);
  final harness = Harness(_team());
  await harness.show(tester, size: const Size(1200, 900));
  await settle(tester);
  PlaceSearch.show();
  await pumpFrames(tester);
  await tester.enterText(
    find.descendant(
      of: find.byType(SearchBox),
      matching: find.byType(EditableText),
    ),
    words,
  );
  await pumpFrames(tester);
  return harness;
}

void main() {
  testWidgets('a pipe found whose lead is past its daily limit says so, as '
      'its row in the tree does', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = Harness(
      Workspace(
        projects: [Project(id: 'p1', name: 'Claktory', path: '/w')],
        agents: [
          Agent(
            id: 'mike',
            name: 'Mike',
            projectId: 'p1',
            modelAvailable: true,
          ),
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
          ),
        ],
        selectedAgentId: 'mike',
      ),
    );
    await harness.show(tester, size: const Size(390, 844));
    await settle(tester);
    await tester.tap(find.bySemanticsLabel('Menu'));
    await pumpFrames(tester);
    await tester.enterText(
      find.byWidgetPredicate(
        (widget) =>
            widget is EditableText && widget.focusNode.debugLabel == 'Search',
      ),
      'acme',
    );
    await pumpFrames(tester);
    expect(find.byType(PhoneSearchResults), findsOneWidget);
    expect(
      find.descendant(
        of: find.byType(PhoneSearchResults),
        matching: find.textContaining(pipeOverLimitLine),
      ),
      findsOneWidget,
    );
    expect(find.text('Online'), findsNothing);
  });

  testWidgets('on a Mac an agent found has its menu: a right click offers '
      'Pin and Agent settings…, and Pin pins it', (tester) async {
    final harness = await _searchOnMac(tester, 'speed');
    await tester.tap(
      _found('Speedwagon'),
      buttons: kSecondaryMouseButton,
      kind: PointerDeviceKind.mouse,
    );
    await settle(tester);
    expect(find.text('Pin'), findsOneWidget);
    expect(find.text('Agent settings…'), findsOneWidget);
    await tester.tap(find.text('Pin'));
    await settle(tester);
    expect(harness.last.pinAgent.agentId, 'speed');
    // The keyboard is back in the field: Esc closes Search.
    expect(FocusManager.instance.primaryFocus?.debugLabel, 'Search');
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await settle(tester);
    expect(find.byType(SearchBox), findsNothing);
  });

  testWidgets("Search's field is named Search alone, and has the keyboard; "
      'Close is a button of its own', (tester) async {
    await _searchOnMac(tester, 'speed');
    final fields = namedTextFields(
      tester
          .binding
          .renderViews
          .first
          .owner!
          .semanticsOwner!
          .rootSemanticsNode!,
    );
    final named = {for (final field in fields) field.name: field.focused};
    expect(named['Search'], isTrue);
    expect(named.keys.where((name) => name.contains('Close')), isEmpty);
    expect(find.bySemanticsLabel('Close'), findsOneWidget);
  });

  testWidgets('the found agent chosen opens its menu from Shift-F10', (
    tester,
  ) async {
    await _searchOnMac(tester, 'speed');
    await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.f10);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
    await settle(tester);
    expect(find.text('Agent settings…'), findsOneWidget);
  });

  testWidgets("a pipe found has its own menu, as its row in the tree", (
    tester,
  ) async {
    await _searchOnMac(tester, 'speedy');
    await tester.tap(
      _found('Speedy launch'),
      buttons: kSecondaryMouseButton,
      kind: PointerDeviceKind.mouse,
    );
    await settle(tester);
    expect(find.text('Move to group…'), findsOneWidget);
  });

  testWidgets("in a phone's drawer, a touch and hold on an agent found "
      'opens its menu, with Pin', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = Harness(_team());
    await harness.show(tester, size: const Size(390, 844));
    await settle(tester);
    await tester.tap(find.bySemanticsLabel('Menu'));
    await pumpFrames(tester);
    await tester.enterText(
      find.byWidgetPredicate(
        (widget) =>
            widget is EditableText && widget.focusNode.debugLabel == 'Search',
      ),
      'speed',
    );
    await pumpFrames(tester);
    await tester.longPress(_found('Speedwagon'));
    await settle(tester);
    expect(find.text('Pin'), findsOneWidget);
    await tester.tap(find.text('Pin'));
    await settle(tester);
    expect(harness.last.pinAgent.agentId, 'speed');
  });
}
