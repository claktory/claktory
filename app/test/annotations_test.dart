import 'dart:convert';

import 'package:factory_app/annotations.dart';
import 'package:factory_app/controls.dart';
import 'package:factory_app/decision.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'panes_test.dart' show beside, showPanes;
import 'viewers_test.dart' show png;

const _essay = '''# On rivers

The first paragraph sets the scene.

The second paragraph makes the claim, and it is far too long.

The third one ends it.
''';

FileContent _file(String path, String body, {String sha = 'v1'}) => FileContent(
  path: path,
  mime: path.endsWith('.md') ? 'text/markdown' : 'text/plain',
  size: Int64(utf8.encode(body).length),
  data: utf8.encode(body),
  sha256: sha,
);

/// A thread on "makes the claim" of [_essay], rendered and in the source.
Thread _thread({
  String id = 't1',
  bool draft = true,
  String body = 'Lead with this.',
  AnchorState anchor = AnchorState.ANCHOR_STATE_ANCHORED,
  ThreadStatus status = ThreadStatus.THREAD_STATUS_OPEN,
  Suggestion? suggestion,
}) {
  const exact = 'makes the claim';
  final rendered =
      'On rivers\nThe first paragraph sets the scene.\n'
      'The second paragraph ';
  final source = _essay.indexOf(exact);
  return Thread(
    id: id,
    agentId: 'a1',
    path: '/w/essay.md',
    kind: 'markdown',
    versionSha256: 'v1',
    status: status,
    anchor: anchor,
    rendered: anchor == AnchorState.ANCHOR_STATE_DETACHED
        ? null
        : TextAnchor(
            start: rendered.length,
            end: rendered.length + exact.length,
            exact: exact,
          ),
    source: anchor == AnchorState.ANCHOR_STATE_DETACHED
        ? null
        : TextAnchor(
            start: source,
            end: source + exact.length,
            exact: exact,
            firstLine: 5,
            lastLine: 5,
          ),
    originalExact: exact,
    comments: [ThreadComment(id: 'c1', body: body, draft: draft)],
    suggestion: suggestion,
  );
}

Future<Harness> _showEssay(
  WidgetTester tester, {
  List<Thread> threads = const [],
}) async {
  final harness = await showPanes(
    tester,
    beside('text', '/w/essay.md'),
    files: {'/w/essay.md': _file('/w/essay.md', _essay)},
  );
  // Wide enough for the cards beside the text, beside the conversation.
  tester.view.physicalSize = const Size(2000, 900);
  harness.backend.threads.apply(
    ThreadList(path: '/w/essay.md', versionSha256: 'v1', threads: threads),
  );
  await settle(tester);
  // The rendered text is known after the frame that built it.
  await tester.pump();
  await tester.pump();
  return harness;
}

/// The background colors painted behind [text] in the viewer.
List<Color> _marksOn(WidgetTester tester, String text) {
  final colors = <Color>[];
  for (final widget in tester.widgetList<RichText>(find.byType(RichText))) {
    widget.text.visitChildren((span) {
      if (span is TextSpan &&
          span.text == text &&
          span.style?.backgroundColor != null) {
        colors.add(span.style!.backgroundColor!);
      }
      return true;
    });
  }
  return colors;
}

