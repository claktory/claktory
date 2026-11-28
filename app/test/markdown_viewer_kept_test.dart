import 'dart:convert';

import 'package:factory_app/markdown.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'panes_test.dart' show beside, showPanes;

const _essay = '''# On rivers

The first paragraph sets the scene.

The second paragraph makes the claim, and it is far too long.

The third one ends it.
''';

const _path = '/w/essay.md';

/// A thread of Builder's on "makes the claim".
Thread _thread() {
  const exact = 'makes the claim';
  const rendered =
      'On rivers\nThe first paragraph sets the scene.\n'
      'The second paragraph ';
  return Thread(
    id: 't1',
    agentId: 'a1',
    path: _path,
    kind: 'markdown',
    versionSha256: 'v1',
    status: ThreadStatus.THREAD_STATUS_OPEN,
    anchor: AnchorState.ANCHOR_STATE_ANCHORED,
    rendered: TextAnchor(
      start: rendered.length,
      end: rendered.length + exact.length,
      exact: exact,
    ),
    originalExact: exact,
    comments: [ThreadComment(id: 'c1', body: 'Lead with this.', draft: true)],
  );
}

Future<Harness> _show(WidgetTester tester) async {
  final harness = await showPanes(
    tester,
    beside('text', _path),
    files: {
      _path: FileContent(
        path: _path,
        mime: 'text/markdown',
        size: Int64(utf8.encode(_essay).length),
        data: utf8.encode(_essay),
        sha256: 'v1',
      ),
    },
  );
  tester.view.physicalSize = const Size(2000, 900);
  harness.backend.threads.apply(
    ThreadList(path: _path, versionSha256: 'v1', threads: const []),
  );
  await settle(tester);
  await tester.pump();
  await tester.pump();
  return harness;
}

/// The file's rendered Markdown.
Finder get _file => find.byWidgetPredicate(
  (widget) => widget is Markdown && widget.text == _essay,
);

/// The background colors painted behind [text].
List<Color> _marksOn(WidgetTester tester, String text) => [
  for (final widget in tester.widgetList<RichText>(find.byType(RichText)))
    ...() {
      final colors = <Color>[];
      widget.text.visitChildren((span) {
        if (span is TextSpan &&
            span.text == text &&
            span.style?.backgroundColor != null) {
          colors.add(span.style!.backgroundColor!);
        }
        return true;
      });
      return colors;
    }(),
];

void main() {
  testWidgets('an open Markdown file is neither parsed nor built again for '
      'a change elsewhere in the Workspace', (tester) async {
    final harness = await _show(tester);
    expect(_file, findsOneWidget);
    final built = tester.widget(_file);
    final parses = Markdown.parses;
    final workspace = harness.backend.workspace.workspace.deepCopy();
    workspace.agents.firstWhere((agent) => agent.id == 'rivet').role = 'Boss';
    await harness.apply(tester, workspace);
    await tester.pump();
    expect(tester.widget(_file), same(built));
    expect(Markdown.parses, parses);
  });

  testWidgets('a Markdown built again with the same text parses it once', (
    tester,
  ) async {
    final color = ValueNotifier(const Color(0xFF000000));
    addTearDown(color.dispose);
    await tester.pumpWidget(
      Directionality(
        textDirection: TextDirection.ltr,
        child: MediaQuery(
          data: const MediaQueryData(),
          child: SingleChildScrollView(
            child: ValueListenableBuilder(
              valueListenable: color,
              builder: (context, color, _) => Markdown(_essay, color: color),
            ),
          ),
        ),
      ),
    );
    final parses = Markdown.parses;
    color.value = const Color(0xFF333333);
    await tester.pump();
    expect(Markdown.parses, parses, reason: 'the same text');
    expect(
      find.textContaining('makes the claim', findRichText: true),
      findsOneWidget,
    );
  });

  testWidgets('a thread added while the file shows is highlighted at once, '
      "shows when it's picked, and takes its agent's new color", (
    tester,
  ) async {
    final harness = await _show(tester);
    expect(_marksOn(tester, 'makes the claim'), isEmpty);
    harness.backend.threads.apply(
      ThreadList(path: _path, versionSha256: 'v1', threads: [_thread()]),
    );
    await tester.pump();
    await tester.pump();
    final before = _marksOn(tester, 'makes the claim');
    expect(before, hasLength(1));

    // Picked, its passage shows it at once.
    await tester.tap(find.text('Lead with this.'));
    await tester.pump();
    final picked = _marksOn(tester, 'makes the claim');
    expect(picked, hasLength(1));
    expect(picked.single, isNot(before.single));

    final workspace = harness.backend.workspace.workspace.deepCopy();
    workspace.agents.firstWhere((agent) => agent.id == 'a1').color = 'green';
    await harness.apply(tester, workspace);
    await tester.pump();
    final after = _marksOn(tester, 'makes the claim');
    expect(after, hasLength(1));
    expect(after.single, isNot(picked.single));
  });
}
