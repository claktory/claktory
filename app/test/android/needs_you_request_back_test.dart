import 'package:factory_app/agent_view.dart';
import 'package:factory_app/android/window_back_host.dart';
import 'package:factory_app/inbox.dart';
import 'package:factory_app/mobile/needs_you_phone.dart';
import 'package:factory_app/mobile/platform_policy.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:factory_app/shell.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../harness.dart';
import 'support/channel_fakes.dart';

const _request = 'Publish the release notes?';
const _other = 'Review the launch checklist?';
const _comment = 'After the tablet check.';

Entry _ask(int seq, String title, {bool talk = false}) => Entry(
  seq: Int64(seq),
  timestampMs: Int64(DateTime.now().millisecondsSinceEpoch),
  askPerson: AskPerson(
    id: 'q$seq',
    title: title,
    thread: [
      if (talk) AskThreadMessage(fromAgent: true, text: 'Ready to publish.'),
    ],
  ),
);

final _list = find.byType(NeedsYouList);
final _page = find.byType(PhoneNeedsYou);
final _dock = find.byKey(phoneThumbDockKey);
final _field = find.descendant(of: _dock, matching: find.byType(EditableText));
Finder _button(String label) =>
    find.descendant(of: _dock, matching: find.text(label));

Future<Harness> _show(
  WidgetTester tester, {
  bool fromList = true,
  bool talk = false,
}) async {
  final harness = Harness(
    Workspace(
      agents: [
        Agent(
          id: 'a',
          name: 'Release lead',
          modelAvailable: true,
          waitingSeqs: [Int64(1), Int64(2)],
        ),
      ],
      selectedAgentId: 'a',
    ),
  );
  harness.backend.entriesById
    ..['a/1'] = _ask(1, _request, talk: talk)
    ..['a/2'] = _ask(2, _other);
  await harness.show(
    tester,
    size: const Size(393, 852),
    home: const AndroidWindowBackHost(window: 'phone', child: Shell()),
  );
  await pumpFrames(tester);
  if (fromList) {
    harness.page.value = AppPage.inbox;
    await pumpFrames(tester);
    expect(_list, findsOneWidget);
    expect(find.text(_other), findsOneWidget);
    await tester.tap(find.text(_request));
    await pumpFrames(tester);
  }
  return harness;
}

void _expectRequest() {
  expect(_page, findsOneWidget);
  expect(_list, findsNothing);
  expect(find.text(_request), findsOneWidget);
  expect(find.text(_other), findsNothing);
  expect(_field, findsOneWidget);
}

Future<Object?> _gesture(String method, [double? progress]) => sendNativeMethod(
  SystemChannels.backGesture,
  MethodCall(
    method,
    progress == null
        ? null
        : {
            'touchOffset': [1.0, 300.0],
            'progress': progress,
            'swipeEdge': 0,
          },
  ),
);

