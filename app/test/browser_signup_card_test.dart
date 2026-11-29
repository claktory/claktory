// The signup card: an agent asks to make an account on a site
// (SecretRequest.signup). The email or username it proposed, to change;
// the password Claktory makes, its length to choose; that making it
// accepts the site's terms; and how sending the site's form went.
import 'package:factory_app/card_answer.dart' show UnderHead;
import 'package:factory_app/controls.dart' show TextField;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:factory_app/secrets.dart';
import 'package:factory_app/update.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Workspace _workspace() => Workspace(
  agents: [
    Agent(id: 'yukako', name: 'Yukako', color: 'pink', modelAvailable: true),
  ],
  selectedAgentId: 'yukako',
  settings: Settings(userName: 'Matt'),
  vault: VaultState(exists: true, unlocked: true),
);

SecretRequest _signup({
  SecretRequestState state = SecretRequestState.SECRET_REQUEST_STATE_PENDING,
  SecretLoginOutcome outcome =
      SecretLoginOutcome.SECRET_LOGIN_OUTCOME_UNSPECIFIED,
  String username = 'yukako@claktory.dev',
  bool email = true,
  String given = '',
  int revision = 1,
}) => SecretRequest(
  id: 'r1',
  agentId: 'yukako',
  state: state,
  reason: 'To post the launch for you.',
  newSecret: NewSecret(
    name: 'X login',
    variables: [
      SecretVariable(name: 'USERNAME'),
      SecretVariable(name: 'PASSWORD'),
    ],
  ),
  sites: ['https://x.com'],
  fillOnly: true,
  login: true,
  loginSite: 'x.com',
  loginOutcome: outcome,
  signup: true,
  signupUsername: username,
  signupEmail: email,
  revision: revision,
  password: PasswordSpec(
    length: 24,
    lowercase: true,
    uppercase: true,
    digits: true,
    symbols: true,
    requireEach: true,
    alphabetSize: 90,
    bits: 155.8,
    shortest: 16,
    longest: 64,
    bitsPerCharacter: 6.49,
  ),
  givenSecretId: given.isEmpty ? '' : 's1',
  givenSecretName: given,
  added: given.isNotEmpty,
  decidedMs: Int64(
    state == SecretRequestState.SECRET_REQUEST_STATE_PENDING ? 0 : 9,
  ),
);

Future<ValueNotifier<SecretRequest>> _show(
  WidgetTester tester,
  Harness harness,
  SecretRequest request, {
  bool underHead = false,
}) async {
  tester.view.physicalSize = const Size(1000, 1400);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  final shown = ValueNotifier(request);
  addTearDown(shown.dispose);
  await tester.pumpWidget(
    WidgetsApp(
      color: const Color(0xFF000000),
      builder: (context, _) => AppScope(
        backend: harness.backend,
        login: harness.login,
        page: harness.page,
        appBuild: AppBuild(
          version: 'dev',
          bundlePath: '/Applications/Factory.app',
          quit: () {},
          updater: harness.updater,
        ),
        drafts: harness.drafts,
        history: harness.history,
        connections: harness.connections,
        child: Overlay(
          initialEntries: [
            OverlayEntry(
              builder: (context) => SingleChildScrollView(
                padding: const EdgeInsets.all(24),
                child: ValueListenableBuilder(
                  valueListenable: shown,
                  builder: (context, request, _) {
                    final card = SecretRequestCard(
                      request,
                      key: const ValueKey('r1'),
                    );
                    return underHead ? UnderHead(child: card) : card;
                  },
                ),
              ),
            ),
          ],
        ),
      ),
    ),
  );
  await tester.pump();
  return shown;
}

Finder _field(String label) => find.byWidgetPredicate(
  (widget) => widget is TextField && widget.semanticsLabel == label,
);

List<DecideSecretRequest> _decided(Harness harness) => [
  for (final message in harness.backend.sent)
    if (message.hasDecideSecretRequest()) message.decideSecretRequest,
];

