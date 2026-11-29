// History's video export (#458 E1, history-replay.md "Video export"):
// "Share replay…" makes an MP4 of the replay. Nothing is uploaded by
// Claktory.
//
// The frames are drawn from the same board as the replay, each stepped to a
// fixed time (never in real time, so nothing drops), rendered at 1080
// pixels, and given to the Runner's encoder (app/macos/Runner/
// ReplayWriter.swift, the Mac's and the iPhone's). Making it runs in the
// background (export_job.dart): the person can do anything meanwhile, and
// once it's made it's saved where everyone knows to look, ~/Movies/Claktory
// on a Mac, Photos on an iPhone or iPad. Android has no encoder yet: the
// export isn't offered there.
//
// A share shows only the shape unless the person turns more on (Fugo,
// msg 33087): names, roles, project names and dates are off by default;
// secrets, apps and databases aren't in it at all, other Claktories are
// never named, and paths never shown. The file carries no metadata, and its
// header's dates are zeroed unless dates are shown.
import 'dart:async';
import 'dart:io';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:clock/clock.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../controls.dart';
import '../forms.dart' show FormFrame;
import '../identity.dart';
import '../map.dart' show MapGridPainter;
import '../map_layout.dart';
import '../mobile/drawer.dart' show largeText;
import '../mobile/metrics.dart' show TypeScale;
import '../protocol/factory/v1/factory.pb.dart';
import '../scope.dart';
import 'board.dart';
import 'controller.dart';
import 'export_job.dart';
import 'pulses.dart';
import 'scene.dart';
import 'scrubber.dart' show historyWhen;
import 'timeline.dart';
import 'warp.dart';

/// Frames a second.
const replayFps = 30;

/// Where an export can be made: where the Runner has the encoder.
bool get canExportReplay =>
    !kIsWeb &&
    (defaultTargetPlatform == TargetPlatform.macOS ||
        defaultTargetPlatform == TargetPlatform.iOS);

/// Where the video is going ("Made for", history-video.md §2): each a
/// fixed size in pixels and a box its words, its watermark and its Map stay
/// inside, clear of where that place crops and puts its buttons (Narancia's
/// §8); only the grid runs to the edges. Trish's words (53449).
enum ReplayShape {
  x(
    'X',
    "Square, 1080 × 1080. Words stay away from where X's feed crops and "
        'puts its buttons.',
    1080,
    1080,
    Rect.fromLTRB(120, 120, 960, 900),
  ),
  feed(
    'Instagram or LinkedIn feed',
    'Portrait, 1080 × 1350. Words stay away from where the feed crops and '
        'puts its buttons.',
    1080,
    1350,
    Rect.fromLTRB(120, 240, 840, 1110),
  ),
  vertical(
    'Reels, TikTok or Shorts',
    'Full screen, 1080 × 1920. Words stay away from where these apps put '
        'their buttons and captions.',
    1080,
    1920,
    Rect.fromLTRB(120, 420, 780, 1240),
  ),
  wide(
    'Anywhere else',
    'Wide, 1920 × 1080, for a website, a slide or a message.',
    1920,
    1080,
    Rect.fromLTRB(192, 162, 1728, 864),
    statLines: 1,
  );

  const ReplayShape(
    this.title,
    this.caption,
    this.width,
    this.height,
    this.box, {
    this.statLines = 2,
  });

  final String title;

  /// What it makes and why, under the choice.
  final String caption;
  final int width;
  final int height;

  /// What stays inside, in pixels.
  final Rect box;

  /// The numbers on two lines in a social network's narrow box, or one.
  final int statLines;

  /// Its size as laid out: half its pixels, drawn at twice.
  Size get logical => Size(width / 2, height / 2);

  /// [box] as laid out.
  Rect get safe =>
      Rect.fromLTRB(box.left / 2, box.top / 2, box.right / 2, box.bottom / 2);
}

/// How long the video is.
enum ReplayLength {
  half('30 seconds', 30),
  minute('1 minute', 60);

  const ReplayLength(this.title, this.seconds);

  final String title;
  final int seconds;
}

/// How much of the history the video plays: a day's or a week's makes a
/// video worth sharing again, rather than one that barely changes.
enum ReplayPeriod {
  today('Today'),

  /// The last 7 days, today's included, so a video made on a Monday
  /// isn't nearly empty.
  week('This week'),
  all('All time');

  const ReplayPeriod(this.title);

  final String title;

  /// Where it starts at [now], in ms; null for all of it.
  double? startAt(DateTime now) => switch (this) {
    today => DateTime(
      now.year,
      now.month,
      now.day,
    ).millisecondsSinceEpoch.toDouble(),
    week => DateTime(
      now.year,
      now.month,
      now.day - 6,
    ).millisecondsSinceEpoch.toDouble(),
    all => null,
  };
}

/// What a share shows beyond the shape: all off unless turned on.
@immutable
class ReplayPrivacy {
  const ReplayPrivacy({
    this.names = false,
    this.roles = false,
    this.projects = false,
    this.dates = false,
  });

  final bool names;
  final bool roles;
  final bool projects;
  final bool dates;

  ReplayPrivacy copyWith({
    bool? names,
    bool? roles,
    bool? projects,
    bool? dates,
  }) => ReplayPrivacy(
    names: names ?? this.names,
    roles: roles ?? this.roles,
    projects: projects ?? this.projects,
    dates: dates ?? this.dates,
  );
}

/// What a share calls things, as [privacy] allows.
class ShareWords implements BoardWords {
  ShareWords(this.scene, this.privacy) {
    // Projects by when they first appeared: "Project 1", "Project 2"…
    final projects = <int>[
      for (var i = 0; i < scene.boxes.length; i++)
        if (scene.boxes[i].box.kind == MapBoxKind.project) i,
    ];
    double first(int box) {
      final node = scene.boxes[box].node;
      if (node <= 0) return double.infinity;
      final spans = scene.timeline.nodeSpans[node - 1];
      return spans.isEmpty ? double.infinity : spans.first.from;
    }

    projects.sort((a, b) {
      final by = first(a).compareTo(first(b));
      return by != 0 ? by : a.compareTo(b);
    });
    final ids = <String, int>{};
    for (final box in projects) {
      ids.putIfAbsent(scene.boxes[box].box.id, () => ids.length + 1);
    }
    _projectNumber = ids;
  }

  final HistoryScene scene;
  final ReplayPrivacy privacy;
  late final Map<String, int> _projectNumber;

  @override
  (String, String) chip(int chip, String label, String detail) {
    final node = scene.chips[chip].chip.node;
    switch (node.kind) {
      case MapNodeKind.MAP_NODE_KIND_AGENT:
        if (privacy.names) return (label, privacy.roles ? detail : '');
        // A role in the name's place, or just "Agent".
        if (privacy.roles && detail.isNotEmpty) return (detail, '');
        return ('Agent', '');
      // A secret's name names a service and an account: never shown.
      case MapNodeKind.MAP_NODE_KIND_SECRET:
        return ('', '');
      // "Kai's database" names its agent.
      case MapNodeKind.MAP_NODE_KIND_DATA:
        return privacy.names ? (label, '') : ('Database', '');
      default:
        return (label, '');
    }
  }

  @override
  (String, String) box(int box) {
    final it = scene.boxes[box].box;
    // Never a path: it can name the person and what they work on.
    switch (it.kind) {
      case MapBoxKind.project:
        return privacy.projects
            ? (it.label, '')
            : ('Project ${_projectNumber[it.id] ?? ''}'.trim(), '');
      case MapBoxKind.folder:
        return privacy.projects ? (it.label, '') : ('', '');
      default:
        return (it.label, '');
    }
  }

  // A pipe's name names the other side: only with names (Bruno 44370).
  @override
  String pad(int pad) => privacy.names ? scene.pads[pad].label : '';

  // Their initials and colours would say who it is: the plain avatar
  // unless names show (Fugo).
  @override
  Person person(Person person) => privacy.names ? person : Person();
}

/// [words] with no one named: every agent "Agent", a database
/// "Database", no pipe's name and the plain You.
class _Unnamed implements BoardWords {
  const _Unnamed(this.words, this.scene);

  final BoardWords words;
  final HistoryScene scene;

  @override
  (String, String) chip(int chip, String label, String detail) =>
      switch (scene.chips[chip].chip.node.kind) {
        MapNodeKind.MAP_NODE_KIND_AGENT => ('Agent', ''),
        MapNodeKind.MAP_NODE_KIND_DATA => ('Database', ''),
        _ => words.chip(chip, label, detail),
      };

  @override
  (String, String) box(int box) => words.box(box);

  @override
  String pad(int pad) => '';

  @override
  Person person(Person person) => Person();
}

/// A moved thing: from where it was to where it goes, eased over [hop].
class _Place {
  _Place(this.to, this.opacity) : from = to;

  Rect from;
  Rect to;
  double since = 0;
  double opacity;
  var chip = -1;

  static const hop = 0.6;

  Rect at(double p) {
    if (from == to) return to;
    final f = ((p - since) / hop).clamp(0.0, 1.0);
    return Rect.lerp(from, to, Curves.easeInOutCubic.transform(f))!;
  }

  /// Toward [target], from wherever it is at [p]; at once while unseen.
  void go(Rect target, double p, {required bool snap}) {
    if (snap || opacity == 0) {
      from = to = target;
      return;
    }
    if (target == to) return;
    from = at(p);
    to = target;
    since = p;
  }

  /// Toward [target] opacity, [dt] seconds on; at once when [dt] is null.
  void fade(double target, double? dt) {
    if (dt == null) {
      opacity = target;
      return;
    }
    const fade = 0.3;
    opacity = target > opacity
        ? math.min(target, opacity + dt / fade)
        : math.max(target, opacity - dt / fade);
  }
}

/// The video, a frame at a time: its own playhead and warp over the
/// replay's history, so the whole of it fits [length].
class ReplayVideo {
  ReplayVideo(
    HistoryController replay, {
    required ReplayLength length,
    this.period = ReplayPeriod.all,
  }) : timeline = replay.timeline!,
       scene = replay.scene!,
       now = clock.now() {
    video = HistoryController(replay.source)
      ..timeline = timeline
      ..scene = scene
      ..routes = replay.routes
      ..log = replay.log
      ..project = replay.project
      ..loaded = true;
    final end = math.max(timeline.end, replay.log.last);
    this.end = end;
    from = math.min(
      end,
      math.max(timeline.start, period.startAt(now) ?? double.negativeInfinity),
    );
    seconds = length.seconds.toDouble();
    frames = (seconds * replayFps).round();
    // Messages sent by each event, so far: no task, monitor or Claktory
    // ticks.
    // With one project, only those to or from it.
    final log = replay.log;
    final project = replay.project;
    bool ours(int node, double t) => scene.nodeInProject(node, t, project!);

    bool counts(int i) {
      if (log.kind(i).tick) return false;
      if (project == null) return true;
      final t = log.time(i);
      if (ours(log.from(i), t)) return true;
      for (var k = 0; k < log.toCount(i); k++) {
        if (ours(log.to(i, k), t)) return true;
      }
      return false;
    }

    _sent = Int32List(log.length + 1);
    _sentTo = Int32List(log.length + 1);
    for (var i = 0; i < log.length; i++) {
      final counted = counts(i);
      _sent[i + 1] = _sent[i] + (counted ? 1 : 0);
      _sentTo[i + 1] = _sentTo[i] + (counted ? log.toCount(i) : 0);
      if (counted && !youTalk && log.time(i) > from) {
        youTalk =
            log.from(i) == 0 ||
            [for (var k = 0; k < log.toCount(i); k++) log.to(i, k)].contains(0);
      }
    }
    _sentBefore = _sent[log.upperBound(from)];
    moments = _moments();
    highlights = _choose(moments);
    video.warp = _paced(highlights);
    for (final highlight in highlights) {
      highlight.start = replayStart + video.warp!.playAt(highlight.from);
    }
    _activity = _activityOver();
  }

  /// When it was asked for: [period] ends here.
  final DateTime now;
  final ReplayPeriod period;

  /// Where it starts and ends, in history ms: [period]'s start, or the
  /// history's.
  late final double from;
  late final double end;

  /// Nothing happened in [period]: there's no video to make of it.
  bool get empty => video.log.upperBound(end) <= video.log.upperBound(from);

  /// You send or get a message in the video: then you're framed with the
  /// team, else you're left out of the picture, rather than cut at its
  /// edge, so a small team fills more of it.
  var youTalk = false;

