// Pipe cards under a Needs you head (UnderHead): the approval's settings
// folded into a box with Change…, a paused pipe's last messages, a held
// message's trailing row, and an agent's use of a secret saying when it
// expires.
import 'package:clock/clock.dart';
import 'package:factory_app/card_answer.dart'
    show AnswerDock, CardAnswer, UnderHead;
import 'package:factory_app/command_card.dart' show CommandBlock;
import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/pipes.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Pipe _pipe({PipeState state = PipeState.PIPE_STATE_APPROVAL}) => Pipe(
  id: 'pipe1',
  name: 'Acme launch',
  projectId: 'p1',
  state: state,
  digits: '4821',
  suggestedLiaisonName: 'Kai',
  peer: PipePeer(
    ownerName: 'Ana',
    claktoryName: "Ana's Claktory",
    projectName: 'Orders',
  ),
);

Workspace _workspace(Pipe pipe) => Workspace(
  projects: [Project(id: 'p1', name: 'Bakery')],
  agents: [
    Agent(id: 'june', name: 'June', projectId: 'p1', modelAvailable: true),
    Agent(id: 'omar', name: 'Omar', projectId: 'p1', modelAvailable: true),
  ],
  pipes: [pipe],
);

PipeMessage _message(
  int seq,
  String text, {
  PipeAuthorKind kind = PipeAuthorKind.PIPE_AUTHOR_KIND_THEIR_AGENT,
  PipeMessageState state = PipeMessageState.PIPE_MESSAGE_STATE_DELIVERED,
}) => PipeMessage(
  seq: Int64(seq),
  text: text,
  author: PipeAuthor(kind: kind, name: 'Bo', agentId: 'june'),
  state: state,
  timestampMs: Int64(DateTime(2026, 11, 28, 9, seq).millisecondsSinceEpoch),
);

Future<Harness> _show(
  WidgetTester tester,
  Pipe pipe,
  Widget Function(Pipe pipe) card, {
  Size size = const Size(1200, 900),
  bool underHead = true,
}) async {
  final harness = Harness(_workspace(pipe));
  await harness.show(
    tester,
    size: size,
    home: ListenableBuilder(
      listenable: harness.backend.workspace,
      builder: (context, _) => SingleChildScrollView(
        child: Align(
          alignment: Alignment.topLeft,
          child: SizedBox(
            width: size.width < 500 ? size.width : 440,
            child: Builder(
              builder: (context) {
                final shown = card(
                  harness.backend.workspace.workspace.pipes.single,
                );
                return underHead ? UnderHead(child: shown) : shown;
              },
            ),
          ),
        ),
      ),
    ),
  );
  await settle(tester);
  return harness;
}

Button _button(WidgetTester tester, String label) => tester.widget<Button>(
  find.byWidgetPredicate((w) => w is Button && w.label == label),
);

