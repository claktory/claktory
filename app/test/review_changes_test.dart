// A reviewed file that changed since the person last answered on it: the
// line above it says so, bars mark what changed (one per block, however
// many changes land in it; none for what doesn't show), and Next change
// goes through them.
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/review_changes.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

const _plan = '/Users/me/factory/docs/plan.md';
const _notes = '/Users/me/factory/notes.txt';

ReviewChange _shown(int start, int end, {int line = 1}) => ReviewChange(
  firstLine: line,
  lines: 1,
  removed: 1,
  rendered: TextAnchor(start: start, end: end),
);

Workspace _workspace(String path) => Workspace(
  projects: [Project(id: 'p1', name: 'Factory', path: '/Users/me/factory')],
  agents: [
    Agent(
      id: 'lucy',
      name: 'Lucy',
      projectId: 'p1',
      color: 'teal',
      modelAvailable: true,
      status: AgentStatus.AGENT_STATUS_IDLE,
      waitingSeqs: [Int64(7)],
      layout: ViewNode(
        id: 'root',
        split: ViewSplit(
          axis: ViewAxis.VIEW_AXIS_ROW,
          children: [
            ViewNode(
              id: 'chat',
              leaf: ViewLeaf(kind: 'chat'),
            ),
            ViewNode(
              id: 'v1',
              leaf: ViewLeaf(kind: 'text', path: path),
            ),
          ],
        ),
      ),
      layoutFocus: 'v1',
    ),
  ],
  selectedAgentId: 'lucy',
);

Entry _ask(String path, {bool diffable = true}) => Entry(
  seq: Int64(7),
  timestampMs: Int64(DateTime.now().millisecondsSinceEpoch),
  askPerson: AskPerson(
    id: 'ask7',
    title: 'Review the plan again',
    state: AskPersonState.ASK_PERSON_STATE_PENDING,
    reviewPath: path,
    revision: 2,
    reviewSince: ReviewSince(
      seenMs: Int64(1),
      seenSha256: 'old',
      diffable: diffable,
    ),
  ),
);

Future<Harness> _showing(
  WidgetTester tester,
  String path,
  String text, {
  bool diffable = true,
  ReviewFileDiff? diff,
}) async {
  final harness = Harness(_workspace(path));
  harness.backend.entriesById['lucy/7'] = _ask(path, diffable: diffable);
  harness.backend.files[path] = FileContent(
    path: path,
    data: text.codeUnits,
    size: Int64(text.length),
    mime: path.endsWith('.md') ? 'text/markdown' : 'text/plain',
    sha256: 'new',
  );
  if (diff != null) harness.backend.reviewDiffs['lucy/7'] = diff;
  await harness.show(tester, size: const Size(1400, 600));
  // Reading the file and laying it out: until it shows.
  for (var i = 0; i < 5; i++) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 50)),
    );
    await pumpFrames(tester);
  }
  return harness;
}

List<Rect> _bars(WidgetTester tester) {
  final paints = find.byWidgetPredicate(
    (widget) =>
        widget is CustomPaint && widget.foregroundPainter is ChangeBarsPainter,
  );
  return [
    for (final element in paints.evaluate())
      ...((element.widget as CustomPaint).foregroundPainter!
              as ChangeBarsPainter)
          .rects(),
  ];
}

String get _count =>
    (find.byKey(const ValueKey('changed-since-count')).evaluate().single.widget
            as Text)
        .data!;

