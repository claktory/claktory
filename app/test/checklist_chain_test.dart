// A checklist item's handoff chain: its agents in order, the one it's with
// now marked, those before it done, and all done once the last step is.
import 'package:factory_app/checklist_chain.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

ChecklistItem _item({
  int step = 1,
  ChecklistStatus status = ChecklistStatus.CHECKLIST_STATUS_OPEN,
  List<String> chain = const ['ana', 'bo', 'cy'],
}) => ChecklistItem(
  id: 7,
  text: 'Ship the release',
  owner: chain.isEmpty ? '' : chain[step],
  chain: chain,
  chainStep: step,
  status: status,
);

Workspace _workspace() => Workspace(
  agents: [
    Agent(id: 'ana', name: 'Ana', modelAvailable: true),
    Agent(id: 'bo', name: 'Bo', modelAvailable: true),
  ],
);

List<ChainStepState> _states(ChecklistItem item) => [
  for (final step in chainSteps(item)) step.state,
];

void main() {
  test('the agents before the step are done, the step its own is now, '
      'the rest to come', () {
    expect(_states(_item()), [
      ChainStepState.done,
      ChainStepState.current,
      ChainStepState.next,
    ]);
    expect(_states(_item(step: 0)), [
      ChainStepState.current,
      ChainStepState.next,
      ChainStepState.next,
    ]);
    expect(chainStepWords(_item()), 'Step 2 of 3');
  });

  test('done at the last step, every step is done; dropped, no one has '
      'it now; and neither has a step to say', () {
    final done = _item(step: 2, status: ChecklistStatus.CHECKLIST_STATUS_DONE);
    expect(_states(done), List.filled(3, ChainStepState.done));
    expect(chainStepWords(done), '');
    final dropped = _item(status: ChecklistStatus.CHECKLIST_STATUS_DROPPED);
    expect(_states(dropped), [
      ChainStepState.done,
      ChainStepState.next,
      ChainStepState.next,
    ]);
    expect(chainStepWords(dropped), '');
  });

  test('an item with no chain says nothing', () {
    expect(chainSteps(_item(chain: const [], step: 0)), isEmpty);
    expect(chainStepWords(_item(chain: const [], step: 0)), '');
  });

  testWidgets('shown in order, each by its name (its id for one no longer '
      'here), and read out with where it stands', (tester) async {
    final handle = tester.ensureSemantics();
    await Harness(_workspace()).show(
      tester,
      home: Builder(
        builder: (context) => ChecklistChain(
          item: _item(),
          store: AppScope.of(context).workspace,
        ),
      ),
    );
    await settle(tester);
    expect(
      find.text('Handoff chain  Ana ✓ → Bo → cy', findRichText: true),
      findsOneWidget,
    );
    expect(
      find.bySemanticsLabel(
        'Handoff chain, step 2 of 3: Ana, done; Bo, now; cy',
      ),
      findsOneWidget,
    );
    handle.dispose();
  });

  testWidgets('nothing for an item with no chain', (tester) async {
    await Harness(_workspace()).show(
      tester,
      home: Builder(
        builder: (context) => ChecklistChain(
          item: _item(chain: const [], step: 0),
          store: AppScope.of(context).workspace,
        ),
      ),
    );
    await settle(tester);
    expect(
      find.textContaining('Handoff chain', findRichText: true),
      findsNothing,
    );
  });
}
