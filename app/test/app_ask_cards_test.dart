// Requests about apps: installing or updating one, and an app asking for
// a secret its setup needs. Claktory's headings from what the request
// carries, never the agent's title; the install's review as Install's
// form shows it; the secret in one hidden field, Save and Dismiss, never
// echoed.
import 'package:factory_app/ask_card.dart';
import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/decision.dart' show DecisionComment;
import 'package:factory_app/dictation.dart' show Dictation;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Workspace _workspace() => Workspace(
  projects: [Project(id: 'p1', name: 'Factory')],
  agents: [
    Agent(
      id: 'rivet',
      name: 'Rivet',
      projectId: 'p1',
      modelAvailable: true,
      status: AgentStatus.AGENT_STATUS_IDLE,
      waitingSeqs: [Int64(4)],
    ),
  ],
  selectedAgentId: 'rivet',
);

AppPermissions _weather({String installed = ''}) => AppPermissions(
  id: 'weather',
  name: 'Weather',
  version: '1.1.0',
  installedVersion: installed,
  description: 'Forecasts for your agents.',
  tier: AppTier.APP_TIER_LOCAL,
  hosts: ['api.weather.example'],
  added: installed.isEmpty ? [] : ['Reach api.weather.example.'],
  sha256: 'abc123',
);

Entry _install({
  bool update = false,
  AskPersonState state = AskPersonState.ASK_PERSON_STATE_PENDING,
  String actionError = '',
}) => Entry(
  seq: Int64(4),
  timestampMs: Int64(1004),
  askPerson: AskPerson(
    id: 'ask4',
    title: 'Install the weather thing',
    body: 'Old apps read this.',
    actionDescription: 'Rivet asks to install Weather from a file.',
    actionReason: 'June wants forecasts.',
    state: state,
    revision: 1,
    actionError: actionError,
    decidedMs: Int64(state == AskPersonState.ASK_PERSON_STATE_PENDING ? 0 : 9),
    appInstall: AppInstallProposal(
      permissions: _weather(installed: update ? '1.0.0' : ''),
      source: 'the file /Users/ana/Downloads/weather.clapp',
      update: update,
    ),
  ),
);

Entry _secret({
  List<String> hosts = const ['api.weather.example', 'weather.example'],
  AskPersonState state = AskPersonState.ASK_PERSON_STATE_PENDING,
}) => Entry(
  seq: Int64(4),
  timestampMs: Int64(1004),
  askPerson: AskPerson(
    id: 'ask4',
    title: 'Weather wants a key',
    body: 'Old apps read this.',
    actionDescription: 'Weather can send it to api.weather.example.',
    state: state,
    revision: 1,
    decidedMs: Int64(state == AskPersonState.ASK_PERSON_STATE_PENDING ? 0 : 9),
    appSecret: AppSecretEntry(
      appId: 'weather',
      appName: 'Weather',
      name: 'api_key',
      label: 'API key',
      description: 'Make one in your weather account.',
      hosts: hosts,
    ),
  ),
);

Future<Harness> _show(WidgetTester tester, Entry card) async {
  final harness = Harness(_workspace());
  harness.backend.transcript.load(
    Transcript(agentId: 'rivet', entries: [card]),
  );
  await harness.show(tester, size: const Size(1200, 1400));
  await settle(tester);
  return harness;
}

Finder _inCard(Finder finder) =>
    find.descendant(of: find.byType(AskPersonCard), matching: finder);

Finder get _field => _inCard(find.byType(EditableText));