void main() {
  group('passages', () {
    test('a quote is found where it was, else nearest it', () {
      const text = 'one two three. one two three.';
      expect(
        locatePassage(text, TextAnchor(start: 4, end: 7, exact: 'two')),
        const TextRange(start: 4, end: 7),
      );
      // Moved: the nearer of the two.
      expect(
        locatePassage(text, TextAnchor(start: 17, end: 20, exact: 'two')),
        const TextRange(start: 19, end: 22),
      );
      // Blocks joined differently: any whitespace matches.
      expect(
        locatePassage(
          'end.\n\nNext one',
          TextAnchor(start: 0, end: 9, exact: 'end. Next'),
        ),
        const TextRange(start: 0, end: 10),
      );
      expect(
        locatePassage(text, TextAnchor(start: 0, end: 4, exact: 'four')),
        isNull,
      );
    });

    test('a passage quotes 32 characters each side, as W3C selectors', () {
      final text = '${'a' * 40}PICK${'b' * 40}';
      final passage = Passage('markdown', text, 44, 40);
      expect(passage.exact, 'PICK');
      expect(passage.prefix, 'a' * 32);
      expect(passage.suffix, 'b' * 32);
      expect(
        [for (final selector in passage.selectors) jsonDecode(selector.json)],
        [
          {
            'type': 'TextQuoteSelector',
            'exact': 'PICK',
            'prefix': 'a' * 32,
            'suffix': 'b' * 32,
          },
          {'type': 'TextPositionSelector', 'start': 40, 'end': 44},
        ],
      );
    });

    test('marks paint behind a span and leave its text as it was', () {
      const red = Color(0xFFFF0000);
      final span = TextSpan(
        text: 'Hello ',
        children: [
          TextSpan(
            text: 'bold world',
            style: TextStyle(fontWeight: FontWeight.w600),
          ),
        ],
      );
      final marked = markSpan(span, [(14, 20, red)], base: 10);
      expect(marked.toPlainText(), span.toPlainText());
      final painted = <String>[];
      marked.visitChildren((piece) {
        if (piece is TextSpan && piece.style?.backgroundColor == red) {
          painted.add(piece.text!);
        }
        return true;
      });
      expect(painted, ['o ', 'bold']);
      expect(markSpan(span, const []), same(span));
    });

    test("a card's Markdown reads a heading as a bold line, outside code", () {
      expect(
        cardMarkdown('## Done\nText\n```\n# kept\n```\n### Next ###'),
        '**Done**\nText\n```\n# kept\n```\n**Next**',
      );
      expect(cardMarkdown('#hashtag'), '#hashtag');
    });

    test("a thread's card reads in order: a resolve note as the line saying "
        'who resolved it, a resolve without one as a line where it came, '
        'and a reopen where it came', () {
      ThreadComment said(String id, int ms, {bool resolves = false}) =>
          ThreadComment(
            id: id,
            authorAgentId: 'a1',
            body: id,
            createdMs: Int64(ms),
            resolves: resolves,
          );
      String read(List<ThreadMoment> moments) => [
        for (final moment in moments)
          switch (moment) {
            ThreadCommentMoment(:final comment) => comment.id,
            ThreadChangeMoment(reopened: true, :final ms) => 'reopened@$ms',
            ThreadChangeMoment(:final by, :final note, :final ms) =>
              'resolved by "$by"@$ms${note == null ? '' : ' with ${note.id}'}',
          },
      ].join(', ');

      final noted = Thread(
        status: ThreadStatus.THREAD_STATUS_RESOLVED,
        resolvedBy: 'a1',
        resolvedMs: Int64(3000),
        comments: [said('c1', 1000), said('c2', 3000, resolves: true)],
      );
      expect(read(threadMoments(noted)), 'c1, resolved by "a1"@3000 with c2');

      final bare = Thread(
        status: ThreadStatus.THREAD_STATUS_RESOLVED,
        resolvedMs: Int64(60000),
        comments: [said('c1', 1000), said('c2', 90000)],
      );
      expect(read(threadMoments(bare)), 'c1, resolved by ""@60000, c2');

      final reopened = Thread(
        status: ThreadStatus.THREAD_STATUS_OPEN,
        reopenedMs: Int64(60000),
        comments: [
          said('c1', 1000),
          said('c2', 3000, resolves: true),
          said('c3', 70000),
        ],
      );
      expect(
        read(threadMoments(reopened)),
        'c1, resolved by "a1"@3000 with c2, reopened@60000, c3',
      );
    });

    test('a folded resolved thread says who resolved it and its replies', () {
      final backend = RecordingBackend()
        ..workspace.apply(
          Workspace(
            agents: [Agent(id: 'a1', name: 'Bruno')],
          ),
        );
      Thread thread({String by = 'a1', int ms = 1, int comments = 3}) => Thread(
        status: ThreadStatus.THREAD_STATUS_RESOLVED,
        resolvedBy: by,
        resolvedMs: Int64(ms),
        comments: [
          for (var i = 0; i < comments; i++)
            ThreadComment(id: 'c$i', body: 'Words'),
          ThreadComment(id: 'empty'),
        ],
      );
      expect(foldedLine(backend, thread()), 'Resolved by Bruno · 2 replies');
      expect(
        foldedLine(backend, thread(by: '', comments: 2)),
        'Resolved by you · 1 reply',
      );
      expect(foldedLine(backend, thread(comments: 1)), 'Resolved by Bruno');
      expect(foldedLine(backend, thread(ms: 0, comments: 1)), 'Resolved');
    });

    test('a card widens with its pane, from where the margin starts to '
        'where the document keeps its reading width', () {
      expect(Commented.cardWidthFor(Commented.wideFrom), Commented.cardWidth);
      expect(Commented.cardWidthFor(3000), Commented.widestCard);
      final between = Commented.roomyReading + 280;
      expect(
        between - Commented.marginInsetFor(between),
        Commented.roomyReading,
      );
    });

    test('a region is a media fragment, and reads back', () {
      const region = Region(Rect.fromLTWH(0.125, 0.08, 0.3, 0.2));
      final json = jsonDecode(region.selectors.single.json) as Map;
      expect(json['type'], 'FragmentSelector');
      expect(json['value'], 'xywh=percent:12.5,8,30,20');
      final back = regionOf(Thread(selectors: region.selectors))!;
      expect(back.left, closeTo(0.125, 1e-9));
      expect(back.top, closeTo(0.08, 1e-9));
      expect(back.width, closeTo(0.3, 1e-9));
      expect(back.height, closeTo(0.2, 1e-9));
      expect(const Region(Rect.fromLTWH(0.5, 0.5, 0.001, 0.2)).isEmpty, isTrue);
      expect(regionOf(Thread(selectors: [Selector(json: 'not json')])), isNull);
    });

    test('a marked link stays a link in every piece', () {
      final tap = TapGestureRecognizer();
      addTearDown(tap.dispose);
      final span = TextSpan(
        text: 'see ',
        children: [TextSpan(text: 'the docs', recognizer: tap)],
      );
      final marked = markSpan(span, [(6, 9, const Color(0x33FF0000))]);
      final links = <String>[];
      marked.visitChildren((piece) {
        if (piece is TextSpan && piece.text != null) {
          if (identical(piece.recognizer, tap)) links.add(piece.text!);
        }
        return true;
      });
      expect(links.join(), 'the docs');
      expect(links, hasLength(greaterThan(1)));
    });
  });

  group('the text viewer', () {
    testWidgets('asks for the comments and shows them beside the passage', (
      tester,
    ) async {
      final harness = await _showEssay(tester, threads: [_thread()]);
      expect(
        harness.backend.sent
            .where((m) => m.hasListThreads())
            .map((m) => m.listThreads.path),
        contains('/w/essay.md'),
      );
      expect(find.text('Lead with this.'), findsOneWidget);
      expect(find.text('Draft'), findsOneWidget);
      expect(_marksOn(tester, 'makes the claim'), hasLength(1));
      // The card is level with its passage, in the margin at the right,
      // which the text leaves room for.
      final card = tester.getRect(
        find
            .ancestor(
              of: find.text('Lead with this.'),
              matching: find.byType(AnimatedContainer),
            )
            .first,
      );
      final passage = tester.getRect(
        find.textContaining('The second paragraph', findRichText: true).first,
      );
      expect(card.top, closeTo(passage.top, 6));
      final pane = tester.getRect(find.byType(Commented));
      expect(card.right, pane.right - Commented.edge);
      expect(card.width, Commented.cardWidthFor(pane.width));
      // It reaches over the text's own padding, not over the text.
      expect(
        passage.right,
        pane.right - Commented.marginInsetFor(pane.width) - 16,
      );
      expect(card.left, greaterThanOrEqualTo(passage.right));
    });

    testWidgets('sends the drafts to the agent in one go', (tester) async {
      final harness = await _showEssay(tester, threads: [_thread()]);
      await tester.tap(find.text('Send 1 comment to Builder'));
      await settle(tester);
      final sent = harness.backend.sent.lastWhere((m) => m.hasSendComments());
      expect(sent.sendComments.agentId, 'a1');
      expect(sent.sendComments.path, '/w/essay.md');
    });

    testWidgets('a sent comment has no Send button, and shows when', (
      tester,
    ) async {
      await _showEssay(tester, threads: [_thread(draft: false)]);
      expect(find.textContaining('Send '), findsNothing);
      expect(find.text('Draft'), findsNothing);
    });

    testWidgets('selecting a passage and commenting on it makes a thread', (
      tester,
    ) async {
      final harness = await _showEssay(tester);
      final paragraph = find
          .textContaining('The second paragraph', findRichText: true)
          .first;
      final box = tester.getRect(paragraph);
      final mouse = await tester.startGesture(
        box.topLeft + const Offset(1, 8),
        kind: PointerDeviceKind.mouse,
      );
      await tester.pump();
      await mouse.moveTo(box.topLeft + const Offset(120, 8));
      await tester.pump();
      await mouse.up();
      await settle(tester);
      // A popover just above the selection, and nothing set aside for
      // comments while there are none.
      expect(tester.getRect(find.byType(Commented)).right - box.right, 16);
      final actions = tester.getRect(
        find
            .ancestor(of: find.text('Comment'), matching: find.byType(Row))
            .first,
      );
      expect(actions.bottom, lessThanOrEqualTo(box.top + 2));
      expect(actions.bottom, greaterThan(box.top - 40));
      expect((actions.left - box.left).abs(), lessThan(24));
      await tester.tap(find.text('Comment'));
      await settle(tester);
      // Written in a popover just under it.
      final popover = tester.getRect(_field.first);
      expect(popover.top, greaterThan(box.top));
      expect(popover.top, lessThan(box.top + 120));
      await tester.enterText(_field, 'Too long.');
      await tester.pump();
      // Its Comment sends it at once.
      await tester.tap(find.text('Comment').last);
      await settle(tester);
      final made = harness.backend.sent.lastWhere((m) => m.hasCreateThread());
      final create = made.createThread;
      expect(create.agentId, 'a1');
      expect(create.path, '/w/essay.md');
      expect(create.kind, 'markdown');
      expect(create.versionSha256, 'v1');
      expect(create.body, 'Too long.');
      expect(create.sendNow, isTrue);
      final quote = jsonDecode(create.selectors.first.json) as Map;
      expect(quote['type'], 'TextQuoteSelector');
      expect('The second paragraph makes', startsWith(quote['exact']));
      expect(quote['prefix'], endsWith('sets the scene.\n'));
    });

    testWidgets('selecting again while the highlights change', (tester) async {
      final harness = await _showEssay(tester);
      Future<void> drag(String text, double from, double to) async {
        final box = tester.getRect(
          find.textContaining(text, findRichText: true).first,
        );
        final mouse = await tester.startGesture(
          box.topLeft + Offset(from, 8),
          kind: PointerDeviceKind.mouse,
        );
        await tester.pump();
        await mouse.moveTo(box.topLeft + Offset(to, 8));
        await tester.pump();
        await mouse.up();
        await settle(tester);
      }

      await drag('The second paragraph', 1, 120);
      expect(
        (_controller(tester).selection.value as Passage?)?.exact,
        isNotEmpty,
      );
      // A comment lands on the paragraph under the selection: it's drawn
      // again, highlighted, while the selection is in it.
      harness.backend.threads.apply(
        ThreadList(
          path: '/w/essay.md',
          versionSha256: 'v1',
          threads: [_thread()],
        ),
      );
      await settle(tester);
      await tester.pump();
      await drag('The third one', 1, 60);
      expect(tester.takeException(), isNull);
      expect(
        'The third one ends it.',
        startsWith((_controller(tester).selection.value! as Passage).exact),
      );
    });

    testWidgets('Return sends a new comment at once; Shift-Return doesn\'t', (
      tester,
    ) async {
      final harness = await _showEssay(tester);
      final controller = _controller(tester);
      controller.selection.value = Passage(
        'markdown',
        'On rivers\nThe first paragraph sets the scene.',
        10,
        19,
      );
      controller.comment();
      await settle(tester);
      // The passage it's on stays lit while it's written.
      expect(_marksOn(tester, 'The first'), hasLength(1));
      await tester.enterText(_field, 'Cut this.');
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shift);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shift);
      await settle(tester);
      expect(harness.backend.sent.where((m) => m.hasCreateThread()), isEmpty);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await settle(tester);
      final made = harness.backend.sent.lastWhere((m) => m.hasCreateThread());
      expect(made.createThread.sendNow, isTrue);
      expect(made.createThread.body, 'Cut this.');
      // Gone once sent.
      expect(_field, findsNothing);
    });

    testWidgets('a picked thread offers Reply and Resolve', (tester) async {
      final harness = await _showEssay(tester, threads: [_thread()]);
      await tester.tap(find.text('Lead with this.'));
      await settle(tester);
      // Picked, its passage stands out more.
      expect(_marksOn(tester, 'makes the claim').single.a, greaterThan(0.3));
      await tester.tap(find.text('Resolve'));
      await settle(tester);
      final status = harness.backend.sent.lastWhere(
        (m) => m.hasSetThreadStatus(),
      );
      expect(status.setThreadStatus.threadId, 't1');
      expect(status.setThreadStatus.resolved, isTrue);

      await tester.tap(find.text('Reply'));
      await settle(tester);
      await tester.enterText(_field, 'Done?');
      await settle(tester);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await settle(tester);
      final reply = harness.backend.sent.lastWhere((m) => m.hasReplyThread());
      expect(reply.replyThread.threadId, 't1');
      expect(reply.replyThread.body, 'Done?');
      expect(reply.replyThread.sendNow, isTrue);
    });

    testWidgets('a thread whose passage is gone says so', (tester) async {
      await _showEssay(
        tester,
        threads: [_thread(anchor: AnchorState.ANCHOR_STATE_DETACHED)],
      );
      expect(find.text('The text it was on is gone.'), findsOneWidget);
      expect(find.textContaining('makes the claim'), findsWidgets);
      expect(_marksOn(tester, 'makes the claim'), isEmpty);
    });

    testWidgets('resolved threads hide until asked for', (tester) async {
      await _showEssay(
        tester,
        threads: [_thread(status: ThreadStatus.THREAD_STATUS_RESOLVED)],
      );
      expect(find.text('Lead with this.'), findsNothing);
      await tester.tap(find.text('Show 1 resolved'));
      await settle(tester);
      // Folded to what it was on and one line, until it's picked.
      expect(find.text('Resolved'), findsOneWidget);
      expect(find.text('Lead with this.'), findsNothing);
      await tester.tap(find.text('Resolved'));
      await settle(tester);
      expect(find.text('Lead with this.'), findsOneWidget);
      expect(find.text('Resolved'), findsOneWidget);
    });

    Thread resolvedByBuilder({bool note = true}) =>
        _thread(
            status: ThreadStatus.THREAD_STATUS_RESOLVED,
            draft: false,
            body: 'Why this?',
          )
          ..resolvedBy = 'a1'
          ..resolvedMs = Int64(
            DateTime.now()
                .subtract(const Duration(hours: 2))
                .millisecondsSinceEpoch,
          )
          ..comments.addAll([
            ThreadComment(
              id: 'c2',
              authorAgentId: 'a1',
              body: 'Because the claim leads.',
              createdMs: Int64(
                DateTime.now()
                    .subtract(const Duration(hours: 3))
                    .millisecondsSinceEpoch,
              ),
            ),
            if (note)
              ThreadComment(
                id: 'c3',
                authorAgentId: 'a1',
                body: 'Moved it up.',
                resolves: true,
                createdMs: Int64(
                  DateTime.now()
                      .subtract(const Duration(hours: 2))
                      .millisecondsSinceEpoch,
                ),
              ),
          ]);

    testWidgets('a resolved thread folds to who resolved it and how many '
        'replies; picked, it says so on a line of its own over the note, '
        'which the reply field warns replying reopens', (tester) async {
      await _showEssay(tester, threads: [resolvedByBuilder()]);
      await tester.tap(find.text('Show 1 resolved'));
      await settle(tester);
      expect(find.text('Resolved by Builder · 2 replies'), findsOneWidget);
      expect(find.text('Moved it up.', findRichText: true), findsNothing);
      await tester.tap(find.text('Resolved by Builder · 2 replies'));
      await settle(tester);
      expect(find.text('Builder resolved this · 2 h ago'), findsOneWidget);
      expect(find.text('Moved it up.', findRichText: true), findsWidgets);
      expect(find.text('Resolved'), findsNothing);
      await tester.tap(find.text('Reply'));
      await settle(tester);
      expect(
        find.text('Replying reopens this. ↩ sends to Builder'),
        findsOneWidget,
      );
    });

    testWidgets('a new reply is marked until the card has been in sight '
        'for 2 s, then said seen', (tester) async {
      final harness = await _showEssay(
        tester,
        threads: [
          _thread(draft: false)
            ..comments.add(
              ThreadComment(
                id: 'c2',
                authorAgentId: 'a1',
                body: 'On it.',
                unseen: true,
              ),
            ),
        ],
      );
      expect(find.text('New reply'), findsOneWidget);
      await tester.pump(const Duration(seconds: 1));
      expect(
        harness.backend.sent.where((m) => m.hasSeeThreadComments()),
        isEmpty,
      );
      await tester.pump(const Duration(milliseconds: 1600));
      expect(
        harness.backend.sent
            .lastWhere((m) => m.hasSeeThreadComments())
            .seeThreadComments
            .commentIds,
        ['c2'],
      );
    });

    testWidgets("a resolved thread's long reply reads in full: as Markdown, "
        'at full contrast, the document leaving room at its end for the '
        'card, and the card scrolling what runs on past it', (tester) async {
      final reply = [
        'Done. Here is what changed:',
        '',
        for (var i = 1; i <= 24; i++) '- point number $i, with a few words',
        '',
        'The last line of the reply.',
      ].join('\n');
      await _showEssay(
        tester,
        threads: [
          _thread(
              status: ThreadStatus.THREAD_STATUS_RESOLVED,
              draft: false,
              body: 'Why this?',
            )
            ..comments.add(
              ThreadComment(id: 'c2', authorAgentId: 'a1', body: reply),
            ),
        ],
      );
      await tester.tap(find.text('Show 1 resolved'));
      await settle(tester);
      // Folded, it steps back.
      double opacityOver(Finder finder) => tester
          .widgetList<Opacity>(
            find.ancestor(of: finder.first, matching: find.byType(Opacity)),
          )
          .fold(1.0, (all, each) => all * each.opacity);
      expect(opacityOver(find.text('Resolved · 1 reply')), lessThan(1));
      await tester.tap(find.text('Resolved · 1 reply'));
      await settle(tester);
      final last = find.text('The last line of the reply.', findRichText: true);
      expect(last, findsWidgets);
      // Its list as a list, not the Markdown's own marks.
      expect(find.textContaining('- point number 1,'), findsNothing);
      expect(
        find.textContaining('point number 1,', findRichText: true),
        findsWidgets,
      );
      expect(opacityOver(last), 1);

      final pane = tester.getRect(find.byType(Commented));
      Rect card() => tester.getRect(
        find
            .ancestor(of: last.first, matching: find.byType(AnimatedContainer))
            .first,
      );
      final mouse = TestPointer(1, PointerDeviceKind.mouse);
      Future<void> wheel(Offset at, double dy) async {
        await tester.sendEventToBinding(mouse.hover(at));
        await tester.sendEventToBinding(mouse.scroll(Offset(0, dy)));
        await settle(tester);
      }

      // The document to its end: the whole card in sight under the text.
      final text = tester.getCenter(
        find.textContaining('The first paragraph', findRichText: true).first,
      );
      for (var i = 0; i < 4; i++) {
        await wheel(text, 2000);
      }
      expect(card().bottom, lessThanOrEqualTo(pane.bottom));
      expect(card().top, greaterThanOrEqualTo(pane.top));
      // Taller than the pane, the card scrolls the rest into sight.
      for (var i = 0; i < 4; i++) {
        await wheel(card().center, 2000);
      }
      final end = tester.getRect(last.first);
      expect(end.bottom, lessThanOrEqualTo(card().bottom));
      expect(end.top, greaterThanOrEqualTo(card().top));
    });

    testWidgets('a finger or a trackpad scrolling a card that runs past the '
        "pane's foot picks it, lifting it whole into view, so the drag "
        'reaches its last line', (tester) async {
      final reply = [
        'Done. Here is what changed:',
        '',
        for (var i = 1; i <= 24; i++) '- point number $i, with a few words',
        '',
        'The last line of the reply.',
      ].join('\n');
      await _showEssay(
        tester,
        threads: [
          _thread(draft: false, body: 'Why this?')
            ..comments.add(
              ThreadComment(id: 'c2', authorAgentId: 'a1', body: reply),
            ),
        ],
      );
      final last = find.text('The last line of the reply.', findRichText: true);
      final pane = tester.getRect(find.byType(Commented));
      Rect card() => tester.getRect(
        find
            .ancestor(of: last.first, matching: find.byType(AnimatedContainer))
            .first,
      );
      expect(card().bottom, greaterThan(pane.bottom));
      expect(_controller(tester).focused, isNull);
      final start = Offset(card().center.dx, pane.bottom - 60);
      await tester.dragFrom(
        start,
        const Offset(0, -200),
        kind: PointerDeviceKind.touch,
      );
      await settle(tester);
      expect(_controller(tester).focused, 't1');
      expect(card().bottom, lessThanOrEqualTo(pane.bottom));
      expect(card().top, greaterThanOrEqualTo(pane.top));
      for (var i = 0; i < 6; i++) {
        await tester.dragFrom(
          card().center,
          const Offset(0, -400),
          kind: PointerDeviceKind.touch,
        );
        await settle(tester);
      }
      final end = tester.getRect(last.first);
      expect(end.bottom, lessThanOrEqualTo(card().bottom));
      expect(end.top, greaterThanOrEqualTo(card().top));
    });

    testWidgets('the plain view highlights by line and says which', (
      tester,
    ) async {
      await _showEssay(tester, threads: [_thread()]);
      await tester.tap(find.text('Plain'));
      await settle(tester);
      await tester.pump();
      expect(find.textContaining('Line 5'), findsOneWidget);
      expect(_marksOn(tester, 'makes the claim'), hasLength(1));
    });

    testWidgets('it reads the file again when it changes, and says who', (
      tester,
    ) async {
      final harness = await _showEssay(tester);
      // Something's selected in the paragraph that changes.
      final box = tester.getRect(
        find.textContaining('The second paragraph', findRichText: true).first,
      );
      final mouse = await tester.startGesture(
        box.topLeft + const Offset(1, 8),
        kind: PointerDeviceKind.mouse,
      );
      await tester.pump();
      await mouse.moveTo(box.topLeft + const Offset(200, 8));
      await tester.pump();
      await mouse.up();
      await settle(tester);
      final before = harness.backend.sent.where((m) => m.hasReadFile()).length;
      harness.backend.files['/w/essay.md'] = _file(
        '/w/essay.md',
        _essay.replaceFirst('far too long', 'short'),
        sha: 'v2',
      );
      harness.backend.fileChanged.value = FileChanged(
        path: '/w/essay.md',
        sha256: 'v2',
        byAgentId: 'a1',
      );
      await settle(tester);
      expect(
        harness.backend.sent.where((m) => m.hasReadFile()).length,
        before + 1,
      );
      expect(find.textContaining('it is short'), findsOneWidget);
      expect(find.text('Builder just updated this file'), findsOneWidget);
      // Another file changing doesn't matter here.
      harness.backend.fileChanged.value = FileChanged(path: '/w/other.md');
      await settle(tester);
      expect(
        harness.backend.sent.where((m) => m.hasReadFile()).length,
        before + 1,
      );
      await tester.pump(const Duration(seconds: 7));
    });

    testWidgets('a narrow pane has markers, a Comments button and a sheet', (
      tester,
    ) async {
      final harness = await showPanes(
        tester,
        beside('text', '/w/essay.md'),
        files: {'/w/essay.md': _file('/w/essay.md', _essay)},
      );
      tester.view.physicalSize = const Size(1000, 800);
      harness.backend.threads.apply(
        ThreadList(
          path: '/w/essay.md',
          versionSha256: 'v1',
          threads: [_thread()],
        ),
      );
      await settle(tester);
      await tester.pump();
      final button = find.byWidgetPredicate(
        (w) => w is GlyphButton && w.label == '1 comments',
      );
      expect(button, findsOneWidget);
      expect(find.text('Lead with this.'), findsNothing);
      // A marker level with its text, at the pane's right edge.
      final marker = find.bySemanticsLabel('Comment for Builder');
      expect(marker, findsOneWidget);
      final passage = tester.getRect(
        find.textContaining('The second paragraph', findRichText: true).first,
      );
      final pane = tester.getRect(find.byType(Commented));
      final dot = tester.getRect(marker);
      expect(dot.right, pane.right);
      // Level with the line the passage starts on.
      expect(dot.top, greaterThanOrEqualTo(passage.top));
      expect(dot.bottom, lessThanOrEqualTo(passage.bottom + 4));
      expect(passage.right, lessThan(dot.left));
      // A click opens its card at its text, a click elsewhere closes it.
      await tester.tap(marker);
      await settle(tester);
      expect(find.text('Lead with this.'), findsOneWidget);
      final card = tester.getRect(
        find
            .ancestor(
              of: find.text('Lead with this.'),
              matching: find.byType(AnimatedContainer),
            )
            .first,
      );
      expect(card.top, greaterThan(passage.top));
      expect(card.top, lessThan(passage.bottom + 40));
      await tester.tapAt(
        tester
            .getRect(
              find.textContaining('The third one', findRichText: true).first,
            )
            .centerLeft
            .translate(4, 0),
      );
      await settle(tester);
      expect(find.text('Lead with this.'), findsNothing);
      // The sheet lists them all.
      await tester.tap(button);
      await settle(tester);
      expect(find.text('Lead with this.'), findsOneWidget);
      expect(find.text('Send 1 comment to Builder'), findsOneWidget);
    });
  });

  group('suggested changes', () {
    Finder button(String label) =>
        find.descendant(of: find.byType(Commented), matching: find.text(label));

    bool enabled(WidgetTester tester, String label) =>
        tester
            .widget<Button>(
              find.ancestor(of: button(label), matching: find.byType(Button)),
            )
            .onPressed !=
        null;

    testWidgets("an agent's shows the change, to accept or reject", (
      tester,
    ) async {
      final harness = await _showEssay(
        tester,
        threads: [
          _thread(
            draft: false,
            body: 'Shorter.',
            suggestion: Suggestion(replacement: 'argues', authorAgentId: 'a1'),
          ),
        ],
      );
      expect(find.text('argues'), findsOneWidget);
      expect(find.text('Shorter.'), findsOneWidget);
      expect(enabled(tester, 'Accept'), isTrue);
      await tester.tap(button('Accept'));
      await settle(tester);
      final decided = harness.backend.sent.lastWhere(
        (m) => m.hasDecideSuggestion(),
      );
      expect(decided.decideSuggestion.threadId, 't1');
      expect(decided.decideSuggestion.accept, isTrue);
      await tester.tap(button('Reject'));
      await settle(tester);
      expect(harness.backend.sent.last.decideSuggestion.accept, isFalse);

      // A comment is a reply: one Submit, which neither accepts
      // nor rejects; the change stays open.
      final field = find.descendant(
        of: find.byType(DecisionComment),
        matching: find.byType(EditableText),
      );
      await tester.enterText(field, 'Keep the old word.');
      await tester.pump();
      expect(button('Accept'), findsNothing);
      expect(button('Reject'), findsNothing);
      expect(
        button('Submit sends your words instead of accepting.'),
        findsOneWidget,
      );
      await tester.tap(button('Submit'));
      await settle(tester);
      var sent = harness.backend.sent.last.decideSuggestion;
      expect(sent.comment, 'Keep the old word.');
      expect(sent.reply, isTrue);
      expect(sent.accept, isFalse);
      // Sent, the field empties and the choices are back.
      expect(tester.widget<EditableText>(field).controller.text, isEmpty);
      expect(button('Accept'), findsOneWidget);

      // Return is Submit too.
      final before = harness.backend.sent.length;
      await tester.enterText(field, 'Or say “claims”.');
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await settle(tester);
      final replies = harness.backend.sent
          .skip(before)
          .where((m) => m.hasDecideSuggestion())
          .toList();
      expect(replies, hasLength(1));
      sent = replies.single.decideSuggestion;
      expect(sent.comment, 'Or say “claims”.');
      expect(sent.reply, isTrue);
      expect(sent.accept, isFalse);
    });

    testWidgets('once its text changed it can only be rejected', (
      tester,
    ) async {
      await _showEssay(
        tester,
        threads: [
          _thread(
            anchor: AnchorState.ANCHOR_STATE_MOVED,
            suggestion: Suggestion(replacement: 'argues', authorAgentId: 'a1'),
          ),
        ],
      );
      expect(
        find.text('The text changed after this was suggested.'),
        findsOneWidget,
      );
      expect(enabled(tester, 'Accept'), isFalse);
      expect(enabled(tester, 'Reject'), isTrue);
    });

    testWidgets("the person's own: Apply, or Discard while unsent", (
      tester,
    ) async {
      final harness = await _showEssay(
        tester,
        threads: [
          _thread(
            body: '',
            suggestion: Suggestion(replacement: ''),
          ),
        ],
      );
      // Its comment is empty: only the change shows, a deletion here.
      expect(find.text('Delete this text'), findsOneWidget);
      expect(find.text('Draft'), findsNothing);
      expect(find.text('Send 1 comment to Builder'), findsOneWidget);
      await tester.tap(button('Discard'));
      await settle(tester);
      expect(harness.backend.sent.last.deleteComment.commentId, 'c1');
      await tester.tap(button('Apply'));
      await settle(tester);
      expect(harness.backend.sent.last.decideSuggestion.accept, isTrue);
    });

    testWidgets('decided, it says which', (tester) async {
      await _showEssay(
        tester,
        threads: [
          _thread(
            status: ThreadStatus.THREAD_STATUS_RESOLVED,
            suggestion: Suggestion(
              replacement: 'argues',
              authorAgentId: 'a1',
              decision: SuggestionDecision.SUGGESTION_DECISION_ACCEPTED,
            ),
          ),
        ],
      );
      _controller(tester).toggleResolved();
      await settle(tester);
      expect(find.text('Accepted'), findsOneWidget);
      expect(button('Accept'), findsNothing);
    });

    testWidgets('suggesting a change at a selection', (tester) async {
      final harness = await _showEssay(tester);
      final controller = _controller(tester);
      controller.selection.value = Passage(
        'markdown',
        'On rivers\nThe first paragraph sets the scene.',
        20,
        29,
      );
      await settle(tester);
      await tester.tap(button('Suggest'));
      await settle(tester);
      final fields = find.descendant(
        of: find.byType(Commented),
        matching: find.byType(EditableText),
      );
      expect(fields, findsNWidgets(2));
      expect(
        tester.widget<EditableText>(fields.first).controller.text,
        'paragraph',
      );
      // Nothing changed yet: nothing to suggest.
      expect(enabled(tester, 'Suggest'), isFalse);
      await tester.enterText(fields.first, 'part');
      await tester.pump();
      await tester.tap(button('Suggest').last);
      await settle(tester);
      final made = harness.backend.sent.lastWhere((m) => m.hasCreateThread());
      expect(made.createThread.suggestion, 'part');
      expect(made.createThread.body, '');
      expect(made.createThread.sendNow, isTrue);
    });
  });

  _imageTests();
}

