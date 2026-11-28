import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/animation.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart';

import 'identity.dart';
import 'pose.dart';

/// How a character is lit.
enum CharacterLight {
  /// Soft-lit from above, on a dark page: its contact shadow is deeper.
  dark,

  /// Soft-lit from above, on a light page.
  light,

  /// Not lit at all: one flat color and no shadow, for the ghost of an
  /// agent the app doesn't know.
  flat,
}

/// The four tones a lit body is painted in: its own color shifted in
/// OKLab lightness, so each keeps the color's hue and chroma.
class BodyTones {
  BodyTones._(this.base)
    : lit = shiftLightness(base, 0.10),
      shade = shiftLightness(base, -0.09),
      occlusion = shiftLightness(base, -0.20);

  final Color base;

  /// The top, where the light falls.
  final Color lit;

  /// The bottom, turned from the light.
  final Color shade;

  /// The soft dark along the bottom edge, where the body turns under.
  final Color occlusion;

  static final _cache = <int, BodyTones>{};

  static BodyTones of(Color color) =>
      _cache[color.toARGB32()] ??= BodyTones._(color);
}

/// [color] lighter or darker by [delta] in OKLab lightness (clamped to
/// 0–1), keeping its hue and chroma.
Color shiftLightness(Color color, double delta) {
  double linear(double c) =>
      c <= 0.04045 ? c / 12.92 : math.pow((c + 0.055) / 1.055, 2.4) as double;
  double gamma(double c) {
    c = c.clamp(0.0, 1.0);
    return c <= 0.0031308 ? 12.92 * c : 1.055 * math.pow(c, 1 / 2.4) - 0.055;
  }

  double cbrt(double v) =>
      v < 0 ? -math.pow(-v, 1 / 3).toDouble() : math.pow(v, 1 / 3).toDouble();

  final r = linear(color.r), g = linear(color.g), b = linear(color.b);
  final l = cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  final m = cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  final s = cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  final lightness =
      (0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s + delta).clamp(
        0.0,
        1.0,
      );
  final a = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
  final bb = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
  final l2 = math.pow(lightness + 0.3963377774 * a + 0.2158037573 * bb, 3);
  final m2 = math.pow(lightness - 0.1055613458 * a - 0.0638541728 * bb, 3);
  final s2 = math.pow(lightness - 0.0894841775 * a - 1.2914855480 * bb, 3);
  int channel(double v) => (gamma(v) * 255).round();
  return Color.fromARGB(
    (color.a * 255).round(),
    channel(4.0767416621 * l2 - 3.3077115913 * m2 + 0.2309699292 * s2),
    channel(-1.2684380046 * l2 + 2.6097574011 * m2 - 0.3413193965 * s2),
    channel(-0.0041960863 * l2 - 0.7034186147 * m2 + 1.7076147010 * s2),
  );
}

/// How far below its box a lit character's contact shadow reaches, in box
/// units: its cached body is drawn this much taller than the box.
const shadowReach = 0.16;

/// Paints a body's layers, not its eyes: on its own the flat fill; lit, a
/// contact shadow, a gradient of its own tones, a soft rim of light along
/// the top edge and a soft occlusion along the bottom, both inside the
/// body. The light comes from the page, so nothing here moves with the
/// face.
void paintBody(
  Canvas canvas,
  Path body,
  double side,
  Color color,
  CharacterLight light,
) {
  if (light == CharacterLight.flat) {
    canvas.drawPath(body, Paint()..color = color);
    return;
  }
  final bounds = body.getBounds();
  final tones = BodyTones.of(color);
  final small = side <= 18;
  canvas.drawOval(
    Rect.fromCenter(
      center: Offset(
        bounds.center.dx + 0.02 * side,
        bounds.bottom + 0.015 * side,
      ),
      width: 0.80 * bounds.width,
      height: 0.084 * side,
    ),
    Paint()
      ..color = Color.fromRGBO(
        0,
        0,
        0,
        light == CharacterLight.dark ? 0.62 : 0.26,
      )
      ..maskFilter = MaskFilter.blur(BlurStyle.normal, 0.032 * side),
  );
  canvas.drawPath(
    body,
    Paint()
      ..shader = ui.Gradient.linear(
        Offset(0.38 * side, bounds.top),
        Offset(0.62 * side, bounds.bottom),
        [tones.lit, tones.base, tones.shade],
        const [0, 0.48, 1],
      ),
  );
  final rim = (small ? 0.06 : 0.07) * side;
  final soften = MaskFilter.blur(
    BlurStyle.normal,
    (small ? 0.014 : 0.022) * side,
  );
  canvas.save();
  canvas.clipPath(body);
  canvas.drawPath(
    body,
    Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = rim
      ..maskFilter = soften
      ..shader = ui.Gradient.linear(
        Offset(0, bounds.top),
        Offset(0, bounds.top + 0.45 * bounds.height),
        const [Color(0x8CFFFFFF), Color(0x00FFFFFF)],
      ),
  );
  canvas.drawPath(
    body,
    Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = rim * 1.5
      ..maskFilter = soften
      ..shader = ui.Gradient.linear(
        Offset(0, bounds.top + 0.55 * bounds.height),
        Offset(0, bounds.bottom),
        [
          tones.occlusion.withValues(alpha: 0),
          tones.occlusion.withValues(alpha: 0.75),
        ],
      ),
  );
  canvas.restore();
}

