import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'identity.dart';

/// The title bar drawn into the window on Windows (an experiment, with
/// CLAKTORY_TITLE_BAR=integrated; app/windows/README.md, "Title bar"):
/// Windows' own title bar goes, the band reaches the window's top, and the
/// app draws Minimize, Maximize and Close at its right. The window answers
/// Windows for them as for its own, so Snap Layouts opens from Maximize, and
/// says which one the pointer is over or pressing, to draw it so.
const _channel = MethodChannel('factory/window/caption');

/// One of the caption buttons, as the window names it.
enum CaptionButton { minimize, maximize, close }

/// What the caption buttons show, as the window last said.
@immutable
class CaptionState {
  const CaptionState({
    this.hovered,
    this.pressed,
    this.maximized = false,
    this.active = true,
  });

  static const idle = CaptionState();

  final CaptionButton? hovered;
  final CaptionButton? pressed;

  /// Maximize shows as Restore.
  final bool maximized;

  /// The window is the one in front; the glyphs dim while it isn't.
  final bool active;

  static CaptionButton? _button(Object? name) => switch (name) {
    'minimize' => CaptionButton.minimize,
    'maximize' => CaptionButton.maximize,
    'close' => CaptionButton.close,
    _ => null,
  };

  static CaptionState fromChannel(Object? arguments) {
    if (arguments is! Map) return idle;
    return CaptionState(
      hovered: _button(arguments['hovered']),
      pressed: _button(arguments['pressed']),
      maximized: arguments['maximized'] == true,
      active: arguments['active'] != false,
    );
  }

  @override
  bool operator ==(Object other) =>
      other is CaptionState &&
      other.hovered == hovered &&
      other.pressed == pressed &&
      other.maximized == maximized &&
      other.active == active;

  @override
  int get hashCode => Object.hash(hovered, pressed, maximized, active);
}

/// Whether this window draws its own caption buttons: asked of the window
/// once, by the first [CaptionButtons] built; false until it answers, and
/// anywhere but Windows.
final ValueNotifier<bool> drawsCaptionButtons = ValueNotifier(false);

final ValueNotifier<CaptionState> _state = ValueNotifier(CaptionState.idle);

/// Where the caption buttons are, in the view's logical pixels, once laid
/// out; for what goes beside them ([CaptionClearance]).
final ValueNotifier<Rect?> _placed = ValueNotifier(null);

Future<void>? _asked;

Future<void> _ask() => _asked ??= () async {
  if (defaultTargetPlatform != TargetPlatform.windows) return;
  _channel.setMethodCallHandler((call) async {
    if (call.method == 'caption') {
      _state.value = CaptionState.fromChannel(call.arguments);
    }
  });
  try {
    final answer = await _channel.invokeMethod<String>('titleBar');
    drawsCaptionButtons.value = answer == 'integrated';
  } on MissingPluginException {
    // An older runner: Windows' own title bar.
  } on PlatformException {
    // Likewise.
  }
}();

/// Forgets what the window said, for a test that starts another.
@visibleForTesting
void forgetCaptionWindow() {
  _asked = null;
  drawsCaptionButtons.value = false;
  _state.value = CaptionState.idle;
  _placed.value = null;
}

/// Opens Windows' window menu (Restore, Move, Size, Minimize, Maximize,
/// Close) at [globalPosition], as a right-click on its title bar does:
/// for the band's right-click, where the window draws its title bar in.
void showSystemMenu(BuildContext context, Offset globalPosition) {
  if (!drawsCaptionButtons.value) return;
  final ratio = View.of(context).devicePixelRatio;
  unawaited(
    _channel
        .invokeMethod<void>('systemMenu', [
          globalPosition.dx * ratio,
          globalPosition.dy * ratio,
        ])
        .catchError((Object _) {}),
  );
}

/// How long the pointer rests on a caption button before its name shows,
/// as Windows' own tooltips wait.
const _tipDelay = Duration(milliseconds: 500);

/// One caption button's width, as Windows 11 draws its own.
const captionButtonWidth = 46.0;

/// Minimize, Maximize (Restore while maximized) and Close, the band's
/// height, for the window's top right corner, over everything else, as
/// Windows' own are. Nothing unless the window draws them.
class CaptionButtons extends StatefulWidget {
  const CaptionButtons({super.key});

  @override
  State<CaptionButtons> createState() => _CaptionButtonsState();
}

class _CaptionButtonsState extends State<CaptionButtons> {
  final _keys = {
    for (final button in CaptionButton.values) button: GlobalKey(),
  };

  /// What the window was last told, so it's told only of a change.
  List<List<double>>? _told;

