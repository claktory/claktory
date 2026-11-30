// An agent that leaves a pipe it read while limited to it stays limited
// until the person lifts it: the pipe's settings list it with Lift limit,
// and deleting the pipe names the agents that lets go.
import 'package:factory_app/controls.dart' show Button, Select;
import 'package:factory_app/pipes.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Agent _agent(String id, String name, {String pipe = '', String role = ''}) =>
    Agent(
      id: id,
      name: name,
      role: role,
      projectId: 'p1',
      pipeId: pipe,
      quarantined: pipe.isNotEmpty || id == 'mia' || id == 'bo',
      modelAvailable: true,
    );

Pipe _pipe(
  String id, {
  List<String> limited = const [],
  List<String> kept = const [],
  PipeState state = PipeState.PIPE_STATE_OPEN,
}) => Pipe(
  id: id,
  name: id == 'pipe1' ? 'Acme launch' : 'Lea',
  projectId: 'p1',
  state: state,
  createdMs: Int64(1000),
  peer: PipePeer(claktoryName: "Ana's Claktory", ownerName: 'Ana'),
  memberIds: ['kai', ...limited],
  leadId: 'kai',
  quarantinedIds: ['kai', ...limited],
  keptLimitedIds: kept,
  limits: PipeLimits(messagesPerHour: 30, burst: 10),
);

Workspace _workspace({required List<Pipe> pipes}) => Workspace(
  projects: [Project(id: 'p1', name: 'Factory', path: '/Users/me/f')],
  agents: [
    _agent('kai', 'Kai', pipe: 'pipe1', role: 'Liaison'),
    _agent('mia', 'Mia'),
    _agent('bo', 'Bo'),
    _agent('june', 'June'),
  ],
  pipes: pipes,
  selectedAgentId: 'june',
);

void main() {
  test('deleting a pipe lets go the agents it limits, members or kept '
      'after leaving, but not one another pipe still limits, nor its '
      'liaison, which goes with it', () {
    final pipe = _pipe(
      'pipe1',
      limited: ['mia'],
      kept: ['bo'],
      state: PipeState.PIPE_STATE_CLOSED,
    );
    expect(
      deletingLetsGoText(_workspace(pipes: [pipe]), pipe),
      'Deleting it also lifts the limit on Mia and Bo, so they get their '
      'tools back.',
    );
    final other = _pipe('pipe2', kept: ['mia']);
    expect(
      deletingLetsGoText(_workspace(pipes: [pipe, other]), pipe),
      "Deleting it also lifts Bo's limit, and Bo gets their tools back.",
    );
    final alone = _pipe('pipe1', state: PipeState.PIPE_STATE_CLOSED);
    expect(deletingLetsGoText(_workspace(pipes: [alone]), alone), isNull);
  });

  testWidgets("the pipe's settings list who stays limited after leaving it, "
      'and Lift limit lifts one at once', (tester) async {
    final harness = Harness(
      _workspace(
        pipes: [
          _pipe('pipe1', kept: ['mia', 'bo']),
        ],
      ),
    );
    await harness.show(
      tester,
      size: const Size(1200, 2400),
      home: PipeSettingsForm(pipeId: 'pipe1', close: () {}),
    );
    await settle(tester);
    expect(find.text('Still limited after leaving'), findsOneWidget);
    expect(
      find.text(
        'Mia left this pipe, but stays limited by it until you lift the '
        'limit.',
      ),
      findsOneWidget,
    );
    final letGoBo = find.widgetWithText(Button, 'Lift limit').last;
    await tester.ensureVisible(letGoBo);
    await settle(tester);
    await tester.tap(letGoBo);
    await settle(tester);
    expect(
      harness.last.updatePipe,
      UpdatePipe(pipeId: 'pipe1', liftIds: ['bo']),
    );

    // Lifted, the broadcast takes it off the list.
    await harness.apply(
      tester,
      _workspace(
        pipes: [
          _pipe('pipe1', kept: ['mia']),
        ],
      ),
    );
    await settle(tester);
    expect(find.widgetWithText(Button, 'Lift limit'), findsOneWidget);
    expect(
      pipeLimitText(pipesLimiting(harness.backend.workspace.workspace, 'mia')),
      "Limited to the pipe with Ana's Claktory",
    );
  });

  testWidgets('one still limited after leaving, ticked back in, comes '
      'back limited, with no other choice of what it may do', (tester) async {
    final harness = Harness(
      _workspace(
        pipes: [
          _pipe('pipe1', kept: ['mia']),
        ],
      ),
    );
    await harness.show(
      tester,
      size: const Size(1200, 2400),
      home: PipeSettingsForm(pipeId: 'pipe1', close: () {}),
    );
    await settle(tester);
    final limited = find.text('Limited to the pipe');
    final choices = find.byWidgetPredicate((w) => w is Select<PipeAccess>);
    final before = (
      limited: limited.evaluate().length,
      choices: choices.evaluate().length,
    );
    await tester.tap(find.text('Mia').first);
    await settle(tester);
    expect(limited, findsNWidgets(before.limited + 1));
    expect(choices, findsNWidgets(before.choices), reason: 'no choice');
    await tester.ensureVisible(find.text('Save'));
    await tester.tap(find.text('Save'));
    await settle(tester);
    final update = harness.last.updatePipe;
    expect(update.members.agentIds, contains('mia'));
    expect(update.quarantined.agentIds, contains('mia'));
    expect(update.sendOnly.agentIds, isNot(contains('mia')));
  });

  testWidgets('a pipe no one left while limited shows no such list', (
    tester,
  ) async {
    final harness = Harness(_workspace(pipes: [_pipe('pipe1')]));
    await harness.show(
      tester,
      size: const Size(1200, 2400),
      home: PipeSettingsForm(pipeId: 'pipe1', close: () {}),
    );
    await settle(tester);
    expect(find.text('Still limited after leaving'), findsNothing);
  });
}
