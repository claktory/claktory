// Undo after a misclick: an answer its Claktory holds for a few seconds
// (SetAnswerHold, AnswerHeld) is listed until it goes and can be taken back
// (UndoAnswer); focus mode's receipt offers Undo (⌘Z) until then, and Undo
// brings the request back on the stage with the words that went with it.
import 'package:factory_app/backend.dart';
import 'package:factory_app/card_answer.dart' show CardDrafts, cardKey;
import 'package:factory_app/held_answers.dart' show AnswerHolds;
import 'package:factory_app/needs_you_focus.dart' show FocusStage;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

AnswerHeld _held(String id) => AnswerHeld(
  id: id,
  deliverAtMs: Int64(
    DateTime.now().add(const Duration(seconds: 6)).millisecondsSinceEpoch,
  ),
);

Workspace _workspace({bool waiting = true, List<HeldAnswer> held = const []}) =>
    Workspace(
      agents: [
        Agent(
          id: 'june',
          name: 'June',
          color: 'violet',
          modelAvailable: true,
          waitingSeqs: [if (waiting) Int64(12)],
        ),
      ],
      heldAnswers: held,
    );

Entry _question() => Entry(
  seq: Int64(12),
  timestampMs: Int64(DateTime.now().millisecondsSinceEpoch),
  askPerson: AskPerson(id: 'q12', title: 'Order the banners?'),
);

void main() {
  testWidgets("every Claktory holds this device's answers for Undo: 6 s, "
      '30 s while a screen reader is on, said again as it turns on or off', (
    tester,
  ) async {
    final one = RecordingBackend();
    final two = RecordingBackend();
    Future<void> show({required bool screenReader}) => tester.pumpWidget(
      MediaQuery(
        data: MediaQueryData(accessibleNavigation: screenReader),
        child: AnswerHolds(backends: [one, two], child: const SizedBox()),
      ),
    );
    List<int> holds(RecordingBackend backend) => [
      for (final message in backend.sent)
        if (message.hasSetAnswerHold()) message.setAnswerHold.holdMs,
    ];
    await show(screenReader: false);
    expect(holds(one), [6000]);
    expect(holds(two), [6000]);
    await show(screenReader: false);
    expect(holds(one), [6000]);
    await show(screenReader: true);
    expect(holds(one), [6000, 30000]);
    expect(holds(two), [6000, 30000]);
    await show(screenReader: false);
    expect(holds(one), [6000, 30000, 6000]);
  });

  testWidgets('a held answer is listed until it goes, never longer than '
      'the hold asked for; SetAnswerHold says how long', (tester) async {
    final backend = RecordingBackend();
    backend.setAnswerHold(const Duration(seconds: 6));
    expect(backend.sent.last.setAnswerHold.holdMs, 6000);
    backend.heldAs = (message) => message.hasAnswerAsk()
        ? AnswerHeld(
            id: 'h1',
            // A Claktory whose clock runs a minute ahead.
            deliverAtMs: Int64(
              DateTime.now()
                  .add(const Duration(minutes: 1))
                  .millisecondsSinceEpoch,
            ),
          )
        : null;
    await backend.answerAsk('june', 12);
    expect(backend.heldHere.value.single.id, 'h1');
    expect(backend.heldHere.value.single.request.answerAsk.seq.toInt(), 12);
    await tester.pump(const Duration(seconds: 5));
    expect(backend.heldHere.value, hasLength(1));
    await tester.pump(const Duration(seconds: 2));
    expect(backend.heldHere.value, isEmpty);
  });

  testWidgets('Undo takes a held answer back; too late, it says it went', (
    tester,
  ) async {
    final backend = RecordingBackend();
    var n = 0;
    backend.heldAs = (message) =>
        message.hasAnswerAsk() ? _held('h${++n}') : null;
    await backend.answerAsk('june', 12);
    await backend.answerAsk('june', 13);
    await backend.undoAnswer('h1');
    expect(backend.sent.last.undoAnswer.id, 'h1');
    expect([for (final held in backend.heldHere.value) held.id], ['h2']);

    backend.undoRefused = (ErrorCode.ERROR_CODE_ALREADY_SENT, 'Already sent');
    await expectLater(backend.undoAnswer('h2'), throwsA(isA<AlreadySent>()));
    expect(backend.heldHere.value, isEmpty);
  });

  group('focus mode', () {
    Future<Harness> answered(WidgetTester tester) async {
      final harness = Harness(_workspace());
      harness.backend.entriesById['june/12'] = _question();
      // The request still listed as waiting while its answer is held in
      // held_answers, which every device hides it by all the same; the hold
      // is said in the answer's reply, after.
      harness.backend
        ..heldAs = ((message) => message.hasAnswerAsk() ? _held('h1') : null)
        ..onSend = (message) {
          if (message.hasAnswerAsk()) {
            harness.backend.workspace.apply(
              _workspace(
                held: [
                  HeldAnswer(
                    id: 'h1',
                    request: 'AnswerAsk',
                    agentId: 'june',
                    seq: Int64(12),
                  ),
                ],
              ),
            );
          }
          if (message.hasUndoAnswer()) {
            harness.backend.workspace.apply(_workspace());
          }
        };
      await harness.show(tester, size: const Size(1440, 900));
      await settle(tester);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyN);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await settle(tester);
      await tester.pump(const Duration(seconds: 1));
      final field = find
          .descendant(
            of: find.byType(FocusStage),
            matching: find.byType(EditableText),
          )
          .last;
      await tester.enterText(field, 'Only the red ones.');
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await settle(tester);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await settle(tester);
      return harness;
    }

    testWidgets('the receipt of a held answer offers Undo until it goes', (
      tester,
    ) async {
      final harness = await answered(tester);
      expect(
        harness.backend.sent.lastWhere((m) => m.hasAnswerAsk()).answerAsk.text,
        'Only the red ones.',
      );
      expect(find.text('Approved · June'), findsOneWidget);
      expect(find.text('Undo'), findsOneWidget);
      await tester.pump(const Duration(seconds: 3));
      expect(find.text('Undo'), findsOneWidget);
      await tester.pump(const Duration(seconds: 4));
      await settle(tester);
      expect(find.text('Undo'), findsNothing);
      expect(find.text('Approved · June'), findsNothing);
    });

    testWidgets('⌘Z takes it back: the request is on the stage again, with '
        'the words that went with it', (tester) async {
      final harness = await answered(tester);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyZ);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await settle(tester);
      expect(
        harness.backend.sent.lastWhere((m) => m.hasUndoAnswer()).undoAnswer.id,
        'h1',
      );
      await tester.pump(const Duration(milliseconds: 500));
      expect(find.text('Undo'), findsNothing);
      expect(
        find.descendant(
          of: find.byType(FocusStage),
          matching: find.text('Order the banners?'),
        ),
        findsWidgets,
      );
      expect(
        CardDrafts.of(harness.backend).field(cardKey('june', 'q12')).text,
        'Only the red ones.',
      );
    });

    testWidgets('Undo too late says the answer went', (tester) async {
      final harness = await answered(tester);
      harness.backend.undoRefused = (
        ErrorCode.ERROR_CODE_ALREADY_SENT,
        'Already sent',
      );
      await tester.tap(find.text('Undo'));
      await settle(tester);
      expect(find.text('Already sent'), findsOneWidget);
      await tester.pump(const Duration(seconds: 7));
      await settle(tester);
    });
  });
}