/// Lit bodies, drawn once into an image per shape, color, size, light and
/// pixel ratio, and drawn from it every frame after: a face that moves
/// repaints only its eyes. The bodies used longest ago go first.
class BodyCache {
  BodyCache._();

  static const limit = 256;

  static final _images =
      <(CharacterShape, int, double, CharacterLight, double), ui.Image>{};

  /// How many bodies have been drawn into the cache since it started.
  @visibleForTesting
  static int drawn = 0;

  @visibleForTesting
  static void clear() {
    for (final image in _images.values) {
      image.dispose();
    }
    _images.clear();
  }

  /// [shape]'s lit body in a [side]-wide box, at [ratio] pixels a point,
  /// and the rectangle it's drawn into (the box and the shadow under it).
  static (ui.Image, Rect) of(
    CharacterShape shape,
    Color color,
    double side,
    CharacterLight light,
    double ratio,
  ) {
    final key = (shape, color.toARGB32(), side, light, ratio);
    final width = (side * ratio).ceil();
    final height = (side * (1 + shadowReach) * ratio).ceil();
    final place = Rect.fromLTWH(0, 0, width / ratio, height / ratio);
    final cached = _images.remove(key);
    if (cached != null) {
      _images[key] = cached;
      return (cached, place);
    }
    drawn++;
    final recorder = ui.PictureRecorder();
    final canvas = Canvas(recorder)..scale(ratio);
    paintBody(canvas, bodyPath(shape, side), side, color, light);
    final picture = recorder.endRecording();
    final image = picture.toImageSync(width, height);
    picture.dispose();
    _images[key] = image;
    if (_images.length > limit) {
      _images.remove(_images.keys.first)!.dispose();
    }
    return (image, place);
  }
}

/// Draws a character: its body (lit, from [BodyCache], unless [light] is
/// flat) and two capsule eyes posed by [pose]. Lids, a failed droop and a
/// pleased crescent are carved out of the eyes, so the lit body shows
/// through. Repaints when [repaint] fires, without building or laying out
/// anything.
class CharacterPainter extends CustomPainter {
  CharacterPainter({
    required this.spec,
    required this.pose,
    this.light = CharacterLight.light,
    this.pixelRatio = 1,
    this.eyeColor = const Color(0xFFFFFFFF),
    this.onPaint,
    this.morph,
    super.repaint,
  });

  final CharacterSpec spec;

  /// The pose to draw now.
  final Pose Function() pose;

  final CharacterLight light;

  /// The screen's pixels per point, for the cached body's image.
  final double pixelRatio;

  /// The eyes' color on a flat character; lit eyes are white, shaded like
  /// the body.
  final Color eyeColor;

  /// Called each time it's painted: how the window's clock knows it's on
  /// screen.
  final VoidCallback? onPaint;

  /// While the shape is being changed: the shape it's leaving and how far
  /// it's gone (0 to 1), asked each paint.
  final (CharacterShape, double)? Function()? morph;

  bool get _lit => light != CharacterLight.flat;

  // Made once per painter, reused every frame.
  late final _body = Paint()
    ..color = spec.color
    ..isAntiAlias = true;
  late final _image = Paint()..filterQuality = FilterQuality.low;
  late final _eye = Paint()
    ..color = eyeColor
    ..isAntiAlias = true;
  late final _arc = Paint()
    ..style = PaintingStyle.stroke
    ..strokeCap = StrokeCap.round
    ..isAntiAlias = true;
  final _lidPath = Path();
  double? _shadedFor;

  static const _eyeTop = Color(0xFFFFFFFF), _eyeBottom = Color(0xFFE9EEF8);

  ui.Gradient _eyeShader(double side, double alpha) => ui.Gradient.linear(
    Offset(0, 0.30 * side),
    Offset(0, 0.70 * side),
    [_eyeTop.withValues(alpha: alpha), _eyeBottom.withValues(alpha: alpha)],
  );