  /// How it goes, in its own seconds: the end card still as its cover
  /// until [peakAt]; the team at its end, lit, until [rewindAt]; history
  /// running back to the start until [replayStart]; the replay; and the
  /// card again for its last [cardFor], entering over [cardEntrance]. Its
  /// last frame is its first, so it loops with no seam.
  static const peakAt = 1.0;
  static const rewindAt = 1.5;
  static const replayStart = 2.0;
  static const cardFor = 4.0;
  static const cardEntrance = 0.6;

  /// How long it is.
  late final double seconds;

  /// Where the frame stepped to is, in the video's seconds.
  double get at => math.max(0, index) / replayFps;

  /// Where the frame stepped to is.
  ReplayPart get part => _partAt(at);

  ReplayPart _partAt(double p) {
    if (p < peakAt) return ReplayPart.cover;
    if (p < rewindAt) return ReplayPart.peak;
    if (p < replayStart) return ReplayPart.rewind;
    if (p < seconds - cardFor) return ReplayPart.replay;
    if (p < seconds - cardFor + cardEntrance) return ReplayPart.toCard;
    return ReplayPart.card;
  }

  /// How much the end card shows, 0 to 1: all of it on the cover and at
  /// the end, none in the replay, in between as it goes and comes.
  double get card {
    final p = at;
    return switch (part) {
      ReplayPart.cover || ReplayPart.card => 1,
      ReplayPart.peak => 1 - (p - peakAt) / (rewindAt - peakAt),
      ReplayPart.rewind || ReplayPart.replay => 0,
      ReplayPart.toCard => (p - (seconds - cardFor)) / cardEntrance,
    };
  }

  /// Where the camera frames the team at the period's end and start.
  late final Rect _endFit = _fitOf(end);
  late final Rect _startFit = _fitOf(from);

  /// The rewind's first frame, and the camera at each of its frames: one
  /// eased move from the end's framing to the start's, its centre and size
  /// together, the size in proportion, held back wherever the team the
  /// history has got back to wouldn't yet fit, and never zooming out again.
  late final int _rewindFrom = (rewindAt * replayFps).ceil();
  late final List<Rect> _rewound = _rewindCameras();

  /// How far back the rewind has gone at [p], 0 to 1: all the way on its
  /// last frame, so the replay's first frame finds the board, the camera
  /// and the counters already at the start, with nothing of the end left
  /// to fade.
  static double _rewoundAt(double p) {
    final last = ((replayStart * replayFps).ceil() - 1) / replayFps;
    return ((p - rewindAt) / (last - rewindAt)).clamp(0.0, 1.0);
  }

  List<Rect> _rewindCameras() {
    final a = _endFit;
    final b = _startFit;
    Rect view(double g) {
      double grow(double from, double to) =>
          math.max(1.0, from) *
          math.pow(math.max(1.0, to) / math.max(1.0, from), g);
      return Rect.fromCenter(
        center: Offset.lerp(a.center, b.center, g)!,
        width: grow(a.width, b.width),
        height: grow(a.height, b.height),
      );
    }

    bool holds(Rect outer, Rect inner) =>
        outer.left <= inner.left + 0.5 &&
        outer.top <= inner.top + 0.5 &&
        outer.right >= inner.right - 0.5 &&
        outer.bottom >= inner.bottom - 0.5;
    final until = (replayStart * replayFps).ceil();
    final teams = <Rect?>[];
    final gone = <double>[];
    for (var i = _rewindFrom; i < until; i++) {
      final p = i / replayFps;
      final team = _bounds(
        _team(scene.at(_historyAt(p), project: video.project)),
      );
      teams.add(team);
      var most = Curves.easeInOutCubic.transform(_rewoundAt(p));
      if (team != null && !holds(view(most), team)) {
        var least = 0.0;
        for (var k = 0; k < 24; k++) {
          final mid = (least + most) / 2;
          if (holds(view(mid), team)) {
            least = mid;
          } else {
            most = mid;
          }
        }
        most = least;
      }
      gone.add(most);
    }
    // No frame zooms out again: each goes no further than any after it.
    for (var k = gone.length - 2; k >= 0; k--) {
      gone[k] = math.min(gone[k], gone[k + 1]);
    }
    return [
      for (final (k, g) in gone.indexed)
        teams[k] == null ? view(g) : view(g).expandToInclude(teams[k]!),
    ];
  }

  Rect _fitOf(double t) =>
      _bounds(_team(scene.at(t, project: video.project))) ??
      Offset.zero & scene.layout.size;

  /// The messages and tokens the video counts by its end.
  int get mostMessages => _sent.last - _sentBefore;
  late final int mostTokens = tokensSince(end) ?? 0;

  /// The tokens used in the video by [t], from [from]; null when the
  /// Claktory doesn't count them for History.
  int? tokensSince(double t) {
    final now = tokensAt(t);
    return now == null ? null : now - (tokensAt(from) ?? 0);
  }

  /// The agents that worked in the video (had a turn, or sent or got a
  /// message), and the most that worked at once.
  late final ({int agents, int atOnce}) worked = (
    agents: _sweep.agents,
    atOnce: _sweep.atOnce,
  );

  /// [worked], and when the most first worked at once, from and until.
  late final ({int agents, int atOnce, double from, double to}) _sweep = () {
    final project = video.project;
    final changes = <(double, int)>[];
    final agents = <int>{};
    for (final node in video.log.runNodes) {
      if (node <= 0 || node > timeline.nodes.length) continue;
      if (timeline.nodes[node - 1].node.kind !=
          MapNodeKind.MAP_NODE_KIND_AGENT) {
        continue;
      }
      final starts = video.log.runStarts(node);
      final ends = video.log.runEnds(node);
      for (var k = 0; k < starts.length; k++) {
        final a = math.max(starts[k], from);
        final b = math.min(ends[k], end);
        if (b <= a) continue;
        if (project != null && !scene.nodeInProject(node, a, project)) {
          continue;
        }
        agents.add(node);
        changes
          ..add((a, 1))
          ..add((b, -1));
      }
    }
    // An end before a start at the same moment: one run after another
    // isn't two at once.
    changes.sort((x, y) {
      final by = x.$1.compareTo(y.$1);
      return by != 0 ? by : x.$2.compareTo(y.$2);
    });
    // And every agent that sent or got a message in it.
    final log = video.log;
    bool agent(int node) =>
        node > 0 &&
        node <= timeline.nodes.length &&
        timeline.nodes[node - 1].node.kind == MapNodeKind.MAP_NODE_KIND_AGENT;
    for (var i = log.upperBound(from); i < log.upperBound(end); i++) {
      if (log.kind(i).tick) continue;
      final t = log.time(i);
      for (final node in [
        log.from(i),
        for (var k = 0; k < log.toCount(i); k++) log.to(i, k),
      ]) {
        if (agent(node) &&
            (project == null || scene.nodeInProject(node, t, project))) {
          agents.add(node);
        }
      }
    }
    var now = 0;
    var most = 0;
    var mostFrom = from;
    var mostTo = from;
    for (final (at, change) in changes) {
      now += change;
      if (now > most) {
        most = now;
        mostFrom = at;
        mostTo = at;
      } else if (change < 0 && now == most - 1 && mostTo == mostFrom) {
        mostTo = at;
      }
    }
    return (agents: agents.length, atOnce: most, from: mostFrom, to: mostTo);
  }();

  /// The moments worth a highlight, best first: the most agents working at once, the
  /// day (or hour, today) the most agents joined, the first other
  /// Claktory connected and the first new project. Only real ones: three
  /// or more at once or joining, and only what began in the video.
  List<ReplayHighlight> _moments() {
    final today = period == ReplayPeriod.today;
    final window =
        (today ? 10 : 60) * Duration.millisecondsPerMinute.toDouble();
    // Half the video or more isn't a moment in it.
    if (window * 2 > end - from) return const [];
    final project = video.project;
    final box = project == null ? -1 : scene.projectBox(project);
    final log = video.log;
    double? began(int node) {
      final spans = timeline.nodeSpans[node - 1];
      final at = spans.isEmpty ? null : spans.first.from;
      return at != null && at > from && at <= end && at > timeline.start
          ? at
          : null;
    }

    bool agent(int node) =>
        timeline.nodes[node - 1].node.kind == MapNodeKind.MAP_NODE_KIND_AGENT;
    // Its window: what led up to it a little, then mostly what came of it.
    (double, double) after(double at) {
      final a = (at - 0.2 * window).clamp(from, end - window);
      return (a, a + window);
    }

    final out = <ReplayHighlight>[];
    final busiest = _sweep;
    if (busiest.atOnce >= 3) {
      final at = (busiest.from + busiest.to) / 2;
      final a = (at - window / 2).clamp(from, end - window);
      out.add(
        ReplayHighlight._(
          ReplayMoment.atOnce,
          count: busiest.atOnce,
          at: busiest.from,
          from: a,
          to: a + window,
          nodes: {
            for (final node in log.runNodes)
              if (node > 0 &&
                  node <= timeline.nodes.length &&
                  agent(node) &&
                  log.running(node, at) &&
                  (project == null || scene.nodeInProject(node, at, project)))
                node,
          },
        ),
      );
    }

    final joining = <int, List<(double, int)>>{};
    for (var node = 1; node <= timeline.nodes.length; node++) {
      if (!agent(node)) continue;
      final at = began(node);
      if (at == null) continue;
      if (project != null && !scene.nodeInProject(node, at, project)) continue;
      final when = DateTime.fromMillisecondsSinceEpoch(at.round());
      final key = today
          ? at ~/ Duration.millisecondsPerHour
          : (when.year * 100 + when.month) * 100 + when.day;
      (joining[key] ??= []).add((at, node));
    }
    List<(double, int)>? most;
    for (final joined in joining.values) {
      joined.sort((a, b) => a.$1.compareTo(b.$1));
      if (most == null ||
          joined.length > most.length ||
          (joined.length == most.length && joined.first.$1 < most.first.$1)) {
        most = joined;
      }
    }
    if (most != null && most.length >= 3) {
      final (a, b) = after(most.last.$1);
      out.add(
        ReplayHighlight._(
          ReplayMoment.joined,
          count: most.length,
          at: most.last.$1,
          byDay: !today,
          from: a,
          to: b,
          nodes: {for (final (_, node) in most) node},
        ),
      );
    }

    // The first message through a pipe, so one crosses in the hold.
    for (var i = log.upperBound(from); i < log.upperBound(end); i++) {
      final kind = log.kind(i);
      if (kind != EventKind.pipeIn && kind != EventKind.pipeOut) continue;
      final ends = {
        log.from(i),
        for (var k = 0; k < log.toCount(i); k++) log.to(i, k),
      };
      final pads = [
        for (final node in ends)
          if (scene.padOf(node) case final pad when pad >= 0) pad,
      ];
      if (pads.isEmpty || (box >= 0 && scene.pads[pads.first].box != box)) {
        continue;
      }
      final at = log.time(i);
      final (a, b) = after(at);
      out.add(
        ReplayHighlight._(
          ReplayMoment.connected,
          at: at,
          from: a,
          to: b,
          // The pad, and the agents at the message's ends.
          nodes: {
            for (final node in ends)
              if (agent(node) || scene.padOf(node) >= 0) node,
          },
        ),
      );
      break;
    }

    // The first project begun after the start's setup with three agents
    // in a day of it: framed as its third arrives, so it's no empty box.
    final setup = from + 0.1 * (end - from);
    (int, double, double)? started;
    for (var b = 0; b < scene.boxes.length; b++) {
      final it = scene.boxes[b];
      if (it.box.kind != MapBoxKind.project || it.node <= 0) continue;
      if (box >= 0 && b != box) continue;
      final at = began(it.node);
      if (at == null || at <= setup) continue;
      if (started != null && at >= started.$2) continue;
      final id = it.box.id.substring('project:'.length);
      final joined = <double>[
        for (var node = 1; node <= timeline.nodes.length; node++)
          if (agent(node))
            if (timeline.nodeSpans[node - 1] case [final first, ...]
                when first.from >= at &&
                    first.from <= at + Duration.millisecondsPerDay &&
                    first.from <= end &&
                    scene.nodeInProject(node, first.from, id))
              first.from,
      ]..sort();
      if (joined.length >= 3) started = (b, at, joined[2]);
    }
    if (started case (final b, final at, final third)) {
      final (from, to) = after(third);
      out.add(
        ReplayHighlight._(
          ReplayMoment.project,
          at: at,
          from: from,
          to: to,
          box: b,
        ),
      );
    }
    for (final highlight in out) {
      highlight.frame = _focusOf(highlight);
    }
    return [
      for (final highlight in out)
        if (highlight.frame != null) highlight,
    ];
  }

