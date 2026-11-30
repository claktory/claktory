// The app's one player, shared by voice messages and the sound files a
// viewer shows: a file plays as a file (named on the Lock Screen), its
// length is known before it plays, and whichever starts last is the one
// shown playing.
import 'dart:io';

import 'package:factory_app/audio.dart';
import 'package:factory_app/backend.dart' show RequestFailure;
import 'package:flutter/services.dart' show PlatformException;
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show workspace;
import 'harness.dart';
import 'voice_test.dart' show FakeAudio;

void main() {
  test("a file's length comes before it plays; one that can't play says "
      'why', () async {
    final audio = FakeAudio()
      ..lengths['/cache/song.mp3'] = const Duration(minutes: 3, seconds: 40);
    final player = VoicePlayer(output: audio);
    expect(
      await player.prepare('/cache/song.mp3'),
      const Duration(minutes: 3, seconds: 40),
    );
    expect(audio.played, isEmpty, reason: 'never played to measure it');
    await expectLater(
      player.prepare('/cache/song.ogg'),
      throwsA(
        isA<RequestFailure>().having(
          (failure) => failure.message,
          'message',
          "This file can't be played.",
        ),
      ),
    );
  });

  test('a file plays as a file, named, and follows what the player says; '
      'seeking shows the new place at once', () async {
    final audio = FakeAudio();
    final player = VoicePlayer(output: audio);
    await player.playFile(
      '/cache/song.mp3',
      from: const Duration(seconds: 12),
      title: 'song.mp3',
      subtitle: 'Studio · Bakery',
    );
    expect(audio.played, ['/cache/song.mp3']);
    expect(audio.asked.single, (
      kind: AudioKind.file,
      title: 'song.mp3',
      subtitle: 'Studio · Bakery',
    ));
    expect(player.current, '/cache/song.mp3');
    expect(player.position, const Duration(seconds: 12));

    audio.say(
      const AudioPosition(
        path: '/cache/song.mp3',
        position: Duration(seconds: 13),
        duration: Duration(minutes: 3, seconds: 40),
        state: AudioState.playing,
      ),
    );
    await pumpEventQueue();
    expect(player.playing, isTrue);
    expect(player.duration, const Duration(minutes: 3, seconds: 40));

    await player.seek(const Duration(minutes: 2));
    expect(player.position, const Duration(minutes: 2));
    expect(audio.seeks, [const Duration(minutes: 2)]);

    audio.say(
      const AudioPosition(
        path: '/cache/song.mp3',
        position: Duration(minutes: 3, seconds: 40),
        duration: Duration(minutes: 3, seconds: 40),
        state: AudioState.ended,
      ),
    );
    await pumpEventQueue();
    expect(player.current, isNull);
    expect(player.playing, isFalse);
  });

  test('a file started over a voice message takes over, and the voice '
      "message's stop doesn't stop the file", () async {
    final folder = Directory.systemTemp.createTempSync('audio');
    addTearDown(() => folder.deleteSync(recursive: true));
    final voice = File('${folder.path}/Voice.m4a')..writeAsBytesSync([1]);
    final audio = FakeAudio();
    final player = VoicePlayer(output: audio);
    final backend = Harness(workspace()).backend;
    await player.toggleHere(backend, voice.path);
    expect(player.current, voice.path);

    await player.playFile('/cache/song.mp3', title: 'song.mp3');
    // The native player stops the voice message first, and says so.
    audio.say(
      AudioPosition(
        path: voice.path,
        position: const Duration(seconds: 2),
        duration: const Duration(seconds: 9),
        state: AudioState.stopped,
      ),
    );
    audio.say(
      const AudioPosition(
        path: '/cache/song.mp3',
        position: Duration.zero,
        duration: Duration(minutes: 3),
        state: AudioState.playing,
      ),
    );
    await pumpEventQueue();
    expect(player.current, '/cache/song.mp3');
    expect(player.playing, isTrue);
  });

  test("a file the device can't play shows why and isn't current", () async {
    final player = VoicePlayer(output: _Refusing());
    await player.playFile('/cache/song.ogg');
    expect(player.current, isNull);
    expect(player.error, "This file can't be played.");
  });
}

/// A player that plays nothing it's given.
class _Refusing extends FakeAudio {
  @override
  Future<void> play(
    String path, {
    Duration from = Duration.zero,
    AudioKind kind = AudioKind.voice,
    String title = '',
    String subtitle = '',
  }) async => throw PlatformException(code: 'failed');
}
