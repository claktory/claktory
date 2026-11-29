// Undo after a mistaken tap, on an iPhone: an answer its Claktory holds for
// a few seconds shows at the foot of the screen, what it did and to whose
// request, with Undo, until it goes. Undo brings the request back with the
// words that went with it; too late, the bar says it was already sent; a
// swipe down puts the bar away, the answer going as it would.
import 'package:factory_app/card_answer.dart' show CardDrafts, cardKey;
import 'package:factory_app/inbox.dart' show NeedsYouList;
import 'package:factory_app/mobile/answer_undo.dart';
import 'package:factory_app/mobile/needs_you_phone.dart' show phoneThumbDockKey;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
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
  askPerson: AskPerson(id: 'q12', title: 'Order the banners?', revision: 1),
);

Finder _inBar(String text) => find.descendant(
  of: find.byType(PhoneAnswerUndo),
  matching: find.text(text),
);

/// June's question approved on an iPhone, with [words], and held.
Future<Harness> _answered(WidgetTester tester, {String words = ''}) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  final harness = Harness(_workspace());
  harness.backend
    ..entriesById['june/12'] = _question()
    ..heldAs = ((message) => message.hasAnswerAsk() ? _held('h1') : null)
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
  tester.view.padding = const FakeViewPadding(top: 59, bottom: 34);
  await harness.show(tester, size: const Size(393, 852));
  harness.page.value = AppPage.inbox;
  await pumpFrames(tester);
  await tester.tap(
    find.descendant(
      of: find.byType(NeedsYouList),
      matching: find.textContaining('Order the banners?'),
    ),
  );
  await pumpFrames(tester);
  // Past the moment a new card takes nothing.
  await tester.pump(const Duration(seconds: 2));
  await pumpFrames(tester);
  final dock = find.byKey(phoneThumbDockKey);
  if (words.isNotEmpty) {
    await tester.enterText(
      find.descendant(of: dock, matching: find.byType(EditableText)),
      words,
    );
    await pumpFrames(tester);
    FocusManager.instance.primaryFocus?.unfocus();
    await pumpFrames(tester);
  }
  await tester.tap(find.descendant(of: dock, matching: find.text('Approve')));
  await pumpFrames(tester);
  return harness;
}

void main() {
  testWidgets('a held answer shows at the foot, what it did and to whose '
      'request, with Undo, until it goes', (tester) async {
    final harness = await _answered(tester);
    expect(harness.backend.sent.where((m) => m.hasAnswerAsk()), hasLength(1));
    expect(_inBar('Approved'), findsOneWidget);
    expect(_inBar('June · Order the banners?'), findsOneWidget);
    expect(_inBar('Undo'), findsOneWidget);
    await tester.pump(const Duration(seconds: 3));
    await pumpFrames(tester);
    expect(_inBar('Approved'), findsOneWidget);
    await tester.pump(const Duration(seconds: 4));
    await pumpFrames(tester);
    expect(_inBar('Approved'), findsNothing);
    expect(harness.backend.sent.where((m) => m.hasUndoAnswer()), isEmpty);
  });

  testWidgets('Undo takes it back: the request waits again in Needs you, '
      'with the words that went with it', (tester) async {
    final harness = await _answered(tester, words: 'Only the red ones.');
    expect(
      harness.backend.sent.lastWhere((m) => m.hasAnswerAsk()).answerAsk.text,
      'Only the red ones.',
    );
    await tester.pump(const Duration(seconds: 2));
    await pumpFrames(tester);
    await tester.tap(_inBar('Undo'));
    await pumpFrames(tester);
    expect(
      harness.backend.sent.lastWhere((m) => m.hasUndoAnswer()).undoAnswer.id,
      'h1',
    );
    expect(_inBar('Approved'), findsNothing);
    expect(
      CardDrafts.of(harness.backend).field(cardKey('june', 'q12')).text,
      'Only the red ones.',
    );
    await tester.pump(const Duration(seconds: 1));
    await pumpFrames(tester);
    expect(
      find.descendant(
        of: find.byType(NeedsYouList),
        matching: find.textContaining('Order the banners?'),
      ),
      findsWidgets,
    );
  });

  testWidgets('too late, it says it was already sent', (tester) async {
    final harness = await _answered(tester);
    harness.backend.undoRefused = (
      ErrorCode.ERROR_CODE_ALREADY_SENT,
      'Already sent',
    );
    await tester.tap(_inBar('Undo'));
    await pumpFrames(tester);
    expect(_inBar('Already sent'), findsOneWidget);
    expect(_inBar('Undo'), findsNothing);
    await tester.pump(answerUndoNoteFor);
    await pumpFrames(tester);
    expect(_inBar('Already sent'), findsNothing);
  });

  testWidgets('a swipe down puts the bar away; the answer goes as it would', (
    tester,
  ) async {
    final harness = await _answered(tester);
    await tester.drag(_inBar('Approved'), const Offset(0, 80));
    await pumpFrames(tester);
    expect(_inBar('Approved'), findsNothing);
    expect(harness.backend.sent.where((m) => m.hasUndoAnswer()), isEmpty);
    expect(harness.backend.heldHere.value, hasLength(1));
    await tester.pump(const Duration(seconds: 7));
  });
}
