// Copying what an agent set apart as code, in one tap: the corner button
// on a code block or a request's command, and what copying shows (the
// check, "Copied" and, on an iPhone, the tap you feel), shared with a tap
// on inline code.
import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart' show PointerDeviceKind;
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'controls.dart' show ExtensionGlyph, HoverCard;
import 'identity.dart';
import 'mobile/device.dart';
import 'mobile/haptics.dart';
import 'mobile/metrics.dart';
import 'selection.dart' show Unselectable;

/// How long the check and "Copied" show after a copy.
const copiedFor = Duration(milliseconds: 1500);

/// Puts [text] on the clipboard as it is: the iPhone's success tap, as
/// Copy message gives, and "Copied" said to VoiceOver or TalkBack.
Future<void> copyCode(BuildContext context, String text) async {
  final view = View.maybeOf(context);
  await Clipboard.setData(ClipboardData(text: text));
  unawaited(Haptics.success());
  if (view != null) {
    unawaited(
      SemanticsService.sendAnnouncement(view, 'Copied', TextDirection.ltr),
    );
  }
}

/// Whether the system shows its own confirmation of a copy (Android 13
/// and later), so the app shows the check alone, without [CopiedCapsule].
bool get systemConfirmsCopy {
  if (defaultTargetPlatform != TargetPlatform.android) return false;
  final major = int.tryParse(deviceCapabilities.osVersion.split('.').first);
  return major != null && major >= 13;
}

/// A smaller shadow than a menu's, for a capsule a line tall.
const _capsuleShadow = [
  BoxShadow(color: Color(0x33000000), blurRadius: 12, offset: Offset(0, 4)),
];

/// "Copied", in a small floating capsule on one line.
class CopiedCapsule extends StatelessWidget {
  const CopiedCapsule({super.key});

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return IgnorePointer(
      child: ExcludeSemantics(
        child: Unselectable(
          child: Container(
            padding: const EdgeInsets.symmetric(
              horizontal: Space.s,
              vertical: 2,
            ),
            decoration: BoxDecoration(
              color: palette.sidebar,
              borderRadius: BorderRadius.circular(Radii.control),
              border: Border.all(color: palette.hairline),
              boxShadow: _capsuleShadow,
            ),
            // Growing with the text up to twice, so it covers no more of the
            // code than it must.
            child: Text(
              'Copied',
              textScaler: MediaQuery.textScalerOf(context)
                  .clamp(maxScaleFactor: 2),
              maxLines: 1,
              softWrap: false,
              style: TypeScale.of(context).caption
                  .copyWith(color: palette.textMuted),
            ),
          ),
        ),
      ),
    );
  }
}

/// The clear column a code block keeps on its right for [CopyCorner]'s
/// button, so code never runs under it: on touch the button's whole
/// target, so a tap at a line's end selects rather than copies; with a
/// pointer the button and its inset, kept while the button is hidden, so
/// nothing moves when it shows.
double copyGutter(BuildContext context) =>
    touchFirst(context) ? Metrics.of(context).target : 28 + _inset;

const _inset = 4.0;

/// [child], a code block, with a copy button in its top-right corner
/// (centred on a block too short for its corner), copying [text] exactly.
/// On touch it always shows; with a pointer, while the pointer is over the
/// block or the button has focus, or [always] (a request, which asks you
/// to use it). Copied, the glyph is a check and "Copied" shows to its left
/// for [copiedFor]. With [mask], code that scrolls sideways is cut at the
/// gutter.
class CopyCorner extends StatefulWidget {
  const CopyCorner({
    super.key,
    required this.text,
    required this.child,
    this.label = 'Copy code',
    this.always = false,
    this.mask = false,
    this.oneLine,
  });

  final String text;
  final Widget child;

  /// Whether the block shows one line, the button in the middle of its
  /// height; null where only its height can tell (wrapped lines).
  final bool? oneLine;

  /// What VoiceOver and TalkBack call it.
  final String label;
  final bool always;
  final bool mask;

  @override
  State<CopyCorner> createState() => _CopyCornerState();
}

class _CopyCornerState extends State<CopyCorner> {
  /// Whether a block [height] tall shows one line ([CopyCorner.oneLine]):
  /// one no taller than its button with a little room.
  bool _oneLine(double height, double target, double inset) =>
      widget.oneLine ?? height < target + 2 * inset + Space.s;

