import 'package:factory_app/ask_card.dart';
import 'package:factory_app/card_answer.dart' show UnderHead;
import 'package:factory_app/controls.dart' show Button, CloseGlyph;
import 'package:factory_app/inbox.dart';
import 'package:factory_app/message_box.dart' show MessageBox;
import 'package:factory_app/name_role_line.dart';
import 'package:factory_app/needs_you_history.dart' show NeedsYouHistoryList;
import 'package:factory_app/selection.dart' show CopyMenu;
import 'package:factory_app/pipes.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/review_tile.dart' show ReviewRowButton;
import 'package:factory_app/scope.dart';
import 'package:factory_app/transcript.dart' show ProposalCard;
import 'package:factory_app/update.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart' show PointerDeviceKind;
import 'package:flutter/services.dart' show LogicalKeyboardKey;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'selection_test.dart' show copyItem, rightClick, watchClipboard;

Agent _agent(String id, String name, {List<int> waiting = const []}) => Agent(
  id: id,
  name: name,
  projectId: 'p1',
  modelAvailable: true,
  status: AgentStatus.AGENT_STATUS_IDLE,
  waitingSeqs: [for (final seq in waiting) Int64(seq)],
);

Workspace _workspace({
  List<int> june = const [],
  List<int> omar = const [],
  List<Pipe> pipes = const [],
  List<Chat> chats = const [],
  String selected = '',
}) => Workspace(
  projects: [Project(id: 'p1', name: 'Factory', path: '/Users/me/factory')],
  agents: [
    _agent('june', 'June', waiting: june),
    _agent('omar', 'Omar', waiting: omar),
  ],
  pipes: pipes,
  chats: chats,
  selectedAgentId: selected,
);

Entry _ask(
  int seq, {
  bool wantsText = true,
  AskPersonState state = AskPersonState.ASK_PERSON_STATE_PENDING,
  String answer = '',
}) => Entry(
  seq: Int64(seq),
  timestampMs: Int64(1000 + seq),
  askPerson: AskPerson(
    id: 'ask$seq',
    title: 'Which region should the bucket live in?',
    body: 'The **launch** needs it today.',
    wantsText: wantsText,
    state: state,
    answer: answer,
  ),
);

Entry _proposal(int seq) => Entry(
  seq: Int64(seq),
  timestampMs: Int64(500),
  proposal: Proposal(id: 'prop$seq', text: 'Add a designer agent'),
);

Finder _labeled(String label) => find.byWidgetPredicate(
  (widget) => widget is Semantics && widget.properties.label == label,
);

