// A review request on an iPad, from the conversation's Needs you chip: its
// drop-down as wide as the pane allows, up to 440 pt, and the file's tile
// opening the file as a pane beside the conversation, folding the
// drop-down. With SHOTS set, a PNG of the card opened in it:
//   SHOTS=/tmp/review flutter test test/ipad/review_card_test.dart
import 'dart:io';
import 'dart:ui' as ui;

import 'package:factory_app/inbox.dart';
import 'package:flutter/rendering.dart' show OffsetLayer;
import 'package:factory_app/ipad/workbench.dart'
    show WorkbenchFocus, WorkbenchScope;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/review_tile.dart';
import 'package:factory_app/shell.dart' show Shell;
import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../harness.dart';
import 'as_ipad.dart';

const _path = '/Users/me/bakery/site/menu.md';

Future<Harness> _show(WidgetTester tester, Size size) async {
  asIPad();
  final harness = Harness(
    Workspace(
      projects: [Project(id: 'p1', name: 'Bakery', path: '/Users/me/bakery')],
      agents: [
        Agent(
          id: 'june',
          name: 'June',
          projectId: 'p1',
          modelAvailable: true,
          waitingSeqs: [Int64(1)],
        ),
      ],
      selectedAgentId: 'june',
    ),
  );
  final review = Entry(
    seq: Int64(1),
    timestampMs: Int64(DateTime(2026, 11, 26, 9).millisecondsSinceEpoch),
    askPerson: AskPerson(
      id: 'q1',
      title: 'Review the menu',
      reviewPath: _path,
      state: AskPersonState.ASK_PERSON_STATE_PENDING,
    ),
  );
  harness.backend.entriesById['june/1'] = review;
  harness.backend.transcript.load(
    Transcript(agentId: 'june', entries: [review]),
  );
  final focus = WorkbenchFocus();
  addTearDown(focus.dispose);
  await harness.show(
    tester,
    size: size,
    home: WorkbenchScope(
      focus: focus,
      child: const Shell(rail: SizedBox(width: 56)),
    ),
  );
  await settle(tester);
  return harness;
}

Future<void> _openChip(WidgetTester tester) async {
  await tester.tap(find.text('1 needs you'));
  await settle(tester);
}

/// The drop-down's width, and what it should be: its pane's less the
/// chip's 12 pt each side, up to 440.
(double, double) _widths(WidgetTester tester) {
  final pane = tester.getSize(
    find
        .ancestor(of: find.byType(NeedsYouChip), matching: find.byType(Stack))
        .first,
  );
  final panel = tester.getSize(
    find
        .ancestor(
          of: find.byType(NeedsYouList),
          matching: find.byType(Container),
        )
        .first,
  );
  return (panel.width, pane.width - 24 < 440 ? pane.width - 24 : 440);
}

Future<void> _shot(WidgetTester tester, String name) async {
  final folder = Platform.environment['SHOTS'];
  if (folder == null) return;
  final boundary = tester.binding.renderViews.first;
  final layer = boundary.debugLayer! as OffsetLayer;
  final image = await tester.runAsync(
    () => layer.toImage(Offset.zero & boundary.size, pixelRatio: 1),
  );
  final bytes = await tester.runAsync(
    () => image!.toByteData(format: ui.ImageByteFormat.png),
  );
  Directory(folder).createSync(recursive: true);
  File('$folder/$name.png').writeAsBytesSync(bytes!.buffer.asUint8List());
}

void main() {
  for (final size in [const Size(1366, 1024), const Size(700, 1000)]) {
    testWidgets('at ${size.width.toInt()} pt the drop-down is as wide as '
        'its pane less 24, up to 440', (tester) async {
      await _show(tester, size);
      await _openChip(tester);
      final (width, expected) = _widths(tester);
      expect(width, moreOrLessEquals(expected));
    });
  }

  testWidgets("the file's tile opens it as a pane beside the conversation, "
      'and the drop-down folds', (tester) async {
    final harness = await _show(tester, const Size(1000, 800));
    await _openChip(tester);
    await tester.tap(
      find
          .descendant(
            of: find.byType(NeedsYouList),
            matching: find.text('Review the menu'),
          )
          .first,
    );
    await settle(tester);
    await settle(tester);
    await _shot(tester, 'opened');
    await tester.tap(
      find.descendant(
        of: find.byType(NeedsYouList),
        matching: find.byType(ReviewFileTile),
      ),
    );
    await settle(tester);
    await settle(tester);
    final layouts = [
      for (final sent in harness.backend.sent)
        if (sent.hasSetLayout()) sent.setLayout,
    ];
    expect(layouts, isNotEmpty);
    expect(layouts.last.agentId, 'june');
    expect(find.byType(NeedsYouList), findsNothing);
  });
}
