// Playing sound on this device: voice messages (the recording a voice
// message carries, fetched from its Claktory into a temporary file) and the
// sound files a viewer shows, played natively (AudioPlayer.swift,
// AudioPlayback.kt, on the factory/audio channel). One plays at a time,
// app-wide.
import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import 'backend.dart';

/// Where a recording is in its playing.
enum AudioState { playing, paused, ended, stopped }

/// What plays: a voice message, or a sound file a viewer shows (named on
/// the Lock Screen and in Control Center while it plays).
enum AudioKind { voice, file }

/// What the native player says as it plays: which file, where it is in it,
/// how long it is, how fast it plays, and whether it's playing.
class AudioPosition {
  const AudioPosition({
    required this.path,
    required this.position,
    required this.duration,
    required this.state,
    this.rate = 1,
  });

  final String path;
  final Duration position;
  final Duration duration;
  final AudioState state;
  final double rate;
}

/// Plays sound files on this device, one at a time.
abstract class AudioOutput {
  /// Plays the file at [path] from [from]; what played before stops, and
  /// says so ([AudioState.stopped] for its path) before this one plays. A
  /// [AudioKind.file] is named [title] and [subtitle] on the Lock Screen.
  Future<void> play(
    String path, {
    Duration from = Duration.zero,
    AudioKind kind = AudioKind.voice,
    String title = '',
    String subtitle = '',
  });

  /// How long the file at [path] plays, without playing it or stopping
  /// what plays; a [PlatformException] when it can't be played here.
  Future<Duration> prepare(String path);

  Future<void> pause();
  Future<void> seek(Duration position);

  /// How fast it plays, from 0.5 to 2; a new file starts at 1.
  Future<void> rate(double rate);
  Future<void> stop();

  /// What plays, as it plays: also when its controls elsewhere (the Lock
  /// Screen, headphones, a Mac's media keys) play, pause or move it.
  Stream<AudioPosition> get events;
}

/// The native player (AudioPlayer.swift, AudioPlayback.kt).
class NativeAudio implements AudioOutput {
  static const _channel = MethodChannel('factory/audio');
  static const _events = EventChannel('factory/audio/events');

  /// One stream for every listener, listening natively while anyone is: a
  /// second one on the same channel would take its events from the first.
  static final Stream<AudioPosition> _stream = _events
      .receiveBroadcastStream()
      .map((event) {
        final map = (event as Map).cast<String, Object?>();
        return AudioPosition(
          path: map['path']! as String,
          position: Duration(
            milliseconds: (map['positionMs'] as num?)?.toInt() ?? 0,
          ),
          duration: Duration(
            milliseconds: (map['durationMs'] as num?)?.toInt() ?? 0,
          ),
          rate: (map['rate'] as num?)?.toDouble() ?? 1,
          state: switch (map['state']) {
            'playing' => AudioState.playing,
            'paused' => AudioState.paused,
            'ended' => AudioState.ended,
            _ => AudioState.stopped,
          },
        );
      });

  @override
  Stream<AudioPosition> get events => _stream;

  @override
  Future<void> play(
    String path, {
    Duration from = Duration.zero,
    AudioKind kind = AudioKind.voice,
    String title = '',
    String subtitle = '',
  }) => _channel.invokeMethod<void>('play', {
    'path': path,
    'fromMs': from.inMilliseconds,
    'kind': kind.name,
    'title': title,
    'subtitle': subtitle,
  });

  @override
  Future<Duration> prepare(String path) async {
    final answer = await _channel.invokeMapMethod<String, Object?>('prepare', {
      'path': path,
    });
    return Duration(
      milliseconds: (answer?['durationMs'] as num?)?.toInt() ?? 0,
    );
  }

  @override
  Future<void> pause() => _channel.invokeMethod<void>('pause');

  @override
  Future<void> seek(Duration position) =>
      _channel.invokeMethod<void>('seek', position.inMilliseconds);

  @override
  Future<void> rate(double rate) => _channel.invokeMethod<void>('rate', rate);

  @override
  Future<void> stop() => _channel.invokeMethod<void>('stop');
}

/// This device's player, shared by voice messages and viewers; tests set
/// another.
AudioOutput audioOutput = NativeAudio();

/// The voice message playing now, if any, app-wide: which recording (by
/// its path on its Claktory), where it is, and whether it's on its way
/// here first.
class VoicePlayer extends ChangeNotifier {
  VoicePlayer({AudioOutput? output, this.temp})
    : _output = output ?? audioOutput;

  final AudioOutput _output;

  /// Where fetched recordings go; the system's temporary folder unless
  /// given.
  final Directory? temp;
  StreamSubscription<AudioPosition>? _events;

  /// The recording shown as playing or paused, by its path on its
  /// Claktory; null when none is.
  String? get current => _current;
  String? _current;

  /// Fetching [current] from its Claktory before it plays.
  bool get fetching => _fetching;
  var _fetching = false;

  bool get playing => _state == AudioState.playing;
  AudioState _state = AudioState.stopped;

  AudioState get state => _state;

  Duration get position => _position;
  var _position = Duration.zero;

  /// How long [current] plays, once the player has said; zero before.
  Duration get duration => _duration;
  var _duration = Duration.zero;

  /// Why the last recording couldn't be played, for the person.
  String? get error => _error;
  String? _error;

  /// The local copy of each recording fetched, by its path on its
  /// Claktory.
  final _copies = <String, String>{};

