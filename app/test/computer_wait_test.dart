// An agent on another computer that has work while that computer is
// offline waits for it (Agent.waits_for_computer): it sleeps, its row and
// the line above its message box say it waits for that computer by name,
// and nothing offers to try again, since it carries on by itself.
import 'package:factory_app/agent_view.dart' show WorkingLine;
import 'package:factory_app/controls.dart' show WorkingWave;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/sidebar.dart' show Sidebar;
import 'package:factory_app/usage_wait.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show builder, showApp, workspace;
import 'harness.dart';

Computer _box() => Computer(
  id: 'c1',
  name: 'build-box',
  state: ComputerState.COMPUTER_STATE_OFFLINE,
);

/// Builder, on build-box, its run held while build-box is offline.
Agent _held({DateTime? until}) => builder()
  ..computerId = 'c1'
  ..waitsForComputer = true
  ..computerWaitUntilMs = Int64(until?.millisecondsSinceEpoch ?? 0)
  ..characterMood = CharacterMood.CHARACTER_MOOD_ASLEEP;

Workspace _with(Agent agent) =>
    workspace(agents: [agent])..computers.add(_box());

void main() {
  group('the wait in words', () {
    // Friday 20 November 2026, 10:00 here.
    final now = DateTime(2026, 11, 20, 10);

    test('names the computer, and when a held step stops waiting', () {
      final ws = Workspace(computers: [_box()]);
      expect(
        agentWaitLine(_held(), ws, now: now),
        'Waiting for build-box to connect again',
      );
      expect(
        agentWaitLine(
          _held(until: DateTime(2026, 11, 20, 10, 10)),
          ws,
          now: now,
        ),
        'Waiting for build-box to connect again · its step stops waiting at '
        '10:10',
      );
      expect(
        agentWaitLine(_held(), Workspace(), now: now),
        'Waiting for its computer to connect again',
        reason: 'a computer gone from the Workspace',
      );
    });

    test('its computer comes before a usage wait, and neither is at work', () {
      final both = _held()
        ..usageWait = 'Waiting for your Claude usage to reset';
      expect(
        agentWaitLine(both, Workspace(computers: [_box()]), now: now),
        'Waiting for build-box to connect again',
      );
      expect(atWork(_held()), isFalse);
      expect(
        agentWaitLine(builder(), Workspace(computers: [_box()]), now: now),
        '',
      );
    });
  });

  testWidgets('waiting for its computer, it says so in its row and above '
      "its message box, with Stop and no Try now, and doesn't wave", (
    tester,
  ) async {
    const wait = 'Waiting for build-box to connect again';
    final harness = await showApp(tester, _with(_held()));
    await settle(tester);
    expect(
      find.descendant(of: find.byType(Sidebar), matching: find.text(wait)),
      findsOneWidget,
    );
    final line = find.descendant(
      of: find.byType(WorkingLine),
      matching: find.text(wait),
    );
    expect(line, findsOneWidget);
    expect(find.text('Try now'), findsNothing);
    expect(find.text('Stop  esc'), findsOneWidget);
    expect(find.byType(WorkingWave), findsNothing);

    // Back: at work again.
    await harness.apply(tester, _with(builder()..computerId = 'c1'));
    await tester.pump(const Duration(milliseconds: 100));
    expect(find.text(wait), findsNothing);
    expect(find.text('Working'), findsOneWidget);
    expect(find.byType(WorkingWave), findsWidgets);
  });
}
