// Dragging out of the window on an iPad: a long press lifts a link
// button ([LinkDrag]) as the system's own drag item, its web address, to
// drop into Split View or Slide Over (where Safari opens it), on another
// app, or anywhere a link goes; and a file's tile ([FileDrag]) as that
// file, fetched from the Claktory only once it's dropped somewhere, with
// the system's own progress and Cancel while it comes. The native side
// (app/ios/Runner/DragOut.swift) can't ask Flutter what's under a finger
// while a drag begins, so the window's draggable things tell it where
// they are as they move: their rects in the window's points, each only
// while it's the one a touch there would reach.
import 'dart:async';
import 'dart:io' show File, FileSystemException;

import 'package:clock/clock.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../backend.dart';
import '../mobile/device.dart';
import '../scope.dart';
import '../share_files.dart' show OriginalFetch, newShareFolder, shareName;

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
    return _DragRegion(url: url, label: label, child: child);
  }

  /// Only the web's addresses leave the app: what Safari opens.
  static bool _draggable(Uri url) =>
      (url.scheme == 'https' || url.scheme == 'http') && url.host.isNotEmpty;
}

/// [child], a file's tile, which on an iPad a long press also lifts out
/// as the file at [path] on the Claktory (on its computer [computerId],
/// empty for the Claktory's own), to drop on another app (Files, Mail) or
/// another window. Nothing's fetched until it's dropped. A tap still
/// reaches [child]. Elsewhere it's [child] alone.
class FileDrag extends StatelessWidget {
  const FileDrag({
    super.key,
    required this.path,
    this.computerId = '',
    required this.child,
  });

  final String path;
  final String computerId;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    if (!linkDragsOut || path.isEmpty) return child;
    return _DragRegion(
      label: shareName(path),
      file: (backend: AppScope.of(context), path: path, computerId: computerId),
      child: child,
    );
  }
}

/// A file a drag fetches from its Claktory.
typedef _DragFile = ({Backend backend, String path, String computerId});

class _DragRegion extends SingleChildRenderObjectWidget {
  const _DragRegion({
    this.url,
    this.file,
    required this.label,
    required super.child,
  });

  final Uri? url;
  final _DragFile? file;
  final String label;

  @override
  RenderObject createRenderObject(BuildContext context) =>
      _RenderDragRegion(url, file, label, View.of(context).viewId);

  @override
  void updateRenderObject(
    BuildContext context,
    _RenderDragRegion renderObject,
  ) => renderObject
    ..url = url
    ..file = file
    ..label = label;
}

class _RenderDragRegion extends RenderProxyBox {
  _RenderDragRegion(this.url, this.file, this.label, this.viewId);

  Uri? url;
  _DragFile? file;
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

/// One thing the native side may lift: where it is, in the window's
/// points, and what it is: a web address ([url]) or a file on the
/// Claktory ([path]), its pill saying [label].
@immutable
class LinkDragRegion {
  const LinkDragRegion(this.rect, this.label, {this.url, this.path});

  final Rect rect;
  final String label;
  final Uri? url;
  final String? path;

  Map<String, Object> toMap() => {
    'x': rect.left,
    'y': rect.top,
    'w': rect.width,
    'h': rect.height,
    'url': ?url?.toString(),
    'path': ?path,
    'label': label,
  };

  @override
  bool operator ==(Object other) =>
      other is LinkDragRegion &&
      other.rect == rect &&
      other.url == url &&
      other.path == path &&
      other.label == label;

  @override
  int get hashCode => Object.hash(rect, url, path, label);
}

/// The window's draggable links, told to the native side after each frame
/// they moved in, at most every [_every] while they keep moving (a scroll),
/// and once more when they stop.
class LinkDrags {
  LinkDrags._();

  static final instance = LinkDrags._();

  static const channel = MethodChannel('factory/drag');
  static const _every = Duration(milliseconds: 100);

  final _shown = <_RenderDragRegion>{};
  var _framed = false;

