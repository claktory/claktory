// A hardware keyboard's Return in an iPhone's Needs you dock sends what's
// typed, as on a Mac's stage: on a card whose words are its answer (one
// with choices, or one that asks for a written answer) it answers; on one
// with Reply it replies; on an empty field it does nothing.
import 'package:factory_app/inbox.dart' show NeedsYouList;
import 'package:factory_app/mobile/needs_you_phone.dart' show phoneThumbDockKey;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Workspace _workspace() => Workspace(
  agents: [
    Agent(
      id: 'june',
      name: 'June',
      modelAvailable: true,
      waitingSeqs: [Int64(12)],
    ),
  ],
);

Entry _question({bool wantsText = false, List<String> choices = const []}) =>
    Entry(
      seq: Int64(12),
      timestampMs: Int64(DateTime.now().millisecondsSinceEpoch),
      askPerson: AskPerson(
        id: 'q12',
        title: 'When do we ship?',
        wantsText: wantsText,
        choices: choices,
        revision: 1,
      ),
    );

/// June's [question] open on an iPhone, [words] typed in its dock, the
/// field keeping the keys.
Future<Harness> _typed(
  WidgetTester tester,
  Entry question, {
  String words = '',
}) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  final harness = Harness(_workspace());
  harness.backend.entriesById['june/12'] = question;
  await harness.show(tester, size: const Size(375, 667));
  harness.page.value = AppPage.inbox;
  await pumpFrames(tester);
  await tester.tap(
    find.descendant(
      of: find.byType(NeedsYouList),
      matching: find.textContaining('When do we ship?'),
    ),
  );
  await pumpFrames(tester);
  // Past the moment a new card takes nothing.
  await tester.pump(const Duration(seconds: 2));
  await pumpFrames(tester);
  final field = find.descendant(
    of: find.byKey(phoneThumbDockKey),
    matching: find.byType(EditableText),
  );
  await tester.showKeyboard(field);
  await tester.enterText(field, words);
  await pumpFrames(tester);
  return harness;
}

List<AnswerAsk> _answers(Harness harness) => [
  for (final message in harness.backend.sent)
    if (message.hasAnswerAsk()) message.answerAsk,
];

void main() {
  // Words alone on a question with choices are its answer sent as a
  // reply, never a choice, as its Answer sends them.
  for (final (kind, question, reply) in [
    ('with choices', _question(choices: ['Friday', 'After QA']), true),
    ('that asks for a written answer', _question(wantsText: true), false),
  ]) {
    testWidgets('a question $kind: Return answers with the words typed, as '
        'Answer does', (tester) async {
      final harness = await _typed(tester, question, words: 'Monday');
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await pumpFrames(tester);
      final answers = _answers(harness);
      expect(answers, hasLength(1));
      expect(answers.single.text, 'Monday');
      expect(answers.single.reply, reply);
      expect(answers.single.choice, isEmpty);
    });

    testWidgets('a question $kind: Return on an empty field sends nothing', (
      tester,
    ) async {
      final harness = await _typed(tester, question, words: '   ');
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await pumpFrames(tester);
      expect(_answers(harness), isEmpty);
    });
  }

  testWidgets('a question with Reply: Return replies, deciding nothing', (
    tester,
  ) async {
    final harness = await _typed(tester, _question(), words: 'Why Friday?');
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await pumpFrames(tester);
    final answers = _answers(harness);
    expect(answers, hasLength(1));
    expect(answers.single.text, 'Why Friday?');
    expect(answers.single.reply, isTrue);
  });
}