void main() {
  group('bars', () {
    test('changes in the same block are one bar; a removal inside a '
        'changed stretch is part of it, elsewhere a bar of its own', () {
      final bars = changeBars(
        [(first: 2, last: 2), (first: 2, last: 3), (first: 6, last: 6)],
        [3, 5, 9],
      );
      expect(bars, [
        (first: 2, last: 3, gap: false),
        (first: 5, last: 5, gap: true),
        (first: 6, last: 6, gap: false),
        (first: 9, last: 9, gap: true),
      ]);
    });

    test("in the formatted view: by the change's anchor; one that doesn't "
        'show has no bar; a removal goes before the block after it', () {
      // "Title\nFirst paragraph.\nSecond paragraph.\nThird."
      const bases = [0, 6, 23, 41];
      const lengths = [5, 16, 17, 6];
      final bars = renderedBars(
        [
          _shown(6, 11),
          _shown(8, 14),
          ReviewChange(firstLine: 3, lines: 1, removed: 1),
          _shown(30, 45),
          _shown(23, 23),
        ],
        bases,
        lengths,
      );
      expect(bars, [
        (first: 1, last: 1, gap: false),
        (first: 2, last: 3, gap: false),
      ]);
      expect(renderedBars([_shown(47, 47)], bases, lengths), [
        (first: 4, last: 4, gap: true),
      ]);
    });

    test('by lines: from the first line, as many as changed; lines only '
        'taken out mark the gap before the line after them', () {
      expect(
        lineBars([
          ReviewChange(firstLine: 3, lines: 2, removed: 1),
          ReviewChange(firstLine: 9, lines: 0, removed: 4),
        ]),
        [(first: 2, last: 3, gap: false), (first: 8, last: 8, gap: true)],
      );
    });
  });

  testWidgets('a reworked Markdown file under review: the line says it '
      'changed, bars in the margin, and Next change goes through them in '
      'turn', (tester) async {
    final paragraphs = [
      for (var i = 1; i <= 40; i++) 'Paragraph $i of the plan.',
    ];
    final text = '# The plan\n\n${paragraphs.join('\n\n')}\n';
    // The formatted view's plain text: the title, then each paragraph.
    final rendered = ['The plan', ...paragraphs].join('\n');
    int at(String words) => rendered.indexOf(words);
    final harness = await _showing(
      tester,
      _plan,
      text,
      diff: ReviewFileDiff(
        sha256: 'new',
        changes: [
          _shown(at('Paragraph 2 '), at('Paragraph 2 ') + 9),
          // Markup only: no bar, not counted.
          ReviewChange(firstLine: 10, lines: 1, removed: 1),
          _shown(at('Paragraph 35 '), at('Paragraph 35 ') + 12),
        ],
      ),
    );
    expect(find.text('This changed since you last looked.'), findsOneWidget);
    expect(
      harness.backend.sent.where((m) => m.hasDiffReviewFile()),
      hasLength(1),
    );
    expect(_count, '2 changes');
    final bars = _bars(tester);
    expect(bars, hasLength(2));
    expect(bars.every((bar) => bar.width == changeBarWidth), isTrue);

    final last = find.textContaining('Paragraph 35 ', findRichText: true);
    expect(last.hitTestable(), findsNothing, reason: 'below the view');
    await tester.tap(find.text('Next change'));
    await pumpFrames(tester);
    expect(_count, '1 of 2');
    await tester.tap(find.text('Next change'));
    await pumpFrames(tester);
    expect(_count, '2 of 2');
    expect(last.hitTestable(), findsOneWidget);
    // A little below the top, not flush under it.
    final line = tester.getRect(find.byKey(const ValueKey('changed-since')));
    expect(tester.getRect(last.first).top, greaterThan(line.bottom + 24));
    await tester.tap(find.text('Next change'));
    await pumpFrames(tester);
    expect(_count, '1 of 2');
  });

  List<int> focusMoves(WidgetTester tester) {
    final moved = <int>[];
    tester.binding.defaultBinaryMessenger.setMockDecodedMessageHandler<Object?>(
      SystemChannels.accessibility,
      (message) async {
        if (message case {'type': 'focus', 'nodeId': final int node}) {
          moved.add(node);
        }
        return null;
      },
    );
    addTearDown(
      () => tester.binding.defaultBinaryMessenger
          .setMockDecodedMessageHandler<Object?>(
            SystemChannels.accessibility,
            null,
          ),
    );
    return moved;
  }

  for (final markdown in [false, true]) {
    testWidgets("Next change moves VoiceOver's focus to the change once it "
        "has scrolled there (${markdown ? 'Markdown' : 'by lines'})", (
      tester,
    ) async {
      final semantics = tester.ensureSemantics();
      final moved = focusMoves(tester);
      final lines = [for (var i = 1; i <= 40; i++) 'Line $i here.'];
      final rendered = lines.join('\n');
      int at(String words) => rendered.indexOf(words);
      await _showing(
        tester,
        markdown ? _plan : _notes,
        markdown ? lines.join('\n\n') : rendered,
        diff: ReviewFileDiff(
          sha256: 'new',
          changes: [
            markdown
                ? _shown(at('Line 35 '), at('Line 35 ') + 7)
                : ReviewChange(firstLine: 35, lines: 1, removed: 1),
          ],
        ),
      );
      await tester.tap(find.text('Next change'));
      await tester.pump();
      expect(moved, isEmpty, reason: 'not while it scrolls');
      await pumpFrames(tester);
      expect(moved, hasLength(1));
      semantics.dispose();
    });
  }

  testWidgets('a file Claktory kept no text of: the line alone, nothing '
      'asked', (tester) async {
    final harness = await _showing(
      tester,
      _plan,
      '# The plan\n\nIt changed.\n',
      diffable: false,
    );
    expect(find.text('This changed since you last looked.'), findsOneWidget);
    expect(find.text('Next change'), findsNothing);
    expect(harness.backend.sent.where((m) => m.hasDiffReviewFile()), isEmpty);
    expect(_bars(tester), isEmpty);
  });

  testWidgets('a plain file: bars beside the lines that changed', (
    tester,
  ) async {
    final text = [for (var i = 1; i <= 20; i++) 'line $i'].join('\n');
    await _showing(
      tester,
      _notes,
      text,
      diff: ReviewFileDiff(
        sha256: 'new',
        changes: [
          ReviewChange(firstLine: 3, lines: 2, removed: 2),
          ReviewChange(firstLine: 9, lines: 0, removed: 1),
        ],
      ),
    );
    expect(_count, '2 changes');
    final bars = _bars(tester);
    expect(bars, hasLength(2));
    expect(bars.first.height, 36, reason: 'two lines');
    expect(bars.last.height, changeGapHeight);
  });
}
