import 'package:factory_app/audio.dart';
import 'package:factory_app/ipad/workbench.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/viewers/audio.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../harness.dart';
import '../panes_test.dart' show leaf, row, snapshot, split;
import '../voice_test.dart' show FakeAudio;
import 'as_ipad.dart';

const _song = '/w/song.ogg';
const _other = '/w/other.ogg';

Agent _agent() => Agent(
  id: 'a1',
  name: 'Builder',
  layout: split('s1', row, [
    leaf('chat', 'chat'),
    leaf('v1', 'audio', _song),
    leaf('v2', 'audio', _other),
  ]),
);

void main() {
  testWidgets("Panes marks the pane whose sound file is playing, and says "
      'so to VoiceOver; paused, the mark goes', (tester) async {
    asIPad();
    final audio = FakeAudio()
      ..lengths['/tmp/song.ogg'] = const Duration(minutes: 3);
    final player = VoicePlayer(output: audio);
    addTearDown(player.dispose);
    final controller = AudioFileController(player: player, source: _song);
    addTearDown(controller.dispose);
    await controller.open('/tmp/song.ogg', title: 'song.ogg');

    final focus = WorkbenchFocus();
    addTearDown(focus.dispose);
    final harness = Harness(snapshot());
    await harness.show(
      tester,
      size: const Size(820, 1180),
      home: PanesList(agent: _agent(), focus: focus, onChosen: (_) {}),
    );
    await settle(tester);
    expect(find.text('Playing'), findsNothing);

    await controller.toggle();
    audio.say(
      const AudioPosition(
        path: '/tmp/song.ogg',
        position: Duration(seconds: 3),
        duration: Duration(minutes: 3),
        state: AudioState.playing,
      ),
    );
    await settle(tester);
    expect(find.text('Playing'), findsOneWidget);
    expect(find.bySemanticsLabel('song.ogg, playing'), findsOneWidget);
    expect(find.bySemanticsLabel('other.ogg'), findsOneWidget);

    await controller.toggle();
    audio.say(
      const AudioPosition(
        path: '/tmp/song.ogg',
        position: Duration(seconds: 4),
        duration: Duration(minutes: 3),
        state: AudioState.paused,
      ),
    );
    await settle(tester);
    expect(find.text('Playing'), findsNothing);
  });
}
