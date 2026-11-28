import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:factory_app/characters/character.dart';
import 'package:factory_app/characters/identity.dart';
import 'package:factory_app/characters/painter.dart';
import 'package:factory_app/characters/pose.dart';
import 'package:factory_app/identity.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

/// A painted character, read back pixel by pixel.
class Pixels {
  Pixels(this.bytes, this.width, this.height);

  final ByteData bytes;
  final int width;
  final int height;

  Color at(int x, int y) {
    final i = (y * width + x) * 4;
    return Color.fromARGB(
      bytes.getUint8(i + 3),
      bytes.getUint8(i),
      bytes.getUint8(i + 1),
      bytes.getUint8(i + 2),
    );
  }

  int alpha(int x, int y) => bytes.getUint8((y * width + x) * 4 + 3);
}

const side = 100.0;
const box = Size.square(side);

/// [paint] on a transparent canvas the box wide and tall enough for the
/// shadow below it.
Future<Pixels> render(
  WidgetTester tester,
  void Function(Canvas canvas) paint,
) async => (await tester.runAsync(() async {
  final recorder = ui.PictureRecorder();
  paint(Canvas(recorder));
  final picture = recorder.endRecording();
  final height = (side * 1.3).round();
  final image = await picture.toImage(side.round(), height);
  final bytes = await image.toByteData();
  image.dispose();
  picture.dispose();
  return Pixels(bytes!, side.round(), height);
}))!;

CharacterPainter painter(
  CharacterShape shape, {
  Color color = const Color(0xFF2F6FEB),
  CharacterLight light = CharacterLight.dark,
  Pose pose = Pose.rest,
  Color eyeColor = const Color(0xFFFFFFFF),
}) => CharacterPainter(
  spec: CharacterSpec(shape: shape, color: color, seed: 0),
  light: light,
  eyeColor: eyeColor,
  pose: () => pose,
);

/// Whether the pixel at ([x], [y]) is wholly inside the body, or wholly
/// outside it, with a margin for its antialiased edge.
bool _all(CharacterShape shape, int x, int y, bool inside) {
  final path = bodyPath(shape, side);
  for (final dx in [-1.5, 0.0, 1.5]) {
    for (final dy in [-1.5, 0.0, 1.5]) {
      if (path.contains(Offset(x + 0.5 + dx, y + 0.5 + dy)) != inside) {
        return false;
      }
    }
  }
  return true;
}

/// Whether the pixel is under one of the resting eyes, with a margin.
bool _nearEyes(CharacterShape shape, int x, int y) {
  final layout = eyeLayout(shape);
  for (final eye in [layout.left, layout.right]) {
    if ((x - eye.dx * side).abs() < layout.width * side / 2 + 2 &&
        (y - eye.dy * side).abs() < layout.height * side / 2 + 2) {
      return true;
    }
  }
  return false;
}

