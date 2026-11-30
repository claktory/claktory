// Accounts agents make for the person in their browsers: the email they
// make them with, in Settings (empty, the Claktory account's), and History's
// record of each, with Remove the login while its login is saved.
import 'package:factory_app/errands/signup_email.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Workspace _workspace({String signupEmail = '', bool loginSaved = true}) =>
    Workspace(
      agents: [
        Agent(
          id: 'june',
          name: 'June',
          modelAvailable: true,
          status: AgentStatus.AGENT_STATUS_IDLE,
        ),
      ],
      account: ClaktoryAccount(email: 'ana@example.com'),
      settings: Settings(signupEmail: signupEmail),
      vault: VaultState(
        exists: true,
        unlocked: true,
        secrets: [
          if (loginSaved) SecretInfo(id: 's1', name: 'example.com login'),
        ],
      ),
    );

NeedsYouRecord _signedUp() => NeedsYouRecord(
  kind: NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_SIGN_UP,
  outcome: NeedsYouOutcome.NEEDS_YOU_OUTCOME_CHANGED,
  agentId: 'june',
  agentName: 'June',
  title: 'June made an account on example.com as ana@example.com',
  agentReason: 'To order the banners',
  askedMs: Int64(DateTime.now().millisecondsSinceEpoch - 60000),
  decidedMs: Int64(DateTime.now().millisecondsSinceEpoch - 60000),
  signUp: SignUpRecord(
    site: 'example.com',
    origin: 'https://example.com',
    identity: 'ana@example.com',
    secretId: 's1',
    secretName: 'example.com login',
  ),
);

Future<Harness> _history(WidgetTester tester, Workspace workspace) async {
  final harness = Harness(workspace)..backend.needsYouHistory = [_signedUp()];
  await harness.show(tester, size: const Size(1200, 900));
  await settle(tester);
  harness.page.value = AppPage.inbox;
  await settle(tester);
  await tester.tap(find.text('History'));
  await settle(tester);
  await settle(tester);
  return harness;
}

void main() {
  group('Email for sign-ups', () {
    Future<Harness> show(WidgetTester tester, Workspace workspace) async {
      final harness = Harness(workspace);
      await harness.show(
        tester,
        size: const Size(900, 600),
        home: Builder(
          builder: (context) =>
              SignupEmail(workspace: AppScope.of(context).workspace.workspace),
        ),
      );
      await settle(tester);
      return harness;
    }

    testWidgets("empty, it shows the Claktory account's email it stands for, "
        'and Save comes only once it changes', (tester) async {
      final harness = await show(tester, _workspace());
      expect(find.text('ana@example.com'), findsOneWidget);
      expect(find.text('Save'), findsNothing);
      await tester.enterText(find.byType(EditableText), ' sign-ups@ana.dev ');
      await settle(tester);
      await tester.tap(find.text('Save'));
      await settle(tester);
      final update = harness.backend.sent
          .lastWhere((m) => m.hasUpdateSettings())
          .updateSettings;
      expect(update.hasSignupEmail(), isTrue);
      expect(update.signupEmail, 'sign-ups@ana.dev');
    });

    testWidgets('cleared, Save sends it empty: back to the account email', (
      tester,
    ) async {
      final harness = await show(
        tester,
        _workspace(signupEmail: 'sign-ups@ana.dev'),
      );
      expect(find.text('sign-ups@ana.dev'), findsOneWidget);
      await tester.enterText(find.byType(EditableText), '');
      await settle(tester);
      await tester.tap(find.text('Save'));
      await settle(tester);
      final update = harness.backend.sent
          .lastWhere((m) => m.hasUpdateSettings())
          .updateSettings;
      expect(update.hasSignupEmail(), isTrue);
      expect(update.signupEmail, '');
    });

    testWidgets('refused, the reason shows under the field, which keeps '
        'what was typed', (tester) async {
      final harness = await show(tester, _workspace());
      harness.backend.refuse = '“ana” isn\'t an email address.';
      await tester.enterText(find.byType(EditableText), 'ana');
      await settle(tester);
      await tester.tap(find.text('Save'));
      await settle(tester);
      expect(find.text('“ana” isn\'t an email address.'), findsOneWidget);
      expect(
        tester.widget<EditableText>(find.byType(EditableText)).controller.text,
        'ana',
      );
    });

    testWidgets('with no Claktory account, the placeholder is an example', (
      tester,
    ) async {
      await show(tester, _workspace()..account = ClaktoryAccount());
      expect(find.text('you@example.com'), findsOneWidget);
    });
  });

  group("History's record of an account an agent made", () {
    testWidgets("Claktory's sentence, the agent's why, where its login is "
        'saved, and Remove the login', (tester) async {
      await _history(tester, _workspace());
      expect(
        find.text('June made an account on example.com as ana@example.com'),
        findsOneWidget,
      );
      expect(find.text('June: “To order the banners”'), findsOneWidget);
      expect(
        find.text('Its login is saved in Secrets as example.com login.'),
        findsOneWidget,
      );
      expect(find.text('Remove the login…'), findsOneWidget);
    });

    testWidgets('Remove the login asks first, then deletes the login and '
        'says so; the record stays', (tester) async {
      final harness = await _history(tester, _workspace());
      await tester.tap(find.text('Remove the login…'));
      await settle(tester);
      expect(find.text('Remove the login for example.com?'), findsOneWidget);
      expect(
        find.text(
          "Agents can't sign in to example.com as ana@example.com any more. "
          'The account on example.com stays; to close it, do that on the '
          'site.',
        ),
        findsOneWidget,
      );
      expect(harness.backend.sent.where((m) => m.hasDeleteSecret()), isEmpty);
      await tester.tap(find.text('Remove'));
      await settle(tester);
      expect(
        harness.backend.sent
            .lastWhere((m) => m.hasDeleteSecret())
            .deleteSecret
            .id,
        's1',
      );
      expect(find.text('Login removed.'), findsOneWidget);
      expect(find.text('Remove the login…'), findsNothing);
      expect(
        find.text('Its login is saved in Secrets as example.com login.'),
        findsNothing,
      );
      expect(
        find.text('June made an account on example.com as ana@example.com'),
        findsOneWidget,
      );
    });

    testWidgets('Cancel leaves the login as it is', (tester) async {
      final harness = await _history(tester, _workspace());
      await tester.tap(find.text('Remove the login…'));
      await settle(tester);
      await tester.tap(find.text('Cancel'));
      await settle(tester);
      expect(harness.backend.sent.where((m) => m.hasDeleteSecret()), isEmpty);
      expect(find.text('Remove the login…'), findsOneWidget);
    });

    testWidgets('its login gone from Secrets some other way: no button and '
        'nothing said of it', (tester) async {
      await _history(tester, _workspace(loginSaved: false));
      expect(
        find.text('June made an account on example.com as ana@example.com'),
        findsOneWidget,
      );
      expect(find.text('Remove the login…'), findsNothing);
      expect(find.textContaining('Secrets'), findsNothing);
      expect(find.text('Login removed.'), findsNothing);
    });
  });
}