void _imageTests() {
  group('image regions', () {
    const path = '/w/chart.png';
    const area = Rect.fromLTWH(0.25, 0.25, 0.5, 0.5);

    Thread regionThread({
      AnchorState anchor = AnchorState.ANCHOR_STATE_ANCHORED,
    }) => Thread(
      id: 'r1',
      agentId: 'a1',
      path: path,
      kind: 'image',
      versionSha256: 'v1',
      status: ThreadStatus.THREAD_STATUS_OPEN,
      anchor: anchor,
      selectors: const Region(area).selectors,
      comments: [ThreadComment(id: 'c1', body: 'Label this axis.')],
    );

    Future<Harness> showChart(
      WidgetTester tester, {
      List<Thread> threads = const [],
    }) async {
      final data = await png(tester, 400, 200);
      final harness = await showPanes(
        tester,
        beside('image', path),
        files: {
          path: FileContent(
            path: path,
            mime: 'image/png',
            size: Int64(data.length),
            data: data,
            sha256: 'v1',
          ),
        },
      );
      tester.view.physicalSize = const Size(2000, 900);
      harness.backend.threads.apply(
        ThreadList(path: path, versionSha256: 'v1', threads: threads),
      );
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 300)),
      );
      await settle(tester);
      await tester.pump();
      return harness;
    }

    /// The image's box on screen.
    Rect picture(WidgetTester tester) => tester.getRect(find.byType(RawImage));

    testWidgets('a comment let go of lets its region go too, so no outline '
        'stays (Zucchero on #217)', (tester) async {
      await showChart(tester);
      final controller = _controller(tester);
      controller.selection.value = const Region(area);
      controller.comment();
      expect(controller.composing, isA<Region>());
      controller.cancel();
      expect(controller.composing, isNull);
      expect(controller.selection.value, isNull);
      await settle(tester);
    });

    testWidgets("a comment's region shows, with its card beside it", (
      tester,
    ) async {
      final harness = await showChart(tester, threads: [regionThread()]);
      expect(
        harness.backend.sent.any((m) => m.listThreads.path == path),
        isTrue,
      );
      expect(find.text('Label this axis.'), findsOneWidget);
      expect(find.byType(RegionThumbnail), findsOneWidget);
      // Level with the region's top.
      final box = picture(tester);
      final card = tester.getRect(
        find
            .ancestor(
              of: find.text('Label this axis.'),
              matching: find.byType(AnimatedContainer),
            )
            .first,
      );
      expect(card.top, closeTo(box.top + box.height * 0.25, 2));
      expect(
        find.text('Made on an earlier version of this image.'),
        findsNothing,
      );
    });

    testWidgets('a click on a region picks its comment', (tester) async {
      await showChart(tester, threads: [regionThread()]);
      expect(find.text('Reply'), findsNothing);
      await tester.tapAt(picture(tester).center);
      await tester.pump(const Duration(milliseconds: 400));
      await settle(tester);
      expect(find.text('Reply'), findsOneWidget);
    });

    testWidgets('Comment, then a drag, makes a comment on that region', (
      tester,
    ) async {
      final harness = await showChart(tester);
      // The Comment button over the image.
      await tester.tap(_pick('Comment'));
      await settle(tester);
      expect(_pick('Cancel'), findsOneWidget);
      final box = picture(tester);
      await tester.dragFrom(
        box.topLeft + Offset(box.width * 0.1, box.height * 0.2),
        Offset(box.width * 0.4, box.height * 0.5),
      );
      await settle(tester);
      // Comment was asked for: straight to writing it, under the region.
      expect(find.text('Suggest'), findsNothing);
      expect(find.byType(RegionThumbnail), findsOneWidget);
      expect(
        tester.getRect(_field.first).top,
        greaterThan(box.top + box.height * 0.7),
      );
      await tester.enterText(_field, 'Brighter here.');
      await tester.pump();
      await tester.tap(find.text('Comment').last);
      await settle(tester);
      final made = harness.backend.sent.lastWhere((m) => m.hasCreateThread());
      expect(made.createThread.kind, 'image');
      expect(made.createThread.versionSha256, 'v1');
      final region = regionOf(Thread(selectors: made.createThread.selectors))!;
      expect(region.left, closeTo(0.1, 0.02));
      expect(region.top, closeTo(0.2, 0.02));
      expect(region.width, closeTo(0.4, 0.02));
      expect(region.height, closeTo(0.5, 0.02));
    });

    testWidgets('a click while picking comments on a spot, shown as a pin', (
      tester,
    ) async {
      final harness = await showChart(tester);
      // Nothing set aside while there are no comments.
      final pane = tester.getRect(find.byType(Commented));
      expect(
        tester.getRect(find.byType(CommentPick)).right,
        closeTo(pane.right - 12, 1),
      );
      await tester.tap(_pick('Comment'));
      await settle(tester);
      final box = picture(tester);
      await tester.tapAt(
        box.topLeft + Offset(box.width * 0.5, box.height * 0.4),
      );
      await settle(tester);
      // Straight to writing it, and Return sends it.
      expect(find.byType(RegionThumbnail), findsOneWidget);
      await tester.enterText(_field, 'What is this?');
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await settle(tester);
      final made = harness.backend.sent.lastWhere((m) => m.hasCreateThread());
      expect(made.createThread.sendNow, isTrue);
      expect(
        (jsonDecode(made.createThread.selectors.single.json) as Map)['value'],
        'xywh=percent:50,40,0,0',
      );
      // Back from the backend: a numbered pin, and the same number on its
      // card.
      harness.backend.threads.apply(
        ThreadList(
          path: path,
          versionSha256: 'v1',
          threads: [
            regionThread(),
            Thread(
              id: 'r2',
              agentId: 'a1',
              path: path,
              kind: 'image',
              versionSha256: 'v1',
              status: ThreadStatus.THREAD_STATUS_OPEN,
              anchor: AnchorState.ANCHOR_STATE_ANCHORED,
              selectors: made.createThread.selectors,
              comments: [ThreadComment(id: 'c2', body: 'What is this?')],
            ),
          ],
        ),
      );
      await settle(tester);
      expect(_controller(tester).pins, {'r1': 1, 'r2': 2});
      final badges = tester.widgetList<PinBadge>(find.byType(PinBadge));
      expect(badges.map((badge) => badge.number), unorderedEquals([1, 2]));
      // A click on the spot's pin picks it (the image now fitted beside
      // the cards).
      final fitted = picture(tester);
      expect(fitted.width, lessThan(box.width + 0.01));
      await tester.tapAt(
        fitted.topLeft + Offset(fitted.width * 0.5, fitted.height * 0.4),
      );
      await settle(tester);
      expect(_controller(tester).focused, 'r2');
    });

    testWidgets('a comment made on an earlier version says so', (tester) async {
      await showChart(
        tester,
        threads: [regionThread(anchor: AnchorState.ANCHOR_STATE_OUTDATED)],
      );
      expect(
        find.text('Made on an earlier version of this image.'),
        findsOneWidget,
      );
      // Still on its region: never put aside.
      expect(find.byType(RegionThumbnail), findsOneWidget);
    });

    testWidgets('a new version reads the image again, and says who', (
      tester,
    ) async {
      final harness = await showChart(tester);
      final before = harness.backend.sent.where((m) => m.hasReadFile()).length;
      harness.backend.fileChanged.value = FileChanged(
        path: path,
        sha256: 'v2',
        byAgentId: 'a1',
      );
      await settle(tester);
      expect(
        harness.backend.sent.where((m) => m.hasReadFile()).length,
        before + 1,
      );
      expect(find.text('Builder just updated this file'), findsOneWidget);
      await tester.pump(const Duration(seconds: 7));
    });
  });
}

/// The Comment button over an image or a frame, or Cancel while picking.
Finder _pick(String label) =>
    find.descendant(of: find.byType(CommentPick), matching: find.text(label));

/// The comment being written's field (not the conversation's).
Finder get _field => find.descendant(
  of: find.byType(Commented),
  matching: find.byType(EditableText),
);

CommentsController _controller(WidgetTester tester) {
  final button = tester.widgetList<CommentsButton>(find.byType(CommentsButton));
  return button.first.controller;
}
