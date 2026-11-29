import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/widgets.dart';

import '../controls.dart';
import '../identity.dart';
import '../scope.dart';
import '../sidebar.dart' show sidebarMove, undoSidebarMove;
import 'drawer.dart' show largeText;
import 'haptics.dart';
import 'metrics.dart';
import 'navigation.dart';

/// A move made in the drawer offers Undo on the moved row for a few
/// seconds ([sidebarMove]). If the drawer closes before they're up, the
/// Undo comes to the foot of the screen for the rest of them, rather than
/// going with the drawer; the drawer out again, it's back on the row only.
/// A swipe down puts the bar away early, the move still undoable on its
/// row.
class PhoneMoveUndo extends StatefulWidget {
  const PhoneMoveUndo({super.key});

  @override
  State<PhoneMoveUndo> createState() => _PhoneMoveUndoState();
}

class _PhoneMoveUndoState extends State<PhoneMoveUndo> {
  Timer? _ends;

  /// The move whose bar was swiped away: it stays undoable on its row.
  String? _dismissed;

  @override
  void initState() {
    super.initState();
    sidebarMove.addListener(_changed);
    _changed();
  }

  void _changed() {
    _ends?.cancel();
    _ends = null;
    final move = sidebarMove.value;
    if (move != null && move.live) {
      _ends = Timer(move.until.difference(DateTime.now()), () {
        _ends = null;
        if (mounted) setState(() {});
      });
    }
    if (mounted) setState(() {});
  }

  @override
  void dispose() {
    sidebarMove.removeListener(_changed);
    _ends?.cancel();
    super.dispose();
  }

  void _undo() {
    unawaited(Haptics.selection());
    undoSidebarMove(context);
  }

  @override
  Widget build(BuildContext context) {
    final move = sidebarMove.value;
    final routes = PhoneRoutes.of(context);
    final shown =
        move != null &&
        _ends != null &&
        move.token != _dismissed &&
        move.backend == AppScope.of(context) &&
        routes != null &&
        !routes.drawerOpen;
    return PhoneFootBar(
      onPutAway: () => setState(() => _dismissed = sidebarMove.value?.token),
      child: shown
          ? UndoBar(title: move.name, says: move.says, onUndo: _undo)
          : null,
    );
  }
}

/// A bar at the foot of a phone's screen, over what's there, clear of the
/// home indicator and the keyboard: it slides in when given a [child] and
/// away, as it was, when it's taken. A swipe down, or VoiceOver's dismiss,
/// puts it away early ([onPutAway]).
class PhoneFootBar extends StatefulWidget {
  const PhoneFootBar({super.key, required this.child, required this.onPutAway});

  /// What it shows; null for nothing.
  final Widget? child;
  final VoidCallback onPutAway;

  @override
  State<PhoneFootBar> createState() => _PhoneFootBarState();
}

class _PhoneFootBarState extends State<PhoneFootBar> {
  /// The last bar shown, kept while it slides away.
  Widget? _last;

  /// How far a finger has pulled the bar down.
  var _pulled = 0.0;

  static const _dismissAt = 24.0;

  void _putAway() {
    setState(() => _pulled = 0);
    widget.onPutAway();
  }

  void _pullEnd(DragEndDetails details) {
    if (_pulled > _dismissAt || (details.primaryVelocity ?? 0) > 300) {
      _putAway();
    } else {
      setState(() => _pulled = 0);
    }
  }