void main() {
  testWidgets('says who asks to make an account where, with the email it '
      'proposed to change, the password Claktory makes and the terms; Make '
      'account sends the email and the length, never a password', (
    tester,
  ) async {
    final harness = Harness(_workspace());
    await _show(tester, harness, _signup());
    expect(
      find.text('Yukako asks to make an account on x.com', findRichText: true),
      findsOneWidget,
    );
    expect(find.text('To post the launch for you.'), findsOneWidget);
    expect(find.text('Email'), findsOneWidget);
    expect(
      tester.widget<TextField>(_field('Email for x.com')).controller.text,
      'yukako@claktory.dev',
    );
    expect(
      find.text('A 24-character password: letters, digits and symbols'),
      findsOneWidget,
    );
    expect(find.text('Strength: very strong'), findsOneWidget);
    expect(find.text('Saved as X login'), findsOneWidget);
    expect(
      find.text("Making the account also accepts x.com's terms for you."),
      findsOneWidget,
    );
    expect(
      find.text(
        'Claktory makes the password and types it on x.com only. No one '
        'ever sees it, Yukako included.',
      ),
      findsOneWidget,
    );
    expect(find.text('Password'), findsNothing);

    await tester.enterText(_field('Email for x.com'), ' matt@claktory.dev ');
    await tester.tap(find.bySemanticsLabel('Longer'));
    await tester.pump();
    expect(find.textContaining('25-character'), findsOneWidget);
    await tester.tap(find.text('Make account'));
    await pumpFrames(tester);
    final decided = _decided(harness).single;
    expect(decided.approve, isTrue);
    expect(decided.revision, 1);
    expect(decided.secretId, isEmpty);
    expect(decided.name, 'X login');
    expect(decided.passwordLength, 25);
    expect(
      [for (final entry in decided.entries) (entry.variable, entry.value)],
      [('USERNAME', 'matt@claktory.dev')],
    );
  });

  testWidgets('a username field when the page asks for one; Make account '
      'is off while it is empty', (tester) async {
    final harness = Harness(_workspace());
    await _show(tester, harness, _signup(username: 'yukako', email: false));
    expect(find.text('Username'), findsOneWidget);
    await tester.enterText(_field('Username for x.com'), '  ');
    await tester.pump();
    await tester.tap(find.text('Make account'));
    await pumpFrames(tester);
    expect(_decided(harness), isEmpty);
  });

  testWidgets("the agent's new proposal replaces its old one, never what "
      'the person typed', (tester) async {
    final harness = Harness(_workspace());
    final shown = await _show(tester, harness, _signup());
    shown.value = _signup(username: 'yukako+x@claktory.dev', revision: 2);
    await tester.pump();
    expect(
      tester.widget<TextField>(_field('Email for x.com')).controller.text,
      'yukako+x@claktory.dev',
    );
    await tester.enterText(_field('Email for x.com'), 'matt@claktory.dev');
    shown.value = _signup(username: 'yukako+y@claktory.dev', revision: 3);
    await tester.pump();
    expect(
      tester.widget<TextField>(_field('Email for x.com')).controller.text,
      'matt@claktory.dev',
    );
    await tester.tap(find.text('Make account'));
    await pumpFrames(tester);
    expect(_decided(harness).single.revision, 3);
  });

  testWidgets('the site showed its form again: open again with what it '
      'used, a danger line, and trying again keeps the same login', (
    tester,
  ) async {
    final harness = Harness(_workspace());
    await _show(
      tester,
      harness,
      _signup(
        outcome: SecretLoginOutcome.SECRET_LOGIN_OUTCOME_REFUSED,
        given: 'X login',
      ),
    );
    expect(
      find.text(
        "x.com didn't make the account. Check the email and try again.",
      ),
      findsOneWidget,
    );
    expect(
      find.text(
        'Trying again saves a new password in your X login, with this email.',
      ),
      findsOneWidget,
    );
    expect(find.text('Edit'), findsNothing);
    await tester.tap(find.text('Make account'));
    await pumpFrames(tester);
    expect(_decided(harness).single.name, 'X login');
  });

  testWidgets('approved: signing up, then made, a code next, or unclear', (
    tester,
  ) async {
    final harness = Harness(_workspace());
    SecretRequest approved(SecretLoginOutcome outcome) => _signup(
      state: SecretRequestState.SECRET_REQUEST_STATE_GRANTED,
      outcome: outcome,
      given: 'X login',
    );
    final shown = await _show(
      tester,
      harness,
      approved(SecretLoginOutcome.SECRET_LOGIN_OUTCOME_SIGNING_IN),
    );
    expect(
      find.textContaining('Signing up on x.com…', findRichText: true),
      findsOneWidget,
    );
    expect(find.text('Make account'), findsNothing);
    shown.value = approved(SecretLoginOutcome.SECRET_LOGIN_OUTCOME_SIGNED_IN);
    await tester.pump();
    expect(
      find.textContaining(
        'Account made on x.com · Saved as X login',
        findRichText: true,
      ),
      findsOneWidget,
    );
    shown.value = approved(SecretLoginOutcome.SECRET_LOGIN_OUTCOME_CODE_NEXT);
    await tester.pump();
    expect(
      find.textContaining(
        'Saved as X login. x.com asks for a code next.',
        findRichText: true,
      ),
      findsOneWidget,
    );
    shown.value = approved(SecretLoginOutcome.SECRET_LOGIN_OUTCOME_UNSPECIFIED);
    await tester.pump();
    expect(
      find.textContaining(
        "Saved as X login. It's not clear whether x.com made the account.",
        findRichText: true,
      ),
      findsOneWidget,
    );
  });

  testWidgets('under a head that names Yukako, the title says what it asks '
      'without her name again', (tester) async {
    final harness = Harness(_workspace());
    await _show(tester, harness, _signup(), underHead: true);
    expect(
      find.text('Asks to make an account on x.com', findRichText: true),
      findsOneWidget,
    );
    expect(find.textContaining('Yukako asks'), findsNothing);
  });

  test("Needs you's line says it's an account to make", () {
    expect(
      secretRequestSummary(_signup(), _workspace()),
      'Asks to make an account on x.com',
    );
  });
}
