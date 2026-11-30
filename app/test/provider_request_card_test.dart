// An admin agent's request about a model provider (ProviderRequest): each
// kind fact by fact (a usage reset, an agent moved onto a model billed per
// use, a sign-in, signing in again, an account removed), the agent's
// reason, Approve with the digest shown and Decline without
// (DecideProviderRequest), a sign-in approved here run here, a request
// changed since refused, and each decided state.
import 'package:factory_app/inbox.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/provider_request_card.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Workspace _workspace() => Workspace(
  agents: [
    Agent(id: 'rivet', name: 'Rivet', color: 'blue', modelAvailable: true),
    Agent(id: 'june', name: 'June', modelAvailable: true),
  ],
  selectedAgentId: 'rivet',
);

ProviderRequest _request(
  ProviderRequestKind kind, {
  ProviderRequestState state =
      ProviderRequestState.PROVIDER_REQUEST_STATE_PENDING,
  String secret = '',
  String method = 'oauth',
  double input = 3,
  double output = 15,
  String outcome = '',
  String error = '',
  bool replied = false,
}) => ProviderRequest(
  id: 'p1',
  kind: kind,
  askerId: 'rivet',
  reason: 'June is stuck at the weekly limit.',
  providerId: 'anthropic',
  providerName: 'Anthropic',
  accountId: 'a1',
  accountLabel: 'ana@example.com',
  reset: UsageReset(
    label: '5-hour reset',
    detail: 'Refills your 5-hour limit.',
    left: 1,
    total: 2,
    usable: true,
  ),
  agentId: 'june',
  agentName: 'June',
  modelFrom: 'Claude Opus 4.8',
  modelTo: 'anthropic/claude-opus-4-8',
  modelToName: 'Claude Opus 4.8 (API)',
  effortTo: 'high',
  meteredAccounts: ['Work credits'],
  priceInput: input,
  priceOutput: output,
  methodId: method,
  secretName: secret,
  secretVariable: secret.isEmpty ? '' : 'OPENROUTER_API_KEY',
  secretNotice: secret.isEmpty
      ? ''
      : 'Claktory signs in to OpenRouter with OpenRouter work '
            '(OPENROUTER_API_KEY): its value is sent to OpenRouter. Given to '
            'Rivet and Mike.',
  fallbacks: [
    ProviderFallback(
      agentId: 'june',
      agentName: 'June',
      fallsBackTo: 'Claude Sonnet 5',
    ),
    ProviderFallback(agentId: 'rivet', agentName: 'Rivet'),
    ProviderFallback(agentName: '3 chats', fallsBackTo: 'GPT-6 Sol'),
  ],
  state: state,
  outcome: outcome,
  error: error,
  replied: replied,
  digest: 'd-7',
  device: state == ProviderRequestState.PROVIDER_REQUEST_STATE_PENDING
      ? ''
      : "Matt's Mac",
);

Future<Harness> _card(WidgetTester tester, ProviderRequest request) async {
  final harness = Harness(_workspace());
  harness.backend.transcript.load(
    Transcript(
      agentId: 'rivet',
      entries: [Entry(seq: Int64(12), providerRequest: request)],
    ),
  );
  await harness.show(tester, size: const Size(1200, 1000));
  await settle(tester);
  return harness;
}

Future<void> _tap(WidgetTester tester, String text) async {
  await tester.ensureVisible(find.text(text).last);
  await settle(tester);
  await tester.tap(find.text(text).last);
  await settle(tester);
}

Finder _inCard(Finder finder) =>
    find.descendant(of: find.byType(ProviderRequestCard), matching: finder);

Finder _fact(String text) => _inCard(find.text(text, findRichText: true));

