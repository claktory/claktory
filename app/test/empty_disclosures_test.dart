// Rows in a conversation that would open to nothing (a thought with no
// words, a call with no input or output) are plain lines: no chevron,
// nothing to press, no button for a screen reader.
import 'package:factory_app/controls.dart' show Chevron;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/transcript.dart' show EntryView, redactedThought;
import 'package:fixnum/fixnum.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show builder, workspace;
import 'harness.dart';

Entry _thought(int seq, String text) => Entry(
  seq: Int64(seq),
  thinking: Thinking(text: text),
);

Entry _reply(int seq, String text) => Entry(
  seq: Int64(seq),
  assistant: AssistantText(text: text),
);

Entry _user(int seq, String text) => Entry(
  seq: Int64(seq),
  user: UserText(text: text),
);

Entry _call(
  int seq,
  String name, {
  String input = '',
  String output = '',
  ToolCallState state = ToolCallState.TOOL_CALL_STATE_DONE,
}) => Entry(
  seq: Int64(seq),
  toolCall: ToolCall(
    callId: 'c$seq',
    name: name,
    input: input,
    output: output,
    state: state,
  ),
);

Future<Harness> _show(
  WidgetTester tester,
  List<Entry> entries, {
  bool working = false,
}) async {
  final harness = Harness(workspace(agents: [builder(working: working)]));
  harness.backend.transcript.load(Transcript(agentId: 'a1', entries: entries));
  await harness.show(tester);
  await settle(tester);
  return harness;
}

/// The entry at [seq] as it shows.
Finder _entry(int seq) => find.byWidgetPredicate(
  (widget) => widget is EntryView && widget.model.seq == seq,
);

/// [text] in the entry at [seq].
Finder _in(int seq, String text) =>
    find.descendant(of: _entry(seq), matching: find.text(text));

/// The chevrons in the entry at [seq].
Finder _chevrons(int seq) =>
    find.descendant(of: _entry(seq), matching: find.byType(Chevron));

/// Whether a screen reader hears [text] in the entry at [seq] as a button.
bool _button(WidgetTester tester, int seq, String text) => tester
    .getSemantics(_in(seq, text))
    .getSemanticsData()
    .flagsCollection
    .isButton;

void main() {
  for (final (kind, text) in [
    ('no words', ''),
    ('only whitespace', '  \n '),
    ('redacted', redactedThought),
  ]) {
    testWidgets('a thought with $kind is a plain line: no chevron, no '
        'button, a tap opens nothing', (tester) async {
      final semantics = tester.ensureSemantics();
      await _show(tester, [
        _user(1, 'Fix it'),
        _thought(2, text),
        _reply(3, 'Done.'),
        _thought(4, 'Look at the lockfile'),
      ]);
      expect(_in(2, 'Thought'), findsOneWidget);
      expect(_chevrons(2), findsNothing);
      expect(_button(tester, 2, 'Thought'), isFalse);
      // One with words keeps its chevron and opens.
      expect(_chevrons(4), findsOneWidget);
      expect(_button(tester, 4, 'Thought'), isTrue);

      await tester.tap(_in(2, 'Thought'));
      await settle(tester);
      expect(find.text(redactedThought), findsNothing);
      expect(_chevrons(2), findsNothing);
      await tester.tap(_in(4, 'Thought'));
      await settle(tester);
      expect(find.text('Look at the lockfile'), findsOneWidget);
      semantics.dispose();
    });
  }

  testWidgets('a run of thoughts with no words is a plain line with its '
      'count; a run with some opens, only its thoughts with words keeping '
      'a chevron', (tester) async {
    final semantics = tester.ensureSemantics();
    await _show(tester, [
      _user(1, 'Fix it'),
      _thought(2, ''),
      _thought(3, ' '),
      _thought(4, redactedThought),
      _reply(5, 'Checking.'),
      _thought(6, ''),
      _thought(7, 'Whether the lockfile changed'),
      _thought(8, ''),
      _reply(9, 'Done.'),
    ]);
    expect(find.text('Thought 3 times'), findsNWidgets(2));
    expect(_chevrons(2), findsNothing);
    expect(_button(tester, 2, 'Thought 3 times'), isFalse);
    expect(find.bySemanticsLabel('Thought 3 times'), findsOneWidget);
    await tester.tap(_in(2, 'Thought 3 times'));
    await settle(tester);
    expect(find.text('Thought'), findsNothing);

    expect(_chevrons(6), findsOneWidget);
    await tester.tap(_in(6, 'Thought 3 times'));
    await settle(tester);
    expect(find.text('Thought'), findsNWidgets(3));
    // The run's own chevron, then one for the thought with words only.
    expect(_chevrons(6), findsOneWidget);
    expect(_chevrons(7), findsOneWidget);
    expect(_chevrons(8), findsNothing);
    semantics.dispose();
  });

  testWidgets('a thought under way opens while it may yet say something; '
      'ended with no words, it is a plain line', (tester) async {
    final semantics = tester.ensureSemantics();
    final harness = await _show(tester, [
      _user(1, 'Fix it'),
      _thought(2, ''),
    ], working: true);
    expect(find.text('Thinking…'), findsOneWidget);
    expect(_button(tester, 2, 'Thinking…'), isTrue);

    harness.backend.transcript.update(
      EntryUpdate(agentId: 'a1', entry: _reply(3, 'Found it.')),
    );
    await settle(tester);
    expect(_in(2, 'Thought'), findsOneWidget);
    expect(_chevrons(2), findsNothing);
    expect(_button(tester, 2, 'Thought'), isFalse);
    semantics.dispose();
  });

  testWidgets('a finished call with no input and no output has no chevron; '
      'one running, and one with input or output, keep it', (tester) async {
    await _show(tester, [
      _user(1, 'Tidy up'),
      _call(2, 'tidy_up'),
      _call(3, 'tidy_room', input: '{}'),
      _call(4, 'sweep', state: ToolCallState.TOOL_CALL_STATE_RUNNING),
      _call(5, 'mop', input: '{"floor": "kitchen"}'),
      _call(6, 'dust', output: 'Done'),
    ]);
    expect(_chevrons(2), findsNothing);
    expect(_chevrons(3), findsNothing);
    await tester.tap(find.text('tidy_up'));
    await settle(tester);
    expect(find.text('No output'), findsNothing);
    for (final seq in [4, 5, 6]) {
      expect(_chevrons(seq), findsOneWidget, reason: '$seq');
    }
  });
}
