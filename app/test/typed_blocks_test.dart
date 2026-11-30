// Typed blocks: a blocked item says what kind of thing it waits on (the
// person's decision or action, another item or agent, something outside
// with when it's tried again); ongoing work set aside is Parked, apart from
// Blocked, with when it resumes. An item waiting on the person shows in
// Needs you only as a card asking about it, with the item above the card;
// with no card it's the agent's state, in its checklist alone (Matt's
// ruling).
import 'package:factory_app/checklist.dart' show statusLabel, waitingWords;
import 'package:factory_app/inbox.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'extensions_test.dart' show at, checklistView, now, workspace;
import 'harness.dart';

final _ws = workspace();

String _words(
  BlockedKind kind, {
  String on = '',
  String ref = '',
  Duration since = Duration.zero,
  DateTime? retry,
  DateTime? reask,
  bool dismissed = false,
  bool asked = false,
}) => waitingWords(
  kind: kind,
  blockedOn: on,
  ref: ref,
  sinceMs: since == Duration.zero
      ? 0
      : now.subtract(since).millisecondsSinceEpoch,
  retryAtMs: retry?.millisecondsSinceEpoch ?? 0,
  reaskAtMs: reask?.millisecondsSinceEpoch ?? 0,
  dismissedMs: dismissed
      ? now.subtract(const Duration(hours: 1)).millisecondsSinceEpoch
      : 0,
  hasPendingAsk: asked,
  agentId: 'a1',
  checklistAgentId: 'a1',
  workspace: _ws,
  now: now,
).text;

String _clock(DateTime time) =>
    '${time.hour.toString().padLeft(2, '0')}:'
    '${time.minute.toString().padLeft(2, '0')}';

final _tonight = DateTime(now.year, now.month, now.day, 23, 59);