void main() {
  test('its line says what approving does, kind by kind', () {
    expect(
      [
        for (final kind in [
          ProviderRequestKind.PROVIDER_REQUEST_KIND_USE_RESET,
          ProviderRequestKind.PROVIDER_REQUEST_KIND_CONTINUE_METERED,
          ProviderRequestKind.PROVIDER_REQUEST_KIND_SIGN_IN,
          ProviderRequestKind.PROVIDER_REQUEST_KIND_RECONNECT,
          ProviderRequestKind.PROVIDER_REQUEST_KIND_REMOVE,
        ])
          providerRequestSummary(_request(kind)),
      ],
      [
        'Use a usage reset on Anthropic?',
        'Move June to Claude Opus 4.8 (API), billed per use?',
        'Sign in to Anthropic?',
        'Sign in to Anthropic again?',
        'Remove ana@example.com from Anthropic?',
      ],
    );
    expect(
      providerRequestSummary(
        _request(ProviderRequestKind.PROVIDER_REQUEST_KIND_SIGN_IN)
          ..addAccount = true,
      ),
      'Add an account to Anthropic?',
    );
  });

  test('a price of nothing on both sides is unknown', () {
    final metered = ProviderRequestKind.PROVIDER_REQUEST_KIND_CONTINUE_METERED;
    expect(
      providerPrice(_request(metered)),
      r'$3 per million tokens read, $15 per million written',
    );
    expect(
      providerPrice(_request(metered, input: 0.8, output: 4)),
      r'$0.80 per million tokens read, $4 per million written',
    );
    expect(
      providerPrice(_request(metered, input: 0, output: 0)),
      'Price unknown',
    );
  });

  testWidgets('a usage reset: the account, which reset, what it does and '
      "how many are left; the agent's reason", (tester) async {
    await _card(
      tester,
      _request(ProviderRequestKind.PROVIDER_REQUEST_KIND_USE_RESET),
    );
    expect(_inCard(find.text('Rivet asks')), findsOneWidget);
    expect(_fact('Account: ana@example.com'), findsOneWidget);
    expect(_fact('Reset: 5-hour reset'), findsOneWidget);
    expect(_inCard(find.text('Refills your 5-hour limit.')), findsOneWidget);
    expect(_inCard(find.text('1 of 2 left')), findsOneWidget);
    expect(_inCard(find.text("Rivet's reason")), findsOneWidget);
    expect(
      _inCard(find.text('June is stuck at the weekly limit.')),
      findsOneWidget,
    );
  });

  testWidgets('billed per use: the agent, from and to with the effort, who '
      'pays and the price', (tester) async {
    await _card(
      tester,
      _request(ProviderRequestKind.PROVIDER_REQUEST_KIND_CONTINUE_METERED),
    );
    expect(_fact('Agent: June'), findsOneWidget);
    expect(_fact('From: Claude Opus 4.8'), findsOneWidget);
    expect(
      _fact('To: Claude Opus 4.8 (API) (anthropic/claude-opus-4-8), high'),
      findsOneWidget,
    );
    expect(_fact('Billed to: Work credits'), findsOneWidget);
    expect(
      _fact(r'Price: $3 per million tokens read, $15 per million written'),
      findsOneWidget,
    );
  });

  testWidgets('a sign-in says how, and that it runs on this device; with a '
      'saved key, which one', (tester) async {
    await _card(
      tester,
      _request(ProviderRequestKind.PROVIDER_REQUEST_KIND_SIGN_IN),
    );
    expect(_fact('With: Your subscription'), findsOneWidget);
    expect(
      _inCard(find.textContaining('Once you approve, you sign in on this')),
      findsOneWidget,
    );
    await tester.pumpWidget(const SizedBox());
    await _card(
      tester,
      _request(
        ProviderRequestKind.PROVIDER_REQUEST_KIND_SIGN_IN,
        method: 'api_key',
        secret: 'OPENROUTER',
      ),
    );
    expect(_fact('With: An API key'), findsOneWidget);
    expect(
      _fact('Key: From your secrets: OPENROUTER (OPENROUTER_API_KEY)'),
      findsOneWidget,
    );
    expect(
      _inCard(
        find.text(
          'Claktory signs in to OpenRouter with OpenRouter work '
          '(OPENROUTER_API_KEY): its value is sent to OpenRouter. Given to '
          'Rivet and Mike.',
        ),
      ),
      findsOneWidget,
    );
  });

  testWidgets('signing in again names the account', (tester) async {
    await _card(
      tester,
      _request(ProviderRequestKind.PROVIDER_REQUEST_KIND_RECONNECT),
    );
    expect(_fact('Account: ana@example.com'), findsOneWidget);
  });

  testWidgets('removing an account: what each agent and the chats use then, '
      'or that they wait for a sign-in', (tester) async {
    await _card(
      tester,
      _request(ProviderRequestKind.PROVIDER_REQUEST_KIND_REMOVE),
    );
    expect(_fact('Account: ana@example.com'), findsOneWidget);
    expect(_inCard(find.text('•  June uses Claude Sonnet 5')), findsOneWidget);
    expect(_inCard(find.text('•  Rivet waits for a sign-in')), findsOneWidget);
    expect(_inCard(find.text('•  3 chats use GPT-6 Sol')), findsOneWidget);
  });

  testWidgets('Approve sends the digest shown; Decline none; words go as a '
      'reply', (tester) async {
    final harness = await _card(
      tester,
      _request(ProviderRequestKind.PROVIDER_REQUEST_KIND_REMOVE),
    );
    await _tap(tester, 'Approve');
    var decide = harness.last.decideProviderRequest;
    expect(
      (decide.agentId, decide.seq.toInt(), decide.approve, decide.digest),
      ('rivet', 12, true, 'd-7'),
    );
    await _tap(tester, 'Decline');
    decide = harness.last.decideProviderRequest;
    expect((decide.approve, decide.digest), (false, ''));
    await tester.enterText(
      _inCard(find.byType(EditableText)).first,
      'Keep it for now',
    );
    await settle(tester);
    await _tap(tester, 'Reply');
    decide = harness.last.decideProviderRequest;
    expect(
      (decide.approve, decide.reply, decide.comment),
      (false, true, 'Keep it for now'),
    );
  });

  testWidgets('a sign-in approved here starts here, as Settings → Providers '
      'does', (tester) async {
    final harness = await _card(
      tester,
      _request(ProviderRequestKind.PROVIDER_REQUEST_KIND_SIGN_IN),
    );
    harness.backend.providerSignInStart = ProviderSignInStart(
      providerId: 'anthropic',
      methodId: 'oauth',
      addAccount: true,
      requestId: 'p1',
    );
    await _tap(tester, 'Approve');
    final start = harness.last.startLogin;
    expect(
      (start.providerId, start.methodId, start.addAccount),
      ('anthropic', 'oauth', true),
    );
  });

  testWidgets('refused because it changed: says why, and can be approved '
      'again', (tester) async {
    final harness = await _card(
      tester,
      _request(ProviderRequestKind.PROVIDER_REQUEST_KIND_RECONNECT),
    );
    harness.backend.refuse =
        'This changed since you read it. Look at it again.';
    await _tap(tester, 'Approve');
    expect(
      _inCard(find.text('This changed since you read it. Look at it again.')),
      findsOneWidget,
    );
    harness.backend.refuse = null;
    await _tap(tester, 'Approve');
    expect(harness.last.decideProviderRequest.approve, isTrue);
  });

  testWidgets('decided: under way, done with what happened, failed with '
      'why, declined, replied and replaced', (tester) async {
    final kind = ProviderRequestKind.PROVIDER_REQUEST_KIND_SIGN_IN;
    for (final (request, said) in [
      (
        _request(
          kind,
          state: ProviderRequestState.PROVIDER_REQUEST_STATE_APPROVED,
        ),
        'Approved · under way',
      ),
      (
        _request(
          kind,
          state: ProviderRequestState.PROVIDER_REQUEST_STATE_DONE,
          outcome: 'Signed in to Anthropic as ana@example.com',
        ),
        'Signed in to Anthropic as ana@example.com',
      ),
      (
        _request(
          kind,
          state: ProviderRequestState.PROVIDER_REQUEST_STATE_FAILED,
          error: 'The sign-in never started.',
        ),
        "Approved, but it couldn't be done: The sign-in never started.",
      ),
      (
        _request(
          kind,
          state: ProviderRequestState.PROVIDER_REQUEST_STATE_DECLINED,
        ),
        'Declined',
      ),
      (
        _request(
          kind,
          state: ProviderRequestState.PROVIDER_REQUEST_STATE_DECLINED,
          replied: true,
        ),
        'Replied',
      ),
      (
        _request(
          kind,
          state: ProviderRequestState.PROVIDER_REQUEST_STATE_REPLACED,
        ),
        'Replaced by a newer request',
      ),
    ]) {
      expect(providerRequestOutcome(request), said);
    }
    await _card(
      tester,
      _request(
        kind,
        state: ProviderRequestState.PROVIDER_REQUEST_STATE_DONE,
        outcome: 'Signed in to Anthropic as ana@example.com',
      ),
    );
    expect(
      _inCard(find.textContaining("on Matt's Mac", findRichText: true)),
      findsOneWidget,
    );
    expect(_inCard(find.text('Approve')), findsNothing);
  });

  testWidgets('Needs you lists it with its line and its card', (tester) async {
    final harness = Harness(_workspace());
    final entry = Entry(
      seq: Int64(12),
      providerRequest: _request(
        ProviderRequestKind.PROVIDER_REQUEST_KIND_RECONNECT,
      ),
    );
    expect(
      waitingSummary(entry, harness.backend),
      'Sign in to Anthropic again?',
    );
    final card = waitingCard(entry, agentId: 'rivet');
    expect(card, isA<ProviderRequestCard>());
    expect((card! as ProviderRequestCard).seq, 12);
  });
}