  /// What [highlight] frames, halfway through it: its agents' cards, its
  /// pad and its box, as they are then; and which boxes stay lit with
  /// them.
  Rect? _focusOf(ReplayHighlight highlight) {
    final t = (highlight.from + highlight.to) / 2;
    final frame = _team(scene.at(t, project: video.project));
    Rect? out;
    void add(Rect rect) => out = out?.expandToInclude(rect) ?? rect;
    for (var c = 0; c < scene.chips.length; c++) {
      if (frame.chips[c] == hidden) continue;
      if (!highlight.nodes.contains(scene.chips[c].node)) continue;
      add(scene.chips[c].rect);
      for (var b = 0; b < scene.boxes.length; b++) {
        if (scene.boxes[b].chips.contains(c)) highlight.boxes.add(b);
      }
    }
    for (var k = 0; k < scene.pads.length; k++) {
      if (frame.pads[k] == hidden) continue;
      if (!highlight.nodes.contains(scene.pads[k].node)) continue;
      add(scene.pads[k].rect);
      highlight.boxes.add(scene.pads[k].box);
    }
    if (highlight.box >= 0 && frame.boxes[highlight.box] != hidden) {
      add(frame.boxRects[highlight.box]);
      highlight.boxes.add(highlight.box);
    }
    // A folder's project stays lit with it.
    for (final b in [...highlight.boxes]) {
      if (b >= 0 && scene.boxes[b].parent >= 0) {
        highlight.boxes.add(scene.boxes[b].parent);
      }
    }
    return out;
  }

  /// How long a highlight plays.
  double get highlightFor => seconds <= 30 ? 2.4 : 3.2;

  /// Up to three of [moments], best first, shown in the order they
  /// happened: each starting 3 seconds in or later, ending 4.5 seconds
  /// before the end or sooner, and 4 seconds or more from the others, as
  /// the pace with them in it plays them.
  List<ReplayHighlight> _choose(List<ReplayHighlight> moments) {
    var taken = <ReplayHighlight>[];
    for (final moment in moments) {
      if (taken.length == 3) break;
      if (taken.any((it) => it.from < moment.to && moment.from < it.to)) {
        continue;
      }
      final trial = [...taken, moment]
        ..sort((a, b) => a.from.compareTo(b.from));
      final warp = _paced(trial);
      final starts = [
        for (final it in trial) replayStart + warp.playAt(it.from),
      ];
      var fits = true;
      for (var k = 0; k < starts.length; k++) {
        if (starts[k] < 3.0 || starts[k] + highlightFor > seconds - 4.5) {
          fits = false;
        }
        if (k > 0 && starts[k] - starts[k - 1] < 4) fits = false;
      }
      if (fits) taken = trial;
    }
    return taken;
  }

  /// The video's pace: each of [highlights] plays its stretch
  /// in [highlightFor]; the rest, an hour at a time, in seconds as the
  /// square root of the hour's messages, a fifth of the average hour's at
  /// the least, so a quiet night still passes.
  TimeWarp _paced(List<ReplayHighlight> highlights) {
    final total = seconds - replayStart - cardFor;
    if (end <= from) return TimeWarp.through([(from, 0), (from, total)]);
    const hour = Duration.millisecondsPerHour * 1.0;
    final log = video.log;
    // From the start of an hour to the next, the end's own with the last.
    int sent(double a, double b) =>
        _sent[b < end ? log.lowerBound(b) : log.upperBound(b)] -
        _sent[log.lowerBound(a)];
    final hours = <(double, double, double)>[];
    for (var at = (from / hour).floor() * hour; at < end; at += hour) {
      final a = math.max(at, from);
      final b = math.min(at + hour, end);
      if (b > a) hours.add((a, b, math.sqrt(sent(a, b) * hour / (b - a))));
    }
    final mean =
        hours.fold(0.0, (sum, it) => sum + it.$3 * (it.$2 - it.$1)) /
        (end - from);
    final least = mean > 0 ? 0.2 * mean : 1.0;
    // The hours with the highlights' stretches cut out.
    final stretches = <(double, double, double)>[];
    var h = 0;
    for (final (a0, b, weight) in hours) {
      var a = a0;
      while (a < b) {
        while (h < highlights.length && highlights[h].to <= a) {
          h++;
        }
        if (h < highlights.length && highlights[h].from <= a) {
          a = math.min(b, highlights[h].to);
          continue;
        }
        final until = h < highlights.length
            ? math.min(b, highlights[h].from)
            : b;
        stretches.add((a, until, math.max(weight, least) * (until - a)));
        a = until;
      }
    }
    final weights = stretches.fold(0.0, (sum, it) => sum + it.$3);
    final rest = math.max(0.0, total - highlights.length * highlightFor);
    final pieces = [
      for (final (a, b, weight) in stretches)
        (a, b, weights > 0 ? rest * weight / weights : 0.0),
      for (final it in highlights) (it.from, it.to, highlightFor),
    ]..sort((a, b) => a.$1.compareTo(b.$1));
    final knots = <(double, double)>[(from, 0)];
    var p = 0.0;
    for (final (a, b, seconds) in pieces) {
      if (a > knots.last.$1) knots.add((a, p));
      p += seconds;
      knots.add((b, p));
    }
    return TimeWarp.through(knots);
  }

  /// The highlight playing at [p] (the video's seconds), and how far in
  /// it is pushed: 0 to 1 coming in, 1 held, back to 0 going out.
  ReplayShown? highlightAt(double p) {
    final length = highlightFor;
    final step = length / 4;
    for (final highlight in highlights) {
      final f = p - highlight.start;
      if (f < 0 || f >= length) continue;
      final (push, line) = f < step
          ? (
              Curves.easeInOutCubic.transform(f / step),
              Curves.easeOut.transform(f / step),
            )
          : f < 3 * step
          ? (1.0, 1.0)
          : (
              1 - Curves.easeInOutCubic.transform((f - 3 * step) / step),
              1 - Curves.easeIn.transform((f - 3 * step) / step),
            );
      final rise = Curves.easeOut.transform(math.min(1, f / step));
      return (highlight: highlight, push: push, line: line, rise: rise);
    }
    return null;
  }

  /// The highlight at the frame stepped to.
  ReplayShown? get highlight =>
      part == ReplayPart.replay ? highlightAt(at) : null;

  /// How busy each frame is, 0 to 1: the messages in flight,
  /// counting each recipient, on a log scale against the video's own
  /// busiest (its 95th percentile), so a small team surges against its own
  /// quiet; smoothed over half a second, full on the peak and 0.8 or more
  /// in a highlight. It drives the comets' glow and the sound.
  Float64List _activityOver() {
    final log = video.log;
    // A message is in flight for about this long.
    final flight = pulseSeconds(600);
    final counts = Float64List(frames + 1);
    for (var i = 0; i <= frames; i++) {
      final now = video.playAt(_historyAt(i / replayFps));
      final a = log.upperBound(video.historyAt(now - flight));
      final b = log.upperBound(video.historyAt(now));
      counts[i] = (_sentTo[b] - _sentTo[a]).toDouble();
    }
    final replaying = [
      for (var i = 0; i <= frames; i++)
        if (_partAt(i / replayFps) == ReplayPart.replay) counts[i],
    ]..sort();
    final busiest = replaying.isEmpty
        ? 1.0
        : math.max(1.0, replaying[(0.95 * (replaying.length - 1)).round()]);
    final out = Float64List(frames + 1);
    final keep = 1 - math.exp(-1 / replayFps / 0.5);
    var smooth = 1.0;
    for (var i = 0; i <= frames; i++) {
      final p = i / replayFps;
      final part = _partAt(p);
      if (part == ReplayPart.cover || part == ReplayPart.peak) {
        out[i] = smooth = 1;
        continue;
      }
      final raw = (math.log(1 + counts[i]) / math.log(1 + busiest)).clamp(
        0.0,
        1.0,
      );
      smooth += (raw - smooth) * keep;
      final pushed = part == ReplayPart.replay ? highlightAt(p)?.push : null;
      out[i] = math.max(smooth, 0.8 * (pushed ?? 0));
    }
    return out;
  }

  late final Float64List _activity;

  /// How busy the frame stepped to is, 0 to 1.
  double get activity => _activity[index.clamp(0, frames)];

  /// The tokens used before each hour of [HistoryTimeline.tokens].
  late final Float64List _tokensBefore = () {
    final hours = timeline.tokens;
    final out = Float64List(hours.length + 1);
    for (var k = 0; k < hours.length; k++) {
      out[k + 1] = out[k] + hours[k];
    }
    return out;
  }();

  /// The tokens used by [t], counting up through each hour as it goes, so
  /// the count runs rather than jumps; null when the Claktory doesn't count
  /// them for History.
  int? tokensAt(double t) {
    final hours = timeline.tokens;
    if (hours.isEmpty) return null;
    final at = (t - timeline.histogramStart) / Duration.millisecondsPerHour;
    if (at <= 0) return 0;
    final k = at.floor();
    if (k >= hours.length) return _tokensBefore.last.round();
    return (_tokensBefore[k] + (at - k) * hours[k]).round();
  }

  final HistoryTimeline timeline;
  final HistoryScene scene;
  late final HistoryController video;
  late final int frames;
  late final Int32List _sent;

  /// The messages sent before each event, each recipient counted.
  late final Int32List _sentTo;

  /// The moments worth a highlight, best first, of which [highlights] are
  /// those that fit.
  late final List<ReplayHighlight> moments;

  /// The video's highlights, in the order they play.
  late final List<ReplayHighlight> highlights;

  /// The messages sent before [from].
  late final int _sentBefore;

  /// The frame stepped to: its moment, picture, places and camera.
  var index = -1;
  double get time => video.time.value;
  SceneFrame? frame;
  BoardStill? still;
  Rect? camera;

  final _chips = <String, _Place>{};
  final _boxes = <_Place>[];
  final _pads = <_Place>[];

  /// The working count the top block shows: up at once, so work never
  /// shows beside a lower count, and down only once it has counted fewer
  /// for [holdWorking] (the video's seconds), so it doesn't flicker down.
  var shownWorking = 0;
  static const holdWorking = 0.5;

  /// Since when the count has been below [shownWorking]; null while it
  /// isn't.
  double? _fallingSince;

  /// The agents the top block counts: the board's on the same frame, so
  /// its "of" never says another team than the one in the picture.
  var shownAgents = 0;

  /// The messages in flight at the frame stepped to, as comets, and the
  /// chips they just reached.
  List<Pulse> comets = const [];
  List<Tick> arrivals = const [];