void main() {
  setUp(BodyCache.clear);

  test('each color is lit, shaded and occluded in its own hue', () {
    // The tones the design gives, as #RRGGBB: base, lit, shade, occlusion.
    const tones = {
      'blue': ['2F6FEB', '4D8FFF', '1252CC', '002DA7'],
      'violet': ['7B52E0', '9872FF', '6333C1', '47009C'],
      'green': ['1F8549', '45A466', '006A30', '004A11'],
      'pink': ['C7358A', 'EA58A9', 'A8096F', '820050'],
      'teal': ['11808A', '3E9FA9', '00656F', '004650'],
      'amber': ['A86009', 'C97E35', '8B4600', '692600'],
      'red': ['D03C3C', 'F45E59', 'B01621', '8A0000'],
      'slate': ['5A6377', '778095', '424A5D', '262D3F'],
    };
    String hex(Color c) => (c.toARGB32() & 0xFFFFFF)
        .toRadixString(16)
        .padLeft(6, '0')
        .toUpperCase();
    for (final MapEntry(key: name, value: want) in tones.entries) {
      final made = BodyTones.of(agentColor(name));
      expect(
        [hex(made.base), hex(made.lit), hex(made.shade), hex(made.occlusion)],
        want,
        reason: name,
      );
    }
  });

  testWidgets('a lit body keeps its shape: nothing paints outside it, '
      'and inside it is solid', (tester) async {
    for (final light in [CharacterLight.dark, CharacterLight.light]) {
      for (final shape in CharacterShape.values) {
        final pixels = await render(
          tester,
          (canvas) => painter(shape, light: light).paint(canvas, box),
        );
        final bottom = bodyPath(shape, side).getBounds().bottom;
        // Above where the contact shadow can reach.
        for (var y = 0; y < bottom - 0.13 * side; y++) {
          for (var x = 0; x < side; x++) {
            if (_all(shape, x, y, false)) {
              expect(pixels.alpha(x, y), 0, reason: '$shape $light at $x,$y');
            } else if (_all(shape, x, y, true)) {
              expect(pixels.alpha(x, y), 255, reason: '$shape $light at $x,$y');
            }
          }
        }
      }
    }
  });

  testWidgets('a lit body is lighter at the top, with a shadow under it', (
    tester,
  ) async {
    for (final shape in CharacterShape.values) {
      final pixels = await render(
        tester,
        (canvas) => painter(shape).paint(canvas, box),
      );
      final bounds = bodyPath(shape, side).getBounds();
      double lightness(int y) {
        final c = pixels.at(50, y);
        return c.computeLuminance();
      }

      expect(
        lightness((bounds.top + 0.2 * bounds.height).round()),
        greaterThan(lightness((bounds.bottom - 0.08 * bounds.height).round())),
        reason: '$shape',
      );
      expect(
        pixels.alpha(52, (bounds.bottom + 0.02 * side).round()),
        greaterThan(40),
        reason: '$shape has its contact shadow',
      );
    }
  });

  testWidgets('a deleted agent stays a flat ghost, with no shadow', (
    tester,
  ) async {
    const faint = Color(0xFF71717A), canvasColor = Color(0xFF0E0E10);
    final pixels = await render(
      tester,
      (canvas) => painter(
        CharacterShape.circle,
        color: faint,
        light: CharacterLight.flat,
        eyeColor: canvasColor,
      ).paint(canvas, box),
    );
    for (var y = 0; y < pixels.height; y++) {
      for (var x = 0; x < pixels.width; x++) {
        if (_all(CharacterShape.circle, x, y, false)) {
          expect(pixels.alpha(x, y), 0, reason: 'at $x,$y');
        } else if (_all(CharacterShape.circle, x, y, true) &&
            !_nearEyes(CharacterShape.circle, x, y)) {
          expect(pixels.at(x, y), faint, reason: 'at $x,$y');
        }
      }
    }
  });

  testWidgets('lids are carved from the eye: the lit body shows through', (
    tester,
  ) async {
    const shape = CharacterShape.square;
    final body = await render(
      tester,
      (canvas) => paintBody(
        canvas,
        bodyPath(shape, side),
        side,
        const Color(0xFF2F6FEB),
        CharacterLight.dark,
      ),
    );
    final lidded = await render(
      tester,
      (canvas) =>
          painter(shape, pose: stillPose(Mood.noModel)).paint(canvas, box),
    );
    final eye = eyeLayout(shape).left * side;
    final top = (eye.dy - eyeLayout(shape).height * side / 2 + 2).round();
    // Under the lid, at the top of the eye: the body, not the eye's white
    // and not a flat patch of the base color.
    final under = lidded.at(eye.dx.round(), top);
    final there = body.at(eye.dx.round(), top);
    expect((under.r - there.r).abs(), lessThan(0.02));
    expect((under.g - there.g).abs(), lessThan(0.02));
    expect((under.b - there.b).abs(), lessThan(0.02));
    expect(under, isNot(const Color(0xFF2F6FEB)));
    // Lower down, the eye itself.
    expect(
      lidded.at(eye.dx.round(), eye.dy.round() + 8).computeLuminance(),
      greaterThan(0.8),
    );
  });

  testWidgets('the body is drawn once and reused every frame after', (
    tester,
  ) async {
    final start = BodyCache.drawn;
    var pose = Pose.rest;
    final one = CharacterPainter(
      spec: const CharacterSpec(
        shape: CharacterShape.hexagon,
        color: Color(0xFF2F6FEB),
        seed: 1,
      ),
      light: CharacterLight.dark,
      pixelRatio: 2,
      pose: () => pose,
    );
    for (final mood in Mood.values) {
      pose = stillPose(mood);
      await render(tester, (canvas) => one.paint(canvas, box));
    }
    expect(BodyCache.drawn - start, 1);
    // Another agent with the same shape and color shares it.
    await render(
      tester,
      (canvas) => CharacterPainter(
        spec: const CharacterSpec(
          shape: CharacterShape.hexagon,
          color: Color(0xFF2F6FEB),
          seed: 2,
        ),
        light: CharacterLight.dark,
        pixelRatio: 2,
        pose: () => Pose.rest,
      ).paint(canvas, box),
    );
    expect(BodyCache.drawn - start, 1);
    // The other theme's shadow is another body.
    await render(
      tester,
      (canvas) => painter(
        CharacterShape.hexagon,
        light: CharacterLight.light,
      ).paint(canvas, box),
    );
    expect(BodyCache.drawn - start, 2);
  });

  testWidgets('a character on a dark page has the dark light', (tester) async {
    for (final brightness in Brightness.values) {
      await tester.pumpWidget(
        MediaQuery(
          data: MediaQueryData(platformBrightness: brightness),
          child: const Directionality(
            textDirection: TextDirection.ltr,
            child: Center(
              child: StillCharacter(
                spec: CharacterSpec(
                  shape: CharacterShape.circle,
                  color: Color(0xFF2F6FEB),
                  seed: 0,
                ),
                size: 24,
              ),
            ),
          ),
        ),
      );
      final paint = tester.widget<CustomPaint>(
        find.descendant(
          of: find.byType(StillCharacter),
          matching: find.byType(CustomPaint),
        ),
      );
      expect(
        (paint.painter! as CharacterPainter).light,
        brightness == Brightness.dark
            ? CharacterLight.dark
            : CharacterLight.light,
      );
    }
  });
}