  /// The drops whose file the native side said to stop fetching.
  final _cancelled = <int>{};
  List<LinkDragRegion> _sent = const [];
  DateTime? _sentAt;
  Timer? _trailing;

  /// What was told last: the regions the native side lifts from.
  @visibleForTesting
  List<LinkDragRegion> get sent => _sent;

  /// Forgets what was told, between tests.
  @visibleForTesting
  void reset() {
    _cancelled.clear();
    _trailing?.cancel();
    _trailing = null;
    _sent = const [];
    _sentAt = null;
  }

  void _add(_RenderDragRegion region) {
    _shown.add(region);
    if (!_framed) {
      _framed = true;
      SchedulerBinding.instance.addPersistentFrameCallback((_) => _frame());
      channel.setMethodCallHandler(_handle);
    }
    SchedulerBinding.instance.scheduleFrame();
  }

  void _remove(_RenderDragRegion region) {
    _shown.remove(region);
    SchedulerBinding.instance.scheduleFrame();
  }

  Future<Object?> _handle(MethodCall call) async {
    final arguments = call.arguments;
    switch (call.method) {
      case 'fetchFile' when arguments is Map:
        return _fetch(arguments['ticket'] as int, arguments['path'] as String);
      case 'cancelFetch' when arguments is int:
        _cancelled.add(arguments);
        return null;
    }
    throw MissingPluginException();
  }

  /// The file at [path], dropped somewhere ([ticket]), fetched whole into
  /// a folder of its own, the native side told how much has come as it
  /// comes. Its path; the native side hands it on and deletes its folder.
  /// What's left of one cut short goes now, or at the next launch.
  Future<String> _fetch(int ticket, String path) async {
    final file = _shown
        .map((region) => region.file)
        .where((file) => file?.path == path)
        .firstOrNull;
    if (file == null) {
      throw PlatformException(
        code: 'gone',
        message: "That file isn't shown in Claktory any more.",
      );
    }
    final folder = newShareFolder();
    final fetch = OriginalFetch(
      path,
      File('${folder.path}/${shareName(path)}'),
      computerId: file.computerId,
    );
    var told = -1;
    var fetched = false;
    try {
      await fetch.run(
        file.backend,
        onChange: () {
          final size = fetch.size;
          if (size <= 0) return;
          final percent = fetch.received * 100 ~/ size;
          if (percent == told) return;
          told = percent;
          unawaited(
            channel
                .invokeMethod<void>('fetchProgress', {
                  'ticket': ticket,
                  'received': fetch.received,
                  'size': size,
                })
                .catchError((Object _) {}),
          );
        },
        cancelled: () => _cancelled.contains(ticket),
      );
      if (_cancelled.contains(ticket)) {
        throw PlatformException(code: 'cancelled');
      }
      fetched = true;
      return fetch.into.path;
    } on RequestFailure catch (failure) {
      throw PlatformException(code: 'failed', message: failure.message);
    } on FileSystemException catch (error) {
      throw PlatformException(
        code: 'failed',
        message: "Couldn't save it on this device: ${error.message}",
      );
    } finally {
      _cancelled.remove(ticket);
      if (!fetched) {
        unawaited(
          folder.delete(recursive: true).then((_) {}, onError: (Object _) {}),
        );
      }
    }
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
              LinkDragRegion(
                rect,
                region.label,
                url: region.url,
                path: region.file?.path,
              ),
    ];
  }

  static Rect? _rect(RenderBox box) {
    final origin = box.localToGlobal(Offset.zero);
    final rect = origin & box.size;
    return rect.isFinite && !rect.isEmpty ? rect : null;
  }

  static bool _reached(
    WidgetsBinding binding,
    _RenderDragRegion region,
    Offset point,
  ) {
    final result = HitTestResult();
    binding.hitTestInView(result, point, region.viewId);
    return result.path.any((entry) => identical(entry.target, region));
  }
}