  @override
  void paint(Canvas canvas, Size size) {
    onPaint?.call();
    final side = math.min(size.width, size.height);
    final pose = this.pose();
    if (_lit && _shadedFor != side) {
      _shadedFor = side;
      _eye.shader = _eyeShader(side, 1);
    }
    canvas.save();
    canvas.translate((size.width - side) / 2, (size.height - side) / 2);
    // Breath: the body grows and shrinks a hair, feet on the ground.
    if (pose.breath != 1) {
      final ground = side * (1 - characterInset);
      canvas.translate(0, ground);
      canvas.scale(1, pose.breath);
      canvas.translate(0, -ground);
    }
    final morph = this.morph?.call();
    if (morph == null || morph.$1 == spec.shape) {
      if (_lit) {
        final (image, place) = BodyCache.of(
          spec.shape,
          spec.color,
          side,
          light,
          pixelRatio,
        );
        canvas.drawImageRect(
          image,
          Rect.fromLTWH(0, 0, image.width.toDouble(), image.height.toDouble()),
          place,
          _image,
        );
      } else {
        canvas.drawPath(bodyPath(spec.shape, side), _body);
      }
    } else {
      // Only while the shape changes is the body painted live.
      final path = morphPath(
        morph.$1,
        spec.shape,
        Curves.easeInOutCubic.transform(morph.$2),
        side,
      );
      _lit
          ? paintBody(canvas, path, side, spec.color, light)
          : canvas.drawPath(path, _body);
    }
    // The eyes move to their place in the new shape while they're shut,
    // halfway through the blink.
    final eyes = morph != null && morph.$2 * shapeMorph < blinkDuration / 2
        ? morph.$1
        : spec.shape;
    var layout = eyeLayout(eyes);
    if (side <= 18) layout = layout.scaled(smallEyeScale);
    _drawEye(
      canvas,
      side,
      pose,
      layout.left,
      layout.height,
      pose.scaleLeft,
      layout.width,
      left: true,
    );
    _drawEye(
      canvas,
      side,
      pose,
      layout.right,
      layout.height,
      pose.scaleRight,
      layout.width,
      left: false,
    );
    canvas.restore();
  }

  void _drawEye(
    Canvas canvas,
    double side,
    Pose pose,
    Offset at,
    double restHeight,
    double scale,
    double restWidth, {
    required bool left,
  }) {
    final gazeX = pose.gazeX.clamp(-gazeLimit, gazeLimit);
    final gazeY = pose.gazeY.clamp(-gazeLimit, gazeLimit);
    final cx = (at.dx + gazeX) * side;
    final cy = (at.dy + gazeY) * side;
    final width = restWidth * side * scale;
    final full = restHeight * side * scale;
    // A blink scales the eye's height down to a sliver and back.
    final open = (pose.open * (1 - pose.sleep)).clamp(0.0, 1.0);
    final sliver = width * 0.32;
    final height = sliver + (full - sliver) * open;
    final top = cy - height / 2, bottom = cy + height / 2;
    if (pose.sleep < 1) {
      final eye = RRect.fromLTRBR(
        cx - width / 2,
        top,
        cx + width / 2,
        bottom,
        Radius.circular(math.min(width, height) / 2),
      );
      final lidded = pose.lid > 0 || pose.droop > 0;
      if (!lidded && pose.crescent <= 0) {
        canvas.drawRRect(eye, _eye);
      } else {
        var carved = Path()..addRRect(eye);
        // The upper lid: across the top, sloping toward the nose when sad.
        if (lidded) {
          final margin = side * 0.02;
          final outer = top + height * pose.lid;
          final inner = outer + height * 0.35 * pose.droop;
          final x0 = cx - width / 2 - margin, x1 = cx + width / 2 + margin;
          _lidPath
            ..reset()
            ..moveTo(x0, top - margin)
            ..lineTo(x1, top - margin)
            ..lineTo(x1, left ? inner : outer)
            ..lineTo(x0, left ? outer : inner)
            ..close();
          carved = Path.combine(PathOperation.difference, carved, _lidPath);
        }
        // A pleased crescent: the lower edge curves up.
        if (pose.crescent > 0) {
          final reach = height * (0.45 - 0.3 * pose.crescent);
          carved = Path.combine(
            PathOperation.difference,
            carved,
            Path()..addOval(
              Rect.fromCenter(
                center: Offset(cx, bottom + reach),
                width: width * 1.7,
                height: height * 0.9,
              ),
            ),
          );
        }
        canvas.drawPath(carved, _eye);
      }
    }
    // Asleep: closed lids, drawn as soft arcs.
    if (pose.sleep > 0) {
      _arc.strokeWidth = math.max(width * 0.5, 0.8);
      if (_lit) {
        _arc.shader = _eyeShader(side, pose.sleep);
      } else {
        _arc.color = eyeColor.withValues(alpha: eyeColor.a * pose.sleep);
      }
      canvas.drawArc(
        Rect.fromCenter(
          center: Offset(cx, cy - full * 0.12),
          width: width * 1.5,
          height: full * 0.5,
        ),
        math.pi * 0.15,
        math.pi * 0.7,
        false,
        _arc,
      );
    }
  }

  @override
  bool shouldRepaint(CharacterPainter old) =>
      old.spec != spec ||
      old.light != light ||
      old.pixelRatio != pixelRatio ||
      old.eyeColor != eyeColor ||
      old.morph != morph ||
      old.pose != pose;
}
