// Undo in the Needs you list (the page, and a Mac's drop-down): a request
// answered here whose answer its Claktory holds folds to how it ended, with
// Undo, until the answer goes; Undo brings it back open with the words that
// went with it, and too late it says the answer went.
import 'package:factory_app/card_answer.dart' show CardDrafts, cardKey;
import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/inbox.dart' show NeedsYouList;
import 'package:factory_app/name_role_line.dart' show NameRoleLine;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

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

Finder _inList(Finder finder) =>
    find.descendant(of: find.byType(NeedsYouList), matching: finder);

/// June's question opened in the list and approved with words, its answer
/// held for 6 seconds: the request stops waiting on every device as it's
/// held, and its hold is said in the answer's reply, after.
Future<Harness> _answered(WidgetTester tester) async {
  final harness = Harness(_workspace());
  harness.backend.entriesById['june/12'] = _question();
  harness.backend
    ..heldAs = ((message) => message.hasAnswerAsk()
        ? AnswerHeld(
            id: 'h1',
            deliverAtMs: Int64(
              DateTime.now()
                  .add(const Duration(seconds: 6))
                  .millisecondsSinceEpoch,
            ),
          )
        : null)
    ..onSend = (message) {
      if (message.hasAnswerAsk()) {
        harness.backend.workspace.apply(
          _workspace(
            waiting: false,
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
  await harness.show(tester, size: const Size(1200, 900));
  await settle(tester);
  harness.page.value = AppPage.inbox;
  await settle(tester);
  await tester.tap(
    _inList(
      find.byWidgetPredicate((w) => w is NameRoleLine && w.name == 'June'),
    ),
  );
  await settle(tester);
  await tester.enterText(
    _inList(find.byType(EditableText)).last,
    'Only the red ones.',
  );
  await settle(tester);
  final approve = _inList(
    find.byWidgetPredicate((w) => w is Button && w.label == 'Approve'),
  );
  await tester.ensureVisible(approve);
  await settle(tester);
  await tester.tap(approve);
  await settle(tester);
  return harness;
}

void main() {
  testWidgets('held, the row folds to how it ended with Undo, until the '
      'answer goes', (tester) async {
    final harness = await _answered(tester);
    expect(
      harness.backend.sent.lastWhere((m) => m.hasAnswerAsk()).answerAsk.text,
      'Only the red ones.',
    );
    expect(_inList(find.text('Undo')), findsOneWidget);
    // Folded: the card's field is gone, its words in the row.
    expect(_inList(find.byType(EditableText)), findsNothing);
    expect(
      _inList(find.textContaining('Approved', findRichText: true)),
      findsOneWidget,
    );
    await tester.pump(const Duration(seconds: 3));
    expect(_inList(find.text('Undo')), findsOneWidget);
    await tester.pump(const Duration(seconds: 4));
    await settle(tester);
    expect(_inList(find.text('Undo')), findsNothing);
  });

  testWidgets('Undo takes it back: open again, waiting, with the words '
      'that went with it', (tester) async {
    final harness = await _answered(tester);
    // Cleared as it went, as a sent card's field is.
    CardDrafts.of(harness.backend).field(cardKey('june', 'q12')).clear();
    await tester.tap(_inList(find.text('Undo')));
    await settle(tester);
    expect(
      harness.backend.sent.lastWhere((m) => m.hasUndoAnswer()).undoAnswer.id,
      'h1',
    );
    expect(_inList(find.text('Undo')), findsNothing);
    expect(
      _inList(
        find.byWidgetPredicate((w) => w is Button && w.label == 'Approve'),
      ),
      findsOneWidget,
    );
    expect(
      CardDrafts.of(harness.backend).field(cardKey('june', 'q12')).text,
      'Only the red ones.',
    );
    await tester.pump(const Duration(seconds: 7));
    await settle(tester);
  });

  testWidgets('Undo too late says the answer went', (tester) async {
    final harness = await _answered(tester);
    // It went: the request doesn't wait again.
    harness.backend
      ..undoRefused = (ErrorCode.ERROR_CODE_ALREADY_SENT, 'Already sent')
      ..onSend = (_) {};
    await tester.tap(_inList(find.text('Undo')));
    await settle(tester);
    expect(_inList(find.text('Already sent')), findsOneWidget);
    expect(_inList(find.text('Undo')), findsNothing);
    await tester.pump(const Duration(seconds: 7));
    await settle(tester);
  });
}
