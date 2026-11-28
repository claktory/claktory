// Requests the person replied on, waiting on their agents' answers: under
// "Replied" at the foot of Needs you, saying whether the agent is at work
// on it, until it answers and the request waits again. A tap goes to it in
// its conversation.
import 'package:factory_app/inbox.dart' show NeedsYouList;
import 'package:factory_app/needs_you_entries.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Entry _ask(int seq, String title, {bool agentAnswered = false}) => Entry(
  seq: Int64(seq),
  timestampMs: Int64(DateTime.now().millisecondsSinceEpoch),
  askPerson: AskPerson(
    id: 'q$seq',
    title: title,
    thread: [
      if (agentAnswered) ...[
        AskThreadMessage(text: 'Only on staging?', atMs: Int64(1000)),
        AskThreadMessage(
          fromAgent: true,
          text: 'Staging first, then the rest.',
          atMs: Int64(2000),
        ),
      ],
    ],
  ),
);

Workspace _workspace({
  List<int> waiting = const [1],
  List<int> replied = const [2],
  bool working = false,
  bool archived = false,
}) => Workspace(
  highlights: true,
  agents: [
    Agent(
      id: 'june',
      name: 'June',
      modelAvailable: true,
      status: working
          ? AgentStatus.AGENT_STATUS_WORKING
          : AgentStatus.AGENT_STATUS_IDLE,
      waitingSeqs: [for (final seq in waiting) Int64(seq)],
      repliedSeqs: [for (final seq in replied) Int64(seq)],
      // Answered on by its agent: its card changed.
      waitingVersions: {for (final seq in waiting) Int64(seq): Int64(seq * 10)}
          .entries,
      projectId: archived ? 'old' : '',
    ),
  ],
  projects: [Project(id: 'old', name: 'Old', archived: true)],
  selectedAgentId: 'june',
);

Future<Harness> _open(WidgetTester tester, Workspace workspace) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  final harness = Harness(workspace);
  harness.backend.entriesById
    ..['june/1'] = _ask(1, 'Ship the migration tonight?')
    ..['june/2'] = _ask(2, 'Turn on the relay rule?');
  await harness.show(tester, size: const Size(393, 852));
  harness.page.value = AppPage.inbox;
  await pumpFrames(tester);
  await tester.pump();
  await pumpFrames(tester);
  return harness;
}

Finder _inList(Finder finder) =>
    find.descendant(of: find.byType(NeedsYouList), matching: finder);

void main() {
  test("replied requests are the agents' replied_seqs, oldest reply first, "
      "archived projects' left out", () {
    final workspace = _workspace(replied: [5, 3]);
    expect(
      [for (final item in repliedNeedsYouItems(workspace)) item.seq],
      [5, 3],
    );
    expect(repliedNeedsYouItems(_workspace(archived: true)), isEmpty);
  });

  testWidgets('a replied request sits under Replied, after what waits, '
      'saying its agent has yet to answer', (tester) async {
    await _open(tester, _workspace());
    expect(_inList(find.text('Replied')), findsOneWidget);
    expect(_inList(find.text("Waiting for June's answer")), findsOneWidget);
    final waiting = tester.getRect(
      _inList(find.text('Ship the migration tonight?')),
    );
    final heading = tester.getRect(_inList(find.text('Replied')));
    final replied = tester.getRect(
      _inList(find.text('Turn on the relay rule?')),
    );
    expect(heading.top, greaterThan(waiting.bottom));
    expect(replied.top, greaterThan(heading.bottom));
  });

  testWidgets('while its agent works, it says the agent is answering', (
    tester,
  ) async {
    await _open(tester, _workspace(working: true));
    expect(_inList(find.text('June is answering…')), findsOneWidget);
    expect(_inList(find.text("Waiting for June's answer")), findsNothing);
  });

  testWidgets('answered on by its agent, it waits again and Replied goes', (
    tester,
  ) async {
    final harness = await _open(tester, _workspace());
    await harness.apply(tester, _workspace(waiting: [1, 2], replied: []));
    await pumpFrames(tester);
    expect(_inList(find.text('Replied')), findsNothing);
    expect(_inList(find.text('Turn on the relay rule?')), findsOneWidget);
    await tester.pump(const Duration(seconds: 2));
  });

  testWidgets('back with its agent\'s answer, its row says "replied" in '
      'place of its time and glows once; opened, it says it no more', (
    tester,
  ) async {
    final handle = tester.ensureSemantics();
    final harness = await _open(tester, _workspace());
    harness.backend.entriesById['june/2'] = _ask(
      2,
      'Turn on the relay rule?',
      agentAnswered: true,
    );
    await harness.apply(tester, _workspace(waiting: [1, 2], replied: []));
    await tester.pump(const Duration(milliseconds: 16));
    expect(
      harness.backend.highlights.glows.map((glow) => glow.key),
      contains(endsWith('june/2')),
    );
    await pumpFrames(tester);
    await tester.pump();
    await pumpFrames(tester);
    expect(find.bySemanticsLabel(RegExp(r'^June · replied\b')), findsOneWidget);

    await tester.tap(_inList(find.text('Turn on the relay rule?')));
    await pumpFrames(tester);
    await tester.tap(find.bySemanticsLabel('Back').last);
    await pumpFrames(tester);
    await tester.pump(const Duration(seconds: 2));
    expect(find.bySemanticsLabel(RegExp(r'^June · replied\b')), findsNothing);
    handle.dispose();
  });

  testWidgets('to VoiceOver, a replied row says it was replied on, what, '
      'and its agent\'s state', (tester) async {
    final handle = tester.ensureSemantics();
    await _open(tester, _workspace(working: true));
    expect(
      find.bySemanticsLabel(
        'Replied. June: Turn on the relay rule? June is answering.',
      ),
      findsOneWidget,
    );
    handle.dispose();
  });

  testWidgets('nothing waiting but a reply: the list shows it, not '
      '"Nothing is waiting"', (tester) async {
    await _open(tester, _workspace(waiting: []));
    expect(_inList(find.text('Replied')), findsOneWidget);
    expect(find.text('Nothing is waiting for your answer.'), findsNothing);
  });

  testWidgets('a tap goes to it in its conversation', (tester) async {
    final harness = await _open(tester, _workspace());
    await tester.tap(_inList(find.text('Turn on the relay rule?')));
    await pumpFrames(tester);
    expect(
      harness.backend.sent
          .where((sent) => sent.hasSelectAgent())
          .map((sent) => sent.selectAgent.agentId),
      contains('june'),
    );
    expect(harness.page.value, isNot(AppPage.inbox));
  });
}
