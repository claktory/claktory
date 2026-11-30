import 'package:flutter/widgets.dart';

import 'characters/character.dart';
import 'controls.dart';
import 'identity.dart';
import 'mobile/metrics.dart' show Touch, glyphWithText;
import 'mobile/platform_policy.dart' show PhonePlatformPolicy;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'usage_wait.dart' show atWork;

/// The agents at work now, and how many there are, across every project
/// (an archived project's left out, as the sidebar leaves them out). One
/// held up by usage limits sleeps rather than works, so it isn't counted.
({List<Agent> working, int total}) teamActivity(Workspace workspace) {
  final archived = {
    for (final project in workspace.projects)
      if (project.archived) project.id,
  };
  final agents = [
    for (final agent in workspace.agents)
      if (!archived.contains(agent.projectId)) agent,
  ];
  return (working: agents.where(atWork).toList(), total: agents.length);
}

/// How many of the person's agents are working, always in sight in the
/// sidebar's footer before the usage circles: "4/23" after a dot, the live
/// dot while any works. Hovering (on iPhone, touching and holding) it shows
/// who; a click (a tap) opens the Map, which shows what each is doing.
class TeamActivity extends StatelessWidget {
  const TeamActivity({super.key, required this.workspace});

  final Workspace workspace;

  /// The most working agents the card names; the rest are counted.
  static const named = 8;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final (:working, :total) = teamActivity(workspace);
    final count = working.length;
    final touch = touchFirst(context);
    // Android's 48dp where it asks for more than 44.
    final target = PhonePlatformPolicy.least(context, Touch.target);
    void open() => isPhoneLayout(context)
        ? AppScope.openPage(context, AppPage.map)
        : AppScope.togglePage(context, AppPage.map);
    return Semantics(
      button: true,
      label: '$count of $total agents working. Open the Map',
      onTap: open,
      excludeSemantics: true,
      child: HoverCard(
        holdToShow: true,
        card: (context) => _TeamCard(working: working, total: total),
        child: Pressable(
          onTap: open,
          builder: (context, hovered) => ConstrainedBox(
            // The usage circles' cell; taller with larger text, so the
            // count is never cut (an iPad at the largest text). With touch,
            // a finger's target around the same badge.
            constraints: touch
                ? BoxConstraints(minWidth: target, minHeight: target)
                : const BoxConstraints(minHeight: 24),
            // As wide as the badge, in the footer's wrapping row too.
            child: Align(
              alignment: AlignmentDirectional.centerStart,
              widthFactor: 1,
              child: AnimatedContainer(
                duration: Motion.fast,
                constraints: const BoxConstraints(minHeight: 20),
                padding: const EdgeInsets.symmetric(
                  horizontal: Space.s - 2,
                  vertical: 2,
                ),
                decoration: BoxDecoration(
                  color: hovered ? palette.hover : null,
                  border: Border.all(color: palette.hairline),
                  // Round ends at any height.
                  borderRadius: BorderRadius.circular(999),
                ),
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    _grown(
                      context,
                      touch,
                      count > 0
                          ? const LiveDot()
                          : Dot(color: palette.textFaint),
                    ),
                    const SizedBox(width: Space.xs),
                    Flexible(
                      child: _Count(count: count, total: total),
                    ),
                  ],
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// "4/23", as wide as the widest it can say with [total] ("23/23"), its
/// figures tabular: the usage circles after it in the footer never move as
/// agents start and stop, only when the total gains a digit. Where even
/// the footer's whole line is too narrow for that ("100/100" at the
/// largest text), it shrinks to fit rather than overflowing.
class _Count extends StatelessWidget {
  const _Count({required this.count, required this.total});

  final int count;
  final int total;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final style = TextStyles.caption.copyWith(
      fontSize: 11,
      height: 1,
      fontWeight: FontWeight.w500,
      color: count > 0 ? palette.text : palette.textMuted,
      fontFeatures: const [FontFeature.tabularFigures()],
    );
    final widest = TextPainter(
      text: TextSpan(text: '$total/$total', style: style),
      textScaler: MediaQuery.textScalerOf(context),
      textDirection: Directionality.of(context),
      maxLines: 1,
    )..layout();
    final width = widest.width.ceilToDouble();
    widest.dispose();
    return FittedBox(
      fit: BoxFit.scaleDown,
      alignment: AlignmentDirectional.centerStart,
      child: ConstrainedBox(
        constraints: BoxConstraints(minWidth: width),
        child: Text(
          '$count/$total',
          textAlign: TextAlign.end,
          maxLines: 1,
          style: style,
        ),
      ),
    );
  }
}

/// The badge's dot, [touch] grown with the text as the touch glyphs are.
Widget _grown(BuildContext context, bool touch, Widget dot) =>
    touch ? glyphWithText(context, dot, size: 6) : dot;

/// Who's working: the count, then each working agent (its character and
/// name), the first [TeamActivity.named] of them, and what a click does.
class _TeamCard extends StatelessWidget {
  const _TeamCard({required this.working, required this.total});

  final List<Agent> working;
  final int total;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final caption = TextStyles.caption.copyWith(color: palette.textMuted);
    final count = working.length;
    final more = count - TeamActivity.named;
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          count == 0
              ? 'No agents working'
              : count == 1
              ? '1 of $total agents working'
              : '$count of $total agents working',
          style: TextStyles.label.copyWith(
            color: palette.text,
            fontWeight: FontWeight.w600,
          ),
        ),
        for (final agent in working.take(TeamActivity.named))
          Padding(
            padding: const EdgeInsets.only(top: Space.xs),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                AgentCharacter(agent: agent, size: 16, live: true),
                const SizedBox(width: Space.s),
                Text(
                  agent.name,
                  style: TextStyles.caption.copyWith(color: palette.text),
                ),
              ],
            ),
          ),
        if (more > 0)
          Padding(
            padding: const EdgeInsets.only(top: Space.xs),
            child: Text('and $more more', style: caption),
          ),
        Padding(
          padding: const EdgeInsets.only(top: Space.s),
          child: Text(
            isPhoneLayout(context)
                ? 'Tap to open the Map.'
                : 'Click to open the Map.',
            style: TextStyles.caption.copyWith(color: palette.textFaint),
          ),
        ),
      ],
    );
  }
}