  /// To frame [i]: everything moves on from the frame before, or is put
  /// in place at once for the first or one before it.
  void step(int i, BoardWords words) {
    final p = i / replayFps;
    final before = index;
    index = i;
    final part = this.part;
    // The card is the same still each time it shows, so the last frame is
    // the first: everything put in place at once at the end.
    final double? dt =
        before < 0 ||
            i <= before ||
            part == ReplayPart.cover ||
            part == ReplayPart.card
        ? null
        : (i - before) / replayFps;
    final t = _historyAt(p);
    video.time.value = t;
    final frame = _team(scene.at(t, project: video.project));
    this.frame = frame;

    // One chip a node: a moved agent's shown one, or where it was last.
    final shownChip = <String, int>{};
    final firstChip = <String, int>{};
    for (var c = 0; c < scene.chips.length; c++) {
      final origin = scene.originOf(scene.chips[c].id);
      firstChip.putIfAbsent(origin, () => c);
      if (frame.chips[c] != hidden) shownChip[origin] = c;
    }
    // Over the rewind, all goes back in a blur: everything at once where
    // it was then, so the camera has only what's there to hold.
    final moved = part == ReplayPart.rewind ? null : dt;
    for (final MapEntry(key: origin, value: first) in firstChip.entries) {
      final shown = shownChip[origin];
      final place = _chips.putIfAbsent(
        origin,
        () =>
            _Place(scene.chips[shown ?? first].rect, 0)..chip = shown ?? first,
      );
      if (shown != null) {
        place.go(scene.chips[shown].rect, p, snap: moved == null);
        place.chip = shown;
      }
      place.fade(shown != null ? 1 : 0, moved);
    }
    for (var b = 0; b < scene.boxes.length; b++) {
      final shown = frame.boxes[b] != hidden;
      if (b == _boxes.length) _boxes.add(_Place(frame.boxRects[b], 0));
      if (shown) _boxes[b].go(frame.boxRects[b], p, snap: moved == null);
      _boxes[b].fade(shown ? 1 : 0, moved);
    }
    for (var k = 0; k < scene.pads.length; k++) {
      if (k == _pads.length) _pads.add(_Place(scene.pads[k].rect, 0));
      _pads[k].fade(frame.pads[k] != hidden ? 1 : 0, moved);
    }
    // In a highlight, the rest of the board goes to 35%.
    final shown = highlight;
    final focus = shown?.highlight;
    final dim = shown == null ? 1.0 : 1 - 0.65 * shown.push;
    double chipDim(int chip) =>
        focus == null || focus.nodes.contains(scene.chips[chip].node) ? 1 : dim;
    double boxDim(int box) =>
        focus == null ||
            focus.boxes.contains(box) ||
            scene.boxes[box].box.kind == MapBoxKind.workspace
        ? 1
        : dim;
    double padDim(int pad) =>
        focus == null || focus.nodes.contains(scene.pads[pad].node) ? 1 : dim;
    final routes = video.routes;
    final arrived = <Tick>[];
    final moving = routes == null
        ? (pulses: <Pulse>[], ticks: <Tick>[])
        : pulsesAt(
            scene: scene,
            log: video.log,
            routes: routes,
            playAt: video.playAt,
            historyAt: video.historyAt,
            t: t,
            project: video.project,
            arrivals: arrived,
          );
    // Every message a comet, drawn over the board by the stage, but those
    // to or from another Claktory, which keep their own look.
    comets = [
      for (final pulse in moving.pulses)
        if (pulse.kind != PulseKind.pipe) pulse,
    ];
    arrivals = arrived;
    still = BoardStill(
      chips: [
        for (final place in _chips.values)
          if (place.opacity > 0)
            (
              chip: place.chip,
              rect: place.at(p),
              opacity: place.opacity * chipDim(place.chip),
            ),
      ],
      boxRects: [for (final box in _boxes) box.at(p)],
      boxOpacity: [
        for (var b = 0; b < _boxes.length; b++) _boxes[b].opacity * boxDim(b),
      ],
      padOpacity: [
        for (var k = 0; k < _pads.length; k++) _pads[k].opacity * padDim(k),
      ],
      moving: (
        pulses: [
          for (final pulse in moving.pulses)
            if (pulse.kind == PulseKind.pipe) pulse,
        ],
        ticks: moving.ticks,
      ),
      // Dim, so the comets are the bright layer.
      wires: 0.28 * dim,
      // The card travels furthest, as the cover: no one's named on it,
      // whatever the switches say.
      words: part == ReplayPart.cover || part == ReplayPart.card
          ? _Unnamed(words, scene)
          : words,
      you: youTalk,
    );
    final (:working, :total) = this.working;
    final replaying = part == ReplayPart.replay || part == ReplayPart.toCard;
    final starts =
        dt != null && part == ReplayPart.replay && _partAt(p - dt) != part;
    shownAgents = total;
    // Over the rewind the working count keeps the end's, and the replay
    // starts from its own; it's never more than the agents counted.
    if (dt == null || starts || shownWorking > shownAgents) {
      shownWorking = math.min(working, shownAgents);
      _fallingSince = null;
    } else if (replaying) {
      if (working >= shownWorking) {
        shownWorking = math.min(working, shownAgents);
        _fallingSince = null;
      } else {
        final since = _fallingSince ??= p;
        if (p - since >= holdWorking) {
          shownWorking = working;
          _fallingSince = null;
        }
      }
    }
    // The camera eases toward what's there: out quickly, so what comes is
    // soon in the picture, and in slowly. Over the rewind, one eased move
    // from the end's framing to the start's; on the card, the end's.
    final target = _bounds(frame) ?? Offset.zero & scene.layout.size;
    final camera = this.camera;
    if (part == ReplayPart.rewind) {
      this.camera = _rewound[(i - _rewindFrom).clamp(0, _rewound.length - 1)];
    } else if (part != ReplayPart.replay && part != ReplayPart.toCard) {
      this.camera = _endFit;
    } else if (camera == null || dt == null) {
      this.camera = target;
    } else {
      double ease(double from, double to, bool out) =>
          from + (to - from) * (1 - math.exp(-dt / (out ? 0.2 : 0.6)));
      this.camera = Rect.fromLTRB(
        ease(camera.left, target.left, target.left < camera.left),
        ease(camera.top, target.top, target.top < camera.top),
        ease(camera.right, target.right, target.right > camera.right),
        ease(camera.bottom, target.bottom, target.bottom > camera.bottom),
      );
    }
  }

  /// The history the video shows at [p], its own seconds: the end on the
  /// card and the peak, back to the start over the rewind, faster as it
  /// goes, then the replay at its pace.
  double _historyAt(double p) => switch (_partAt(p)) {
    ReplayPart.rewind =>
      end - (end - from) * Curves.easeInCubic.transform(_rewoundAt(p)),
    ReplayPart.replay => video.historyAt(
      math.min(p - replayStart, video.warp!.duration),
    ),
    _ => end,
  };

  /// [frame] with only the team: the strips of secrets, apps and databases
  /// along the foot, and their lines, left out. They're as wide as there
  /// are of them, so they'd shrink the team to nothing, and what's in them
  /// would show only as blanks.
  SceneFrame _team(SceneFrame frame) {
    for (var c = 0; c < scene.chips.length; c++) {
      final kind = scene.chips[c].chip.node.kind;
      if (kind == MapNodeKind.MAP_NODE_KIND_SECRET ||
          kind == MapNodeKind.MAP_NODE_KIND_DATA ||
          kind == MapNodeKind.MAP_NODE_KIND_APP) {
        frame.chips[c] = hidden;
      }
    }
    for (var w = 0; w < scene.wires.length; w++) {
      switch (scene.wires[w].wire.layer) {
        case MapLayer.secrets || MapLayer.data || MapLayer.apps:
          frame.wires[w] = hidden;
        default:
      }
    }
    for (var b = 0; b < scene.boxes.length; b++) {
      switch (scene.boxes[b].box.kind) {
        case MapBoxKind.vault || MapBoxKind.apps:
          frame.boxes[b] = hidden;
        default:
      }
    }
    return frame;
  }

  /// What the video frames: the agents, the boards and the pads, and you
  /// when you take part.
  Rect? _bounds(SceneFrame frame) {
    Rect? out = youTalk ? scene.layout.you : null;
    void add(Rect rect) => out = out?.expandToInclude(rect) ?? rect;
    for (var c = 0; c < scene.chips.length; c++) {
      if (frame.chips[c] == hidden) continue;
      if (scene.chips[c].chip.node.kind == MapNodeKind.MAP_NODE_KIND_AGENT) {
        add(scene.chips[c].rect);
      }
    }
    for (var b = 0; b < scene.boxes.length; b++) {
      if (frame.boxes[b] == hidden) continue;
      final kind = scene.boxes[b].box.kind;
      if (kind == MapBoxKind.workspace || kind == MapBoxKind.project) {
        add(frame.boxRects[b]);
      }
    }
    for (var k = 0; k < scene.pads.length; k++) {
      if (frame.pads[k] != hidden) add(scene.pads[k].rect);
    }
    return out;
  }

  /// How many messages had been sent by now.
  int get messages => _sent[video.log.upperBound(time)] - _sentBefore;

  /// How many agents there are now, and how many of them are working: in
  /// the replay, any time since the frame before, since each frame stands
  /// for minutes or hours of history; never more than ever worked at once.
  ({int working, int total}) get working {
    if (frame == null) return (working: 0, total: 0);
    final before = at - 1 / replayFps;
    final replaying =
        _partAt(before) == ReplayPart.replay &&
        (part == ReplayPart.replay || part == ReplayPart.toCard);
    final counted = scene.agentsAt(
      video.log,
      time,
      project: video.project,
      since: replaying ? _historyAt(before) : null,
    );
    return (
      working: math.min(counted.working, math.max(worked.atOnce, 1)),
      total: counted.total,
    );
  }

  /// How many agents there are now.
  int get agents => working.total;

  void dispose() => video.time.dispose();
}

const _months = [
  'Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', //
  'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec',
];

/// The days from [from] to [to] (ms): "28 Nov" for one, "22–28 Nov",
/// "28 Oct–3 Nov", with the year only when it isn't this one.
String replayDays(double from, double to) {
  DateTime day(double ms) => DateTime.fromMillisecondsSinceEpoch(ms.round());
  final a = day(from), b = day(to);
  final thisYear = clock.now().year;
  String year(DateTime at) => at.year == thisYear ? '' : ' ${at.year}';
  String date(DateTime at) => '${at.day} ${_months[at.month - 1]}';
  if (a.year == b.year && a.month == b.month && a.day == b.day) {
    return '${date(b)}${year(b)}';
  }
  if (a.year == b.year && a.month == b.month) {
    return '${a.day}–${date(b)}${year(b)}';
  }
  if (a.year == b.year) return '${date(a)}–${date(b)}${year(b)}';
  return '${date(a)}${year(a)}–${date(b)}${year(b)}';
}

/// A count as the share's caption says it: exact and grouped under
/// 100,000 ("65,237"), then to three figures ("310M", "69.2B").
String captionCount(int n) {
  if (n < 100000) return _grouped(n);
  const units = [(1e3, 'K'), (1e6, 'M'), (1e9, 'B'), (1e12, 'T')];
  var u = 0;
  while (u < units.length - 1 && n >= units[u + 1].$1) {
    u++;
  }
  var (size, letter) = units[u];
  var v = n / size;
  var decimals = v < 10 ? 2 : (v < 100 ? 1 : 0);
  var shown = double.parse(v.toStringAsFixed(decimals));
  // Rounded up to the next unit's start: "1M", not "1000K".
  if (shown >= 1000 && u < units.length - 1) {
    (size, letter) = units[u + 1];
    v = n / size;
    decimals = 2;
    shown = double.parse(v.toStringAsFixed(decimals));
  }
  var text = shown.toStringAsFixed(decimals);
  if (text.contains('.')) {
    text = text
        .replaceFirst(RegExp(r'0+$'), '')
        .replaceFirst(RegExp(r'\.$'), '');
  }
  return '$text$letter';
}

/// The words that go with the video when it's shared, as its switches
/// allow: "Today, 23 agents worked in my Claktory: 4,210 messages and 310M
/// tokens, up to 12 at once. claktory.com". Never a name.
String replayCaption(ReplayVideo video, ReplayPrivacy privacy) {
  final (:agents, :atOnce) = video.worked;
  final all = video.period == ReplayPeriod.all;
  final when = switch (video.period) {
    ReplayPeriod.today => 'Today',
    ReplayPeriod.week => 'This week',
    ReplayPeriod.all =>
      privacy.dates ? 'Since ${replayDays(video.from, video.from)}' : 'So far',
  };
  final who = agents == 1 ? '1 agent' : '${captionCount(agents)} agents';
  final worked = all ? (agents == 1 ? 'has worked' : 'have worked') : 'worked';
  final project = video.video.project;
  final String where;
  if (project == null) {
    where = 'in my Claktory';
  } else {
    final box = privacy.projects ? video.scene.projectBox(project) : -1;
    where = box < 0 ? 'on a project' : 'on ${video.scene.boxes[box].box.label}';
  }
  final messages = video.mostMessages;
  final tokens = video.tokensSince(video.end);
  final counts = [
    '${captionCount(messages)} ${messages == 1 ? 'message' : 'messages'}',
    if (tokens != null)
      '${captionCount(tokens)} ${tokens == 1 ? 'token' : 'tokens'}',
  ].join(' and ');
  final together = atOnce >= 2 ? ', up to ${captionCount(atOnce)} at once' : '';
  return '$when, $who $worked $where: $counts$together. claktory.com';
}

/// Where a video's frame is: its parts in order.
enum ReplayPart { cover, peak, rewind, replay, toCard, card }

/// A highlight as a frame shows it: how far the camera is pushed in on
/// it and how much of its line shows (0 to 1 each), and how far the line
/// has risen into its place.
typedef ReplayShown = ({
  ReplayHighlight highlight,
  double push,
  double line,
  double rise,
});

/// What a highlight shows, best first.
enum ReplayMoment { atOnce, joined, connected, project }

/// A moment the video slows down for and pushes in on, with a line that
/// says what happened.
class ReplayHighlight {
  ReplayHighlight._(
    this.moment, {
    required this.at,
    required this.from,
    required this.to,
    this.count = 0,
    this.byDay = false,
    this.nodes = const {},
    this.box = -1,
  });

  final ReplayMoment moment;

  /// How many agents worked at once, or joined.
  final int count;

  /// When it happened (history ms), which its date says: the hour, or the
  /// day when [byDay].
  final double at;
  final bool byDay;