  /// Plays [path], a recording on [backend]'s machine, from where it was
  /// paused; pauses it if it's playing.
  Future<void> toggle(Backend backend, String path) async {
    if (_current == path && _fetching) return;
    if (_current == path && playing) {
      await _output.pause();
      return;
    }
    _listen();
    final resume = _current == path && _state == AudioState.paused
        ? _position
        : Duration.zero;
    _current = path;
    _error = null;
    _position = resume;
    var copy = _copies[path];
    if (copy == null || !File(copy).existsSync()) {
      _fetching = true;
      notifyListeners();
      try {
        copy = await _fetch(backend, path);
        _copies[path] = copy;
      } on RequestFailure catch (failure) {
        if (_current == path) {
          _error = failure.message.isEmpty
              ? "This recording can't be played."
              : failure.message;
          _current = null;
        }
        return;
      } finally {
        _fetching = false;
        notifyListeners();
      }
      // Another was chosen meanwhile.
      if (_current != path) return;
    } else {
      notifyListeners();
    }
    try {
      await _output.play(copy, from: resume);
    } on PlatformException catch (error) {
      _error = error.message ?? "This recording can't be played.";
      _current = null;
      notifyListeners();
    } on MissingPluginException {
      _error = "This device can't play recordings.";
      _current = null;
      notifyListeners();
    }
  }

  /// Plays [path], a recording on this device (one kept until it's sent),
  /// from where it was paused; pauses it if it's playing.
  Future<void> toggleHere(Backend backend, String path) {
    _copies[path] = path;
    return toggle(backend, path);
  }

  /// How long the sound file at [localPath] plays, without playing it or
  /// stopping what plays; zero where the player can't say (an Android app
  /// from before), for playing to find out.
  Future<Duration> prepare(String localPath) async {
    try {
      return await _output.prepare(localPath);
    } on PlatformException catch (error) {
      throw RequestFailure(error.message ?? _unplayable);
    } on MissingPluginException {
      return Duration.zero;
    }
  }

  static const _unplayable = "This file can't be played.";

  /// Plays the sound file at [localPath] (a viewer's copy) from [from],
  /// named [title] and [subtitle] on the Lock Screen; it becomes [current],
  /// and whatever played before stops.
  Future<void> playFile(
    String localPath, {
    Duration from = Duration.zero,
    String title = '',
    String subtitle = '',
  }) async {
    _listen();
    _copies[localPath] = localPath;
    _current = localPath;
    _error = null;
    _position = from;
    notifyListeners();
    try {
      await _output.play(
        localPath,
        from: from,
        kind: AudioKind.file,
        title: title,
        subtitle: subtitle,
      );
    } on PlatformException catch (error) {
      _failed(localPath, error.message ?? _unplayable);
    } on MissingPluginException {
      _failed(localPath, _unplayable);
    }
  }

  void _failed(String path, String why) {
    if (_current != path) return;
    _error = why;
    _current = null;
    notifyListeners();
  }

  /// Pauses [current].
  Future<void> pause() async {
    if (_current == null) return;
    await _output.pause();
  }

  /// Moves [current] to [position], shown there at once.
  Future<void> seek(Duration position) async {
    if (_current == null) return;
    _position = position;
    notifyListeners();
    await _output.seek(position);
  }

  /// Stops what's playing.
  Future<void> stop() async {
    if (_current == null) return;
    _current = null;
    _state = AudioState.stopped;
    notifyListeners();
    await _output.stop();
  }

  void _listen() {
    _events ??= _output.events.listen((event) {
      final current = _current;
      if (current == null || _copies[current] != event.path) return;
      _position = event.position;
      _duration = event.duration;
      _state = event.state;
      if (event.state case AudioState.ended || AudioState.stopped) {
        _current = null;
        _position = Duration.zero;
        _duration = Duration.zero;
      }
      notifyListeners();
    });
  }

  /// A local copy of [path] on [backend]'s machine, read a piece at a time.
  Future<String> _fetch(Backend backend, String path) async {
    const piece = 1024 * 1024;
    final first = await backend.readFile(path, maxBytes: piece);
    if (first.error.isNotEmpty) throw RequestFailure(first.error);
    final name = path.split('/').last;
    final version = first.sha256.isEmpty
        ? '${DateTime.now().microsecondsSinceEpoch}'
        : first.sha256.substring(0, first.sha256.length.clamp(0, 16));
    final folder = Directory(
      '${(temp ?? Directory.systemTemp).path}/claktory-voice-played/$version',
    );
    await folder.create(recursive: true);
    final copy = File('${folder.path}/$name');
    final bytes = BytesBuilder(copy: false)..add(first.data);
    final size = first.size.toInt();
    while (bytes.length < size) {
      final chunk = await backend.readFile(
        path,
        maxBytes: piece,
        offset: bytes.length,
      );
      if (chunk.error.isNotEmpty) throw RequestFailure(chunk.error);
      if (chunk.offset.toInt() != bytes.length || chunk.data.isEmpty) {
        throw const RequestFailure(
          "To play recordings here, update the Claktory you're connected to.",
        );
      }
      bytes.add(chunk.data);
    }
    await copy.writeAsBytes(bytes.takeBytes());
    return copy.path;
  }

  @override
  void dispose() {
    unawaited(_events?.cancel());
    super.dispose();
  }
}

/// The app's player for voice messages; tests set another.
VoicePlayer voicePlayer = VoicePlayer();