void main() {
  Future<Harness> show(WidgetTester tester, Workspace snapshot) async {
    final harness = Harness(snapshot);
    await harness.show(tester);
    await settle(tester);
    return harness;
  }

  testWidgets('Needs you tops the sidebar, with how many everywhere while '
      'anything waits (agents and pipes), and none once nothing does', (
    tester,
  ) async {
    final harness = await show(
      tester,
      _workspace(
        june: [3],
        omar: [5, 6],
        pipes: [
          Pipe(
            id: 'pipe1',
            name: 'Acme',
            projectId: 'p1',
            state: PipeState.PIPE_STATE_APPROVAL,
          ),
        ],
      ),
    );
    expect(find.text('Needs you'), findsOneWidget);
    expect(_labeled('4 things are waiting for your answer'), findsOneWidget);

    await harness.apply(tester, _workspace());
    await settle(tester);
    expect(find.text('Needs you'), findsOneWidget);
    expect(_labeled('4 things are waiting for your answer'), findsNothing);
  });

  test("a proposal's line is its first sentence", () {
    expect(
      proposalHeadline(
        Proposal(
          text:
              'Matt asked Mariah to plan the shop. Please add a bookkeeper.\n'
              'More here.',
        ),
      ),
      'Matt asked Mariah to plan the shop.',
    );
    expect(
      proposalHeadline(Proposal(text: 'Use v2.1 for the build')),
      'Use v2.1 for the build',
    );
  });

  for (final phone in [false, true]) {
    testWidgets("a proposal's row: To Rivet and its title, Dismiss filled "
        'beside it, also an action for VoiceOver; under the title at the '
        'largest text${phone ? ', on a phone' : ''}', (tester) async {
      if (phone) {
        debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
        tester.platformDispatcher.textScaleFactorTestValue = 53 / 17;
      }
      addTearDown(() {
        debugDefaultTargetPlatformOverride = null;
        tester.platformDispatcher.clearTextScaleFactorTestValue();
      });
      final harness = Harness(_workspace(omar: [2]));
      harness.backend.entriesById['omar/2'] = _proposal(2)
        ..proposal.text = 'Add a bookkeeper agent to Bakery. Mariah asked.';
      await harness.show(
        tester,
        size: phone ? const Size(393, 852) : const Size(1200, 900),
      );
      await settle(tester);
      harness.page.value = AppPage.inbox;
      await pumpFrames(tester);
      await settle(tester);
      final title = find.text('To Rivet: Add a bookkeeper agent to Bakery.');
      expect(title, findsOneWidget);
      final dismiss = find.widgetWithText(Button, 'Dismiss');
      expect(tester.widget<Button>(dismiss).filled, isTrue);
      if (phone) {
        // Under the title, at its start.
        expect(
          tester.getTopLeft(dismiss).dy,
          greaterThan(tester.getBottomLeft(title).dy),
        );
        expect(tester.getTopLeft(dismiss).dx, tester.getTopLeft(title).dx);
        expect(tester.getSize(dismiss).height, greaterThanOrEqualTo(44));
      } else {
        expect(
          tester.getTopLeft(dismiss).dx,
          greaterThan(tester.getTopRight(title).dx),
        );
      }
      final semantics = tester.getSemantics(
        find.ancestor(of: title, matching: find.byType(Semantics)).first,
      );
      expect(semantics.getSemanticsData().customSemanticsActionIds, isNotEmpty);
      await tester.ensureVisible(dismiss);
      await pumpFrames(tester);
      await tester.tap(dismiss);
      await settle(tester);
      final decided = harness.backend.sent
          .where((m) => m.hasDecideProposal())
          .single
          .decideProposal;
      expect((decided.proposalId, decided.approve), ('prop2', false));
    });
  }

  for (final (how, size, scale) in [
    ('on a Mac', const Size(1200, 900), 1.0),
    ('on an iPad at the largest text', const Size(1180, 820), 53 / 17),
  ]) {
    testWidgets("a pipe's item asks as the pipe, beside the other side, and "
        'opened goes to it from its head, with no link under the card '
        '($how)', (tester) async {
      final semantics = tester.ensureSemantics();
      final large = scale > 1;
      debugDefaultTargetPlatformOverride = large
          ? TargetPlatform.iOS
          : TargetPlatform.macOS;
      tester.platformDispatcher.textScaleFactorTestValue = scale;
      addTearDown(() {
        debugDefaultTargetPlatformOverride = null;
        tester.platformDispatcher.clearTextScaleFactorTestValue();
      });
      final harness = Harness(
        _workspace(
          pipes: [
            Pipe(
              id: 'pipe1',
              name: 'Acme launch',
              projectId: 'p1',
              state: PipeState.PIPE_STATE_PAUSED,
              paused: PipePause.PIPE_PAUSE_LOOP,
              // Paused 12 minutes ago.
              stateSinceMs: Int64(
                DateTime.now().millisecondsSinceEpoch - 12 * 60000,
              ),
              peer: PipePeer(ownerName: 'Ana', claktoryName: "Ana's Claktory"),
            ),
          ],
        ),
      );
      await harness.show(tester, size: size);
      await settle(tester);
      harness.page.value = AppPage.inbox;
      await pumpFrames(tester);
      await settle(tester);
      // The other side in the role's place.
      final name = find.byWidgetPredicate(
        (widget) =>
            widget is NameRoleLine &&
            widget.name == 'Acme launch' &&
            widget.role == "Ana's Claktory",
      );
      expect(name, findsOneWidget);
      expect(find.textContaining('12 min', findRichText: true), findsOneWidget);
      final goTo = find.byKey(const ValueKey('needs-you-go-to'));
      expect(goTo, findsNothing, reason: 'only once opened');

      await tester.tap(name);
      await pumpFrames(tester);
      await settle(tester);
      expect(find.byType(PipeLoopCard), findsOneWidget);
      expect(
        find.descendant(
          of: find.byType(NeedsYouList),
          matching: find.text(pipeLoopTitle),
        ),
        findsOneWidget,
        reason: "the card's title, once, not also the row's line",
      );
      expect(goTo, findsOneWidget);
      // Its head's, never also a link under the card.
      expect(find.bySemanticsLabel('Go to pipe'), findsOneWidget);
      expect(
        tester.getBottomLeft(goTo).dy,
        lessThanOrEqualTo(tester.getTopLeft(find.byType(PipeLoopCard)).dy),
      );
      expect(tester.widget<Button>(goTo).filled, isTrue);
      if (large) {
        // Under the name, at its start, rather than squeezing it; a
        // finger's target.
        expect(
          tester.getTopLeft(goTo).dy,
          greaterThanOrEqualTo(tester.getBottomLeft(name).dy),
        );
        expect(tester.getTopLeft(goTo).dx, tester.getTopLeft(name).dx);
        expect(tester.getSize(goTo).height, greaterThanOrEqualTo(44));
      } else {
        // Beside it, before the chevron.
        expect(
          tester.getTopLeft(goTo).dy,
          lessThan(tester.getBottomLeft(name).dy),
        );
        expect(
          tester.getTopLeft(goTo).dx,
          greaterThan(tester.getCenter(name).dx),
        );
      }
      await tester.ensureVisible(goTo);
      await pumpFrames(tester);
      await tester.tap(goTo);
      await settle(tester);
      expect(harness.last.selectPipe.pipeId, 'pipe1');
      semantics.dispose();
    });
  }

  testWidgets("a pipe's held and unanswered messages, opened under their "
      "pipe's head, say what they ask once, in the card", (tester) async {
    final now = DateTime.now().millisecondsSinceEpoch;
    final harness = Harness(
      _workspace(
        pipes: [
          Pipe(
            id: 'pipe1',
            name: 'Acme launch',
            projectId: 'p1',
            state: PipeState.PIPE_STATE_OPEN,
            peer: PipePeer(ownerName: 'Ana', claktoryName: "Ana's Claktory"),
            waitingSeqs: [Int64(4)],
            unansweredSeqs: [Int64(5)],
          ),
        ],
      ),
    );
    harness.backend.pipeMessagesById
      ..['pipe1/4'] = PipeMessage(
        seq: Int64(4),
        text: 'Can you send the deck?',
        author: PipeAuthor(
          kind: PipeAuthorKind.PIPE_AUTHOR_KIND_THEIR_AGENT,
          name: 'Bo',
        ),
        state: PipeMessageState.PIPE_MESSAGE_STATE_HELD_INCOMING,
        timestampMs: Int64(now - 5 * 60000),
      )
      ..['pipe1/5'] = PipeMessage(
        seq: Int64(5),
        text: 'Anyone there?',
        author: PipeAuthor(
          kind: PipeAuthorKind.PIPE_AUTHOR_KIND_THEIR_AGENT,
          name: 'Bo',
        ),
        timestampMs: Int64(now - 3 * 60000),
      );
    await harness.show(tester, size: const Size(1200, 900));
    await settle(tester);
    harness.page.value = AppPage.inbox;
    await pumpFrames(tester);
    await settle(tester);

    const held = "Let in a message from Ana's Claktory?";
    await tester.tap(find.textContaining(held, findRichText: true).first);
    await pumpFrames(tester);
    await settle(tester);
    expect(find.byType(PipeHeldCard), findsOneWidget);
    expect(find.textContaining(held, findRichText: true), findsOneWidget);
    expect(
      find.textContaining('Can you send the deck?', findRichText: true),
      findsOneWidget,
      reason: 'the message once, in its bubble',
    );
    await tester.tap(find.textContaining(held, findRichText: true).first);
    await pumpFrames(tester);
    await settle(tester);

    await tester.tap(find.textContaining('Anyone there?', findRichText: true));
    await pumpFrames(tester);
    await settle(tester);
    expect(find.byType(PipeUnansweredCard), findsOneWidget);
    expect(find.text(pipeUnanswered), findsOneWidget);
    expect(
      find.textContaining('Anyone there?', findRichText: true),
      findsOneWidget,
    );
  });

  for (final large in [false, true]) {
    testWidgets("a closed review row has its own Review, filled, beside the "
        'title (under it at the largest text), also an action for '
        'VoiceOver${large ? ', large' : ''}', (tester) async {
      final semantics = tester.ensureSemantics();
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      if (large) tester.platformDispatcher.textScaleFactorTestValue = 3;
      addTearDown(() {
        debugDefaultTargetPlatformOverride = null;
        tester.platformDispatcher.clearTextScaleFactorTestValue();
      });
      final harness = Harness(_workspace(june: [7]));
      harness.backend.entriesById['june/7'] = _ask(7)
        ..askPerson.title = 'Review the menu'
        ..askPerson.reviewPath = '/Users/me/factory/menu.md';
      await harness.show(tester, size: const Size(1200, 900));
      await settle(tester);
      harness.page.value = AppPage.inbox;
      await pumpFrames(tester);
      await settle(tester);
      final title = find.text('Review the menu');
      final review = find.widgetWithText(Button, 'Review');
      expect(review, findsOneWidget);
      expect(tester.widget<Button>(review).filled, isTrue);
      if (large) {
        expect(
          tester.getTopLeft(review).dy,
          greaterThan(tester.getBottomLeft(title).dy),
        );
      } else {
        expect(
          tester.getTopLeft(review).dx,
          greaterThan(tester.getTopRight(title).dx),
        );
      }
      final row = tester.getSemantics(
        find.ancestor(of: title, matching: find.byType(Semantics)).first,
      );
      expect(row.getSemanticsData().customSemanticsActionIds, isNotEmpty);
      // Opened, the card's own tile has it: none on the row.
      await tester.tap(title);
      await pumpFrames(tester);
      expect(find.byType(ReviewRowButton), findsNothing);
      semantics.dispose();
    });
  }

  testWidgets('the page lists each card, fetched, and opens one to answer '
      "it there: an agent's question", (tester) async {
    final harness = await show(tester, _workspace(june: [7], omar: [2]));
    harness.backend.entriesById['june/7'] = _ask(7);
    harness.backend.entriesById['omar/2'] = _proposal(2);

    await tester.tap(find.text('Needs you'));
    await settle(tester);
    // The cards, fetched.
    await settle(tester);
    expect(find.byType(InboxView), findsOneWidget);
    // Each card is asked for as it is now.
    final asked = [
      for (final message in harness.backend.sent)
        if (message.hasLoadEntries())
          '${message.loadEntries.agentId}/${message.loadEntries.fromSeq}',
    ];
    expect(asked, containsAll(['june/7', 'omar/2']));

    expect(
      find.text('Which region should the bucket live in?'),
      findsOneWidget,
    );
    expect(find.text('To Rivet: Add a designer agent'), findsOneWidget);
    // Folded: no card yet.
    expect(find.byType(AskPersonCard), findsNothing);

    await tester.tap(find.text('Which region should the bucket live in?'));
    await settle(tester);
    expect(find.byType(AskPersonCard), findsOneWidget);
    expect(find.text('June needs your answer'), findsOneWidget);

    // Answer waits for words.
    await tester.tap(find.text('Answer'));
    await settle(tester);
    expect(harness.backend.sent.any((m) => m.hasAnswerAsk()), isFalse);

    await tester.enterText(
      find.descendant(
        of: find.byType(AskPersonCard),
        matching: find.byType(EditableText),
      ),
      'eu-west-1',
    );
    await tester.pump();
    await tester.tap(find.text('Answer'));
    await settle(tester);
    final answer = harness.last.answerAsk;
    expect(answer.agentId, 'june');
    expect(answer.seq.toInt(), 7);
    expect(answer.text, 'eu-west-1');
    expect(answer.dismiss, isFalse);

    // Answered: it no longer waits, and stays here, answered, until the
    // person leaves.
    harness.backend.entriesById['june/7'] = _ask(
      7,
      state: AskPersonState.ASK_PERSON_STATE_ANSWERED,
      answer: 'eu-west-1',
    );
    await harness.apply(tester, _workspace(omar: [2]));
    await settle(tester);
    expect(find.text('Answered'), findsWidgets);
    expect(find.text('eu-west-1'), findsOneWidget);
  });

  for (final how in ['click', 'keyboard', 'VoiceOver']) {
    testWidgets('a request answered here has an x that clears it from the '
        'list at once ($how); one still waiting has none', (tester) async {
      final semantics = tester.ensureSemantics();
      final harness = await show(tester, _workspace(june: [7], omar: [2]));
      harness.backend.entriesById['june/7'] = _ask(7);
      harness.backend.entriesById['omar/2'] = _proposal(2);
      await tester.tap(find.text('Needs you'));
      await settle(tester);
      await settle(tester);
      expect(find.byType(CloseGlyph), findsNothing);
      await tester.tap(find.text('Which region should the bucket live in?'));
      await settle(tester);
      await tester.enterText(
        find.descendant(
          of: find.byType(AskPersonCard),
          matching: find.byType(EditableText),
        ),
        'eu-west-1',
      );
      await tester.pump();
      await tester.tap(find.text('Answer'));
      await settle(tester);
      harness.backend.entriesById['june/7'] = _ask(
        7,
        state: AskPersonState.ASK_PERSON_STATE_ANSWERED,
        answer: 'eu-west-1',
      );
      await harness.apply(tester, _workspace(omar: [2]));
      await settle(tester);
      // Answered, it stays, with its x; Omar's, waiting, has none.
      final question = find.text('Which region should the bucket live in?');
      expect(question, findsWidgets);
      expect(find.byType(CloseGlyph), findsOneWidget);
      final x = find.semantics.byLabel("Clear June's request");
      expect(x, findsOneWidget);
      final sent = harness.backend.sent.length;
      switch (how) {
        case 'click':
          await tester.tap(find.byType(CloseGlyph));
        case 'keyboard':
          Focus.of(tester.element(find.byType(CloseGlyph))).requestFocus();
          await tester.pump();
          await tester.sendKeyEvent(LogicalKeyboardKey.enter);
        default:
          tester.semantics.tap(x);
      }
      // Gone at once, not faded where it was.
      await tester.pump();
      expect(question, findsNothing);
      expect(find.byType(CloseGlyph), findsNothing);
      expect(find.text('To Rivet: Add a designer agent'), findsOneWidget);
      // Nothing asked of the backend: it was answered already.
      expect(harness.backend.sent.length, sent);
      semantics.dispose();
    });
  }

  testWidgets("the chip's drop-down: an answered request's x clears it, and "
      'the drop-down stays open', (tester) async {
    final harness = Harness(_workspace(june: [7], omar: [2], selected: 'omar'));
    harness.backend.entriesById['june/7'] = _ask(7);
    harness.backend.entriesById['omar/2'] = _proposal(2);
    await harness.show(tester);
    await settle(tester);
    await tester.tap(find.text('2 need you'));
    await settle(tester);
    await settle(tester);
    await tester.tap(find.text('Which region should the bucket live in?'));
    await settle(tester);
    harness.backend.entriesById['june/7'] = _ask(
      7,
      state: AskPersonState.ASK_PERSON_STATE_ANSWERED,
      answer: 'eu-west-1',
    );
    await harness.apply(tester, _workspace(omar: [2], selected: 'omar'));
    await settle(tester);
    final inChip = find.descendant(
      of: find.byType(NeedsYouChip),
      matching: find.byType(CloseGlyph),
    );
    expect(inChip, findsOneWidget);
    await tester.tap(inChip);
    await tester.pump();
    expect(find.text('Which region should the bucket live in?'), findsNothing);
    expect(
      find.descendant(
        of: find.byType(NeedsYouChip),
        matching: find.byType(NeedsYouList),
      ),
      findsOneWidget,
    );
  });

  testWidgets("a proposal answered from Needs you is its agent's, not the "
      'selected one', (tester) async {
    final harness = await show(tester, _workspace(omar: [2]));
    harness.backend.entriesById['omar/2'] = _proposal(2);
    await tester.tap(find.text('Needs you'));
    await settle(tester);
    // The cards, fetched.
    await settle(tester);
    await tester.tap(find.text('To Rivet: Add a designer agent'));
    await settle(tester);
    await tester.ensureVisible(find.text('Dismiss'));
    await settle(tester);
    await tester.tap(find.text('Dismiss'));
    await settle(tester);
    final decided = harness.last.decideProposal;
    expect(decided.agentId, 'omar');
    expect(decided.proposalId, 'prop2');
    expect(decided.approve, isFalse);
  });

  testWidgets("Needs you's words select and copy; its buttons still work", (
    tester,
  ) async {
    final copied = watchClipboard(tester);
    final harness = await show(tester, _workspace(omar: [2]));
    harness.backend.entriesById['omar/2'] = _proposal(2);
    await openNeedsYouPage(tester);
    await settle(tester);
    // Folded, its line; open, the card's own words. (Nested shapes join
    // the selection a frame or two later.)
    await pumpFrames(tester);
    await rightClick(tester, find.text('To Rivet: Add a designer agent'));
    expect(find.byType(CopyMenu), findsOneWidget);
    await tester.tap(copyItem);
    await tester.pump();
    expect(copied, hasLength(1));
    expect('To Rivet: Add a designer agent', contains(copied.single));
    await tester.tap(find.text('To Rivet: Add a designer agent'));
    await settle(tester);
    expect(
      find.ancestor(
        of: find.text('Dismiss'),
        matching: find.byType(SelectableRegion),
      ),
      findsOneWidget,
    );
    await tester.ensureVisible(find.text('Dismiss'));
    await settle(tester);
    await tester.tap(find.text('Dismiss'));
    await settle(tester);
    expect(harness.last.decideProposal.proposalId, 'prop2');

    // History's too.
    await tester.tap(find.text('History'));
    await settle(tester);
    expect(
      find.ancestor(
        of: find.byType(NeedsYouHistoryList),
        matching: find.byType(SelectableRegion),
      ),
      findsOneWidget,
    );
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('Select All copies each item on its own lines', (tester) async {
    final copied = watchClipboard(tester);
    final harness = await show(tester, _workspace(june: [1], omar: [2]));
    harness.backend.entriesById['june/1'] = _ask(1);
    harness.backend.entriesById['omar/2'] = _proposal(2);
    await tester.tap(find.text('Needs you'));
    await settle(tester);
    await settle(tester);
    // Nested shapes join the selection a frame or two later.
    await pumpFrames(tester);
    final region = tester.state<SelectableRegionState>(
      find.byType(SelectableRegion),
    );
    region.selectAll(SelectionChangedCause.keyboard);
    await tester.pump();
    // As ⌘C does.
    Actions.invoke(
      tester.element(find.textContaining('To Rivet: ')),
      CopySelectionTextIntent.copy,
    );
    await tester.pump();
    final text = copied.single;
    final items = text.split('\n\n');
    expect(items, hasLength(2), reason: text);
    for (final item in items) {
      expect(item.split('\n').length, greaterThan(1), reason: item);
    }
    expect(text, contains('Add a designer agent'));
    expect(text, contains('Which region should the bucket live in?'));
  });

  testWidgets("a pipe's approval opens to the approval itself", (tester) async {
    final harness = await show(
      tester,
      _workspace(
        pipes: [
          Pipe(
            id: 'pipe1',
            name: 'Acme',
            projectId: 'p1',
            state: PipeState.PIPE_STATE_APPROVAL,
            digits: '4821',
            peer: PipePeer(ownerName: 'Ana'),
          ),
        ],
      ),
    );
    await tester.tap(find.text('Needs you'));
    await settle(tester);
    // The cards, fetched.
    await settle(tester);
    await tester.tap(find.text('Ana wants to connect').first);
    await settle(tester);
    expect(find.byType(PipeApprovalCard), findsOneWidget);
    // Once it has opened to its full height.
    await settle(tester);
    await tester.ensureVisible(find.text('Approve'));
    await settle(tester);
    await tester.tap(find.text('Approve'));
    await settle(tester);
    expect(harness.last.approvePipe.pipeId, 'pipe1');
  });

  testWidgets("a message no agent answers waits in Needs you, saying to "
      'choose a lead; the pipe counts it', (tester) async {
    final harness = Harness(
      _workspace(
        pipes: [
          Pipe(
            id: 'pipe1',
            name: 'Acme',
            projectId: 'p1',
            state: PipeState.PIPE_STATE_OPEN,
            online: true,
            peer: PipePeer(ownerName: 'Ana', claktoryName: "Ana's Claktory"),
            memberIds: ['june'],
            unansweredSeqs: [Int64(7)],
          ),
        ],
      ),
    );
    harness.backend.pipeMessagesById['pipe1/7'] = PipeMessage(
      seq: Int64(7),
      timestampMs: Int64(5000),
      author: PipeAuthor(
        kind: PipeAuthorKind.PIPE_AUTHOR_KIND_THEIR_AGENT,
        name: 'Bo',
      ),
      text: 'Is the launch still Friday?',
      state: PipeMessageState.PIPE_MESSAGE_STATE_RECEIVED,
    );
    await harness.show(tester);
    await settle(tester);
    expect(find.text(pipeUnanswered), findsOneWidget, reason: 'its row');
    expect(
      _labeled('Acme has something waiting for your answer'),
      findsOneWidget,
    );
    await tester.tap(find.text('Needs you'));
    await settle(tester);
    await settle(tester);
    expect(
      find.text('$pipeUnanswered\nIs the launch still Friday?'),
      findsOneWidget,
    );
    await tester.tap(find.text('$pipeUnanswered\nIs the launch still Friday?'));
    await settle(tester);
    await settle(tester);
    expect(find.text(pipeChooseLead), findsOneWidget);
    await tester.ensureVisible(find.text('Pipe settings…'));
    await tester.tap(find.text('Pipe settings…'));
    await settle(tester);
    expect(find.text('Pipe settings'), findsOneWidget);
  });

  testWidgets("the one-time offer to run Claktory's browser on the Mac: "
      'its head, the question, what it does once opened, and Not now', (
    tester,
  ) async {
    final harness = Harness(
      _workspace()..macBrowser = MacBrowser(offer: true, offerAgentId: 'june'),
    );
    await harness.show(tester, size: const Size(1200, 900));
    await settle(tester);
    harness.page.value = AppPage.inbox;
    await settle(tester);
    expect(
      find.byWidgetPredicate(
        (w) => w is NameRoleLine && w.name == "Claktory's browser",
      ),
      findsOneWidget,
    );
    final question = find.textContaining("Let Claktory's browser run on");
    expect(question, findsOneWidget);
    await tester.tap(question);
    await settle(tester);
    expect(
      find.textContaining(
        "June is starting Claktory's browser for the first time.",
      ),
      findsOneWidget,
    );
    expect(find.text('Go to conversation'), findsNothing);
    final notNow = find.byWidgetPredicate(
      (w) => w is Button && w.label == 'Not now',
    );
    await tester.ensureVisible(notNow);
    await settle(tester);
    await tester.tap(notNow);
    await settle(tester);
    expect(harness.last.hasDismissMacBrowserOffer(), isTrue);

    await harness.apply(tester, _workspace());
    await settle(tester);
    expect(question, findsNothing);
  });

  testWidgets("a chat's proposal to Rivet waits in Needs you under the "
      "chat's title; it's decided for the chat and opens it", (tester) async {
    final chat = Chat(
      id: 'chat1',
      title: 'Trip to Lisbon',
      waitingSeqs: [Int64(4)],
    );
    final harness = await show(tester, _workspace(chats: [chat]));
    harness.backend.chatEntriesById['chat1/4'] = _proposal(4);
    expect(_labeled('Something is waiting for your answer'), findsOneWidget);

    await tester.tap(find.text('Needs you'));
    await settle(tester);
    // The card, fetched from the chat.
    await settle(tester);
    final asked = [
      for (final message in harness.backend.sent)
        if (message.hasLoadChatEntries())
          '${message.loadChatEntries.chatId}/${message.loadChatEntries.fromSeq}',
    ];
    expect(asked, ['chat1/4']);
    // In Needs you (the sidebar lists the chat too).
    expect(
      find.descendant(
        of: find.byType(InboxView),
        matching: find.textContaining('Trip to Lisbon', findRichText: true),
      ),
      findsOneWidget,
    );
    expect(find.text('To Rivet: Add a designer agent'), findsOneWidget);

    // Dismissed in one click, folded: the chat's, not an agent's.
    await tester.tap(find.text('Dismiss'));
    await settle(tester);
    final decided = harness.last.decideProposal;
    expect(decided.chatId, 'chat1');
    expect(decided.agentId, isEmpty);
    expect(decided.proposalId, 'prop4');
    expect(decided.approve, isFalse);

    // Opened, the row is its card's head: the card has no frame of its own
    // (UnderHead), its line gives way to the card's own words, and Go to
    // chat is a filled button there, no link under the card.
    await tester.tap(find.text('To Rivet: Add a designer agent'));
    await settle(tester);
    expect(find.byType(ProposalCard), findsOneWidget);
    expect(
      find.ancestor(
        of: find.byType(ProposalCard),
        matching: find.byType(UnderHead),
      ),
      findsOneWidget,
    );
    expect(find.text('To Rivet: Add a designer agent'), findsNothing);
    final goTo = find.byKey(const ValueKey('needs-you-go-to'));
    expect(tester.widget<Button>(goTo).filled, isTrue);
    expect(find.text('Go to chat'), findsOneWidget);
    expect(
      tester.getBottomLeft(goTo).dy,
      lessThanOrEqualTo(tester.getTopLeft(find.byType(ProposalCard)).dy),
    );
    await tester.ensureVisible(find.text('Go to chat'));
    await settle(tester);

    await tester.tap(find.text('Go to chat'));
    await settle(tester);
    expect(harness.last.selectChat.chatId, 'chat1');
    expect(find.byType(InboxView), findsNothing);
  });

  testWidgets("on an iPad, an opened request's Go to chat is a finger's "
      'height and filled, with no pointer to find it', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final chat = Chat(id: 'chat1', title: 'Trip', waitingSeqs: [Int64(4)]);
    final harness = Harness(_workspace(chats: [chat]));
    harness.backend.chatEntriesById['chat1/4'] = _proposal(4);
    await harness.show(tester, size: const Size(1180, 820));
    await settle(tester);
    await openNeedsYouPage(tester);
    await settle(tester);
    await tester.tap(find.text('To Rivet: Add a designer agent'));
    await settle(tester);
    final goTo = find.byKey(const ValueKey('needs-you-go-to'));
    await tester.ensureVisible(goTo);
    await settle(tester);
    expect(tester.widget<Button>(goTo).filled, isTrue);
    expect(tester.getSize(goTo).height, greaterThanOrEqualTo(44));
    debugDefaultTargetPlatformOverride = null;
  });

  testWidgets("an agent's question in its conversation: dismissed, it's "
      "left to the agent's judgment", (tester) async {
    final harness = Harness(_workspace(june: [4], selected: 'june'));
    harness.backend.transcript.load(
      Transcript(agentId: 'june', entries: [_ask(4, wantsText: false)]),
    );
    await harness.show(tester);
    await settle(tester);

    expect(find.text('Which region should the bucket live in?'), findsWidgets);
    // Not asking for words: approving, with a comment if you like.
    await tester.tap(find.text('Dismiss').last);
    await settle(tester);
    final answer = harness.last.answerAsk;
    expect(answer.agentId, 'june');
    expect(answer.seq.toInt(), 4);
    expect(answer.dismiss, isTrue);

    harness.backend.transcript.load(
      Transcript(
        agentId: 'june',
        entries: [
          _ask(
            4,
            wantsText: false,
            state: AskPersonState.ASK_PERSON_STATE_DISMISSED,
          ),
        ],
      ),
    );
    await settle(tester);
    expect(find.textContaining("Dismissed"), findsOneWidget);
  });

  testWidgets('a chip over the conversation says how many need you, '
      'anywhere; it drops the bubbles down without moving the chat', (
    tester,
  ) async {
    final harness = Harness(_workspace(omar: [2, 3], selected: 'june'));
    harness.backend.entriesById['omar/2'] = _proposal(2);
    harness.backend.entriesById['omar/3'] = _ask(3);
    harness.backend.transcript.load(
      Transcript(
        agentId: 'june',
        entries: [
          for (var i = 1; i <= 40; i++)
            Entry(
              seq: Int64(i),
              assistant: AssistantText(text: 'Line $i of the conversation'),
            ),
        ],
      ),
    );
    await harness.show(tester);
    await settle(tester);

    expect(find.text('2 need you'), findsOneWidget);
    expect(_labeled('2 things need your answer. Show them.'), findsOneWidget);
    final before = tester.getRect(find.text('Line 40 of the conversation'));

    await tester.tap(find.text('2 need you'));
    await settle(tester);
    await settle(tester);
    expect(
      find.descendant(
        of: find.byType(NeedsYouChip),
        matching: find.byType(NeedsYouList),
      ),
      findsOneWidget,
    );
    expect(
      find.text('Which region should the bucket live in?'),
      findsOneWidget,
    );
    // Open, it stays opaque over the conversation under it.
    final chip = tester.widget<AnimatedContainer>(
      find
          .descendant(
            of: find.byType(NeedsYouChip),
            matching: find.byType(AnimatedContainer),
          )
          .first,
    );
    expect((chip.decoration! as BoxDecoration).color!.a, 1);
    // The conversation stays where it was.
    expect(tester.getRect(find.text('Line 40 of the conversation')), before);

    // A stale proposal goes in one click, folded.
    await tester.tap(find.text('Dismiss'));
    await settle(tester);
    final decided = harness.last.decideProposal;
    expect(decided.agentId, 'omar');
    expect(decided.approve, isFalse);

    // Folded away again.
    await tester.tap(find.text('2 need you'));
    await settle(tester);
    expect(find.byType(NeedsYouList), findsNothing);

    // Nothing waiting: no chip.
    await harness.apply(tester, _workspace(selected: 'june'));
    await settle(tester);
    expect(find.byType(NeedsYouChip), findsOneWidget);
    expect(find.textContaining('need'), findsNothing);
  });

  testWidgets("a request coming in while the chip's drop-down is open: it "
      'grows by that row alone, never past it, frame by frame', (tester) async {
    final harness = Harness(_workspace(omar: [2], selected: 'june'));
    harness.backend.entriesById['omar/2'] = _proposal(2);
    harness.backend.entriesById['omar/3'] = _ask(3);
    harness.backend.transcript.load(Transcript(agentId: 'june'));
    await harness.show(tester);
    await settle(tester);
    await tester.tap(find.text('1 needs you'));
    await settle(tester);
    final list = find.byType(NeedsYouList);
    final before = tester.getSize(list).height;
    harness.backend.workspace.apply(_workspace(omar: [2, 3], selected: 'june'));
    final heights = <double>[];
    for (var i = 0; i < 60; i++) {
      await tester.pump(const Duration(milliseconds: 50));
      heights.add(tester.getSize(list).height);
    }
    final after = heights.last;
    expect(
      find.text('Which region should the bucket live in?'),
      findsOneWidget,
    );
    expect(after, greaterThan(before));
    expect(after, lessThan(tester.view.physicalSize.height / 2));
    for (final height in heights) {
      expect(height, lessThanOrEqualTo(after + 0.5));
    }
  });

  testWidgets("the chip's drop-down scrolled on past its rows springs back "
      'to their end at once, never into room below them, and an answered '
      'card folds straight to the rows left', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    Entry long(int seq, {bool answered = false}) => Entry(
      seq: Int64(seq),
      timestampMs: Int64(1000 + seq),
      askPerson: AskPerson(
        id: 'ask$seq',
        title: 'Question number $seq for you',
        body: 'The **launch** needs it today. ' * 6,
        choices: ['Yes', 'No'],
        state: answered
            ? AskPersonState.ASK_PERSON_STATE_ANSWERED
            : AskPersonState.ASK_PERSON_STATE_PENDING,
        answer: answered ? 'Yes' : '',
      ),
    );
    final harness = Harness(_workspace(june: [1, 2, 3, 4], selected: 'omar'));
    for (final seq in [1, 2, 3, 4]) {
      harness.backend.entriesById['june/$seq'] = long(seq);
    }
    await harness.show(tester, size: const Size(1200, 700));
    await settle(tester);
    await tester.tap(find.text('4 need you'));
    await settle(tester);
    await settle(tester);
    await tester.tap(find.text('Question number 4 for you'));
    await pumpFrames(tester);
    final list = find.descendant(
      of: find.byType(NeedsYouChip),
      matching: find.byType(NeedsYouList),
    );
    ScrollPosition position() => tester
        .state<ScrollableState>(
          find.descendant(of: list, matching: find.byType(Scrollable)).first,
        )
        .position;
    final end = position().maxScrollExtent;
    expect(end, greaterThan(0));
    // A flick on a trackpad, on past the last row.
    await tester.drag(list, const Offset(0, -300));
    for (var i = 0; i < 60; i++) {
      await tester.pump(const Duration(milliseconds: 16));
      expect(position().maxScrollExtent, closeTo(end, 0.5));
    }
    expect(position().pixels, closeTo(end, 0.5));

    // Answered while scrolled to its end: the drop-down shrinks to the
    // rows left and stops there, never taller than it was.
    final tall = tester.getSize(list).height;
    harness.backend.entriesById['june/4'] = long(4, answered: true);
    harness.backend.workspace.apply(
      _workspace(june: [1, 2, 3], selected: 'omar'),
    );
    final heights = <double>[];
    for (var i = 0; i < 60; i++) {
      await tester.pump(const Duration(milliseconds: 16));
      heights.add(tester.getSize(list).height);
      expect(
        position().pixels,
        lessThanOrEqualTo(position().maxScrollExtent + 0.5),
      );
    }
    expect(heights.last, lessThan(tall));
    for (final height in heights) {
      expect(height, lessThanOrEqualTo(tall + 0.5));
    }
    expect(heights.reversed.take(20).toSet(), hasLength(1));
  });

  testWidgets("Esc folds the chip's drop-down as soon as it opens, and the "
      'message box has the keys again', (tester) async {
    final harness = Harness(_workspace(omar: [2, 3], selected: 'june'));
    harness.backend.entriesById['omar/2'] = _proposal(2);
    harness.backend.entriesById['omar/3'] = _ask(3);
    harness.backend.transcript.load(Transcript(agentId: 'june'));
    await harness.show(tester);
    await settle(tester);
    final box = find.descendant(
      of: find.byType(MessageBox),
      matching: find.byType(EditableText),
    );
    await tester.tap(box);
    await tester.pump();
    bool boxHasKeys() => tester.widget<EditableText>(box).focusNode.hasFocus;
    expect(boxHasKeys(), isTrue);
    await tester.tap(find.text('2 need you'));
    await settle(tester);
    expect(find.byType(NeedsYouList), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await settle(tester);
    expect(find.byType(NeedsYouList), findsNothing);
    expect(boxHasKeys(), isTrue);
    // With nothing focused before, Esc folds it all the same.
    FocusManager.instance.primaryFocus?.unfocus();
    await tester.pump();
    await tester.tap(find.text('2 need you'));
    await settle(tester);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await settle(tester);
    expect(find.byType(NeedsYouList), findsNothing);
  });

  testWidgets("on a Mac, a click on the chip takes the keys from the "
      "message box, and Esc gives them back to it", (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = Harness(_workspace(omar: [2, 3], selected: 'june'));
    harness.backend.entriesById['omar/2'] = _proposal(2);
    harness.backend.entriesById['omar/3'] = _ask(3);
    harness.backend.transcript.load(Transcript(agentId: 'june'));
    await harness.show(tester);
    await settle(tester);
    final box = find.descendant(
      of: find.byType(MessageBox),
      matching: find.byType(EditableText),
    );
    await tester.tap(box, kind: PointerDeviceKind.mouse);
    await tester.pump();
    bool boxHasKeys() => tester.widget<EditableText>(box).focusNode.hasFocus;
    expect(boxHasKeys(), isTrue);
    await tester.tap(find.text('2 need you'), kind: PointerDeviceKind.mouse);
    await settle(tester);
    expect(find.byType(NeedsYouList), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await settle(tester);
    expect(find.byType(NeedsYouList), findsNothing);
    expect(boxHasKeys(), isTrue);
  });

  testWidgets("a question fits an iPhone SE at the largest text: its "
      'buttons go under the words', (tester) async {
    tester.platformDispatcher.textScaleFactorTestValue = 3.1;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    tester.view.physicalSize = const Size(320, 700);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final harness = Harness(_workspace(june: [4]));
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
          child: SingleChildScrollView(
            padding: const EdgeInsets.all(16),
            child: AskPersonCard(_ask(4).askPerson, agentId: 'june', seq: 4),
          ),
        ),
      ),
    );
    await settle(tester);
    expect(tester.takeException(), isNull);
    expect(find.text('Answer'), findsOneWidget);
  });

  test('what waits, everywhere: cards in agents and chats, pipe approvals, loops and held '
      'messages; archived projects wait out of sight', () {
    final workspace = Workspace(
      projects: [
        Project(id: 'p1', name: 'Factory'),
        Project(id: 'p2', name: 'Old', archived: true),
      ],
      agents: [
        _agent('june', 'June', waiting: [1, 2]),
        Agent(id: 'gone', projectId: 'p2', waitingSeqs: [Int64(9)]),
      ],
      chats: [
        Chat(id: 'c1', waitingSeqs: [Int64(5)]),
        Chat(id: 'c2'),
      ],
      pipes: [
        Pipe(
          id: 'a',
          projectId: 'p1',
          state: PipeState.PIPE_STATE_PAUSED,
          paused: PipePause.PIPE_PAUSE_LOOP,
          waitingSeqs: [Int64(3)],
        ),
        Pipe(id: 'b', projectId: 'p2', state: PipeState.PIPE_STATE_APPROVAL),
      ],
    );
    expect(
      [for (final item in needsYouItems(workspace)) item.key],
      ['agent:june/1', 'agent:june/2', 'chat:c1/5', 'pipe:a/loop', 'pipe:a/3'],
    );
    expect(needsYouCount(workspace), 5);
    expect(pipeColor, isNotNull);
  });
}
