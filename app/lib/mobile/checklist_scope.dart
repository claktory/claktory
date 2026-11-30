// On a phone, the switch at the top of a lead's checklist page: its own
// list, or its team's (team status). A segmented control, as iOS has one at
// the top of a list: each segment a finger's height, the one chosen raised,
// and a tap you feel as it changes. It sits at its words' width at the
// page's start; where they don't fit across (a long name at the largest
// text), the two share the width and their words wrap.
import 'package:flutter/widgets.dart';

import '../controls.dart' show Pressable;
import '../identity.dart';
import 'haptics.dart';
import 'metrics.dart' show Touch, PhoneType;

class PhoneChecklistScope extends StatelessWidget {
  const PhoneChecklistScope({
    super.key,
    required this.lead,
    required this.team,
    required this.onChanged,
  });

  /// The lead whose checklist it is ("Bruno"): the first segment.
  final String lead;

  /// Whether Team is chosen.
  final bool team;

  /// Null while it can't change.
  final ValueChanged<bool>? onChanged;

  /// The track's inset around the segments, and how far the track sits
  /// inside the finger's target above and below.
  static const _inset = 2.0;
  static const _outside = 4.0;

  /// The chosen segment, lifted a little off the track.
  static const _raised = [
    BoxShadow(color: Color(0x1F000000), blurRadius: 3, offset: Offset(0, 1)),
  ];

  @override
  Widget build(BuildContext context) => MediaQuery.withClampedTextScaling(
    // It grows with the text only so far, as the page's other controls.
    maxScaleFactor: 2,
    child: Builder(builder: _build),
  );

  Widget _build(BuildContext context) {
    final palette = Palette.of(context);
    final rest = PhoneType.secondary.copyWith(fontWeight: FontWeight.w500);
    final chosenStyle = PhoneType.secondary.copyWith(
      fontWeight: FontWeight.w600,
    );
    final scaler = MediaQuery.textScalerOf(context);
    return LayoutBuilder(
      builder: (context, constraints) {
        double width(String label) {
          final painter = TextPainter(
            text: TextSpan(text: label, style: chosenStyle),
            textDirection: TextDirection.ltr,
            textScaler: scaler,
            maxLines: 1,
          )..layout();
          final width = painter.width;
          painter.dispose();
          return width + Space.m * 2 + _inset * 2;
        }

        final labels = [lead, 'Team'];
        final natural = labels.map(width).fold(0.0, (a, b) => a + b);
        final fits = natural + _inset * 2 <= constraints.maxWidth;

        Widget segment(int index) {
          final label = labels[index];
          final chosen = (index == 1) == team;
          final onChanged = this.onChanged;
          void tap() {
            if (chosen || onChanged == null) return;
            Haptics.selection();
            onChanged(index == 1);
          }

          final body = Semantics(
            button: true,
            selected: chosen,
            enabled: onChanged != null,
            inMutuallyExclusiveGroup: true,
            label: label,
            onTap: onChanged == null ? null : tap,
            excludeSemantics: true,
            child: Pressable(
              key: ValueKey('checklist-scope-${index == 1 ? 'team' : 'own'}'),
              onTap: onChanged == null ? null : tap,
              // The whole finger's height takes the tap, the track drawn
              // inside it.
              builder: (context, pressed) => Padding(
                padding: const EdgeInsets.symmetric(
                  horizontal: _inset,
                  vertical: _outside + _inset * 2,
                ),
                child: AnimatedContainer(
                  duration: Motion.fast,
                  curve: Curves.easeOut,
                  constraints: const BoxConstraints(
                    minHeight: Touch.target - (_outside + _inset * 2) * 2,
                  ),
                  padding: const EdgeInsets.symmetric(
                    horizontal: Space.m,
                    vertical: 2,
                  ),
                  decoration: BoxDecoration(
                    color: chosen ? palette.canvas : const Color(0x00000000),
                    borderRadius: BorderRadius.circular(Radii.control - _inset),
                    boxShadow: chosen ? _raised : null,
                  ),
                  alignment: Alignment.center,
                  // A name too long for its half shrinks to fit, as iOS's
                  // segmented control has it, never broken mid-word.
                  child: FittedBox(
                    fit: BoxFit.scaleDown,
                    child: Text(
                      label,
                      maxLines: 1,
                      textAlign: TextAlign.center,
                      style: (chosen ? chosenStyle : rest).copyWith(
                        color: chosen || pressed
                            ? palette.text
                            : palette.textMuted,
                      ),
                    ),
                  ),
                ),
              ),
            ),
          );
          return fits ? body : Expanded(child: body);
        }

        // The track sits inside the finger's target, above and below.
        return Align(
          alignment: AlignmentDirectional.centerStart,
          heightFactor: 1,
          child: Semantics(
            container: true,
            explicitChildNodes: true,
            child: Stack(
              children: [
                Positioned.fill(
                  top: _outside,
                  bottom: _outside,
                  child: DecoratedBox(
                    decoration: BoxDecoration(
                      color: palette.hover,
                      borderRadius: BorderRadius.circular(Radii.control),
                    ),
                  ),
                ),
                Padding(
                  padding: const EdgeInsets.symmetric(horizontal: _inset),
                  child: IntrinsicHeight(
                    child: Row(
                      mainAxisSize: fits ? MainAxisSize.min : MainAxisSize.max,
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [segment(0), segment(1)],
                    ),
                  ),
                ),
              ],
            ),
          ),
        );
      },
    );
  }
}
