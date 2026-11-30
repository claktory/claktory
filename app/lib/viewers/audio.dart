import 'dart:async';
import 'dart:io';
import 'dart:math' as math;

import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../annotations.dart' show formatTime;
import '../audio.dart';
import '../backend.dart';
import '../claktory_identity.dart' show claktoryName;
import '../controls.dart';
import '../diagnostics_record.dart' show ViewedFrom;
import '../identity.dart';
import '../mobile/metrics.dart'
    show Metrics, TypeScale, glyphGrowth, glyphWithText;
import '../mobile/viewer_chrome.dart' show PhoneViewerKind;
import '../paced.dart' show FilePreviews, lostWhileReading;
import '../pane_chrome.dart';
import '../protocol/factory/v1/factory.pb.dart';
import '../resources.dart' show formatBytes;
import '../scope.dart';
import '../selection.dart';
import 'file_cache.dart';
import '../layout.dart' show leaves;
import 'loading_progress.dart';
import 'registry.dart';
import 'video.dart' show PlaybackState, Timeline, VideoFailed, videoPiece;

/// What a copy made to play here (an Ogg as AAC, say) is kept as on
/// this device, beside the original.
const playableVariant = 'playable';

/// How far ← and → move it.
const audioStep = Duration(seconds: 5);

/// [levels] as [bars] bars: each the loudest of its share of them.
List<double> resampleLevels(List<double> levels, int bars) {
  if (bars <= 0 || levels.isEmpty) return const [];
  return [
    for (var i = 0; i < bars; i++)
      () {
        final from = (i * levels.length / bars).floor();
        final to = math.max(from + 1, ((i + 1) * levels.length / bars).floor());
        var loudest = 0.0;
        for (var j = from; j < math.min(to, levels.length); j++) {
          loudest = math.max(loudest, levels[j]);
        }
        return loudest.clamp(0.0, 1.0);
      }(),
  ];
}

/// A sound file on this device as its viewer plays it, through the app's
/// one player ([voicePlayer]): playing one stops a voice message, and the
/// other way round.
class AudioFileController extends ChangeNotifier {
  AudioFileController({
    VoicePlayer? player,
    this.source = '',
    this.computerId = '',
  }) : _player = player ?? voicePlayer {
    _player.addListener(_changed);
  }

  final VoicePlayer _player;

  /// The sound file playing now, of all the panes' (an iPad's pane rows
  /// mark it); null while none does.
  static ValueListenable<AudioFileController?> get nowPlaying => _playing;
  static final _playing = ValueNotifier<AudioFileController?>(null);

  /// The file it plays, as its pane names it, and the computer it's on
  /// (empty: its Claktory's own).
  final String source;
  final String computerId;

  /// What the system's controls show while it plays: the file's name.
  String get title => _title;

  /// The copy on this device it plays; null until it's here.
  String? get file => _file;
  String? _file;
  String _title = '';
  String _subtitle = '';

  /// Its loudness, 0 to 1 across its length; null until it's known.
  List<double>? get levels => _levels;
  List<double>? _levels;
  set levels(List<double>? levels) {
    _levels = levels;
    notifyListeners();
  }

  /// Ready to play: its copy is here and its length known.
  bool get ready => _file != null && _duration > Duration.zero;

  Duration get duration => _duration;
  var _duration = Duration.zero;

  bool get _current => _file != null && _player.current == _file;

  bool get playing => _current && _player.playing;

  /// Where it is: the player's while it's this one, else where it was
  /// left or put.
  Duration get position => _current ? _player.position : _at;
  var _at = Duration.zero;

  /// Why it can't be played, for the person.
  String? get error => _error;
  String? _error;

  /// Plays nothing yet: [file] is its copy here, [title] and [subtitle]
  /// what the system's controls show while it plays.
  Future<void> open(
    String file, {
    String title = '',
    String subtitle = '',
  }) async {
    _file = file;
    _title = title;
    _subtitle = subtitle;
    _at = Duration.zero;
    _error = null;
    try {
      _duration = await _player.prepare(file);
    } on RequestFailure catch (failure) {
      _error = failure.message;
    }
    notifyListeners();
  }

