// The checklist in a wide pane: one line per item with its chips, bands
// that hold at the top as their rows scroll, an item opened as a page
// (beside the list, or in its place, with Back), J, K, Enter and Esc, and,
// expanded, the board (⌘B).
import 'package:factory_app/checklist.dart';
import 'package:factory_app/mobile/back.dart';
import 'package:factory_app/mobile/device.dart' show hardwareKeyboard;
import 'package:factory_app/panes.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/selection.dart' show SelectableArea;
import 'package:flutter/gestures.dart' show PointerDeviceKind;
import 'package:flutter/rendering.dart' show RenderParagraph;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'extensions_test.dart' show at, now, workspace;
import 'harness.dart';

Checklist _checklist({int open = 3}) => Checklist(
  goals: [Goal(id: 1, text: 'Ship the router')],
  items: [
    ChecklistItem(
      id: 1,
      text: 'Install the router',
      status: ChecklistStatus.CHECKLIST_STATUS_BLOCKED,
      created: at(now.subtract(const Duration(hours: 3))),
      blockedOn: 'person',
      blockedKind: BlockedKind.BLOCKED_KIND_PERSON_DECISION,
      goal: 1,
    ),
    ChecklistItem(
      id: 2,
      text: 'Check the cables',
      status: ChecklistStatus.CHECKLIST_STATUS_IN_PROGRESS,
      owner: 'a2',
      note: 'Two of five done',
      created: at(now.subtract(const Duration(days: 2))),
      goal: 1,
      log: [
        ChecklistUpdate(
          time: at(now.subtract(const Duration(days: 2))),
          text: 'Added',
        ),
      ],
    ),
    for (var id = 10; id < 10 + open; id++)
      ChecklistItem(
        id: id,
        text: 'Open thing $id',
        created: at(now.subtract(const Duration(minutes: 5))),
      ),
  ],
);

Future<Harness> _show(
  WidgetTester tester, {
  required double width,
  Checklist? checklist,
  bool expanded = false,
  bool selectable = false,
  PhoneBack? back,
}) async {
  final harness = Harness(workspace());
  Widget view = ChecklistView(
    checklist: checklist ?? _checklist(),
    agentId: 'a1',
    now: now,
  );
  if (expanded) {
    view = ExpandedPane(
      agent: harness.backend.workspace.agent('a1')!,
      opened: const [],
      onBack: () {},
      child: view,
    );
  }
  // In a pane's selectable area, as the app shows it.
  if (selectable) view = SelectableArea(child: view);
  if (back != null) view = PhoneBackScope(back: back, child: view);
  await harness.show(tester, size: Size(width, 700), home: view);
  await pumpFrames(tester);
  return harness;
}