  /// The button whose name shows under it, once the pointer has rested on
  /// it; Windows shows its own buttons' names so.
  CaptionButton? _tip;
  Timer? _tipTimer;

  @override
  void initState() {
    super.initState();
    unawaited(_ask());
    _state.addListener(_hoverChanged);
  }

  @override
  void dispose() {
    _state.removeListener(_hoverChanged);
    _tipTimer?.cancel();
    if (_told != null) _tell(null);
    _placed.value = null;
    super.dispose();
  }

  void _hoverChanged() {
    final hovered = _state.value.pressed == null ? _state.value.hovered : null;
    if (hovered == _tip && hovered != null) return;
    _tipTimer?.cancel();
    if (_tip != null) setState(() => _tip = null);
    if (hovered == null) return;
    _tipTimer = Timer(_tipDelay, () {
      if (mounted && _state.value.hovered == hovered) {
        setState(() => _tip = hovered);
      }
    });
  }

  void _tell(Map<String, List<double>>? where) => unawaited(
    _channel.invokeMethod<void>('buttons', where).catchError((Object _) {}),
  );

  /// After each frame: where the buttons are in the view's physical pixels,
  /// told to the window when that changed, so it answers for them there.
  void _place(Duration _) {
    if (!mounted) return;
    final ratio = View.of(context).devicePixelRatio;
    final rects = <List<double>>[];
    Rect? all;
    for (final button in CaptionButton.values) {
      final box = _keys[button]!.currentContext?.findRenderObject();
      if (box is! RenderBox || !box.hasSize) return;
      final rect = MatrixUtils.transformRect(
        box.getTransformTo(null),
        Offset.zero & box.size,
      );
      all = all?.expandToInclude(rect) ?? rect;
      rects.add([
        rect.left * ratio,
        rect.top * ratio,
        rect.right * ratio,
        rect.bottom * ratio,
      ]);
    }
    _placed.value = all;
    if (listEquals(
      rects.expand((each) => each).toList(),
      _told?.expand((each) => each).toList(),
    )) {
      return;
    }
    _told = rects;
    _tell({
      for (final (index, button) in CaptionButton.values.indexed)
        button.name: rects[index],
    });
  }

  @override
  Widget build(BuildContext context) => ValueListenableBuilder(
    valueListenable: drawsCaptionButtons,
    builder: (context, draws, _) {
      if (!draws) return const SizedBox.shrink();
      // Built again whenever the window's size or scale changes, so the
      // window is told where they went.
      MediaQuery.sizeOf(context);
      MediaQuery.devicePixelRatioOf(context);
      WidgetsBinding.instance.addPostFrameCallback(_place);
      return ValueListenableBuilder(
        valueListenable: _state,
        builder: (context, state, _) => Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.end,
          children: [
            Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                for (final button in CaptionButton.values)
                  _Button(key: _keys[button], button: button, state: state),
              ],
            ),
            if (_tip case final tip?)
              IgnorePointer(
                child: ExcludeSemantics(
                  child: _Tip(label: _Button.tipOf(tip, state)),
                ),
              ),
          ],
        ),
      );
    },
  );
}

class _Button extends StatelessWidget {
  const _Button({super.key, required this.button, required this.state});

  final CaptionButton button;
  final CaptionState state;

  // Segoe Fluent Icons' caption glyphs (Segoe MDL2 Assets' on Windows 10).
  static const _minimize = '\uE921';
  static const _maximize = '\uE922';
  static const _restore = '\uE923';
  static const _close = '\uE8BB';

  // Close's red, as Windows draws it under the pointer, and a little
  // darker pressed.
  static const _closeRed = Color(0xFFC42B1C);
  static const _closeRedPressed = Color(0xFFA9251A);

  static String labelOf(CaptionButton button, CaptionState state) =>
      switch (button) {
        CaptionButton.minimize => 'Minimize',
        CaptionButton.maximize => state.maximized ? 'Restore' : 'Maximize',
        CaptionButton.close => 'Close',
      };

  /// Windows' own tooltip words, which name Restore "Restore Down".
  static String tipOf(CaptionButton button, CaptionState state) =>
      button == CaptionButton.maximize && state.maximized
      ? 'Restore Down'
      : labelOf(button, state);

  String get _label => labelOf(button, state);

  String get _glyph => switch (button) {
    CaptionButton.minimize => _minimize,
    CaptionButton.maximize => state.maximized ? _restore : _maximize,
    CaptionButton.close => _close,
  };