  Future<void> toggle() async {
    final file = _file;
    if (file == null || _error != null) return;
    if (playing) {
      _at = _player.position;
      await _player.pause();
      return;
    }
    // From where it was left, or from the start once it ended.
    final from = _current
        ? _player.position
        : (_at >= _duration ? Duration.zero : _at);
    await _player.playFile(
      file,
      from: from,
      title: _title,
      subtitle: _subtitle,
    );
    if (_player.current != file && _player.error != null) {
      _error = _player.error;
      notifyListeners();
    }
  }

  Future<void> seek(Duration to) async {
    final at = to < Duration.zero
        ? Duration.zero
        : (to > _duration ? _duration : to);
    _at = at;
    if (_current) {
      await _player.seek(at);
    } else {
      notifyListeners();
    }
  }

  /// Stops it, if it's what plays.
  Future<void> stop() async {
    if (_current) await _player.stop();
  }

  /// It was what played, at the last change: once it isn't, it ended or
  /// another took over.
  var _was = false;

  void _changed() {
    final current = _current;
    if (current && _player.duration > Duration.zero) {
      _duration = _player.duration;
    }
    if (current) {
      _at = _player.position;
    } else if (_was && _player.state == AudioState.ended) {
      _at = Duration.zero;
    }
    _was = current;
    if (playing) {
      _playing.value = this;
    } else if (_playing.value == this) {
      _playing.value = null;
    }
    notifyListeners();
  }

  @override
  void dispose() {
    _player.removeListener(_changed);
    if (_playing.value == this) _playing.value = null;
    unawaited(stop());
    super.dispose();
  }
}

/// Where a sound file in a pane is: its computer (empty: its Claktory's
/// own), its path, and the seal whose kept version shows (empty: the
/// file as it is).
typedef AudioFileKey = (String computer, String path, String sealed);

/// A sound file a pane opened: its player and the copy on this device it
/// plays. It outlives its viewer while its pane is still in an agent's
/// layout, so it plays on behind another agent, and ends when no layout
/// has it any more ([AudioFiles]).
class OpenAudio {
  OpenAudio._(
    this.key,
    this.controller,
    this.content,
    this._copy,
    this._keptIn,
  );

  final AudioFileKey key;
  final AudioFileController controller;

  /// The file as it was read, without its bytes.
  final FileContent content;

  /// The copy it plays, deleted when it ends unless it's one this device
  /// keeps, in [_keptIn], which keeps it until let go.
  final File _copy;
  final FileCache? _keptIn;

  /// The viewers showing it.
  var _holders = 0;

  void _end() {
    controller.dispose();
    final keptIn = _keptIn;
    if (keptIn != null) {
      keptIn.release(_copy);
    } else {
      unawaited(_copy.delete().catchError((_) => _copy));
    }
  }
}

/// A Claktory's sound files open in panes ([OpenAudio]), each kept while a
/// viewer shows it or its pane is in an agent's layout.
class AudioFiles {
  AudioFiles._(this._backend);

  static final _of = Expando<AudioFiles>();

  /// [backend]'s.
  static AudioFiles of(Backend backend) =>
      _of[backend] ??= AudioFiles._(backend);

  final Backend _backend;
  final _files = <AudioFileKey, OpenAudio>{};
  var _watching = false;

  /// The one open at [key], held for a viewer that shows it; null if none.
  OpenAudio? attach(AudioFileKey key) {
    final file = _files[key];
    if (file != null) file._holders++;
    return file;
  }

  /// A new one at [key], held for the viewer that opened it, in place of
  /// one there before (which ends once no viewer shows it).
  OpenAudio open(
    AudioFileKey key,
    AudioFileController controller,
    FileContent content, {
    required File copy,
    required FileCache? keptIn,
  }) {
    final file = OpenAudio._(key, controller, content, copy, keptIn)
      .._holders = 1;
    final before = _files[key];
    _files[key] = file;
    if (before != null && before._holders == 0) before._end();
    return file;
  }

  /// A viewer stopped showing [file]: with no other, it plays on while
  /// [keep] and its pane is still in an agent's layout, else it ends.
  void detach(OpenAudio file, {required bool keep}) {
    file._holders--;
    if (file._holders > 0) return;
    if (keep && identical(_files[file.key], file) && _inLayout(file.key)) {
      _watch();
      return;
    }
    _endOf(file);
  }

