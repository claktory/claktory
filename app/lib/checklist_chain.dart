// A checklist item's handoff chain (ChecklistItem.chain): the agents it
// passes through in order, each marking it done handing it to the next.
import 'package:flutter/widgets.dart';

import 'identity.dart';
import 'mobile/metrics.dart' show TypeScale;
import 'protocol/factory/v1/factory.pb.dart';
import 'state.dart' show WorkspaceStore;
import 'visible_codes.dart' show nameInText;

/// Where one agent of a chain stands.
enum ChainStepState { done, current, next }

bool _finished(ChecklistItem item) =>
    item.status == ChecklistStatus.CHECKLIST_STATUS_DONE ||
    item.status == ChecklistStatus.CHECKLIST_STATUS_DROPPED;

/// Each agent of [item]'s chain with where it stands: those before the
/// step done, the step's own current while the item goes on, done once
/// the last step's done, and never current once it's dropped.
List<({String agentId, ChainStepState state})> chainSteps(ChecklistItem item) {
  final step = item.chainStep;
  final ended = item.status == ChecklistStatus.CHECKLIST_STATUS_DONE;
  return [
    for (var i = 0; i < item.chain.length; i++)
      (
        agentId: item.chain[i],
        state: i < step || (ended && i == step)
            ? ChainStepState.done
            : i == step && !_finished(item)
            ? ChainStepState.current
            : ChainStepState.next,
      ),
  ];
}

/// "Step 2 of 3" while [item] goes along its chain; "" for an item with
/// none, or once it's done or dropped.
String chainStepWords(ChecklistItem item) =>
    item.chain.isEmpty || _finished(item)
    ? ''
    : 'Step ${item.chainStep + 1} of ${item.chain.length}';

/// What a screen reader says of [item]'s chain: "Handoff chain, step 2 of
/// 3: Ana, done; Bo, now; Cy".
String chainLabel(ChecklistItem item, String Function(String id) nameOf) {
  final steps = chainSteps(item);
  final where = chainStepWords(item);
  return 'Handoff chain${where.isEmpty ? '' : ', ${where.toLowerCase()}'}: '
      '${[for (final step in steps) switch (step.state) {
          ChainStepState.done => '${nameOf(step.agentId)}, done',
          ChainStepState.current => '${nameOf(step.agentId)}, now',
          ChainStepState.next => nameOf(step.agentId),
        }].join('; ')}';
}

/// [item]'s chain on one wrapping line under its words: "Ana ✓ → Bo →
/// Cy", the agent it's with now in full text, those done ticked and
/// muted, those to come faint. Nothing for an item with no chain.
class ChecklistChain extends StatelessWidget {
  const ChecklistChain({super.key, required this.item, required this.store});

  final ChecklistItem item;
  final WorkspaceStore store;

  String _name(String id) => nameInText(store.agent(id)?.name ?? id);

  @override
  Widget build(BuildContext context) {
    if (item.chain.isEmpty) return const SizedBox.shrink();
    final palette = Palette.of(context);
    final caption = TypeScale.of(context).caption;
    final steps = chainSteps(item);
    final arrow = TextSpan(
      text: ' → ',
      style: caption.copyWith(color: palette.textFaint),
    );
    return Semantics(
      label: chainLabel(item, _name),
      excludeSemantics: true,
      child: Text.rich(
        TextSpan(
          children: [
            TextSpan(
              text: 'Handoff chain  ',
              style: caption.copyWith(color: palette.textFaint),
            ),
            for (final (i, step) in steps.indexed) ...[
              if (i > 0) arrow,
              TextSpan(
                text: step.state == ChainStepState.done
                    ? '${_name(step.agentId)} ✓'
                    : _name(step.agentId),
                style: caption.copyWith(
                  color: switch (step.state) {
                    ChainStepState.done => palette.textMuted,
                    ChainStepState.current => palette.text,
                    ChainStepState.next => palette.textFaint,
                  },
                  fontWeight: step.state == ChainStepState.current
                      ? FontWeight.w600
                      : null,
                ),
              ),
            ],
          ],
        ),
      ),
    );
  }
}
