// The caption buttons the app draws when the Windows window has the title bar
// drawn in: where they are is told to the window (which answers Windows for
// them), what it says they show is drawn, a screen reader's press reaches
// the window, and a band under them keeps clear of them.
import 'package:factory_app/controls.dart' show WindowDrag;
import 'package:factory_app/windows_caption.dart';
import 'package:flutter/gestures.dart'
    show PointerDeviceKind, kSecondaryMouseButton;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

const _caption = MethodChannel('factory/window/caption');
const _window = MethodChannel('factory/window');

/// The window, as the runner answers factory/window/caption.
class _Window {
  _Window(this.titleBar);

  final String titleBar;
  final calls = <MethodCall>[];

  Future<Object?> answer(MethodCall call) async {
    calls.add(call);
    return call.method == 'titleBar' ? titleBar : null;
  }

  List<Object?> get placed => [
    for (final call in calls)
      if (call.method == 'buttons') call.arguments,
  ];

  /// The window says what the buttons show.
  Future<void> says(Map<String, Object?> state) async {
    await TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .handlePlatformMessage(
          _caption.name,
          _caption.codec.encodeMethodCall(MethodCall('caption', state)),
          (_) {},
        );
  }
}

Future<_Window> _show(
  WidgetTester tester, {
  String titleBar = 'integrated',
  Widget band = const SizedBox(),
}) async {
  forgetCaptionWindow();
  addTearDown(forgetCaptionWindow);
  final window = _Window(titleBar);
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  messenger.setMockMethodCallHandler(_caption, window.answer);
  messenger.setMockMethodCallHandler(_window, window.answer);
  addTearDown(() {
    messenger.setMockMethodCallHandler(_caption, null);
    messenger.setMockMethodCallHandler(_window, null);
  });
  tester.view.physicalSize = const Size(2000, 1200);
  tester.view.devicePixelRatio = 2;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(
    Directionality(
      textDirection: TextDirection.ltr,
      child: Stack(
        children: [
          Positioned(top: 0, left: 0, right: 0, child: band),
          const Positioned(top: 0, right: 0, child: CaptionButtons()),
        ],
      ),
    ),
  );
  await tester.pump();
  await tester.pump();
  return window;
}