void main() {
  testWidgets('wide, each item on one line: its chips after its words', (
    tester,
  ) async {
    await _show(tester, width: 800);
    expect(tester.takeException(), isNull);
    final words = tester.getRect(find.text('Check the cables'));
    final note = tester.getRect(find.text('Two of five done'));
    expect(note.center.dy, closeTo(words.center.dy, 2));
    expect(note.left, greaterThan(words.right));
    // The goal's chip, after the wait's, and the row's number.
    expect(find.text('Ship the router'), findsWidgets);
    expect(find.text('#2'), findsOneWidget);
    expect(find.text("Builder hasn't asked you yet"), findsOneWidget);
  });

  testWidgets('narrow, the note goes under the words, no chips', (
    tester,
  ) async {
    await _show(tester, width: checklistWideRows - 40);
    final words = tester.getRect(find.text('Check the cables'));
    final note = tester.getRect(find.text('Two of five done'));
    expect(note.top, greaterThanOrEqualTo(words.bottom));
  });

  testWidgets('as the row narrows its chips give way, the goal first, '
      'before its words are cut; one on you stays', (tester) async {
    const long =
        'Write the launch announcement for the newsletter and the blog '
        'with screenshots';
    const waits =
        'Pick the launch date for the newsletter, the blog and the store '
        'listing';
    final checklist = _checklist()
      ..items[1].text = long
      ..items[0].text = waits;
    bool cut(String words) => tester
        .renderObject<RenderParagraph>(
          find.descendant(
            of: find.text(words),
            matching: find.byType(RichText),
          ),
        )
        .didExceedMaxLines;
    Set<String> chipsOf(String words) => {
      for (final chip in ['Two of five done', 'Ship the router'])
        if (find
            .descendant(
              of: find
                  .ancestor(of: find.text(words), matching: find.byType(Row))
                  .first,
              matching: find.text(chip),
            )
            .evaluate()
            .isNotEmpty)
          chip,
    };
    for (final width in [1600.0, 1000.0, 800.0, 680.0, 560.0]) {
      await _show(tester, width: width, checklist: checklist);
      final shown = chipsOf(long);
      if (cut(long)) expect(shown, isEmpty, reason: 'at $width');
      if (shown.contains('Ship the router')) {
        expect(shown, contains('Two of five done'), reason: 'at $width');
      }
      if (width == 1600) expect(shown, hasLength(2));
      expect(
        find.text("Builder hasn't asked you yet"),
        findsOneWidget,
        reason: 'at $width',
      );
    }
  });

  testWidgets("a group's band holds at the top while its rows scroll", (
    tester,
  ) async {
    await _show(tester, width: 800, checklist: _checklist(open: 40));
    final list = tester.getRect(find.byType(CustomScrollView));
    await tester.drag(find.text('Open thing 12'), const Offset(0, -500));
    await pumpFrames(tester);
    expect(find.text('Open thing 10'), findsNothing);
    final band = tester.getRect(find.text('Open'));
    expect(band.top - list.top, lessThan(20));
    // Rows pass under it, never over it.
    expect(tester.takeException(), isNull);
  });

  testWidgets('wide enough, an item opens beside the list; Close or Esc '
      'shuts it', (tester) async {
    await _show(tester, width: 1300);
    await tester.tap(find.text('Check the cables'));
    await pumpFrames(tester);
    expect(find.text("Builder's checklist › #2"), findsOneWidget);
    // The list stays.
    expect(find.text('Install the router'), findsOneWidget);
    // Its properties, and who changes it.
    for (final name in ['Status', 'Owner', 'Goal']) {
      expect(find.text(name), findsOneWidget, reason: name);
    }
    expect(find.text('In progress'), findsWidgets);
    expect(
      find.text(
        "Only Tester changes this item's status. Reply to tell Tester what "
        'to do.',
      ),
      findsOneWidget,
    );
    expect(find.textContaining('Added by you on '), findsOneWidget);
    expect(find.text('Activity'), findsOneWidget);
    await tester.tap(find.bySemanticsLabel('Close #2'));
    await pumpFrames(tester);
    expect(find.text("Builder's checklist › #2"), findsNothing);

    await tester.tap(find.text('Install the router'));
    await pumpFrames(tester);
    expect(find.text("Builder's checklist › #1"), findsOneWidget);
    // On its page, no "Open it to reply".
    expect(find.text("Builder hasn't asked you yet."), findsOneWidget);
    expect(find.textContaining('Open it to reply'), findsNothing);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await pumpFrames(tester);
    expect(find.text("Builder's checklist › #1"), findsNothing);
  });

  testWidgets('narrower, an item opens in the list\'s place, with Back', (
    tester,
  ) async {
    await _show(tester, width: 700);
    await tester.tap(find.text('Check the cables'));
    await pumpFrames(tester);
    expect(find.text("Builder's checklist › #2"), findsOneWidget);
    expect(find.text('Install the router'), findsNothing);
    await tester.tap(find.bySemanticsLabel('Back to the checklist'));
    await pumpFrames(tester);
    expect(find.text('Install the router'), findsOneWidget);
  });

  testWidgets('J and K move along the items, Enter opens one, Esc comes '
      'back', (tester) async {
    await _show(tester, width: 1300);
    await tester.tap(find.text('Install the router'));
    await pumpFrames(tester);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await pumpFrames(tester);
    // From #1 (waiting for the person), down to #2 (in progress), then
    // the first open item and back up.
    await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyK);
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await pumpFrames(tester);
    expect(find.text("Builder's checklist › #2"), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await pumpFrames(tester);
    expect(find.text("Builder's checklist › #10"), findsOneWidget);
  });

  testWidgets('expanded, ⌘B shows the board and a card opens its item', (
    tester,
  ) async {
    await _show(tester, width: 1300, expanded: true);
    expect(find.text('List'), findsOneWidget);
    expect(find.text('Board'), findsOneWidget);
    await tester.tap(find.text('Install the router'));
    await pumpFrames(tester);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await pumpFrames(tester);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyB);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
    await pumpFrames(tester);
    // A column per group, side by side.
    final waiting = tester.getRect(find.text('Waiting for you'));
    final open = tester.getRect(find.text('Open').first);
    expect(open.left, greaterThan(waiting.right));
    expect((open.top - waiting.top).abs(), lessThan(4));
    await tester.tap(find.text('Check the cables'));
    await pumpFrames(tester);
    expect(find.text("Builder's checklist › #2"), findsOneWidget);
    await tester.tap(find.text('List'));
    await pumpFrames(tester);
    expect(tester.takeException(), isNull);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('expanded, ⌘B and J work at once, with nothing clicked', (
    tester,
  ) async {
    await _show(tester, width: 1300, expanded: true);
    await pumpFrames(tester);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyB);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
    await pumpFrames(tester);
    final waiting = tester.getRect(find.text('Waiting for you'));
    final open = tester.getRect(find.text('Open').first);
    expect(open.left, greaterThan(waiting.right));
    await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyB);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
    await pumpFrames(tester);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await pumpFrames(tester);
    expect(find.text("Builder's checklist › #1"), findsOneWidget);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('a drag across the board leaves ⌘B working', (tester) async {
    await _show(tester, width: 1300, expanded: true, selectable: true);
    Future<void> commandB() async {
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyB);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await pumpFrames(tester);
    }

    await commandB();
    expect(find.text('Board'), findsOneWidget);
    final card = tester.getCenter(find.text('Check the cables'));
    // From empty space at the bottom right, across the cards, let go on one.
    final gesture = await tester.startGesture(
      const Offset(1250, 650),
      kind: PointerDeviceKind.mouse,
    );
    await tester.pump();
    for (var step = 1; step <= 10; step++) {
      await gesture.moveTo(
        Offset.lerp(const Offset(1250, 650), card, step / 10)!,
      );
      await tester.pump(const Duration(milliseconds: 16));
    }
    await gesture.up();
    await pumpFrames(tester);
    final cards = tester.getRect(find.text('Open').first);
    await commandB();
    // Back to the list: Open's heading is no longer a column's.
    expect(tester.getRect(find.text('Open').first), isNot(cards));
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('the board is this device\'s choice: kept by its Claktory, '
      'shown as it says, and switched with its keys as set', (tester) async {
    final harness = Harness(workspace())
      ..backend.presentation.value = Presentation(checklistBoard: true);
    harness.backend.workspace.apply(
      harness.backend.workspace.workspace.deepCopy()
        ..shortcuts.add(
          Shortcut(
            action: 'checklist_layout',
            bindings: [ShortcutBinding(keys: 'Primary+Shift+l')],
          ),
        ),
    );
    await harness.show(
      tester,
      size: const Size(1300, 700),
      home: ExpandedPane(
        agent: harness.backend.workspace.agent('a1')!,
        opened: const [],
        onBack: () {},
        child: ChecklistView(checklist: _checklist(), agentId: 'a1', now: now),
      ),
    );
    await pumpFrames(tester);
    expect(checklistLayoutHere.value, isTrue);
    // A board, as the device chose: a column per group.
    final waiting = tester.getRect(find.text('Waiting for you'));
    expect(
      tester.getRect(find.text('Open').first).left,
      greaterThan(waiting.right),
    );
    // Its keys as set, named in the hint; ⌘B no longer does it.
    expect(find.text('⇧⌘L'), findsOneWidget);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyB);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
    await pumpFrames(tester);
    expect(
      harness.backend.sent.where((m) => m.hasSetChecklistLayout()),
      isEmpty,
    );
    await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyL);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
    await pumpFrames(tester);
    final sent = harness.backend.sent.lastWhere(
      (m) => m.hasSetChecklistLayout(),
    );
    expect(sent.setChecklistLayout.board, isFalse);
    expect(
      tester.getRect(find.text('Open').first).left,
      lessThan(waiting.right),
    );
    await tester.pumpWidget(const SizedBox());
    await tester.pump();
    expect(checklistLayoutHere.value, isFalse);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('beside the conversation, no board', (tester) async {
    await _show(tester, width: 1300);
    expect(find.text('Board'), findsNothing);
  });

  testWidgets("a handoff chain: where it stands on the row and the agents "
      'in order on its page', (tester) async {
    final checklist = _checklist();
    checklist.items[1]
      ..chain.addAll(['a1', 'a2', 'a3'])
      ..chainStep = 1;
    await _show(tester, width: 1300, checklist: checklist);
    final words = tester.getRect(find.text('Check the cables'));
    final step = tester.getRect(find.text('Step 2 of 3'));
    expect(step.center.dy, closeTo(words.center.dy, 2));
    await tester.tap(find.text('Check the cables'));
    await pumpFrames(tester);
    expect(
      find.textContaining('Handoff chain', findRichText: true),
      findsOneWidget,
    );
  });

  testWidgets("narrow, a handoff chain's step leads the line under the "
      'words', (tester) async {
    final checklist = _checklist();
    checklist.items[1]
      ..chain.addAll(['a1', 'a2', 'a3'])
      ..chainStep = 1;
    await _show(tester, width: checklistWideRows - 40, checklist: checklist);
    expect(find.text('Step 2 of 3 · Two of five done'), findsOneWidget);
  });

  testWidgets("Android's Back goes from an item opened in the list's "
      'place back to the list, and only then to the pane', (tester) async {
    final back = PhoneBack.root();
    addTearDown(back.dispose);
    await _show(tester, width: 700, back: back);
    expect(back.target, isNull);
    await tester.tap(find.text('Check the cables'));
    await pumpFrames(tester);
    expect(find.text("Builder's checklist › #2"), findsOneWidget);
    final target = back.target;
    expect(target, isNotNull);
    expect(back.commit(target!), isTrue);
    await pumpFrames(tester);
    expect(find.text("Builder's checklist › #2"), findsNothing);
    expect(find.text('Install the router'), findsOneWidget);
    expect(back.target, isNull);
    // Beside the list, Back leaves it to the pane.
    await _show(tester, width: 1300, back: back);
    await tester.tap(find.text('Check the cables'));
    await pumpFrames(tester);
    expect(find.text("Builder's checklist › #2"), findsOneWidget);
    expect(back.target, isNull);
  }, variant: TargetPlatformVariant.only(TargetPlatform.android));

  testWidgets("on a full-width iPad, rows, goals and folds are a finger's "
      'height', (tester) async {
    final checklist = _checklist()
      ..goals.addAll([
        for (var id = 2; id <= 4; id++) Goal(id: id, text: 'Goal $id'),
      ])
      ..items.add(
        ChecklistItem(
          id: 30,
          text: 'Later',
          status: ChecklistStatus.CHECKLIST_STATUS_PARKED,
          created: at(now),
        ),
      );
    for (final width in [checklistWideRows - 40, 1000.0]) {
      await _show(tester, width: width, checklist: checklist);
      double height(Finder finder) => tester
          .getRect(
            find.ancestor(of: finder, matching: find.byType(Container)).first,
          )
          .height;
      for (final label in [
        'Ship the router',
        'Add goal…',
        'All goals 4',
        'Open thing 10',
        'Parked',
      ]) {
        expect(
          height(find.text(label).first),
          greaterThanOrEqualTo(44),
          reason: '$label at $width',
        );
      }
      await tester.tap(find.text('All goals 4'));
      await pumpFrames(tester);
      expect(
        height(find.text('Show fewer')),
        greaterThanOrEqualTo(44),
        reason: 'Show fewer at $width',
      );
      await tester.tap(find.text('Show fewer'));
      await pumpFrames(tester);
    }
  }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));

  testWidgets("at the largest text a goal's number stays whole, beside its "
      'words', (tester) async {
    tester.platformDispatcher.textScaleFactorTestValue = 3.1;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    await _show(tester, width: 1000);
    expect(tester.takeException(), isNull);
    final number = find.text('G1');
    final paragraph = tester.renderObject<RenderParagraph>(
      find.descendant(of: number, matching: find.byType(RichText)),
    );
    final oneLine = paragraph.getDryLayout(const BoxConstraints()).height;
    expect(paragraph.size.height, closeTo(oneLine, 0.5));
    expect(
      tester.getRect(number).right,
      lessThanOrEqualTo(
        tester.getRect(find.text('Ship the router').first).left,
      ),
    );
  });

  testWidgets('at accessibility text sizes a wide pane keeps the two-line '
      'rows, nothing split', (tester) async {
    tester.platformDispatcher.textScaleFactorTestValue = 3.1;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    await _show(tester, width: 1000);
    expect(tester.takeException(), isNull);
    final words = tester.getRect(find.text('Check the cables'));
    final note = tester.getRect(find.text('Two of five done'));
    expect(note.top, greaterThanOrEqualTo(words.bottom));
  });

  testWidgets("on an iPad, ⌘B's hint shows only while a keyboard is "
      'attached', (tester) async {
    addTearDown(() => hardwareKeyboard.value = false);
    hardwareKeyboard.value = false;
    await _show(tester, width: 1300, expanded: true);
    expect(find.text('Board'), findsOneWidget);
    expect(find.text('⌘B'), findsNothing);
    hardwareKeyboard.value = true;
    await pumpFrames(tester);
    expect(find.text('⌘B'), findsOneWidget);
  }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));
}