  var _hovered = false;
  var _focused = false;
  Timer? _copied;

  @override
  void dispose() {
    _copied?.cancel();
    super.dispose();
  }

  Future<void> _copy() async {
    await copyCode(context, widget.text);
    if (!mounted) return;
    _copied?.cancel();
    setState(
      () => _copied = Timer(copiedFor, () {
        if (mounted) setState(() => _copied = null);
      }),
    );
  }

  @override
  Widget build(BuildContext context) {
    final touch = touchFirst(context);
    final copied = _copied != null;
    final shown = touch || widget.always || _hovered || _focused || copied;
    final target = touch ? Metrics.of(context).target : 28.0;
    final inset = touch ? 0.0 : _inset;
    final gutter = copyGutter(context);
    final button = _CopyButton(
      label: widget.label,
      copied: copied,
      onTap: _copy,
      onFocus: (focused) => setState(() => _focused = focused),
    );
    return MouseRegion(
      onEnter: (_) => setState(() => _hovered = true),
      onExit: (_) => setState(() => _hovered = false),
      child: Stack(
        // The block as wide as it's given, whatever its code's width.
        fit: StackFit.passthrough,
        children: [
          // Code that scrolls sideways is cut at the gutter, still taking
          // drags across it.
          widget.mask ? _CutAt(end: gutter, child: widget.child) : widget.child,
          Positioned(
            top: 0,
            bottom: 0,
            right: 0,
            width: gutter,
            // Taps on it reach the button, and drags the block beneath
            // too, so a drag that starts on the button still scrolls.
            child: _PassThrough(
              child: SizedBox.expand(
                child: LayoutBuilder(
                  builder: (context, box) {
                    // A block of a line, in the middle of its height.
                    final line = _oneLine(box.maxHeight, target, inset);
                    return Align(
                      alignment: line
                          ? Alignment.centerRight
                          : Alignment.topRight,
                      child: Padding(
                        padding: EdgeInsets.only(
                          top: line ? 0 : inset,
                          right: inset,
                        ),
                        child: AnimatedOpacity(
                          opacity: shown ? 1 : 0,
                          duration: Motion.fast,
                          // Hidden from sight, never from VoiceOver.
                          alwaysIncludeSemantics: true,
                          child: button,
                        ),
                      ),
                    );
                  },
                ),
              ),
            ),
          ),
          if (copied && !systemConfirmsCopy)
            Positioned.fill(
              child: LayoutBuilder(
                builder: (context, box) {
                  final line = _oneLine(box.maxHeight, target, inset);
                  return Align(
                    alignment: line
                        ? Alignment.centerRight
                        : Alignment.topRight,
                    child: Padding(
                      padding: EdgeInsets.only(
                        top: line ? 0 : inset,
                        right: gutter,
                      ),
                      // Level with the button.
                      child: SizedBox(
                        height: target,
                        child: const Center(
                          widthFactor: 1,
                          child: CopiedCapsule(),
                        ),
                      ),
                    ),
                  );
                },
              ),
            ),
        ],
      ),
    );
  }
}

/// The corner's glyph button: 28pt to see, a finger's target on touch
/// (44pt, 48dp on Android); Tab reaches it, and Space or Return copies.
/// To a pointer its tip says "Copy".
class _CopyButton extends StatefulWidget {
  const _CopyButton({
    required this.label,
    required this.copied,
    required this.onTap,
    required this.onFocus,
  });

  final String label;
  final bool copied;
  final VoidCallback onTap;
  final ValueChanged<bool> onFocus;

  @override
  State<_CopyButton> createState() => _CopyButtonState();
}

class _CopyButtonState extends State<_CopyButton> {
  var _hovered = false;
  var _focused = false;
  var _pressed = false;

  /// The pointer clicked it: its tip stays away until the pointer leaves,
  /// so "Copy" never shows over "Copied".
  var _clicked = false;

  /// The button itself, kept as it is while its tip comes and goes.
  final _inner = GlobalKey();

