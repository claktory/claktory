import 'dart:async';
import 'dart:io';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:clock/clock.dart';
import 'package:factory_app/controls.dart'
    show Button, GlyphButton, Select, Toggle;
import 'package:factory_app/history/board.dart' show HistoryBoard;
import 'package:factory_app/history/controller.dart';
import 'package:factory_app/history/export.dart';
import 'package:factory_app/history/export_job.dart';
import 'package:factory_app/history/pulses.dart' show PulseKind;
import 'package:factory_app/history/routes.dart' show Routes;
import 'package:factory_app/history/scene.dart';
import 'package:factory_app/history/sound.dart';
import 'package:factory_app/history/timeline.dart';
import 'package:factory_app/history/view.dart';
import 'package:factory_app/identity.dart' show TextStyles;
import 'package:factory_app/map_layout.dart' show MapBoxKind, MapLayer;
import 'package:factory_app/panes.dart' show ExpandedPane, Pane;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:factory_app/share_files.dart' show debugSharesFolder;
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart'
    show OffsetLayer, RenderParagraph, RenderRepaintBoundary;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'ipad/as_ipad.dart';
import 'panes_test.dart' show leaf, row, snapshot, split;
import 'phone_sizes_test.dart' show loadGeist;
import 'map_fixture.dart';
import 'replay_fixture.dart';
import 'replay_test.dart' show bigOverview;

