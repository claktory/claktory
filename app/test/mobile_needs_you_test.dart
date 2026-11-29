// Needs you on an iPhone: the list of what waits, a request tapped there
// alone on its own screen, who asks opening their conversation, back to
// the list once answered, and no focus mode. The same one-card screen is a
// narrow iPad's focus mode: one card a screen, "3 of 7" opening the queue,
// ˄ ˅ between cards, and the answer pinned under the thumb.
import 'dart:async';

import 'package:factory_app/card_answer.dart'
    show AnswerDock, CardAction, CardAnswer;
import 'package:factory_app/backend.dart' show RequestFailure;
import 'package:factory_app/card_files.dart' show CardAttachButton;
import 'package:factory_app/inbox.dart' show NeedsYouCard, NeedsYouList;
import 'package:factory_app/controls.dart' show Button, FocusGlyph;
import 'package:factory_app/dictation.dart'
    show addingWords, transcribeRecording;
import 'package:factory_app/recorder.dart' show deviceRecorder;
import 'package:factory_app/voice.dart' show voiceMessagesOn;
import 'package:factory_app/mobile/needs_you_phone.dart';
import 'package:factory_app/needs_you_focus.dart' show FocusReviewBody;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'ipad/as_ipad.dart';
import 'voice_test.dart' show FakeRecorder, io;

final _base = DateTime.now();

Entry _ask(int seq, int minutesAgo, String title) => Entry(
  seq: Int64(seq),
  timestampMs: Int64(
    _base.subtract(Duration(minutes: minutesAgo)).millisecondsSinceEpoch,
  ),
  askPerson: AskPerson(id: 'q$seq', title: title),
);

Workspace _workspace({
  List<int> june = const [1],
  List<int> mista = const [7],
  List<int> mistaReplied = const [],
}) => Workspace(
  agents: [
    Agent(
      id: 'june',
      name: 'June',
      role: 'Backend',
      modelAvailable: true,
      waitingSeqs: [for (final seq in june) Int64(seq)],
    ),
    Agent(
      id: 'mista',
      name: 'Mista',
      modelAvailable: true,
      waitingSeqs: [for (final seq in mista) Int64(seq)],
      repliedSeqs: [for (final seq in mistaReplied) Int64(seq)],
    ),
  ],
  selectedAgentId: 'june',
);

Future<Harness> _open(
  WidgetTester tester, {
  Workspace? workspace,
  Size size = const Size(393, 852),
}) async {
  // An iPhone's: Android keeps Needs you's list for now.
  debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  final harness = Harness(workspace ?? _workspace());
  harness.backend.entriesById
    ..['june/1'] = _ask(1, 60, 'Ship the migration tonight?')
    ..['mista/7'] = _ask(7, 5, 'Turn on the relay rule?');
  await harness.show(tester, size: size);
  harness.page.value = AppPage.inbox;
  await pumpFrames(tester);
  await tester.pump();
  await pumpFrames(tester);
  return harness;
}

/// Focus mode's sitting: the phone's one-card screen, as a narrow iPad's
/// focus mode shows it (ipad/focus.dart; Slide Over, ⅓ Split View). An
/// iPhone has none. [onClose]: what its Back and Done do.
Future<Harness> _focus(
  WidgetTester tester, {
  Workspace? workspace,
  Size size = const Size(393, 852),
  VoidCallback? onClose,
}) async {
  asIPad();
  final harness = Harness(workspace ?? _workspace());
  harness.backend.entriesById
    ..['june/1'] = _ask(1, 60, 'Ship the migration tonight?')
    ..['mista/7'] = _ask(7, 5, 'Turn on the relay rule?');
  await harness.show(
    tester,
    size: size,
    home: PhoneNeedsYou(onClose: onClose),
  );
  await pumpFrames(tester);
  await tester.pump();
  await pumpFrames(tester);
  return harness;
}

/// The list's row for the request titled [title].
Finder _row(String title) =>
    find.descendant(of: find.byType(NeedsYouList), matching: find.text(title));

/// Publishes a docked answer for the card showing, as a card under an
/// AnswerDock does, recording what's pressed ([keep]: one with something
/// to show once answered, a pipe invite's code).
Future<(TextEditingController, List<String>)> _dock(
  WidgetTester tester, {
  bool keep = false,
  bool talk = false,
  String yes = 'Approve',
}) async {
  final field = TextEditingController();
  addTearDown(field.dispose);
  final pressed = <String>[];
  final card = tester.element(find.byType(NeedsYouCard));
  // The answer a card would publish, typed once its field has words.
  // [talk]: today's, with Reply and Resolve, after a talk with Mista.
  CardAnswer ours() => CardAnswer(
    docked: true,
    field: field,
    placeholder: talk ? 'Reply to Mista' : '',
    typed: field.text.trim().isNotEmpty,
    yes: yes,
    no: 'Dismiss',
    keep: keep,
    talkedWith: talk ? 'Mista' : '',
    onYes: () async => pressed.add('yes ${field.text}'.trim()),
    onSubmit: () async => pressed.add('submit ${field.text}'),
    onNo: (reason) async => pressed.add('no ${reason ?? '-'}'),
    onReply: talk ? () async => pressed.add('reply ${field.text}') : null,
    onResolve: talk ? () async => pressed.add('resolve') : null,
  );
  final answer = AnswerDock.of(card)!.answer;
  var current = ours();
  // It takes the real card's place again whenever that one republishes.
  void stand() {
    if (!identical(answer.value, current)) answer.value = current;
  }

  answer.addListener(stand);
  addTearDown(() => answer.removeListener(stand));
  field.addListener(() => answer.value = current = ours());
  answer.value = current;
  await pumpFrames(tester);
  // Past the 1 s a new card takes nothing.
  await tester.pump(const Duration(seconds: 2));
  return (field, pressed);
}