  void _endOf(OpenAudio file) {
    if (identical(_files[file.key], file)) _files.remove(file.key);
    file._end();
  }

  bool _inLayout(AudioFileKey key) {
    final (_, path, _) = key;
    return _backend.workspace.workspace.agents.any(
      (agent) =>
          agent.hasLayout() &&
          leaves(agent.layout).any((node) => node.leaf.path == path),
    );
  }

  void _watch() {
    if (_watching) return;
    _watching = true;
    _backend.workspace.addListener(_layoutsChanged);
  }

  /// Its pane closed while no viewer showed it (behind another agent): it
  /// ends.
  void _layoutsChanged() {
    for (final file in [..._files.values]) {
      if (file._holders == 0 && !_inLayout(file.key)) _endOf(file);
    }
    if (_files.values.every((file) => file._holders > 0)) {
      _watching = false;
      _backend.workspace.removeListener(_layoutsChanged);
    }
  }
}

/// A sound file's loudness as bars across its length, played part in text
/// color and the rest faint, with the playhead: a click seeks, a drag
/// scrubs. Before its levels come, a dotted line, seeking all the same.
/// Where a sound is, to a screen reader, whatever the stage draws: a
/// slider, "Position, 0:12 of 3:40", that steps [audioStep] at a time.
class SoundPosition extends StatelessWidget {
  const SoundPosition({
    super.key,
    required this.position,
    required this.duration,
    required this.onSeek,
    required this.child,
  });

  final Duration position;
  final Duration duration;
  final ValueChanged<Duration> onSeek;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    String said(Duration at) =>
        '${formatTime(at.inMilliseconds / 1000)} of '
        '${formatTime(duration.inMilliseconds / 1000)}';
    Duration by(Duration delta) {
      final at = position + delta;
      return at < Duration.zero
          ? Duration.zero
          : (at > duration ? duration : at);
    }

    final ready = duration > Duration.zero;
    return Semantics(
      container: true,
      slider: true,
      label: 'Position',
      value: said(position),
      increasedValue: said(by(audioStep)),
      decreasedValue: said(by(-audioStep)),
      onIncrease: ready ? () => onSeek(by(audioStep)) : null,
      onDecrease: ready ? () => onSeek(by(-audioStep)) : null,
      child: child,
    );
  }
}

class AudioWaveform extends StatefulWidget {
  const AudioWaveform({
    super.key,
    required this.levels,
    required this.position,
    required this.duration,
    required this.onSeek,
    this.height = 96,
  });

  final List<double>? levels;
  final Duration position;
  final Duration duration;
  final ValueChanged<Duration> onSeek;
  final double height;

  @override
  State<AudioWaveform> createState() => _AudioWaveformState();
}

class _AudioWaveformState extends State<AudioWaveform> {
  /// Where a drag has it, shown at once while the player catches up.
  Duration? _dragging;

  Duration _at(double dx, double width) {
    if (width <= 0) return Duration.zero;
    final share = (dx / width).clamp(0.0, 1.0);
    return widget.duration * share;
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final duration = widget.duration;
    final position = _dragging ?? widget.position;
    final ready = duration > Duration.zero;
    return SoundPosition(
      position: position,
      duration: duration,
      onSeek: widget.onSeek,
      child: ExcludeSemantics(
        child: LayoutBuilder(
          builder: (context, constraints) {
            final width = constraints.maxWidth;
            return MouseRegion(
              cursor: SystemMouseCursors.click,
              child: GestureDetector(
                behavior: HitTestBehavior.opaque,
                dragStartBehavior: DragStartBehavior.down,
                onTapUp: ready
                    ? (details) =>
                          widget.onSeek(_at(details.localPosition.dx, width))
                    : null,
                onHorizontalDragStart: ready
                    ? (details) => setState(
                        () => _dragging = _at(details.localPosition.dx, width),
                      )
                    : null,
                onHorizontalDragUpdate: ready
                    ? (details) {
                        final at = _at(details.localPosition.dx, width);
                        setState(() => _dragging = at);
                        widget.onSeek(at);
                      }
                    : null,
                onHorizontalDragEnd: ready
                    ? (_) {
                        final at = _dragging;
                        setState(() => _dragging = null);
                        if (at != null) widget.onSeek(at);
                      }
                    : null,
                child: SizedBox(
                  height: widget.height,
                  width: width,
                  child: AnimatedSwitcher(
                    duration: Motion.base,
                    child: CustomPaint(
                      key: ValueKey(widget.levels == null),
                      size: Size(width, widget.height),
                      painter: _WaveformPainter(
                        levels: widget.levels,
                        played: ready
                            ? position.inMilliseconds / duration.inMilliseconds
                            : 0,
                        playedColor: palette.text,
                        restColor: palette.textFaint,
                      ),
                    ),
                  ),
                ),
              ),
            );
          },
        ),
      ),
    );
  }
}