void main() {
  testWidgets(
    'drawn in, the buttons are told to the window where they are, in its '
    'pixels, and drawn as it says',
    (tester) async {
      final semantics = tester.ensureSemantics();
      final window = await _show(tester);
      expect(find.bySemanticsLabel('Minimize'), findsOneWidget);
      expect(find.bySemanticsLabel('Maximize'), findsOneWidget);
      expect(find.bySemanticsLabel('Close'), findsOneWidget);
      // 1000 logical pixels wide at 2x: the three 46 x 44 buttons at the
      // top right, in physical pixels.
      expect(window.placed.last, {
        'minimize': [1724.0, 0.0, 1816.0, 88.0],
        'maximize': [1816.0, 0.0, 1908.0, 88.0],
        'close': [1908.0, 0.0, 2000.0, 88.0],
      });
      // Told once, not on every frame.
      await tester.pump();
      expect(window.placed, hasLength(1));
      // The window made narrower: told where they went.
      tester.view.physicalSize = const Size(1600, 1200);
      await tester.pump();
      await tester.pump();
      expect(window.placed.last, {
        'minimize': [1324.0, 0.0, 1416.0, 88.0],
        'maximize': [1416.0, 0.0, 1508.0, 88.0],
        'close': [1508.0, 0.0, 1600.0, 88.0],
      });

      await window.says({
        'hovered': 'close',
        'pressed': null,
        'maximized': true,
      });
      await tester.pump();
      expect(find.bySemanticsLabel('Restore'), findsOneWidget);
      expect(find.bySemanticsLabel('Maximize'), findsNothing);
      final close = tester.widget<Container>(
        find
            .ancestor(of: find.text('\uE8BB'), matching: find.byType(Container))
            .first,
      );
      expect(close.color, const Color(0xFFC42B1C));
      semantics.dispose();
    },
    variant: TargetPlatformVariant.only(TargetPlatform.windows),
  );

  testWidgets(
    'drawn as Windows draws its own: dim while another window is in front, '
    "Close's red darker pressed, inverted in high contrast",
    (tester) async {
      final window = await _show(tester);
      Color glyphOf(String glyph) =>
          tester.widget<Text>(find.text(glyph)).style!.color!;
      Color? backgroundOf(String glyph) => tester
          .widget<Container>(
            find
                .ancestor(
                  of: find.text(glyph),
                  matching: find.byType(Container),
                )
                .first,
          )
          .color;
      final active = glyphOf('\uE921');
      await window.says({'active': false});
      await tester.pump();
      expect(glyphOf('\uE921'), isNot(active));
      await window.says({'hovered': 'close', 'pressed': 'close'});
      await tester.pump();
      final pressed = backgroundOf('\uE8BB')!;
      expect(pressed, isNot(const Color(0xFFC42B1C)));
      expect(
        pressed.computeLuminance(),
        lessThan(const Color(0xFFC42B1C).computeLuminance()),
      );
      tester.platformDispatcher.accessibilityFeaturesTestValue =
          const FakeAccessibilityFeatures(highContrast: true);
      addTearDown(
        tester.platformDispatcher.clearAccessibilityFeaturesTestValue,
      );
      await tester.pump();
      final contrast = backgroundOf('\uE8BB');
      expect(contrast, isNot(pressed));
      expect(glyphOf('\uE8BB'), isNot(contrast));
    },
    variant: TargetPlatformVariant.only(TargetPlatform.windows),
  );

  testWidgets(
    "a button's name shows under it once the pointer rests there, and goes "
    'when it leaves',
    (tester) async {
      final window = await _show(tester);
      await window.says({'hovered': 'maximize', 'maximized': true});
      await tester.pump(const Duration(milliseconds: 200));
      expect(find.text('Restore Down'), findsNothing);
      await tester.pump(const Duration(milliseconds: 400));
      expect(find.text('Restore Down'), findsOneWidget);
      await window.says({'maximized': true});
      await tester.pump();
      expect(find.text('Restore Down'), findsNothing);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.windows),
  );

  testWidgets(
    "a right-click on the band opens Windows' window menu where it was, in "
    "the window's pixels",
    (tester) async {
      final window = await _show(
        tester,
        band: const WindowDrag(
          child: SizedBox(height: 44, width: double.infinity),
        ),
      );
      await tester.tapAt(
        const Offset(300, 20),
        buttons: kSecondaryMouseButton,
        kind: PointerDeviceKind.mouse,
      );
      await tester.pump();
      expect(
        [
          for (final call in window.calls)
            if (call.method == 'systemMenu') call.arguments,
        ],
        [
          [600.0, 40.0],
        ],
      );
    },
    variant: TargetPlatformVariant.only(TargetPlatform.windows),
  );

  testWidgets("a screen reader's press reaches the window", (tester) async {
    final semantics = tester.ensureSemantics();
    final window = await _show(tester);
    for (final label in ['Minimize', 'Maximize', 'Close']) {
      tester.semantics.tap(find.semantics.byLabel(label));
    }
    await tester.pump();
    expect(
      [
        for (final call in window.calls)
          if (call.method != 'titleBar' && call.method != 'buttons')
            call.method,
      ],
      ['minimize', 'zoom', 'close'],
    );
    semantics.dispose();
  }, variant: TargetPlatformVariant.only(TargetPlatform.windows));

  testWidgets(
    'a band under them keeps clear of them by as much as they cover',
    (tester) async {
      final cleared = <double>[];
      await _show(
        tester,
        band: SizedBox(
          height: 44,
          child: CaptionClearance(
            builder: (context, right) {
              cleared.add(right);
              return const SizedBox.expand();
            },
          ),
        ),
      );
      await tester.pump();
      expect(cleared.last, 138);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.windows),
  );

  testWidgets("with Windows' own title bar, nothing is drawn or told", (
    tester,
  ) async {
    final window = await _show(tester, titleBar: 'system');
    expect(find.text('\uE8BB'), findsNothing);
    expect(window.placed, isEmpty);
  }, variant: TargetPlatformVariant.only(TargetPlatform.windows));

  testWidgets('elsewhere than Windows the window is never asked', (
    tester,
  ) async {
    final window = await _show(tester);
    expect(window.calls, isEmpty);
    expect(find.text('\uE8BB'), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));
}