/// [text] in the answer at the foot, not in the card's own controls.
Finder _inDock(String text) => find.descendant(
  of: find.byKey(phoneThumbDockKey),
  matching: find.text(text),
);

void main() {
  group('the list first (#599)', () {
    // A narrow iPad keeps its button (ipad/focus_way_in_test.dart).
    testWidgets('Needs you is the list: every request, who asks; no focus '
        'mode on a phone (#606)', (tester) async {
      final harness = await _open(tester);
      expect(_row('Turn on the relay rule?'), findsOneWidget);
      expect(_row('Ship the migration tonight?'), findsOneWidget);
      expect(find.text('Waiting'), findsOneWidget);
      expect(find.text('1 of 2'), findsNothing);
      expect(find.byKey(phoneThumbDockKey), findsNothing);
      expect(find.bySemanticsLabel('Focus on Needs you'), findsNothing);
      expect(find.byType(FocusGlyph), findsNothing);
      expect(harness.page.value, AppPage.inbox);
    });

    testWidgets("a long press selects none of a row's words: the rows are "
        "places to go (Zucchero's row 715)", (tester) async {
      await _open(tester);
      expect(
        find.ancestor(
          of: _row('Turn on the relay rule?'),
          matching: find.byType(SelectableRegion),
        ),
        findsNothing,
      );
      final gesture = await tester.startGesture(
        tester.getCenter(find.textContaining('min ago').first),
      );
      await tester.pump(const Duration(seconds: 1));
      await gesture.up();
      await pumpFrames(tester);
      expect(find.text('Select All'), findsNothing);
      expect(find.text('Copy'), findsNothing);
    });

    testWidgets('a request tapped opens alone: titled with who asks, no '
        'place among the rest nor ˄ ˅; Back, the list', (tester) async {
      final harness = await _open(tester);
      await tester.tap(_row('Turn on the relay rule?'));
      await pumpFrames(tester);
      expect(find.byType(NeedsYouList), findsNothing);
      expect(find.text('Turn on the relay rule?'), findsOneWidget);
      expect(find.text('Mista'), findsWidgets);
      expect(find.text('1 of 2'), findsNothing);
      expect(find.bySemanticsLabel('Next'), findsNothing);
      expect(find.bySemanticsLabel('Previous'), findsNothing);
      expect(find.byKey(phoneThumbDockKey), findsOneWidget);

      await tester.tap(find.bySemanticsLabel('Back').last);
      await pumpFrames(tester);
      expect(harness.page.value, AppPage.inbox);
      expect(_row('Turn on the relay rule?'), findsOneWidget);
    });

    testWidgets('a request changed by its agent since the list fetched it '
        "opens as it is now (Squalo's B4)", (tester) async {
      final harness = await _open(tester);
      // Mista changes the card; the list still has the copy it fetched.
      harness.backend.entriesById['mista/7'] = _ask(
        7,
        60,
        'Turn on the relay rule for every pipe?',
      )..askPerson.updatedMs = Int64(_base.millisecondsSinceEpoch);
      await tester.tap(_row('Turn on the relay rule?'));
      await pumpFrames(tester);
      await tester.pump();
      await pumpFrames(tester);
      expect(
        find.text('Turn on the relay rule for every pipe?'),
        findsOneWidget,
      );
      expect(find.text('Turn on the relay rule?'), findsNothing);
    });

    testWidgets('answered there, the list comes back after a moment, the '
        'row saying how it ended', (tester) async {
      final harness = await _open(tester);
      await tester.tap(_row('Turn on the relay rule?'));
      await pumpFrames(tester);
      final (_, pressed) = await _dock(tester);
      await tester.tap(_inDock('Approve'));
      await pumpFrames(tester);
      expect(pressed, ['yes']);
      // Claktory accepts it: it stops waiting.
      harness.backend.entriesById['mista/7'] = _ask(
        7,
        60,
        'Turn on the relay rule?',
      )..askPerson.state = AskPersonState.ASK_PERSON_STATE_ANSWERED;
      await harness.apply(tester, _workspace(mista: const []));
      await tester.pump();
      // The receipt, a moment, over this request: never the next one, nor
      // buttons a second tap could answer it with.
      expect(find.text('Turn on the relay rule?'), findsOneWidget);
      expect(find.text('Ship the migration tonight?'), findsNothing);
      expect(find.byKey(phoneThumbDockKey), findsNothing);
      // Opened alone: nothing to go Next to, only Done back to the list.
      expect(find.widgetWithText(Button, 'Next'), findsNothing);
      await tester.pump(phoneAnsweredFor ~/ 2);
      expect(find.text('Ship the migration tonight?'), findsNothing);
      expect(find.byKey(phoneThumbDockKey), findsNothing);
      await tester.pump(phoneAnsweredFor);
      await pumpFrames(tester);
      expect(find.byKey(phoneThumbDockKey), findsNothing);
      expect(_row('Turn on the relay rule?'), findsOneWidget);
      expect(
        find.descendant(
          of: find.byType(NeedsYouList),
          // In the card's own words: an approval's yes.
          matching: find.text('Approved'),
        ),
        findsOneWidget,
        reason: 'its own outcome, never only "Answered"',
      );
      expect(_row('Ship the migration tonight?'), findsOneWidget);
    });

    testWidgets('one with something to show once answered stays until Back '
        '(Squalo L3)', (tester) async {
      final harness = await _open(tester);
      await tester.tap(_row('Turn on the relay rule?'));
      await pumpFrames(tester);
      await _dock(tester, keep: true);
      await tester.tap(_inDock('Approve'));
      await pumpFrames(tester);
      await harness.apply(tester, _workspace(mista: const []));
      await tester.pump(const Duration(seconds: 2));
      await pumpFrames(tester);
      expect(find.byType(NeedsYouList), findsNothing);
      expect(find.text('Turn on the relay rule?'), findsOneWidget);
    });

    testWidgets('Approve tapped while what was said is still being '
        'transcribed waits for its words, and they go with it', (tester) async {
      voiceMessagesOn = true;
      final was = deviceRecorder;
      final recorder = FakeRecorder();
      deviceRecorder = recorder;
      addTearDown(() => deviceRecorder = was);
      final heard = Completer<String>();
      final wasTranscribe = transcribeRecording;
      transcribeRecording = (backend, recording) => heard.future;
      addTearDown(() => transcribeRecording = wasTranscribe);
      final harness = await _open(
        tester,
        workspace: _workspace()
          ..speechModel = SpeechModel(
            state: SpeechModelState.SPEECH_MODEL_STATE_READY,
          ),
      );
      await tester.tap(_row('Turn on the relay rule?'));
      await pumpFrames(tester);
      await tester.tap(
        find.descendant(
          of: find.byKey(phoneThumbDockKey),
          matching: find.byKey(const ValueKey('dictate')),
        ),
      );
      await io(tester);
      expect(recorder.recordingInto, isNotNull);
      // Done speaking: its words are on their way.
      await tester.tap(_inDock('Done').first);
      await io(tester);
      expect(recorder.recordingInto, isNull);
      await tester.pump(const Duration(seconds: 2));
      await tester.tap(_inDock('Approve'));
      await io(tester);
      expect(find.text(addingWords), findsWidgets);
      expect(harness.backend.sent.where((m) => m.hasAnswerAsk()), isEmpty);
      heard.complete('Only for the staging pipe.');
      await io(tester);
      await pumpFrames(tester);
      final sent = harness.backend.sent.where((m) => m.hasAnswerAsk());
      expect(sent, hasLength(1));
      expect(sent.single.answerAsk.text, 'Only for the staging pipe.');
      expect(sent.single.answerAsk.dismiss, isFalse);
    });

    testWidgets('recording an answer at the foot of an SE fits its line: '
        'Cancel and Done under the time', (tester) async {
      voiceMessagesOn = true;
      final was = deviceRecorder;
      final recorder = FakeRecorder();
      deviceRecorder = recorder;
      addTearDown(() => deviceRecorder = was);
      await _open(
        tester,
        size: const Size(320, 568),
        workspace: _workspace()
          ..speechModel = SpeechModel(
            state: SpeechModelState.SPEECH_MODEL_STATE_READY,
          ),
      );
      await tester.tap(_row('Turn on the relay rule?'));
      await pumpFrames(tester);
      await tester.tap(
        find.descendant(
          of: find.byKey(phoneThumbDockKey),
          matching: find.byKey(const ValueKey('dictate')),
        ),
      );
      await io(tester);
      expect(recorder.recordingInto, isNotNull);
      expect(tester.takeException(), isNull);
      final dock = tester.getRect(find.byKey(phoneThumbDockKey));
      for (final label in ['Cancel', 'Done']) {
        final button = tester.getRect(_inDock(label).first);
        expect(dock.contains(button.topLeft), isTrue, reason: label);
        expect(dock.contains(button.bottomRight), isTrue, reason: label);
      }
    });

    testWidgets('Approve tapped while a recording sent again (Retry) is '
        'being transcribed waits for its words too', (tester) async {
      voiceMessagesOn = true;
      final was = deviceRecorder;
      deviceRecorder = FakeRecorder();
      addTearDown(() => deviceRecorder = was);
      final heard = Completer<String>();
      var asked = 0;
      final wasTranscribe = transcribeRecording;
      transcribeRecording = (backend, recording) {
        asked++;
        if (asked == 1) {
          return Future.error(const RequestFailure('The model stopped.'));
        }
        return heard.future;
      };
      addTearDown(() => transcribeRecording = wasTranscribe);
      final harness = await _open(
        tester,
        workspace: _workspace()
          ..speechModel = SpeechModel(
            state: SpeechModelState.SPEECH_MODEL_STATE_READY,
          ),
      );
      await tester.tap(_row('Turn on the relay rule?'));
      await pumpFrames(tester);
      await tester.tap(
        find.descendant(
          of: find.byKey(phoneThumbDockKey),
          matching: find.byKey(const ValueKey('dictate')),
        ),
      );
      await io(tester);
      await tester.tap(_inDock('Done').first);
      await io(tester);
      await pumpFrames(tester);
      // Not sent: kept, with Retry.
      await tester.tap(_inDock('Retry'));
      await io(tester);
      await tester.pump(const Duration(seconds: 2));
      await tester.tap(_inDock('Approve'));
      await io(tester);
      expect(harness.backend.sent.where((m) => m.hasAnswerAsk()), isEmpty);
      heard.complete('Only for the staging pipe.');
      await io(tester);
      await pumpFrames(tester);
      final sent = harness.backend.sent.where((m) => m.hasAnswerAsk());
      expect(sent, hasLength(1));
      expect(sent.single.answerAsk.text, 'Only for the staging pipe.');
    });

    testWidgets("a reply stays on the request, for its agent's answer, "
        'rather than going back to the list', (tester) async {
      final harness = await _open(tester);
      await tester.tap(_row('Turn on the relay rule?'));
      await pumpFrames(tester);
      final (field, pressed) = await _dock(tester);
      field.text = 'Only on staging?';
      await pumpFrames(tester);
      await tester.tap(_inDock('Submit'));
      await pumpFrames(tester);
      expect(pressed, ['submit Only on staging?']);
      // Claktory accepts it: closed as a reply, its agent's turn.
      harness.backend.entriesById['mista/7'] =
          _ask(7, 60, 'Turn on the relay rule?')
            ..askPerson.state = AskPersonState.ASK_PERSON_STATE_ANSWERED
            ..askPerson.replied = true;
      await harness.apply(tester, _workspace(mista: const []));
      await tester.pump(phoneAnsweredFor * 2);
      await pumpFrames(tester);
      expect(find.byType(NeedsYouList), findsNothing);
      expect(find.text('Turn on the relay rule?'), findsOneWidget);
      expect(find.text('Replied'), findsWidgets);
    });

    testWidgets('a press it still waits after (a step done, the next to '
        'come) stays on it (Squalo L4)', (tester) async {
      await _open(tester);
      await tester.tap(_row('Turn on the relay rule?'));
      await pumpFrames(tester);
      final (_, pressed) = await _dock(tester);
      await tester.tap(_inDock('Approve'));
      await tester.pump(const Duration(seconds: 2));
      await pumpFrames(tester);
      expect(pressed, ['yes']);
      expect(find.byType(NeedsYouList), findsNothing);
      expect(find.byKey(phoneThumbDockKey), findsOneWidget);
    });

    testWidgets('Back keeps what was typed for when it opens again '
        '(Squalo L6)', (tester) async {
      await _open(tester);
      await tester.tap(_row('Turn on the relay rule?'));
      await pumpFrames(tester);
      final field = find.descendant(
        of: find.byKey(phoneThumbDockKey),
        matching: find.byType(EditableText),
      );
      await tester.enterText(field, 'only on staging');
      await pumpFrames(tester);
      await tester.tap(find.bySemanticsLabel('Back').last);
      await pumpFrames(tester);
      await tester.tap(_row('Turn on the relay rule?'));
      await pumpFrames(tester);
      expect(
        find.descendant(
          of: find.byKey(phoneThumbDockKey),
          matching: find.text('only on staging'),
        ),
        findsOneWidget,
      );
    });
  });

  testWidgets('one card a screen, the newest first; ˄ ˅ go between them', (
    tester,
  ) async {
    await _focus(tester);
    expect(find.text('1 of 2'), findsOneWidget);
    expect(find.text('Turn on the relay rule?'), findsOneWidget);
    expect(find.text('Ship the migration tonight?'), findsNothing);
    // A finger's target each.
    for (final label in ['Previous', 'Next', 'Back']) {
      final button = find.bySemanticsLabel(label);
      expect(button, findsOneWidget, reason: label);
      expect(tester.getSize(button).height, greaterThanOrEqualTo(44));
    }

    await tester.tap(find.bySemanticsLabel('Next'));
    await pumpFrames(tester);
    expect(find.text('2 of 2'), findsOneWidget);
    expect(find.text('Ship the migration tonight?'), findsOneWidget);
    expect(find.text('Turn on the relay rule?'), findsNothing);
    // Whose it is, over the card.
    expect(find.textContaining('June'), findsWidgets);
    expect(find.textContaining('Backend'), findsWidgets);
  });

  testWidgets('the title opens the queue; a row there shows its card', (
    tester,
  ) async {
    await _focus(tester);
    await tester.tap(find.text('1 of 2'));
    await pumpFrames(tester);
    expect(find.text('Waiting'), findsOneWidget);
    expect(find.text('History'), findsOneWidget);
    await tester.tap(find.bySemanticsLabel(RegExp('^June, ')));
    await pumpFrames(tester);
    expect(find.text('Waiting'), findsNothing, reason: 'the sheet closed');
    expect(find.text('2 of 2'), findsOneWidget);
    expect(find.text('Ship the migration tonight?'), findsOneWidget);
  });

  testWidgets("who asks opens their conversation; Back, the card again", (
    tester,
  ) async {
    await _open(tester);
    await tester.tap(_row('Turn on the relay rule?'));
    await pumpFrames(tester);
    await tester.tap(
      find.byWidgetPredicate(
        (widget) =>
            widget is Semantics &&
            widget.properties.hint == "Opens Mista's conversation",
      ),
    );
    await pumpFrames(tester);
    expect(find.byKey(phoneThumbDockKey), findsNothing);
    await tester.tap(find.bySemanticsLabel('Back').last);
    await pumpFrames(tester);
    expect(find.byKey(phoneThumbDockKey), findsOneWidget);
    expect(find.text('Turn on the relay rule?'), findsOneWidget);
  });

  testWidgets("a notification's request alone, over the list; Back, the "
      'list (§4.5)', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = Harness(_workspace());
    harness.backend.entriesById
      ..['june/1'] = _ask(1, 60, 'Ship the migration tonight?')
      ..['mista/7'] = _ask(7, 5, 'Turn on the relay rule?');
    await harness.show(tester, size: const Size(393, 852));
    await pumpFrames(tester);
    // As a tapped notification does (notifications.dart).
    harness.backend.needsYouCard.value = 'agent:june/1';
    harness.page.value = AppPage.inbox;
    await pumpFrames(tester);
    await tester.pump();
    await pumpFrames(tester);
    expect(find.text('Ship the migration tonight?'), findsOneWidget);
    expect(find.byKey(phoneThumbDockKey), findsOneWidget);
    expect(find.text('1 of 2'), findsNothing);
    expect(find.text('June'), findsWidgets, reason: 'titled with who asks');
    expect(harness.backend.needsYouCard.value, isNull, reason: 'once');

    await tester.tap(find.bySemanticsLabel('Back').last);
    await pumpFrames(tester);
    expect(harness.page.value, AppPage.inbox);
    expect(find.byKey(phoneThumbDockKey), findsNothing);
    expect(_row('Ship the migration tonight?'), findsOneWidget);
  });

  testWidgets('a notification for a request answered elsewhere meanwhile: '
      'the list (Squalo L5)', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = Harness(_workspace());
    harness.backend.entriesById
      ..['june/1'] = _ask(1, 60, 'Ship the migration tonight?')
      ..['mista/7'] = _ask(7, 5, 'Turn on the relay rule?');
    await harness.show(tester, size: const Size(393, 852));
    await pumpFrames(tester);
    harness.backend.needsYouCard.value = 'agent:june/9';
    harness.page.value = AppPage.inbox;
    await pumpFrames(tester);
    await tester.pump();
    await pumpFrames(tester);
    expect(find.byKey(phoneThumbDockKey), findsNothing);
    expect(_row('Ship the migration tonight?'), findsOneWidget);
    expect(harness.backend.needsYouCard.value, isNull);
  });

  testWidgets('Back leaves Needs you', (tester) async {
    final harness = await _open(tester);
    await tester.tap(find.bySemanticsLabel('Back'));
    await pumpFrames(tester);
    expect(harness.page.value, AppPage.agent);
  });

  testWidgets('ended while it shows: it says so, and Next moves on', (
    tester,
  ) async {
    final harness = await _focus(tester);
    expect(find.text('Turn on the relay rule?'), findsOneWidget);
    await harness.apply(tester, _workspace(mista: const []));
    await pumpFrames(tester);
    // It never moves on by itself.
    expect(find.text('Turn on the relay rule?'), findsOneWidget);
    final next = find.widgetWithText(Button, 'Next');
    expect(next, findsOneWidget);
    await tester.tap(next);
    await pumpFrames(tester);
    expect(find.text('Ship the migration tonight?'), findsOneWidget);
  });

  group('on an iPad, as its focus mode', () {
    Future<Harness> mount(
      WidgetTester tester,
      PhoneNeedsYou screen, {
      Entry? card,
    }) async {
      final harness = Harness(_workspace(mista: const []));
      harness.backend.entriesById['june/1'] =
          card ?? _ask(1, 5, 'Ship the migration tonight?');
      await harness.show(tester, size: const Size(393, 852), home: screen);
      await pumpFrames(tester);
      await tester.pump();
      await pumpFrames(tester);
      return harness;
    }

    testWidgets('Back is what the iPad gives', (tester) async {
      var left = 0;
      final harness = await mount(tester, PhoneNeedsYou(onClose: () => left++));
      harness.page.value = AppPage.inbox;
      await tester.tap(find.bySemanticsLabel('Back'));
      await pumpFrames(tester);
      expect(left, 1);
      expect(harness.page.value, AppPage.inbox, reason: 'the iPad leaves');
    });

    testWidgets("who asks opens the iPad's Context", (tester) async {
      var opened = 0;
      await mount(tester, PhoneNeedsYou(onContext: () => opened++));
      await tester.tap(find.bySemanticsLabel(RegExp('^June, ')));
      await pumpFrames(tester);
      expect(opened, 1);
    });

    testWidgets("a review the iPad answers takes all under who asks", (
      tester,
    ) async {
      var docked = false;
      final card = _ask(1, 5, 'Read the plan?')
        ..askPerson.reviewPath = 'docs/plan.md';
      await mount(
        tester,
        PhoneNeedsYou(
          reviewBody: (context, item, entry) => FocusReviewBody(
            Builder(
              builder: (context) {
                final dock = AnswerDock.of(context);
                docked = dock != null;
                // Docked on purpose: the no asks why.
                WidgetsBinding.instance.addPostFrameCallback((_) {
                  dock?.answer.value = CardAnswer(
                    key: item.key,
                    docked: true,
                    field: TextEditingController(),
                    yes: 'Approve',
                    no: 'Dismiss',
                  );
                });
                return const Text('the iPad\'s document');
              },
            ),
            answers: true,
          ),
        ),
        card: card,
      );
      expect(find.text("the iPad's document"), findsOneWidget);
      expect(docked, isTrue, reason: 'it answers through the dock');
      expect(find.text('Read the plan?'), findsNothing, reason: 'no card');
      expect(find.textContaining('June'), findsWidgets);
      // Its own bar answers, docked or not: no thumb dock under it.
      expect(find.byKey(phoneThumbDockKey), findsNothing);
    });

    testWidgets('one that only shows the file sits above the card', (
      tester,
    ) async {
      final card = _ask(1, 5, 'Read the plan?')
        ..askPerson.reviewPath = 'docs/plan.md';
      await mount(
        tester,
        PhoneNeedsYou(
          reviewBody: (context, item, entry) =>
              const FocusReviewBody(Text('the file')),
        ),
        card: card,
      );
      expect(find.text('the file'), findsOneWidget);
      expect(find.text('Read the plan?'), findsOneWidget);
    });
  });

  testWidgets('nothing waiting: the list says so, with no Focus mode', (
    tester,
  ) async {
    await _open(
      tester,
      workspace: _workspace(june: [], mista: []),
    );
    expect(find.text('Nothing is waiting for your answer.'), findsOneWidget);
    expect(find.bySemanticsLabel('Focus on Needs you'), findsNothing);
  });

  testWidgets('focus mode with nothing left: "Nothing needs you." and Done, '
      'which goes back (F3)', (tester) async {
    var left = 0;
    await Harness(_workspace(june: [], mista: [])).show(
      tester,
      size: const Size(393, 852),
      home: PhoneNeedsYou(onClose: () => left++),
    );
    await pumpFrames(tester);
    expect(find.text('Nothing needs you.'), findsOneWidget);
    final done = find.widgetWithText(Button, 'Done');
    expect(tester.getSize(done).height, greaterThanOrEqualTo(44));
    expect(tester.widget<Button>(done).primary, isTrue);
    await tester.tap(done);
    await pumpFrames(tester);
    expect(left, 1);
  });

  testWidgets('the last card answered on another device while it shows: '
      'it stays, saying so, with Done back to the list (F3)', (tester) async {
    var left = 0;
    final harness = await _focus(
      tester,
      workspace: _workspace(mista: []),
      onClose: () => left++,
    );
    expect(find.text('Ship the migration tonight?'), findsOneWidget);
    await harness.apply(tester, _workspace(june: [], mista: []));
    await pumpFrames(tester);
    // Never yanked away.
    expect(find.text('Ship the migration tonight?'), findsOneWidget);
    expect(find.widgetWithText(Button, 'Next'), findsNothing);
    final done = find.widgetWithText(Button, 'Done');
    expect(tester.widget<Button>(done).primary, isTrue);
    await tester.tap(done);
    await pumpFrames(tester);
    expect(left, 1, reason: 'back to the list');
  });

  for (final (scale, glyph) in const [(1.0, 16.0), (3.1, 32.0)]) {
    testWidgets('Focus mode\'s glyph grows with its label at ${scale}x, to '
        'where the label stops', (tester) async {
      tester.platformDispatcher.textScaleFactorTestValue = scale;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      // A narrow iPad's: a phone has none.
      asIPad();
      await _open(tester);
      final box = find.ancestor(
        of: find.byType(FocusGlyph),
        matching: find.byType(FittedBox),
      );
      expect(tester.getSize(box), Size.square(glyph));
    });
  }

  group("today's answer on an iPhone", () {
    late Harness harness;
    Future<(TextEditingController, List<String>)> alone(
      WidgetTester tester, {
      String yes = 'Approve',
    }) async {
      harness = await _open(
        tester,
        workspace: _workspace()
          ..speechModel = SpeechModel(
            state: SpeechModelState.SPEECH_MODEL_STATE_READY,
          ),
      );
      await tester.tap(_row('Turn on the relay rule?'));
      await pumpFrames(tester);
      return _dock(tester, talk: true, yes: yes);
    }

    Finder dictate() => find.descendant(
      of: find.byKey(phoneThumbDockKey),
      matching: find.byKey(const ValueKey('dictate')),
    );

    testWidgets("Reply takes the mic's place once there are words, and "
        'sends them alone; Approve takes them as its comment', (tester) async {
      final (field, pressed) = await alone(tester);
      expect(dictate(), findsOneWidget);
      expect(_inDock('Reply'), findsNothing);
      expect(find.text('Reply to Mista'), findsOneWidget);
      // After a talk, with nothing typed, what Approve agrees with.
      expect(
        find.text("Approve means you agree with Mista's last reply."),
        findsOneWidget,
      );

      field.text = 'Only on staging?';
      await pumpFrames(tester);
      expect(dictate(), findsNothing);
      expect(_inDock('Reply'), findsOneWidget);
      expect(_inDock('Submit'), findsNothing);
      expect(_inDock('Dismiss'), findsOneWidget);
      expect(
        find.text(
          'Your words go with Approve or Dismiss, or tap Reply to send them '
          'without deciding.',
        ),
        findsOneWidget,
      );
      await tester.tap(_inDock('Reply'));
      await pumpFrames(tester);
      expect(pressed, ['reply Only on staging?']);

      field.clear();
      await pumpFrames(tester);
      expect(dictate(), findsOneWidget);
      field.text = 'Yes, staging first.';
      await pumpFrames(tester);
      await tester.tap(_inDock('Approve'));
      await pumpFrames(tester);
      expect(pressed.last, 'yes Yes, staging first.');
    });

    testWidgets(
      'replied, its foot says whose answer it waits for until the answer '
      'comes back',
      (tester) async {
        final (field, pressed) = await alone(tester);
        field.text = 'Only on staging?';
        await pumpFrames(tester);
        await tester.tap(_inDock('Reply'));
        await pumpFrames(tester);
        field.clear();
        await harness.apply(tester, _workspace(mista: [], mistaReplied: [7]));
        await pumpFrames(tester);
        expect(pressed, ['reply Only on staging?']);
        Finder foot(String words) => find.descendant(
          of: find.byKey(phoneWaitingFootKey),
          matching: find.text(words),
        );
        expect(foot("Waiting for Mista's answer."), findsOneWidget);
        expect(find.byKey(phoneThumbDockKey), findsNothing);
        expect(find.text('Done'), findsNothing);

        await harness.apply(
          tester,
          _workspace(mista: [], mistaReplied: [7])
            ..agents[1].status = AgentStatus.AGENT_STATUS_WORKING,
        );
        await tester.pump();
        expect(foot('Mista is answering…'), findsOneWidget);

        // Its answer back: the request waits again, its answer under the
        // thumb.
        await harness.apply(tester, _workspace());
        await pumpFrames(tester);
        expect(find.byKey(phoneWaitingFootKey), findsNothing);
        expect(_inDock('Approve'), findsOneWidget);
      },
    );

    Future<(TextEditingController, List<String>)> typedOnAnSE(
      WidgetTester tester, {
      String yes = 'Approve',
    }) async {
      tester.platformDispatcher.textScaleFactorTestValue = 3.1;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      await _open(
        tester,
        size: const Size(375, 667),
        workspace: _workspace()
          ..speechModel = SpeechModel(
            state: SpeechModelState.SPEECH_MODEL_STATE_READY,
          ),
      );
      await tester.ensureVisible(_row('Turn on the relay rule?'));
      await pumpFrames(tester);
      await tester.tap(_row('Turn on the relay rule?'));
      await pumpFrames(tester);
      final (field, pressed) = await _dock(tester, talk: true, yes: yes);
      await tester.showKeyboard(
        find.descendant(
          of: find.byKey(phoneThumbDockKey),
          matching: find.byType(EditableText),
        ),
      );
      // An SE's keyboard with its suggestions.
      tester.view.viewInsets = FakeViewPadding(
        bottom: 291 * tester.view.devicePixelRatio,
      );
      addTearDown(tester.view.resetViewInsets);
      field.text = 'Only on staging, and keep the shop open while it moves?';
      await pumpFrames(tester);
      return (field, pressed);
    }

    testWidgets('at the largest text on an SE with the keyboard up and two '
        'lines typed, nothing is cut off and Approve still answers', (
      tester,
    ) async {
      final (_, pressed) = await typedOnAnSE(tester);
      expect(tester.takeException(), isNull);
      await tester.tap(_inDock('Approve'));
      await pumpFrames(tester);
      expect(pressed.last, startsWith('yes Only on staging'));
    });

    testWidgets('with the keyboard up at the largest text, side by side only '
        'when both labels fit whole', (tester) async {
      await typedOnAnSE(tester, yes: 'OK');
      for (final label in ['Dismiss', 'OK']) {
        final words = tester.renderObject<RenderBox>(_inDock(label));
        expect(
          words.getMaxIntrinsicWidth(double.infinity),
          lessThanOrEqualTo(words.size.width + 0.5),
          reason: '$label whole',
        );
      }
    });

    testWidgets('a row-only answer with no "no": its leading action is the '
        "thumb row's other button, not in the ⋯", (tester) async {
      await _open(tester);
      await tester.tap(_row('Turn on the relay rule?'));
      await pumpFrames(tester);
      final card = tester.element(find.byType(NeedsYouCard));
      final answer = AnswerDock.of(card)!.answer;
      final pressed = <String>[];
      final ours = CardAnswer(
        docked: false,
        rowDocked: true,
        yes: 'Continue',
        no: '',
        leading: CardAction('Try now', () => pressed.add('try')),
        onYes: () async => pressed.add('yes'),
      );
      void stand() {
        if (!identical(answer.value, ours)) answer.value = ours;
      }

      answer.addListener(stand);
      addTearDown(() => answer.removeListener(stand));
      answer.value = ours;
      await pumpFrames(tester);
      final tryNow = tester.getRect(_inDock('Try now'));
      final yes = tester.getRect(_inDock('Continue'));
      expect(tryNow.center.dy, closeTo(yes.center.dy, 1));
      expect(tryNow.center.dx, lessThan(yes.center.dx));
      await tester.tap(_inDock('Try now'));
      await pumpFrames(tester);
      expect(pressed, ['try']);
      expect(find.bySemanticsLabel('More for this request'), findsWidgets);
      await tester.tap(find.bySemanticsLabel('More for this request'));
      await pumpFrames(tester);
      expect(find.text('Try now'), findsOneWidget, reason: 'not twice');
    });

    testWidgets("Resolve is in the header's ⋯, with Go to conversation; the "
        'thumb row stays the no and the yes', (tester) async {
      final (_, pressed) = await alone(tester);
      expect(_inDock('Resolve'), findsNothing);
      await tester.tap(find.bySemanticsLabel('More for this request'));
      await pumpFrames(tester);
      expect(find.text('Resolve closes it without deciding.'), findsOneWidget);
      expect(find.text('Go to conversation'), findsOneWidget);
      await tester.tap(find.text('Resolve'));
      await pumpFrames(tester);
      expect(pressed, ['resolve']);
    });

    testWidgets('a yes too long for its place stacks the two, the yes '
        'nearest the thumb, rather than cut', (tester) async {
      await alone(tester, yes: 'Add and give to Mista');
      final yes = tester.getRect(_inDock('Add and give to Mista'));
      final no = tester.getRect(_inDock('Dismiss'));
      expect(yes.top, greaterThan(no.bottom));
      expect(tester.takeException(), isNull);
    });
  });

  group('the answer under the thumb', () {
    testWidgets('the no at the leading side, the yes wider at the trailing; '
        'both a finger tall, at the foot', (tester) async {
      await _focus(tester);
      await _dock(tester);
      final yes = tester.getRect(_inDock('Approve'));
      final no = tester.getRect(_inDock('Dismiss'));
      expect(no.center.dx, lessThan(yes.center.dx));
      expect(yes.center.dy, closeTo(no.center.dy, 1));
      // Their buttons 2:3.
      final yesButton = tester.getRect(
        find.ancestor(of: _inDock('Approve'), matching: find.byType(Button)),
      );
      final noButton = tester.getRect(
        find.ancestor(of: _inDock('Dismiss'), matching: find.byType(Button)),
      );
      expect(noButton.width / yesButton.width, closeTo(2 / 3, 0.02));
      expect(yes.bottom, greaterThan(852 - 120), reason: 'near the thumb');
      expect(find.text('Your answer to Mista'), findsOneWidget);
    });

    testWidgets('at the largest text the field says only "Answer", read in '
        'full (Zucchero 48776)', (tester) async {
      tester.platformDispatcher.textScaleFactorTestValue = 3.1;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      await _focus(tester);
      await _dock(tester);
      expect(find.text('Answer'), findsOneWidget);
      expect(find.text('Your answer to Mista'), findsNothing);
      expect(find.bySemanticsLabel('Your answer to Mista'), findsWidgets);
    });

    testWidgets('a card that takes files: the paperclip beside the field '
        '(Zucchero row 651)', (tester) async {
      await _focus(tester);
      final card = tester.element(find.byType(NeedsYouCard));
      final answer = AnswerDock.of(card)!.answer;
      final ours = CardAnswer(
        docked: true,
        field: TextEditingController(),
        yes: 'Approve',
        no: 'Dismiss',
        filesKey: 'files/mista/7',
        onYes: () async {},
        onNo: (_) async {},
      );
      void stand() {
        if (!identical(answer.value, ours)) answer.value = ours;
      }

      answer.addListener(stand);
      addTearDown(() => answer.removeListener(stand));
      answer.value = ours;
      await pumpFrames(tester);
      expect(
        find.descendant(
          of: find.byKey(phoneThumbDockKey),
          matching: find.byType(CardAttachButton),
        ),
        findsOneWidget,
      );
    });

    testWidgets('a card with no "no" has only its yes', (tester) async {
      await _focus(tester);
      final card = tester.element(find.byType(NeedsYouCard));
      AnswerDock.of(card)!.answer.value = CardAnswer(
        docked: true,
        field: TextEditingController(),
        yes: 'Continue',
        no: '',
        onYes: () async {},
      );
      await pumpFrames(tester);
      expect(_inDock('Continue'), findsOneWidget);
      expect(
        find.descendant(
          of: find.byKey(phoneThumbDockKey),
          matching: find.byType(Button),
        ),
        findsOneWidget,
      );
    });

    testWidgets('Approve answers; words typed make it Submit', (tester) async {
      await _focus(tester);
      final (field, pressed) = await _dock(tester);
      await tester.tap(_inDock('Approve'));
      await pumpFrames(tester);
      expect(pressed, ['yes']);

      field.text = 'only the staging one';
      await pumpFrames(tester);
      expect(_inDock('Submit'), findsOneWidget);
      expect(_inDock('Dismiss'), findsNothing);
      await tester.tap(_inDock('Submit'));
      await pumpFrames(tester);
      expect(pressed.last, 'submit only the staging one');
    });

    testWidgets('one tap on Dismiss dismisses, asking nothing', (tester) async {
      await _focus(tester);
      final (_, pressed) = await _dock(tester);
      await tester.tap(_inDock('Dismiss'));
      await pumpFrames(tester);
      expect(pressed, ['no -']);
      expect(find.text('Why not?'), findsNothing);
    });
  });

  for (final size in const [Size(320, 568), Size(440, 956)]) {
    testWidgets('at the largest text on a ${size.width.toInt()}pt phone, '
        'nothing is cut off', (tester) async {
      tester.platformDispatcher.textScaleFactorTestValue = 3.1;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      await _open(tester, size: size);
      expect(tester.takeException(), isNull);
      expect(_row('Turn on the relay rule?'), findsOneWidget);
      // A request alone…
      await tester.ensureVisible(_row('Turn on the relay rule?'));
      await pumpFrames(tester);
      await tester.tap(_row('Turn on the relay rule?'));
      await pumpFrames(tester);
      expect(tester.takeException(), isNull);
      expect(find.byKey(phoneThumbDockKey), findsOneWidget);
    });

    testWidgets("at the largest text, a narrow iPad's focus mode on a "
        '${size.width.toInt()}pt window: nothing is cut off', (tester) async {
      tester.platformDispatcher.textScaleFactorTestValue = 3.1;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      await _focus(tester, size: size);
      expect(tester.takeException(), isNull);
      expect(find.text('1/2'), findsOneWidget);
    });
  }

  testWidgets("a pipe's card under the page's head (the pipe, beside the "
      "other side's Claktory): its title once, in the card", (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final workspace = _workspace(june: [], mista: [])
      ..projects.add(Project(id: 'p1', name: 'Bakery'))
      ..pipes.add(
        Pipe(
          id: 'pipe1',
          name: 'Acme launch',
          projectId: 'p1',
          state: PipeState.PIPE_STATE_PAUSED,
          paused: PipePause.PIPE_PAUSE_LOOP,
          peer: PipePeer(ownerName: 'Ana', claktoryName: "Ana's Claktory"),
        ),
      );
    await Harness(workspace)
        .show(tester, size: const Size(393, 852), home: const PhoneNeedsYou());
    await pumpFrames(tester);
    await tester.pump();
    await pumpFrames(tester);
    expect(
      find.text('Paused: agents kept talking on their own'),
      findsOneWidget,
    );
    // The pipe asks, beside the other side's Claktory.
    expect(find.text('Acme launch'), findsWidgets);
    expect(find.textContaining("Ana's Claktory"), findsOneWidget);
    // Said by the card, as its title, under the head: once.
    expect(
      find.descendant(
        of: find.byType(NeedsYouCard),
        matching: find.text('Paused: agents kept talking on their own'),
      ),
      findsOneWidget,
    );
  });
}