  @override
  Widget build(BuildContext context) {
    final child = widget.child;
    final shown = child != null;
    if (shown) _last = child;
    final last = _last;
    if (last == null) return const SizedBox.shrink();
    final still = MediaQuery.disableAnimationsOf(context);
    // The screen's own edges and keyboard: what's around it may have taken
    // them out for its own bars.
    final view = View.of(context);
    final padding = EdgeInsets.fromViewPadding(
      view.viewPadding,
      view.devicePixelRatio,
    );
    final keyboard = view.viewInsets.bottom / view.devicePixelRatio;
    return Padding(
      padding: EdgeInsets.only(
        left: padding.left + Space.s,
        right: padding.right + Space.s,
        bottom: math.max(keyboard, padding.bottom) + Space.s,
      ),
      child: Align(
        alignment: Alignment.bottomCenter,
        child: IgnorePointer(
          ignoring: !shown,
          child: ExcludeSemantics(
            excluding: !shown,
            child: AnimatedSlide(
              offset: shown ? Offset.zero : const Offset(0, 0.5),
              duration: still ? Duration.zero : Motion.base,
              curve: Curves.easeOutCubic,
              child: AnimatedOpacity(
                opacity: shown ? 1 : 0,
                duration: still ? Duration.zero : Motion.base,
                curve: Curves.easeOut,
                onEnd: () {
                  if (widget.child == null && mounted) {
                    setState(() => _last = null);
                  }
                },
                child: GestureDetector(
                  onVerticalDragUpdate: (details) => setState(
                    () => _pulled = math.max(
                      0,
                      _pulled + (details.primaryDelta ?? 0),
                    ),
                  ),
                  onVerticalDragEnd: _pullEnd,
                  onVerticalDragCancel: () => setState(() => _pulled = 0),
                  child: Transform.translate(
                    offset: Offset(0, _pulled),
                    child: Semantics(onDismiss: _putAway, child: last),
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// [title] over what happened ([says]), and Undo at the end, a finger's
/// width, unless there's nothing to undo ([onUndo] null). At the largest
/// text sizes Undo takes a line of its own under the words, which wrap
/// whole rather than being cut beside it.
class UndoBar extends StatelessWidget {
  const UndoBar({
    super.key,
    required this.title,
    required this.says,
    required this.onUndo,
    this.hint,
  });

  final String title;
  final String says;
  final VoidCallback? onUndo;

  /// Said after the words by VoiceOver ("You can undo this for a few
  /// seconds.").
  final String? hint;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final target = Metrics.of(context).target;
    final stacked = largeText(context);
    final onUndo = this.onUndo;
    final words = Padding(
      padding: EdgeInsets.only(
        top: Space.s,
        bottom: stacked && onUndo != null ? 0 : Space.s,
        right: onUndo == null ? Space.m : 0,
      ),
      child: Semantics(
        hint: hint,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              title,
              maxLines: stacked ? null : 1,
              overflow: stacked ? null : TextOverflow.ellipsis,
              style: PhoneType.label.copyWith(color: palette.text),
            ),
            if (says.isNotEmpty)
              Text(
                says,
                maxLines: stacked ? null : 2,
                overflow: stacked ? null : TextOverflow.ellipsis,
                style: PhoneType.caption.copyWith(color: palette.textMuted),
              ),
          ],
        ),
      ),
    );
    final undo = onUndo == null
        ? null
        : Semantics(
            button: true,
            label: 'Undo',
            excludeSemantics: true,
            onTap: onUndo,
            child: Pressable(
              onTap: onUndo,
              builder: (context, pressed) => ConstrainedBox(
                constraints: BoxConstraints(
                  minWidth: target,
                  minHeight: target,
                ),
                child: Padding(
                  padding: const EdgeInsets.symmetric(horizontal: Space.m),
                  child: Center(
                    widthFactor: 1,
                    heightFactor: 1,
                    child: Text(
                      'Undo',
                      style: PhoneType.label.copyWith(
                        color: pressed ? palette.textMuted : palette.text,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                  ),
                ),
              ),
            ),
          );
    // A moment's bar over what's there: at the largest sizes it grows only
    // so far, so the screen under it keeps most of its room.
    return MediaQuery.withClampedTextScaling(
      maxScaleFactor: 2,
      child: Semantics(
        container: true,
        liveRegion: true,
        child: Container(
          constraints: BoxConstraints(minHeight: target + Space.s),
          padding: const EdgeInsets.only(left: Space.m),
          decoration: BoxDecoration(
            color: palette.sidebar,
            borderRadius: BorderRadius.circular(Radii.floating),
            border: Border.all(color: palette.hairline),
            boxShadow: floatingShadow,
          ),
          child: undo == null
              ? Align(alignment: AlignmentDirectional.centerStart, child: words)
              : stacked
              ? Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Padding(
                      padding: const EdgeInsets.only(right: Space.m),
                      child: words,
                    ),
                    Align(
                      alignment: AlignmentDirectional.centerEnd,
                      child: undo,
                    ),
                  ],
                )
              : Row(
                  children: [
                    Expanded(child: words),
                    undo,
                  ],
                ),
        ),
      ),
    );
  }
}
