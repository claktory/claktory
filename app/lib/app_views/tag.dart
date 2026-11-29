import 'package:flutter/widgets.dart';

import '../identity.dart';
import '../mobile/metrics.dart';

/// A tag's color: muted for a plain state ("Admin"), signal for one that
/// needs you ("Waiting for approval"), danger for one gone wrong.
enum TagTone { muted, signal, danger }

/// A short state in a small rounded label on one line ("Admin", "This
/// device"): its words in the tone's color on a faint fill of it.
class AppTag extends StatelessWidget {
  const AppTag({super.key, required this.text, this.tone = TagTone.muted});

  final String text;
  final TagTone tone;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final color = switch (tone) {
      TagTone.muted => palette.textMuted,
      TagTone.signal => palette.signal,
      TagTone.danger => palette.danger,
    };
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
      decoration: BoxDecoration(
        color: color.withValues(alpha: 0.14),
        borderRadius: BorderRadius.circular(4),
      ),
      child: Text(
        text,
        maxLines: 1,
        softWrap: false,
        overflow: TextOverflow.ellipsis,
        style: type.caption.copyWith(color: color, fontWeight: FontWeight.w500),
      ),
    );
  }
}
