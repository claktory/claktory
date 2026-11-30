// Copying what an agent set apart as code in one tap: a code block's corner
// button copies it as written (shown on hover on a Mac, always on touch),
// "Copied" and a check confirming it; inline code copies with a single tap,
// never with a double tap, a tap that ends a selection, or one on a link;
// VoiceOver's action copies too.
import 'package:factory_app/command_card.dart' show CommandBlock;
import 'package:factory_app/controls.dart' show ExtensionGlyph;
import 'package:factory_app/markdown.dart';
import 'package:factory_app/mobile/device.dart';
import 'package:factory_app/selection.dart' show SelectableArea;
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

const _code = 'git push origin main --force-with-lease';

/// What reached the platform: the clipboard's texts and the haptics.
class _Platform {
  final copied = <String>[];
  final haptics = <String>[];
}

_Platform _watch(WidgetTester tester) {
  final platform = _Platform();
  tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
    SystemChannels.platform,
    (call) async {
      if (call.method == 'Clipboard.setData') {
        platform.copied.add((call.arguments as Map)['text'] as String);
      }
      if (call.method == 'HapticFeedback.vibrate') {
        platform.haptics.add(call.arguments as String);
      }
      return null;
    },
  );
  addTearDown(
    () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.platform,
      null,
    ),
  );
  return platform;
}

/// [child] in a selectable area, on [platform] in a window of [size].
Future<void> _show(
  WidgetTester tester,
  Widget child, {
  TargetPlatform platform = TargetPlatform.macOS,
  Size size = const Size(800, 600),
}) async {
  debugDefaultTargetPlatformOverride = platform;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  tester.view
    ..physicalSize = size
    ..devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(
    WidgetsApp(
      // Its overlay's entry is built afresh for each show.
      key: UniqueKey(),
      color: const Color(0xFF000000),
      builder: (context, _) => Overlay(
        initialEntries: [
          OverlayEntry(
            builder: (context) => SingleChildScrollView(
              padding: const EdgeInsets.all(16),
              child: SelectableArea(child: child),
            ),
          ),
        ],
      ),
    ),
  );
  await tester.pump();
}

Finder get _button => find.bySemanticsLabel('Copy code');

bool _checked(WidgetTester tester) => tester
    .widgetList<ExtensionGlyph>(find.byType(ExtensionGlyph))
    .any((glyph) => glyph.icon == 'check');

/// The inline code's first characters, where a tap lands on it.
Offset _onInline(WidgetTester tester, String before) {
  final paragraph = tester.renderObject<RenderParagraph>(
    find.textContaining(before, findRichText: true),
  );
  final box = paragraph.getBoxesForSelection(
    TextSelection(
      baseOffset: before.length + 1,
      extentOffset: before.length + 2,
    ),
  );
  return paragraph.localToGlobal(box.first.toRect().center);
}

