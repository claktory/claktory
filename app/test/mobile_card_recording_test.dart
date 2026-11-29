// Recording an answer into a request's field on a touch screen: the card
// keeps its size, and the recording's Cancel and Done stay a finger tall,
// never stretched down the conversation.
import 'package:factory_app/ask_card.dart';
import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/dictation.dart' show transcribeRecording;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/recorder.dart' show deviceRecorder;
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'ipad/as_ipad.dart';
import 'voice_test.dart' show FakeRecorder, io;

Workspace _workspace() => Workspace(
  projects: [Project(id: 'p1', name: 'Factory')],
  agents: [
    Agent(
      id: 'june',
      name: 'June',
      projectId: 'p1',
      modelAvailable: true,
      status: AgentStatus.AGENT_STATUS_IDLE,
      waitingSeqs: [Int64(7)],
    ),
  ],
  selectedAgentId: 'june',
  speechModel: SpeechModel(state: SpeechModelState.SPEECH_MODEL_STATE_READY),
);

AskPerson _ask() => AskPerson(
  id: 'ask7',
  title: 'Restart the helper?',
  body: 'It stopped answering after the update.',
  state: AskPersonState.ASK_PERSON_STATE_PENDING,
);

Future<void> _recordInCard(
  WidgetTester tester, {
  required Size size,
  double scale = 1,
}) async {
  tester.platformDispatcher.textScaleFactorTestValue = scale;
  addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
  final was = deviceRecorder;
  final recorder = FakeRecorder();
  deviceRecorder = recorder;
  final wasTranscribe = transcribeRecording;
  transcribeRecording = (backend, recording) async => 'after the release';
  addTearDown(() {
    deviceRecorder = was;
    transcribeRecording = wasTranscribe;
  });
  final harness = Harness(_workspace());
  harness.backend.transcript.load(
    Transcript(
      agentId: 'june',
      entries: [
        Entry(seq: Int64(7), timestampMs: Int64(1000), askPerson: _ask()),
      ],
    ),
  );
  await harness.show(tester, size: size);
  await pumpFrames(tester);
  final card = find.byType(AskPersonCard);
  final before = tester.getSize(card).height;
  final mic = find.descendant(
    of: card,
    matching: find.byKey(const ValueKey('dictate')),
  );
  await tester.ensureVisible(mic);
  await tester.pump();
  await tester.tap(mic);
  await io(tester);
  expect(recorder.recordingInto, isNotNull);

  // The field's line gives way to the recording's, about as tall.
  expect(tester.getSize(card).height, lessThan(before + 200));
  for (final label in ['Cancel', 'Done']) {
    final button = find.ancestor(
      of: find.descendant(of: card, matching: find.text(label)),
      matching: find.byType(Button),
    );
    expect(tester.getSize(button.first).height, lessThan(120), reason: label);
  }
  expect(tester.takeException(), isNull);
}

void main() {
  for (final (size, scale) in [
    (const Size(393, 852), 1.0),
    (const Size(320, 568), 1.0),
    (const Size(393, 852), 3.1),
  ]) {
    testWidgets('on an iPhone (${size.width.toInt()} points, ${scale}x '
        'text)', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      await _recordInCard(tester, size: size, scale: scale);
    });
  }

  testWidgets('on an iPad', (tester) async {
    asIPad();
    await _recordInCard(tester, size: const Size(1024, 1366));
  });
}
