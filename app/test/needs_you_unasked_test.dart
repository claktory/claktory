// Needs you's "Also waiting for you": checklist items that wait on the
// person with no request, folded under the requests on the Needs you page
// (an iPhone's, a narrow iPad's) and under focus mode's queue; uncounted;
// a line opens the item in its agent's checklist.
import 'package:factory_app/focus_mode.dart' show setFocusMode;
import 'package:factory_app/inbox.dart';
import 'package:factory_app/needs_you_unasked.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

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

  testWidgets('on the Needs you page with nothing to answer: folded under '
      '"Nothing is waiting", a click unfolds the items, and one opens in its '
      "agent's checklist", (tester) async {
    final harness = Harness(_workspace());
    await harness.show(tester, home: const NeedsYouList());
    await settle(tester);
    expect(find.text('Nothing is waiting for your answer.'), findsOneWidget);
    expect(find.text('Also waiting for you · 2'), findsOneWidget);
    expect(find.text(unaskedNote), findsOneWidget);
    expect(find.text('Approve the App Store screenshots'), findsNothing);

    await tester.tap(find.text('Also waiting for you · 2'));
    await settle(tester);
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
    await tester.tap(find.text('Also waiting for you · 2'));
    await settle(tester);
    await tester.tap(find.text('Choose the 1.5 launch date'));
    await settle(tester);
    final opened = panelOpened(harness.backend.sent);
    expect((opened.agentId, opened.extensionId), ('bruno', 'checklist'));
    expect(find.text('Also waiting for you · 2'), findsNothing, reason: 'left');
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));
}
