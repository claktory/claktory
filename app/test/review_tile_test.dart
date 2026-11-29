// A review request's file: on its card a tile that's one button (the
// folder in short, the changed line when the file changed since the
// person last answered on it, the full path under a pointer, Review, Copy
// path and Share on a long press), and on a closed row a Review of its
// own.

import 'package:factory_app/files_on.dart';
import 'package:factory_app/ipad/link_drag.dart' show FileDrag;
import 'package:factory_app/inbox.dart'
    show NeedsYouChip, NeedsYouItem, NeedsYouList;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/review_tile.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart' show RenderParagraph;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

const _path = '/Users/me/bakery/site/menu.md';

Workspace _workspace() => Workspace(
  projects: [
    Project(id: 'p1', name: 'Bakery', path: '/Users/me/bakery'),
    Project(id: 'p2', name: 'Shop', path: '/Users/me/bakery/shop'),
  ],
  agents: [
    Agent(
      id: 'june',
      name: 'June',
      modelAvailable: true,
      waitingSeqs: [Int64(7)],
    ),
  ],
  selectedAgentId: 'june',
);

Entry _review({bool pending = true, bool withdrawn = false}) => Entry(
  seq: Int64(7),
  askPerson: AskPerson(
    id: 'ask7',
    title: 'Review the menu',
    reviewPath: _path,
    withdrawn: withdrawn,
    state: pending
        ? AskPersonState.ASK_PERSON_STATE_PENDING
        : AskPersonState.ASK_PERSON_STATE_ANSWERED,
  ),
);

Future<Harness> _tile(
  WidgetTester tester, {
  bool changed = false,
  VoidCallback? onReview,
  TargetPlatform platform = TargetPlatform.macOS,
  Size size = const Size(600, 400),
  String path = _path,
}) async {
  debugDefaultTargetPlatformOverride = platform;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  final harness = Harness(_workspace());
  await harness.show(
    tester,
    size: size,
    home: Align(
      alignment: Alignment.topLeft,
      child: SizedBox(
        width: 340,
        child: ReviewFileTile(path: path, changed: changed, onReview: onReview),
      ),
    ),
  );
  await settle(tester);
  return harness;
}

