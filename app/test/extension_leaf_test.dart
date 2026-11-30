// A panel the backend lays out as a pane of the agent's layout (a leaf of
// kind "extension") shows once, as that pane, named for its extension; an
// older Claktory's open panel, with no such leaf, is still the column at the
// window's right.
import 'package:factory_app/checklist.dart'
    show ChecklistView, checklistWideRows;
import 'package:factory_app/controls.dart' show Chevron;
import 'package:factory_app/identity.dart' show Palette;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart' show LogicalKeyboardKey;
import 'package:flutter/widgets.dart' show EditableText, Text;
import 'package:flutter_test/flutter_test.dart';

import 'extensions_test.dart' show checklistView, showWith, workspace;
import 'harness.dart' show settle;

Workspace _laidOut({List<double> weights = const [2, 1]}) {
  final snapshot = workspace(openPanel: 'checklist');
  snapshot.agents.firstWhere((agent) => agent.id == 'a1').layout = ViewNode(
    id: 'root',
    split: ViewSplit(
      axis: ViewAxis.VIEW_AXIS_ROW,
      children: [
        ViewNode(
          id: 'chat',
          leaf: ViewLeaf(kind: 'chat'),
        ),
        ViewNode(
          id: 'panel-1',
          leaf: ViewLeaf(kind: 'extension', path: 'checklist'),
        ),
      ],
      weights: weights,
    ),
  );
  return snapshot;
}

void main() {
  testWidgets("a panel laid out as a pane: the checklist once, in a pane "
      'named Checklist, never a file pane', (tester) async {
    final harness = await showWith(tester, _laidOut());
    harness.backend.extensionView.apply(checklistView());
    await settle(tester);
    expect(find.textContaining("can't show this kind of file"), findsNothing);
    expect(find.byType(ChecklistView), findsOneWidget);
    expect(find.text('Usage circles'), findsOneWidget);
    expect(find.text('Checklist'), findsWidgets);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("an older Claktory's open panel, with no pane for it: the "
      'column, once', (tester) async {
    final harness = await showWith(tester, workspace(openPanel: 'checklist'));
    harness.backend.extensionView.apply(checklistView());
    await settle(tester);
    expect(find.byType(ChecklistView), findsOneWidget);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('in a wide pane every row fills its width: its number 16 '
      "px from the pane's left, its age, the goals' counts and the folded "
      "groups' chevrons 16 px from its right, whatever their words", (
    tester,
  ) async {
    final harness = await showWith(tester, _laidOut(weights: [1, 3]));
    final view = checklistView();
    view.checklist.items.addAll([
      ChecklistItem(
        id: 4,
        text: 'A longer item, with a goal to show beside it',
        owner: 'a2',
        goal: 1,
        created: view.checklist.items.last.created,
      ),
    ]);
    view.checklist.goals.add(Goal(id: 1, text: 'A dashboard'));
    harness.backend.extensionView.apply(view);
    await settle(tester);
    final pane = tester.getRect(find.byType(ChecklistView));
    expect(pane.width, greaterThan(checklistWideRows));
    for (final number in ['#2', '#3', '#4']) {
      expect(
        tester.getRect(find.text(number)).left,
        pane.left + 16,
        reason: 'the number $number',
      );
    }
    final ages = find.byWidgetPredicate(
      (widget) =>
          widget is Text &&
          RegExp(r'^(now|\d+[mhd])$').hasMatch(widget.data ?? ''),
    );
    expect(ages, findsNWidgets(3));
    for (final age in ages.evaluate()) {
      expect(tester.getRect(find.byWidget(age.widget)).right, pane.right - 16);
    }
    final chevrons = find.descendant(
      of: find.byType(ChecklistView),
      matching: find.byType(Chevron),
    );
    expect(chevrons, findsAtLeast(1), reason: "folded Done's");
    for (final chevron in chevrons.evaluate()) {
      expect(
        tester.getRect(find.byWidget(chevron.widget)).right,
        pane.right - 16,
      );
    }
    expect(
      tester.getRect(find.text('0 of 1')).right,
      pane.right - 16,
      reason: 'a goal',
    );
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("? in the checklist's pane: how to read it, in a popover; its "
      'foot opens Settings → Checklist', (tester) async {
    final harness = await showWith(tester, _laidOut());
    harness.backend.extensionView.apply(checklistView());
    await settle(tester);
    expect(find.text('Open: Not started yet.'), findsNothing);
    // Typing a message, then ?: Esc still closes it.
    await tester.tap(find.byType(EditableText).first);
    await settle(tester);
    await tester.tap(find.bySemanticsLabel('How to read the checklist'));
    await settle(tester);
    expect(find.text('Open: Not started yet.'), findsOneWidget);
    // Its lines in the text's colour, readable on the layer.
    final open = find.text('Open: Not started yet.');
    expect(
      tester.widget<Text>(open).style?.color,
      Palette.of(tester.element(open)).text,
    );
    expect(
      find.text('Dropped: Won\'t be done. Shown struck through.'),
      findsOneWidget,
    );
    expect(
      find.textContaining('Builder looks again later, less and less often.'),
      findsOneWidget,
    );
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await settle(tester);
    expect(find.text('Open: Not started yet.'), findsNothing);

    await tester.tap(find.bySemanticsLabel('How to read the checklist'));
    await settle(tester);
    await tester.ensureVisible(find.text('Settings → Checklist'));
    await settle(tester);
    await tester.tap(find.text('Settings → Checklist'));
    await settle(tester);
    expect(find.text('Open: Not started yet.'), findsNothing);
    expect(harness.backend.settingsSection.value, 'checklist');
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));
}