void main() {
  test('what each kind of wait says', () {
    const decision = BlockedKind.BLOCKED_KIND_PERSON_DECISION;
    // No card asks: the agent's state, not a task for the person.
    expect(
      _words(decision, since: const Duration(days: 2, hours: 1)),
      'Waiting for Builder to ask you',
    );
    expect(
      _words(BlockedKind.BLOCKED_KIND_PERSON_ACTION),
      'Waiting for Builder to ask you',
    );
    // A card asks: what it waits for, and See question.
    expect(_words(decision, asked: true), 'Waiting for your decision');
    expect(
      _words(BlockedKind.BLOCKED_KIND_PERSON_ACTION, asked: true),
      'Waiting for you to act',
    );
    final later = DateTime(now.year, now.month, now.day, 23, 59);
    expect(
      _words(decision, dismissed: true, reask: later),
      'You left it to Builder · it may ask again at ${_clock(later)}',
    );
    expect(
      _words(decision, dismissed: true),
      // No cap on re-asking; with no time set, it's left to the agent.
      'You left it to Builder',
    );
    expect(
      _words(
        BlockedKind.BLOCKED_KIND_ITEM,
        ref: 'a2#12',
        on: 'Fix the scrollbar in the long checklist panel',
      ),
      'Waiting for Tester: Fix the scrollbar in the long…',
    );
    expect(
      _words(BlockedKind.BLOCKED_KIND_ITEM, ref: 'a1#3', on: 'Someday'),
      'Waiting for: Someday',
    );
    expect(
      _words(BlockedKind.BLOCKED_KIND_AGENT, ref: 'a2'),
      'Waiting for Tester',
    );
    expect(
      _words(
        BlockedKind.BLOCKED_KIND_EXTERNAL,
        on: 'the CI queue',
        retry: later,
      ),
      'Waiting for the CI queue · checks again at ${_clock(later)}',
    );
    // From before kinds: as before.
    expect(
      _words(BlockedKind.BLOCKED_KIND_UNSPECIFIED, on: 'the CI queue'),
      'Blocked on the CI queue',
    );
    expect(
      _words(BlockedKind.BLOCKED_KIND_UNSPECIFIED, on: 'person'),
      'Waiting for Builder to ask you',
    );
  });

  testWidgets('the panel: a typed wait under its item, parked work folded '
      'last, those with a date first', (tester) async {
    // Tall enough for every item.
    final harness = Harness(workspace(openPanel: 'checklist'));
    await harness.show(tester, size: const Size(1200, 1600));
    await settle(tester);
    final view = checklistView()
      ..checklist.items.addAll([
        ChecklistItem(
          id: 4,
          text: 'Pick the region',
          status: ChecklistStatus.CHECKLIST_STATUS_BLOCKED,
          created: at(now),
          blockedOn: 'person',
          blockedKind: BlockedKind.BLOCKED_KIND_PERSON_DECISION,
          blockedSinceMs: at(now.subtract(const Duration(days: 2, hours: 1))),
        ),
        ChecklistItem(
          id: 5,
          text: 'Ship the build',
          status: ChecklistStatus.CHECKLIST_STATUS_BLOCKED,
          created: at(now),
          blockedOn: 'Usage circles',
          blockedKind: BlockedKind.BLOCKED_KIND_ITEM,
          blockedRef: 'a2#2',
        ),
        ChecklistItem(
          id: 6,
          text: 'Weekly cleanup',
          status: ChecklistStatus.CHECKLIST_STATUS_PARKED,
          created: at(now.subtract(const Duration(days: 3))),
          note: 'Every Friday',
        ),
        ChecklistItem(
          id: 7,
          text: 'Rerun the benchmark',
          status: ChecklistStatus.CHECKLIST_STATUS_PARKED,
          created: at(now.subtract(const Duration(days: 3))),
          retryAtMs: at(_tonight),
        ),
      ]);
    harness.backend.extensionView.apply(view);
    await settle(tester);

    // On you: under Waiting for you, not asked yet.
    expect(
      find.text("Builder hasn't asked you yet. Open it to reply."),
      findsOneWidget,
    );
    final wait = find.text('Waiting for Tester: Usage circles');
    expect(wait, findsOneWidget);
    expect(
      tester.getTopLeft(find.text('Blocked')).dy,
      lessThan(tester.getTopLeft(wait).dy),
    );
    // Parked: folded after what's open, counted with those with a date.
    expect(find.text('Weekly cleanup'), findsNothing);
    expect(find.text('2 · 1 with a date'), findsOneWidget);
    await tester.tap(find.text('Parked'));
    await settle(tester);
    expect(
      tester.getTopLeft(find.text('Weekly cleanup')).dy,
      greaterThan(tester.getTopLeft(find.text('Someday')).dy),
    );
    // The one with a date first, saying when it goes back to open; the
    // other with its note.
    expect(
      tester.getTopLeft(find.text('Rerun the benchmark')).dy,
      lessThan(tester.getTopLeft(find.text('Weekly cleanup')).dy),
    );
    expect(find.text('Resumes at ${_clock(_tonight)}'), findsOneWidget);
    expect(find.text('Every Friday'), findsOneWidget);
    expect(statusLabel(ChecklistStatus.CHECKLIST_STATUS_PARKED), 'Parked');
  });

  group('Needs you', () {
    /// Item #7 on Tester's checklist, waiting on the person; with
    /// [cards], the cards asking about it, as (conversation, seq).
    Workspace waiting({
      List<(String, int)> cards = const [],
      bool dismissed = false,
    }) {
      final snapshot = workspace();
      final tester = snapshot.agents.firstWhere((agent) => agent.id == 'a2');
      WaitingItem item({String cardAgentId = '', int cardSeq = 0}) =>
          WaitingItem(
            item: 7,
            text: 'Pick the bucket region',
            kind: BlockedKind.BLOCKED_KIND_PERSON_DECISION,
            sinceMs: at(now.subtract(const Duration(days: 2))),
            hasPendingAsk: cardSeq != 0,
            dismissedMs: dismissed
                ? at(now.subtract(const Duration(hours: 1)))
                : null,
            cardAgentId: cardAgentId == 'a2' ? '' : cardAgentId,
            cardSeq: Int64(cardSeq),
          );
      if (cards.isEmpty) tester.waitingItems.add(item());
      for (final (agentId, seq) in cards) {
        tester.waitingItems.add(item(cardAgentId: agentId, cardSeq: seq));
        snapshot.agents
            .firstWhere((agent) => agent.id == agentId)
            .waitingSeqs
            .add(Int64(seq));
      }
      return snapshot;
    }

    Entry ask(int seq, String title) => Entry(
      seq: Int64(seq),
      timestampMs: at(now.subtract(const Duration(hours: 1))),
      askPerson: AskPerson(id: 'ask$seq', title: title, wantsText: true),
    );

    test('an item with no card asking is not in it, nor in its count', () {
      expect(needsYouItems(waiting()), isEmpty);
      expect(needsYouCount(waiting()), 0);
      expect(needsYouCount(waiting(dismissed: true)), 0);
    });

    test('an item counts as its cards, each one on its own', () {
      expect(needsYouCount(waiting(cards: [('a2', 41)])), 1);
      final two = waiting(cards: [('a2', 41), ('a2', 43)]);
      expect(needsYouCount(two), 2);
      expect(needsYouItems(two).map((item) => item.key), [
        'agent:a2/41',
        'agent:a2/43',
      ]);
    });

    testWidgets('the card, with its item above it and Show in checklist', (
      tester,
    ) async {
      final harness = Harness(waiting(cards: [('a2', 41)]));
      harness.backend.entriesById['a2/41'] = ask(41, 'Which region?');
      await harness.show(tester);
      await settle(tester);
      harness.page.value = AppPage.inbox;
      await settle(tester);
      await settle(tester);

      await tester.tap(find.text('Which region?').first);
      await pumpFrames(tester);
      final about = find.text(
        'On its checklist: Pick the bucket region',
        findRichText: true,
      );
      expect(about, findsOneWidget);
      // No row of its own for the item.
      expect(find.textContaining('Waiting for your decision'), findsNothing);

      await tester.tap(find.text('Show in checklist'));
      await settle(tester);
      expect(
        harness.backend.sent.any((m) => m.selectAgent.agentId == 'a2'),
        isTrue,
      );
      final open = panelOpened(harness.backend.sent);
      expect(open.agentId, 'a2');
      expect(open.extensionId, 'checklist');
    });

    testWidgets("a card in another agent's conversation names whose "
        'checklist', (tester) async {
      final harness = Harness(waiting(cards: [('a1', 9)]));
      harness.backend.entriesById['a1/9'] = ask(9, 'Which region?');
      await harness.show(tester);
      await settle(tester);
      harness.page.value = AppPage.inbox;
      await settle(tester);
      await settle(tester);
      await tester.tap(find.text('Which region?').first);
      await pumpFrames(tester);
      expect(
        find.text(
          "On Tester's checklist: Pick the bucket region",
          findRichText: true,
        ),
        findsOneWidget,
      );
    });
  });

  testWidgets('Show in checklist: the checklist unfolds the folded group the '
      'item is in and scrolls to it', (tester) async {
    final harness = Harness(workspace(openPanel: 'checklist'));
    await harness.show(tester, size: const Size(1200, 700));
    await settle(tester);
    ExtensionView long() => checklistView()
      ..checklist.items.addAll([
        ChecklistItem(
          id: 50,
          text: 'Pick the launch date',
          status: ChecklistStatus.CHECKLIST_STATUS_PARKED,
          created: at(now.subtract(const Duration(days: 2))),
        ),
        for (var i = 0; i < 40; i++)
          ChecklistItem(
            id: 100 + i,
            text: 'Step $i',
            status: ChecklistStatus.CHECKLIST_STATUS_OPEN,
            created: at(DateTime(now.year, now.month, now.day, 1, i)),
          ),
      ]);
    bool inView(Finder finder) {
      if (finder.evaluate().isEmpty) return false;
      final y = tester.getCenter(finder).dy;
      return y > 0 && y < 700;
    }

    // Left alone, it opens at the top, Parked folded.
    harness.backend.extensionView.apply(long());
    await pumpFrames(tester);
    expect(inView(find.text('Step 0')), isTrue);
    expect(find.text('Pick the launch date'), findsNothing);

    // Pointed at before the checklist comes, as Needs you does.
    harness.backend.extensionView.apply(checklistView(agentId: 'a2'));
    await settle(tester);
    harness.backend.highlights.pointedAt.value = (
      keys: ['checklist_item:a1#50'],
      at: DateTime.now(),
    );
    harness.backend.extensionView.apply(long());
    await pumpFrames(tester);
    expect(inView(find.text('Pick the launch date')), isTrue);
    // And it stays there as the list changes.
    harness.backend.extensionView.apply(long());
    await pumpFrames(tester);
    expect(inView(find.text('Pick the launch date')), isTrue);
  });
}
