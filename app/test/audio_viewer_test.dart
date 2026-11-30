// Sound files: the audio viewer's controller over the app's one player
// (never playing on its own, one sound at a time with voice messages), its
// waveform as the scrubber, and which files open in it.
import 'package:factory_app/audio.dart';
import 'package:factory_app/identity.dart' show Space;
import 'package:factory_app/layout.dart' show viewerKindFor;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/viewers/audio.dart';
import 'package:factory_app/viewers/video.dart' show Timeline;
import 'package:factory_app/review_tile.dart' show reviewGlyphFor;
import 'package:fixnum/fixnum.dart';
import 'package:flutter/semantics.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'panes_test.dart' show beside, leaf, snapshot;
import 'voice_test.dart' show FakeAudio, io;

/// Every file plays here, 3:40 long; each stop counted.
class _Sounds extends FakeAudio {
  var stops = 0;

  @override
  Future<Duration> prepare(String path) async =>
      const Duration(minutes: 3, seconds: 40);

  @override
  Future<void> stop() async => stops++;
}

const _song = '/w/song.ogg';

void main() {
  test("a waveform's bars are each the loudest of their share", () {
    expect(resampleLevels([0.1, 0.9, 0.2, 0.3, 0.5, 0.4], 3), [0.9, 0.3, 0.5]);
    // More bars than levels: each level stretched over its bars.
    expect(resampleLevels([0.2, 0.8], 4), [0.2, 0.2, 0.8, 0.8]);
    expect(resampleLevels([], 4), isEmpty);
  });

  test('sound files open in the audio viewer, with its glyph', () {
    for (final name in [
      'a.mp3',
      'b.M4A',
      'c.flac',
      'd.ogg',
      'e.opus',
      'f.wav',
    ]) {
      expect(viewerKindFor('/w/$name'), 'audio', reason: name);
    }
    expect(viewerKindFor('/w/clip.mp4'), 'video');
    expect(reviewGlyphFor('/w/a.mp3'), 'audio-lines');
  });

  group('a sound file', () {
    late FakeAudio audio;
    late VoicePlayer player;
    late AudioFileController controller;

    setUp(() {
      audio = FakeAudio()
        ..lengths['/tmp/song.mp3'] = const Duration(minutes: 3, seconds: 40);
      player = VoicePlayer(output: audio);
      controller = AudioFileController(player: player);
    });

    tearDown(() {
      controller.dispose();
      player.dispose();
    });

    void say(String path, Duration at, AudioState state) => audio.say(
      AudioPosition(
        path: path,
        position: at,
        duration: const Duration(minutes: 3, seconds: 40),
        state: state,
      ),
    );

    test('opens paused at its start, its length known, and plays only when '
        'asked, named for the system controls', () async {
      await controller.open(
        '/tmp/song.mp3',
        title: 'song.mp3',
        subtitle: 'Studio',
      );
      expect(controller.ready, isTrue);
      expect(controller.duration, const Duration(minutes: 3, seconds: 40));
      expect(controller.position, Duration.zero);
      expect(audio.played, isEmpty);
      await controller.toggle();
      expect(audio.played, ['/tmp/song.mp3']);
      expect(audio.asked.single.kind, AudioKind.file);
      expect(audio.asked.single.title, 'song.mp3');
      expect(audio.asked.single.subtitle, 'Studio');
    });

    test('put somewhere before it plays, it plays from there; ended, it '
        'goes back to its start and keeps its length', () async {
      await controller.open('/tmp/song.mp3');
      await controller.seek(const Duration(seconds: 30));
      expect(controller.position, const Duration(seconds: 30));
      await controller.toggle();
      say('/tmp/song.mp3', const Duration(seconds: 31), AudioState.playing);
      await pumpEventQueue();
      expect(controller.playing, isTrue);
      expect(controller.position, const Duration(seconds: 31));
      say(
        '/tmp/song.mp3',
        const Duration(minutes: 3, seconds: 40),
        AudioState.ended,
      );
      await pumpEventQueue();
      expect(controller.playing, isFalse);
      expect(controller.position, Duration.zero);
      expect(controller.duration, const Duration(minutes: 3, seconds: 40));
    });

    test('a voice message played meanwhile takes over: it no longer shows '
        'as playing, and goes on from where it was', () async {
      await controller.open('/tmp/song.mp3');
      await controller.toggle();
      say('/tmp/song.mp3', const Duration(seconds: 12), AudioState.playing);
      await pumpEventQueue();
      expect(controller.playing, isTrue);
      await player.playFile('/tmp/other.m4a');
      await pumpEventQueue();
      expect(controller.playing, isFalse);
      expect(controller.position, const Duration(seconds: 12));
      await controller.toggle();
      expect(audio.played.last, '/tmp/song.mp3');
    });

    test("one this device can't play says so", () async {
      await controller.open('/tmp/broken.ogg');
      expect(controller.error, "This file can't be played.");
      await controller.toggle();
      expect(audio.played, isEmpty);
    });
  });

  testWidgets('the waveform is the scrubber: a click seeks there, and a '
      'screen reader hears it as a slider moving 5 s', (tester) async {
    final semantics = tester.ensureSemantics();
    final seeks = <Duration>[];
    await tester.pumpWidget(
      Directionality(
        textDirection: TextDirection.ltr,
        child: Center(
          child: SizedBox(
            width: 400,
            child: AudioWaveform(
              levels: const [0.2, 0.9, 0.5, 0.1],
              position: const Duration(seconds: 12),
              duration: const Duration(minutes: 3, seconds: 40),
              onSeek: seeks.add,
            ),
          ),
        ),
      ),
    );
    final box = tester.getRect(find.byType(AudioWaveform));
    await tester.tapAt(Offset(box.left + box.width / 4, box.center.dy));
    expect(seeks.single, const Duration(seconds: 55));
    final node = tester.getSemantics(find.byType(AudioWaveform));
    expect(node.label, 'Position');
    expect(node.value, '0:12 of 3:40');
    tester.semantics.performAction(
      find.semantics.byLabel('Position'),
      SemanticsAction.increase,
    );
    expect(seeks.last, const Duration(seconds: 17));
    semantics.dispose();
  });

  testWidgets('without its loudness, its track is the same slider to a '
      'screen reader', (tester) async {
    final semantics = tester.ensureSemantics();
    final seeks = <Duration>[];
    await tester.pumpWidget(
      Directionality(
        textDirection: TextDirection.ltr,
        child: SoundPosition(
          position: const Duration(seconds: 12),
          duration: const Duration(minutes: 3, seconds: 40),
          onSeek: seeks.add,
          child: const SizedBox(width: 400, height: 20),
        ),
      ),
    );
    final node = tester.getSemantics(find.byType(SoundPosition));
    expect(node.label, 'Position');
    expect(node.value, '0:12 of 3:40');
    tester.semantics.performAction(
      find.semantics.byLabel('Position'),
      SemanticsAction.decrease,
    );
    expect(seeks.last, const Duration(seconds: 7));
    semantics.dispose();
  });

  group('in a pane', () {
    late _Sounds audio;
    late Harness harness;

    setUp(() {
      audio = _Sounds();
      final player = voicePlayer;
      voicePlayer = VoicePlayer(output: audio);
      addTearDown(() => voicePlayer = player);
      final data = List.filled(4000, 3);
      harness = Harness(snapshot(layout: beside('audio', _song)));
      harness.backend
        ..files[_song] = FileContent(
          path: _song,
          mime: 'audio/ogg',
          size: Int64(data.length),
          data: data,
          sha256: 'ogg1',
        )
        ..playables[_song] = FileContent(
          path: _song,
          mime: 'audio/mp4',
          preview: FilePreview.FILE_PREVIEW_MADE,
          size: Int64(data.length),
          data: data,
          sha256: 'ogg1',
          durationMs: Int64(220000),
          waveform: [0, 128, 255, 64],
        );
    });

    Workspace showing(String agent, {ViewNode? layout}) =>
        snapshot(layout: layout ?? beside('audio', _song))
          ..selectedAgentId = agent;

    List<ReadFile> reads() => [
      for (final message in harness.backend.sent)
        if (message.hasReadFile() && message.readFile.path == _song)
          message.readFile,
    ];

    Future<void> open(WidgetTester tester) async {
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      await harness.show(tester);
      await io(tester);
      await settle(tester);
    }

    Future<void> play(WidgetTester tester) async {
      await tester.tap(_button('Play'));
      await io(tester);
      audio.say(
        AudioPosition(
          path: audio.played.last,
          position: const Duration(seconds: 12),
          duration: const Duration(minutes: 3, seconds: 40),
          state: AudioState.playing,
        ),
      );
      await settle(tester);
    }

    testWidgets('it opens paused, read as this device plays it with its '
        'loudness; Play plays it, named', (tester) async {
      await open(tester);
      expect(reads().first.playable, isTrue);
      expect(reads().first.waveform, isTrue);
      expect(find.byType(AudioWaveform), findsOneWidget);
      expect(tester.widget<AudioWaveform>(find.byType(AudioWaveform)).levels, [
        0,
        128 / 255,
        1,
        64 / 255,
      ]);
      expect(audio.played, isEmpty);
      await play(tester);
      expect(audio.asked.single.kind, AudioKind.file);
      expect(audio.asked.single.title, 'song.ogg');
      expect(AudioFileController.nowPlaying.value?.source, _song);
      expect(find.text('0:12 / 3:40'), findsOneWidget);
    });

    testWidgets('Play and the time sit just under the waveform, the two '
        'centred together in the pane', (tester) async {
      await open(tester);
      final wave = tester.getRect(find.byType(AudioWaveform));
      final play = tester.getRect(_button('Play'));
      final time = tester.getRect(find.text('0:00 / 3:40'));
      expect(play.top - wave.bottom, closeTo(Space.m, 1));
      expect(time.center.dy, closeTo(play.center.dy, 1));
      final pane = tester.getRect(find.byType(AudioViewer));
      // Far above the pane's foot, and as far from it as the waveform is
      // from the pane's header.
      expect(pane.bottom - play.bottom, greaterThan(200));
      expect((pane.bottom - play.bottom) - (wave.top - pane.top), lessThan(80));
    });

    testWidgets('it doesn\'t know how loud it is: the plain track, a slider '
        'all the same', (tester) async {
      harness.backend.playables[_song]!.waveform.clear();
      final semantics = tester.ensureSemantics();
      await open(tester);
      expect(find.byType(AudioWaveform), findsNothing);
      expect(find.byType(Timeline), findsOneWidget);
      expect(find.bySemanticsLabel('Position'), findsOneWidget);
      semantics.dispose();
    });

    testWidgets('at the largest text Play grows with the time beside it', (
      tester,
    ) async {
      tester.platformDispatcher.textScaleFactorTestValue = 3;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      await open(tester);
      expect(tester.takeException(), isNull);
      expect(tester.getSize(_button('Play')).height, greaterThan(50));
    });

    testWidgets('it plays on behind another agent, and is there as it was '
        'back at its agent, read once', (tester) async {
      await open(tester);
      await play(tester);
      final read = reads().length;
      harness.backend.workspace.apply(showing('rivet'));
      await settle(tester);
      expect(find.byType(AudioViewer), findsNothing);
      expect(audio.stops, 0);
      expect(AudioFileController.nowPlaying.value?.source, _song);
      harness.backend.workspace.apply(showing('a1'));
      await io(tester);
      await settle(tester);
      expect(find.byType(AudioViewer), findsOneWidget);
      expect(reads(), hasLength(read));
      expect(find.text('0:12 / 3:40'), findsOneWidget);
      expect(_button('Pause'), findsOneWidget);
    });

    testWidgets('its pane closed, it stops: shown, or behind another '
        'agent', (tester) async {
      await open(tester);
      await play(tester);
      harness.backend.workspace.apply(
        showing('a1', layout: leaf('chat', 'chat')),
      );
      await settle(tester);
      expect(audio.stops, 1);
      expect(AudioFileController.nowPlaying.value, isNull);

      harness.backend.workspace.apply(showing('a1'));
      await io(tester);
      await settle(tester);
      await play(tester);
      harness.backend.workspace.apply(showing('rivet'));
      await settle(tester);
      expect(audio.stops, 1);
      harness.backend.workspace.apply(
        showing('rivet', layout: leaf('chat', 'chat')),
      );
      await settle(tester);
      expect(audio.stops, 2);
      expect(AudioFileController.nowPlaying.value, isNull);
    });
  });
}

/// Play or Pause, by what it's called.
Finder _button(String label) => find.byWidgetPredicate(
  (widget) =>
      widget is Semantics &&
      widget.properties.button == true &&
      widget.properties.label == label,
);
