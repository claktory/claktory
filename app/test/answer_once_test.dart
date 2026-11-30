// A card's answer goes once: pressed again while it's on its way, or while
// its Claktory holds it for Undo, nothing more is sent, wherever the card
// shows and whatever its kind; a refused answer can be made again, and so
// can one taken back with Undo.
import 'dart:async';

import 'package:factory_app/backend.dart';
import 'package:factory_app/needs_you_focus.dart' show focusEnded, heldCopy;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Workspace _workspace() => Workspace(
  agents: [
    Agent(
      id: 'june',
      name: 'June',
      color: 'pink',
      modelAvailable: true,
      waitingSeqs: [Int64(7)],
    ),
  ],
  selectedAgentId: 'june',
  settings: Settings(userName: 'Matt'),
  vault: VaultState(exists: true, unlocked: true),
);

Entry _ask(AskPerson ask) => Entry(
  seq: Int64(7),
  timestampMs: Int64(1000),
  askPerson: ask
    ..id = 'q7'
    ..state = AskPersonState.ASK_PERSON_STATE_PENDING,
);

final _kinds = <String, (Entry, String)>{
  'plain': (_ask(AskPerson(title: 'Order the banners?')), 'Approve'),
  'choices': (
    _ask(AskPerson(title: 'Which colour?', choices: ['Red', 'Blue'])),
    'Red',
  ),
  'Execute': (
    _ask(
      AskPerson(
        title: 'List the build folder',
        command: AskCommand(command: 'ls -la', cwd: '/Users/me/factory'),
      ),
    ),
    'Execute',
  ),
  'final Done': (
    _ask(
      AskPerson(
        title: 'Turn it on',
        steps: [AskStep(text: 'Open System Settings')],
      ),
    ),
    'Done',
  ),
  'proposal': (
    Entry(
      seq: Int64(7),
      timestampMs: Int64(1000),
      proposal: Proposal(
        id: 'p7',
        text: 'Add a fourth backend agent.',
        state: ProposalState.PROPOSAL_STATE_PENDING,
      ),
    ),
    'Approve',
  ),
  'secret': (
    Entry(
      seq: Int64(7),
      timestampMs: Int64(1000),
      secretRequest: SecretRequest(
        id: 'r1',
        agentId: 'june',
        secretName: 'Resend',
        newSecret: NewSecret(
          name: 'Resend',
          variables: [SecretVariable(name: 'RESEND_API_KEY')],
        ),
        reason: 'To send the launch email.',
        state: SecretRequestState.SECRET_REQUEST_STATE_PENDING,
      ),
    ),
    'Dismiss',
  ),
};

bool _decision(ClientMessage message) =>
    message.hasAnswerAsk() ||
    message.hasDecideProposal() ||
    message.hasDecideSecretRequest();

AnswerHeld _hold() => AnswerHeld(
  id: 'h1',
  deliverAtMs: Int64(
    DateTime.now().add(const Duration(seconds: 6)).millisecondsSinceEpoch,
  ),
);

Future<Harness> _show(WidgetTester tester, Entry card) async {
  tester.view.physicalSize = const Size(1200, 1400);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  final harness = Harness(_workspace());
  harness.backend.transcript.load(Transcript(agentId: 'june', entries: [card]));
  await harness.show(tester);
  await settle(tester);
  return harness;
}

