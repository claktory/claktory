// Dragging a link out of the window on an iPad: a long press lifts a link
// button ([LinkDrag]) as the system's own drag item, its web address, to
// drop into Split View or Slide Over (where Safari opens it), on another
// app, or anywhere a link goes. The native side (app/ios/Runner/
// DragOut.swift) can't ask Flutter what's under a finger while a drag
// begins, so the window's draggable links tell it where they are as they
// move: their rects in the window's points, each only while it's the one
// a touch there would reach.
import 'dart:async';

import 'package:clock/clock.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../mobile/device.dart';

/// Whether links can be dragged out of this window: an iPad's, not the
/// iPad app on a Mac.
bool get linkDragsOut =>
    defaultTargetPlatform == TargetPlatform.iOS &&
    deviceCapabilities.idiom == Idiom.pad &&
    !deviceCapabilities.iosAppOnMac;

/// [child], a button that opens [url], which on an iPad a long press also
/// lifts out as that link, its pill saying [label]. A tap still reaches
/// [child]. Elsewhere it's [child] alone.
class LinkDrag extends StatelessWidget {
  const LinkDrag({
    super.key,
    required this.url,
    required this.label,
    required this.child,
  });

  final Uri url;
  final String label;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    if (!linkDragsOut || !_draggable(url)) return child;
    return _LinkRegion(url: url, label: label, child: child);
  }

  /// Only the web's addresses leave the app: what Safari opens.
  static bool _draggable(Uri url) =>
      (url.scheme == 'https' || url.scheme == 'http') && url.host.isNotEmpty;
}

class _LinkRegion extends SingleChildRenderObjectWidget {
  const _LinkRegion({
    required this.url,
    required this.label,
    required super.child,
  });

  final Uri url;
  final String label;

  @override
  RenderObject createRenderObject(BuildContext context) =>
      _RenderLinkRegion(url, label, View.of(context).viewId);

  @override
  void updateRenderObject(
    BuildContext context,
    _RenderLinkRegion renderObject,
  ) => renderObject
    ..url = url
    ..label = label;
}

class _RenderLinkRegion extends RenderProxyBox {
  _RenderLinkRegion(this.url, this.label, this.viewId);

  Uri url;
  String label;
  final int viewId;

  @override
  void attach(PipelineOwner owner) {
    super.attach(owner);
    LinkDrags.instance._add(this);
  }

  @override
  void detach() {
    LinkDrags.instance._remove(this);
    super.detach();
  }
}

/// One link the native side may lift: where it is, in the window's points.
@immutable
class LinkDragRegion {
  const LinkDragRegion(this.rect, this.url, this.label);

  final Rect rect;
  final Uri url;
  final String label;

  Map<String, Object> toMap() => {
    'x': rect.left,
    'y': rect.top,
    'w': rect.width,
    'h': rect.height,
    'url': url.toString(),
    'label': label,
  };

  @override
  bool operator ==(Object other) =>
      other is LinkDragRegion &&
      other.rect == rect &&
      other.url == url &&
      other.label == label;

  @override
  int get hashCode => Object.hash(rect, url, label);
}

/// The window's draggable links, told to the native side after each frame
/// they moved in, at most every [_every] while they keep moving (a scroll),
/// and once more when they stop.
class LinkDrags {
  LinkDrags._();

  static final instance = LinkDrags._();

  static const channel = MethodChannel('factory/drag');
  static const _every = Duration(milliseconds: 100);

  final _shown = <_RenderLinkRegion>{};
  var _framed = false;
  List<LinkDragRegion> _sent = const [];
  DateTime? _sentAt;
  Timer? _trailing;

  /// What was told last: the regions the native side lifts from.
  @visibleForTesting
  List<LinkDragRegion> get sent => _sent;

  /// Forgets what was told, between tests.
  @visibleForTesting
  void reset() {
    _trailing?.cancel();
    _trailing = null;
    _sent = const [];
    _sentAt = null;
  }

  void _add(_RenderLinkRegion region) {
    _shown.add(region);
    if (!_framed) {
      _framed = true;
      SchedulerBinding.instance.addPersistentFrameCallback((_) => _frame());
    }
    SchedulerBinding.instance.scheduleFrame();
  }

  void _remove(_RenderLinkRegion region) {
    _shown.remove(region);
    SchedulerBinding.instance.scheduleFrame();
  }

  void _frame() {
    if (_shown.isEmpty && _sent.isEmpty) return;
    SchedulerBinding.instance.addPostFrameCallback((_) => _tell());
  }

  void _tell({bool late = false}) {
    final now = _regions();
    if (listEquals(now, _sent)) return;
    final at = clock.now();
    final last = _sentAt;
    if (!late && last != null && at.difference(last) < _every) {
      _trailing ??= Timer(_every - at.difference(last), () {
        _trailing = null;
        _tell(late: true);
      });
      return;
    }
    _trailing?.cancel();
    _trailing = null;
    _sent = now;
    _sentAt = at;
    unawaited(
      channel
          .invokeMethod<void>('setLinks', [
            for (final region in now) region.toMap(),
          ])
          .catchError((Object _) {}),
    );
  }

  /// Each link laid out and reached by a touch at its middle: one covered
  /// (a popover over it), scrolled out of its view or offstage isn't.
  List<LinkDragRegion> _regions() {
    final binding = WidgetsBinding.instance;
    return [
      for (final region in _shown)
        if (region.attached && region.hasSize)
          if (_rect(region) case final rect?)
            if (_reached(binding, region, rect.center))
              LinkDragRegion(rect, region.url, region.label),
    ];
  }

  static Rect? _rect(RenderBox box) {
    final origin = box.localToGlobal(Offset.zero);
    final rect = origin & box.size;
    return rect.isFinite && !rect.isEmpty ? rect : null;
  }

  static bool _reached(
    WidgetsBinding binding,
    _RenderLinkRegion region,
    Offset point,
  ) {
    final result = HitTestResult();
    binding.hitTestInView(result, point, region.viewId);
    return result.path.any((entry) => identical(entry.target, region));
  }
}