void main() {
  group('install', () {
    testWidgets("Claktory's heading, never the title; what Approve does, "
        "Rivet's reason, and what the app can reach, from where", (
      tester,
    ) async {
      await _show(tester, _install());
      expect(find.text('Rivet asks to install an app'), findsOneWidget);
      expect(_inCard(find.text('Install Weather 1.1.0?')), findsOneWidget);
      expect(find.textContaining('the weather thing'), findsNothing);
      expect(find.textContaining('Old apps read this'), findsNothing);
      expect(
        _inCard(find.text('Rivet asks to install Weather from a file.')),
        findsOneWidget,
      );
      expect(_inCard(find.text("Rivet's reason")), findsOneWidget);
      expect(_inCard(find.text('Forecasts for your agents.')), findsOneWidget);
      expect(
        _inCard(find.text('From the file /Users/ana/Downloads/weather.clapp')),
        findsOneWidget,
      );
      expect(_inCard(find.text('It can reach')), findsOneWidget);
      expect(_inCard(find.text('api.weather.example')), findsOneWidget);
      expect(_inCard(find.text('Approve')), findsOneWidget);
      expect(_inCard(find.text('Reply')), findsNothing);
    });

    testWidgets("an update: from which version to which, and what's new", (
      tester,
    ) async {
      await _show(tester, _install(update: true));
      expect(find.text('Rivet asks to update an app'), findsOneWidget);
      expect(
        _inCard(find.text('Update Weather from 1.0.0 to 1.1.0?')),
        findsOneWidget,
      );
      expect(_inCard(find.text('New since version 1.0.0')), findsOneWidget);
    });

    testWidgets('Approve sends a plain approval; words go only with '
        'Dismiss, never as a reply', (tester) async {
      final harness = await _show(tester, _install());
      await tester.tap(find.text('Approve'));
      await settle(tester);
      final approved = harness.last.answerAsk;
      expect(
        (approved.seq.toInt(), approved.dismiss, approved.reply, approved.text),
        (4, false, false, ''),
      );
      await tester.enterText(
        _inCard(
          find.descendant(
            of: find.byType(DecisionComment),
            matching: find.byType(EditableText),
          ),
        ),
        'Not this week',
      );
      await tester.pump();
      expect(find.text('Your words go only with Dismiss.'), findsOneWidget);
      expect(
        tester.widget<Button>(find.widgetWithText(Button, 'Approve')).onPressed,
        isNull,
      );
      final before = harness.backend.sent.length;
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await settle(tester);
      expect(harness.backend.sent.length, before);
      await tester.tap(find.text('Dismiss'));
      await settle(tester);
      final dismissed = harness.last.answerAsk;
      expect((dismissed.dismiss, dismissed.text), (true, 'Not this week'));
    });

    testWidgets('installed: says so, the review folded away', (tester) async {
      await _show(
        tester,
        _install(state: AskPersonState.ASK_PERSON_STATE_ANSWERED),
      );
      expect(
        _inCard(find.textContaining('Installed', findRichText: true)),
        findsOneWidget,
      );
      expect(_inCard(find.text('It can reach')), findsNothing);
    });

    testWidgets("approved, but it couldn't be done: why, where Installed "
        'would be', (tester) async {
      const why =
          "Weather's file changed after this was asked, so nothing was "
          'installed. Ask Rivet for a new request.';
      await _show(
        tester,
        _install(
          state: AskPersonState.ASK_PERSON_STATE_ANSWERED,
          actionError: why,
        ),
      );
      expect(
        _inCard(find.textContaining(approvedNotDone, findRichText: true)),
        findsOneWidget,
      );
      expect(_inCard(find.text(why)), findsOneWidget);
      expect(
        _inCard(find.textContaining('Installed', findRichText: true)),
        findsNothing,
      );
    });

    test("a waiting request's line in Needs you is Claktory's heading", () {
      expect(askSummary(_install().askPerson), 'Install Weather 1.1.0?');
      expect(askSummary(_secret().askPerson), 'Weather asks for its API key');
    });
  });

  group('secret', () {
    testWidgets("Claktory's heading, the app's words and where the value "
        'can go; one hidden field, no comment, mic or files', (tester) async {
      await _show(tester, _secret());
      expect(find.text("Rivet asks for an app's secret"), findsOneWidget);
      expect(
        _inCard(find.text('Weather asks for its API key')),
        findsOneWidget,
      );
      expect(find.textContaining('wants a key'), findsNothing);
      expect(find.textContaining('Old apps read this'), findsNothing);
      expect(
        find.textContaining('Make one in your weather account.'),
        findsOneWidget,
      );
      expect(
        _inCard(
          find.text(
            'Weather can send it to: api.weather.example, weather.example.',
          ),
        ),
        findsOneWidget,
      );
      expect(
        _inCard(find.text('Weather can send it to api.weather.example.')),
        findsNothing,
      );
      expect(_field, findsOneWidget);
      expect(_inCard(find.byType(DecisionComment)), findsNothing);
      expect(_inCard(find.byType(Dictation)), findsNothing);
      final field = tester.widget<EditableText>(_field);
      expect(field.obscureText, isTrue);
      expect(field.autocorrect, isFalse);
      expect(field.enableSuggestions, isFalse);
      expect(
        tester.widget<Button>(find.widgetWithText(Button, 'Save')).onPressed,
        isNull,
      );
      expect(
        find.text('Kept in your secrets for Weather alone. No agent sees it.'),
        findsOneWidget,
      );
    });

    testWidgets("an app that can't reach the internet says so", (tester) async {
      await _show(tester, _secret(hosts: const []));
      expect(
        _inCard(find.text("Weather can't reach the internet.")),
        findsOneWidget,
      );
    });

    testWidgets('Save sends the value and the field empties; Return too, '
        'never while empty; the value never shows', (tester) async {
      final harness = await _show(tester, _secret());
      await tester.showKeyboard(_field);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await settle(tester);
      expect(harness.backend.sent.where((m) => m.hasAnswerAsk()), isEmpty);
      await tester.enterText(_field, '  sk-weather-1  ');
      await tester.pump();
      await tester.tap(find.text('Save'));
      await settle(tester);
      final answer = harness.last.answerAsk;
      expect(
        (answer.seq.toInt(), answer.text, answer.dismiss, answer.reply),
        (4, 'sk-weather-1', false, false),
      );
      expect(tester.widget<EditableText>(_field).controller.text, isEmpty);
      expect(find.textContaining('sk-weather-1'), findsNothing);
    });

    testWidgets("refused: the field keeps the value and the card says why", (
      tester,
    ) async {
      final harness = await _show(tester, _secret());
      harness.backend.refuse = "Claktory's vault is locked.";
      await tester.enterText(_field, 'sk-weather-1');
      await tester.pump();
      await tester.tap(find.text('Save'));
      await settle(tester);
      expect(find.text("Claktory's vault is locked."), findsOneWidget);
      expect(
        tester.widget<EditableText>(_field).controller.text,
        'sk-weather-1',
      );
    });

    testWidgets('Dismiss sends no words', (tester) async {
      final harness = await _show(tester, _secret());
      await tester.tap(find.text('Dismiss'));
      await settle(tester);
      final answer = harness.last.answerAsk;
      expect((answer.dismiss, answer.text), (true, ''));
    });

    testWidgets('answered: Saved or Dismissed, never the value', (
      tester,
    ) async {
      await _show(
        tester,
        _secret(state: AskPersonState.ASK_PERSON_STATE_ANSWERED),
      );
      expect(
        _inCard(find.textContaining('Saved', findRichText: true)),
        findsOneWidget,
      );
      expect(_field, findsNothing);
    });
  });
}
