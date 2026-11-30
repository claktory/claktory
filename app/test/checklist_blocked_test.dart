// A blocked checklist item says what it waits on. One on you waits under
// Waiting for you, in the signal colour: not asked yet, it says so; asked,
// who asked and how long ago, with Answer, which opens the question. One
// on anything else is under Blocked, with the blocker's few words.
import 'package:factory_app/identity.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'extensions_test.dart' show at, checklistView, now, showWith, workspace;
import 'harness.dart';

ChecklistItem _blocked({
  String on = '',
  String note = '',
  Duration since = Duration.zero,
  bool asked = false,
  Duration askedAgo = Duration.zero,
  String owner = '',
}) => ChecklistItem(
  id: 4,
  text: 'Publish the site',
  status: ChecklistStatus.CHECKLIST_STATUS_BLOCKED,
  created: at(now),
  owner: owner,
  note: note,
  blockedOn: on,
  blockedSinceMs: since == Duration.zero ? Int64(0) : at(now.subtract(since)),
  hasPendingAsk: asked,
  askedMs: askedAgo == Duration.zero ? Int64(0) : at(now.subtract(askedAgo)),
);

Future<Harness> _show(
  WidgetTester tester,
  ChecklistItem item, {
  Workspace? snapshot,
}) async {
  final harness = await showWith(
    tester,
    snapshot ?? workspace(openPanel: 'checklist'),
  );
  final view = checklistView()..checklist.items.add(item);
  harness.backend.extensionView.apply(view);
  await settle(tester);
  return harness;
}

void main() {
  testWidgets("blocked on you, never asked: under Waiting for you, it says "
      "it wasn't asked yet, with no Answer", (tester) async {
    await _show(
      tester,
      _blocked(
        on: 'person',
        since: const Duration(days: 2, hours: 3),
        note: 'Needs the domain picked',
      ),
    );
    final heading = find.text('Waiting for you');
    expect(heading, findsOneWidget);
    expect(
      tester.widget<Text>(heading).style?.color,
      Palette.of(tester.element(heading)).signal,
    );
    final line = find.text("Builder hasn't asked you yet. Open it to reply.");
    expect(line, findsOneWidget);
    expect(find.text('Answer'), findsNothing);
    expect(find.text('Blocked'), findsNothing);
  });

  testWidgets('blocked on you and asked: who asked, how long ago, and Answer '
      'opens it', (tester) async {
    final snapshot = workspace(openPanel: 'checklist');
    snapshot.agents.firstWhere((a) => a.id == 'a2').waitingSeqs.add(Int64(41));
    final harness = await _show(
      tester,
      _blocked(
        on: 'person',
        since: const Duration(days: 1),
        asked: true,
        askedAgo: const Duration(hours: 2, minutes: 5),
        owner: 'a2',
      ),
      snapshot: snapshot,
    );
    expect(find.text('Tester asked you 2 h ago'), findsOneWidget);
    expect(find.textContaining("hasn't asked"), findsNothing);
    await tester.tap(find.text('Answer'));
    await settle(tester);
    expect(harness.last.selectAgent.agentId, 'a2');
    expect(harness.backend.reveal.value?.seq, 41);
  });

  testWidgets('Answer goes to the card asking about it, wherever it is', (
    tester,
  ) async {
    final snapshot = workspace(openPanel: 'checklist');
    // Another card waits first in Tester's conversation; the one about
    // this item is in Builder's.
    snapshot.agents.firstWhere((a) => a.id == 'a2').waitingSeqs.add(Int64(41));
    snapshot.agents.firstWhere((a) => a.id == 'a1')
      ..waitingSeqs.add(Int64(12))
      ..waitingItems.add(
        WaitingItem(
          item: 4,
          text: 'Publish the site',
          kind: BlockedKind.BLOCKED_KIND_PERSON_DECISION,
          hasPendingAsk: true,
          owner: 'a2',
          cardAgentId: 'a1',
          cardSeq: Int64(12),
        ),
      );
    final harness = await _show(
      tester,
      _blocked(on: 'person', asked: true, owner: 'a2'),
      snapshot: snapshot,
    );
    await tester.tap(find.text('Answer'));
    await settle(tester);
    expect(harness.last.selectAgent.agentId, 'a1');
    expect(harness.backend.reveal.value?.seq, 12);
  });

  testWidgets('a request filed with the item, asked by another agent: that '
      "agent's name, and Answer opens its card", (tester) async {
    final item = _blocked(on: 'person')
      ..waitsOnPerson = true
      ..requests.add(
        ItemRequest(
          kind: 'secret',
          id: 'r1',
          asker: 'a3',
          title: 'Cloudflare token',
          askedMs: at(now.subtract(const Duration(minutes: 20))),
          seq: Int64(7),
        ),
      );
    final harness = await _show(tester, item);
    expect(find.text('Writer asked you 20 min ago'), findsOneWidget);
    await tester.tap(find.text('Answer'));
    await settle(tester);
    expect(harness.last.selectAgent.agentId, 'a3');
    expect(harness.backend.reveal.value?.seq, 7);
  });

  testWidgets('blocked on something else: under Blocked, its words', (
    tester,
  ) async {
    await _show(tester, _blocked(on: 'the CI queue'));
    expect(find.text('Blocked'), findsOneWidget);
    expect(find.text('Blocked on the CI queue'), findsOneWidget);
    expect(find.text('Waiting for you'), findsNothing);
  });

  testWidgets('blocked from before: only its note, as before', (tester) async {
    await _show(tester, _blocked(note: 'Waiting on the domain to transfer'));
    expect(find.text('Waiting on the domain to transfer'), findsOneWidget);
    expect(find.textContaining('Blocked on'), findsNothing);
  });
}