  /// The history it plays, slowly.
  final double from;
  final double to;

  /// What it frames: agents and a pipe's pad (nodes), and a project's box.
  final Set<int> nodes;
  final int box;

  /// Where they are, halfway through it, and the boxes that stay lit
  /// with them.
  Rect? frame;
  final boxes = <int>{};

  /// When it starts, in the video's seconds.
  double start = 0;
}

/// Which day of the history [t] is in, the first (from [start]'s) day 1,
/// by the calendar here.
int replayDay(double start, double t) {
  DateTime date(double ms) {
    final at = DateTime.fromMillisecondsSinceEpoch(ms.toInt());
    return DateTime(at.year, at.month, at.day);
  }

  // By whole days, whatever a clock change did to one.
  return (date(t).difference(date(start)).inHours + 12) ~/ 24 + 1;
}

/// How many agents there are, and how many work: "4 of 23 agents
/// working", the same in History's bar and its video.
String agentsWorking(({int working, int total}) agents) {
  final (:working, :total) = agents;
  if (working == 0) return total == 1 ? '1 agent' : '${_grouped(total)} agents';
  if (total == 1) return '1 agent working';
  return '${_grouped(working)} of ${_grouped(total)} agents working';
}

/// A count as History's video shows it (Trish, 53232): exact with a comma
/// under 10,000 ("1,204"), then "12.4K", "124K", "2.3M", "23M", "1.2B",
/// "12B", a whole number without ".0".
String compactCount(int n) {
  if (n < 10000) return _grouped(n);
  const units = [(1e3, 'K'), (1e6, 'M'), (1e9, 'B')];
  var u = n < 1e6
      ? 0
      : n < 1e9
      ? 1
      : 2;
  while (true) {
    final (size, letter) = units[u];
    final v = n / size;
    // K has a decimal under 100, M and B under 10.
    final decimals = v < (u == 0 ? 100 : 10) ? 1 : 0;
    final shown = decimals == 1 ? (v * 10).round() / 10 : v.roundToDouble();
    // Rounded up to the next unit's start: "1M", not "1000K".
    if (shown >= 1000 && u < units.length - 1) {
      u++;
      continue;
    }
    final text = shown == shown.roundToDouble()
        ? '${shown.toInt()}'
        : shown.toStringAsFixed(1);
    return '$text$letter';
  }
}

/// [n] and its word: "1 message", "0 messages", "12.4K messages".
String countOf(int n, String one, String many) =>
    '${compactCount(n)} ${n == 1 ? one : many}';

/// "1,204".
String _grouped(int n) {
  final digits = '$n';
  final out = StringBuffer();
  for (var i = 0; i < digits.length; i++) {
    if (i > 0 && (digits.length - i) % 3 == 0) out.write(',');
    out.write(digits[i]);
  }
  return out.toString();
}

/// One frame of the video, at its size as laid out (history-video.md §3):
/// at the top of its [ReplayShape.safe] box the project's name, the date
/// and the numbers; at its foot the watermark; the Map fitted between
/// them; and, at its start and end, the end card over the dimmed team.
/// Only the grid runs to the frame's edges.
class ReplayStage extends StatelessWidget {
  const ReplayStage({
    super.key,
    required this.video,
    required this.shape,
    required this.privacy,
    required this.person,
  });

  final ReplayVideo video;
  final ReplayShape shape;
  final ReplayPrivacy privacy;
  final Person person;

  // The words' sizes, the same in every shape (half the pixels'): bigger
  // than the app's, since a 1080-wide video shows about 390 points wide on
  // a phone (Lucy).
  static const _sans = TextStyles.caption;
  static const _date = 32.0;

  /// The date shrinks to this at the least, never cut.
  static const _dateLeast = 26.0;
  static const _dateLine = _date * 1.15;
  static const _named = 17.0;
  static const _namedLine = _named * 1.3;
  static const _stats = 20.0;
  static const _statsLine = _stats * 1.3;
  static const _mark = 22.0;
  static const _words = 16.0;

  /// The watermark's row: its mark, or its words' line when taller.
  static const _markRow = _words * 1.45 > _mark ? _words * 1.45 : _mark;

  /// The Map keeps this clear of the words above and below it.
  static const _clear = 12.0;

  /// How much larger than life a small team may be drawn, so its names
  /// read on a phone rather than as a postage stamp (Lucy 53709).
  static const _most = 2.5;

  /// The camera's view fitted into [area]: a big team smaller, a small one
  /// larger, up to [_most].
  @visibleForTesting
  static Matrix4 fit(Rect camera, Rect area) => _fit(camera, area);

  static Matrix4 _fit(Rect camera, Rect area, {double most = _most}) {
    final scale = math.min(
      most,
      math.min(
        area.width / math.max(1, camera.width),
        area.height / math.max(1, camera.height),
      ),
    );
    return Matrix4.identity()
      ..translateByDouble(
        area.center.dx - camera.center.dx * scale,
        area.center.dy - camera.center.dy * scale,
        0,
        1,
      )
      ..scaleByDouble(scale, scale, 1, 1);
  }

  // A highlight's line (56 and 34 pixels) and how far it rises in; it
  // shrinks to [_lineLeast] when it's too wide.
  static const _line = 28.0;
  static const _lineLeast = 22.0;
  static const _lineDate = 17.0;
  static const _lineRise = 8.0;

  /// A tall frame's board runs this close to its sides; under its card,
  /// the team sits in [_tallBand], whose foot fades out over [_tallFade].
  static const _tallMargin = 24.0;
  static const _tallBand = Rect.fromLTRB(24, 635, 516, 720);
  static const _tallFade = 12.0;

  /// Pushed in on a highlight, the board fades out over this much toward
  /// the words above and below it, to nothing [_clear] from them, rather
  /// than ending in a hard cut.
  static const _edgeFade = 16.0;

  /// [child], [height] tall, the board's area inside it [_clear] from each
  /// end. Under a tall frame's card ([band]) the area's last [_tallFade]
  /// fades out, and nothing shows below it; pushed in on a highlight
  /// ([push]) its top and bottom fade out over [_edgeFade].
  static Widget _faded({
    required double band,
    required double push,
    required double height,
    required Widget child,
  }) {
    if (band <= 0 && push <= 0) return child;
    double ramp(double y, double from, double to) =>
        ((y - from) / (to - from)).clamp(0.0, 1.0);
    double alpha(double y) {
      final banded =
          1 -
          band * ramp(y, height - 2 * _clear - _tallFade, height - 2 * _clear);
      final edged =
          1 -
          push *
              (1 -
                  math.min(
                    ramp(y, _clear, _clear + _edgeFade),
                    1 - ramp(y, height - _clear - _edgeFade, height - _clear),
                  ));
      return math.min(banded, edged);
    }

    final stops = {
      for (final y in [
        0.0,
        _clear,
        _clear + _edgeFade,
        height - 2 * _clear - _tallFade,
        height - 2 * _clear,
        height - _clear - _edgeFade,
        height - _clear,
        height,
      ])
        y.clamp(0.0, height),
    }.toList()..sort();
    return ShaderMask(
      blendMode: BlendMode.dstIn,
      shaderCallback: (bounds) => LinearGradient(
        begin: Alignment.topCenter,
        end: Alignment.bottomCenter,
        colors: [
          for (final y in stops) Color.fromRGBO(255, 255, 255, alpha(y)),
        ],
        stops: [for (final y in stops) y / height],
      ).createShader(bounds),
      child: child,
    );
  }

  /// In a highlight, its agents are framed this clear of the board's
  /// edges, and drawn at most [_pushMost] times as large as at rest.
  static const _pushClear = 20.0;
  static const _pushMost = 2.2;

  /// The camera's view fitted into [area] (with [_clear] round it), pushed
  /// in on what [shown] frames as far as it goes: never smaller than at
  /// rest, nor more than [_pushMost] times as large.
  static Matrix4 _pushed(Rect camera, Rect area, ReplayShown? shown) {
    final fitted = area.deflate(_clear);
    final frame = shown?.highlight.frame;
    if (shown == null || frame == null || shown.push <= 0) {
      return _fit(camera, fitted);
    }
    double scaleOf(Rect view, Rect into) => math.min(
      into.width / math.max(1, view.width),
      into.height / math.max(1, view.height),
    );
    final rest = math.min(_most, scaleOf(camera, fitted));
    final close = scaleOf(
      frame,
      area.deflate(_pushClear),
    ).clamp(rest, _pushMost * rest);
    Rect view(Offset center, double scale) => Rect.fromCenter(
      center: center,
      width: fitted.width / scale,
      height: fitted.height / scale,
    );
    return _fit(
      Rect.lerp(
        view(camera.center, rest),
        view(frame.center, close),
        shown.push,
      )!,
      fitted,
      most: double.infinity,
    );
  }

  @visibleForTesting
  static Matrix4 pushedFit(Rect camera, Rect area, ReplayShown? shown) =>
      _pushed(camera, area, shown);