class _WaveformPainter extends CustomPainter {
  _WaveformPainter({
    required this.levels,
    required this.played,
    required this.playedColor,
    required this.restColor,
  });

  final List<double>? levels;

  /// How much of it has played, 0 to 1.
  final double played;
  final Color playedColor;
  final Color restColor;

  static const _bar = 2.0;
  static const _gap = 2.0;

  @override
  void paint(Canvas canvas, Size size) {
    final middle = size.height / 2;
    final head = (played.clamp(0.0, 1.0)) * size.width;
    final paint = Paint()
      ..strokeWidth = _bar
      ..strokeCap = StrokeCap.round;
    final levels = this.levels;
    final count = ((size.width + _gap) / (_bar + _gap)).floor();
    final bars = levels == null ? null : resampleLevels(levels, count);
    for (var i = 0; i < count; i++) {
      final x = i * (_bar + _gap) + _bar / 2;
      paint.color = x <= head ? playedColor : restColor;
      final level = bars == null || i >= bars.length ? 0.0 : bars[i];
      // Silence, and the line before its levels come, as dots.
      final half = level * (middle - 1);
      if (half < 1) {
        canvas.drawCircle(Offset(x, middle), _bar / 2, paint);
      } else {
        canvas.drawLine(
          Offset(x, middle - half),
          Offset(x, middle + half),
          paint,
        );
      }
    }
    canvas.drawLine(
      Offset(head, 0),
      Offset(head, size.height),
      Paint()
        ..color = playedColor
        ..strokeWidth = 2,
    );
  }

  @override
  bool shouldRepaint(_WaveformPainter old) =>
      old.levels != levels ||
      old.played != played ||
      old.playedColor != playedColor ||
      old.restColor != restColor;
}

/// A sound file in a pane: its loudness across the stage as the scrubber,
/// and under it Play and where it is. It opens paused at its start: agents
/// show files unasked. It plays on while its pane is open, hidden or not,
/// and stops when the pane closes.
class AudioViewer extends StatefulWidget {
  const AudioViewer({super.key, required this.path, this.sealed});

  final String path;

  /// The seal whose kept version shows, rather than the file.
  final FileSeal? sealed;

  @override
  State<AudioViewer> createState() => _AudioViewerState();
}

