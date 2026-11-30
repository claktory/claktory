// Needs you's quiet fold, "Also waiting for you": every agent's checklist
// items that wait on the person's decision or action with no request about
// them waiting (Workspace.unasked_items). It doesn't count in Needs you's
// number or notify, and doesn't claim no one asked: an agent may have asked
// in its conversation. A line opens the item in its agent's checklist,
// where the person can reply on it.
import 'package:flutter/widgets.dart';

import 'characters/character.dart' show AgentCharacter;
import 'controls.dart';
import 'focus_mode.dart' show leaveFocusModeForAgent;
import 'identity.dart';
import 'mobile/metrics.dart' show Metrics, TypeScale;
import 'open_place.dart' show OpenItem, openTarget;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'visible_codes.dart' show nameInText, proseCodes;

/// The fold's heading: "Also waiting for you · 4".
String unaskedHeading(int count) => 'Also waiting for you · $count';

const unaskedNote =
    'Checklist items that wait on you but have no request. You may have '
    'been asked in a conversation instead.';

/// How long [sinceMs] ago an item started waiting: "waiting 5 min",
/// "waiting 3 h", "waiting 1 day".
String waitingFor(int sinceMs, DateTime now) {
  final age = now.difference(DateTime.fromMillisecondsSinceEpoch(sinceMs));
  if (age.inMinutes < 1) return 'waiting under a minute';
  if (age.inHours < 1) return 'waiting ${age.inMinutes} min';
  if (age.inDays < 1) return 'waiting ${age.inHours} h';
  return age.inDays == 1 ? 'waiting 1 day' : 'waiting ${age.inDays} days';
}

/// Whose item it is and how long it has waited: "June's #7 · waiting 1
/// day".
String unaskedLine(Workspace workspace, UnaskedItem item, DateTime now) {
  final name = workspace.agents
      .where((agent) => agent.id == item.item.agentId)
      .firstOrNull
      ?.name;
  final whose = name == null || name.isEmpty
      ? '#${item.item.id}'
      : "${nameInText(name)}'s #${item.item.id}";
  return item.blockedSinceMs == 0
      ? whose
      : '$whose · ${waitingFor(item.blockedSinceMs.toInt(), now)}';
}

/// Opens [item] in its agent's checklist, leaving Needs you (its page, or
/// focus mode) for that agent's conversation.
void openUnasked(BuildContext context, UnaskedItem item) {
  leaveFocusModeForAgent(context, item.item.agentId);
  openTarget(context, OpenItem(item.item.agentId, item.item.id));
}

/// "Also waiting for you · 4", folded until clicked, then a line for each
/// item; nothing while there are none. [compact]: in focus mode's queue,
/// the sidebar's width. [open]: unfolded as it first shows, where it's the
/// only thing there.
class UnaskedFold extends StatefulWidget {
  const UnaskedFold({super.key, this.compact = false, this.open = false});

  final bool compact;
  final bool open;

  @override
  State<UnaskedFold> createState() => _UnaskedFoldState();
}

class _UnaskedFoldState extends State<UnaskedFold> {
  late var _open = widget.open;

  @override
  Widget build(BuildContext context) {
    final backend = AppScope.of(context);
    return ListenableBuilder(
      listenable: backend.workspace,
      builder: (context, _) {
        final workspace = backend.workspace.workspace;
        final items = workspace.unaskedItems;
        if (items.isEmpty) return const SizedBox.shrink();
        final palette = Palette.of(context);
        final type = TypeScale.of(context);
        final now = DateTime.now();
        final target = Metrics.of(context).target;
        final gutter = widget.compact ? Space.s : Space.m;
        final rows = [
          for (final item in items)
            _UnaskedRow(
              key: ValueKey('unasked ${item.item.agentId}#${item.item.id}'),
              item: item,
              agent: workspace.agents
                  .where((agent) => agent.id == item.item.agentId)
                  .firstOrNull,
              line: unaskedLine(workspace, item, now),
              gutter: gutter,
            ),
        ];
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Semantics(
              button: true,
              expanded: _open,
              child: Pressable(
                onTap: () => setState(() => _open = !_open),
                builder: (context, hovered) => Container(
                  constraints: BoxConstraints(minHeight: target),
                  padding: EdgeInsets.symmetric(
                    horizontal: gutter,
                    vertical: Space.s,
                  ),
                  decoration: BoxDecoration(
                    color: hovered ? palette.hover : null,
                    borderRadius: BorderRadius.circular(Radii.control),
                  ),
                  child: Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(
                              unaskedHeading(items.length),
                              style: type.label.copyWith(
                                color: palette.textMuted,
                                fontWeight: FontWeight.w600,
                              ),
                            ),
                            const SizedBox(height: 2),
                            Text(
                              unaskedNote,
                              style: type.caption.copyWith(
                                color: palette.textFaint,
                              ),
                            ),
                          ],
                        ),
                      ),
                      const SizedBox(width: Space.s),
                      ExcludeSemantics(
                        child: Padding(
                          padding: const EdgeInsets.only(top: 4),
                          child: Chevron(color: palette.textFaint, down: _open),
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            ),
            if (_open && !widget.compact) ...rows,
            if (_open && widget.compact)
              ConstrainedBox(
                // Under focus mode's queue: the queue keeps most of the
                // height.
                constraints: BoxConstraints(
                  maxHeight: MediaQuery.sizeOf(context).height * 0.4,
                ),
                child: SingleChildScrollView(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: rows,
                  ),
                ),
              ),
          ],
        );
      },
    );
  }
}

class _UnaskedRow extends StatelessWidget {
  const _UnaskedRow({
    super.key,
    required this.item,
    required this.agent,
    required this.line,
    required this.gutter,
  });

  final UnaskedItem item;
  final Agent? agent;
  final String line;
  final double gutter;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final agent = this.agent;
    final text = proseCodes(item.text);
    return Semantics(
      button: true,
      label: '$text, $line',
      excludeSemantics: true,
      onTap: () => openUnasked(context, item),
      child: Pressable(
        onTap: () => openUnasked(context, item),
        builder: (context, hovered) => Container(
          constraints: BoxConstraints(minHeight: Metrics.of(context).target),
          padding: EdgeInsets.symmetric(horizontal: gutter, vertical: Space.s),
          decoration: BoxDecoration(
            color: hovered ? palette.hover : null,
            borderRadius: BorderRadius.circular(Radii.control),
          ),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              SizedBox.square(
                dimension: 20,
                child: agent == null
                    ? null
                    : AgentCharacter(agent: agent, size: 20),
              ),
              const SizedBox(width: Space.s),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(text, style: type.body.copyWith(color: palette.text)),
                    Text(
                      line,
                      style: type.caption.copyWith(color: palette.textMuted),
                    ),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
