// Goals on a checklist: the person's outcomes at the top, each with how far
// its items have come, showing only its items on a click, added, edited,
// finished, dropped and removed in the app. And an extension option that's
// one of a few (the checklist's check-in), in agent settings.
import 'package:factory_app/controls.dart' show Select;
import 'package:factory_app/identity.dart' show Space;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart' show PointerDeviceKind, kSecondaryButton;
import 'package:flutter/services.dart' show LogicalKeyboardKey;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'extensions_test.dart'
    show at, checklistExtension, checklistView, now, showWith, workspace;
import 'app_test.dart' as app show builder, workspace;
import 'harness.dart';

const _android = 'Get the Android app to a link I can share';

ExtensionView _withGoals() {
  final view = checklistView();
  view.checklist.goals.addAll([
    Goal(
      id: 1,
      text: _android,
      status: ChecklistStatus.CHECKLIST_STATUS_OPEN,
      created: at(now),
      log: [ChecklistUpdate(time: at(now), text: 'Added')],
    ),
    Goal(
      id: 2,
      text: 'Ship the site',
      status: ChecklistStatus.CHECKLIST_STATUS_DONE,
      created: at(now),
    ),
  ]);
  // #2 (in progress) and #3 (open) serve G1; #1 (done) too.
  for (final item in view.checklist.items) {
    item.goal = 1;
  }
  return view;
}

Future<Harness> _panel(WidgetTester tester, ExtensionView view) async {
  final harness = await showWith(tester, workspace(openPanel: 'checklist'));
  harness.backend.extensionView.apply(view);
  await settle(tester);
  return harness;
}