void main() {
  setUp(() {
    PhonePlatformPolicy.debugAndroidPolicy = true;
    addTearDown(() {
      PhonePlatformPolicy.debugAndroidPolicy = false;
    });
  });

  testWidgets('System Back closes only the request and keeps its draft', (
    tester,
  ) async {
    final harness = await _show(tester);
    _expectRequest();
    await tester.enterText(_field, _comment);
    await pumpFrames(tester);
    expect(await tester.binding.handlePopRoute(), isTrue);
    await pumpFrames(tester);
    expect(_page, findsNothing);
    expect(_list, findsOneWidget);
    expect(harness.page.value, AppPage.inbox);

    await tester.tap(find.text(_request));
    await pumpFrames(tester);
    _expectRequest();
    expect(tester.widget<EditableText>(_field).controller.text, _comment);
    expect(harness.backend.sent.where((m) => m.hasAnswerAsk()), isEmpty);

    await tester.binding.handlePopRoute();
    await pumpFrames(tester);
    await tester.binding.handlePopRoute();
    await pumpFrames(tester);
    expect(_list, findsNothing);
    expect(find.byType(AgentView), findsOneWidget);
    expect(harness.page.value, AppPage.agent);
  });

  testWidgets('A notification opens its request; Back cancel keeps it and '
      'commit returns to the list', (tester) async {
    final harness = await _show(tester, fromList: false);
    harness.backend.needsYouCard.value = NeedsYouItem.entry('a', 1).key;
    harness.page.value = AppPage.inbox;
    await pumpFrames(tester);
    _expectRequest();

    expect(await _gesture('startBackGesture', 0), isTrue);
    await _gesture('updateBackGestureProgress', .65);
    await tester.pump();
    await _gesture('cancelBackGesture');
    await pumpFrames(tester);
    _expectRequest();

    expect(await _gesture('startBackGesture', 0), isTrue);
    await _gesture('commitBackGesture');
    await pumpFrames(tester);
    expect(_page, findsNothing);
    expect(_list, findsOneWidget);
    expect(find.text(_other), findsOneWidget);
  });

  testWidgets('The request menu consumes Back before the request page', (
    tester,
  ) async {
    await _show(tester, talk: true);
    _expectRequest();
    await tester.tap(find.bySemanticsLabel('More for this request'));
    await pumpFrames(tester);
    expect(find.text('Resolve'), findsOneWidget);
    expect(find.text('Go to conversation'), findsOneWidget);
    expect(find.text('Cancel'), findsOneWidget);
    await expectLater(tester, meetsGuideline(androidTapTargetGuideline));

    expect(await tester.binding.handlePopRoute(), isTrue);
    await pumpFrames(tester);
    expect(find.text('Cancel'), findsNothing);
    _expectRequest();
  });

  testWidgets('The dock stays above the IME, which consumes Back first', (
    tester,
  ) async {
    await _show(tester);
    _expectRequest();
    await tester.enterText(_field, _comment);
    await pumpFrames(tester);
    await expectLater(tester, meetsGuideline(androidTapTargetGuideline));
    tester.view.viewInsets = const FakeViewPadding(bottom: 320);
    await pumpFrames(tester);
    for (final control in [
      _field,
      _button('Reply'),
      _button('Approve'),
      _button('Dismiss'),
    ]) {
      expect(control.hitTestable(), findsOneWidget);
      expect(tester.getRect(control).bottom, lessThanOrEqualTo(852 - 320));
    }
    expect(find.text('Submit'), findsNothing);

    tester.testTextInput.log.clear();
    expect(await tester.binding.handlePopRoute(), isTrue);
    await tester.pump();
    expect(
      tester.testTextInput.log.map((call) => call.method),
      contains('TextInput.hide'),
    );
    _expectRequest();
    expect(tester.widget<EditableText>(_field).controller.text, _comment);

    tester.view.resetViewInsets();
    await tester.pump();
    expect(await tester.binding.handlePopRoute(), isTrue);
    await pumpFrames(tester);
    expect(_page, findsNothing);
    expect(_list, findsOneWidget);
  });

  testWidgets('An accepted approval returns to the list after its receipt', (
    tester,
  ) async {
    final harness = await _show(tester);
    _expectRequest();
    await tester.enterText(_field, _comment);
    await pumpFrames(tester);
    await tester.tap(_button('Approve'));
    await tester.pump();
    final sent = harness.backend.sent
        .singleWhere((m) => m.hasAnswerAsk())
        .answerAsk;
    expect(sent.text, _comment);
    expect(sent.dismiss, isFalse);
    expect(sent.reply, isFalse);
    expect(_page, findsOneWidget);

    harness.backend.entriesById['a/1'] = _ask(1, _request)
      ..askPerson.state = AskPersonState.ASK_PERSON_STATE_ANSWERED;
    final snapshot = harness.backend.workspace.workspace.deepCopy();
    snapshot.agents.single.waitingSeqs.remove(Int64(1));
    await harness.apply(tester, snapshot);
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 300));
    expect(_page, findsOneWidget);
    expect(_button('Approve'), findsNothing);
    await tester.pump(const Duration(milliseconds: 350));
    await pumpFrames(tester);
    expect(_page, findsNothing);
    expect(_list, findsOneWidget);
    expect(find.text(_other), findsOneWidget);
  });
}
