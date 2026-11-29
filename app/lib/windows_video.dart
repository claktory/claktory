// A video's pane on Windows, which has no player of Claktory's own yet: it
// says so, and a video on this PC's own Claktory opens in the person's
// default player (the runner's factory/device openVideo).
import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'controls.dart';
import 'explorer.dart' show showsInFinder;
import 'files_on.dart';
import 'identity.dart';
import 'pane_chrome.dart';
import 'scope.dart';
import 'viewers/registry.dart' show ViewerProblem;

const _device = MethodChannel('factory/device');

const windowsVideoText = "Claktory on Windows can't play videos yet.";

const openVideoLabel = 'Open in another app';

const openVideoFailedText = "Windows couldn't open this video.";

class WindowsVideoPane extends StatefulWidget {
  const WindowsVideoPane({super.key, required this.path});

  final String path;

  @override
  State<WindowsVideoPane> createState() => _WindowsVideoPaneState();
}

class _WindowsVideoPaneState extends State<WindowsVideoPane> {
  var _failed = false;

  Future<void> _open() async {
    var opened = false;
    try {
      opened =
          await _device.invokeMethod<bool>('openVideo', widget.path) ?? false;
    } on PlatformException {
      opened = false;
    } on MissingPluginException {
      opened = false;
    }
    if (mounted) setState(() => _failed = !opened);
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    // Only this PC's own files are on this PC to open or share: not
    // another computer's Claktory's, nor an agent's on another computer.
    final mine = FilesOn.of(context).isEmpty;
    final here = mine && showsInFinder(AppScope.of(context));
    return PaneScaffold(
      share: mine ? widget.path : null,
      body: ColoredBox(
        color: palette.canvas,
        child: Center(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              ViewerProblem(windowsVideoText, path: widget.path),
              if (here)
                Button(
                  label: openVideoLabel,
                  onPressed: () => unawaited(_open()),
                ),
              if (here && _failed) ...[
                const SizedBox(height: Space.s),
                Text(
                  openVideoFailedText,
                  textAlign: TextAlign.center,
                  style: TextStyles.caption.copyWith(color: palette.danger),
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }
}
