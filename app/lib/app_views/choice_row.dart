import 'package:flutter/widgets.dart';

import '../controls.dart' show Chevron, Pressable;
import '../identity.dart';
import '../mobile/drawer.dart' show largeText;
import '../mobile/metrics.dart';
import 'menu.dart';

/// A one-of-many ChoicePicker on a phone, as its Settings rows are: its
/// label, what's chosen at the right and a chevron ("Pipes · Only within
/// Acme ›"), the label above at a large text size. A tap opens the options
/// as a list with a check beside the chosen one.
class ChoiceRow extends StatelessWidget {
  const ChoiceRow({
    super.key,
    required this.label,
    required this.options,
    required this.chosen,
    required this.onChoose,
  });

  final String label;

  /// Each option's words and value.
  final List<(String, String)> options;

  /// The value chosen, if any.
  final String? chosen;

  /// Null when it can't change.
  final ValueChanged<String>? onChoose;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final large = largeText(context);
    final shown = options
        .where((option) => option.$2 == chosen)
        .map((option) => option.$1)
        .firstOrNull;
    final value = Text(
      shown ?? 'None',
      maxLines: large ? 2 : 1,
      overflow: TextOverflow.ellipsis,
      textAlign: large ? TextAlign.start : TextAlign.end,
      style: type.body.copyWith(color: palette.textMuted),
    );
    final opener = AppMenuOpener();
    final choose = onChoose;
    final row = Semantics(
      button: true,
      enabled: choose != null,
      label: label,
      value: shown ?? 'None',
      excludeSemantics: true,
      onTap: choose == null ? null : opener.open,
      child: Pressable(
        onTap: choose == null ? null : opener.open,
        builder: (context, pressed) => Container(
          constraints: BoxConstraints(minHeight: Touch.row),
          padding: const EdgeInsets.symmetric(vertical: Space.xs),
          color: pressed ? palette.hover : null,
          child: Row(
            children: [
              if (large)
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        label,
                        style: type.body.copyWith(color: palette.text),
                      ),
                      value,
                    ],
                  ),
                )
              else ...[
                Text(label, style: type.body.copyWith(color: palette.text)),
                const SizedBox(width: Space.m),
                Expanded(child: value),
              ],
              const SizedBox(width: Space.s),
              Chevron(color: palette.textFaint, down: false),
            ],
          ),
        ),
      ),
    );
    if (choose == null) return row;
    return AppViewMenu(
      opener: opener,
      title: label,
      options: [
        for (final (words, value) in options)
          (
            label: words,
            selected: value == chosen,
            event: {'value': value},
            icon: '',
            section: '',
            danger: false,
            confirm: null,
          ),
      ],
      onChoose: (option) => choose(option.event['value']! as String),
      child: row,
    );
  }
}