/// History's video export: what a share shows, the video's
/// frames, the file's dates, and the sheet that makes it.
void main() {
  HistoryController loaded() {
    final timeline = HistoryTimeline.of(fixtureOverview());
    final scene = HistoryScene.build(timeline);
    return HistoryController(_NoSource())
      ..timeline = timeline
      ..scene = scene
      ..log = (HistoryLog()..add(fixtureEvents()))
      ..loaded = true;
  }

  group('a share shows only the shape', () {
    final scene = HistoryScene.build(HistoryTimeline.of(fixtureOverview()));
    int chip(String id) => scene.chips.indexWhere((chip) => chip.id == id);
    int box(MapBoxKind kind) =>
        scene.boxes.indexWhere((box) => box.box.kind == kind);

    test('by default', () {
      final words = ShareWords(scene, const ReplayPrivacy());
      expect(words.chip(chip('agent:kai'), 'Kai', 'Backend'), ('Agent', ''));
      expect(words.chip(chip('agent:rivet'), 'Rivet', 'Admin'), ('Agent', ''));
      // A secret's name never shows.
      expect(words.chip(chip('secret:gh'), 'GitHub', ''), ('', ''));
      final project = box(MapBoxKind.project);
      expect(words.box(project), ('Project 1', ''));
      // Another Claktory, never named.
      expect(words.pad(0), '');
      // You, without your initials or colours.
      final you = Person(
        name: 'Matt',
        initials: 'MS',
        avatarFrom: '#112233',
        avatarTo: '#445566',
      );
      expect(words.person(you), Person());
      final names = ShareWords(scene, const ReplayPrivacy(names: true));
      expect(names.person(you), you);
      // A pipe, named only with names.
      expect(names.pad(0), scene.pads[0].label);
      expect(
        ShareWords(
          scene,
          const ReplayPrivacy(roles: true, projects: true),
        ).pad(0),
        '',
      );
    });

    test('with each turned on', () {
      final all = ShareWords(
        scene,
        const ReplayPrivacy(names: true, roles: true, projects: true),
      );
      expect(all.chip(chip('agent:kai'), 'Kai', 'Backend'), ('Kai', 'Backend'));
      expect(all.box(box(MapBoxKind.project)), ('App', ''));
      expect(all.chip(chip('secret:gh'), 'GitHub', ''), ('', ''));
      final roles = ShareWords(scene, const ReplayPrivacy(roles: true));
      expect(roles.chip(chip('agent:kai'), 'Kai', 'Backend'), ('Backend', ''));
      final names = ShareWords(scene, const ReplayPrivacy(names: true));
      expect(names.chip(chip('agent:kai'), 'Kai', 'Backend'), ('Kai', ''));
      // Never a path.
      for (var i = 0; i < scene.boxes.length; i++) {
        expect(all.box(i).$2, '');
      }
    });
  });

  test('the video fits its length: its card, the peak, the rewind, the '
      'replay from the start to the end, and its card again', () {
    final replay = loaded();
    final video = ReplayVideo(replay, length: ReplayLength.half);
    expect(video.frames, 30 * replayFps);
    final words = ShareWords(video.scene, const ReplayPrivacy());
    int frame(double seconds) => (seconds * replayFps).round();
    // The cover: the end card over the team as it ends.
    video.step(0, words);
    expect(video.part, ReplayPart.cover);
    expect(video.card, 1);
    expect(video.time, video.end);
    expect(video.messages, 6);
    video.step(frame(1.25), words);
    expect(video.part, ReplayPart.peak);
    expect(video.card, closeTo(0.5, 0.05));
    expect(video.time, video.end);
    // Running back, faster as it goes.
    video.step(frame(1.75), words);
    expect(video.part, ReplayPart.rewind);
    expect(video.time, lessThan(video.end));
    expect(video.time, greaterThan((video.from + video.end) / 2));
    video.step(frame(ReplayVideo.replayStart), words);
    expect(video.part, ReplayPart.replay);
    expect(video.time, video.timeline.start);
    expect(video.camera, isNotNull);
    expect(video.agents, 1);
    expect(video.messages, 0);
    // Kai fades in over a few frames once there.
    final kaiAt = day1 + 2 * hour;
    var i = frame(ReplayVideo.replayStart);
    while (video.time < kaiAt) {
      video.step(++i, words);
    }
    final kai = video.still!.chips
        .where((c) => video.scene.chips[c.chip].id == 'agent:kai')
        .single;
    expect(kai.opacity, greaterThan(0));
    expect(kai.opacity, lessThan(1));
    for (var k = 0; k < 12; k++) {
      video.step(++i, words);
    }
    expect(
      video.still!.chips
          .where((c) => video.scene.chips[c.chip].id == 'agent:kai')
          .single
          .opacity,
      1,
    );
    // The replay ends as the card comes, 4 seconds before the end.
    video.step(frame(30 - ReplayVideo.cardFor) - 1, words);
    expect(video.part, ReplayPart.replay);
    video.step(frame(30 - ReplayVideo.cardFor + 0.3), words);
    expect(video.part, ReplayPart.toCard);
    expect(video.card, closeTo(0.5, 0.05));
    // The last frame is the end, with every message sent.
    video.step(video.frames - 1, words);
    expect(video.part, ReplayPart.card);
    expect(video.card, 1);
    expect(video.time, video.end);
    expect(video.messages, 6);
    expect(video.agents, 3);
    // Only the team: no secrets, nor their lines.
    final gh = video.scene.chips.indexWhere((c) => c.id == 'secret:gh');
    expect(video.scene.at(video.time).chips[gh], isNot(hidden));
    expect(video.frame!.chips[gh], hidden);
    expect(video.still!.chips.where((c) => c.chip == gh), isEmpty);
    for (var w = 0; w < video.scene.wires.length; w++) {
      if (video.scene.wires[w].wire.layer == MapLayer.secrets) {
        expect(video.frame!.wires[w], hidden);
      }
    }
    video.dispose();
  });

  test('its last frame is its first, so it loops with no seam', () {
    final video = ReplayVideo(loaded(), length: ReplayLength.half);
    final words = ShareWords(video.scene, const ReplayPrivacy());
    List<Object?> drawn() => [
      video.time,
      video.camera,
      video.card,
      for (final chip in video.still!.chips)
        (chip.chip, chip.rect, chip.opacity),
      ...video.still!.boxRects,
      ...video.still!.boxOpacity,
      ...video.still!.padOpacity,
    ];
    video.step(0, words);
    final first = drawn();
    for (var i = 1; i < video.frames; i++) {
      video.step(i, words);
    }
    expect(drawn(), first);
    video.dispose();
  });

  group('a period: today, this week or all of it', () {
    /// The fixture's events, with Ana working alongside Kai for a while,
    /// and 1.2 billion tokens an hour over its 48 hours.
    HistoryController busy() {
      final timeline = HistoryTimeline.of(
        fixtureOverview()
          ..tokens.addAll([for (var h = 0; h < 48; h++) Int64(1200000000)]),
      );
      return HistoryController(_NoSource())
        ..timeline = timeline
        ..scene = HistoryScene.build(timeline)
        ..log = (HistoryLog()
          ..add(
            fixtureEvents()
              ..runNode.add(ana)
              // Five minutes after Kai's, as runs are each from the last.
              ..runStart.add(Int64(5 * 60000))
              ..runMs.add(Int64(30 * 60000)),
          ))
        ..loaded = true;
    }

    /// Late on the day of the last message, here.
    DateTime lateOnLastDay() {
      final last = DateTime.fromMillisecondsSinceEpoch(
        day1 + 41 * hour + 30 * 60000,
      );
      return DateTime(last.year, last.month, last.day, 23, 59);
    }

    test("today's starts at midnight here and counts only what came since", () {
      final now = lateOnLastDay();
      final video = withClock(
        Clock.fixed(now),
        () => ReplayVideo(
          busy(),
          length: ReplayLength.half,
          period: ReplayPeriod.today,
        ),
      );
      final midnight = DateTime(now.year, now.month, now.day);
      expect(video.from, midnight.millisecondsSinceEpoch.toDouble());
      expect(video.empty, isFalse);
      final words = ShareWords(video.scene, const ReplayPrivacy());
      video.step((ReplayVideo.replayStart * replayFps).round(), words);
      expect(video.time, video.from);
      expect(video.messages, 0);
      // The team as it was then, not an empty board.
      expect(video.agents, 3);
      video.step(video.frames - 1, words);
      final since = fixtureEvents().dt
          .fold(<int>[], (times, dt) {
            times.add((times.isEmpty ? day1 : times.last) + dt.toInt());
            return times;
          })
          .where((t) => t > video.from);
      expect(video.messages, since.length);
      expect(video.messages, lessThan(6));
      // Tokens from midnight, not since the start.
      final hours = (video.end - video.from) / hour;
      expect(video.tokensSince(video.end), closeTo(hours * 1.2e9, 1e6));
      // Only Ana, asking you something: Kai and Ana's turns together were
      // the first day.
      expect(video.worked, (agents: 1, atOnce: 0));
    });

    test("the week's is the last 7 days: all of a 2-day history", () {
      final video = withClock(
        Clock.fixed(lateOnLastDay()),
        () => ReplayVideo(
          busy(),
          length: ReplayLength.half,
          period: ReplayPeriod.week,
        ),
      );
      expect(video.from, video.timeline.start);
      expect(video.mostMessages, 6);
      // Rivet, Kai and Ana sent or got messages; two at once at the most.
      expect(video.worked, (agents: 3, atOnce: 2));
    });

    test('a day with nothing in it is empty', () {
      final video = withClock(
        Clock.fixed(lateOnLastDay().add(const Duration(days: 2))),
        () => ReplayVideo(
          busy(),
          length: ReplayLength.half,
          period: ReplayPeriod.today,
        ),
      );
      expect(video.empty, isTrue);
      expect(ReplayVideo(busy(), length: ReplayLength.half).empty, isFalse);
    });

    for (final dates in [false, true]) {
      testWidgets(
        dates ? 'with Dates, the video says the day' : 'the video says Today',
        (tester) async {
          final now = lateOnLastDay();
          final video = withClock(
            Clock.fixed(now),
            () => ReplayVideo(
              busy(),
              length: ReplayLength.half,
              period: ReplayPeriod.today,
            ),
          );
          final privacy = ReplayPrivacy(dates: dates);
          video.step(
            (ReplayVideo.replayStart * replayFps).round() + 10,
            ShareWords(video.scene, privacy),
          );
          await Harness(claktoryWorkspace()).show(
            tester,
            size: const Size(1000, 1000),
            home: Align(
              alignment: Alignment.topLeft,
              child: ReplayStage(
                video: video,
                shape: ReplayShape.x,
                privacy: privacy,
                person: Person(),
              ),
            ),
          );
          expect(
            find.text(dates ? replayDays(video.from, video.from) : 'Today'),
            findsOneWidget,
          );
          expect(find.textContaining('Day '), findsNothing);
        },
      );
    }

    test('days read "28 Nov", "22–28 Nov" and "28 Oct–3 Nov"', () {
      double at(int month, int day) =>
          DateTime(2026, month, day, 12).millisecondsSinceEpoch.toDouble();
      withClock(Clock.fixed(DateTime(2026, 11, 28)), () {
        expect(replayDays(at(11, 28), at(11, 28)), '28 Nov');
        expect(replayDays(at(11, 22), at(11, 28)), '22–28 Nov');
        expect(replayDays(at(10, 28), at(11, 3)), '28 Oct–3 Nov');
      });
      withClock(Clock.fixed(DateTime(2027, 1, 2)), () {
        expect(replayDays(at(12, 28), at(12, 28)), '28 Dec 2026');
      });
    });

    Future<void> cover(
      WidgetTester tester,
      ReplayVideo video,
      ReplayPrivacy privacy, {
      ReplayShape shape = ReplayShape.x,
    }) async {
      video.step(0, ShareWords(video.scene, privacy));
      await Harness(claktoryWorkspace()).show(
        tester,
        size: const Size(1000, 1000),
        home: Align(
          alignment: Alignment.topLeft,
          child: ReplayStage(
            video: video,
            shape: shape,
            privacy: privacy,
            person: Person(name: 'Matt', initials: 'MS'),
          ),
        ),
      );
    }

    for (final (privacy, period) in [
      (const ReplayPrivacy(), 'In 3 days'),
      (
        const ReplayPrivacy(names: true, roles: true, projects: true),
        'App · In 3 days',
      ),
    ]) {
      testWidgets('the end card says "$period" with the figures, never a '
          'name', (tester) async {
        final replay = busy()..project = 'app';
        final video = ReplayVideo(replay, length: ReplayLength.half);
        await cover(tester, video, privacy);
        final days = replayDay(video.from, video.end);
        expect(find.text(period.replaceFirst('3', '$days')), findsOneWidget);
        for (final figure in [
          '2 agents worked',
          '6 messages',
          '57.6B tokens',
        ]) {
          expect(find.text(figure, findRichText: true), findsOneWidget);
        }
        final atOnce = tester.widget<Text>(find.text('Up to 2 at once'));
        expect(atOnce.style?.color, const Color(0xFF6AA8FF));
        // The replay's top isn't there, and no one's named.
        expect(find.textContaining(' of '), findsNothing);
        for (final name in ['Kai', 'Ana', 'Rivet']) {
          expect(
            find.descendant(
              of: find.byType(ReplayStage),
              matching: find.textContaining(name, findRichText: true),
            ),
            findsNothing,
          );
        }
      });
    }

    for (final (after, shows) in [(0.18, false), (0.3, true)]) {
      testWidgets("toward the end the team dims first: the card's lines come "
          'in only after it has (${after}s in: ${shows ? 'in' : 'none'})', (
        tester,
      ) async {
        final video = ReplayVideo(busy(), length: ReplayLength.half);
        const privacy = ReplayPrivacy();
        final entering = video.seconds - ReplayVideo.cardFor;
        video.step(
          ((entering + after) * replayFps).round(),
          ShareWords(video.scene, privacy),
        );
        await Harness(claktoryWorkspace()).show(
          tester,
          size: const Size(1000, 1000),
          home: Align(
            alignment: Alignment.topLeft,
            child: ReplayStage(
              video: video,
              shape: ReplayShape.x,
              privacy: privacy,
              person: Person(),
            ),
          ),
        );
        final period = tester.widget<Opacity>(
          find
              .ancestor(
                of: find.textContaining('In '),
                matching: find.byType(Opacity),
              )
              .first,
        );
        expect(period.opacity, shows ? greaterThan(0) : 0);
      });
    }

    testWidgets('with Dates, all of it is "Since" its first day; in a tall '
        'frame each number stands over its unit', (tester) async {
      final video = ReplayVideo(busy(), length: ReplayLength.half);
      await cover(
        tester,
        video,
        const ReplayPrivacy(dates: true),
        shape: ReplayShape.vertical,
      );
      expect(
        find.text('Since ${replayDays(video.from, video.from)}'),
        findsOneWidget,
      );
      final number = tester.getRect(find.text('6'));
      final unit = tester.getRect(find.text('messages'));
      expect(unit.top, greaterThanOrEqualTo(number.bottom - 0.5));
      expect(unit.left, number.left);
    });

    testWidgets('one agent, never two at once: no "at once"', (tester) async {
      // You, to Kai, and Kai's turn.
      final all = fixtureEvents();
      final replay = loaded()
        ..log = (HistoryLog()
          ..add(
            HistoryEvents(
              baseMs: all.baseMs,
              dt: [Int64(6 * hour)],
              from: [you],
              to: [kai],
              toCount: [1],
              kind: [HistoryEventKind.HISTORY_EVENT_KIND_PERSON],
              runNode: all.runNode,
              runStart: all.runStart,
              runMs: all.runMs,
            ),
          ));
      await cover(
        tester,
        ReplayVideo(replay, length: ReplayLength.half),
        const ReplayPrivacy(),
      );
      expect(find.text('1 agent worked', findRichText: true), findsOneWidget);
      expect(find.textContaining('at once'), findsNothing);
    });

    group('its caption', () {
      test('counts read exact under 100,000, then to three figures', () {
        final cases = {
          1: '1',
          4210: '4,210',
          65237: '65,237',
          99999: '99,999',
          100000: '100K',
          125400: '125K',
          999999: '1M',
          4210000: '4.21M',
          310000000: '310M',
          69200000000: '69.2B',
        };
        for (final MapEntry(key: n, value: words) in cases.entries) {
          expect(captionCount(n), words, reason: '$n');
        }
      });

      ReplayVideo video(ReplayPeriod period, {String? project}) {
        final replay = busy()..project = project;
        return withClock(
          Clock.fixed(lateOnLastDay()),
          () => ReplayVideo(replay, length: ReplayLength.half, period: period),
        );
      }

      test('all of it, so far, or since its first day with Dates', () {
        expect(
          replayCaption(video(ReplayPeriod.all), const ReplayPrivacy()),
          'So far, 3 agents have worked in my Claktory: 6 messages and '
          '57.6B tokens, up to 2 at once. claktory.com',
        );
        final all = video(ReplayPeriod.all);
        expect(
          replayCaption(all, const ReplayPrivacy(dates: true)),
          startsWith('Since ${replayDays(all.from, all.from)}, 3 agents have '),
        );
      });

      test('this week, and a day one agent worked: no "at once"', () {
        expect(
          replayCaption(video(ReplayPeriod.week), const ReplayPrivacy()),
          startsWith('This week, 3 agents worked in my Claktory: 6 messages'),
        );
        final today = video(ReplayPeriod.today);
        final caption = replayCaption(today, const ReplayPrivacy());
        expect(caption, startsWith('Today, 1 agent worked in my Claktory: '));
        expect(caption, isNot(contains('at once')));
        expect(caption, endsWith('tokens. claktory.com'));
      });

      test('one project: named only with Project names, and never a name', () {
        final one = video(ReplayPeriod.all, project: 'app');
        final hidden = replayCaption(
          one,
          const ReplayPrivacy(names: true, roles: true),
        );
        expect(hidden, contains(' worked on a project: '));
        for (final name in ['App', 'Kai', 'Ana', 'Rivet']) {
          expect(hidden, isNot(contains(name)));
        }
        expect(
          replayCaption(one, const ReplayPrivacy(projects: true)),
          contains(' worked on App: '),
        );
      });

      test('no tokens counted: none said', () {
        final timeline = HistoryTimeline.of(fixtureOverview());
        final replay = HistoryController(_NoSource())
          ..timeline = timeline
          ..scene = HistoryScene.build(timeline)
          ..log = (HistoryLog()..add(fixtureEvents()))
          ..loaded = true;
        expect(
          replayCaption(
            ReplayVideo(replay, length: ReplayLength.half),
            const ReplayPrivacy(),
          ),
          'So far, 3 agents have worked in my Claktory: 6 messages. '
          'claktory.com',
        );
      });
    });
  });

  test('days count from the first', () {
    final start = DateTime(2026, 11, 18, 23).millisecondsSinceEpoch.toDouble();
    expect(replayDay(start, start), 1);
    expect(
      replayDay(start, DateTime(2026, 11, 19, 1).millisecondsSinceEpoch * 1.0),
      2,
    );
    expect(
      replayDay(start, DateTime(2026, 11, 25, 12).millisecondsSinceEpoch * 1.0),
      8,
    );
  });

  test('the file says nothing of when it was made', () async {
    // app/test/fixtures/replay.mp4: made by ReplayWriter.swift's encoder
    // (RunnerTests/ReplayWriterCheck.swift with REPLAY_KEEP).
    final original = File('test/fixtures/replay.mp4').readAsBytesSync();
    final folder = Directory.systemTemp.createTempSync('replay-dates');
    final file = File('${folder.path}/claktory-replay.mp4')
      ..writeAsBytesSync(original);
    expect(_dates(original), everyElement(isNot(0)));
    await clearMp4Dates(file);
    final cleared = file.readAsBytesSync();
    expect(_dates(cleared), hasLength(6));
    expect(_dates(cleared), everyElement(0));
    // Nothing else changed.
    var differ = 0;
    for (var i = 0; i < original.length; i++) {
      if (original[i] != cleared[i]) differ++;
    }
    expect(differ, lessThanOrEqualTo(6 * 4));
    folder.deleteSync(recursive: true);
  });

  testWidgets('Share replay… makes the video in the background, saves it in '
      'Movies › Claktory and shares it from there', (tester) async {
    final calls = <MethodCall>[];
    final shared = <Map<Object?, Object?>>[];
    final temp = Directory.systemTemp.createTempSync('replay-job');
    final made = File('${temp.path}/share/ABC/claktory-replay.mp4');
    final movies = Directory('${temp.path}/Movies/Claktory');
    tester.binding.defaultBinaryMessenger
      ..setMockMethodCallHandler(
        const MethodChannel('claktory/replay-writer'),
        (call) async {
          calls.add(call);
          switch (call.method) {
            case 'start':
              made.parent.createSync(recursive: true);
              made.writeAsBytesSync(const []);
              return made.path;
            case 'finish':
              made.writeAsBytesSync(const [0, 0, 0, 8, 102, 114, 101, 101]);
              return made.path;
          }
          return null;
        },
      )
      ..setMockMethodCallHandler(const MethodChannel('factory/device'), (
        call,
      ) async {
        if (call.method == 'shareFiles') {
          shared.add(call.arguments as Map<Object?, Object?>);
          return true;
        }
        return null;
      });
    debugReplayFrames = 3;
    debugReplayFolder = movies;
    debugReplayCapture = (stage, shape) async =>
        Uint8List(shape.width * shape.height * 4);
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() {
      debugReplayFrames = null;
      debugReplayCapture = null;
      debugReplayFolder = null;
      replayJobs.dismiss();
      temp.deleteSync(recursive: true);
      debugDefaultTargetPlatformOverride = null;
    });

    final harness = Harness(
      claktoryWorkspace()..person = Person(name: 'Matt', initials: 'MS'),
    );
    harness.backend
      ..historyReply = fixtureOverview()
      ..historyPages = [fixtureEvents()];
    await harness.show(tester, size: const Size(1440, 900));
    harness.page.value = AppPage.map;
    await pumpFrames(tester);
    await tester.tap(
      find.descendant(
        of: find.byType(MapModeSwitch),
        matching: find.text('History'),
      ),
    );
    await pumpFrames(tester);
    await tester.tap(find.text('Share replay…'));
    await pumpFrames(tester);
    expect(find.text('Share replay'), findsOneWidget);
    expect(find.byType(ReplayStage), findsOneWidget);
    // Sound is on; everything but the shape is off.
    expect(
      tester
          .widget<Toggle>(
            find.byWidgetPredicate(
              (widget) => widget is Toggle && widget.label == 'Sound',
            ),
          )
          .value,
      isTrue,
    );
    for (final label in ['Names', 'Roles', 'Project names', 'Dates']) {
      expect(
        tester
            .widget<Toggle>(
              find.byWidgetPredicate(
                (widget) => widget is Toggle && widget.label == label,
              ),
            )
            .value,
        isFalse,
        reason: label,
      );
    }
    // The preview plays.
    for (var i = 0; i < 10; i++) {
      await tester.pump(const Duration(milliseconds: 100));
    }
    expect(find.textContaining('Day '), findsOneWidget);
    expect(find.byType(ReplayWatermark), findsOneWidget);
    expect(
      find.textContaining('Made with Claktory · claktory.com'),
      findsOneWidget,
    );
    // In the preview, no names (the board behind has them), nor your
    // initials.
    expect(
      find.descendant(of: find.byType(ReplayStage), matching: find.text('MS')),
      findsNothing,
    );
    expect(find.text('MS'), findsWidgets);
    expect(
      find.descendant(of: find.byType(ReplayStage), matching: find.text('Kai')),
      findsNothing,
    );
    expect(
      find.descendant(
        of: find.byType(ReplayStage),
        matching: find.text('Agent'),
      ),
      findsWidgets,
    );

    // With dates on, the file's left as made.
    await tester.tap(
      find.byWidgetPredicate(
        (widget) => widget is Toggle && widget.label == 'Dates',
      ),
    );
    await tester.pump();
    await tester.tap(find.text('Make video'));
    await pumpFrames(tester);
    // Made in the background: the export closes at once, and the window
    // says how far it is, wherever the person goes.
    expect(find.text('Share replay'), findsNothing);
    expect(replayJobs.current, isNotNull);
    for (var i = 0; i < 100 && !replayJobs.current!.done; i++) {
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 10)),
      );
      await tester.pump();
    }
    expect(
      [for (final call in calls) call.method],
      ['start', 'frame', 'frame', 'frame', 'finish'],
    );
    expect(calls.first.arguments, {'width': 1080, 'height': 1080, 'fps': 30});
    expect(
      ((calls[1].arguments as Map)['rgba'] as Uint8List).length,
      1080 * 1080 * 4,
    );
    // With its soundtrack: the 30 seconds' bed from the start, at full.
    final sound = (calls.last.arguments as Map)['sound'] as Map;
    final files = sound['files'] as List;
    final bed = (await tester.runAsync(
      () => rootBundle.load('assets/replay-sound/bed-30.m4a'),
    ))!;
    expect((files.first as Uint8List).length, bed.lengthInBytes);
    expect((sound['cues'] as List).first, [0, 0.0, 1.0]);
    // Saved first, where everyone knows to look, with its date in its name.
    final job = replayJobs.current!;
    expect(job.state, ReplayJobState.saved);
    expect(job.savedTo, ReplaySavedTo.movies);
    final saved = movies.listSync().whereType<File>().single;
    expect(saved.path, job.file!.path);
    expect(
      saved.uri.pathSegments.last,
      matches(
        RegExp(r'^Claktory History \d{4}-\d\d-\d\d at \d\d\.\d\d\.\d\d\.mp4$'),
      ),
    );
    // Nothing's left in the temporary folder.
    for (var i = 0; i < 50 && made.parent.existsSync(); i++) {
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 10)),
      );
    }
    expect(made.parent.existsSync(), isFalse);
    await tester.pump();
    expect(
      find.text('Your History video is in Movies › Claktory.'),
      findsOneWidget,
    );
    expect(find.text(saved.uri.pathSegments.last), findsOneWidget);
    expect(find.text('Show in Finder'), findsOneWidget);
    await tester.tap(find.text('Share…'));
    for (var i = 0; i < 20 && shared.isEmpty; i++) {
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 10)),
      );
      await tester.pump();
    }
    expect(shared.single['paths'], [saved.path]);
    expect(shared.single['mimes'], ['video/mp4']);
    // Shared, it's still there.
    expect(saved.existsSync(), isTrue);
    await tester.tap(find.byKey(const ValueKey('replay-job-close')));
    await tester.pump();
    expect(replayJobs.current, isNull);
    expect(
      find.text('Your History video is in Movies › Claktory.'),
      findsNothing,
    );
    expect(saved.existsSync(), isTrue);
    expect(tester.takeException(), isNull);
  });

  group('a video being made', () {
    late Directory temp;
    late File made;
    late List<MethodCall> calls;

    /// The writer, its frames held until [hold] completes, if given;
    /// [device] answers factory/device, [photos] saveToPhotos.
    void writer(
      WidgetTester tester, {
      Completer<void>? hold,
      Future<Object?> Function(MethodCall call)? device,
      Object? Function()? photos,
      bool files = true,
    }) {
      tester.binding.defaultBinaryMessenger
        ..setMockMethodCallHandler(
          const MethodChannel('claktory/replay-writer'),
          (call) async {
            calls.add(call);
            switch (call.method) {
              case 'start':
                made.parent.createSync(recursive: true);
                made.writeAsBytesSync(const []);
                return made.path;
              case 'frame':
                await hold?.future;
              case 'finish':
                made.writeAsBytesSync(const [0, 0, 0, 8]);
                return made.path;
              case 'saveToPhotos':
                return photos?.call();
              case 'saveToFiles':
                return files;
            }
            return null;
          },
        )
        ..setMockMethodCallHandler(
          const MethodChannel('factory/device'),
          device == null ? null : (call) => device(call),
        );
    }

    ReplayJob job() => ReplayJob(
      video: ReplayVideo(loaded(), length: ReplayLength.half),
      shape: ReplayShape.x,
      privacy: const ReplayPrivacy(dates: true),
      person: Person(),
      media: const MediaQueryData(),
    );

    /// Real time for the files, then a frame.
    Future<void> settle(WidgetTester tester, bool Function() until) async {
      for (var i = 0; i < 100 && !until(); i++) {
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 10)),
        );
        await tester.pump();
      }
      expect(until(), isTrue);
    }

    setUp(() {
      temp = Directory.systemTemp.createTempSync('replay-jobs');
      made = File('${temp.path}/share/ABC/claktory-replay.mp4');
      calls = [];
      debugReplayFrames = 3;
      debugReplayFolder = Directory('${temp.path}/Movies/Claktory');
      debugReplayCapture = (stage, shape) async =>
          Uint8List(shape.width * shape.height * 4);
    });

    tearDown(() {
      replayJobs.dismiss();
      debugReplayFrames = null;
      debugReplayFolder = null;
      debugReplayCapture = null;
      temp.deleteSync(recursive: true);
    });

    testWidgets('a busy history is made to its last frame, its highlights '
        'coming and going on the way', (tester) async {
      writer(tester);
      debugReplayFrames = null;
      final (:overview, :events) = momentsHistory();
      final timeline = HistoryTimeline.of(overview);
      final scene = HistoryScene.build(timeline);
      final busy = ReplayJob(
        video: ReplayVideo(
          HistoryController(_NoSource())
            ..timeline = timeline
            ..scene = scene
            ..routes = Routes(scene)
            ..log = (HistoryLog()..add(events))
            ..loaded = true,
          length: ReplayLength.half,
        ),
        shape: ReplayShape.x,
        privacy: const ReplayPrivacy(),
        person: Person(),
        media: const MediaQueryData(),
        sound: false,
      );
      expect(busy.video.highlights, isNotEmpty);
      replayJobs.start(busy);
      for (var i = 0; i < 5000 && !busy.done; i++) {
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 1)),
        );
        await tester.pump();
      }
      expect(busy.state, ReplayJobState.saved);
      expect(
        calls.where((call) => call.method == 'frame').length,
        busy.video.frames,
      );
    });

    testWidgets('with Sound off, the video has no sound at all', (
      tester,
    ) async {
      writer(tester);
      final quiet = ReplayJob(
        video: ReplayVideo(loaded(), length: ReplayLength.half),
        shape: ReplayShape.x,
        privacy: const ReplayPrivacy(dates: true),
        person: Person(),
        media: const MediaQueryData(),
        sound: false,
      );
      replayJobs.start(quiet);
      await settle(tester, () => quiet.done);
      final finish = calls.singleWhere((call) => call.method == 'finish');
      expect(finish.arguments, isNull);
    });

    testWidgets('shows how far it is wherever the person is, and Cancel '
        'stops it and deletes what was made', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final hold = Completer<void>();
      writer(tester, hold: hold);
      await Harness(claktoryWorkspace()).show(tester);
      replayJobs.start(job());
      await settle(tester, () => calls.any((c) => c.method == 'frame'));
      expect(find.text('Making your History video… 0%'), findsOneWidget);
      expect(find.byType(ReplayProgressBar), findsOneWidget);
      // A file in the making is kept from the sweep however long it takes.
      expect(File('${made.parent.path}/.keep').existsSync(), isTrue);
      await tester.tap(find.text('Cancel'));
      hold.complete();
      await settle(tester, () => calls.any((c) => c.method == 'cancel'));
      expect(replayJobs.current, isNull);
      expect(find.textContaining('Making your History video'), findsNothing);
      expect(calls.where((c) => c.method == 'finish'), isEmpty);
      expect(tester.takeException(), isNull);
    });

    for (final ipad in [false, true]) {
      testWidgets('on ${ipad ? 'an iPad' : 'a Mac'}, it shows in a pane '
          'expanded over the window (the Map), above the pane rather than '
          'over its controls (Matt, Bruno 52981)', (tester) async {
        if (ipad) {
          asIPad();
        } else {
          debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
          addTearDown(() => debugDefaultTargetPlatformOverride = null);
        }
        final hold = Completer<void>();
        addTearDown(() {
          if (!hold.isCompleted) hold.complete();
        });
        writer(tester, hold: hold);
        final workspace = snapshot(
          layout: split('s1', row, [leaf('chat', 'chat'), leaf('m1', 'map')]),
        );
        workspace.agents.last.layoutFocus = 'm1';
        final harness = Harness(workspace);
        harness.backend
          ..historyReply = fixtureOverview()
          ..historyPages = [fixtureEvents()];
        await harness.show(tester, size: const Size(1194, 834));
        await pumpFrames(tester);
        final expanded = find.byType(ExpandedPane);
        expect(expanded, findsOneWidget);
        replayJobs.start(job());
        await settle(tester, () => calls.any((c) => c.method == 'frame'));
        await tester.pump();
        final strip = find.descendant(
          of: expanded,
          matching: find.text('Making your History video… 0%'),
        );
        expect(strip, findsOneWidget);
        final pane = find.descendant(of: expanded, matching: find.byType(Pane));
        expect(
          tester.getRect(strip).bottom,
          lessThanOrEqualTo(tester.getRect(pane.first).top),
        );
        expect(
          find.descendant(of: expanded, matching: find.text('Cancel')),
          findsOneWidget,
        );
        expect(tester.takeException(), isNull);
      });
    }

    testWidgets('while one is made, Share replay says why Make video waits, '
        "at its top on the smallest iPhone (Zucchero's row 662)", (
      tester,
    ) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final hold = Completer<void>();
      addTearDown(() {
        if (!hold.isCompleted) hold.complete();
      });
      writer(tester, hold: hold);
      final harness = Harness(claktoryWorkspace());
      harness.backend
        ..historyReply = fixtureOverview()
        ..historyPages = [fixtureEvents()];
      await harness.show(tester, size: const Size(375, 667));
      replayJobs.start(job());
      await settle(tester, () => calls.any((c) => c.method == 'frame'));
      harness.page.value = AppPage.map;
      await pumpFrames(tester);
      await tester.tap(find.bySemanticsLabel('History'));
      await pumpFrames(tester);
      // The strip shows over the phone's History page too.
      expect(find.text('Making your History video… 0%'), findsOneWidget);
      await tester.tap(find.bySemanticsLabel('Share replay…').last);
      await pumpFrames(tester);
      final why = find.text(
        "Another video is being made. You can make this one once it's done.",
      );
      expect(why, findsOneWidget);
      expect(tester.getRect(why).bottom, lessThan(667 / 2));
      expect(
        tester.getRect(why).top,
        lessThan(tester.getRect(find.byType(ReplayStage)).top),
      );
      expect(find.textContaining('made in the background'), findsNothing);
      expect(tester.takeException(), isNull);
    });

    testWidgets('a period with nothing in it says so, and Make video waits '
        'for another', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = Harness(claktoryWorkspace());
      harness.backend
        ..historyReply = fixtureOverview()
        ..historyPages = [fixtureEvents()];
      await harness.show(tester, size: const Size(1440, 900));
      harness.page.value = AppPage.map;
      await pumpFrames(tester);
      await tester.tap(
        find.descendant(
          of: find.byType(MapModeSwitch),
          matching: find.text('History'),
        ),
      );
      await pumpFrames(tester);
      await tester.tap(find.text('Share replay…'));
      await pumpFrames(tester);
      expect(find.text('Period'), findsOneWidget);
      expect(find.text('All time'), findsOneWidget);
      Button make() => tester.widget<Button>(
        find.ancestor(
          of: find.text('Make video'),
          matching: find.byType(Button),
        ),
      );
      expect(make().onPressed, isNotNull);
      // The fixture's days are long before today.
      tester
          .widget<Select<ReplayPeriod>>(find.byType(Select<ReplayPeriod>))
          .onChanged(ReplayPeriod.today);
      await pumpFrames(tester);
      expect(find.text('Nothing has happened today yet.'), findsOneWidget);
      expect(make().onPressed, isNull);
      tester
          .widget<Select<ReplayPeriod>>(find.byType(Select<ReplayPeriod>))
          .onChanged(ReplayPeriod.all);
      await pumpFrames(tester);
      expect(find.textContaining('Nothing has happened'), findsNothing);
      expect(make().onPressed, isNotNull);
      expect(tester.takeException(), isNull);
    });

    testWidgets('Make video stays where it is whatever the video is made '
        'for, so a click aimed at it lands', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = Harness(claktoryWorkspace());
      harness.backend
        ..historyReply = fixtureOverview()
        ..historyPages = [fixtureEvents()];
      await harness.show(tester, size: const Size(1440, 1100));
      harness.page.value = AppPage.map;
      await pumpFrames(tester);
      await tester.tap(
        find.descendant(
          of: find.byType(MapModeSwitch),
          matching: find.text('History'),
        ),
      );
      await pumpFrames(tester);
      await tester.tap(find.text('Share replay…'));
      await pumpFrames(tester);
      final at = tester.getCenter(find.text('Make video'));
      for (final shape in ReplayShape.values) {
        tester
            .widget<Select<ReplayShape>>(find.byType(Select<ReplayShape>))
            .onChanged(shape);
        await pumpFrames(tester);
        expect(find.text(shape.caption), findsOneWidget);
        expect(tester.getCenter(find.text('Make video')), at, reason: '$shape');
      }
      expect(tester.takeException(), isNull);
    });

    testWidgets("on an iPhone, Photos refused: it's kept, never deleted "
        'without asking, and Save to Files… saves it', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      writer(tester, photos: () => throw PlatformException(code: 'denied'));
      await Harness(claktoryWorkspace())
          .show(tester, size: const Size(390, 844));
      replayJobs.start(job());
      await settle(tester, () => replayJobs.current!.done);
      expect(replayJobs.current!.state, ReplayJobState.unsaved);
      await tester.pump();
      expect(find.text("Your History video isn't saved yet."), findsOneWidget);
      expect(
        find.text(
          "Claktory isn't allowed to add to your Photos. Save it to Files, "
          'or allow it for Claktory in the Settings app.',
        ),
        findsOneWidget,
      );
      expect(made.existsSync(), isTrue);
      expect(File('${made.parent.path}/.keep').existsSync(), isTrue);
      // Closing it asks first; kept, it stays.
      // (The phone's list of agents is open over the strip here.)
      tester
          .widget<GlyphButton>(find.byKey(const ValueKey('replay-job-close')))
          .onTap();
      await pumpFrames(tester);
      expect(find.text('Delete video'), findsOneWidget);
      await tester.tap(find.text('Keep it'));
      for (var i = 0; i < 10; i++) {
        await tester.pump(const Duration(milliseconds: 100));
      }
      expect(find.text('Keep it'), findsNothing);
      expect(replayJobs.current, isNotNull);
      expect(made.existsSync(), isTrue);
      // The phone's list of agents is open over it here.
      tester
          .widget<Button>(find.widgetWithText(Button, 'Save to Files…'))
          .onPressed!();
      await settle(
        tester,
        () => replayJobs.current!.state == ReplayJobState.saved,
      );
      final save = calls.singleWhere((c) => c.method == 'saveToFiles');
      expect((save.arguments as Map)['path'], made.path);
      expect(
        (save.arguments as Map)['name'] as String,
        startsWith('Claktory History '),
      );
      await tester.pump();
      expect(find.text('Your History video is in Files.'), findsOneWidget);
      // Saved, the sweep may take the copy here again.
      expect(File('${made.parent.path}/.keep').existsSync(), isFalse);
      expect(tester.takeException(), isNull);
    });

    testWidgets('without Dates, Share… sends a copy whose name has no date '
        '(Tiziano)', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      debugSharesFolder = Directory('${temp.path}/shares');
      addTearDown(() => debugSharesFolder = null);
      final shared = <String>[];
      String? text;
      writer(
        tester,
        device: (call) async {
          if (call.method != 'shareFiles') return null;
          shared.addAll(
            ((call.arguments as Map)['paths'] as List).cast<String>(),
          );
          text = (call.arguments as Map)['text'] as String?;
          return true;
        },
      );
      await Harness(claktoryWorkspace()).show(tester);
      replayJobs.start(
        ReplayJob(
          video: ReplayVideo(loaded(), length: ReplayLength.half),
          shape: ReplayShape.x,
          privacy: const ReplayPrivacy(),
          person: Person(),
          media: const MediaQueryData(),
        ),
      );
      await settle(tester, () => replayJobs.current!.done);
      await tester.pump();
      await tester.tap(find.text('Share…'));
      await settle(tester, () => shared.isNotEmpty);
      final copy = File(shared.single);
      expect(copy.uri.pathSegments.last, 'Claktory History.mp4');
      // Its words, ready to post with it.
      expect(
        text,
        'So far, 3 agents have worked in my Claktory: 6 messages. claktory.com',
      );
      expect(copy.path, startsWith(debugSharesFolder!.path));
      expect(File('${copy.parent.path}/.sent').existsSync(), isTrue);
      // The one in Movies keeps its dated name.
      expect(
        replayJobs.current!.file!.uri.pathSegments.last,
        startsWith('Claktory History 2'),
      );
      expect(tester.takeException(), isNull);
    });

    testWidgets("says so when the share menu can't open", (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      writer(
        tester,
        device: (call) async => call.method == 'shareFiles'
            ? throw PlatformException(
                code: 'unavailable',
                message: "Claktory's window isn't open.",
              )
            : null,
      );
      await Harness(claktoryWorkspace()).show(tester);
      replayJobs.start(job());
      await settle(tester, () => replayJobs.current!.done);
      await tester.pump();
      await tester.tap(find.text('Share…'));
      await settle(tester, () => replayJobs.current!.error != null);
      await tester.pump();
      expect(
        find.text(
          "Couldn't open the share menu: Claktory's window isn't open.",
        ),
        findsOneWidget,
      );
      // Still saved, and still there.
      expect(replayJobs.current!.file!.existsSync(), isTrue);
      expect(tester.takeException(), isNull);
    });
  });

  group("the video's numbers", () {
    test('counts read as Trish wrote them (53232)', () {
      final cases = {
        0: '0',
        1: '1',
        1204: '1,204',
        9999: '9,999',
        10000: '10K',
        12400: '12.4K',
        99960: '100K',
        124000: '124K',
        999600: '1M',
        2300000: '2.3M',
        23000000: '23M',
        999600000: '1B',
        1200000000: '1.2B',
        12000000000: '12B',
      };
      for (final MapEntry(key: n, value: shown) in cases.entries) {
        expect(compactCount(n), shown, reason: '$n');
      }
      expect(countOf(1, 'message', 'messages'), '1 message');
      expect(countOf(0, 'token', 'tokens'), '0 tokens');
    });

    Future<void> stats(
      WidgetTester tester, {
      required int working,
      int agents = 23,
      required int messages,
      int? tokens,
      int lines = 1,
    }) => tester.pumpWidget(
      Directionality(
        textDirection: TextDirection.ltr,
        child: Align(
          alignment: Alignment.topLeft,
          child: SizedBox(
            width: 500,
            child: ReplayStats(
              working: working,
              agents: agents,
              messages: messages,
              tokens: tokens,
              lines: lines,
              style: TextStyles.caption,
              strong: const Color(0xFFFFFFFF),
            ),
          ),
        ),
      ),
    );

    testWidgets('none working still reads "0 of 23 agents working"', (
      tester,
    ) async {
      await stats(tester, working: 0, messages: 1);
      expect(find.text('0'), findsOneWidget);
      expect(find.text(' of 23 agents working'), findsOneWidget);
      expect(find.text('1 message'), findsOneWidget);
      await stats(tester, working: 1, agents: 1, messages: 0);
      expect(find.text(' of 1 agent working'), findsOneWidget);
      expect(find.text('0 messages'), findsOneWidget);
    });

    test("the tokens each hour used count up through it, from the "
        "Claktory's History", () {
      final overview = fixtureOverview()
        ..tokens.addAll([Int64(1000), Int64(3000)]);
      final timeline = HistoryTimeline.of(overview);
      final replay = HistoryController(_NoSource())
        ..timeline = timeline
        ..scene = HistoryScene.build(timeline)
        ..log = (HistoryLog()..add(fixtureEvents()))
        ..loaded = true;
      final video = ReplayVideo(replay, length: ReplayLength.half);
      const hour = Duration.millisecondsPerHour;
      final start = timeline.histogramStart;
      expect(video.tokensAt(start - hour), 0);
      expect(video.tokensAt(start + hour / 2), 500);
      expect(video.tokensAt(start + hour), 1000);
      expect(video.tokensAt(start + hour * 1.5), 2500);
      expect(video.tokensAt(start + hour * 5), 4000);
      // A Claktory that doesn't count them: no tokens line at all.
      final none = HistoryController(_NoSource())
        ..timeline = HistoryTimeline.of(fixtureOverview())
        ..scene = replay.scene
        ..log = replay.log
        ..loaded = true;
      expect(
        ReplayVideo(none, length: ReplayLength.half).tokensAt(start),
        isNull,
      );
    });

    testWidgets('tokens follow the messages on the second line', (
      tester,
    ) async {
      await stats(
        tester,
        working: 1,
        agents: 1,
        messages: 1204,
        tokens: 2300000,
        lines: 2,
      );
      final talk = find.text('1,204 messages · 2.3M tokens');
      expect(talk, findsOneWidget);
      expect(
        tester.getRect(talk).top,
        greaterThanOrEqualTo(
          tester.getRect(find.text(' of 1 agent working')).bottom - 0.5,
        ),
      );
    });

    testWidgets('every number left-aligned with ordinary spaces, the '
        'working count bright', (tester) async {
      await stats(tester, working: 3, messages: 12);
      expect(tester.getTopLeft(find.text('3')).dx, 0);
      expect(
        tester.getTopLeft(find.text(' of 23 agents working')).dx,
        tester.getRect(find.text('3')).right,
      );
      await stats(tester, working: 12, messages: 12);
      expect(tester.getTopLeft(find.text('12').first).dx, 0);
      expect(
        tester.widget<Text>(find.text('12').first).style?.color,
        const Color(0xFFFFFFFF),
      );
      // Messages right after the dot, with no room kept.
      final dot = tester.getRect(find.text(' · '));
      expect(tester.getTopLeft(find.text('12 messages')).dx, dot.right);
    });
  });

  group('made for a place (history-video.md, Lucy 53440)', () {
    setUpAll(loadGeist);

    test('the camera scales a small team up to 2.5 times, to fill the '
        'band, and a big one down (Lucy 53709)', () {
      double scale(Rect camera, Rect area) =>
          ReplayStage.fit(camera, area).entry(0, 0);
      const area = Rect.fromLTWH(60, 120, 400, 200);
      expect(scale(const Rect.fromLTWH(0, 0, 100, 50), area), 2.5);
      expect(scale(const Rect.fromLTWH(0, 0, 200, 50), area), 2);
      expect(scale(const Rect.fromLTWH(0, 0, 100, 160), area), 1.25);
      expect(scale(const Rect.fromLTWH(0, 0, 800, 100), area), 0.5);
      // Centred in the band.
      final m = ReplayStage.fit(const Rect.fromLTWH(10, 10, 100, 50), area);
      expect(MatrixUtils.transformPoint(m, const Offset(60, 35)), area.center);
    });

    for (final team in ['small', 'big']) {
      for (final shape in [ReplayShape.x, ReplayShape.vertical]) {
        testWidgets('${shape.title}: a $team team '
            '${team == 'small' ? 'fills the band, its names large enough to read' : 'fits it, no larger than life'} '
            '(Lucy 53709)', (tester) async {
          final HistoryController replay;
          if (team == 'small') {
            replay = loaded();
          } else {
            final timeline = HistoryTimeline.of(bigOverview());
            replay = HistoryController(_NoSource())
              ..timeline = timeline
              ..scene = HistoryScene.build(timeline)
              ..log = HistoryLog()
              ..loaded = true;
          }
          const privacy = ReplayPrivacy(names: true, projects: true);
          final video = ReplayVideo(replay, length: ReplayLength.half);
          final words = ShareWords(video.scene, privacy);
          // The replay's end, just before the card.
          video.step(
            video.frames - (ReplayVideo.cardFor * replayFps).round() - 1,
            words,
          );
          final boundary = GlobalKey();
          await Harness(claktoryWorkspace()).show(
            tester,
            size: const Size(1000, 1000),
            home: Align(
              alignment: Alignment.topLeft,
              child: RepaintBoundary(
                key: boundary,
                child: ReplayStage(
                  video: video,
                  shape: shape,
                  privacy: privacy,
                  person: Person(name: 'Matt', initials: 'MS'),
                ),
              ),
            ),
          );
          await tester.pump();
          final label = find.descendant(
            of: find.byType(HistoryBoard),
            matching: find.text(team == 'small' ? 'Ana' : 'Agent 0.0'),
          );
          final height = tester.getRect(label.first).height;
          expect(tester.takeException(), isNull);
          final folder = Platform.environment['SHOTS'];
          final context = boundary.currentContext;
          if (folder != null && context != null) {
            final render = context.findRenderObject()! as RenderRepaintBoundary;
            final image = await tester.runAsync(
              () => render.toImage(pixelRatio: 2),
            );
            final bytes = await tester.runAsync(
              () => image!.toByteData(format: ui.ImageByteFormat.png),
            );
            Directory(folder).createSync(recursive: true);
            File('$folder/${shape.name}-$team-team.png')
                .writeAsBytesSync(bytes!.buffer.asUint8List());
          }
          // A big team no larger than life; a small one as large as the
          // band lets it be (the fixture's is tall, so its height decides).
          if (team == 'big') expect(height, lessThanOrEqualTo(20));
        });
      }
    }

    for (final talks in [true, false]) {
      testWidgets(
        talks
            ? 'You, sending and getting messages, are framed with the team'
            : "You, in none of its messages, aren't drawn rather than cut at "
                  'the edge',
        (tester) async {
          final replay = loaded();
          if (!talks) replay.log = HistoryLog();
          final video = ReplayVideo(replay, length: ReplayLength.half);
          const privacy = ReplayPrivacy();
          final words = ShareWords(video.scene, privacy);
          video.step(video.frames - 1, words);
          expect(video.youTalk, talks);
          final you = video.scene.layout.you!;
          expect(video.camera!.contains(you.center), talks);
          await Harness(claktoryWorkspace()).show(
            tester,
            size: const Size(1000, 1000),
            home: Align(
              alignment: Alignment.topLeft,
              child: ReplayStage(
                video: video,
                shape: ReplayShape.x,
                privacy: privacy,
                person: Person(name: 'Matt', initials: 'MS'),
              ),
            ),
          );
          await tester.pump();
          expect(
            find.descendant(
              of: find.byType(HistoryBoard),
              matching: find.text('You'),
            ),
            talks ? findsOneWidget : findsNothing,
          );
        },
      );
    }

    for (final shape in ReplayShape.values) {
      for (final (named, cover) in [
        (true, false),
        (false, false),
        (true, true),
        (false, true),
      ]) {
        testWidgets(
          '${shape.title}, ${named ? 'with dates, names and the '
                    'project' : 'Day N, nothing named'}${cover ? ', its end card' : ''}: every word, the watermark '
          'and the numbers stay inside its box, never cut',
          (tester) async {
            final replay = loaded();
            if (named) replay.project = 'app';
            final video = ReplayVideo(replay, length: ReplayLength.half);
            final privacy = ReplayPrivacy(
              names: named,
              roles: named,
              projects: named,
              dates: named,
            );
            final words = ShareWords(video.scene, privacy);
            video.step(0, words);
            if (!cover) video.step(video.frames * 2 ~/ 3, words);
            final boundary = GlobalKey();
            await Harness(claktoryWorkspace()).show(
              tester,
              size: const Size(1000, 1000),
              home: Align(
                alignment: Alignment.topLeft,
                child: RepaintBoundary(
                  key: boundary,
                  child: ReplayStage(
                    video: video,
                    shape: shape,
                    privacy: privacy,
                    person: Person(name: 'Matt', initials: 'MS'),
                  ),
                ),
              ),
            );
            await tester.pump();
            final stage = find.byType(ReplayStage);
            expect(tester.getSize(stage), shape.logical);
            final safe = shape.safe.shift(tester.getTopLeft(stage));
            final board = find.byType(HistoryBoard);
            final lines = [
              for (final element
                  in find
                      .descendant(of: stage, matching: find.byType(RichText))
                      .evaluate())
                if (find
                    .descendant(
                      of: board,
                      matching: find.byWidget(element.widget),
                    )
                    .evaluate()
                    .isEmpty)
                  element,
            ];
            expect(lines, isNotEmpty);
            for (final element in lines) {
              final paragraph = element.renderObject! as RenderParagraph;
              final rect = tester.getRect(find.byWidget(element.widget));
              final text = paragraph.text.toPlainText();
              if (text.trim().isEmpty) continue;
              expect(
                rect.left,
                greaterThanOrEqualTo(safe.left - 0.5),
                reason: text,
              );
              expect(
                rect.top,
                greaterThanOrEqualTo(safe.top - 0.5),
                reason: text,
              );
              expect(
                rect.bottom,
                lessThanOrEqualTo(safe.bottom + 0.5),
                reason: text,
              );
              expect(
                rect.left + paragraph.getMaxIntrinsicWidth(double.infinity),
                lessThanOrEqualTo(safe.right + 0.5),
                reason: '$text, whole',
              );
            }
            final mark = tester.getRect(find.byType(ReplayWatermark));
            expect(mark.left, safe.left);
            expect(mark.bottom, closeTo(safe.bottom, 0.5));
            if (cover) {
              // The card's words, and nothing of the replay's top.
              expect(find.textContaining(' of '), findsNothing);
              expect(
                find.textContaining('messages', findRichText: true),
                findsOneWidget,
              );
            } else {
              // The numbers on two lines in a social network's box.
              final team = tester.getRect(find.textContaining(' of '));
              final talk = tester.getRect(find.textContaining('message'));
              if (shape.statLines == 2) {
                expect(talk.top, greaterThanOrEqualTo(team.bottom - 0.5));
              } else {
                expect(talk.center.dy, closeTo(team.center.dy, 0.5));
              }
            }
            expect(tester.takeException(), isNull);
            // SHOTS=/tmp/replay flutter test test/replay_export_test.dart
            final folder = Platform.environment['SHOTS'];
            if (folder != null) {
              final render =
                  boundary.currentContext!.findRenderObject()!
                      as RenderRepaintBoundary;
              final image = await tester.runAsync(
                () => render.toImage(pixelRatio: 2),
              );
              final bytes = await tester.runAsync(
                () => image!.toByteData(format: ui.ImageByteFormat.png),
              );
              Directory(folder).createSync(recursive: true);
              File(
                '$folder/${shape.name}-${named ? 'named' : 'plain'}'
                '${cover ? '-cover' : ''}.png',
              ).writeAsBytesSync(bytes!.buffer.asUint8List());
            }
          },
        );
      }
    }

    for (final phone in [false, true]) {
      testWidgets('the sheet offers Made for with its caption, X by default '
          '${phone ? 'on an iPhone' : 'on a Mac'}', (tester) async {
        debugDefaultTargetPlatformOverride = phone
            ? TargetPlatform.iOS
            : TargetPlatform.macOS;
        addTearDown(() => debugDefaultTargetPlatformOverride = null);
        final harness = Harness(claktoryWorkspace());
        harness.backend
          ..historyReply = fixtureOverview()
          ..historyPages = [fixtureEvents()];
        final size = phone ? const Size(390, 844) : const Size(1440, 900);
        await harness.show(tester, size: size);
        harness.page.value = AppPage.map;
        await pumpFrames(tester);
        if (phone) {
          await tester.tap(find.bySemanticsLabel('History'));
          await pumpFrames(tester);
          await tester.tap(find.bySemanticsLabel('Share replay…').last);
        } else {
          await tester.tap(
            find.descendant(
              of: find.byType(MapModeSwitch),
              matching: find.text('History'),
            ),
          );
          await pumpFrames(tester);
          await tester.tap(find.text('Share replay…'));
        }
        await pumpFrames(tester);
        expect(find.text('Made for'), findsOneWidget);
        expect(find.text('Shape'), findsNothing);
        expect(find.text('X'), findsOneWidget);
        expect(find.text(ReplayShape.x.caption), findsOneWidget);
        expect(
          tester.widget<ReplayStage>(find.byType(ReplayStage)).shape,
          ReplayShape.x,
        );
        expect(tester.takeException(), isNull);
        final folder = Platform.environment['SHOTS'];
        if (folder != null) {
          final view = tester.binding.renderViews.first;
          final layer = view.debugLayer! as OffsetLayer;
          final image = await tester.runAsync(
            () => layer.toImage(Offset.zero & size, pixelRatio: 2),
          );
          final bytes = await tester.runAsync(
            () => image!.toByteData(format: ui.ImageByteFormat.png),
          );
          Directory(folder).createSync(recursive: true);
          File('$folder/sheet-${phone ? 'iphone' : 'mac'}.png')
              .writeAsBytesSync(bytes!.buffer.asUint8List());
        }
      });
    }
  });

  group('its moments', () {
    setUpAll(loadGeist);

    HistoryController moments({String? project}) {
      final (:overview, :events) = momentsHistory();
      final timeline = HistoryTimeline.of(overview);
      final scene = HistoryScene.build(timeline);
      return HistoryController(_NoSource())
        ..timeline = timeline
        ..scene = scene
        ..routes = Routes(scene)
        ..log = (HistoryLog()..add(events))
        ..project = project
        ..loaded = true;
    }

    int frameAt(double seconds) => (seconds * replayFps).round();

    for (final length in ReplayLength.values) {
      test('${length.title}: up to three highlights, best first, played in '
          'the order they happened, clear of the ends and of each other', () {
        final video = ReplayVideo(moments(), length: length);
        final highlights = video.highlights;
        // Five at once, five joining and the other Claktory; the new
        // project, fourth best, waits.
        expect(
          [for (final it in highlights) it.moment],
          [ReplayMoment.atOnce, ReplayMoment.joined, ReplayMoment.connected],
        );
        expect([for (final it in highlights) it.count], [5, 5, 0]);
        final span = length == ReplayLength.half ? 2.4 : 3.2;
        expect(video.highlightFor, span);
        for (var k = 0; k < highlights.length; k++) {
          final start = highlights[k].start;
          expect(start, greaterThanOrEqualTo(3));
          expect(start + span, lessThanOrEqualTo(video.seconds - 4.5));
          if (k > 0) {
            expect(start - highlights[k - 1].start, greaterThanOrEqualTo(4));
          }
          // Its hour plays in its seconds.
          final warp = video.video.warp!;
          expect(highlights[k].to - highlights[k].from, hour);
          expect(
            warp.playAt(highlights[k].to) - warp.playAt(highlights[k].from),
            closeTo(span, 1e-9),
          );
        }
        // Its middle is the moment: five working at once, as the top
        // block counts them then.
        final busiest = highlights.first;
        video.step(
          frameAt(busiest.start + span / 2),
          ShareWords(video.scene, const ReplayPrivacy()),
        );
        expect(video.working.working, 5);
        video.dispose();
      });
    }

    test('the other Claktory: its first message, framed with the agent it '
        'reached; none without one', () {
      final video = ReplayVideo(moments(), length: ReplayLength.half);
      final connected = video.moments.singleWhere(
        (it) => it.moment == ReplayMoment.connected,
      );
      expect(connected.at, day1 + 80.5 * hour);
      final ids = {
        for (final node in connected.nodes)
          video.timeline.nodes[node - 1].node.id,
      };
      expect(ids, {'pipe:x', 'agent:a0'});
      video.dispose();
      final (:overview, :events) = momentsHistory();
      final quiet = HistoryLog()
        ..add(
          events
            ..kind.setAll(0, [
              for (final kind in events.kind)
                kind == HistoryEventKind.HISTORY_EVENT_KIND_PIPE_IN
                    ? HistoryEventKind.HISTORY_EVENT_KIND_TASK
                    : kind,
            ]),
        );
      final timeline = HistoryTimeline.of(overview);
      final none = ReplayVideo(
        HistoryController(_NoSource())
          ..timeline = timeline
          ..scene = HistoryScene.build(timeline)
          ..log = quiet
          ..loaded = true,
        length: ReplayLength.half,
      );
      expect(
        none.moments.where((it) => it.moment == ReplayMoment.connected),
        isEmpty,
      );
      none.dispose();
    });

    test('a new project: begun after the first tenth, with three agents in '
        'a day of it, framed as its third arrives', () {
      final video = ReplayVideo(moments(), length: ReplayLength.half);
      final started = video.moments.singleWhere(
        (it) => it.moment == ReplayMoment.project,
      );
      expect(started.at, day1 + 38 * hour);
      // Its window opens a fifth of an hour before B2 comes.
      expect(started.from, day1 + 42 * hour - 0.2 * hour);
      video.dispose();
      // Core, there from the start, and Shop's with its third agent more
      // than a day on: neither.
      final (:overview, :events) = momentsHistory();
      for (final it in overview.nodes) {
        if (it.node.id == 'agent:b2') {
          it.present
            ..clear()
            ..add(span(day1 + 63 * hour));
        }
      }
      final timeline = HistoryTimeline.of(overview);
      final late = ReplayVideo(
        HistoryController(_NoSource())
          ..timeline = timeline
          ..scene = HistoryScene.build(timeline)
          ..log = (HistoryLog()..add(events))
          ..loaded = true,
        length: ReplayLength.half,
      );
      expect(
        late.moments.where((it) => it.moment == ReplayMoment.project),
        isEmpty,
      );
      late.dispose();
    });

    test('one project: only its own moments; a quiet stretch before them '
        'plays quickly, so two a day apart need a minute', () {
      final video = ReplayVideo(
        moments(project: 'shop'),
        length: ReplayLength.minute,
      );
      expect(
        [for (final it in video.highlights) it.moment],
        [ReplayMoment.project, ReplayMoment.joined],
      );
      video.dispose();
    });

    test('no moment in a team that never had one: three at once, three '
        'joining, a first project or another Claktory', () {
      final timeline = HistoryTimeline.of(
        fixtureOverview()
          ..nodes.removeWhere(
            (it) =>
                it.node.kind == MapNodeKind.MAP_NODE_KIND_PIPE ||
                it.node.kind == MapNodeKind.MAP_NODE_KIND_PROJECT,
          ),
      );
      final video = ReplayVideo(
        HistoryController(_NoSource())
          ..timeline = timeline
          ..scene = HistoryScene.build(timeline)
          ..log = (HistoryLog()..add(fixtureEvents()))
          ..loaded = true,
        length: ReplayLength.half,
      );
      expect(video.highlights, isEmpty);
      video.dispose();
    });

    test('its pace: each hour as the square root of its messages, a fifth of '
        'the average hour at the least', () {
      final busy = ReplayVideo(moments(), length: ReplayLength.half);
      double seconds(ReplayVideo video, int from) {
        final warp = video.video.warp!;
        return warp.playAt(day1 + (from + 1) * hour.toDouble()) -
            warp.playAt(day1 + from * hour.toDouble());
      }

      // Hour 28: the burst's 120 and the usual 3; hour 10: the usual 3.
      expect(
        seconds(busy, 28) / seconds(busy, 10),
        closeTo(math.sqrt(41), 1e-6),
      );
      // A task doesn't count.
      expect(seconds(busy, 9), closeTo(seconds(busy, 10), 1e-9));
      expect(busy.video.warp!.duration, closeTo(30 - 2 - 4, 1e-9));
      busy.dispose();
      // Three hours of two messages in 48: the hours with none play for
      // a fifth of the average hour.
      final quiet = ReplayVideo(loaded(), length: ReplayLength.half);
      expect(
        seconds(quiet, 10) / seconds(quiet, 3),
        closeTo(0.2 * 3 / 48, 1e-6),
      );
      quiet.dispose();
    });

    test('how busy each frame is: full on the peak, more in a burst than a '
        'quiet hour, 0.8 at least in a highlight', () {
      final video = ReplayVideo(moments(), length: ReplayLength.half);
      final words = ShareWords(video.scene, const ReplayPrivacy());
      final quiet = <double>[];
      final burst = <double>[];
      for (var i = 0; i < video.frames; i++) {
        video.step(i, words);
        expect(video.activity, inInclusiveRange(0, 1));
        if (video.part == ReplayPart.peak) expect(video.activity, 1);
        if (video.highlight case final shown? when shown.push == 1) {
          expect(video.activity, greaterThanOrEqualTo(0.8));
        }
        if (video.part != ReplayPart.replay || video.highlight != null) {
          continue;
        }
        final h = (video.time - day1) / hour;
        if (h > 29 && h < 29.9) burst.add(video.activity);
        if (h > 40 && h < 48) quiet.add(video.activity);
      }
      expect(burst, isNotEmpty);
      expect(quiet, isNotEmpty);
      expect(burst.reduce(math.min), greaterThan(quiet.reduce(math.max)));
      video.dispose();
    });

    test('the tally never counts more working than agents, keeps the '
        "end's working count over the rewind, and counts the board's team "
        'on every frame; the rewind ends at the start', () {
      final (:overview, :events) = momentsHistory();
      // History begins an hour before anyone's there: the replay's first
      // frame, at its start, has no team.
      overview.startMs = Int64(day1 - hour);
      // Rivet and Core's four working at the end (their runs at hour 30
      // the last before these).
      for (final node in [rivet, 4, 5, 6, 7]) {
        events
          ..runNode.add(node)
          ..runStart.add(Int64(node == rivet ? 65 * hour : 0))
          ..runMs.add(Int64(2 * hour));
      }
      final timeline = HistoryTimeline.of(overview);
      final scene = HistoryScene.build(timeline);
      final video = ReplayVideo(
        HistoryController(_NoSource())
          ..timeline = timeline
          ..scene = scene
          ..routes = Routes(scene)
          ..log = (HistoryLog()..add(events))
          ..loaded = true,
        length: ReplayLength.half,
      );
      final words = ShareWords(video.scene, const ReplayPrivacy());
      final shown = <({int working, int agents, int team})>[];
      int? atRewind;
      for (var i = 0; i < video.frames; i++) {
        video.step(i, words);
        shown.add((
          working: video.shownWorking,
          agents: video.shownAgents,
          team: video.working.total,
        ));
        expect(video.shownWorking, lessThanOrEqualTo(video.shownAgents));
        if (video.part == ReplayPart.rewind) {
          atRewind ??= video.shownWorking;
          expect(video.shownWorking, math.min(atRewind, video.shownAgents));
        }
      }
      final first = frameAt(ReplayVideo.replayStart);
      expect(video.scene.agentsAt(video.video.log, video.from).total, 0);
      // Never another team than the picture's, the rewind's end included.
      for (final frame in shown) {
        expect(frame.agents, frame.team);
      }
      // Back at the start by the rewind's last frame: nothing of the end's
      // team is left for the replay to fade.
      expect(shown[first - 1].team, shown[first].team);
      expect(atRewind, greaterThan(0));
      video.dispose();
    });

    test('an agent working only seconds at a time still counts as working '
        'on the frames that stand for them', () {
      final (:overview, :events) = momentsHistory();
      // Only Rivet works: ten seconds every three hours, from hour 10.
      events
        ..runNode.clear()
        ..runStart.clear()
        ..runMs.clear();
      for (var m = 0; m < 12; m++) {
        events
          ..runNode.add(rivet)
          ..runStart.add(Int64(m == 0 ? 10 * hour : 3 * hour))
          ..runMs.add(Int64(10000));
      }
      final timeline = HistoryTimeline.of(overview);
      final video = ReplayVideo(
        HistoryController(_NoSource())
          ..timeline = timeline
          ..scene = HistoryScene.build(timeline)
          ..log = (HistoryLog()..add(events))
          ..loaded = true,
        length: ReplayLength.half,
      );
      final words = ShareWords(video.scene, const ReplayPrivacy());
      var counted = 0;
      var atTheInstant = 0;
      for (var i = 0; i < video.frames; i++) {
        video.step(i, words);
        if (video.part != ReplayPart.replay) continue;
        counted = math.max(counted, video.working.working);
        if (video.video.log.running(rivet, video.time)) atTheInstant++;
      }
      // A frame here stands for far more than a minute: at the frames'
      // own instants Rivet is never at work.
      expect(atTheInstant, 0);
      expect(counted, 1);
      video.dispose();
    });

    /// [video]'s replay, frame by frame: what it counted working and what
    /// the top block showed.
    List<({int working, int shown})> countsOver(ReplayVideo video) {
      final words = ShareWords(video.scene, const ReplayPrivacy());
      return [
        for (var i = 0; i < video.frames; i++)
          if ((video..step(i, words)).part == ReplayPart.replay)
            (working: video.working.working, shown: video.shownWorking),
      ];
    }

    ReplayVideo withRuns(void Function(HistoryEvents events) runs) {
      final (:overview, :events) = momentsHistory();
      events
        ..runNode.clear()
        ..runStart.clear()
        ..runMs.clear();
      runs(events);
      final timeline = HistoryTimeline.of(overview);
      return ReplayVideo(
        HistoryController(_NoSource())
          ..timeline = timeline
          ..scene = HistoryScene.build(timeline)
          ..log = (HistoryLog()..add(events))
          ..loaded = true,
        length: ReplayLength.half,
      );
    }

    test('the working count rises at once and falls only after half a '
        'second, so it never flickers down', () {
      // Rivet working on and off every hour from hour 10 to 20.
      final video = withRuns((events) {
        for (var m = 0; m < 10; m++) {
          events
            ..runNode.add(rivet)
            ..runStart.add(Int64(m == 0 ? 10 * hour : hour))
            ..runMs.add(Int64(30 * 60000));
        }
      });
      final counts = countsOver(video);
      final hold = (ReplayVideo.holdWorking * replayFps).round();
      var flips = 0;
      var falls = 0;
      for (var i = 1; i < counts.length; i++) {
        final (:working, :shown) = counts[i];
        // Never less than what works on the frame.
        expect(shown, greaterThanOrEqualTo(working), reason: 'frame $i');
        if (working != counts[i - 1].working) flips++;
        if (shown < counts[i - 1].shown) {
          falls++;
          // Down only after counting fewer for the whole hold.
          for (var k = i - hold; k <= i; k++) {
            expect(counts[k].working, lessThan(counts[i - 1].shown));
          }
        }
      }
      expect(falls, greaterThan(0));
      expect(falls * 2, lessThanOrEqualTo(flips));
      video.dispose();
    });

    test('work that comes and goes within a frame or two shows as it '
        'happens', () {
      // Only Rivet works: ten minutes every hour and a half, from hour 2.
      final video = withRuns((events) {
        for (var m = 0; m < 40; m++) {
          events
            ..runNode.add(rivet)
            ..runStart.add(Int64(m == 0 ? 2 * hour : 90 * 60000))
            ..runMs.add(Int64(10 * 60000));
        }
      });
      final counts = countsOver(video);
      expect(counts.where((count) => count.working > 0), isNotEmpty);
      for (final (i, (:working, :shown)) in counts.indexed) {
        expect(shown, greaterThanOrEqualTo(working), reason: 'frame $i');
      }
      video.dispose();
    });

    test('in a highlight the rest of the board dims to 35%, and its wires '
        'further', () {
      final video = ReplayVideo(moments(), length: ReplayLength.half);
      final words = ShareWords(video.scene, const ReplayPrivacy());
      video.step(frameAt(video.highlights.first.start - 0.5), words);
      expect(video.still!.wires, 0.28);
      final joined = video.highlights[1];
      video.step(frameAt(joined.start + video.highlightFor / 2), words);
      expect(video.highlight!.push, 1);
      final scene = video.scene;
      for (final chip in video.still!.chips) {
        final id = scene.chips[chip.chip].id;
        expect(
          chip.opacity,
          closeTo(
            const [
                  'agent:b3',
                  'agent:b4',
                  'agent:b5',
                  'agent:b6',
                  'agent:b7',
                ].contains(id)
                ? 1
                : 0.35,
            1e-9,
          ),
          reason: id,
        );
      }
      int box(String id) => scene.boxes.indexWhere((b) => b.box.id == id);
      expect(video.still!.boxOpacity[box('project:shop')], 1);
      expect(video.still!.boxOpacity[box('project:core')], closeTo(0.35, 1e-9));
      expect(video.still!.wires, closeTo(0.28 * 0.35, 1e-9));
      video.dispose();
    });

    test('the camera pushes in on what a highlight frames, up to 2.2 times '
        'as large as at rest, never smaller', () {
      final video = ReplayVideo(moments(), length: ReplayLength.half);
      final words = ShareWords(video.scene, const ReplayPrivacy());
      final joined = video.highlights[1];
      video.step(frameAt(joined.start + video.highlightFor / 2), words);
      const area = Rect.fromLTWH(20, 100, 500, 300);
      final rest = ReplayStage.pushedFit(video.camera!, area, null);
      final pushed = ReplayStage.pushedFit(
        video.camera!,
        area,
        video.highlight,
      );
      final scale = pushed.entry(0, 0) / rest.entry(0, 0);
      expect(scale, greaterThan(1));
      expect(scale, lessThanOrEqualTo(2.2 + 1e-9));
      // Its agents in the picture, clear of its edges.
      expect(
        area
            .deflate(12)
            .contains(MatrixUtils.transformPoint(pushed, joined.frame!.center)),
        isTrue,
      );
      // A frame larger than the view at rest isn't drawn smaller.
      final wide = (
        highlight: joined..frame = video.camera!.inflate(500),
        push: 1.0,
        line: 1.0,
        rise: 1.0,
      );
      expect(
        ReplayStage.pushedFit(video.camera!, area, wide).entry(0, 0),
        closeTo(rest.entry(0, 0), 1e-9),
      );
      video.dispose();
    });

    test('over the rewind the camera holds all that is drawn, and only ever '
        'closes in', () {
      final video = ReplayVideo(moments(), length: ReplayLength.half);
      final words = ShareWords(video.scene, const ReplayPrivacy());
      Rect? last;
      for (
        var i = frameAt(ReplayVideo.rewindAt);
        i < frameAt(ReplayVideo.replayStart);
        i++
      ) {
        video.step(i, words);
        expect(video.part, ReplayPart.rewind);
        final camera = video.camera!.inflate(0.5);
        for (final chip in video.still!.chips) {
          final node = video.scene.chips[chip.chip].chip.node;
          if (node.kind != MapNodeKind.MAP_NODE_KIND_AGENT) continue;
          expect(
            camera.contains(chip.rect.topLeft) &&
                camera.contains(chip.rect.bottomRight),
            isTrue,
            reason: 'frame $i: ${chip.rect} outside $camera',
          );
        }
        if (last != null) {
          expect(video.camera!.width, lessThanOrEqualTo(last.width + 1e-6));
          expect(video.camera!.height, lessThanOrEqualTo(last.height + 1e-6));
        }
        last = video.camera;
      }
      // It came in from the end's framing toward the start's.
      video.step(frameAt(ReplayVideo.rewindAt), words);
      final first = video.camera!;
      expect(last!.width, lessThan(first.width));
      video.dispose();
    });

    for (final shape in ReplayShape.values) {
      testWidgets('${shape.title}: from the cover into the replay, the team '
          'never runs under the watermark', (tester) async {
        final video = ReplayVideo(moments(), length: ReplayLength.half);
        const privacy = ReplayPrivacy();
        final words = ShareWords(video.scene, privacy);
        final frame = ValueNotifier(0);
        video.step(0, words);
        await Harness(claktoryWorkspace()).show(
          tester,
          size: const Size(1000, 1000),
          home: Align(
            alignment: Alignment.topLeft,
            child: ValueListenableBuilder(
              valueListenable: frame,
              builder: (context, _, _) => ReplayStage(
                video: video,
                shape: shape,
                privacy: privacy,
                person: Person(),
              ),
            ),
          ),
        );
        final mark = tester.getRect(find.byType(ReplayWatermark));
        for (
          var i = frameAt(ReplayVideo.peakAt);
          i <= frameAt(ReplayVideo.replayStart);
          i++
        ) {
          video.step(i, words);
          frame.value = i;
          await tester.pump();
          // Each board's clip, less the room kept round what it frames.
          final boards = find.ancestor(
            of: find.byType(HistoryBoard),
            matching: find.byType(ClipRect),
          );
          for (final board in boards.evaluate()) {
            final box = board.renderObject! as RenderBox;
            final rect = box.localToGlobal(Offset.zero) & box.size;
            if (rect.height >=
                tester.getSize(find.byType(ReplayStage)).height) {
              continue;
            }
            expect(
              rect.deflate(24).overlaps(mark),
              isFalse,
              reason: 'frame $i: ${rect.deflate(24)} over $mark',
            );
          }
        }
        video.dispose();
      });
    }

    for (final privacy in [
      const ReplayPrivacy(),
      const ReplayPrivacy(dates: true),
    ]) {
      testWidgets('the card\'s words and the top block never show at once'
          '${privacy.dates ? ', tokens and all' : ''}', (tester) async {
        final video = ReplayVideo(moments(), length: ReplayLength.half);
        final words = ShareWords(video.scene, privacy);
        final frame = ValueNotifier(0);
        video.step(0, words);
        await Harness(claktoryWorkspace()).show(
          tester,
          size: const Size(1000, 1000),
          home: Align(
            alignment: Alignment.topLeft,
            child: ValueListenableBuilder(
              valueListenable: frame,
              builder: (context, _, _) => ReplayStage(
                video: video,
                shape: ReplayShape.x,
                privacy: privacy,
                person: Person(),
              ),
            ),
          ),
        );
        double shows(Finder words) {
          var most = 0.0;
          for (final element in words.evaluate()) {
            var opacity = 1.0;
            element.visitAncestorElements((a) {
              final widget = a.widget;
              if (widget is Opacity) opacity *= widget.opacity;
              return widget is! ReplayStage;
            });
            most = math.max(most, opacity);
          }
          return most;
        }

        final top = find.byType(ReplayStats);
        final edges = [
          for (
            var i = frameAt(ReplayVideo.peakAt);
            i <= frameAt(ReplayVideo.replayStart);
            i++
          )
            i,
          for (
            var i = frameAt(30 - ReplayVideo.cardFor) - 1;
            i <=
                frameAt(30 - ReplayVideo.cardFor + ReplayVideo.cardEntrance) +
                    1;
            i++
          )
            i,
        ];
        for (final i in edges) {
          video.step(i, words);
          frame.value = i;
          await tester.pump();
          final lines = find.descendant(
            of: find.byWidgetPredicate(
              (w) => w.runtimeType.toString() == '_EndCard',
            ),
            matching: find.byType(Text),
          );
          final a = shows(lines);
          final b = shows(
            find.descendant(of: top, matching: find.byType(Text)),
          );
          expect(a > 0 && b > 0, isFalse, reason: 'frame $i: card $a, top $b');
        }
        video.dispose();
      });
    }

    for (final length in ReplayLength.values) {
      testWidgets('${length.title}: its soundtrack is the bed, a swell at each '
          'highlight, and a tick as messages land, louder when busier, at '
          'most 6 a second', (tester) async {
        final video = ReplayVideo(moments(), length: length);
        final words = ShareWords(video.scene, const ReplayPrivacy());
        final json = (await tester.runAsync(
          () => rootBundle.loadString('assets/replay-sound/cues.json'),
        ))!;
        final rules = ReplayCues.parse(json, video.seconds.round())!;
        final track = ReplaySoundtrack(rules, video);
        final activity = <double, double>{};
        var landings = 0;
        for (var i = 0; i < video.frames; i++) {
          video.step(i, words);
          track.frame(video);
          activity[video.at] = video.activity;
          if (video.arrivals.any((a) => a.age * 0.25 < 1 / replayFps)) {
            landings++;
          }
        }
        double db(double gain) => 20 * math.log(gain) / math.ln10;
        final cues = track.cues;
        expect(cues.first, (
          file: 'bed-${video.seconds.round()}.m4a',
          at: 0.0,
          gain: 1.0,
        ));
        final swells = cues.where((c) => c.file == 'swell.m4a').toList();
        expect(
          [for (final c in swells) c.at],
          [for (final h in video.highlights) h.start],
        );
        expect(swells, isNotEmpty);
        for (final c in swells) {
          expect(db(c.gain), closeTo(-2, 1e-9));
        }
        final ticks = cues.where((c) => c.file.startsWith('tick-')).toList();
        expect(ticks.length, greaterThan(10));
        expect(ticks.length, lessThan(landings));
        for (final (k, c) in ticks.indexed) {
          expect(c.file, 'tick-${k % 4 + 1}.m4a');
          expect(c.at, greaterThanOrEqualTo(2.0));
          expect(c.at, lessThan(video.seconds - 4));
          expect(db(c.gain), closeTo(-32 + 24 * activity[c.at]!, 1e-9));
          if (k > 0) {
            expect(c.at - ticks[k - 1].at, greaterThanOrEqualTo(0.12 - 1e-9));
          }
          expect(
            ticks.where((o) => o.at <= c.at && c.at - o.at < 1).length,
            lessThanOrEqualTo(6),
          );
        }
        // Busier, louder: the loudest tick well above the quietest.
        final gains = [for (final c in ticks) db(c.gain)]..sort();
        expect(gains.last - gains.first, greaterThan(6));
        video.dispose();
      });
    }

    test('no soundtrack for a length the cues have no bed for', () {
      expect(ReplayCues.parse('{"beds": {"30": {}}}', 45), isNull);
    });

    test("a highlight's words: how many, never a name, a project's only "
        'with Project names, and when only with Dates', () {
      final video = ReplayVideo(moments(), length: ReplayLength.half);
      final [busiest, joined, connected] = video.highlights;
      String line(ReplayHighlight it, [ReplayPrivacy? privacy]) =>
          replayHighlightWords(
            it,
            video,
            privacy ?? const ReplayPrivacy(),
          ).line;
      expect(line(busiest), '5 agents at once');
      expect(line(joined), '5 new agents in a day');
      expect(line(connected), 'Connected to another Claktory');
      expect(
        replayHighlightWords(busiest, video, const ReplayPrivacy()).date,
        isNull,
      );
      // The hour it began, or the day.
      final at = DateTime.fromMillisecondsSinceEpoch(day1 + 30 * hour);
      const weekdays = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
      final day = withClock(
        Clock.fixed(at),
        () => '${weekdays[at.weekday - 1]} ${at.day} Nov',
      );
      final twelve = at.hour % 12 == 0 ? 12 : at.hour % 12;
      withClock(Clock.fixed(at), () {
        expect(
          replayHighlightWords(
            busiest,
            video,
            const ReplayPrivacy(dates: true),
            h24: false,
          ).date,
          '$day, $twelve ${at.hour < 12 ? 'AM' : 'PM'}',
        );
        expect(
          replayHighlightWords(
            busiest,
            video,
            const ReplayPrivacy(dates: true),
          ).date,
          '$day, ${'${at.hour}'.padLeft(2, '0')}:00',
        );
        final joinedAt = DateTime.fromMillisecondsSinceEpoch(joined.at.round());
        expect(
          replayHighlightWords(
            joined,
            video,
            const ReplayPrivacy(dates: true),
          ).date,
          '${weekdays[joinedAt.weekday - 1]} ${joinedAt.day} Nov',
        );
      });
      final shop = ReplayVideo(
        moments(project: 'shop'),
        length: ReplayLength.minute,
      );
      final started = shop.highlights.first;
      expect(
        replayHighlightWords(
          started,
          shop,
          const ReplayPrivacy(names: true),
        ).line,
        'A new project starts',
      );
      expect(
        replayHighlightWords(
          started,
          shop,
          const ReplayPrivacy(projects: true),
        ).line,
        'New project: Shop',
      );
      video.dispose();
      shop.dispose();
    });

    test('messages travel as comets; through another Claktory, as before; '
        'and the cards they reach light up', () {
      final video = ReplayVideo(moments(), length: ReplayLength.half);
      final words = ShareWords(video.scene, const ReplayPrivacy());
      var pipes = 0;
      var arrived = 0;
      for (var i = 0; i < video.frames; i++) {
        video.step(i, words);
        expect(video.comets.where((it) => it.kind == PulseKind.pipe), isEmpty);
        final moving = video.still!.moving!;
        expect(moving.pulses.where((it) => it.kind != PulseKind.pipe), isEmpty);
        pipes += moving.pulses.length;
        for (final tick in video.arrivals) {
          arrived++;
          expect(tick.age, inInclusiveRange(0, 1));
          expect(video.scene.chips[tick.chip].id, startsWith('agent:'));
        }
      }
      expect(pipes, greaterThan(0));
      expect(arrived, greaterThan(0));
      video.dispose();
    });

    for (final shape in ReplayShape.values) {
      testWidgets('${shape.title}: a highlight says what happened over the '
          'watermark, the board making room; its first frame is its last', (
        tester,
      ) async {
        const privacy = ReplayPrivacy(dates: true);
        final video = ReplayVideo(moments(), length: ReplayLength.half);
        final words = ShareWords(video.scene, privacy);
        final boundary = GlobalKey();
        final drawn = ValueNotifier(0);
        Future<Uint8List> shot(String name) async {
          if (drawn.value++ == 0) {
            await Harness(claktoryWorkspace()).show(
              tester,
              size: const Size(1000, 1000),
              home: Align(
                alignment: Alignment.topLeft,
                child: RepaintBoundary(
                  key: boundary,
                  child: ValueListenableBuilder(
                    valueListenable: drawn,
                    builder: (context, _, _) => ReplayStage(
                      video: video,
                      shape: shape,
                      privacy: privacy,
                      person: Person(name: 'Matt', initials: 'MS'),
                    ),
                  ),
                ),
              ),
            );
          } else {
            await tester.pump();
          }
          final render =
              boundary.currentContext!.findRenderObject()!
                  as RenderRepaintBoundary;
          final image = await tester.runAsync(
            () => render.toImage(pixelRatio: 2),
          );
          final bytes = (await tester.runAsync(
            () => image!.toByteData(format: ui.ImageByteFormat.png),
          ))!.buffer.asUint8List();
          image!.dispose();
          final folder = Platform.environment['SHOTS'];
          if (folder != null) {
            Directory(folder).createSync(recursive: true);
            File('$folder/${shape.name}-$name.png').writeAsBytesSync(bytes);
          }
          return bytes;
        }

        // A quiet frame and a busy one, outside the highlights.
        double? quiet;
        double? busy;
        final shots = <int, String>{
          frameAt(1.25): '1.25s',
          frameAt(1.75): '1.75s',
          for (final (k, it) in video.highlights.indexed)
            frameAt(it.start + video.highlightFor / 2): 'highlight-${k + 1}',
        };
        for (var i = 0; i < video.frames; i++) {
          video.step(i, words);
          if (video.part != ReplayPart.replay || video.highlight != null) {
            continue;
          }
          if (quiet == null || video.activity < quiet) quiet = video.activity;
          if (busy == null || video.activity > busy) busy = video.activity;
        }
        for (var i = 0; i < video.frames; i++) {
          video.step(i, words);
          if (video.part == ReplayPart.replay && video.highlight == null) {
            if (video.activity == quiet) shots.putIfAbsent(i, () => 'quiet');
            if (video.activity == busy) shots.putIfAbsent(i, () => 'busy');
          }
        }
        video.step(0, words);
        final first = await shot('first');
        for (final MapEntry(key: i, value: name)
            in (shots.entries.toList()
              ..sort((a, b) => a.key.compareTo(b.key)))) {
          video.step(i, words);
          await shot(name);
          if (name.startsWith('highlight')) {
            final line = replayHighlightWords(
              video.highlight!.highlight,
              video,
              privacy,
              h24: false,
            );
            final said = find.text(line.line);
            expect(said, findsOneWidget);
            expect(find.text(line.date!), findsOneWidget);
            final mark = tester.getRect(find.byType(ReplayWatermark));
            expect(
              tester.getRect(find.text(line.date!)).bottom,
              lessThanOrEqualTo(mark.top),
            );
            // The board ends above the line.
            final board = tester.getRect(
              find
                  .ancestor(
                    of: find.byType(HistoryBoard),
                    matching: find.byType(ClipRect),
                  )
                  .first,
            );
            expect(board.bottom, lessThanOrEqualTo(tester.getRect(said).top));
          } else {
            expect(find.textContaining('agents at once'), findsNothing);
          }
        }
        video.step(video.frames - 1, words);
        expect(await shot('last'), first);
        video.dispose();
      });
    }
  });

  group('at the largest text', () {
    // The real font's widths: the test font's squares wrap everything.
    setUpAll(loadGeist);

    testWidgets("on a small phone, Made for's and Length's choices read whole "
        "under their names (Zucchero's row 512)", (tester) async {
      tester.platformDispatcher.textScaleFactorTestValue = 3.12;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = Harness(claktoryWorkspace());
      harness.backend
        ..historyReply = fixtureOverview()
        ..historyPages = [fixtureEvents()];
      await harness.show(tester, size: const Size(375, 667));
      harness.page.value = AppPage.map;
      await pumpFrames(tester);
      await tester.tap(find.bySemanticsLabel('History'));
      await pumpFrames(tester);
      await tester.tap(find.bySemanticsLabel('Share replay…').last);
      await pumpFrames(tester);
      expect(tester.takeException(), isNull);
      for (final choice in ['X', '30 seconds']) {
        final words = find.text(choice);
        expect(words, findsOneWidget, reason: choice);
        final paragraph = tester.renderObject<RenderParagraph>(words);
        // One line (two were 104 pt, three 240).
        expect(paragraph.size.height, lessThan(80), reason: choice);
      }
    });
  });
}