void main() {
  group('someone wants to connect, under a head', () {
    Widget card(Pipe pipe) => PipeApprovalCard(pipe: pipe, inline: true);

    testWidgets('the title once, the digits, then the settings folded into '
        'one box in the form\'s words; Decline filled', (tester) async {
      await _show(tester, _pipe(), card);
      expect(find.text('Ana wants to connect'), findsOneWidget);
      expect(find.text('Orders with your Bakery'), findsOneWidget);
      expect(
        find.text('Lead: Kai, a new agent that only works on this pipe'),
        findsOneWidget,
      );
      expect(find.text('Other agents: none'), findsOneWidget);
      expect(
        find.text('Review: none, messages go straight through'),
        findsOneWidget,
      );
      // Folded: none of the form shows.
      expect(find.text('Who may use it'), findsNothing);
      expect(_button(tester, 'Change…').filled, isTrue);
      expect(_button(tester, 'Decline').filled, isTrue);
      // The digits come before the box.
      expect(
        tester
            .getTopLeft(
              find.text(
                'Lead: Kai, a new agent that only works '
                'on this pipe',
              ),
            )
            .dy,
        greaterThan(
          tester.getTopLeft(find.textContaining('Approve only if')).dy,
        ),
      );
    });

    testWidgets('Change… opens the form in place; Done folds it with the new '
        'lines, and Approve sends what the form says', (tester) async {
      final harness = await _show(tester, _pipe(), card);
      await tester.tap(find.text('Change…'));
      await settle(tester);
      expect(find.text('Who may use it'), findsOneWidget);
      await tester.tap(find.text('Omar'));
      await tester.pump();
      final incoming = find.text(
        'Review messages before your agents read them',
      );
      await tester.ensureVisible(incoming);
      await tester.tap(incoming);
      await tester.pump();
      await tester.ensureVisible(find.text('Done'));
      await tester.tap(find.text('Done'));
      await settle(tester);
      expect(find.text('Who may use it'), findsNothing);
      expect(find.text('Other agents: Omar'), findsOneWidget);
      expect(find.text('Review: messages coming in'), findsOneWidget);
      await tester.ensureVisible(find.text('Approve'));
      await tester.tap(find.text('Approve'));
      await settle(tester);
      final approve = harness.last.approvePipe;
      expect(approve.approve, isTrue);
      expect(approve.memberIds, ['omar']);
      expect(approve.liaisonName, 'Kai');
      expect(approve.reviewIncoming, isTrue);
    });

    testWidgets('on a phone, Change… opens a tall sheet: Cancel drops what '
        'was changed in it, Done keeps it', (tester) async {
      final harness = await _show(
        tester,
        _pipe(),
        card,
        size: const Size(390, 844),
      );
      Future<void> changeOmar(String close) async {
        await tester.ensureVisible(find.text('Change…'));
        await tester.tap(find.text('Change…'));
        await pumpFrames(tester);
        expect(find.text('Pipe settings'), findsOneWidget);
        await tester.tap(find.text('Omar'));
        await tester.pump();
        await tester.tap(find.text(close));
        await pumpFrames(tester);
        expect(find.text('Pipe settings'), findsNothing);
      }

      await changeOmar('Cancel');
      expect(find.text('Other agents: none'), findsOneWidget);
      await changeOmar('Done');
      expect(find.text('Other agents: Omar'), findsOneWidget);
      await tester.ensureVisible(find.text('Approve'));
      await tester.tap(find.text('Approve'));
      await settle(tester);
      expect(harness.last.approvePipe.memberIds, ['omar']);
    });

    testWidgets('from where edits would be lost, Change… leaves, and the '
        "pipe's own view opens with its settings open", (tester) async {
      var left = 0;
      final harness = await _show(
        tester,
        _pipe(),
        (pipe) => PipeApprovalCard(
          pipe: pipe,
          inline: true,
          leaveForChange: () => left++,
        ),
      );
      await tester.tap(find.text('Change…'));
      await settle(tester);
      expect(left, 1);
      // Not opened where it would be lost.
      expect(find.text('Who may use it'), findsNothing);
      expect(
        harness.backend.sent.any(
          (sent) => sent.hasSelectPipe() && sent.selectPipe.pipeId == 'pipe1',
        ),
        isTrue,
      );
      // The pipe's view, built as it opens, has its settings open.
      await harness.apply(
        tester,
        _workspace(_pipe())..selectedPipeId = 'pipe1',
      );
      await harness.show(tester, size: const Size(1400, 900));
      await settle(tester);
      expect(find.text('Who may use it'), findsOneWidget);
    });
  });

  testWidgets('a paused pipe shows its last three messages, quoted, Read it '
      'all in the pipe, and Continue alone at the end', (tester) async {
    final pipe = _pipe(state: PipeState.PIPE_STATE_PAUSED)
      ..paused = PipePause.PIPE_PAUSE_LOOP
      ..loopMessages.addAll([
        _message(4, 'Can you send the menu?'),
        _message(
          5,
          'Here it is.',
          kind: PipeAuthorKind.PIPE_AUTHOR_KIND_MY_AGENT,
        ),
        _message(6, 'Thanks, and the prices?'),
      ]);
    final harness = await _show(
      tester,
      pipe,
      (pipe) => PipeLoopCard(pipe: pipe),
    );
    expect(
      find.text('Paused: agents kept talking on their own'),
      findsOneWidget,
    );
    expect(
      find.text(
        'Claktory paused it so they don’t go on without you or Ana. Their '
        'last messages:',
      ),
      findsOneWidget,
    );
    for (final text in [
      'Can you send the menu?',
      'Here it is.',
      'Thanks, and the prices?',
    ]) {
      expect(find.text(text), findsOneWidget);
    }
    // Oldest first.
    expect(
      tester.getTopLeft(find.text('Can you send the menu?')).dy,
      lessThan(tester.getTopLeft(find.text('Thanks, and the prices?')).dy),
    );
    expect(find.text('They pick up where they left off.'), findsOneWidget);
    expect(find.text('Continue'), findsOneWidget);
    // Quoted, never decided on.
    expect(find.text('Discard'), findsNothing);
    await tester.tap(find.text('Read it all in the pipe'));
    await settle(tester);
    expect(
      harness.backend.sent.any(
        (sent) => sent.hasSelectPipe() && sent.selectPipe.pipeId == 'pipe1',
      ),
      isTrue,
    );
  });

  testWidgets('a paused pipe in Needs you, under no head of its own, quotes '
      'its last messages too', (tester) async {
    final pipe = _pipe(state: PipeState.PIPE_STATE_PAUSED)
      ..paused = PipePause.PIPE_PAUSE_LOOP
      ..loopMessages.addAll([
        _message(4, 'Can you send the menu?'),
        _message(5, 'Thanks, and the prices?'),
      ]);
    await _show(
      tester,
      pipe,
      (pipe) => PipeLoopCard(pipe: pipe),
      underHead: false,
    );
    // Needs you's row says it paused; the card goes on from there.
    expect(find.text('Paused: agents kept talking on their own'), findsNothing);
    expect(find.textContaining('Read what they said'), findsNothing);
    expect(
      find.text(
        'Claktory paused it so they don’t go on without you or Ana. Their '
        'last messages:',
      ),
      findsOneWidget,
    );
    expect(find.text('They pick up where they left off.'), findsOneWidget);
    expect(find.text('Can you send the menu?'), findsOneWidget);
    expect(find.text('Thanks, and the prices?'), findsOneWidget);
    expect(find.text('Read it all in the pipe'), findsOneWidget);
    expect(
      tester.getTopLeft(find.text('Thanks, and the prices?')).dy,
      lessThan(tester.getTopLeft(find.text('Continue')).dy),
    );
  });

  testWidgets('a paused pipe on a stage of its own leaves Continue to the '
      "stage's foot, and it continues the pipe", (tester) async {
    final answer = ValueNotifier<CardAnswer?>(null);
    addTearDown(answer.dispose);
    final pipe = _pipe(state: PipeState.PIPE_STATE_PAUSED)
      ..paused = PipePause.PIPE_PAUSE_LOOP;
    final harness = await _show(
      tester,
      pipe,
      (pipe) => AnswerDock(
        answer: answer,
        bare: true,
        child: PipeLoopCard(pipe: pipe),
      ),
      size: const Size(393, 852),
    );
    await tester.pump();
    expect(find.widgetWithText(Button, 'Continue'), findsNothing);
    expect((answer.value?.yes, answer.value?.rowDocked), ('Continue', true));
    await answer.value!.onYes!();
    expect(
      harness.backend.sent.any(
        (sent) =>
            sent.hasSetPipeState() &&
            sent.setPipeState.action == PipeAction.PIPE_ACTION_RESUME,
      ),
      isTrue,
    );
  });

  testWidgets('a paused pipe with no messages to quote says only why', (
    tester,
  ) async {
    final pipe = _pipe(state: PipeState.PIPE_STATE_PAUSED)
      ..paused = PipePause.PIPE_PAUSE_LOOP;
    await _show(tester, pipe, (pipe) => PipeLoopCard(pipe: pipe));
    expect(
      find.text('Claktory paused it so they don’t go on without you or Ana.'),
      findsOneWidget,
    );
    expect(find.text('Read it all in the pipe'), findsNothing);
  });

  for (final incoming in [true, false]) {
    testWidgets('a held ${incoming ? 'incoming' : 'outgoing'} message asks '
        'once, its bubble, then Discard (filled) and '
        '${incoming ? 'Let in' : 'Send'} at the trailing end', (tester) async {
      final message = _message(
        9,
        'Our prices are attached.',
        kind: incoming
            ? PipeAuthorKind.PIPE_AUTHOR_KIND_THEIR_AGENT
            : PipeAuthorKind.PIPE_AUTHOR_KIND_MY_AGENT,
        state: incoming
            ? PipeMessageState.PIPE_MESSAGE_STATE_HELD_INCOMING
            : PipeMessageState.PIPE_MESSAGE_STATE_HELD,
      );
      final harness = await _show(
        tester,
        _pipe(state: PipeState.PIPE_STATE_OPEN),
        (pipe) => PipeHeldCard(pipe: pipe, message: message),
      );
      expect(
        find.text(
          incoming
              ? "Let in a message from Ana's Claktory?"
              : "Send this message to Ana's Claktory?",
        ),
        findsOneWidget,
      );
      expect(find.text('Our prices are attached.'), findsOneWidget);
      final yes = incoming ? 'Let in' : 'Send';
      expect(_button(tester, 'Discard').filled, isTrue);
      expect(_button(tester, yes).primary, isTrue);
      // The row at the trailing end: the yes last, at the right.
      expect(
        tester.getTopRight(find.text(yes)).dx,
        greaterThan(tester.getTopRight(find.text('Discard')).dx),
      );
      expect(tester.getTopRight(find.text(yes)).dx, greaterThan(380));
      await tester.tap(find.text(yes));
      await settle(tester);
      final decided = harness.last.decidePipeMessage;
      expect(decided.seq.toInt(), 9);
      expect(decided.allow, isTrue);
    });
  }

  testWidgets('an unanswered message: the title once, and Pipe settings… '
      'filled while no agent leads the pipe', (tester) async {
    await _show(
      tester,
      _pipe(state: PipeState.PIPE_STATE_OPEN),
      (pipe) =>
          PipeUnansweredCard(pipe: pipe, message: _message(3, 'Anyone there?')),
    );
    expect(find.text('No one answers this pipe'), findsOneWidget);
    expect(find.text('Anyone there?'), findsOneWidget);
    expect(_button(tester, 'Pipe settings…').filled, isTrue);
  });

  group('an agent wants to use a secret', () {
    SecretApproval approval(DateTime? expires) => SecretApproval(
      agentId: 'june',
      secretNames: ['Hetzner'],
      command: 'hcloud server list',
      state: SecretApprovalState.SECRET_APPROVAL_STATE_PENDING,
      expiresMs: Int64(expires?.millisecondsSinceEpoch ?? 0),
    );

    Future<void> show(WidgetTester tester, SecretApproval approval) async {
      final harness = Harness(_workspace(_pipe()));
      await harness.show(
        tester,
        home: Align(
          alignment: Alignment.topLeft,
          child: SizedBox(
            width: 440,
            child: SecretApprovalCard(approval, seq: 7),
          ),
        ),
      );
      await settle(tester);
    }

    test('when it expires: said once under 3 hours are left', () {
      final now = DateTime(2026, 11, 28, 12);
      int at(Duration left) => now.add(left).millisecondsSinceEpoch;
      expect(expiresInWords(0, now), isNull);
      expect(expiresInWords(at(const Duration(hours: 5)), now), isNull);
      expect(
        expiresInWords(at(const Duration(hours: 2, minutes: 30)), now),
        'expires in 2 h',
      );
      expect(
        expiresInWords(at(const Duration(minutes: 40)), now),
        'expires in 40 min',
      );
      expect(
        expiresInWords(at(const Duration(seconds: 20)), now),
        'expires in under a minute',
      );
      expect(expiresInWords(at(const Duration(seconds: -1)), now), isNull);
    });

    testWidgets('it says when it expires, the command with its Copy, and '
        "Don't allow filled", (tester) async {
      await show(
        tester,
        approval(clock.now().add(const Duration(hours: 2, minutes: 30))),
      );
      expect(
        find.text('June wants to use Hetzner · expires in 2 h'),
        findsOneWidget,
      );
      expect(find.byType(CommandBlock), findsOneWidget);
      expect(_button(tester, "Don't allow").filled, isTrue);
      expect(find.text('Allow once'), findsOneWidget);
      await tester.pumpWidget(const SizedBox());
    });

    testWidgets('past its time, still waiting: "Expired. June can ask '
        'again." in place of the row', (tester) async {
      await show(
        tester,
        approval(clock.now().subtract(const Duration(minutes: 1))),
      );
      expect(find.text('Expired. June can ask again.'), findsOneWidget);
      expect(find.text('Allow once'), findsNothing);
      expect(find.text("Don't allow"), findsNothing);
    });

    testWidgets('it turns to Expired as its time runs out', (tester) async {
      await show(tester, approval(clock.now().add(const Duration(seconds: 2))));
      expect(find.text('Allow once'), findsOneWidget);
      await tester.pump(const Duration(seconds: 3));
      expect(find.text('Expired. June can ask again.'), findsOneWidget);
    });

    testWidgets('one made before it said when it expires never expires on '
        'the card', (tester) async {
      await show(tester, approval(null));
      expect(find.text('June wants to use Hetzner'), findsOneWidget);
      expect(find.text('Allow once'), findsOneWidget);
    });

    testWidgets('under a head: its title once, no box of its own', (
      tester,
    ) async {
      final harness = Harness(_workspace(_pipe()));
      await harness.show(
        tester,
        home: Align(
          alignment: Alignment.topLeft,
          child: SizedBox(
            width: 440,
            child: UnderHead(child: SecretApprovalCard(approval(null), seq: 7)),
          ),
        ),
      );
      await settle(tester);
      expect(find.text('June wants to use Hetzner'), findsOneWidget);
      final box = tester.widget<Container>(
        find
            .descendant(
              of: find.byType(SecretApprovalCard),
              matching: find.byType(Container),
            )
            .first,
      );
      expect(box.decoration, isNull);
    });
  });
}
