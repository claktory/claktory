// Share replay's soundtrack: a music bed for the video's length, a swell at
// each highlight and a soft tick as messages land, louder as the team gets
// busier. assets/replay-sound/cues.json says which file plays where and how
// loud, so another track with the same names and cues drops in unchanged.
// The app works out when each sound plays; the writer (ReplayWriter.swift)
// mixes them and encodes the video's audio track.
import 'dart:convert';
import 'dart:math' as math;

import 'package:flutter/services.dart';

import 'export.dart';
import 'pulses.dart' show arrivalSeconds;

const _folder = 'assets/replay-sound';

/// One sound in the mix: [file] from [at] seconds into the video, at
/// [gain] (linear).
typedef ReplayCue = ({String file, double at, double gain});

/// cues.json's rules for one length of video.
class ReplayCues {
  ReplayCues._({
    required this.bed,
    required this.bodyStart,
    required this.endCard,
    required this.swell,
    required this.swellGain,
    required this.ticks,
    required this.tickGainQuiet,
    required this.tickGainBusy,
    required this.ticksPerSecond,
    required this.tickGap,
  });

  /// The rules for a video [seconds] long; null when cues.json has no bed
  /// for it.
  static ReplayCues? parse(String json, int seconds) {
    final cues = jsonDecode(json) as Map<String, dynamic>;
    final bed = (cues['beds'] as Map<String, dynamic>)['$seconds'];
    if (bed is! Map<String, dynamic>) return null;
    final swell = cues['swell'] as Map<String, dynamic>;
    final ticks = cues['ticks'] as Map<String, dynamic>;
    double number(Object? value) => (value! as num).toDouble();
    return ReplayCues._(
      bed: bed['file'] as String,
      bodyStart: number(bed['body_start']),
      endCard: number(bed['end_card']),
      swell: swell['file'] as String,
      swellGain: _linear(number(swell['gain_db'])),
      ticks: [for (final file in ticks['files'] as List) file as String],
      tickGainQuiet: number(ticks['gain_db_at_activity_0']),
      tickGainBusy: number(ticks['gain_db_at_activity_1']),
      ticksPerSecond: (ticks['max_per_second'] as num).toInt(),
      tickGap: number(ticks['min_gap']),
    );
  }

  final String bed;

  /// Ticks only between these, the video's seconds: none over the cover,
  /// the rewind or the end card.
  final double bodyStart;
  final double endCard;

  final String swell;
  final double swellGain;

  /// Played in turn.
  final List<String> ticks;

  /// A tick's gain in dB with nothing going on, and at the busiest.
  final double tickGainQuiet;
  final double tickGainBusy;

  /// At most this many ticks in any second, and this far apart.
  final int ticksPerSecond;
  final double tickGap;
}

double _linear(double db) => math.pow(10, db / 20).toDouble();

/// The sounds of one video, gathered as its frames are made: the bed and
/// the swells from the start, a tick for each frame a message lands on, as
/// the rules allow.
class ReplaySoundtrack {
  ReplaySoundtrack(this.rules, ReplayVideo video) {
    cues.add((file: rules.bed, at: 0, gain: 1));
    for (final highlight in video.highlights) {
      cues.add((file: rules.swell, at: highlight.start, gain: rules.swellGain));
    }
  }

  final ReplayCues rules;
  final cues = <ReplayCue>[];
  final _ticks = <double>[];

  /// After [video] steps to a frame: a tick when a message reached an
  /// agent since the frame before.
  void frame(ReplayVideo video) {
    final at = video.at;
    if (at < rules.bodyStart || at >= rules.endCard) return;
    final landed = video.arrivals.any(
      (arrival) => arrival.age * arrivalSeconds < 1 / replayFps,
    );
    if (!landed) return;
    if (_ticks.isNotEmpty && at - _ticks.last < rules.tickGap - 1e-9) return;
    final inLastSecond = _ticks.reversed.takeWhile((t) => at - t < 1).length;
    if (inLastSecond >= rules.ticksPerSecond) return;
    final db =
        rules.tickGainQuiet +
        (rules.tickGainBusy - rules.tickGainQuiet) *
            video.activity.clamp(0.0, 1.0);
    cues.add((
      file: rules.ticks[_ticks.length % rules.ticks.length],
      at: at,
      gain: _linear(db),
    ));
    _ticks.add(at);
  }

  /// What the writer's "finish" takes: each file once, and the cues by
  /// their file's place in that list.
  Future<Map<String, Object>> arguments(AssetBundle bundle) async {
    final files = <String>{for (final cue in cues) cue.file}.toList();
    return {
      'files': [
        for (final file in files)
          (await bundle.load('$_folder/$file')).buffer.asUint8List(),
      ],
      'cues': [
        for (final cue in cues) [files.indexOf(cue.file), cue.at, cue.gain],
      ],
    };
  }

  /// [video]'s soundtrack from the app's own cues; null when there's none
  /// for its length.
  static Future<ReplaySoundtrack?> load(
    AssetBundle bundle,
    ReplayVideo video,
  ) async {
    final rules = ReplayCues.parse(
      await bundle.loadString('$_folder/cues.json', cache: false),
      video.seconds.round(),
    );
    return rules == null ? null : ReplaySoundtrack(rules, video);
  }
}