/// The mvhd, tkhd and mdhd boxes' two dates each, wherever they are.
List<int> _dates(Uint8List bytes) {
  final data = ByteData.sublistView(bytes);
  final out = <int>[];
  for (final name in ['mvhd', 'tkhd', 'mdhd']) {
    final tag = name.codeUnits;
    for (var i = 4; i + 4 <= bytes.length; i++) {
      if (bytes[i] == tag[0] &&
          bytes[i + 1] == tag[1] &&
          bytes[i + 2] == tag[2] &&
          bytes[i + 3] == tag[3]) {
        final version = bytes[i + 4];
        if (version == 0) {
          out
            ..add(data.getUint32(i + 8))
            ..add(data.getUint32(i + 12));
        }
      }
    }
  }
  return out;
}

class _NoSource implements HistorySource {
  @override
  Future<HistoryOverview> overview({String project = ''}) =>
      Completer<HistoryOverview>().future;

  @override
  Future<HistoryEvents> events(
    List<int> cursor, {
    double? until,
    String project = '',
  }) => Completer<HistoryEvents>().future;

  @override
  Future<void> watch(bool on, {String project = ''}) async {}

  @override
  Stream<HistoryEvents> get pushes => const Stream.empty();

  @override
  ValueListenable<Int64> get changed => ValueNotifier(Int64.ZERO);
}