class _AudioViewerState extends State<AudioViewer>
    with FileLoading<AudioViewer> {
  @override
  String get path => widget.path;

  @override
  FileSeal? get sealed => widget.sealed;

  @override
  Widget sealedViewer(FileSeal sealed) =>
      AudioViewer(path: path, sealed: sealed);

  @override
  String get loadingLabel => 'Loading audio…';

  /// The sound file it shows, playing on behind another agent while its
  /// pane stays open; null until it's here.
  OpenAudio? _shown;
  AudioFiles? _files;
  final _none = AudioFileController();
  AudioFileController get _audio => _shown?.controller ?? _none;

  /// Laid out as on a phone at the last build: there, leaving its page
  /// stops it.
  var _phone = false;

  int _received = 0;
  int _size = 0;
  String? _problem;
  int _generation = 0;

  /// The viewer's keys (Space, ← and →): a click on it takes them.
  final _focus = FocusNode(debugLabel: 'audio');

  String get _name => path.split(RegExp(r'[/\\]')).last;

  void _changed() {
    if (mounted) setState(() {});
  }

  @override
  void dispose() {
    _letGo();
    _none.dispose();
    _focus.dispose();
    super.dispose();
  }

  void _letGo() {
    final shown = _shown;
    _shown = null;
    if (shown == null) return;
    shown.controller.removeListener(_changed);
    _files!.detach(shown, keep: !_phone);
  }

  AudioFileKey get _key => (computer, path, sealedSha256);

  /// [open], as another viewer of it left it, playing or not.
  void _show(OpenAudio open) {
    _shown = open;
    open.controller.addListener(_changed);
    final content = open.content;
    _size = content.size.toInt();
    setState(() {
      file = content;
      seals = content.hasSeals() ? content.seals : null;
      failure = null;
      _problem = null;
      _noLevels = content.waveform.isEmpty;
    });
  }

  @override
  Future<void> reload() async {
    final generation = ++_generation;
    final backend = AppScope.of(context);
    final cache = keptCopies(backend);
    final files = _files ??= AudioFiles.of(backend);
    // Open in this pane before (behind another agent): as it was.
    if (_shown == null) {
      if (files.attach(_key) case final open?) return _show(open);
    }
    askingFor(backend);
    if (cache != null) {
      final found = await cache.lookup(backend, path, [
        originalVariant,
        playableVariant,
      ]);
      if (!mounted || generation != _generation) return;
      if (found != null && found.kept.file.existsSync()) {
        final content = found.kept.content;
        _size = content.size.toInt();
        setState(
          () => seals =
              found.seals ?? (content.hasSeals() ? content.seals : null),
        );
        return _open(
          found.kept.file,
          content,
          keptIn: cache,
          unchecked: !found.current,
          from: ViewedFrom.kept,
        );
      }
    }
    setState(() {
      _problem = null;
      _received = 0;
    });
    try {
      void progress(int through, int size) {
        if (!mounted || generation != _generation) return;
        setState(() {
          _received = through;
          _size = size;
        });
      }

      // As this device's player plays it (the original, or a copy made
      // for it), with its loudness and length.
      final first = await backend.readFile(
        path,
        computerId: computer,
        sealedSha256: sealedSha256,
        maxBytes: videoPiece,
        onProgress: progress,
        playable: true,
        waveform: true,
      );
      if (!mounted || generation != _generation) return;
      if (first.error.isNotEmpty) {
        setState(() => file = first);
        return;
      }
      _size = first.size.toInt();
      setState(() {
        seals = first.hasSeals() ? first.seals : null;
        failure = null;
      });
      final version = first.sha256.isEmpty
          ? '${DateTime.now().microsecondsSinceEpoch}'
          : first.sha256.substring(0, first.sha256.length.clamp(0, 16));
      final copy = File(
        '${Directory.systemTemp.path}/claktory-$version-$_name',
      );
      final sink = copy.openWrite();
      try {
        sink.add(first.data);
        var offset = first.data.length;
        setState(() => _received = offset);
        while (offset < _size) {
          final chunk = await backend.readFile(
            path,
            computerId: computer,
            sealedSha256: sealedSha256,
            maxBytes: videoPiece,
            offset: offset,
            expectedSha256: first.sha256,
            onProgress: progress,
            playable: true,
          );
          if (!mounted || generation != _generation) return;
          if (chunk.error == 'changed' || chunk.sha256 != first.sha256) {
            // Changed while it came: again, as it is now.
            unawaited(reload());
            return;
          }
          if (chunk.error.isNotEmpty) {
            setState(() => _problem = chunk.error);
            return;
          }
          if (chunk.offset.toInt() != offset || chunk.data.isEmpty) {
            setState(
              () => _problem =
                  "To play sound files here, update the Claktory you're "
                  'connected to.',
            );
            return;
          }
          sink.add(chunk.data);
          offset += chunk.data.length;
          setState(() => _received = offset);
        }
      } finally {
        await sink.close();
      }
      if (!mounted || generation != _generation) {
        unawaited(copy.delete().catchError((_) => copy));
        return;
      }
      final whole = first.deepCopy()
        ..data = const []
        ..clearOffset()
        ..clearTruncated();
      final kept = cache == null
          ? null
          : await cache.adopt(
              path,
              whole.isPreview ? playableVariant : originalVariant,
              whole,
              copy,
            );
      if (kept != null) cache!.hold(kept.file);
      if (!mounted || generation != _generation) {
        if (kept != null) cache!.release(kept.file);
        return;
      }
      await _open(
        kept?.file ?? copy,
        whole,
        keptIn: kept == null ? null : cache,
        from: ViewedFrom.read,
        bytes: _size,
      );
      if (kept != null) cache!.release(kept.file);
    } on RequestFailure catch (error) {
      if (mounted) setState(() => failure = error.message);
    } on FileSystemException catch (error) {
      if (mounted) {
        setState(
          () => _problem = "Couldn't load the sound file: ${error.message}",
        );
      }
    }
  }

  /// Ready to play [copy], [first]'s version, paused at its start; a copy
  /// this device keeps ([keptIn]) is held while it's open.
  Future<void> _open(
    File copy,
    FileContent first, {
    FileCache? keptIn,
    bool unchecked = false,
    required ViewedFrom from,
    int bytes = 0,
  }) async {
    keptIn?.hold(copy);
    final subtitle = claktoryName(AppScope.of(context));
    final content = first.deepCopy()
      ..data = const []
      ..clearOffset()
      ..clearTruncated();
    final controller = AudioFileController(source: path, computerId: computer)
      ..levels = content.waveform.isEmpty
          ? null
          : [for (final level in content.waveform) level / 255];
    // The version before, read again: it ends, unless another pane
    // shows it.
    final shown = _shown;
    if (shown != null) {
      shown.controller.removeListener(_changed);
      _shown = null;
      _files!.detach(shown, keep: true);
    }
    _shown = _files!.open(
      _key,
      controller,
      content,
      copy: copy,
      keptIn: keptIn,
    );
    controller.addListener(_changed);
    setState(() {
      file = content;
      failure = null;
      _problem = null;
      showingUnchecked = unchecked;
      _noLevels = content.waveform.isEmpty;
    });
    await controller.open(copy.path, title: _name, subtitle: subtitle);
    if (!mounted) return;
    noteShown(first, from: from, bytes: bytes);
  }

  void _seekBy(Duration delta) =>
      unawaited(_audio.seek(_audio.position + delta));

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final file = this.file;
    final audio = _audio;
    final phone = _phone = isPhoneLayout(context);
    final details = this.details(
      [
        if (audio.ready) formatTime(audio.duration.inMilliseconds / 1000),
        if (file != null && file.error.isEmpty) formatBytes(file.size),
      ].join(' · '),
    );
    final problem =
        (_problem == null ? null : ViewerProblem(_problem!, path: path)) ??
        (audio.error == null
            ? null
            : ViewerProblem(
                "Claktory can't play this sound file.",
                path: path,
              )) ??
        (file != null && file.error.isNotEmpty ? waiting() : null) ??
        (failure != null &&
                (failure == lostWhileReading ||
                    AppScope.of(context).connected.value &&
                        !lostWithConnection(failure))
            ? VideoFailed(text: failure!, path: failurePath, onRetry: reload)
            : null);
    final Widget body;
    if (problem != null) {
      body = problem;
    } else if (!audio.ready) {
      body = LoadingProgress(
        name: _name,
        label: loadingLabel,
        received: _received,
        size: _size,
        connected: AppScope.of(context).connected,
      );
    } else {
      final waveform = _wave(audio);
      // On a phone the controls stay at the foot, where the thumb is; in a
      // pane they sit just under the waveform, the two centred together.
      body = phone
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Expanded(
                  child: Center(
                    child: Padding(
                      padding: const EdgeInsets.symmetric(horizontal: Space.m),
                      child: waveform,
                    ),
                  ),
                ),
                AudioControls(controller: audio),
              ],
            )
          : Center(
              child: SingleChildScrollView(
                padding: const EdgeInsets.symmetric(horizontal: Space.l),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    waveform,
                    const SizedBox(height: Space.m),
                    AudioControls(controller: audio, underWaveform: true),
                  ],
                ),
              ),
            );
    }
    return PaneScaffold(
      share: sharePath,
      details: details,
      controls: [reloadButton()],
      actions: [PaneAction('Reload', reload), ...sealActions()],
      notice: sealNotice(),
      phoneKind: PhoneViewerKind.sound,
      body: ViewerKeys(
        bindings: {
          const SingleActivator(LogicalKeyboardKey.space): audio.toggle,
          const SingleActivator(LogicalKeyboardKey.arrowLeft): () =>
              _seekBy(-audioStep),
          const SingleActivator(LogicalKeyboardKey.arrowRight): () =>
              _seekBy(audioStep),
        },
        child: Focus(
          focusNode: _focus,
          child: Listener(
            onPointerDown: (_) => _focus.requestFocus(),
            child: ColoredBox(color: palette.canvas, child: body),
          ),
        ),
      ),
    );
  }

  /// Its waveform, or, without one, video's plain track.
  Widget _wave(AudioFileController audio) {
    if (_noLevels) {
      return SoundPosition(
        position: audio.position,
        duration: audio.duration,
        onSeek: audio.seek,
        child: ExcludeSemantics(
          child: Timeline(
            state: PlaybackState(
              ready: true,
              playing: audio.playing,
              position: audio.position.inMilliseconds / 1000,
              duration: audio.duration.inMilliseconds / 1000,
            ),
            comments: null,
            marking: false,
            onSeek: (seconds) =>
                audio.seek(Duration(milliseconds: (seconds * 1000).round())),
            onMark: (_, {until}) {},
          ),
        ),
      );
    }
    return AudioWaveform(
      levels: audio.levels,
      position: audio.position,
      duration: audio.duration,
      onSeek: audio.seek,
    );
  }

  /// Its Claktory couldn't say how loud it is.
  var _noLevels = false;
}

