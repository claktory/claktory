// "Sign in with Google", drawn as Google's branding asks: its G mark and
// its words, in its dark style on a dark canvas (fill #131314, a 1px
// #8E918F border, text #E3E3E3) and its light style on a light one.
import 'dart:ui' as ui;

import 'package:flutter/widgets.dart';

import '../controls.dart';
import '../identity.dart';
import '../mobile/metrics.dart';

class GoogleSignInButton extends StatelessWidget {
  const GoogleSignInButton({
    super.key,
    required this.onPressed,
    this.wide = false,
  });

  /// Null: off, while a sign-in is under way.
  final VoidCallback? onPressed;

  /// Full width, at a phone's foot.
  final bool wide;

  static const label = 'Sign in with Google';

  @override
  Widget build(BuildContext context) {
    final dark = MediaQuery.platformBrightnessOf(context) == Brightness.dark;
    final fill = dark ? const Color(0xFF131314) : const Color(0xFFFFFFFF);
    final border = dark ? const Color(0xFF8E918F) : const Color(0xFF747775);
    final text = dark ? const Color(0xFFE3E3E3) : const Color(0xFF1F1F1F);
    final touch = touchFirst(context);
    return Semantics(
      container: true,
      button: true,
      enabled: onPressed != null,
      label: label,
      excludeSemantics: true,
      onTap: onPressed,
      child: Pressable(
        onTap: onPressed,
        builder: (context, hovered) => Opacity(
          opacity: onPressed == null ? 0.5 : 1,
          child: Container(
            constraints: BoxConstraints(
              minHeight: touch ? (wide ? 50 : Metrics.of(context).target) : 32,
              minWidth: wide ? double.infinity : 0,
            ),
            padding: const EdgeInsets.symmetric(
              horizontal: 12,
              vertical: Space.xs,
            ),
            decoration: BoxDecoration(
              color: Color.alphaBlend(
                hovered
                    ? text.withValues(alpha: 0.08)
                    : const Color(0x00000000),
                fill,
              ),
              border: Border.all(color: border),
              borderRadius: BorderRadius.circular(touch ? 20 : 16),
            ),
            child: Row(
              mainAxisSize: wide ? MainAxisSize.max : MainAxisSize.min,
              mainAxisAlignment: MainAxisAlignment.center,
              children: [
                const GoogleMark(size: 20),
                const SizedBox(width: 10),
                Flexible(
                  child: Text(
                    label,
                    textAlign: TextAlign.center,
                    style: TypeScale.of(context).body
                        .copyWith(color: text, fontWeight: FontWeight.w500),
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// Google's G, in its four colors.
class GoogleMark extends StatelessWidget {
  const GoogleMark({super.key, this.size = 20});

  final double size;

  @override
  Widget build(BuildContext context) =>
      CustomPaint(size: Size.square(size), painter: const _MarkPainter());
}

class _MarkPainter extends CustomPainter {
  const _MarkPainter();

  // Google's own mark, on a 48-unit square.
  static const _parts = [
    (
      0xFFEA4335,
      'M24 9.5c3.54 0 6.71 1.22 9.21 3.6l6.85-6.85C35.9 2.38 30.47 0 24 0 '
          '14.62 0 6.51 5.38 2.56 13.22l7.98 6.19C12.43 13.72 17.74 9.5 24 9.5z',
    ),
    (
      0xFF4285F4,
      'M46.98 24.55c0-1.57-.15-3.09-.38-4.55H24v9.02h12.94c-.58 2.96-2.26 '
          '5.48-4.78 7.18l7.73 6c4.51-4.18 7.09-10.36 7.09-17.65z',
    ),
    (
      0xFFFBBC05,
      'M10.53 28.59c-.48-1.45-.76-2.99-.76-4.59s.27-3.14.76-4.59l-7.98-6.19C.92 '
          '16.46 0 20.12 0 24c0 3.88.92 7.54 2.56 10.78l7.97-6.19z',
    ),
    (
      0xFF34A853,
      'M24 48c6.48 0 11.93-2.13 15.89-5.81l-7.73-6c-2.15 1.45-4.92 2.3-8.16 '
          '2.3-6.26 0-11.57-4.22-13.47-9.91l-7.98 6.19C6.51 42.62 14.62 48 24 48z',
    ),
  ];

  @override
  void paint(Canvas canvas, Size size) {
    canvas.scale(size.width / 48, size.height / 48);
    for (final (color, data) in _parts) {
      canvas.drawPath(svgPath(data), Paint()..color = Color(color));
    }
  }

  @override
  bool shouldRepaint(_MarkPainter old) => false;
}

/// An SVG path's data (M, L, H, V, C, S and Z, absolute or relative) as a
/// [ui.Path].
ui.Path svgPath(String data) {
  final path = ui.Path();
  final tokens = RegExp(
    r'[MmLlHhVvCcSsZz]|-?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?',
  ).allMatches(data).map((match) => match.group(0)!).toList();
  var at = 0;
  var command = 'M';
  var x = 0.0, y = 0.0, startX = 0.0, startY = 0.0;
  var controlX = 0.0, controlY = 0.0;
  double next() => double.parse(tokens[at++]);
  bool numberNext() =>
      at < tokens.length && !RegExp(r'^[A-Za-z]$').hasMatch(tokens[at]);
  while (at < tokens.length) {
    if (!numberNext()) command = tokens[at++];
    final relative = command == command.toLowerCase();
    final dx = relative ? x : 0.0, dy = relative ? y : 0.0;
    switch (command.toUpperCase()) {
      case 'M':
        x = next() + dx;
        y = next() + dy;
        startX = x;
        startY = y;
        path.moveTo(x, y);
        command = relative ? 'l' : 'L';
      case 'L':
        x = next() + dx;
        y = next() + dy;
        path.lineTo(x, y);
      case 'H':
        x = next() + dx;
        path.lineTo(x, y);
      case 'V':
        y = next() + dy;
        path.lineTo(x, y);
      case 'C':
        final x1 = next() + dx, y1 = next() + dy;
        controlX = next() + dx;
        controlY = next() + dy;
        x = next() + dx;
        y = next() + dy;
        path.cubicTo(x1, y1, controlX, controlY, x, y);
        continue;
      case 'S':
        final x1 = 2 * x - controlX, y1 = 2 * y - controlY;
        controlX = next() + dx;
        controlY = next() + dy;
        x = next() + dx;
        y = next() + dy;
        path.cubicTo(x1, y1, controlX, controlY, x, y);
        continue;
      case 'Z':
        path.close();
        x = startX;
        y = startY;
    }
    controlX = x;
    controlY = y;
  }
  return path;
}