  /// A highlight's line, at the size that fits [width], and its date
  /// under it with Dates on.
  ({Widget widget, double height}) _highlightLine(
    BuildContext context,
    ReplayHighlight highlight,
    double width,
  ) {
    final palette = Palette.of(context);
    final words = replayHighlightWords(
      highlight,
      video,
      privacy,
      h24: MediaQuery.maybeAlwaysUse24HourFormatOf(context) ?? true,
    );
    final style = _sans.copyWith(
      fontSize: _line,
      height: 1.15,
      fontWeight: FontWeight.w600,
      color: palette.text,
    );
    final painter = TextPainter(
      text: TextSpan(text: words.line, style: style),
      textDirection: TextDirection.ltr,
      textScaler: TextScaler.noScaling,
      maxLines: 1,
    )..layout();
    final size = painter.width <= width ? _line : _lineLeast;
    painter.dispose();
    final date = words.date;
    return (
      widget: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(
            words.line,
            maxLines: 1,
            softWrap: false,
            style: style.copyWith(fontSize: size),
          ),
          if (date != null)
            Text(
              date,
              maxLines: 1,
              softWrap: false,
              style: _sans.copyWith(
                fontSize: _lineDate,
                height: 1.3,
                fontWeight: FontWeight.w500,
                color: palette.textMuted,
              ),
            ),
        ],
      ),
      height: size * 1.15 + (date == null ? 0 : _lineDate * 1.3),
    );
  }

  /// The agents' cards a message just reached, where they are (on the
  /// board) and how strongly each lights up.
  List<(Rect, double)> _flashes(BoardStill still) {
    final shown = {
      for (final chip in still.chips) chip.chip: (chip.rect, chip.opacity),
    };
    // Each card once, as the latest to reach it lights it.
    final latest = <int, double>{};
    for (final tick in video.arrivals) {
      latest[tick.chip] = math.min(latest[tick.chip] ?? 1, tick.age);
    }
    return [
      for (final MapEntry(key: chip, value: age) in latest.entries)
        if (shown[chip] case (final rect, final opacity)?
            when video.scene.chips[chip].chip.node.kind ==
                MapNodeKind.MAP_NODE_KIND_AGENT)
          (rect, opacity * (1 - age)),
    ];
  }

  /// The date's words and size for the whole video, decided once from its
  /// first and last moments, so they never change while it plays: the
  /// weekday dropped first when it's too wide, then smaller, to
  /// [_dateLeast] at the least.
  ({bool short, double size}) _dateFit(
    BuildContext context,
    TextStyle style,
    double room,
  ) {
    final ends = [video.from, video.end];
    double widest(bool short, double size) {
      var widest = 0.0;
      for (final t in ends) {
        final painter = TextPainter(
          text: TextSpan(
            text: historyWhen(context, t, short: short),
            style: style.copyWith(fontSize: size),
          ),
          textDirection: Directionality.of(context),
          textScaler: TextScaler.noScaling,
          maxLines: 1,
        )..layout();
        widest = math.max(widest, painter.width);
        painter.dispose();
      }
      return widest;
    }

    if (widest(false, _date) <= room) return (short: false, size: _date);
    final short = widest(true, _date);
    if (short <= room) return (short: true, size: _date);
    return (
      short: true,
      size: math.max(_dateLeast, (_date * room / short).floorToDouble()),
    );
  }

  /// The end card's words, as [privacy] allows: the period, the figures
  /// and how many worked at once (Trish's words). Never a name.
  ({String period, List<(String, String)> figures, String atOnce})
  _cardWords() {
    final project = video.video.project;
    final box = project == null || !privacy.projects
        ? -1
        : video.scene.projectBox(project);
    final when = switch (video.period) {
      ReplayPeriod.today => 'Today',
      ReplayPeriod.week => 'This week',
      ReplayPeriod.all when privacy.dates =>
        'Since ${replayDays(video.from, video.from)}',
      ReplayPeriod.all => () {
        final days = math.max(1, replayDay(video.from, video.end));
        return days == 1 ? 'In 1 day' : 'In ${_grouped(days)} days';
      }(),
    };
    final period = box < 0
        ? when
        : '${video.scene.boxes[box].box.label} · $when';
    final (:agents, :atOnce) = video.worked;
    final messages = video.mostMessages;
    final tokens = video.tokensSince(video.end);
    return (
      period: period,
      figures: [
        (captionCount(agents), agents == 1 ? 'agent worked' : 'agents worked'),
        (captionCount(messages), messages == 1 ? 'message' : 'messages'),
        if (tokens != null)
          (captionCount(tokens), tokens == 1 ? 'token' : 'tokens'),
      ],
      atOnce: atOnce >= 2 ? 'Up to ${captionCount(atOnce)} at once' : '',
    );
  }

  /// How much the top block shows: it comes in once the card's lines have
  /// gone, and goes before they come back, so the two never show over each
  /// other.
  double _topShows() {
    final at = video.at;
    return switch (video.part) {
      ReplayPart.cover || ReplayPart.card => 0,
      ReplayPart.peak => Curves.easeOut.transform(
        ((at - _topIn) / (ReplayVideo.rewindAt - _topIn)).clamp(0.0, 1.0),
      ),
      ReplayPart.rewind || ReplayPart.replay => 1,
      ReplayPart.toCard =>
        1 -
            ((at - (video.seconds - ReplayVideo.cardFor)) / _topOut).clamp(
              0.0,
              1.0,
            ),
    };
  }

  static const _topIn = 1.3;
  static const _lineOut = 0.18;
  static const _lineIn = 0.3;
  static const _topOut = 0.15;

  /// Toward the end, the team dims this long before the card's lines come
  /// in, so no line shows over the bright team.
  static const _dimLead = 0.2;

  /// How dim the team is under the card, 0 to 1: as the card shows, but
  /// toward the end all of it within [_dimLead], before the lines come.
  double _dim() {
    if (video.part != ReplayPart.toCard) return video.card;
    final from = video.seconds - ReplayVideo.cardFor;
    return Curves.easeOut.transform(
      ((video.at - from) / _dimLead).clamp(0.0, 1.0),
    );
  }

  /// How much of the card's line [j] of [n] shows, and how far below its
  /// place it is: on the peak they go out and up, the last first; toward
  /// the end they rise in, the first first.
  ({double opacity, double dy}) _lineAt(int j, int n) {
    final at = video.at;
    switch (video.part) {
      case ReplayPart.cover || ReplayPart.card:
        return (opacity: 1, dy: 0);
      case ReplayPart.peak:
        // All gone by [_topIn], however many lines: words never show over
        // the top block's.
        final stagger = n < 2
            ? 0.0
            : math.min(
                0.06,
                (_topIn - ReplayVideo.peakAt - _lineOut) / (n - 1),
              );
        final start = ReplayVideo.peakAt + stagger * (n - 1 - j);
        final f = Curves.easeIn.transform(
          ((at - start) / _lineOut).clamp(0.0, 1.0),
        );
        return (opacity: 1 - f, dy: -12 * f);
      case ReplayPart.toCard:
        // Only once the top block has gone and the team has dimmed, all
        // in by the card's.
        final stagger = n < 2
            ? 0.0
            : math.min(
                0.08,
                (ReplayVideo.cardEntrance - _dimLead - _lineIn) / (n - 1),
              );
        final start =
            video.seconds - ReplayVideo.cardFor + _dimLead + stagger * j;
        final f = Curves.easeOut.transform(
          ((at - start) / _lineIn).clamp(0.0, 1.0),
        );
        return (opacity: f, dy: 12 * (1 - f));
      case ReplayPart.rewind || ReplayPart.replay:
        return (opacity: 0, dy: 0);
    }
  }

  @override
  Widget build(BuildContext context) => MediaQuery(
    // Always dark: the comets' glow turns to mud on a light canvas, and
    // the cover looks the same for everyone.
    data: MediaQuery.of(context).copyWith(
      textScaler: TextScaler.noScaling,
      disableAnimations: true,
      platformBrightness: Brightness.dark,
    ),
    child: Builder(builder: _frame),
  );

  Widget _frame(BuildContext context) {
    final palette = Palette.of(context);
    final size = shape.logical;
    final safe = shape.safe;
    final frame = video.frame;
    final still = video.still;
    final camera = video.camera;
    if (frame == null || still == null || camera == null) {
      return SizedBox.fromSize(
        size: size,
        child: ColoredBox(color: palette.canvas),
      );
    }
    final t = video.time;
    final day = replayDay(video.timeline.start, t);
    final messages = video.messages;
    final tokens = video.tokensSince(t);
    // One project's video names it only when projects are named.
    final project = video.video.project;
    final box = project == null || !privacy.projects
        ? -1
        : video.scene.projectBox(project);
    final projectName = box < 0 ? null : video.scene.boxes[box].box.label;
    const tabular = [ui.FontFeature.tabularFigures()];
    final named = _sans.copyWith(
      fontSize: _named,
      height: 1.3,
      color: palette.textMuted,
    );
    final dateStyle = _sans.copyWith(
      fontSize: _date,
      height: 1.15,
      fontWeight: FontWeight.w600,
      color: palette.text,
      fontFeatures: tabular,
    );
    final fit = privacy.dates && video.period == ReplayPeriod.all
        ? _dateFit(context, dateStyle, safe.width)
        : (short: false, size: _date);
    final card = video.card;
    final top = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (projectName != null)
          SizedBox(
            height: _namedLine,
            child: Text(
              projectName,
              maxLines: 1,
              softWrap: false,
              overflow: TextOverflow.ellipsis,
              style: named,
            ),
          ),
        SizedBox(
          height: _dateLine,
          child: Align(
            alignment: Alignment.centerLeft,
            child: Text(
              switch ((video.period, privacy.dates)) {
                (ReplayPeriod.all, true) => historyWhen(
                  context,
                  t,
                  short: fit.short,
                ),
                (ReplayPeriod.all, false) => 'Day ${math.max(1, day)}',
                (_, true) => replayDays(
                  video.from,
                  math.min(
                    video.end,
                    video.now.millisecondsSinceEpoch.toDouble(),
                  ),
                ),
                (final period, false) => period.title,
              },
              maxLines: 1,
              softWrap: false,
              style: dateStyle.copyWith(fontSize: fit.size),
            ),
          ),
        ),
        const SizedBox(height: Space.xs),
        ReplayStats(
          working: video.shownWorking,
          agents: video.shownAgents,
          messages: messages,
          tokens: tokens,
          lines: shape.statLines,
          strong: palette.text,
          style: _sans.copyWith(
            fontSize: _stats,
            height: 1.3,
            fontWeight: FontWeight.w500,
            color: palette.textMuted,
            fontFeatures: tabular,
          ),
        ),
      ],
    );
    final topHeight =
        (projectName != null ? _namedLine : 0) +
        _dateLine +
        Space.xs +
        _statsLine * shape.statLines;
    const footHeight = _markRow;
    // A highlight's line, over the watermark: the board makes room for it.
    final shown = video.highlight;
    final line = shown == null
        ? null
        : _highlightLine(context, shown.highlight, safe.width);
    final lineRoom = line == null ? 0.0 : (line.height + _clear) * shown!.line;
    // Only the words keep to the box: in a tall frame the board, being
    // picture, runs nearly the frame's width, under the app's buttons.
    final tall = shape == ReplayShape.vertical;
    final replayArea = Rect.fromLTRB(
      tall ? _tallMargin : safe.left,
      safe.top + topHeight + _clear,
      tall ? size.width - _tallMargin : safe.right,
      safe.bottom - footHeight - _clear - lineRoom,
    );
    // Where the team sits under the card: behind its words; in a wide
    // frame to their right; in a tall one in a band under the box, above
    // where the apps put their captions.
    final cardArea = switch (shape) {
      ReplayShape.wide => Rect.fromLTRB(
        safe.left + safe.width * 0.4,
        safe.top,
        safe.right,
        safe.bottom - footHeight - _clear,
      ),
      ReplayShape.vertical => _tallBand.inflate(_clear),
      _ => replayArea,
    };
    final transform = _pushed(
      camera,
      Rect.lerp(replayArea, cardArea, card)!,
      shown,
    );
    final dimmed = shape == ReplayShape.vertical ? 0.4 : 0.26;
    final dim = _dim();
    final scrim = shape == ReplayShape.vertical ? 0.0 : 0.35 * dim;
    final words = _cardWords();
    final lines = 1 + words.figures.length + (words.atOnce.isEmpty ? 0 : 1);
    // The board between the words: it never runs under them, the comets
    // over it at their own size whatever the camera. A tall frame's team
    // goes from its band under the card to the board and back by fading,
    // never across the watermark between them.
    final boards = <({Rect area, double opacity, double band})>[
      if (!tall)
        (
          area: Rect.lerp(replayArea, cardArea, card)!,
          opacity: 1 - (1 - dimmed) * dim,
          band: 0,
        )
      else ...[
        if (dim < 1) (area: replayArea, opacity: 1 - dim, band: 0),
        if (dim > 0) (area: cardArea, opacity: dimmed * dim, band: 1),
      ],
    ];
    Widget board(({Rect area, double opacity, double band}) layer) {
      final area = layer.area;
      final transform = Matrix4.translationValues(0, _clear - area.top, 0)
        ..multiply(_pushed(camera, area, shown));
      return Positioned(
        left: 0,
        top: area.top - _clear,
        width: size.width,
        height: area.height + 2 * _clear,
        child: _faded(
          band: layer.band,
          push: shown?.push ?? 0,
          height: area.height + 2 * _clear,
          child: ClipRect(
            child: Opacity(
              opacity: layer.opacity,
              child: Stack(
                fit: StackFit.expand,
                children: [
                  Transform(
                    transform: transform,
                    child: OverflowBox(
                      alignment: Alignment.topLeft,
                      minWidth: video.scene.layout.size.width,
                      maxWidth: video.scene.layout.size.width,
                      minHeight: video.scene.layout.size.height,
                      maxHeight: video.scene.layout.size.height,
                      child: HistoryBoard(
                        controller: video.video,
                        frame: frame,
                        person: person,
                        still: still,
                      ),
                    ),
                  ),
                  CustomPaint(
                    painter: _Comets(
                      comets: video.comets,
                      flashes: _flashes(still),
                      transform: transform,
                      activity: video.activity,
                      card: dim,
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      );
    }

    return SizedBox.fromSize(
      size: size,
      child: ClipRect(
        child: Stack(
          children: [
            Positioned.fill(child: ColoredBox(color: palette.canvas)),
            Positioned.fill(
              child: CustomPaint(
                painter: MapGridPainter(transform, palette.hairline),
              ),
            ),
            for (final layer in boards) board(layer),
            if (scrim > 0)
              Positioned.fill(
                child: ColoredBox(
                  color: palette.canvas.withValues(alpha: scrim),
                ),
              ),
            if (_topShows() > 0)
              Positioned(
                left: safe.left,
                top: safe.top,
                width: safe.width,
                child: Opacity(opacity: _topShows(), child: top),
              ),
            if (card > 0)
              Positioned(
                left: safe.left,
                top: safe.top,
                width: safe.width,
                child: _EndCard(
                  period: words.period,
                  figures: words.figures,
                  atOnce: words.atOnce,
                  stacked: shape == ReplayShape.vertical,
                  width: safe.width,
                  line: (j) => _lineAt(j, lines),
                ),
              ),
            if (line != null && shown!.line > 0)
              Positioned(
                left: safe.left,
                top:
                    safe.bottom -
                    footHeight -
                    _clear -
                    line.height +
                    _lineRise * (1 - shown.rise),
                width: safe.width,
                child: Opacity(opacity: shown.line, child: line.widget),
              ),
            Positioned(
              left: safe.left,
              top: safe.bottom - footHeight,
              width: safe.width,
              height: footHeight,
              child: const Align(
                alignment: Alignment.centerLeft,
                child: ReplayWatermark(mark: _mark, words: _words),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// A highlight's line and, with Dates on, when it was: "Tue 26 Nov, 2 PM"
/// for an hour, "Tue 26 Nov" for a day. Never anyone's
/// name; a project's only with Project names on.
({String line, String? date}) replayHighlightWords(
  ReplayHighlight highlight,
  ReplayVideo video,
  ReplayPrivacy privacy, {
  bool h24 = true,
}) {
  final count = captionCount(highlight.count);
  final line = switch (highlight.moment) {
    ReplayMoment.atOnce => '$count agents at once',
    ReplayMoment.joined =>
      '$count new agents in '
          '${video.period == ReplayPeriod.today ? 'an hour' : 'a day'}',
    ReplayMoment.connected => 'Connected to another Claktory',
    ReplayMoment.project => () {
      final name = privacy.projects
          ? video.scene.boxes[highlight.box].box.label
          : '';
      final named = 'New project: $name';
      // One line of 28 at the most.
      return name.isEmpty || named.length > 28 ? 'A new project starts' : named;
    }(),
  };
  if (!privacy.dates) return (line: line, date: null);
  const weekdays = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
  final at = DateTime.fromMillisecondsSinceEpoch(highlight.at.round());
  final year = at.year == clock.now().year ? '' : ' ${at.year}';
  final day =
      '${weekdays[at.weekday - 1]} ${at.day} ${_months[at.month - 1]}$year';
  if (highlight.byDay) return (line: line, date: day);
  final hour = h24
      ? '${'${at.hour}'.padLeft(2, '0')}:00'
      : '${at.hour % 12 == 0 ? 12 : at.hour % 12} ${at.hour < 12 ? 'AM' : 'PM'}';
  return (line: line, date: '$day, $hour');
}

/// The messages in flight as comets, drawn over the board at their own size
/// whatever the camera: a white core, a blue trail tapering behind it
/// along its way, added up where they cross, so a busy stretch surges,
/// with a glow over the trails as busy as the moment is and a small halo
/// round each core: the light comes from the trails. On the card, dimmed
/// with the team, with no glow or halo. The agents' cards they reach light
/// up for a moment, in their own shape.
class _Comets extends CustomPainter {
  _Comets({
    required this.comets,
    required this.flashes,
    required this.transform,
    required this.activity,
    required this.card,
  });

  final List<Pulse> comets;
  final List<(Rect, double)> flashes;
  final Matrix4 transform;
  final double activity;
  final double card;

  // The sizes at 1080 pixels, in the video's points (half).
  static const _core = 0.75;
  static const _halo = 3.5;
  static const _trail = 2.0;
  static const _shortest = 28.0;

  /// On one way, a comet this close behind another isn't drawn: closer,
  /// a busy short way would be one solid bar.
  static const _apart = 6.0;
  static const _segments = 16;

  static const _head = Color(0xFF4D8FFF);
  static const _tail = Color(0xFF2F6FEB);

  @override
  void paint(Canvas canvas, Size size) {
    // The board is only scaled and moved, never turned.
    final scale = transform.entry(0, 0);
    Offset place(Offset at) => MatrixUtils.transformPoint(transform, at);
    for (final (rect, strength) in flashes) {
      canvas.drawRRect(
        RRect.fromRectAndRadius(
          MatrixUtils.transformRect(transform, rect),
          Radius.circular(Radii.control * scale),
        ),
        Paint()..color = _head.withValues(alpha: 0.3 * strength),
      );
    }
    if (comets.isEmpty) return;
    // Brighter as it gets busier, the same on the card at either end.
    final bright = ui.lerpDouble(0.8 + 0.2 * activity, 1, card)!;
    final positions = <Offset>[];
    final colors = <Color>[];
    final heads = <Offset>[];
    final strengths = <double>[];
    final ahead = Map<Object, Offset>.identity();
    for (final comet in [...comets]..sort((a, b) => b.at.compareTo(a.at))) {
      final head = place(comet.point);
      final before = ahead[comet.route];
      if (before != null && (before - head).distance < _apart) continue;
      ahead[comet.route] = head;
      final route = comet.route;
      final strength = comet.quiet ? 0.55 : 1.0;
      heads.add(head);
      strengths.add(strength);
      final length = route.length * scale;
      if (length <= 0) continue;
      final trail = math.max(0.18, _shortest / length);
      // Along its way behind it, the head first.
      final points = <Offset>[];
      final along = <double>[];
      for (var k = 0; k <= _segments; k++) {
        final f = k / _segments;
        final at = comet.at - trail * f;
        if (at < 0) {
          points.add(place(route.at(0)));
          along.add(f);
          break;
        }
        points.add(place(route.at(at)));
        along.add(f);
      }
      for (var k = 0; k + 1 < points.length; k++) {
        final a = points[k];
        final b = points[k + 1];
        final d = b - a;
        if (d.distance < 0.01) continue;
        final side = Offset(-d.dy, d.dx) / d.distance;
        Color tint(double f) => Color.lerp(
          _head,
          _tail,
          f,
        )!.withValues(alpha: 0.95 * (1 - f) * strength * bright);
        final wa = _trail * (1 - along[k]) / 2;
        final wb = _trail * (1 - along[k + 1]) / 2;
        final ca = tint(along[k]);
        final cb = tint(along[k + 1]);
        positions.addAll([
          a + side * wa,
          a - side * wa,
          b + side * wb,
          a - side * wa,
          b - side * wb,
          b + side * wb,
        ]);
        colors.addAll([ca, ca, cb, ca, cb, cb]);
      }
    }
    final trails = positions.isEmpty
        ? null
        : ui.Vertices(ui.VertexMode.triangles, positions, colors: colors);
    final add = Paint()..blendMode = BlendMode.plus;
    if (trails != null) {
      canvas.drawVertices(trails, BlendMode.dst, add);
      if (card < 1) {
        // The glow: the trails again, blurred, 6 to 14 pixels.
        final sigma = (6 + 8 * activity) / 2;
        canvas.saveLayer(
          null,
          Paint()
            ..imageFilter = ui.ImageFilter.blur(sigmaX: sigma, sigmaY: sigma)
            ..color = Color.fromRGBO(
              255,
              255,
              255,
              (0.35 + 0.25 * activity) * (1 - card),
            )
            ..blendMode = BlendMode.plus,
        );
        canvas.drawVertices(trails, BlendMode.dst, add);
        canvas.restore();
      }
      trails.dispose();
    }
    if (card < 1) {
      for (var i = 0; i < heads.length; i++) {
        final alpha = 0.4 * strengths[i] * (1 - card);
        canvas.drawCircle(
          heads[i],
          _halo,
          Paint()
            ..blendMode = BlendMode.screen
            ..shader = ui.Gradient.radial(heads[i], _halo, [
              const Color(0xFF8DB6FF).withValues(alpha: alpha),
              const Color(0x008DB6FF),
            ]),
        );
      }
    }
    for (var i = 0; i < heads.length; i++) {
      canvas.drawCircle(
        heads[i],
        _core,
        Paint()
          ..blendMode = BlendMode.plus
          ..color = Color.fromRGBO(255, 255, 255, strengths[i]),
      );
    }
  }

  @override
  bool shouldRepaint(_Comets old) =>
      old.comets != comets ||
      old.flashes != flashes ||
      old.transform != transform ||
      old.activity != activity ||
      old.card != card;
}

/// The end card's words, which are also the video's cover: the period,
/// then the figures in large type, then how many worked at once, all on
/// one left edge. The figures take the largest size, from 56 down to 32,
/// at which the widest fits; in a tall frame each number stands over its
/// unit instead.
class _EndCard extends StatelessWidget {
  const _EndCard({
    required this.period,
    required this.figures,
    required this.atOnce,
    required this.stacked,
    required this.width,
    required this.line,
  });

  final String period;
  final List<(String, String)> figures;
  final String atOnce;
  final bool stacked;
  final double width;
  final ({double opacity, double dy}) Function(int line) line;

  static const _period = 20.0;
  static const _largest = 56.0;
  static const _least = 32.0;
  static const _stackedNumber = 60.0;
  static const _stackedUnit = 20.0;
  static final _fitted = <(String, double), double>{};

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    const sans = TextStyles.caption;
    final number = sans.copyWith(
      fontWeight: FontWeight.w600,
      color: palette.text,
      height: 1.08,
    );
    final unit = sans.copyWith(
      fontWeight: FontWeight.w500,
      color: palette.textMuted,
      height: 1.08,
    );
    TextSpan figure((String, String) it, double size) => TextSpan(
      children: [
        TextSpan(
          text: it.$1,
          style: number.copyWith(fontSize: size),
        ),
        TextSpan(
          text: ' ${it.$2}',
          style: unit.copyWith(fontSize: size),
        ),
      ],
    );
    double widest(double size) {
      var most = 0.0;
      for (final it in figures) {
        final painter = TextPainter(
          text: figure(it, size),
          textDirection: Directionality.of(context),
          textScaler: TextScaler.noScaling,
          maxLines: 1,
        )..layout();
        most = math.max(most, painter.width);
        painter.dispose();
      }
      return most;
    }

    // Measured once: the card shows for many frames.
    final size = stacked
        ? _largest
        : _fitted.putIfAbsent((figures.join(), width), () {
            var size = _largest;
            while (size > _least && widest(size) > width) {
              size -= 1;
            }
            return size;
          });
    Widget shown(int j, Widget child) {
      final (:opacity, :dy) = line(j);
      return Opacity(
        opacity: opacity.clamp(0.0, 1.0),
        child: Transform.translate(offset: Offset(0, dy), child: child),
      );
    }

    final figureSize = stacked ? _stackedNumber : size;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        shown(
          0,
          Text(
            period,
            maxLines: 1,
            softWrap: false,
            overflow: TextOverflow.ellipsis,
            style: sans.copyWith(
              fontSize: _period,
              fontWeight: FontWeight.w500,
              color: palette.textMuted,
            ),
          ),
        ),
        const SizedBox(height: 11),
        for (final (k, it) in figures.indexed)
          shown(
            1 + k,
            stacked
                ? Padding(
                    padding: EdgeInsets.only(top: k == 0 ? 0 : 10),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          it.$1,
                          maxLines: 1,
                          softWrap: false,
                          style: number.copyWith(fontSize: _stackedNumber),
                        ),
                        Text(
                          it.$2,
                          maxLines: 1,
                          softWrap: false,
                          style: unit.copyWith(fontSize: _stackedUnit),
                        ),
                      ],
                    ),
                  )
                : Text.rich(figure(it, size), maxLines: 1, softWrap: false),
          ),
        if (atOnce.isNotEmpty) ...[
          const SizedBox(height: 13),
          shown(
            1 + figures.length,
            Text(
              atOnce,
              maxLines: 1,
              softWrap: false,
              style: sans.copyWith(
                fontSize: figureSize * 0.46,
                fontWeight: FontWeight.w500,
                color: palette.link,
              ),
            ),
          ),
        ],
      ],
    );
  }
}

/// The video's numbers under its date: "4 of 23 agents working", then
/// "1,204 messages · 2.3M tokens" on a line of its own in a social
/// network's narrow box ([lines] 2), or after it on one line. Every
/// number is left-aligned with ordinary spaces, so a line moves only when
/// a number gains or loses a digit; the working count, the one that goes
/// up and down, in [strong].
class ReplayStats extends StatelessWidget {
  const ReplayStats({
    super.key,
    required this.working,
    required this.agents,
    required this.messages,
    this.tokens,
    this.lines = 1,
    required this.style,
    this.strong,
  });

  final int working;
  final int agents;
  final int messages;

  /// The tokens used so far, after the messages; null where the Claktory
  /// doesn't count them for History.
  final int? tokens;
  final int lines;
  final TextStyle style;

  /// The working count's colour; the style's when null.
  final Color? strong;

  @override
  Widget build(BuildContext context) {
    Widget text(String text, {Color? color}) => Text(
      text,
      maxLines: 1,
      softWrap: false,
      textScaler: TextScaler.noScaling,
      style: color == null ? style : style.copyWith(color: color),
    );
    const dot = ' · ';
    final team = [
      text(compactCount(working), color: strong),
      text(
        ' of ${compactCount(agents)} '
        '${agents == 1 ? 'agent' : 'agents'} working',
      ),
    ];
    final tokens = this.tokens;
    final talk = text(
      [
        countOf(messages, 'message', 'messages'),
        if (tokens != null) countOf(tokens, 'token', 'tokens'),
      ].join(dot),
    );
    // Clipped, never wrapped, should a box be narrower than its numbers.
    Widget line(List<Widget> parts) => ClipRect(
      child: SingleChildScrollView(
        scrollDirection: Axis.horizontal,
        physics: const NeverScrollableScrollPhysics(),
        child: Row(mainAxisSize: MainAxisSize.min, children: parts),
      ),
    );
    if (lines == 1) return line([...team, text(dot), talk]);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        line(team),
        line([talk]),
      ],
    );
  }
}

/// Whose video it is, at its foot: Claktory's mark, then "Made with
/// Claktory · claktory.com", legible but quiet (Matt, through Bruno 44277;
/// Trish's words, Bruno 46771: whoever watches it isn't its owner).
class ReplayWatermark extends StatelessWidget {
  const ReplayWatermark({super.key, this.mark = 20, this.words = 12});

  /// The mark's side and the words' size.
  final double mark;
  final double words;

  /// The app icon's colors: a white cog with a blue shadow on graphite.
  static const _graphite = Color(0xFF2A2D33);
  static const _blue = Color(0xFF2F6FEB);
  static const _white = Color(0xFFFFFFFF);

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final style = TextStyles.caption.copyWith(
      fontSize: words,
      color: palette.textMuted,
      fontWeight: FontWeight.w500,
    );
    // The icon's proportions at any size: a 14 cog in a 20 square.
    final unit = mark / 20;
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        Container(
          width: mark,
          height: mark,
          decoration: BoxDecoration(
            color: _graphite,
            borderRadius: BorderRadius.circular(5 * unit),
          ),
          child: Stack(
            children: [
              Positioned(
                left: 3.5 * unit,
                top: 3.5 * unit,
                width: 14 * unit,
                height: 14 * unit,
                child: const FittedBox(child: CogGlyph(color: _blue)),
              ),
              Positioned(
                left: 3 * unit,
                top: 3 * unit,
                width: 14 * unit,
                height: 14 * unit,
                child: const FittedBox(child: CogGlyph(color: _white)),
              ),
            ],
          ),
        ),
        const SizedBox(width: Space.s),
        // Smaller rather than cut, should its box be too narrow.
        Flexible(
          child: FittedBox(
            fit: BoxFit.scaleDown,
            alignment: Alignment.centerLeft,
            child: Text.rich(
              TextSpan(
                children: [
                  TextSpan(
                    text: 'Made with Claktory',
                    style: style.copyWith(color: palette.text),
                  ),
                  TextSpan(text: ' · claktory.com', style: style),
                ],
              ),
              maxLines: 1,
            ),
          ),
        ),
      ],
    );
  }
}

/// Opens the export sheet for [replay] (its events all in).
Future<void> showReplayExport(BuildContext context, HistoryController replay) =>
    showModal(
      context,
      (context, close) => ReplayExport(replay: replay, onClose: close),
    );

class ReplayExport extends StatefulWidget {
  const ReplayExport({super.key, required this.replay, required this.onClose});

  final HistoryController replay;
  final VoidCallback onClose;

  @override
  State<ReplayExport> createState() => _ReplayExportState();
}

class _ReplayExportState extends State<ReplayExport>
    with SingleTickerProviderStateMixin {
  var _length = ReplayLength.half;
  var _period = ReplayPeriod.all;
  var _privacy = const ReplayPrivacy();
  var _sound = true;

  /// Made once every event is in.
  ReplayVideo? _made;
  ReplayVideo get _video => _made!;
  late final Ticker _ticker;
  ReplayShape? _chosenShape;
  final _stage = GlobalKey();

  @override
  void initState() {
    super.initState();
    _ticker = createTicker(_tick);
    widget.replay.addListener(_loaded);
    replayJobs.addListener(_jobs);
    _loaded();
  }

  /// Once every event is in, the video can be made.
  void _loaded() {
    if (_made != null || !widget.replay.loaded) return;
    _made = ReplayVideo(widget.replay, length: _length, period: _period);
    if (mounted) setState(() {});
    _ticker.start();
  }

  /// X until another place is chosen, on every device: what Matt posts
  /// to, and square survives most feeds' previews (history-video.md §2).
  ReplayShape get _shape => _chosenShape ?? ReplayShape.x;

  /// A video being made finished, or went: this one can be made now.
  void _jobs() {
    if (mounted) setState(() {});
  }

  @override
  void dispose() {
    replayJobs.removeListener(_jobs);
    widget.replay.removeListener(_loaded);
    _ticker.dispose();
    _made?.dispose();
    super.dispose();
  }

  ShareWords get _words => ShareWords(_video.scene, _privacy);

  /// The preview plays the video as it will be, round and round.
  void _tick(Duration elapsed) {
    final i = (elapsed.inMicroseconds * replayFps ~/ 1000000) % _video.frames;
    if (i == _video.index) return;
    setState(() => _video.step(i, _words));
  }

  void _restart() {
    _made?.dispose();
    _made = ReplayVideo(widget.replay, length: _length, period: _period);
    _ticker
      ..stop()
      ..start();
  }

  /// Starts making the video in the background, from its first frame,
  /// and puts the sheet away: its progress, then where it's saved, show
  /// along the top of the window (export_job.dart).
  void _make() {
    replayJobs.start(
      ReplayJob(
        video: ReplayVideo(widget.replay, length: _length, period: _period),
        shape: _shape,
        privacy: _privacy,
        person: AppScope.of(context).workspace.workspace.person,
        media: MediaQuery.of(context),
        sound: _sound,
        style: DefaultTextStyle.of(context).style,
      ),
    );
    widget.onClose();
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final phone = isPhoneLayout(context);
    // One video at a time: while one is made, its progress shows along the
    // top of the window, and another waits for it.
    final busy = replayJobs.busy;
    // Nothing happened in the period chosen: nothing to make.
    final empty = _made?.empty ?? false;
    if (_made == null) {
      return FormFrame(
        title: 'Share replay',
        body: 'Loading the history…',
        fields: const [],
        error: null,
        submitLabel: 'Make video',
        onSubmit: null,
        onCancel: widget.onClose,
      );
    }
    final person = AppScope.of(context).workspace.workspace.person;
    final logical = _shape.logical;
    // As tall whatever it's made for, the wide shape's too, so changing
    // Made for leaves the sheet and its Make video where they were.
    final preview = SizedBox(
      height: phone ? null : 360,
      child: Center(
        child: ConstrainedBox(
          constraints: BoxConstraints(
            maxWidth: phone ? double.infinity : 360,
            maxHeight: phone ? 360 : 360,
          ),
          child: AspectRatio(
            aspectRatio: logical.width / logical.height,
            child: DecoratedBox(
              decoration: BoxDecoration(
                border: Border.all(color: palette.hairline),
                borderRadius: BorderRadius.circular(Radii.control),
              ),
              child: ClipRRect(
                borderRadius: BorderRadius.circular(Radii.control),
                child: FittedBox(
                  child: RepaintBoundary(
                    key: _stage,
                    child: ReplayStage(
                      video: _video,
                      shape: _shape,
                      privacy: _privacy,
                      person: person,
                    ),
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
    Widget toggle(String label, bool value, ValueChanged<bool> onChanged) =>
        Row(
          children: [
            Expanded(
              child: Text(
                label,
                style: type.body.copyWith(color: palette.text),
              ),
            ),
            const SizedBox(width: Space.m),
            Toggle(value: value, onChanged: onChanged, label: label),
          ],
        );
    Widget choice<T>(
      String label,
      T value,
      List<(T, String)> options,
      ValueChanged<T> onChanged,
    ) {
      final name = Text(label, style: type.body.copyWith(color: palette.text));
      final menu = Select<T>(
        value: value,
        options: [
          for (final (option, title) in options) SelectOption(option, title),
        ],
        onChanged: onChanged,
      );
      // At the largest text sizes the menu under its name, the width of
      // the sheet, so its choice reads whole (Zucchero's row 512).
      if (largeText(context)) {
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            name,
            const SizedBox(height: Space.xs),
            menu,
          ],
        );
      }
      return Row(
        children: [
          Expanded(child: name),
          const SizedBox(width: Space.m),
          // Room for "Instagram or LinkedIn feed".
          SizedBox(width: 220, child: menu),
        ],
      );
    }

    final fields = <Widget>[
      preview,
      choice<ReplayShape>('Made for', _shape, [
        for (final shape in ReplayShape.values) (shape, shape.title),
      ], (shape) => setState(() => _chosenShape = shape)),
      // As many lines as the longest caption, for the same reason.
      IndexedStack(
        index: _shape.index,
        children: [
          for (final shape in ReplayShape.values)
            Text(
              shape.caption,
              style: type.caption.copyWith(color: palette.textMuted),
            ),
        ],
      ),
      choice<ReplayLength>(
        'Length',
        _length,
        [for (final length in ReplayLength.values) (length, length.title)],
        (length) => setState(() {
          _length = length;
          _restart();
        }),
      ),
      toggle('Sound', _sound, (on) => setState(() => _sound = on)),
      choice<ReplayPeriod>(
        'Period',
        _period,
        [for (final period in ReplayPeriod.values) (period, period.title)],
        (period) => setState(() {
          _period = period;
          _restart();
        }),
      ),
      Text(
        'Only the shape of your team shows unless you turn more on. '
        'Secrets and the names of other Claktories never show.',
        style: type.caption.copyWith(color: palette.textMuted),
      ),
      Column(
        spacing: phone ? 0 : Space.s,
        children: [
          toggle(
            'Names',
            _privacy.names,
            (on) => setState(() => _privacy = _privacy.copyWith(names: on)),
          ),
          toggle(
            'Roles',
            _privacy.roles,
            (on) => setState(() => _privacy = _privacy.copyWith(roles: on)),
          ),
          toggle(
            'Project names',
            _privacy.projects,
            (on) => setState(() => _privacy = _privacy.copyWith(projects: on)),
          ),
          toggle(
            'Dates',
            _privacy.dates,
            (on) => setState(() => _privacy = _privacy.copyWith(dates: on)),
          ),
        ],
      ),
      if (!busy)
        Text(
          defaultTargetPlatform == TargetPlatform.macOS
              ? "It's made in the background and saved in $replayFolderName."
              : "It's made in the background and saved in Photos.",
          style: type.caption.copyWith(color: palette.textMuted),
        ),
    ];
    return FormFrame(
      title: 'Share replay',
      // Why Make video is greyed, at the top, where it shows without
      // scrolling on the smallest phone (Zucchero's row 662).
      body: busy
          ? "Another video is being made. You can make this one once it's "
                'done.'
          : empty
          ? switch (_period) {
              ReplayPeriod.today => 'Nothing has happened today yet.',
              ReplayPeriod.week => 'Nothing has happened this week.',
              ReplayPeriod.all => 'Nothing has happened yet.',
            }
          : null,
      fields: fields,
      error: null,
      submitLabel: 'Make video',
      onSubmit: busy || empty ? null : _make,
      onCancel: widget.onClose,
    );
  }
}

/// Zeroes the dates an MP4's header carries (when it was made and last
/// changed, in the movie's, each track's and each media's header), so the
/// file doesn't say when; the rest stays as it is.
Future<void> clearMp4Dates(File file) async {
  final raf = await file.open(mode: FileMode.append);
  try {
    final length = await raf.length();
    var at = 0;
    while (at + 8 <= length) {
      await raf.setPosition(at);
      final head = ByteData.sublistView(await raf.read(16));
      var size = head.getUint32(0);
      final type = String.fromCharCodes(head.buffer.asUint8List(4, 4));
      if (size == 1) size = head.getUint64(8);
      if (size == 0) size = length - at;
      if (size < 8) return;
      if (type == 'moov') {
        await raf.setPosition(at);
        final moov = await raf.read(size);
        clearMp4DatesIn(moov);
        await raf.setPosition(at);
        await raf.writeFrom(moov);
      }
      at += size;
    }
  } finally {
    await raf.close();
  }
}

/// [clearMp4Dates] on a box's bytes, in place.
@visibleForTesting
void clearMp4DatesIn(Uint8List box) {
  final data = ByteData.sublistView(box);
  void walk(int from, int end) {
    var at = from;
    while (at + 8 <= end) {
      var size = data.getUint32(at);
      final type = String.fromCharCodes(box.sublist(at + 4, at + 8));
      var header = 8;
      if (size == 1 && at + 16 <= end) {
        size = data.getUint64(at + 8);
        header = 16;
      }
      if (size == 0) size = end - at;
      if (size < header || at + size > end) return;
      switch (type) {
        case 'moov' || 'trak' || 'mdia':
          walk(at + header, at + size);
        case 'mvhd' || 'tkhd' || 'mdhd':
          final version = box[at + header];
          final dates = at + header + 4;
          final width = version == 1 ? 16 : 8;
          if (dates + width <= at + size) {
            box.fillRange(dates, dates + width, 0);
          }
      }
      at += size;
    }
  }

  walk(0, box.length);
}
