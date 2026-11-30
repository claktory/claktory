// A lead's checklist and its whole team's: the switch, the bands with
// whose list each item is on, the request and landed chips, the line for
// requests on no item, Blocked grouped by what it waits on, Show N more,
// the item page's request, and asking again when a checklist changes.
import 'package:factory_app/checklist.dart';
import 'package:factory_app/extension_pane.dart' show extensionPaneDetails;
import 'package:factory_app/find.dart' show FindScope;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/rendering.dart' show RenderParagraph;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'extensions_test.dart' show agent, at, checklistExtension, now;
import 'harness.dart';
import 'ipad/as_ipad.dart';

/// a1 (Builder) leads a2 (Tester).
Workspace _workspace({bool leads = true}) => Workspace(
  projects: [Project(id: 'p1', name: 'Factory', path: '/Users/me/factory')],
  agents: [
    agent('a1', 'Builder', 'p1'),
    agent('a2', 'Tester', 'p1')..leadId = leads ? 'a1' : '',
  ],
  extensions: [checklistExtension],
  selectedAgentId: 'a1',
  checklistsRevision: Int64(1),
);

final _fourDaysAgo = now.subtract(const Duration(days: 4));

ChecklistItem _waiting() => ChecklistItem(
  id: 647,
  list: 'a1',
  text: 'Android on Google Play',
  status: ChecklistStatus.CHECKLIST_STATUS_BLOCKED,
  owner: 'a2',
  waitsOnPerson: true,
  blockedKind: BlockedKind.BLOCKED_KIND_PERSON_ACTION,
  created: at(_fourDaysAgo),
  requests: [
    ItemRequest(
      kind: 'steps',
      id: '285',
      asker: 'a2',
      title: 'Publish Claktory on Google Play',
      askedMs: at(_fourDaysAgo),
      stepsDone: 3,
      stepsTotal: 6,
      seq: Int64(40),
    ),
  ],
);

ChecklistItem _moving() => ChecklistItem(
  id: 287,
  list: 'a2',
  text: 'Play account',
  status: ChecklistStatus.CHECKLIST_STATUS_IN_PROGRESS,
  owner: 'a2',
  created: at(now.subtract(const Duration(hours: 2))),
  landed: [
    Landed(
      hash: '3f2a1c9d0e1f',
      message: 'Play listing assets',
      atMs: at(now.subtract(const Duration(hours: 1))),
      by: 'a2',
      onto: 'main',
    ),
  ],
);

ChecklistItem _stuck(int id) => ChecklistItem(
  id: id,
  list: 'a2',
  text: 'Ship part $id',
  status: ChecklistStatus.CHECKLIST_STATUS_BLOCKED,
  owner: 'a2',
  blockedKind: BlockedKind.BLOCKED_KIND_ITEM,
  blockedRef: 'a2#88',
  created: at(now.subtract(const Duration(hours: 4))),
);

TeamChecklist _team({int inProgress = 1, int unlinked = 1}) => TeamChecklist(
  agentId: 'a1',
  agents: 2,
  counts: TeamCounts(
    waiting: 1,
    inProgress: inProgress,
    blocked: 7,
    open: 0,
    blockerGroups: 2,
    unlinked: unlinked,
  ),
  waiting: [_waiting()],
  inProgress: [_moving()],
  blocked: [
    BlockerGroup(
      kind: BlockedKind.BLOCKED_KIND_ITEM,
      key: 'a2#88',
      text: 'Mac check for 1.4',
      owner: 'a2',
      status: ChecklistStatus.CHECKLIST_STATUS_IN_PROGRESS,
      holding: 6,
      items: [for (var id = 1; id <= 5; id++) _stuck(id)],
    ),
    BlockerGroup(
      kind: BlockedKind.BLOCKED_KIND_EXTERNAL,
      key: 'words:00ff00ff00ff00ff',
      text: 'Google review',
      retryAtMs: at(
        DateTime(now.year, now.month, now.day, 23, 59).isAfter(now)
            ? DateTime(now.year, now.month, now.day, 23, 59)
            : now.add(const Duration(minutes: 1)),
      ),
      holding: 1,
      items: [_stuck(9)],
    ),
  ],
);

