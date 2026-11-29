// A question whose answer is one of a few options (AskPerson.choices):
// each a button that answers it at once, what's typed going with it as the
// comment; words alone its Answer, sent as a reply; in focus mode the digits
// pick one; once answered, the card and its receipt say which.
import 'package:factory_app/ask_card.dart';
import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/needs_you_focus.dart' show FocusStage;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

const _choices = ['Ship on Friday', 'Wait for QA'];

Workspace _workspace() => Workspace(
  agents: [
    Agent(
      id: 'june',
      name: 'June',
      color: 'violet',
      modelAvailable: true,
      waitingSeqs: [Int64(12)],
    ),
  ],
  selectedAgentId: 'june',
);

Entry _question({String choice = '', String answer = ''}) => Entry(
  seq: Int64(12),
  timestampMs: Int64(DateTime.now().millisecondsSinceEpoch),
  askPerson: AskPerson(
    id: 'q12',
    title: 'When do we ship?',
    body: 'QA is halfway through the phone checks.',
    choices: _choices,
    choice: choice,
    answer: answer,
    state: choice.isEmpty
        ? AskPersonState.ASK_PERSON_STATE_PENDING
        : AskPersonState.ASK_PERSON_STATE_ANSWERED,
  ),
);

Future<Harness> _card(WidgetTester tester) async {
  final harness = Harness(_workspace());
  harness.backend.transcript.load(
    Transcript(agentId: 'june', entries: [_question()]),
  );
  await harness.show(tester);
  await settle(tester);
  return harness;
}

final _card$ = find.byType(AskPersonCard);
final _field = find.descendant(of: _card$, matching: find.byType(EditableText));
Finder _inCard(String text) =>
    find.descendant(of: _card$, matching: find.text(text));

AnswerAsk _sent(Harness harness) =>
    harness.backend.sent.lastWhere((m) => m.hasAnswerAsk()).answerAsk;

void main() {
  testWidgets('each choice is a button, in its agent\'s order, above the '
      'field; no Approve; one tap answers with it, what\'s typed going as '
      'its comment', (tester) async {
    final harness = await _card(tester);
    expect(_inCard('Ship on Friday'), findsOneWidget);
    expect(_inCard('Wait for QA'), findsOneWidget);
    expect(_inCard('Approve'), findsNothing);
    expect(_inCard('Reply'), findsNothing);
    expect(_inCard('Or write your own answer'), findsOneWidget);
    final first = tester.getRect(_inCard('Ship on Friday'));
    final second = tester.getRect(_inCard('Wait for QA'));
    final field = tester.getRect(_field);
    expect(first.top, lessThan(second.top));
    expect(second.bottom, lessThan(field.top));

    await tester.enterText(_field, 'The phone checks matter most.');
    await settle(tester);
    expect(
      _inCard(
        'Your words go with the choice you pick. Answer sends them on '
        'their own.',
      ),
      findsOneWidget,
    );
    await tester.tap(_inCard('Wait for QA'));
    await settle(tester);
    final sent = _sent(harness);
    expect(sent.seq.toInt(), 12);
    expect(sent.choice, 'Wait for QA');
    expect(sent.text, 'The phone checks matter most.');
    expect(sent.dismiss, isFalse);
    expect(sent.reply, isFalse);
  });

  testWidgets('words alone are its Answer: off until there are some, then '
      'sent as a reply with no choice; Return too', (tester) async {
    final harness = await _card(tester);
    Button answer() => tester.widget<Button>(
      find.descendant(
        of: _card$,
        matching: find.widgetWithText(Button, 'Answer'),
      ),
    );
    expect(answer().onPressed, isNull);
    await tester.enterText(_field, 'Ship on Monday instead.');
    await settle(tester);
    expect(answer().onPressed, isNotNull);
    await tester.tap(_inCard('Answer'));
    await settle(tester);
    var sent = _sent(harness);
    expect(sent.reply, isTrue);
    expect(sent.choice, isEmpty);
    expect(sent.text, 'Ship on Monday instead.');

    final before = harness.backend.sent.length;
    await tester.showKeyboard(_field);
    await tester.enterText(_field, 'Or next week.');
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await settle(tester);
    expect(harness.backend.sent.length, greaterThan(before));
    sent = _sent(harness);
    expect(sent.reply, isTrue);
    expect(sent.choice, isEmpty);
    expect(sent.text, 'Or next week.');
  });

  testWidgets('a screen reader reads each choice as a button: which of how '
      'many, and that it answers at once', (tester) async {
    final semantics = tester.ensureSemantics();
    await _card(tester);
    expect(
      tester.getSemantics(_inCard('Wait for QA')),
      matchesSemantics(
        label: 'Wait for QA, choice 2 of 2',
        hint: 'Answers June at once.',
        isButton: true,
        hasEnabledState: true,
        isEnabled: true,
        isFocusable: true,
        hasTapAction: true,
        hasFocusAction: true,
      ),
    );
    semantics.dispose();
  });

  test('answered, it says which, and whether words went with it', () {
    final ask = _question(choice: 'Wait for QA').askPerson;
    expect(askOutcome(ask, agent: 'June'), 'Answered · “Wait for QA”');
    expect(
      askOutcome(
        _question(choice: 'Wait for QA', answer: 'Phone first.').askPerson,
        agent: 'June',
        short: true,
      ),
      'Answered · “Wait for QA” · with a note',
    );
  });

  testWidgets('in focus mode a digit answers with that choice, what\'s '
      'typed as its comment; not while the field has the keys', (tester) async {
    final harness = Harness(_workspace()..selectedAgentId = '');
    harness.backend.entriesById['june/12'] = _question();
    await harness.show(tester, size: const Size(1440, 900));
    await settle(tester);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyN);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
    await settle(tester);
    await tester.pump(const Duration(seconds: 1));
    final stage = find.byType(FocusStage);
    expect(
      find.descendant(of: stage, matching: find.text('Wait for QA')),
      findsOneWidget,
    );

    // While the field has the keys, a digit is the field's.
    final field = find
        .descendant(of: stage, matching: find.byType(EditableText))
        .last;
    await tester.tap(field);
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.digit2);
    await settle(tester);
    expect(harness.backend.sent.where((m) => m.hasAnswerAsk()), isEmpty);
    await tester.enterText(field, 'Phone first.');
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await settle(tester);

    await tester.sendKeyEvent(LogicalKeyboardKey.digit2);
    await settle(tester);
    final sent = _sent(harness);
    expect(sent.choice, 'Wait for QA');
    expect(sent.text, 'Phone first.');
  });
}