void main() {
  testWidgets('the open goals at the top with how far each has come, the '
      'finished folded under All goals', (tester) async {
    await _panel(tester, _withGoals());
    expect(find.text('Goals'), findsOneWidget);
    expect(find.text('G1'), findsOneWidget);
    expect(find.text(_android), findsOneWidget);
    expect(find.text('1 of 3'), findsOneWidget);
    expect(find.text('Ship the site'), findsNothing);
    expect(
      tester.getTopLeft(find.text(_android)).dy,
      lessThan(tester.getTopLeft(find.text('Usage circles')).dy),
    );

    await tester.tap(find.text('All goals 2'));
    await settle(tester);
    expect(find.text('Ship the site'), findsOneWidget);
    expect(find.text('No items yet'), findsOneWidget);
  });

  testWidgets('past three open goals, the rest fold', (tester) async {
    final view = checklistView();
    view.checklist.goals.addAll([
      for (var id = 1; id <= 5; id++) Goal(id: id, text: 'Goal number $id'),
    ]);
    await _panel(tester, view);
    expect(find.text('Goal number 3'), findsOneWidget);
    expect(find.text('Goal number 4'), findsNothing);
    await tester.tap(find.text('All goals 5'));
    await settle(tester);
    expect(find.text('Goal number 5'), findsOneWidget);
  });

  testWidgets("a goal's click shows only its items, until Show all, Esc or "
      'a second click', (tester) async {
    final view = _withGoals();
    view.checklist.items.add(
      ChecklistItem(id: 4, text: 'Not for a goal', created: at(now)),
    );
    await _panel(tester, view);
    expect(find.text('Not for a goal'), findsOneWidget);

    await tester.tap(find.text(_android));
    await settle(tester);
    expect(find.text('Not for a goal'), findsNothing);
    expect(find.text('Usage circles'), findsOneWidget);
    expect(find.textContaining('Showing G1: $_android · 3 items'), findsOne);
    await tester.tap(find.text('Show all'));
    await settle(tester);
    expect(find.text('Not for a goal'), findsOneWidget);
    expect(find.textContaining('Showing'), findsNothing);

    await tester.tap(find.text(_android));
    await settle(tester);
    expect(find.text('Not for a goal'), findsNothing);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await settle(tester);
    expect(find.text('Not for a goal'), findsOneWidget);

    await tester.tap(find.text(_android));
    await settle(tester);
    await tester.tap(find.text(_android));
    await settle(tester);
    expect(find.text('Not for a goal'), findsOneWidget);
  });

  testWidgets('Add goal… adds one in your words', (tester) async {
    final harness = await _panel(tester, checklistView());
    expect(find.text('Goals'), findsNothing, reason: 'none yet');
    await tester.tap(find.text('Add goal…'));
    await settle(tester);
    expect(find.text('Add a goal'), findsOneWidget);
    await tester.enterText(
      find
          .descendant(
            of: find.byType(Overlay),
            matching: find.byType(EditableText),
          )
          .last,
      '  $_android ',
    );
    await tester.tap(find.text('Add'));
    await settle(tester);
    final added = harness.last.addGoal;
    expect(added.agentId, 'a1');
    expect(added.text, _android);
  });

  testWidgets('with goals, Add goal… is at the right of their heading', (
    tester,
  ) async {
    await _panel(tester, _withGoals());
    expect(find.text('Add goal…'), findsOneWidget);
    final heading = tester.getRect(find.text('Goals'));
    final add = tester.getRect(find.text('Add goal…'));
    expect(add.center.dy, moreOrLessEquals(heading.center.dy, epsilon: 4));
    expect(add.left, greaterThan(heading.right));
  });

  testWidgets('an empty checklist says what will show, and offers Add goal…', (
    tester,
  ) async {
    await _panel(
      tester,
      ExtensionView(
        extensionId: 'checklist',
        agentId: 'a1',
        title: 'Checklist',
        checklist: Checklist(),
      ),
    );
    expect(
      find.text(
        "Nothing on Builder's checklist yet. When you ask Builder for "
        "something, it shows here until it's done, with anything it's "
        'waiting for.',
      ),
      findsOneWidget,
    );
    expect(find.text('Add goal…'), findsOneWidget);
  });

  testWidgets("a goal's menu, on a right click, finishes it, and Remove asks "
      'first', (tester) async {
    final harness = await _panel(tester, _withGoals());
    await tester.tap(find.text(_android), buttons: kSecondaryButton);
    await settle(tester);
    await tester.tap(find.text('Mark done'));
    await settle(tester);
    var update = harness.last.updateGoal;
    expect(update.goalId, 1);
    expect(update.status, ChecklistStatus.CHECKLIST_STATUS_DONE);
    expect(update.hasText(), isFalse);
    expect(update.remove, isFalse);

    await tester.longPress(find.text(_android));
    await settle(tester);
    await tester.tap(find.text('Remove…'));
    await settle(tester);
    expect(find.text('Remove this goal?'), findsOneWidget);
    expect(find.text('Its items stay on the checklist.'), findsOneWidget);
    await tester.tap(find.text('Remove'));
    await settle(tester);
    update = harness.last.updateGoal;
    expect(update.remove, isTrue);
    expect(update.status, ChecklistStatus.CHECKLIST_STATUS_UNSPECIFIED);
  });

  testWidgets("a mouse's right click opens a goal's menu at the pointer, as "
      "the sidebar's do", (tester) async {
    final harness = await _panel(tester, _withGoals());
    final at = tester.getCenter(find.text(_android));
    await tester.tapAt(
      at,
      buttons: kSecondaryButton,
      kind: PointerDeviceKind.mouse,
    );
    await settle(tester);
    final item = tester.getRect(find.text('Mark done'));
    expect(item.top, inInclusiveRange(at.dy - 8, at.dy + 120));
    expect(item.left, inInclusiveRange(at.dx - 8, at.dx + 60));
    expect(find.text('Cancel'), findsNothing);
    await tester.tap(find.text('Mark done'));
    await settle(tester);
    expect(
      harness.last.updateGoal.status,
      ChecklistStatus.CHECKLIST_STATUS_DONE,
    );
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('Edit… changes its words; Reopen a finished one', (tester) async {
    final harness = await _panel(tester, _withGoals());
    await tester.tap(find.text(_android), buttons: kSecondaryButton);
    await settle(tester);
    await tester.tap(find.text('Edit…'));
    await settle(tester);
    final field = find
        .descendant(
          of: find.byType(Overlay),
          matching: find.byType(EditableText),
        )
        .last;
    expect(tester.widget<EditableText>(field).controller.text, _android);
    await tester.enterText(field, 'Get the Android app on the Play Store');
    await tester.tap(find.text('Save'));
    await settle(tester);
    expect(
      harness.last.updateGoal.text,
      'Get the Android app on the Play Store',
    );

    await tester.tap(find.text('All goals 2'));
    await settle(tester);
    await tester.tap(find.text('Ship the site'), buttons: kSecondaryButton);
    await settle(tester);
    expect(find.text('Mark done'), findsNothing);
    await tester.tap(find.text('Reopen'));
    await settle(tester);
    expect(harness.last.updateGoal.goalId, 2);
    expect(
      harness.last.updateGoal.status,
      ChecklistStatus.CHECKLIST_STATUS_OPEN,
    );
  });

  testWidgets("a choice option in an agent's settings: the default until "
      'one is chosen, sent as the choice', (tester) async {
    final snapshot = workspace();
    snapshot.extensions[1] = checklistExtension.deepCopy()
      ..options.add(
        ExtensionOption(
          id: 'nudge_every',
          label: 'Check in on its checklist',
          kind: ExtensionOptionKind.EXTENSION_OPTION_KIND_CHOICE,
          choices: [
            OptionChoice(value: 'off', label: 'Off'),
            OptionChoice(value: '30m', label: 'Every 30 minutes'),
            OptionChoice(value: '1d', label: 'Once a day'),
          ],
          defaultChoice: 'off',
        ),
      );
    final harness = await showWith(tester, snapshot);
    await tester.tap(find.text('Builder').last);
    await pumpFrames(tester);
    await unfoldExtensions(tester);
    final select = find.descendant(
      of: find
          .ancestor(
            of: find.text('Check in on its checklist'),
            matching: find.byType(Row),
          )
          .first,
      matching: find.byType(Select<String>),
    );
    await tester.ensureVisible(select);
    await pumpFrames(tester);
    final widget = tester.widget<Select<String>>(select);
    expect(widget.value, 'off');
    expect(
      [for (final option in widget.options) option.label],
      ['Off', 'Every 30 minutes', 'Once a day'],
    );
    widget.onChanged('30m');
    await pumpFrames(tester);
    await tester.tap(find.text('Save'));
    await settle(tester);
    final change = harness.last.updateAgent.extension_8;
    expect(change.id, 'checklist');
    expect(change.optionId, 'nudge_every');
    expect(change.value.choice, '30m');
  });

  testWidgets('on a phone at the largest text, goals fit 320 points', (
    tester,
  ) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    tester.platformDispatcher.textScaleFactorTestValue = 3.1;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    final snapshot = app.workspace(
      agents: [
        app.builder(working: false)
          ..extensions.add(AgentExtension(id: 'checklist', enabled: true)),
      ],
    );
    snapshot.extensions.add(checklistExtension);
    final harness = Harness(snapshot);
    harness.backend.extensionView.apply(_withGoals());
    await harness.show(tester, size: const Size(320, 568));
    await pumpFrames(tester);
    await openPhonePanel(tester, 'a1', 'checklist');
    // At the top of the list, above the items.
    await tester.scrollUntilVisible(
      find.text(_android),
      -200,
      scrollable: find.byType(Scrollable).last,
    );
    await pumpFrames(tester);
    expect(find.text(_android), findsOneWidget);
    expect(tester.getRect(find.text(_android)).right, lessThanOrEqualTo(320));
    // Its number clear of its words, a full step apart.
    expect(
      tester.getRect(find.text(_android)).left -
          tester.getRect(find.text('G1')).right,
      greaterThanOrEqualTo(Space.s),
    );
    expect(tester.takeException(), isNull);
  });
}