Future<Harness> _show(
  WidgetTester tester, {
  double width = 800,
  bool team = true,
  bool leads = true,
  TeamChecklist? Function(GetTeamChecklist request)? answer,
}) async {
  final harness = Harness(_workspace(leads: leads));
  harness.backend.teamChecklist = answer ?? (_) => _team();
  if (team) {
    harness.backend.presentation.value = Presentation(checklistTeam: ['a1']);
  }
  await harness.show(
    tester,
    size: Size(width, 900),
    home: ChecklistView(
      checklist: Checklist(items: [ChecklistItem(id: 1, text: 'My own thing')]),
      agentId: 'a1',
      now: now,
    ),
  );
  await pumpFrames(tester);
  return harness;
}

void main() {
  testWidgets("a lead's checklist switches to its team's, per device", (
    tester,
  ) async {
    final harness = await _show(tester, team: false);
    expect(find.text('My own thing'), findsOneWidget);
    expect(find.text('Builder'), findsOneWidget);
    await tester.tap(find.text('Team'));
    await pumpFrames(tester);
    final scope = harness.backend.sent.lastWhere(
      (message) => message.hasSetChecklistScope(),
    );
    expect(scope.setChecklistScope.agentId, 'a1');
    expect(scope.setChecklistScope.team, isTrue);
    expect(find.text('My own thing'), findsNothing);
    expect(find.text('Android on Google Play'), findsOneWidget);
    // Back to its own.
    await tester.tap(find.text('Builder'));
    await pumpFrames(tester);
    expect(find.text('My own thing'), findsOneWidget);
    expect(harness.backend.presentation.value.checklistTeam, isEmpty);
  });

  testWidgets('an agent that leads no one has no switch', (tester) async {
    await _show(tester, team: true, leads: false);
    expect(find.text('Team'), findsNothing);
    expect(find.text('My own thing'), findsOneWidget);
  });

  testWidgets('each row says whose list it is on, with its chips', (
    tester,
  ) async {
    await _show(tester);
    expect(tester.takeException(), isNull);
    // The lead's own, by number; another's, by whose.
    expect(find.text('#647'), findsOneWidget);
    expect(find.text("Tester's #287"), findsOneWidget);
    expect(find.text('Asked 4 days ago · 3 of 6 steps done'), findsOneWidget);
    expect(
      find.text("1 more request waiting for you isn't on the checklist."),
      findsOneWidget,
    );
    expect(find.text('Open Needs you'), findsOneWidget);
    expect(
      find.byWidgetPredicate(
        (widget) =>
            widget is RichText && widget.text.toPlainText() == 'Landed 3f2a1c9',
      ),
      findsOneWidget,
    );
    // Blocked, grouped: the first group open, the second folded.
    expect(
      find.byWidgetPredicate(
        (widget) =>
            widget is RichText &&
            widget.text.toPlainText() ==
                "Mac check for 1.4 · Tester's #88 · holds up 6",
      ),
      findsOneWidget,
    );
    expect(find.text('Ship part 1'), findsOneWidget);
    expect(find.text('Ship part 9'), findsNothing);
    expect(
      find.byWidgetPredicate(
        (widget) =>
            widget is RichText &&
            widget.text.toPlainText().startsWith(
              'Google review · holds up 1 · checked again at ',
            ),
      ),
      findsOneWidget,
    );
  });

  testWidgets('more requests on no item read in the plural', (tester) async {
    await _show(tester, answer: (_) => _team(unlinked: 3));
    expect(
      find.text("3 more requests waiting for you aren't on the checklist."),
      findsOneWidget,
    );
  });

  testWidgets('beside a conversation, the rows go to two lines', (
    tester,
  ) async {
    await _show(tester, width: 400);
    expect(tester.takeException(), isNull);
    // Whose list it's on leads the line under the words.
    expect(find.text("Tester's #287"), findsOneWidget);
    expect(
      find.text('#647 · Tester asked you 4 days ago · 3 of 6 steps done'),
      findsOneWidget,
    );
    // The landed chip drops out.
    expect(find.textContaining('Landed'), findsNothing);
    expect(find.text('Needs you'), findsOneWidget);
    // Groups start folded.
    expect(find.text('Ship part 1'), findsNothing);
  });

  testWidgets('a request chip shows whole when the row has room', (
    tester,
  ) async {
    await _show(tester, width: 1366);
    final chip = tester.renderObject<RenderParagraph>(
      find.text('Asked 4 days ago · 3 of 6 steps done'),
    );
    expect(chip.didExceedMaxLines, isFalse);
  });

  testWidgets("items under a group don't say again what they wait on", (
    tester,
  ) async {
    await _show(
      tester,
      width: 1366,
      answer: (_) => _team()..blocked.first.items.first.note = 'Needs 1.4',
    );
    expect(find.text('Ship part 1'), findsOneWidget);
    expect(
      find.byWidgetPredicate(
        (widget) => widget is Text && (widget.data?.trim().isEmpty ?? false),
      ),
      findsNothing,
    );
    expect(find.text('Needs 1.4'), findsOneWidget);
  });

  testWidgets('beside a conversation, a group says how many it holds up', (
    tester,
  ) async {
    await _show(tester, width: 400);
    final details = tester.renderObject<RenderParagraph>(
      find.text("Tester's #88 · holds up 6"),
    );
    expect(details.didExceedMaxLines, isFalse);
    expect(
      tester.getRect(find.text("Tester's #88 · holds up 6")).top,
      greaterThanOrEqualTo(
        tester.getRect(find.text('Mac check for 1.4')).bottom,
      ),
    );
  });

  testWidgets('Show N more asks for the rest of a band, and of a group', (
    tester,
  ) async {
    final harness = await _show(
      tester,
      answer: (request) => switch (request.band) {
        'in_progress' => TeamChecklist(
          counts: _team(inProgress: 2).counts,
          inProgress: [
            ChecklistItem(
              id: 300,
              list: 'a2',
              text: 'The second one',
              status: ChecklistStatus.CHECKLIST_STATUS_IN_PROGRESS,
              owner: 'a2',
            ),
          ],
        ),
        'blocked' when request.group == 'a2#88' => TeamChecklist(
          blocked: [
            BlockerGroup(key: 'a2#88', holding: 6, items: [_stuck(6)]),
          ],
        ),
        _ => _team(inProgress: 2),
      },
    );
    await tester.tap(find.text('Show 1 more').first);
    await pumpFrames(tester);
    final band = harness.backend.sent.lastWhere(
      (message) => message.hasGetTeamChecklist(),
    );
    expect(band.getTeamChecklist.band, 'in_progress');
    expect(band.getTeamChecklist.offset, 1);
    expect(band.getTeamChecklist.limit, 1);
    expect(find.text('The second one'), findsOneWidget);
    // The first group's sixth.
    await tester.tap(find.text('Show 1 more'));
    await pumpFrames(tester);
    final group = harness.backend.sent.lastWhere(
      (message) => message.hasGetTeamChecklist(),
    );
    expect(group.getTeamChecklist.group, 'a2#88');
    expect(group.getTeamChecklist.offset, 5);
    expect(find.text('Ship part 6'), findsOneWidget);
  });

  testWidgets('a changed checklist asks again, keeping what it showed', (
    tester,
  ) async {
    var text = 'Play account';
    final harness = await _show(
      tester,
      answer: (request) {
        final team = _team();
        team.inProgress.first.text = text;
        return team;
      },
    );
    final asked = harness.backend.sent
        .where((message) => message.hasGetTeamChecklist())
        .length;
    text = 'Renamed';
    harness.backend.workspace.apply(
      harness.backend.workspace.workspace.deepCopy()
        ..checklistsRevision = Int64(2),
    );
    await pumpFrames(tester);
    expect(
      harness.backend.sent.where((message) => message.hasGetTeamChecklist()),
      hasLength(asked + 1),
    );
    expect(find.text('Renamed'), findsOneWidget);
    // The pane's header counts the team's.
    expect(teamLeft(harness.backend.teamCounts.value['a1']!), 9);
    expect(
      extensionPaneDetails(
        checklistExtension,
        harness.backend.workspace.agent('a1')!,
        null,
        team: harness.backend.teamCounts.value['a1'],
      ),
      '9 left',
    );
  });

  testWidgets("an item opened shows its request, with Answer, and whose "
      'checklist it is on', (tester) async {
    final harness = await _show(tester, width: 1000);
    await tester.tap(find.text('Android on Google Play'));
    await pumpFrames(tester);
    expect(find.text("Builder's team › #647"), findsOneWidget);
    expect(find.text('Publish Claktory on Google Play'), findsOneWidget);
    expect(
      find.textContaining(
        RegExp(r'^Tester asked you 4 days ago, on .* · 3 of 6 steps done$'),
      ),
      findsOneWidget,
    );
    expect(find.text('3 of 6 steps done'), findsOneWidget);
    expect(find.text("Builder's"), findsOneWidget);
    await tester.tap(find.text('Answer').last);
    await pumpFrames(tester);
    expect(
      harness.backend.sent.any(
        (message) =>
            message.hasSelectAgent() && message.selectAgent.agentId == 'a2',
      ),
      isTrue,
    );
  });

  testWidgets('a landed chip copies its hash', (tester) async {
    String? copied;
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.platform,
      (call) async {
        if (call.method == 'Clipboard.setData') {
          copied = (call.arguments as Map)['text'] as String?;
        }
        return null;
      },
    );
    addTearDown(
      () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        SystemChannels.platform,
        null,
      ),
    );
    await _show(tester);
    await tester.tap(
      find.byWidgetPredicate(
        (widget) =>
            widget is RichText && widget.text.toPlainText() == 'Landed 3f2a1c9',
      ),
    );
    await tester.pump();
    expect(copied, '3f2a1c9d0e1f');
    expect(find.text('Copied'), findsOneWidget);
    // Copying didn't open the item.
    expect(find.textContaining('team ›'), findsNothing);
    await tester.pump(const Duration(seconds: 2));
    expect(find.text('Copied'), findsNothing);
  });

  testWidgets('find opens the folded group an item it finds is in', (
    tester,
  ) async {
    await _show(tester, width: 400);
    expect(find.text('Ship part 2'), findsNothing);
    tester
        .widget<FindScope>(find.byType(FindScope).last)
        .target!
        .search('part 2');
    await pumpFrames(tester);
    expect(find.text('Ship part 2'), findsOneWidget);
  });

  testWidgets('J and K, or ↓ and ↑, move through the rows and Return opens '
      'one, as on the lead\'s own list', (tester) async {
    await _show(tester, width: 1000);
    await tester.tap(find.text('In progress'));
    await tester.pump();
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyK);
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await pumpFrames(tester);
    expect(find.text("Builder's team › #647"), findsOneWidget);
  });

  group('at the largest text', () {
    Future<Harness> large(WidgetTester tester, {double width = 1100}) async {
      tester.platformDispatcher.textScaleFactorTestValue = 3;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      return _show(tester, width: width);
    }

    testWidgets('the switch keeps each choice as wide as its word, and band '
        'headings whole', (tester) async {
      await large(tester);
      expect(tester.takeException(), isNull);
      final team = tester.getRect(find.text('Team'));
      final lead = tester.getRect(find.text('Builder'));
      expect(team.left - lead.right, lessThan(60));
      final band = tester.renderObject<RenderParagraph>(
        find.text('Waiting for you'),
      );
      expect(band.didExceedMaxLines, isFalse);
    });

    testWidgets('an item opens in the list\'s place, its properties stacked, '
        'whole', (tester) async {
      await large(tester);
      await tester.tap(find.text('Android on Google Play'));
      await pumpFrames(tester);
      expect(tester.takeException(), isNull);
      expect(find.bySemanticsLabel('Back to the checklist'), findsOneWidget);
      final name = tester.getRect(find.text('Status'));
      final value = tester.getRect(find.text('Waiting for you').last);
      expect(value.top, greaterThanOrEqualTo(name.bottom));
      expect(
        tester.renderObject<RenderParagraph>(find.text('Owner')).size.height,
        lessThan(name.height * 1.5),
      );
    });
  });

  testWidgets('on an iPad the landed chip is a finger\'s height to press', (
    tester,
  ) async {
    asIPad();
    await _show(tester, width: 1100);
    final chip = find.byWidgetPredicate(
      (widget) =>
          widget is Semantics &&
          (widget.properties.label ?? '').startsWith('Landed 3f2a1c9'),
    );
    expect(tester.getSize(chip).height, greaterThanOrEqualTo(44));
  });
}
