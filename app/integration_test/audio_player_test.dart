// The native player (AudioPlayer.swift, AudioPlayback.kt) on a device or
// Simulator: a sound file's length before it plays, playing, seeking,
// pausing, speed, and one it can't play. Silent: the tone it plays has no
// amplitude.
//
//   cd app && flutter test integration_test/audio_player_test.dart -d <udid>
import 'dart:io';
import 'dart:typed_data';

import 'package:factory_app/audio.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';

/// [seconds] of silence as a 16-bit mono WAV file.
File _silence(Directory folder, int seconds) {
  const rate = 8000;
  final samples = rate * seconds;
  final data = ByteData(44 + samples * 2);
  void text(int at, String value) {
    for (var i = 0; i < value.length; i++) {
      data.setUint8(at + i, value.codeUnitAt(i));
    }
  }

  text(0, 'RIFF');
  data.setUint32(4, 36 + samples * 2, Endian.little);
  text(8, 'WAVE');
  text(12, 'fmt ');
  data.setUint32(16, 16, Endian.little);
  data.setUint16(20, 1, Endian.little);
  data.setUint16(22, 1, Endian.little);
  data.setUint32(24, rate, Endian.little);
  data.setUint32(28, rate * 2, Endian.little);
  data.setUint16(32, 2, Endian.little);
  data.setUint16(34, 16, Endian.little);
  text(36, 'data');
  data.setUint32(40, samples * 2, Endian.little);
  return File('${folder.path}/silence.wav')
    ..writeAsBytesSync(data.buffer.asUint8List());
}

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('a sound file plays, seeks, pauses and changes speed', (
    tester,
  ) async {
    final folder = Directory.systemTemp.createTempSync('audio');
    addTearDown(() => folder.deleteSync(recursive: true));
    final file = _silence(folder, 6);
    final output = NativeAudio();
    final heard = <AudioPosition>[];
    final listening = output.events.listen(heard.add);
    addTearDown(listening.cancel);
    Future<void> wait(int ms) =>
        Future<void>.delayed(Duration(milliseconds: ms));

    expect(await output.prepare(file.path), const Duration(seconds: 6));
    expect(heard, isEmpty, reason: 'measured without playing');

    await output.play(file.path, kind: AudioKind.file, title: 'silence.wav');
    await wait(600);
    expect(heard.last.state, AudioState.playing);
    expect(heard.last.duration, const Duration(seconds: 6));
    expect(heard.last.position, greaterThan(Duration.zero));

    await output.seek(const Duration(seconds: 4));
    await wait(200);
    expect(
      heard.last.position,
      greaterThanOrEqualTo(const Duration(seconds: 4)),
    );

    await output.rate(2);
    await wait(200);
    expect(heard.last.rate, 2);

    await output.pause();
    await wait(200);
    final paused = heard.last;
    expect(paused.state, AudioState.paused);
    await wait(400);
    expect(heard.last.position, paused.position);

    await output.play(file.path, from: const Duration(seconds: 5));
    await wait(1200);
    expect(heard.last.state, AudioState.ended);

    final junk = File('${folder.path}/junk.ogg')..writeAsStringSync('no');
    await expectLater(
      output.prepare(junk.path),
      throwsA(isA<PlatformException>()),
    );
    await output.stop();
  });
}