  void _tap() {
    if (_hovered) setState(() => _clicked = true);
    widget.onTap();
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final touch = touchFirst(context);
    final lit = _hovered || _pressed || widget.copied;
    // On a phone or an iPad, the glyph grows with the text up to twice, as
    // their other glyphs do. An iPad's lit square grows around it, inside
    // its target; a phone's stays as it is.
    final idiom = deviceCapabilities.idiom;
    final grow = idiom == Idiom.phone || idiom == Idiom.pad
        ? glyphGrowth(context, size: 14)
        : 1.0;
    final square = idiom == Idiom.pad ? math.max(28.0, 14 * grow + 8) : 28.0;
    Widget button = Semantics(
      container: true,
      button: true,
      label: widget.label,
      child: FocusableActionDetector(
        mouseCursor: SystemMouseCursors.click,
        onShowFocusHighlight: (value) {
          setState(() => _focused = value);
          widget.onFocus(value);
        },
        actions: {
          ActivateIntent: CallbackAction<ActivateIntent>(
            onInvoke: (_) {
              _tap();
              return null;
            },
          ),
        },
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: _tap,
          onTapDown: (details) => setState(
            () => _pressed = details.kind == PointerDeviceKind.touch,
          ),
          onTapUp: (_) => setState(() => _pressed = false),
          onTapCancel: () => setState(() => _pressed = false),
          child: SizedBox.square(
            dimension: touch ? Metrics.of(context).target : 28,
            child: Center(
              child: AnimatedContainer(
                duration: Motion.fast,
                width: square,
                height: square,
                alignment: Alignment.center,
                decoration: BoxDecoration(
                  color: _hovered || _pressed
                      ? palette.hover
                      : const Color(0x00000000),
                  borderRadius: BorderRadius.circular(Radii.control),
                  border: Border.all(
                    color: _focused ? palette.signal : const Color(0x00000000),
                  ),
                ),
                child: ExcludeSemantics(
                  child: ExtensionGlyph(
                    icon: widget.copied ? 'check' : 'copy',
                    name: 'Copy',
                    color: lit ? palette.text : palette.textMuted,
                    size: 14 * grow,
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
    // Any pointer lights it, an iPad's trackpad too.
    button = KeyedSubtree(
      key: _inner,
      child: MouseRegion(
        onEnter: (_) => setState(() => _hovered = true),
        onExit: (_) => setState(() {
          _hovered = false;
          _clicked = false;
        }),
        child: button,
      ),
    );
    // A pointer's tip, an iPad's trackpad too; a finger never shows it.
    if (!_clicked) {
      button = HoverCard(
        end: true,
        card: (context) => const Text('Copy'),
        child: button,
      );
    }
    return Unselectable(child: button);
  }
}

/// [child] painted only up to [end] from its right edge, though hit
/// anywhere.
class _CutAt extends SingleChildRenderObjectWidget {
  const _CutAt({required this.end, required super.child});

  final double end;

  @override
  RenderObject createRenderObject(BuildContext context) => _RenderCutAt(end);

  @override
  void updateRenderObject(BuildContext context, _RenderCutAt renderObject) =>
      renderObject.end = end;
}

class _RenderCutAt extends RenderProxyBox {
  _RenderCutAt(this._end);

  double _end;
  set end(double value) {
    if (value == _end) return;
    _end = value;
    markNeedsPaint();
  }

  final _clip = LayerHandle<ClipRectLayer>();

  @override
  void paint(PaintingContext context, Offset offset) {
    if (child == null) return;
    _clip.layer = context.pushClipRect(
      needsCompositing,
      offset,
      Rect.fromLTWH(0, 0, size.width - _end, size.height),
      super.paint,
      oldLayer: _clip.layer,
    );
  }

  @override
  void dispose() {
    _clip.layer = null;
    super.dispose();
  }
}

/// [child] hit as usual, but never stopping what's beneath it from being
/// hit too.
class _PassThrough extends SingleChildRenderObjectWidget {
  const _PassThrough({required super.child});

  @override
  RenderObject createRenderObject(BuildContext context) => _RenderPassThrough();
}

class _RenderPassThrough extends RenderProxyBox {
  @override
  bool hitTest(BoxHitTestResult result, {required Offset position}) {
    super.hitTest(result, position: position);
    return false;
  }
}
