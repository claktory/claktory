// Needs you's "Also waiting for you": checklist items that wait on the
// person with no request, folded under the requests on the Needs you page
// (an iPhone's, a narrow iPad's) and under focus mode's queue; uncounted;
// a line opens the item in its agent's checklist.
import 'package:factory_app/focus_mode.dart' show setFocusMode;
import 'package:factory_app/inbox.dart';
import 'package:factory_app/mobile/drawer.dart'
    show PhoneDrawerHost, PhoneDrawerHostState;
import 'package:factory_app/needs_you_unasked.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/waiting.dart' show NeedsYouMark;
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:factory_app/needs_you_history.dart' show NeedsYouHistoryList;

import 'harness.dart';

final _now = DateTime.now();

Workspace _workspace() => Workspace(
  settings: Settings(userName: 'Matt'),
  agents: [
    Agent(id: 'june', name: 'June', color: 'green'),
    Agent(id: 'bruno', name: 'Bruno', color: 'orange'),
  ],
  unaskedItems: [
    UnaskedItem(
      item: ItemRef(agentId: 'bruno', id: 412),
      text: 'Choose the 1.5 launch date',
      blockedKind: BlockedKind.BLOCKED_KIND_PERSON_DECISION,
      blockedSinceMs: Int64(
        _now.subtract(const Duration(days: 3)).millisecondsSinceEpoch,
      ),
    ),
    UnaskedItem(
      item: ItemRef(agentId: 'june', id: 7),
      text: 'Approve the App Store screenshots',
      blockedKind: BlockedKind.BLOCKED_KIND_PERSON_ACTION,
      blockedSinceMs: Int64(
        _now.subtract(const Duration(hours: 25)).millisecondsSinceEpoch,
      ),
    ),
  ],
);

void main() {
  test('each line says whose item it is and how long it has waited', () {
    final workspace = _workspace();
    expect(
      unaskedLine(workspace, workspace.unaskedItems[1], _now),
      "June's #7 · waiting 1 day",
    );
    expect(
      unaskedLine(workspace, workspace.unaskedItems[0], _now),
      "Bruno's #412 · waiting 3 days",
    );
    expect(
      waitingFor(_now.millisecondsSinceEpoch - 90 * 60000, _now),
      'waiting 1 h',
    );
  });

  test("they don't count in Needs you's number", () {
    expect(needsYouCount(_workspace()), 0);
  });

  testWidgets('on the Needs you page with nothing to answer: under '
      '"Nothing is waiting", unfolded as the only thing there, and one opens '
      "in its agent's checklist", (tester) async {
    final harness = Harness(_workspace());
    await harness.show(tester, home: const NeedsYouList());
    await settle(tester);
    expect(find.text('Nothing is waiting for your answer.'), findsOneWidget);
    expect(find.text('Also waiting for you · 2'), findsOneWidget);
    expect(find.text(unaskedNote), findsOneWidget);
    expect(find.text('Choose the 1.5 launch date'), findsOneWidget);
    expect(find.text("June's #7 · waiting 1 day"), findsOneWidget);
    expect(
      tester.getTopLeft(find.text('Choose the 1.5 launch date')).dy,
      lessThan(
        tester.getTopLeft(find.text('Approve the App Store screenshots')).dy,
      ),
      reason: 'longest waiting first, as Claktory sends them',
    );

    await tester.tap(find.text('Approve the App Store screenshots'));
    await settle(tester);
    final sent = harness.backend.sent;
    expect(
      sent.where((m) => m.hasSelectAgent()).last.selectAgent.agentId,
      'june',
    );
    final opened = panelOpened(sent);
    expect((opened.agentId, opened.extensionId), ('june', 'checklist'));
    expect(harness.backend.highlights.pointedAt.value?.keys, [
      'checklist_item:june#7',
    ]);
  });

  testWidgets('under a request, folded until clicked', (tester) async {
    final harness = Harness(
      _workspace()
        ..remote = RemoteAccess(
          pendingDevices: [PendingDevice(deviceId: 'd1', name: 'Studio')],
        ),
    );
    await harness.show(tester, home: const NeedsYouList());
    await settle(tester);
    expect(find.text('Also waiting for you · 2'), findsOneWidget);
    expect(find.text('Choose the 1.5 launch date'), findsNothing);
    await tester.tap(find.text('Also waiting for you · 2'));
    await settle(tester);
    expect(find.text('Choose the 1.5 launch date'), findsOneWidget);
  });

  for (final platform in [TargetPlatform.macOS, TargetPlatform.android]) {
    testWidgets('with only items no one asked about, the sidebar (on '
        '${platform.name}, a drawer) still has Needs you, with no badge; '
        'with neither, the row stays, quiet, and opens on History', (
      tester,
    ) async {
      debugDefaultTargetPlatformOverride = platform;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = Harness(_workspace());
      final phone = platform == TargetPlatform.android;
      await harness.show(
        tester,
        size: phone ? const Size(390, 844) : const Size(1200, 800),
      );
      await settle(tester);
      if (phone) {
        tester
            .state<PhoneDrawerHostState>(find.byType(PhoneDrawerHost))
            .openDrawer();
        await pumpFrames(tester);
      }
      final row = find.byKey(const ValueKey('needs-you'));
      expect(row, findsOneWidget);
      expect(
        find.descendant(of: row, matching: find.byType(NeedsYouMark)),
        findsNothing,
      );

      await harness.apply(tester, _workspace()..unaskedItems.clear());
      await settle(tester);
      expect(row, findsOneWidget);
      expect(
        find.descendant(of: row, matching: find.byType(NeedsYouMark)),
        findsNothing,
      );
      await tester.tap(row);
      await settle(tester);
      expect(find.byType(NeedsYouHistoryList), findsOneWidget);
    });
  }

  testWidgets('none: no fold', (tester) async {
    final harness = Harness(_workspace()..unaskedItems.clear());
    await harness.show(tester, home: const NeedsYouList());
    await settle(tester);
    expect(find.textContaining('Also waiting for you'), findsNothing);
    expect(find.text('Nothing is waiting for your answer.'), findsOneWidget);
  });

  testWidgets("in focus mode, under the queue; a line leaves focus mode for "
      "the item's checklist", (tester) async {
    final harness = Harness(_workspace());
    await harness.show(tester);
    await settle(tester);
    setFocusMode(harness.backend, true);
    await settle(tester);
    expect(find.text('Also waiting for you · 2'), findsOneWidget);
    await tester.tap(find.text('Choose the 1.5 launch date'));
    await settle(tester);
    final opened = panelOpened(harness.backend.sent);
    expect((opened.agentId, opened.extensionId), ('bruno', 'checklist'));
    expect(find.text('Also waiting for you · 2'), findsNothing, reason: 'left');
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));
}