void main() {
  testWidgets('on a Mac the button shows while the pointer is over the '
      'block, and copies it exactly as written', (tester) async {
    final platform = _watch(tester);
    await _show(tester, const Markdown('Run:\n\n```sh\n$_code\n```'));
    double shown() => tester
        .widget<AnimatedOpacity>(
          find.ancestor(of: _button, matching: find.byType(AnimatedOpacity)),
        )
        .opacity;
    expect(shown(), 0);

    final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(location: Offset.zero);
    addTearDown(mouse.removePointer);
    await mouse.moveTo(tester.getCenter(find.text(_code)));
    await tester.pump();
    expect(shown(), 1);

    await tester.tap(_button);
    await tester.pump();
    expect(platform.copied, [_code]);
    expect(find.text('Copied'), findsOneWidget);
    expect(_checked(tester), isTrue);
    expect(tester.takeAnnouncements().map((announced) => announced.message), [
      'Copied',
    ]);
    await tester.pump(const Duration(milliseconds: 1600));
    expect(find.text('Copied'), findsNothing);
    expect(_checked(tester), isFalse);
  });

  testWidgets('a block whose form has its own Copy has no button', (
    tester,
  ) async {
    await _show(tester, const CodeBlock(_code, copy: false));
    expect(_button, findsNothing);
    await _show(tester, const CodeBlock(_code));
    expect(_button, findsOneWidget);
  });

  testWidgets('on an iPhone the button always shows in a finger-sized '
      'corner of a block at least that tall, the code clear of it, and '
      'copying gives the success tap', (tester) async {
    final platform = _watch(tester);
    await _show(
      tester,
      const CodeBlock('ls'),
      platform: TargetPlatform.iOS,
      size: const Size(393, 852),
    );
    final block = tester.getRect(find.byType(CodeBlock));
    final button = tester.getRect(_button);
    expect(block.height, greaterThanOrEqualTo(44));
    expect(button.size, const Size(44, 44));
    expect(block.contains(button.topLeft), isTrue);
    expect(button.right, closeTo(block.right - 1, 0.01));
    expect(tester.getRect(find.text('ls')).right, lessThan(button.left));
    final opacity = tester.widget<AnimatedOpacity>(
      find.ancestor(of: _button, matching: find.byType(AnimatedOpacity)),
    );
    expect(opacity.opacity, 1);

    await tester.tap(_button);
    await tester.pump();
    expect(platform.copied, ['ls']);
    expect(platform.haptics, ['HapticFeedbackType.successNotification']);
    await tester.pump(const Duration(seconds: 2));
  });

  testWidgets('on an iPad at large text the glyph grows with the words, up '
      'to twice, its lit square around it, inside the finger-sized target; '
      "an iPhone's square stays as it is", (tester) async {
    tester.platformDispatcher.textScaleFactorTestValue = 2.35;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    for (final idiom in [Idiom.pad, Idiom.phone]) {
      debugDeviceCapabilities = DeviceCapabilities(idiom: idiom);
      addTearDown(() => debugDeviceCapabilities = null);
      await _show(
        tester,
        const CodeBlock('ls'),
        platform: TargetPlatform.iOS,
        size: idiom == Idiom.pad ? const Size(820, 1180) : const Size(393, 852),
      );
      final glyph = tester.widget<ExtensionGlyph>(
        find.descendant(of: _button, matching: find.byType(ExtensionGlyph)),
      );
      expect(glyph.size, 28, reason: '$idiom');
      expect(tester.getSize(_button), const Size(44, 44), reason: '$idiom');
      final square = tester.getSize(
        find.descendant(of: _button, matching: find.byType(AnimatedContainer)),
      );
      expect(square.width, idiom == Idiom.pad ? 36 : 28, reason: '$idiom');
    }
  });

  for (final (version, capsule) in [('16', false), ('12', true)]) {
    testWidgets('on Android $version, the version the phone itself gives '
        "decides: ${capsule ? '"Copied" too' : 'the check alone'}", (
      tester,
    ) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.android;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        const MethodChannel('factory/device'),
        (call) async => call.method == 'capabilities'
            ? {'idiom': 'phone', 'os_version': version}
            : null,
      );
      addTearDown(() {
        tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          const MethodChannel('factory/device'),
          null,
        );
        debugForgetDeviceCapabilities();
      });
      debugForgetDeviceCapabilities();
      await loadDeviceCapabilities();
      final platform = _watch(tester);
      await _show(
        tester,
        const CodeBlock(_code),
        platform: TargetPlatform.android,
        size: const Size(411, 914),
      );
      await tester.tap(_button);
      await tester.pump();
      expect(platform.copied, [_code]);
      expect(_checked(tester), isTrue);
      expect(find.text('Copied'), capsule ? findsOneWidget : findsNothing);
      await tester.pump(const Duration(seconds: 2));
    });
  }

  testWidgets("on Android 13 the check alone: the system shows it's copied", (
    tester,
  ) async {
    debugDeviceCapabilities = const DeviceCapabilities(
      idiom: Idiom.phone,
      osVersion: '13',
    );
    addTearDown(() => debugDeviceCapabilities = null);
    final platform = _watch(tester);
    await _show(
      tester,
      const CodeBlock(_code),
      platform: TargetPlatform.android,
      size: const Size(411, 914),
    );
    await tester.tap(_button);
    await tester.pump();
    expect(platform.copied, [_code]);
    expect(_checked(tester), isTrue);
    expect(find.text('Copied'), findsNothing);
    await tester.pump(const Duration(seconds: 2));
  });

  testWidgets('a drag that starts on the button scrolls the block and '
      'copies nothing', (tester) async {
    final platform = _watch(tester);
    final long = List.filled(12, _code).join(' ');
    await _show(
      tester,
      CodeBlock(long),
      platform: TargetPlatform.iOS,
      size: const Size(393, 852),
    );
    final scroll = find.descendant(
      of: find.byType(CodeBlock),
      matching: find.byType(Scrollable),
    );
    final position = tester.state<ScrollableState>(scroll).position;
    expect(position.pixels, 0);
    await tester.dragFrom(tester.getCenter(_button), const Offset(-200, 0));
    await tester.pumpAndSettle();
    expect(position.pixels, greaterThan(0));
    expect(platform.copied, isEmpty);
  });

  testWidgets("a request's command copies as it is, its hidden characters "
      'too, whatever shows', (tester) async {
    final platform = _watch(tester);
    await _show(
      tester,
      const CommandBlock('rm x\u200B y', label: 'Copy command'),
    );
    await tester.tap(find.bySemanticsLabel('Copy command'));
    await tester.pump();
    expect(platform.copied, ['rm x\u200B y']);
    await tester.pump(const Duration(seconds: 2));
  });

  group('inline code', () {
    const text = 'Run `make check` before landing.';

    testWidgets('a single tap copies it, once it can no longer be a double', (
      tester,
    ) async {
      final platform = _watch(tester);
      await _show(tester, const Markdown(text));
      await tester.tapAt(_onInline(tester, 'Run '));
      await tester.pump(const Duration(milliseconds: 100));
      expect(platform.copied, isEmpty);
      await tester.pump(kDoubleTapTimeout);
      expect(platform.copied, ['make check']);
      expect(find.text('Copied'), findsOneWidget);
      await tester.pump(const Duration(seconds: 2));
      expect(find.text('Copied'), findsNothing);
    });

    testWidgets('a double tap selects and copies nothing', (tester) async {
      final platform = _watch(tester);
      await _show(tester, const Markdown(text));
      final at = _onInline(tester, 'Run ');
      await tester.tapAt(at);
      await tester.pump(const Duration(milliseconds: 80));
      await tester.tapAt(at);
      await tester.pump(const Duration(seconds: 1));
      expect(platform.copied, isEmpty);
    });

    testWidgets('a tap while words are selected only ends the selection; the '
        'next copies', (tester) async {
      final platform = _watch(tester);
      await _show(tester, const Markdown(text));
      tester
          .state<SelectableRegionState>(find.byType(SelectableRegion))
          .selectAll(SelectionChangedCause.keyboard);
      await tester.pump();
      await tester.tapAt(_onInline(tester, 'Run '));
      await tester.pump(const Duration(seconds: 1));
      expect(platform.copied, isEmpty);
      // It ended the selection: the next tap copies.
      await tester.tapAt(_onInline(tester, 'Run '));
      await tester.pump(const Duration(seconds: 1));
      expect(platform.copied, ['make check']);
      await tester.pump(const Duration(seconds: 2));
    });

    testWidgets('inside a link, a tap opens the link instead', (tester) async {
      final platform = _watch(tester);
      await _show(
        tester,
        const Markdown('See [`docs`](https://example.com/docs) first.'),
      );
      await tester.tapAt(_onInline(tester, 'See'));
      await tester.pump(const Duration(seconds: 1));
      expect(platform.copied, isEmpty);
    });

    for (final iPad in [false, true]) {
      testWidgets('on ${iPad ? 'an iPad' : 'a Mac'}, the pointer on it says '
          '"Click to copy"', (tester) async {
        if (iPad) {
          debugDeviceCapabilities = const DeviceCapabilities(idiom: Idiom.pad);
          addTearDown(() => debugDeviceCapabilities = null);
        }
        await _show(
          tester,
          const Markdown(text),
          platform: iPad ? TargetPlatform.iOS : TargetPlatform.macOS,
          size: iPad ? const Size(1024, 768) : const Size(800, 600),
        );
        final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
        await mouse.addPointer(location: Offset.zero);
        addTearDown(mouse.removePointer);
        await mouse.moveTo(_onInline(tester, 'Run '));
        await tester.pump();
        await tester.pump(const Duration(seconds: 1));
        expect(find.text('Click to copy'), findsOneWidget);
        await mouse.moveTo(Offset.zero);
        await tester.pump();
        expect(find.text('Click to copy'), findsNothing);
      });
    }

    testWidgets('"Copied" stays inside the view the text scrolls in, never '
        'over what sits above it', (tester) async {
      _watch(tester);
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      await tester.pumpWidget(
        WidgetsApp(
          color: const Color(0xFF000000),
          builder: (context, _) => Overlay(
            initialEntries: [
              OverlayEntry(
                builder: (context) => const Column(
                  children: [
                    SizedBox(height: 60, child: Text('Header')),
                    Expanded(
                      child: SingleChildScrollView(
                        child: SelectableArea(child: Markdown(text)),
                      ),
                    ),
                  ],
                ),
              ),
            ],
          ),
        ),
      );
      await tester.tapAt(_onInline(tester, 'Run '));
      await tester.pump(kDoubleTapTimeout);
      await tester.pump();
      expect(tester.getRect(find.text('Copied')).top, greaterThanOrEqualTo(60));
      await tester.pump(const Duration(seconds: 2));
    });
  });

  for (final iPad in [false, true]) {
    testWidgets("on ${iPad ? 'an iPad' : 'a Mac'}, a block's button tells "
        'the pointer "Copy", and a click puts it away until the pointer '
        'comes back', (tester) async {
      if (iPad) {
        debugDeviceCapabilities = const DeviceCapabilities(idiom: Idiom.pad);
        addTearDown(() => debugDeviceCapabilities = null);
      }
      _watch(tester);
      await _show(
        tester,
        const CodeBlock(_code),
        platform: iPad ? TargetPlatform.iOS : TargetPlatform.macOS,
        size: iPad ? const Size(1024, 768) : const Size(800, 600),
      );
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      await mouse.addPointer(location: Offset.zero);
      addTearDown(mouse.removePointer);
      await mouse.moveTo(tester.getCenter(_button));
      await tester.pump();
      await tester.pump(const Duration(seconds: 1));
      expect(find.text('Copy'), findsOneWidget);

      await mouse.down(tester.getCenter(_button));
      await mouse.up();
      await tester.pump();
      expect(find.text('Copied'), findsOneWidget);
      expect(find.text('Copy'), findsNothing);
      await tester.pump(const Duration(seconds: 2));
      expect(find.text('Copy'), findsNothing);

      await mouse.moveTo(Offset.zero);
      await tester.pump();
      await mouse.moveTo(tester.getCenter(_button));
      await tester.pump();
      await tester.pump(const Duration(seconds: 1));
      expect(find.text('Copy'), findsOneWidget);
    });
  }

  testWidgets("VoiceOver's action copies a block and inline code, and says "
      '"Copied"', (tester) async {
    final platform = _watch(tester);
    await _show(
      tester,
      const Markdown('Run `make check`:\n\n```\n$_code\n```'),
      platform: TargetPlatform.iOS,
      size: const Size(393, 852),
    );
    tester.semantics.tap(find.semantics.byLabel('Copy code'));
    await tester.pump();
    expect(platform.copied, [_code]);
    tester.semantics.tap(find.semantics.byLabel('make check'));
    await tester.pump(const Duration(milliseconds: 10));
    expect(platform.copied, [_code, 'make check']);
    expect(tester.takeAnnouncements().map((announced) => announced.message), [
      'Copied',
      'Copied',
    ]);
    await tester.pump(const Duration(seconds: 2));
  });
}