/// Play or Pause, and where it is of how long, "0:12 / 3:40": at a
/// phone's foot behind a hairline, or in a pane right [underWaveform].
class AudioControls extends StatelessWidget {
  const AudioControls({
    super.key,
    required this.controller,
    this.underWaveform = false,
  });

  final AudioFileController controller;
  final bool underWaveform;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final playing = controller.playing;
    final play = _PlayButton(playing: playing, onTap: controller.toggle);
    final style = TypeScale.of(context).caption.copyWith(
      color: palette.textMuted,
      fontFeatures: const [FontFeature.tabularFigures()],
    );
    final said =
        '${formatTime(controller.position.inMilliseconds / 1000)} / '
        '${formatTime(controller.duration.inMilliseconds / 1000)}';
    final time = ExcludeSemantics(child: Text(said, style: style));
    return Unselectable(
      child: Container(
        padding: underWaveform
            ? EdgeInsets.zero
            : const EdgeInsets.fromLTRB(Space.s, Space.xs, Space.m, Space.xs),
        decoration: underWaveform
            ? null
            : BoxDecoration(
                border: Border(top: BorderSide(color: palette.hairline)),
              ),
        child: LayoutBuilder(
          builder: (context, constraints) {
            final painter = TextPainter(
              text: TextSpan(text: said, style: style),
              textScaler: MediaQuery.textScalerOf(context),
              textDirection: TextDirection.ltr,
              maxLines: 1,
            )..layout();
            final wide = painter.width;
            painter.dispose();
            // At the largest text on a small phone, the time on a line of
            // its own above Play, whole.
            if (Metrics.of(context).target + Space.xs + wide >
                constraints.maxWidth) {
              return Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Padding(
                    padding: const EdgeInsets.only(left: Space.xs),
                    child: time,
                  ),
                  play,
                ],
              );
            }
            return Row(
              children: [
                play,
                const SizedBox(width: Space.xs),
                time,
              ],
            );
          },
        ),
      ),
    );
  }
}

/// Play or Pause: a glyph button whose glyph grows with the text at
/// accessibility sizes, beside the time that grows with it.
class _PlayButton extends StatelessWidget {
  const _PlayButton({required this.playing, required this.onTap});

  final bool playing;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final label = playing ? 'Pause' : 'Play';
    final box = 28 * glyphGrowth(context);
    final target = touchFirst(context)
        ? math.max(Metrics.of(context).target, box)
        : box;
    return Semantics(
      container: true,
      button: true,
      label: label,
      child: Pressable(
        onTap: onTap,
        builder: (context, hovered) => SizedBox.square(
          dimension: target,
          child: Center(
            child: Container(
              width: box,
              height: box,
              alignment: Alignment.center,
              decoration: BoxDecoration(
                color: hovered ? palette.hover : null,
                borderRadius: BorderRadius.circular(Radii.control),
              ),
              child: glyphWithText(
                context,
                ExtensionGlyph(
                  icon: playing ? 'pause' : 'play',
                  name: label,
                  color: hovered ? palette.text : palette.textMuted,
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}