void main() {
  test('the folder in short: the project by name, the deepest that holds '
      "it, then what's under it; outside every project, from home", () {
    final workspace = _workspace();
    expect(reviewFolder(workspace, _path), 'Bakery › site');
    expect(reviewFolder(workspace, '/Users/me/bakery/menu.md'), 'Bakery');
    expect(
      reviewFolder(workspace, '/Users/me/bakery/shop/items/a.md'),
      'Shop › items',
    );
    expect(
      reviewFolder(workspace, '/Users/me/bakery-old/a.md'),
      '~/bakery-old',
    );
    expect(reviewFolder(workspace, '/srv/notes/a.md'), '/srv/notes');
  });

  testWidgets('the whole tile opens the file; VoiceOver hears one button '
      'with its name and folder', (tester) async {
    final semantics = tester.ensureSemantics();
    var reviewed = 0;
    await _tile(tester, onReview: () => reviewed++);
    expect(find.text('menu.md'), findsOneWidget);
    expect(find.text('Bakery › site'), findsOneWidget);
    expect(find.text(reviewChangedWords), findsNothing);
    await tester.tap(find.text('Bakery › site'));
    await settle(tester);
    expect(reviewed, 1);
    expect(
      find.bySemanticsLabel('Review menu.md, in Bakery › site'),
      findsOneWidget,
    );
    semantics.dispose();
  });

  testWidgets("a placed agent's file lifts out from the computer it works "
      'on', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = Harness(_workspace());
    await harness.show(
      tester,
      home: FilesOn(
        computerId: 'mini',
        child: Align(
          alignment: Alignment.topLeft,
          child: SizedBox(
            width: 340,
            child: ReviewFileTile(path: _path, onReview: () {}),
          ),
        ),
      ),
    );
    await settle(tester);
    expect(tester.widget<FileDrag>(find.byType(FileDrag)).computerId, 'mini');
  });

  testWidgets('changed since the person last answered on it, it says so', (
    tester,
  ) async {
    await _tile(tester, changed: true, onReview: () {});
    expect(
      find.textContaining(reviewChangedWords, findRichText: true),
      findsOneWidget,
    );
  });

  testWidgets('a right click opens its menu at the pointer', (tester) async {
    var reviewed = 0;
    await _tile(tester, onReview: () => reviewed++);
    final at = tester.getCenter(find.text('menu.md'));
    await tester.tapAt(
      at,
      buttons: kSecondaryMouseButton,
      kind: PointerDeviceKind.mouse,
    );
    await settle(tester);
    expect(find.text('Copy path'), findsOneWidget);
    expect(find.text('Cancel'), findsNothing, reason: 'a menu, not a sheet');
    expect(
      (tester.getTopLeft(find.text('Review').last) - at).distance,
      lessThan(80),
    );
    await tester.tap(find.text('Review').last);
    await settle(tester);
    expect(reviewed, 1);
  });

  testWidgets('on a phone a long name is cut once, in its middle, as much '
      'as it must: its extension shows', (tester) async {
    const name = 'quarterly-field-notes-for-the-north-garden-and-shoreline.md';
    await _tile(
      tester,
      onReview: () {},
      platform: TargetPlatform.iOS,
      size: const Size(375, 667),
      path: '/Users/me/bakery/site/$name',
    );
    final shown = tester
        .widget<Text>(
          find.descendant(
            of: find.byType(MiddleCutText),
            matching: find.byType(Text),
          ),
        )
        .data!;
    expect(shown, endsWith('.md'));
    expect(shown, startsWith('quar'));
    expect('…'.allMatches(shown), hasLength(1));
    expect(shown.length, lessThan(name.length));
    final text = tester.renderObject<RenderParagraph>(
      find.descendant(
        of: find.byType(MiddleCutText),
        matching: find.byType(RichText),
      ),
    );
    expect(text.didExceedMaxLines, isFalse);
  });

  testWidgets('under a pointer, its full path', (tester) async {
    await _tile(tester, onReview: () {});
    final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(location: Offset.zero);
    addTearDown(mouse.removePointer);
    await mouse.moveTo(tester.getCenter(find.text('menu.md')));
    await tester.pump(const Duration(seconds: 1));
    await settle(tester);
    expect(find.text(_path), findsOneWidget);
  });

  testWidgets('on a phone a thumb\'s tap tall; a long press offers Review '
      'and Copy path, titled with the path', (tester) async {
    var reviewed = 0;
    await _tile(
      tester,
      onReview: () => reviewed++,
      platform: TargetPlatform.iOS,
      size: const Size(390, 844),
    );
    expect(
      tester.getSize(find.byType(ReviewFileTile)).height,
      greaterThanOrEqualTo(ReviewFileTile.phoneHeight),
    );
    await tester.longPress(find.text('menu.md'));
    await settle(tester);
    expect(find.text(_path), findsOneWidget);
    expect(find.text('Copy path'), findsOneWidget);
    await tester.tap(find.text('Review').last);
    await settle(tester);
    expect(reviewed, 1);
  });

  testWidgets('taken back, the file alone: not a button, no Review', (
    tester,
  ) async {
    final semantics = tester.ensureSemantics();
    await _tile(tester);
    expect(find.text('Review'), findsNothing);
    expect(find.bySemanticsLabel('menu.md, in Bakery › site'), findsOneWidget);
    semantics.dispose();
  });

  test('a closed row gets its own Review only while its review waits', () {
    expect(showsReviewButton(_review()), isTrue);
    expect(showsReviewButton(_review(pending: false)), isFalse);
    expect(showsReviewButton(_review(withdrawn: true)), isFalse);
    expect(
      showsReviewButton(Entry(askPerson: AskPerson(title: 'Ship it?'))),
      isFalse,
    );
    expect(showsReviewButton(null), isFalse);
  });

  testWidgets("a closed row's Review opens the file beside June's "
      'conversation, as the card\'s does', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = Harness(_workspace());
    await harness.show(
      tester,
      size: const Size(1200, 800),
      home: Center(
        child: ReviewRowButton(
          item: const NeedsYouItem.entry('june', 7),
          entry: _review(),
        ),
      ),
    );
    await settle(tester);
    await tester.tap(find.text('Review'));
    await settle(tester);
    expect(harness.last.hasSetLayout(), isTrue);
    expect(harness.last.setLayout.agentId, 'june');
  });

  testWidgets("Review in the chip's drop-down folds it, so the file it "
      'opens beside the conversation is in sight', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = Harness(
      _workspace()
        ..agents.add(Agent(id: 'omar', name: 'Omar', modelAvailable: true))
        ..selectedAgentId = 'omar',
    );
    harness.backend.entriesById['june/7'] = _review();
    await harness.show(tester, size: const Size(1200, 800));
    await settle(tester);
    await tester.tap(find.text('1 needs you'));
    await settle(tester);
    await settle(tester);
    final inChip = find.descendant(
      of: find.byType(NeedsYouChip),
      matching: find.text('Review'),
    );
    expect(inChip, findsOneWidget);
    await tester.tap(inChip);
    await settle(tester);
    expect(find.byType(NeedsYouList), findsNothing);
    expect(harness.last.hasSetLayout(), isTrue);
    expect(harness.last.setLayout.agentId, 'june');
  });
}