Future<void> _press(WidgetTester tester, String label) async {
  final button = find.text(label).last;
  await tester.ensureVisible(button);
  await tester.tap(button, warnIfMissed: false);
  await tester.pump();
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('held, a receipt says what was pressed, never what has yet to '
      'happen', () {
    String said(Entry entry, ClientMessage request) =>
        focusEnded(heldCopy(entry, request), here: true, who: 'June');
    final (secret, _) = _kinds['secret']!;
    final (proposal, _) = _kinds['proposal']!;
    final (command, _) = _kinds['Execute']!;
    expect(
      said(
        secret,
        ClientMessage(
          decideSecretRequest: DecideSecretRequest(requestId: 'r1'),
        ),
      ),
      'Dismissed',
    );
    expect(
      said(
        secret,
        ClientMessage(
          decideSecretRequest: DecideSecretRequest(
            requestId: 'r1',
            approve: true,
            approveOnly: true,
          ),
        ),
      ),
      'Approved',
    );
    expect(
      said(
        proposal,
        ClientMessage(decideProposal: DecideProposal(proposalId: 'p7')),
      ),
      'Dismissed',
    );
    expect(
      said(
        proposal,
        ClientMessage(
          decideProposal: DecideProposal(proposalId: 'p7', approve: true),
        ),
      ),
      'Approved',
    );
    final execute = ClientMessage(
      answerAsk: AnswerAsk(seq: Int64(7), confirmed: true),
    );
    expect(said(command, execute), 'Will run');
    final ran = command.deepCopy()
      ..askPerson.state = AskPersonState.ASK_PERSON_STATE_ANSWERED
      ..askPerson.command.run = CommandRun(
        state: CommandRunState.COMMAND_RUN_STATE_EXITED,
      );
    expect(focusEnded(ran, here: true, who: 'June'), 'Ran');
    final use = Entry(seq: Int64(9), secretApproval: SecretApproval());
    expect(
      said(
        use,
        ClientMessage(
          decideSecretApproval: DecideSecretApproval(seq: Int64(9)),
        ),
      ),
      'Not allowed',
    );
  });

  for (final MapEntry(key: kind, value: (card, label)) in _kinds.entries) {
    testWidgets('$kind: pressed again while its answer is on its way, then '
        'while it is held, nothing more is sent', (tester) async {
      final harness = await _show(tester, card);
      final backend = harness.backend;
      final reply = Completer<void>();
      backend
        ..answerAfter = reply.future
        ..heldAs = ((message) => _decision(message) ? _hold() : null);
      await _press(tester, label);
      await _press(tester, label);
      expect(backend.sent.where(_decision), hasLength(1));
      reply.complete();
      await settle(tester);
      backend.answerAfter = null;
      // Held for Undo: the card takes nothing.
      expect(backend.heldHere.value, hasLength(1));
      await _press(tester, label);
      await settle(tester);
      expect(backend.sent.where(_decision), hasLength(1));
      // Undone, it can be answered again.
      await backend.undoAnswer('h1');
      backend.heldAs = null;
      await settle(tester);
      await _press(tester, label);
      await settle(tester);
      expect(backend.sent.where(_decision), hasLength(2));
    });
  }

  group("the card's answer, wherever it's sent from", () {
    late RecordingBackend backend;
    setUp(() => backend = Harness(_workspace()).backend);

    test('the same answer again while it is on its way joins it', () async {
      final reply = Completer<void>();
      backend.answerAfter = reply.future;
      final first = backend.answerAsk('june', 7);
      final second = backend.answerAsk('june', 7);
      expect(backend.sent, hasLength(1));
      expect(backend.isAnswering(entryCard('june', 7)), isTrue);
      reply.complete();
      await Future.wait([first, second]);
      expect(backend.isAnswering(entryCard('june', 7)), isFalse);
    });

    test('refused, it can be made again', () async {
      backend.refuse = 'This card changed. Look at it again.';
      await expectLater(
        backend.decideProposal('june', 'p7', approve: true),
        throwsA(isA<RequestFailure>()),
      );
      expect(
        backend.isAnswering(proposalCard(agentId: 'june', id: 'p7')),
        isFalse,
      );
      backend.refuse = null;
      await backend.decideProposal('june', 'p7', approve: true);
      expect(backend.sent.where((m) => m.hasDecideProposal()), hasLength(2));
    });

    test('held, another answer to the card is refused, saying the first is '
        'on its way, with nothing sent; a reply still goes', () async {
      backend.heldAs = (message) =>
          message.hasDecideSecretRequest() && !message.decideSecretRequest.reply
          ? _hold()
          : null;
      await backend.decideSecretRequest('june', 'r1', approve: false);
      await expectLater(
        backend.decideSecretRequest('june', 'r1', approve: true),
        throwsA(
          isA<RequestFailure>().having(
            (f) => f.message,
            'message',
            answerOnItsWay,
          ),
        ),
      );
      await backend.decideSecretRequest(
        'june',
        'r1',
        approve: false,
        reply: true,
        comment: 'Which account?',
      );
      expect(backend.sent.where((m) => m.hasDecideSecretRequest()), [
        isA<ClientMessage>().having(
          (m) => m.decideSecretRequest.reply,
          'reply',
          false,
        ),
        isA<ClientMessage>().having(
          (m) => m.decideSecretRequest.reply,
          'reply',
          true,
        ),
      ]);
    });

    test("a procedure's next step isn't held up by the one before", () async {
      await backend.answerAsk('june', 7, step: 0);
      await backend.answerAsk('june', 7, step: 1);
      expect(backend.sent.map((m) => m.answerAsk.step), [0, 1]);
    });
  });
}