  /// Pressed another way than the pointer, which the window takes itself:
  /// a screen reader's or the keyboard's.
  void _press() => unawaited(
    switch (button) {
      CaptionButton.minimize => _channel.invokeMethod<void>('minimize'),
      CaptionButton.maximize => const MethodChannel(
        'factory/window',
      ).invokeMethod<void>('zoom'),
      CaptionButton.close => _channel.invokeMethod<void>('close'),
    }.catchError((Object _) {}),
  );

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final hovered = state.hovered == button;
    final pressed = state.pressed == button;
    final close = button == CaptionButton.close;
    // In high contrast, the theme's own text and canvas, inverted, rather
    // than a tint or Close's red.
    final contrast = MediaQuery.highContrastOf(context);
    final Color? background;
    final Color glyph;
    if (contrast && (hovered || pressed)) {
      background = palette.text;
      glyph = palette.canvas;
    } else if (close && (hovered || pressed)) {
      background = pressed ? _closeRedPressed : _closeRed;
      glyph = const Color(0xFFFFFFFF);
    } else {
      background = pressed
          ? palette.selected
          : hovered
          ? palette.hover
          : null;
      glyph = state.active || hovered || pressed
          ? palette.text
          : palette.textFaint;
    }
    return Semantics(
      button: true,
      label: _label,
      onTap: _press,
      excludeSemantics: true,
      child: Container(
        width: captionButtonWidth,
        height: titleBarHeight,
        alignment: Alignment.center,
        color: background,
        child: Text(
          _glyph,
          style: TextStyle(
            fontFamily: 'Segoe Fluent Icons',
            fontFamilyFallback: const ['Segoe MDL2 Assets'],
            fontSize: 10,
            color: glyph,
          ),
        ),
      ),
    );
  }
}

/// A band that reaches under the caption buttons (the band at the window's
/// right, whichever that is): [builder] gets how much of its right side
/// they cover, in its own logical pixels, to keep what's in it clear of
/// them while its color still runs under them. Zero elsewhere, and
/// anywhere the window doesn't draw them.
class CaptionClearance extends StatefulWidget {
  const CaptionClearance({super.key, required this.builder});

  final Widget Function(BuildContext context, double right) builder;

  @override
  State<CaptionClearance> createState() => _CaptionClearanceState();
}

class _CaptionClearanceState extends State<CaptionClearance> {
  double _right = 0;

  @override
  void initState() {
    super.initState();
    _placed.addListener(_later);
  }

  @override
  void dispose() {
    _placed.removeListener(_later);
    super.dispose();
  }

  void _later() {
    WidgetsBinding.instance
      ..addPostFrameCallback(_measure)
      ..ensureVisualUpdate();
  }

  void _measure(Duration _) {
    if (!mounted) return;
    final buttons = _placed.value;
    final box = context.findRenderObject();
    var right = 0.0;
    if (buttons != null && box is RenderBox && box.hasSize) {
      final rect = MatrixUtils.transformRect(
        box.getTransformTo(null),
        Offset.zero & box.size,
      );
      final scale = box.size.width > 0 ? rect.width / box.size.width : 1.0;
      if (rect.top < buttons.bottom &&
          rect.bottom > buttons.top &&
          rect.right > buttons.left &&
          rect.left < buttons.right) {
        right = (rect.right - buttons.left) / scale;
      }
    }
    if ((right - _right).abs() > 0.5) setState(() => _right = right);
  }

  @override
  Widget build(BuildContext context) {
    if (_placed.value != null) _later();
    return widget.builder(context, _right);
  }
}

/// What a band at the window's top holds ([child], inside the band's own
/// padding), kept clear of the caption buttons: moved in from the right by
/// as much as they cover of it and a gap as wide as the band's own end
/// padding ([gap]), while the band's color runs on under them. As it is
/// anywhere the window doesn't draw them.
class CaptionGap extends StatelessWidget {
  const CaptionGap({super.key, this.gap = Space.m, required this.child});

  final double gap;
  final Widget child;

  @override
  Widget build(BuildContext context) => CaptionClearance(
    builder: (context, right) => Padding(
      padding: EdgeInsets.only(right: right > 0 ? right + gap : 0),
      child: child,
    ),
  );
}

/// A caption button's name under it, as Windows' own tooltip shows it.
class _Tip extends StatelessWidget {
  const _Tip({required this.label});

  final String label;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Container(
      margin: const EdgeInsets.only(top: Space.xs, right: Space.xs),
      padding: const EdgeInsets.symmetric(
        horizontal: Space.s,
        vertical: Space.xs,
      ),
      decoration: BoxDecoration(
        color: palette.sidebar,
        borderRadius: BorderRadius.circular(Radii.control),
        border: Border.all(color: palette.hairline),
        boxShadow: floatingShadow,
      ),
      child: Text(
        label,
        style: TextStyles.caption.copyWith(color: palette.text),
      ),
    );
  }
}
